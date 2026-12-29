//! A website visitor's company, revealed through a port this module owns
//! (spec 192, `website_crm_iap_reveal`).
//!
//! The visitor's address is looked up once, and only when the owner switched
//! the channel on and a rule names the visitor's country or the page. Only a
//! business address is looked up; a private or reserved address makes no call.
//! What is kept is a lead for the company — never the address, and never a
//! person. The test wires a fake and opens no socket.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// What the reveal provider knows of a visitor's company.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Company {
    pub name: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub sector: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    /// The provider's own answer. Missing reads as false: a residential
    /// address is never turned into a lead.
    #[serde(default)]
    pub business: bool,
}

/// Look one address up. Boxed so a host or a test can hold one implementation.
pub trait Reveal: Send + Sync {
    fn lookup<'a>(
        &'a self,
        ip: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Company>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Reveal> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Reveal) {
    let _ = PORT.set(port);
}

/// The wired port, or the adapter this build carries.
pub fn provider() -> Box<dyn Reveal> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(RevealApi::new()),
    }
}

struct Ref(&'static dyn Reveal);

impl Reveal for Ref {
    fn lookup<'a>(
        &'a self,
        ip: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Company>>> + Send + 'a>> {
        self.0.lookup(ip)
    }
}

/// The provider's address and the key an operator typed.
pub const BASE: &str = "XLARGE_REVEAL";
pub const KEY: &str = "XLARGE_REVEAL_KEY";
pub const DEFAULT_BASE: &str = "https://reveal.example";

/// A B2B visitor-reveal API: `GET /v1/company?ip=…`, bearer key, and
/// `{ "company": { … } }` back. A `404` is a miss; anything else outside
/// `2xx` is a refusal. The address is sent and not kept.
pub struct RevealApi {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl RevealApi {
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

    async fn ask(&self, ip: &str) -> Result<Option<Company>> {
        let Some(key) = &self.key else {
            return Err(AppError::new("crm.reveal_no_key"));
        };
        let url = format!("{}/v1/company?ip={}", self.base, encode(ip.trim()));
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
            return Ok(None);
        }
        if !(200..300).contains(&answer.status) {
            return Err(
                AppError::new("crm.reveal_refused").with("status", answer.status.to_string())
            );
        }
        let answer: Answer = serde_json::from_slice(&answer.body)
            .map_err(|_| AppError::new("crm.reveal_bad_answer"))?;
        if answer.company.name.trim().is_empty() {
            return Err(AppError::new("crm.reveal_bad_answer"));
        }
        Ok(Some(answer.company))
    }
}

impl Default for RevealApi {
    fn default() -> Self {
        Self::new()
    }
}

impl Reveal for RevealApi {
    fn lookup<'a>(
        &'a self,
        ip: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Company>>> + Send + 'a>> {
        Box::pin(async move { self.ask(ip).await })
    }
}

#[derive(Deserialize)]
struct Answer {
    company: Company,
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

/// Whether the owner's switch is on and a rule matches this country and page.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub open: bool,
    pub version: i64,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, surrealdb::types::SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub country: Option<String>,
    pub page: Option<String>,
    pub enabled: bool,
    pub version: i64,
}

fn current_company(handle: &xlarge_platform::db::Handle) -> String {
    handle
        .company_scope()
        .current
        .unwrap_or_else(|| "the".to_string())
}

fn config_id(company: &str) -> String {
    company.to_string()
}

fn lookup_id(company: &str, hash: &str) -> String {
    if company == "the" {
        hash.to_string()
    } else {
        format!("{company}:{hash}")
    }
}

