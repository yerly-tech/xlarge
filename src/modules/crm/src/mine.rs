//! Lead mining through a port this module owns (spec 192, `crm_iap_mine`).
//!
//! A person names a country, a sector, a size and a role; one adapter shaped
//! like a common B2B lead-data API answers companies. The test wires a fake
//! and opens no socket. Without a key nothing is called at all, and the screen
//! says why. Every company the provider found costs credits once, whether the
//! lead is new or already known. A later run of that same company, including
//! one whose lead was not stored, does not charge again.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::db::Handle;
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// What a person asks the provider for.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filters {
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub sector: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
}

/// One company the provider found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mined {
    #[serde(default)]
    pub external_id: Option<String>,
    pub company: String,
    #[serde(default)]
    pub contact: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub sector: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
}

/// Find companies. Boxed so a host or a test can hold one implementation.
pub trait Mine: Send + Sync {
    fn find<'a>(
        &'a self,
        filters: &'a Filters,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Mined>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Mine> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Mine) {
    let _ = PORT.set(port);
}

/// The wired port, or the adapter this build carries.
pub fn provider() -> Box<dyn Mine> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(LeadData::new()),
    }
}

struct Ref(&'static dyn Mine);

impl Mine for Ref {
    fn find<'a>(
        &'a self,
        filters: &'a Filters,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Mined>>> + Send + 'a>> {
        self.0.find(filters)
    }
}

/// The provider's address and the key an operator typed.
pub const BASE: &str = "XLARGE_LEAD_MINE";
pub const KEY: &str = "XLARGE_LEAD_MINE_KEY";
pub const DEFAULT_BASE: &str = "https://lead-data.example";

/// A B2B lead-data API: `GET /v1/leads?country=…&sector=…&size=…&role=…`,
/// bearer key, and `{ "leads": [ … ] }` back. A `404` is no leads; anything
/// else outside `2xx` is a refusal.
pub struct LeadData {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl LeadData {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            base_from_environment(),
            key_from_environment(),
        )
    }

    pub fn at(egress: Egress, base: impl Into<String>, key: Option<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            key: key
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            egress,
        }
    }

    async fn ask(&self, filters: &Filters) -> Result<Vec<Mined>> {
        let Some(key) = &self.key else {
            return Err(AppError::new("crm.mine_no_key"));
        };
        let mut query = Vec::new();
        for (name, value) in [
            ("country", &filters.country),
            ("sector", &filters.sector),
            ("size", &filters.size),
            ("role", &filters.role),
        ] {
            if let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                query.push(format!("{name}={}", encode(value)));
            }
        }
        let url = format!("{}/v1/leads?{}", self.base, query.join("&"));
        let answer = self
            .egress
            .call(
                "GET",
                &url,
                vec![
                    ("accept".into(), "application/json".into()),
                    ("authorization".into(), format!("Bearer {key}")),
                    ("user-agent".into(), "xlarge-erp".into()),
                ],
                Vec::new(),
            )
            .await?;
        if answer.status == 404 {
            return Ok(Vec::new());
        }
        if !(200..300).contains(&answer.status) {
            return Err(AppError::new("crm.mine_refused").with("status", answer.status.to_string()));
        }
        let answer: Answer = serde_json::from_slice(&answer.body)
            .map_err(|_| AppError::new("crm.mine_bad_answer"))?;
        if answer
            .leads
            .iter()
            .any(|lead| lead.company.trim().is_empty())
        {
            return Err(AppError::new("crm.mine_bad_answer"));
        }
        Ok(answer.leads)
    }
}

impl Default for LeadData {
    fn default() -> Self {
        Self::new()
    }
}

impl Mine for LeadData {
    fn find<'a>(
        &'a self,
        filters: &'a Filters,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Mined>>> + Send + 'a>> {
        Box::pin(async move { self.ask(filters).await })
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    leads: Vec<Mined>,
}

pub fn base_from_environment() -> String {
    std::env::var(BASE)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_BASE.to_string())
}

pub fn key_from_environment() -> Option<String> {
    std::env::var(KEY)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// What one mining run did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub found: i64,
    pub created: i64,
    pub skipped: i64,
    pub charged: i64,
    pub leads: Vec<String>,
}

