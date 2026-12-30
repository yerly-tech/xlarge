//! Company data through a port this module owns (spec 192, ADR 0050).
//!
//! A partner's name, tax number and address are filled from a registry by a
//! person asking for it, never in the background. The first adapter is a small
//! client of a company registry named by an operator; a test wires a fake and
//! opens no socket. Without a key nothing is called at all.
//!
//! Three answers are kept apart: a hit (`Some`), a miss (`None`) and a refusal
//! (an error). A miss is not an empty company, and a refusal is not a miss.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::Deserialize;
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// What a person has to look a company up by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A Turkish tax number, digits only.
    TaxNumber(String),
    /// The company's name.
    Name(String),
    /// The domain of an e-mail address (`acme.example`), which the registry
    /// may know even when the name is spelled differently.
    Domain(String),
}

/// What the registry knows of a company.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Found {
    pub name: String,
    pub tax_number: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
}

/// Look one company up. The future is boxed so the host can hold one
/// implementation behind a function pointer, as every other port does.
pub trait Lookup: Send + Sync {
    /// A host adapter can be ready without the built-in registry's key.
    fn available(&self) -> bool {
        true
    }

    fn lookup<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Found>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Lookup> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Lookup) {
    let _ = PORT.set(port);
}

/// The wired port, or the registry adapter this build carries.
pub fn lookup() -> Box<dyn Lookup> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(Registry::new()),
    }
}

struct Ref(&'static dyn Lookup);

impl Lookup for Ref {
    fn available(&self) -> bool {
        self.0.available()
    }

    fn lookup<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Found>>> + Send + 'a>> {
        self.0.lookup(asked)
    }
}

/// The registry's address, and the key an operator typed for it.
pub const BASE: &str = "XLARGE_COMPANY_DATA";
pub const KEY: &str = "XLARGE_COMPANY_DATA_KEY";
pub const DEFAULT_BASE: &str = "https://company-data.example";

/// A company registry reached over the product's own egress. The answer is a
/// JSON object `{ "company": { ... } }`; a `404` is a miss and anything else
/// outside `2xx` is a refusal.
pub struct Registry {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl Registry {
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

    fn required_key(&self) -> Result<&str> {
        self.key
            .as_deref()
            .ok_or_else(|| AppError::new("partners.company_data_no_key"))
    }

    async fn ask(&self, asked: &Asked) -> Result<Option<Found>> {
        let key = self.required_key()?;
        let (name, value) = match asked {
            Asked::TaxNumber(value) => ("tax_number", value),
            Asked::Name(value) => ("name", value),
            Asked::Domain(value) => ("domain", value),
        };
        let url = format!("{}/companies?{}={}", self.base, name, encode(value));
        let answer = self
            .egress
            .call(
                "GET",
                &url,
                vec![
                    ("accept".into(), "application/json".into()),
                    ("authorization".into(), format!("Bearer {key}")),
                    // A generic name: this product never sends a person's own.
                    ("user-agent".into(), "xlarge-erp".into()),
                ],
                Vec::new(),
            )
            .await?;
        if answer.status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&answer.status) {
            return Err(AppError::new("partners.company_data_refused")
                .with("status", answer.status.to_string()));
        }
        let answer: Answer = serde_json::from_slice(&answer.body)
            .map_err(|_| AppError::new("partners.company_data_bad_answer"))?;
        let company = answer.company;
        if company.name.trim().is_empty() {
            return Err(AppError::new("partners.company_data_bad_answer"));
        }
        Ok(Some(Found {
            name: company.name,
            tax_number: company.tax_number,
            address: company.address,
            city: company.city,
            country: company.country,
        }))
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Lookup for Registry {
    fn available(&self) -> bool {
        self.required_key().is_ok()
    }

    fn lookup<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Found>>> + Send + 'a>> {
        Box::pin(async move { self.ask(asked).await })
    }
}

#[derive(Deserialize)]
struct Answer {
    company: Company,
}

#[derive(Deserialize)]
struct Company {
    name: String,
    #[serde(default)]
    tax_number: Option<String>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    city: Option<String>,
    #[serde(default)]
    country: Option<String>,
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

/// The domain of an e-mail address, if it has one. `None` for a malformed
/// address, so the caller falls back to the name rather than asking the
/// registry about a box somebody typed badly.
pub fn domain_of(email: &str) -> Option<String> {
    let (_, domain) = email.trim().rsplit_once('@')?;
    let domain = domain.trim().trim_end_matches('.').to_string();
    (!domain.is_empty() && domain.contains('.')).then_some(domain)
}

/// What a person sends to fill one partner: which one, and the version they
/// read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filling {
    pub id: String,
    pub version: i64,
}

pub(crate) fn fill_control(card: &mut serde_json::Value, port: &dyn Lookup) {
    card["canFill"] = port.available().into();
}

/// Fill one partner from the registry, at the version this person read.
///
/// The lookup uses the tax number already on the partner, then the domain of
/// its e-mail address, then its name. The wallet is charged before the
/// registry is asked, so an empty wallet makes no call. A miss, a refusal or
/// a write that does not land gives those credits back: nothing is kept for a
/// card that did not change.
pub async fn fill(
    handle: &xlarge_platform::db::Handle,
    id: &str,
    version: i64,
) -> Result<crate::model::Partner> {
    let partner = crate::actions::get(handle, id).await?;
    if partner.version != version {
        return Err(AppError::new("partners.stale").on_field("version"));
    }
    let name = partner.name.trim().to_string();
    let tax_number = partner
        .tax_number
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let domain = partner
        .email
        .as_deref()
        .and_then(domain_of)
        .filter(|_| tax_number.is_none());
    let asked = match (tax_number, domain, name.is_empty()) {
        (Some(tax), _, _) => Asked::TaxNumber(tax.to_string()),
        (None, Some(domain), _) => Asked::Domain(domain),
        (None, None, false) => Asked::Name(name),
        (None, None, true) => {
            return Err(AppError::new("partners.company_needs_a_name").on_field("name"));
        }
    };
    let owed = crate::credits::cost_of("enrichment")?;
    crate::credits::charge(handle, "enrichment", Some("company_data")).await?;
    let found = match lookup().lookup(&asked).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return Err(give_back(
                handle,
                owed,
                AppError::new("partners.company_not_found").with(
                    "query",
                    match &asked {
                        Asked::TaxNumber(value) | Asked::Name(value) | Asked::Domain(value) => {
                            value.clone()
                        }
                    },
                ),
            )
            .await);
        }
        Err(err) => return Err(give_back(handle, owed, err).await),
    };
    match crate::actions::update(
        handle,
        id,
        crate::model::PartnerEdit {
            version,
            name: Some(found.name),
            tax_number: found.tax_number.map(Some),
            address: found.address.map(Some),
            city: found.city.map(Some),
            country: found
                .country
                .map(|code| code.trim().to_ascii_uppercase())
                .filter(|code| code.len() == 2)
                .map(Some),
            ..Default::default()
        },
    )
    .await
    {
        Ok(partner) => Ok(partner),
        Err(err) => Err(give_back(handle, owed, err).await),
    }
}

