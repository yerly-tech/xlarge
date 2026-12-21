//! Duplicate suggestions on a lead (spec 196).
//!
//! A lead is offered the other active leads and the partners that share its
//! e-mail, its phone as E.164, or its company name. Nothing is merged here:
//! the person picks one and the merge action already keeps the older lead.
//! A lead or partner that matches on more than one of the three is offered
//! once, with each reason it matched on.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::i18n::fold_key;

use crate::pipeline;

/// CRM owns the question; the partners crate answers it from its own table
/// (ADR 0050). A host that mounts CRM alone answers no partner, and a lead's
/// suggestions are the leads alone.
pub trait PartnerBook: Send + Sync {
    fn find<'a>(
        &'a self,
        handle: &'a Handle,
        email: &'a str,
        phone: &'a str,
        company: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Suggestion>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn PartnerBook> = OnceLock::new();

/// The host calls this once, when it mounts the modules.
pub fn wire(port: &'static dyn PartnerBook) {
    let _ = PORT.set(port);
}

pub fn is_wired() -> bool {
    PORT.get().is_some()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    /// `lead` or `partner`.
    pub kind: String,
    pub id: String,
    pub name: String,
    pub same_email: bool,
    pub same_phone: bool,
    pub same_company: bool,
}

#[derive(Debug, Deserialize)]
pub struct Asked {
    #[serde(default)]
    pub lead: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Row {
    id: String,
    name: String,
    email: Option<String>,
    phone: Option<String>,
    company: Option<String>,
}

fn matches(kind: &str, row: Row, email: &str, phone: &str, company: &str) -> Option<Suggestion> {
    let same_email = !email.is_empty()
        && row
            .email
            .as_deref()
            .is_some_and(|got| got.trim().to_lowercase() == email);
    let same_phone = !phone.is_empty() && row.phone.as_deref() == Some(phone);
    let named = if kind == "partner" {
        Some(row.name.clone())
    } else {
        row.company.clone()
    };
    let same_company = !company.is_empty()
        && named
            .as_deref()
            .is_some_and(|got| fold_key(got.trim()) == company);
    if !(same_email || same_phone || same_company) {
        return None;
    }
    Some(Suggestion {
        kind: kind.into(),
        id: row.id,
        name: row.name,
        same_email,
        same_phone,
        same_company,
    })
}

pub async fn suggestions(handle: &Handle, lead: &str) -> Result<Vec<Suggestion>> {
    let source = pipeline::lead_row(handle, lead.trim()).await?;
    let email = source
        .email
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_lowercase();
    let phone = source.phone.as_deref().unwrap_or_default().trim();
    let company = source
        .company
        .as_deref()
        .map(|text| fold_key(text.trim()))
        .unwrap_or_default();
    if email.is_empty() && phone.is_empty() && company.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, title AS name, email, phone, company
             FROM crm_lead
             WHERE id != type::record('crm_lead', $lead)
               AND state = 'active' AND merged_into = NONE
               AND (($email != '' AND email != NONE
                     AND string::lowercase(email) = $email)
                    OR ($phone != '' AND phone != NONE AND phone = $phone)
                    OR ($company != '' AND company != NONE
                        AND fn::fold_key(company) = $company))
               AND {READ_IN_REF}
             ORDER BY id LIMIT 50;",
        ))
        .bind(("lead", source.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("email", email.clone()))
        .bind(("phone", phone.to_string()))
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?;
    let leads: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut found = Vec::new();
    for row in leads {
        if let Some(suggestion) = matches("lead", row, &email, phone, &company) {
            found.push(suggestion);
        }
    }
    if let Some(port) = PORT.get().copied() {
        found.extend(port.find(handle, &email, phone, &company).await?);
    }
    found.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then(left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(found)
}

pub async fn show(handle: &Handle, input: serde_json::Value) -> Result<serde_json::Value> {
    let asked: Asked = serde_json::from_value(input)
        .map_err(|_| AppError::new("crm.no_such_lead").on_field("lead"))?;
    let lead = asked
        .lead
        .or(asked.id)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| AppError::not_found("crm.no_such_lead").on_field("lead"))?;
    let rows = suggestions(handle, &lead).await?;
    Ok(serde_json::json!({ "rows": rows }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_is_one_row_with_each_reason() {
        let found = matches(
            "lead",
            Row {
                id: "a".into(),
                name: "Delta".into(),
                email: Some("Info@Delta.example".into()),
                phone: Some("+902125550000".into()),
                company: Some("Delta Labs".into()),
            },
            "info@delta.example",
            "+902125550000",
            &fold_key("delta labs"),
        )
        .expect("a match");
        assert!(found.same_email && found.same_phone && found.same_company);
        assert_eq!(found.kind, "lead");
    }

    #[test]
    fn nothing_shared_is_no_suggestion() {
        assert!(
            matches(
                "lead",
                Row {
                    id: "a".into(),
                    name: "Delta".into(),
                    email: None,
                    phone: Some("+902125550001".into()),
                    company: None,
                },
                "",
                "+902125550000",
                "",
            )
            .is_none()
        );
    }
}