/// Whether a partner or an open lead already names this company. A duplicate
/// is not written twice; the provider's credit is still spent, because the
/// provider found it.
pub(crate) async fn known(
    handle: &xlarge_platform::db::Handle,
    company: &str,
    email: Option<&str>,
) -> Result<bool> {
    if xlarge_module_partners::published::partner_named(handle, company, email).await? {
        return Ok(true);
    }
    let name = company.trim().to_ascii_lowercase();
    let email = email
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN array::len(SELECT VALUE id FROM crm_lead
             WHERE merged_into = NONE AND {READ_IN_REF} AND (
                 string::lowercase(string::trim(title)) = $name
                 OR (company != NONE AND string::lowercase(string::trim(company)) = $name)
                 OR ($email != '' AND email != NONE
                     AND string::lowercase(email) = $email)) LIMIT 1);",
        ))
        .bind(("name", name))
        .bind(("email", email))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or(0) > 0)
}

/// Ask the provider and write each company it found as a lead. The wallet is
/// checked before the provider is called, so an empty wallet with nothing
/// already charged refuses before a credit is spent or a row is written.
/// A company charged once is asked again even when the wallet is empty: the
/// lead may still need writing, and it is not charged a second time.
pub async fn run(ctx: &xlarge_platform::context::Ctx, filters: Filters) -> Result<Run> {
    // The wallet is the partners' own: asked before the provider is.
    ctx.refuse_read_only("partners", "crm.mine")?;
    let handle = ctx.handle();
    let cost = xlarge_module_partners::published::MINING;
    let left = xlarge_module_partners::published::wallet(handle)
        .await?
        .left;
    if left < cost && !any_claimed(handle, "mining").await? {
        return Err(AppError::new("partners.credits_empty").on_field("credits"));
    }
    let found = provider().find(&filters).await?;
    let mut fresh = 0i64;
    for mined in &found {
        if !claimed(handle, "mining", &mine_reference(mined)).await? {
            fresh += 1;
        }
    }
    if left < fresh * cost {
        return Err(AppError::new("partners.credits_empty").on_field("credits"));
    }
    let mut run = Run {
        found: found.len() as i64,
        created: 0,
        skipped: 0,
        charged: 0,
        leads: Vec::new(),
    };
    for mined in found {
        let reference = mine_reference(&mined);
        if charge_once(handle, "mining", &reference).await? {
            run.charged += cost;
        }
        if known(handle, &mined.company, mined.email.as_deref()).await? {
            run.skipped += 1;
            continue;
        }
        let mut note = Vec::new();
        if let Some(role) = mined.role.as_deref().filter(|v| !v.trim().is_empty()) {
            note.push(format!("role: {}", role.trim()));
        }
        if let Some(sector) = mined.sector.as_deref().filter(|v| !v.trim().is_empty()) {
            note.push(format!("sector: {}", sector.trim()));
        }
        if let Some(size) = mined.size.as_deref().filter(|v| !v.trim().is_empty()) {
            note.push(format!("size: {}", size.trim()));
        }
        if let Some(website) = mined.website.as_deref().filter(|v| !v.trim().is_empty()) {
            note.push(format!("website: {}", website.trim()));
        }
        let created = crate::pipeline::create(
            ctx,
            crate::model::NewLead {
                title: mined.company.trim().to_string(),
                company: Some(mined.company.trim().to_string()),
                contact: mined.contact.clone(),
                email: mined.email.clone(),
                phone: None,
                source: Some("mined".into()),
                note: (!note.is_empty()).then(|| note.join(" · ")),
                ..Default::default()
            },
        )
        .await?;
        run.created += 1;
        run.leads.push(created.id);
    }
    Ok(run)
}

fn mine_reference(mined: &Mined) -> String {
    mined
        .external_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(mined.company.trim())
        .to_string()
}

/// A reference that fits the column. A longer one is hashed, so two runs of
/// the same company still meet.
pub(crate) fn credit_reference(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= 200 {
        return trimmed.to_string();
    }
    hex::encode(aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        trimmed.as_bytes(),
    ))
}

async fn any_claimed(handle: &Handle, kind: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN array::len(SELECT VALUE id FROM crm_credit_once
             WHERE kind = $kind AND {READ_IN_REF} LIMIT 1);"
        ))
        .bind(("kind", kind.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or(0) > 0)
}

async fn claimed(handle: &Handle, kind: &str, reference: &str) -> Result<bool> {
    let reference = credit_reference(reference);
    if reference.is_empty() {
        return Ok(false);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN array::len(SELECT VALUE id FROM crm_credit_once
             WHERE kind = $kind AND reference = $reference AND {READ_IN_REF} LIMIT 1);"
        ))
        .bind(("kind", kind.to_string()))
        .bind(("reference", reference))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or(0) > 0)
}