/// The charge did not buy a write. Put the credits back, then answer with the
/// reason the fill stopped. A refund that itself fails is the answer, because
/// the credits are then still gone.
async fn give_back(handle: &xlarge_platform::db::Handle, owed: i64, err: AppError) -> AppError {
    match crate::credits::refund(handle, owed, Some("company_data")).await {
        Ok(_) => err,
        Err(refund_err) => refund_err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer, Deliver, Outgoing, Resolve};

    fn at(status: u16, body: &str, seen: Arc<Mutex<Vec<Outgoing>>>) -> Registry {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            seen.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(Answer { status, body }) })
        });
        Registry::at(
            Egress::stand_in(resolve, send),
            DEFAULT_BASE,
            Some("k-1".into()),
        )
    }

    #[tokio::test]
    async fn the_request_carries_the_tax_number_and_the_key() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        // turkish-on-purpose: the registry's address must retain its original spelling.
        let port = at(
            200,
            r#"{"company":{"name":"Acme Kimya","tax_number":"0010000009","address":"Atatürk Bulvarı 1","city":"Ankara","country":"TR"}}"#,
            seen.clone(),
        );
        let found = port
            .lookup(&Asked::TaxNumber("0010000009".into()))
            .await?
            .expect("a company");
        assert_eq!(found.name, "Acme Kimya");
        assert_eq!(found.city.as_deref(), Some("Ankara"));
        let calls = seen.lock().expect("seen");
        assert_eq!(calls[0].method, "GET");
        assert!(
            calls[0].url.contains("tax_number=0010000009"),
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
    async fn a_404_is_a_miss_and_a_refusal_is_an_error() -> Result<()> {
        let missing = at(404, "{}", Arc::new(Mutex::new(Vec::new())));
        assert!(
            missing
                .lookup(&Asked::Name("Nowhere".into()))
                .await?
                .is_none()
        );
        let refused = at(403, "{}", Arc::new(Mutex::new(Vec::new())));
        assert_eq!(
            refused
                .lookup(&Asked::Name("Acme".into()))
                .await
                .expect_err("a refusal")
                .code,
            "partners.company_data_refused"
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
                Ok(Answer {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })
        });
        let port = Registry::at(Egress::stand_in(resolve, send), DEFAULT_BASE, None);
        let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/partner.toml"))
            .expect("valid screen");
        let button = screen
            .components
            .iter()
            .find(|c| c.id == "fill_from_company")
            .expect("matching component");
        let path = button.properties["when"].as_str().expect("text value");
        for (lookup, ready) in [(&port, false), (&at(200, "{}", seen.clone()), true)] {
            let mut card = serde_json::json!({});
            fill_control(&mut card, lookup);
            assert_eq!(
                serde_json::json!({"partner":card}).pointer(path),
                Some(&serde_json::json!(ready))
            );
        }
        assert_eq!(
            port.lookup(&Asked::Name("Acme".into()))
                .await
                .expect_err("no key")
                .code,
            "partners.company_data_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty(), "no call was made");
        Ok(())
    }

    #[tokio::test]
    async fn a_bad_answer_is_not_a_company() -> Result<()> {
        let port = at(
            200,
            "{\"company\":{\"name\":\"\"}}",
            Arc::new(Mutex::new(Vec::new())),
        );
        assert_eq!(
            port.lookup(&Asked::Name("Acme".into()))
                .await
                .expect_err("a bad answer")
                .code,
            "partners.company_data_bad_answer"
        );
        Ok(())
    }
}