pub async fn settings(handle: &xlarge_platform::db::Handle) -> Result<Settings> {
    let company = current_company(handle);
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT open, version FROM type::record('crm_reveal', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", config_id(&company)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<OpenRow> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, country, page, enabled, version
             FROM crm_reveal_rule WHERE {READ_IN_REF} ORDER BY country, page"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rules: Vec<Rule> = response.take(0).map_err(AppError::from)?;
    Ok(Settings {
        open: row.as_ref().map(|row| row.open).unwrap_or(false),
        version: row.map(|row| row.version).unwrap_or(0),
        rules,
    })
}

#[derive(Debug, Deserialize, surrealdb::types::SurrealValue)]
struct OpenRow {
    open: bool,
    version: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LookupRow {
    company: String,
    domain: Option<String>,
    country: Option<String>,
    sector: Option<String>,
    size: Option<String>,
    business: bool,
}

async fn cached(handle: &xlarge_platform::db::Handle, hash: &str) -> Result<Option<Company>> {
    let company = current_company(handle);
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .company_read()
        .conn()
        .query(format!(
            "SELECT company, domain, country, sector, size, business
             FROM type::record('crm_reveal_lookup', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", lookup_id(&company, hash)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<LookupRow> = response.take(0).map_err(AppError::from)?;
    Ok(row.map(|row| Company {
        name: row.company,
        domain: row.domain,
        country: row.country,
        sector: row.sector,
        size: row.size,
        business: row.business,
    }))
}

/// A lookup that found no company. The company column cannot be empty, and
/// this name is not a company: a later read is a miss, not a lead.
const MISSED: &str = "crm.reveal.miss";

/// Blank text is left out. A country that is not two letters is stored as
/// none: the column refuses anything else, and a miss has no country.
fn written(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

async fn remember(
    handle: &xlarge_platform::db::Handle,
    hash: &str,
    company: &Company,
) -> Result<()> {
    let company_ref = company::write_company(handle, None)?;
    let id = lookup_id(&company_ref, hash);
    handle
        .guarded(
            "CREATE type::record('crm_reveal_lookup', $id) SET
                 company_ref = type::record('company', $company_ref),
                 ip_hash = $hash, company = $company, domain = $domain,
                 country = IF string::len($country) = 2 THEN $country ELSE NONE END,
                 sector = $sector, size = $size, business = $business;",
        )
        .bind("company_ref", company_ref)
        .bind("id", id)
        .bind("hash", hash.to_string())
        .bind("company", company.name.trim().to_string())
        .bind("domain", written(&company.domain).unwrap_or_default())
        .bind("country", written(&company.country).unwrap_or_default())
        .bind("sector", written(&company.sector).unwrap_or_default())
        .bind("size", written(&company.size).unwrap_or_default())
        .bind("business", company.business)
        .run()
        .await?;
    Ok(())
}

impl Settings {
    /// A rule decides. An empty country or page matches every one; a rule
    /// that is switched off matches nothing.
    pub fn allows(&self, country: Option<&str>, page: &str) -> bool {
        if !self.open {
            return false;
        }
        let country = country.map(|value| value.trim().to_ascii_uppercase());
        self.rules.iter().any(|rule| {
            rule.enabled
                && rule
                    .country
                    .as_deref()
                    .map(|named| {
                        country.as_deref() == Some(named.trim().to_ascii_uppercase().as_str())
                    })
                    .unwrap_or(true)
                && rule
                    .page
                    .as_deref()
                    .map(|prefix| page.trim().starts_with(prefix.trim()))
                    .unwrap_or(true)
        })
    }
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

/// What one visitor's visit did. `lead` is filled only when a lead was
/// written; `reason` says why nothing was.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Visit {
    pub lead: Option<String>,
    pub company: Option<String>,
    pub reason: Option<String>,
}

/// A visitor arrives on a page. The address is checked as a business range,
/// the rules decide, and the provider is asked once. A miss and an answer
/// that is not a business are remembered, so the next view does not call
/// out. A switched-off channel, a rule that does not match, or a company
/// already known writes no lead and calls nobody.
pub async fn visit(
    ctx: &xlarge_platform::context::Ctx,
    ip: &str,
    page: &str,
    country: Option<&str>,
) -> Result<Visit> {
    let handle = ctx.handle();
    let address: std::net::IpAddr = ip
        .trim()
        .parse()
        .map_err(|_| AppError::new("crm.reveal_not_business").on_field("ip"))?;
    if egress::refused(address) {
        return Err(AppError::new("crm.reveal_not_business").on_field("ip"));
    }
    let settings = settings(handle).await?;
    if !settings.allows(country, page) {
        return Ok(Visit {
            lead: None,
            company: None,
            reason: Some("rule".into()),
        });
    }
    // A company found costs a credit, which partners keep, after what the
    // provider said is remembered here.
    ctx.refuse_read_only("partners", "crm.reveal_visitor")?;
    let reference = format!(
        "reveal:{}",
        hex::encode(aws_lc_rs::digest::digest(
            &aws_lc_rs::digest::SHA256,
            address.to_string().as_bytes()
        ))
    );
    let hash = reference.trim_start_matches("reveal:").to_string();
    let company = match cached(handle, &hash).await? {
        Some(company) => Some(company),
        None => {
            let address_text = address.to_string();
            let found = provider().lookup(&address_text).await?;
            // A business is kept as the provider said it. A miss, and an
            // answer that is not a business, are kept with business false
            // so the next view of this address does not call out.
            let stored = match &found {
                Some(company) if !company.name.trim().is_empty() => company.clone(),
                _ => Company {
                    name: MISSED.to_string(),
                    business: false,
                    ..Company::default()
                },
            };
            remember(handle, &hash, &stored).await?;
            found
        }
    };
    let Some(company) = company.filter(|company| company.name != MISSED) else {
        return Ok(Visit {
            lead: None,
            company: None,
            reason: Some("unknown".into()),
        });
    };
    if !company.business || company.name.trim().is_empty() {
        return Ok(Visit {
            lead: None,
            company: None,
            reason: Some("not_business".into()),
        });
    }
    if crate::mine::known(handle, &company.name, None).await? {
        return Ok(Visit {
            lead: None,
            company: Some(company.name),
            reason: Some("known".into()),
        });
    }
    // Already charged for this address: write the lead if the last try lost
    // it, and do not take the credit again.
    crate::mine::charge_once(handle, "reveal", &reference).await?;
    let mut note = Vec::new();
    if let Some(domain) = company.domain.as_deref().filter(|v| !v.trim().is_empty()) {
        note.push(format!("domain: {}", domain.trim()));
    }
    if let Some(sector) = company.sector.as_deref().filter(|v| !v.trim().is_empty()) {
        note.push(format!("sector: {}", sector.trim()));
    }
    if let Some(size) = company.size.as_deref().filter(|v| !v.trim().is_empty()) {
        note.push(format!("size: {}", size.trim()));
    }
    note.push(format!("page: {}", page.trim()));
    let lead = crate::pipeline::create(
        ctx,
        crate::model::NewLead {
            title: company.name.trim().to_string(),
            company: Some(company.name.trim().to_string()),
            source: Some("revealed".into()),
            note: Some(note.join(" · ")),
            ..Default::default()
        },
    )
    .await?;
    Ok(Visit {
        lead: Some(lead.id),
        company: Some(company.name),
        reason: None,
    })
}

/// What the owner sends to switch the channel on or off.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    pub open: bool,
    pub version: i64,
}

/// Turn the reveal channel on or off at the version the screen read.
pub async fn save(handle: &xlarge_platform::db::Handle, change: Change) -> Result<Settings> {
    let company = company::write_company(handle, None)?;
    let id = config_id(&company);
    handle
        .guarded(
            "LET $was = (SELECT * FROM type::record('crm_reveal', $id)
                 WHERE company_ref = type::record('company', $company))[0];
             IF ($was = NONE AND $version != 0) OR ($was != NONE AND $was.version != $version) {
                 THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('crm_reveal', $id) SET
                 company_ref = type::record('company', $company), open = $open,
                 version = ($was.version ?? 0) + 1;",
        )
        .bind("company", company)
        .bind("id", id)
        .bind("open", change.open)
        .bind("version", change.version)
        .run()
        .await?;
    settings(handle).await
}

/// A rule the owner adds. Empty country or page matches everything.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRule {
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

pub async fn add_rule(handle: &xlarge_platform::db::Handle, input: NewRule) -> Result<Rule> {
    let country = input
        .country
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_uppercase());
    if let Some(code) = &country
        && code.len() != 2
    {
        return Err(AppError::new("crm.reveal_rule").on_field("country"));
    }
    let page = input
        .page
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if page.as_ref().is_some_and(|value| value.len() > 200) {
        return Err(AppError::new("crm.reveal_rule").on_field("page"));
    }
    let id = xlarge_platform::ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('crm_reveal_rule', $id) SET
                 company_ref = type::record('company', $company),
                 country = $country, page = $page, enabled = $enabled;",
        )
        .bind("company", company)
        .bind("id", id.clone())
        .bind("country", country.unwrap_or_default())
        .bind("page", page.unwrap_or_default())
        .bind("enabled", input.enabled)
        .run()
        .await?;
    settings(handle)
        .await?
        .rules
        .into_iter()
        .find(|rule| rule.id == id)
        .ok_or_else(|| AppError::internal("crm.not_written"))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

async fn rule_company(handle: &xlarge_platform::db::Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_reveal_rule', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.reveal_rule").on_field("rule"))
}

pub async fn archive_rule(handle: &xlarge_platform::db::Handle, at: At) -> Result<Settings> {
    let company = rule_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $put = (UPDATE type::record('crm_reveal_rule', $id) SET enabled = false,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($put) = 0 {
                 THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("company", company)
        .bind("id", at.id)
        .bind("version", at.version)
        .run()
        .await?;
    settings(handle).await
}

/// What a visitor's reveal action sends.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asking {
    pub ip: String,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
}

pub async fn ask(ctx: &xlarge_platform::context::Ctx, input: Asking) -> Result<Visit> {
    visit(
        ctx,
        &input.ip,
        input.page.as_deref().unwrap_or("/"),
        input.country.as_deref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as ReplyAnswer, Deliver, Outgoing, Resolve};

    fn at(status: u16, body: &str, seen: Arc<Mutex<Vec<Outgoing>>>) -> RevealApi {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            seen.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(ReplyAnswer { status, body }) })
        });
        RevealApi::at(
            Egress::stand_in(resolve, send),
            DEFAULT_BASE,
            Some("k-1".into()),
        )
    }

    // turkish-on-purpose: the fake provider answer checks that company names pass through unchanged.
    #[tokio::test]
    async fn the_request_carries_the_address_and_the_key() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"company":{"name":"Acme Yazılım","domain":"acme.example","country":"TR","sector":"software","size":"11-50","business":true}}"#,
            seen.clone(),
        );
        let found = port.lookup("93.184.216.34").await?.expect("a company");
        assert_eq!(found.name, "Acme Yazılım");
        assert!(found.business);
        let calls = seen.lock().expect("seen");
        assert!(
            calls[0].url.contains("ip=93.184.216.34"),
            "{}",
            calls[0].url
        );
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
        let port = RevealApi::at(Egress::stand_in(resolve, send), DEFAULT_BASE, None);
        assert_eq!(
            port.lookup("93.184.216.34").await.expect_err("no key").code,
            "crm.reveal_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty(), "no call was made");
        Ok(())
    }

    #[tokio::test]
    async fn a_residential_answer_is_not_a_business() -> Result<()> {
        let port = at(
            200,
            r#"{"company":{"name":"A Home","business":false}}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        let found = port.lookup("93.184.216.34").await?.expect("an answer");
        assert!(!found.business);
        Ok(())
    }

    #[test]
    fn a_rule_decides_by_country_and_page() {
        let settings = Settings {
            open: true,
            version: 1,
            rules: vec![Rule {
                id: "one".into(),
                country: Some("tr".into()),
                page: Some("/pricing".into()),
                enabled: true,
                version: 1,
            }],
        };
        assert!(settings.allows(Some("TR"), "/pricing/plans"));
        assert!(!settings.allows(Some("DE"), "/pricing"));
        assert!(!settings.allows(Some("TR"), "/about"));
        assert!(
            !Settings {
                open: false,
                ..settings
            }
            .allows(Some("TR"), "/pricing")
        );
    }
}
