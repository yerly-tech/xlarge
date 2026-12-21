//! Answers CRM's duplicate question from the partners table (spec 196,
//! ADR 0050). CRM owns the port because a lead is its row; partners answers
//! because the partner table is its own. No module reaches across in code.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_crm::duplicates::{PartnerBook, Suggestion};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::i18n::fold_key;

struct Partners;

fn text(row: &serde_json::Value, field: &str) -> Option<String> {
    match row.get(field)? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    }
}

impl PartnerBook for Partners {
    fn find<'a>(
        &'a self,
        handle: &'a Handle,
        email: &'a str,
        phone: &'a str,
        company: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Suggestion>>> + Send + 'a>> {
        let email = email.to_string();
        let phone = phone.to_string();
        let company = company.to_string();
        Box::pin(async move {
            if email.is_empty() && phone.is_empty() && company.is_empty() {
                return Ok(Vec::new());
            }
            let mut response = handle
                .conn()
                .query(
                    "SELECT record::id(id) AS id, name, email, phone
                     FROM partner
                     WHERE archived = false
                       AND (($email != '' AND email != NONE
                             AND string::lowercase(email) = $email)
                            OR ($phone != '' AND phone != NONE AND phone = $phone)
                            OR ($company != '' AND fn::fold_key(name) = $company))
                     ORDER BY id LIMIT 50",
                )
                .bind(("email", email.clone()))
                .bind(("phone", phone.clone()))
                .bind(("company", company.clone()))
                .await
                .map_err(AppError::from)?;
            let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
            Ok(rows
                .into_iter()
                .filter_map(|row| {
                    let name = text(&row, "name")?;
                    let same_email = !email.is_empty()
                        && text(&row, "email")
                            .is_some_and(|got| got.trim().to_lowercase() == email);
                    let same_phone =
                        !phone.is_empty() && text(&row, "phone").as_deref() == Some(phone.as_str());
                    let same_company = !company.is_empty() && fold_key(name.trim()) == company;
                    if !(same_email || same_phone || same_company) {
                        return None;
                    }
                    Some(Suggestion {
                        kind: "partner".into(),
                        id: text(&row, "id")?,
                        name,
                        same_email,
                        same_phone,
                        same_company,
                    })
                })
                .collect())
        })
    }
}

static PARTNERS: Partners = Partners;

/// The host calls this once, from the place it builds the registry.
pub fn wire() {
    xlarge_module_crm::duplicates::wire(&PARTNERS);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_partners_into_crm() {
        super::wire();
        assert!(xlarge_module_crm::duplicates::is_wired());
    }
}