/// Spend one credit for `kind` and `reference`, or nothing when that pair
/// was already spent. The claim is written first. A spend that fails gives
/// the claim back, so an empty wallet can be filled and tried again. A spend
/// that lands keeps the claim even when the lead is not stored.
pub(crate) async fn charge_once(handle: &Handle, kind: &str, reference: &str) -> Result<bool> {
    let company = company::write_company(handle, None)?;
    let reference = credit_reference(reference);
    if reference.is_empty() {
        return xlarge_module_partners::published::charge(handle, kind, None)
            .await
            .map(|()| true);
    }
    let claimed = handle
        .guarded(
            "CREATE crm_credit_once SET company_ref = type::record('company', $company),
                 kind = $kind, reference = $reference;",
        )
        .bind("company", company.clone())
        .bind("kind", kind)
        .bind("reference", reference.clone())
        .run()
        .await;
    match claimed {
        Err(err) if err.code == "db.duplicate" => return Ok(false),
        Err(err) => return Err(err),
        Ok(_) => {}
    }
    if let Err(err) =
        xlarge_module_partners::published::charge(handle, kind, Some(&reference)).await
    {
        // It may have been charged, and nobody knows: the mark stays, so the
        // same thing is not charged for twice.
        if err.outcome_is_unknown() {
            return Err(err);
        }
        let _ = handle
            .guarded(
                "DELETE crm_credit_once WHERE kind = $kind AND reference = $reference
                     AND company_ref = type::record('company', $company);",
            )
            .bind("company", company)
            .bind("kind", kind)
            .bind("reference", reference)
            .run()
            .await;
        return Err(err);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as ReplyAnswer, Deliver, Outgoing, Resolve};

    fn at(status: u16, body: &str, seen: Arc<Mutex<Vec<Outgoing>>>) -> LeadData {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            seen.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(ReplyAnswer { status, body }) })
        });
        LeadData::at(
            Egress::stand_in(resolve, send),
            DEFAULT_BASE,
            Some("k-1".into()),
        )
    }

    fn asked() -> Filters {
        Filters {
            country: Some("TR".into()),
            sector: Some("software".into()),
            size: Some("11-50".into()),
            role: Some("owner".into()),
        }
    }

    #[tokio::test]
    async fn the_request_carries_the_four_filters_and_the_key() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        // turkish-on-purpose: a company's name as a provider sends it
        let port = at(
            200,
            r#"{"leads":[{"externalId":"x1","company":"Acme Yazılım","contact":"Ada","role":"owner","email":"ada@acme.example","country":"TR","sector":"software","size":"11-50"}]}"#,
            seen.clone(),
        );
        let found = port.find(&asked()).await?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].company, "Acme Yazılım");
        let calls = seen.lock().expect("seen");
        assert_eq!(calls[0].method, "GET");
        for part in ["country=TR", "sector=software", "size=11-50", "role=owner"] {
            assert!(calls[0].url.contains(part), "{}", calls[0].url);
        }
        assert!(
            calls[0]
                .headers
                .iter()
                .any(|(name, value)| name == "authorization" && value == "Bearer k-1"),
            "{:?}",
            calls[0].headers
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_call() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let captured = seen.clone();
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing);
            Box::pin(async {
                Ok(ReplyAnswer {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })
        });
        let port = LeadData::at(Egress::stand_in(resolve, send), DEFAULT_BASE, None);
        assert_eq!(
            port.find(&asked()).await.expect_err("no key").code,
            "crm.mine_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty(), "no call was made");
        Ok(())
    }

    #[tokio::test]
    async fn a_refusal_and_a_bad_answer_are_not_no_leads() -> Result<()> {
        let refused = at(403, "{}", Arc::new(Mutex::new(Vec::new())));
        assert_eq!(
            refused.find(&asked()).await.expect_err("refused").code,
            "crm.mine_refused"
        );
        let bad = at(
            200,
            r#"{"leads":[{"company":""}]}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        assert_eq!(
            bad.find(&asked()).await.expect_err("bad").code,
            "crm.mine_bad_answer"
        );
        let none = at(404, "{}", Arc::new(Mutex::new(Vec::new())));
        assert!(none.find(&asked()).await?.is_empty());
        Ok(())
    }
}
