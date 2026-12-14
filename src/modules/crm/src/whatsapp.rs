//! WhatsApp on the lead and the deal (spec 175), first task: the owner's
//! switch and the sealed secrets.
//!
//! The owner turns the channel on (`crm.admin`), names this server's public
//! `https` address, and gives the phone number id, the access token, the App
//! Secret and the verify token. The tokens and the secret are sealed under
//! the server's sealing key (spec 033, spec 074) in a row no takeout carries
//! (`door::KEPT_OUT`), and nothing ever answers them back. A server with no
//! sealing key offers no connection. Off by default; empty calls nobody.
//!
//! This file does not call Meta. The inbound door is `inbound`: it checks the
//! signature over the raw bytes and writes through the registry. A person's
//! reply is `thread`: it posts through the egress guard with `connection`,
//! and only after the 24-hour window has been checked.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::second_step;

const SETTINGS_FIELDS: &str = "record::id(company_ref ?? type::record('company', 'the')) AS company_ref, open, public_url, phone_number_id, version";

/// The longest a secret the owner pastes may be. Meta's access token is the
/// long one; the App Secret and verify token sit well under this.
const MOST_SECRET: usize = 2000;
const MOST_PHONE: usize = 32;
const MOST_URL: usize = 500;

/// What the Graph API version every send posts to. One constant: the path is
/// `graph.facebook.com/<version>/<phone number id>/messages`.
pub const GRAPH_VERSION: &str = "v27.0";

/// Meta's rate table, linked from the setup screen. The screen quotes no
/// figure of its own.
pub const RATES_URL: &str =
    "https://developers.facebook.com/documentation/business-messaging/whatsapp/pricing";

/// What the screen is shown: never a token or a secret, only whether one is
/// kept that this server can open.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    /// The owner's switch. Off until they turn it on.
    pub open: bool,
    pub public_url: Option<String>,
    pub phone_number_id: Option<String>,
    pub token_set: bool,
    pub app_secret_set: bool,
    pub verify_token_set: bool,
    /// The server has a sealing key, so a secret can be kept at all.
    pub can_keep_a_secret: bool,
    /// Meta's own rate table, linked from the screen. A constant, never a
    /// figure of ours: Meta can change the rates every quarter.
    pub rates_url: String,
    pub version: i64,
}

/// The opened connection later tasks send and receive with. `None` from
/// `connection` when the switch is off, a secret cannot be opened, or a
/// field is empty: empty calls nobody.
pub struct Connection {
    pub company: String,
    pub public_url: String,
    pub phone_number_id: String,
    pub token: String,
    pub app_secret: String,
    pub verify_token: String,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("public_url", &self.public_url)
            .field("phone_number_id", &self.phone_number_id)
            .field("token", &"[redacted]")
            .field("app_secret", &"[redacted]")
            .field("verify_token", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Row {
    company_ref: String,
    open: bool,
    public_url: Option<String>,
    phone_number_id: Option<String>,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    sealed_token: String,
    sealed_app_secret: String,
    sealed_verify: String,
    key_id: String,
}

struct Opened {
    token: String,
    app_secret: String,
    verify_token: String,
}

/// What the owner sends to turn the channel on or change it.
///
/// The three secrets are named so the registry's redaction hides them from
/// every hook and from the chain (`registry::SECRETS`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    #[serde(default)]
    open: bool,
    #[serde(default)]
    public_url: Option<String>,
    #[serde(default)]
    phone_number_id: Option<String>,
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    app_secret: Option<String>,
    #[serde(default)]
    verify_token: Option<String>,
    #[serde(default)]
    version: Option<i64>,
}

fn current_company(handle: &Handle) -> String {
    handle
        .company_scope()
        .current
        .unwrap_or_else(|| "the".to_string())
}

async fn row(handle: &Handle, company: &str) -> Result<Option<Row>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SETTINGS_FIELDS} FROM type::record('crm_whatsapp', $company)
             WHERE {READ_IN_REF}"
        ))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn kept(handle: &Handle, company: &str) -> Result<Option<Kept>> {
    company::write_company(handle, Some(company))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT sealed_token, sealed_app_secret, sealed_verify, key_id
             FROM type::record('crm_whatsapp_secret', $company)
             WHERE {READ_IN_REF}"
        ))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn open_kept(kept: &Kept) -> Result<Option<Opened>> {
    let Some(key) = second_step::key() else {
        return Ok(None);
    };
    if kept.key_id != key.id() {
        return Ok(None);
    }
    let token = String::from_utf8(key.open(&kept.sealed_token)?)
        .map_err(|_| AppError::internal("crm.whatsapp_unreadable"))?;
    let app_secret = String::from_utf8(key.open(&kept.sealed_app_secret)?)
        .map_err(|_| AppError::internal("crm.whatsapp_unreadable"))?;
    let verify_token = String::from_utf8(key.open(&kept.sealed_verify)?)
        .map_err(|_| AppError::internal("crm.whatsapp_unreadable"))?;
    Ok(Some(Opened {
        token,
        app_secret,
        verify_token,
    }))
}

async fn opened(handle: &Handle, company: &str) -> Result<Option<Opened>> {
    let Some(kept) = kept(handle, company).await? else {
        return Ok(None);
    };
    open_kept(&kept)
}

fn empty() -> Shown {
    Shown {
        open: false,
        public_url: None,
        phone_number_id: None,
        token_set: false,
        app_secret_set: false,
        verify_token_set: false,
        can_keep_a_secret: second_step::key().is_some(),
        rates_url: RATES_URL.to_string(),
        version: 0,
    }
}

/// The channel as a screen is shown it: never a token or a secret.
pub async fn shown(handle: &Handle) -> Result<Shown> {
    let company = current_company(handle);
    let Some(row) = row(handle, &company).await? else {
        return Ok(empty());
    };
    let opened = opened(handle, &company).await?;
    let set = opened.is_some();
    Ok(Shown {
        open: row.open,
        public_url: row.public_url,
        phone_number_id: row.phone_number_id,
        token_set: set,
        app_secret_set: set,
        verify_token_set: set,
        can_keep_a_secret: second_step::key().is_some(),
        rates_url: RATES_URL.to_string(),
        version: row.version,
    })
}

/// The opened connection, when the switch is on and every secret opens on
/// this server. Empty, off, or a server with no sealing key: nobody is
/// called.
pub async fn connection(handle: &Handle) -> Result<Option<Connection>> {
    let company = current_company(handle);
    connection_in(handle, &company).await
}

pub async fn connection_in(handle: &Handle, company: &str) -> Result<Option<Connection>> {
    let Some(row) = row(handle, company).await? else {
        return Ok(None);
    };
    if !row.open {
        return Ok(None);
    }
    let Some(public_url) = row.public_url.filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    let Some(phone_number_id) = row.phone_number_id.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let Some(opened) = opened(handle, company).await? else {
        return Ok(None);
    };
    Ok(Some(Connection {
        company: row.company_ref,
        public_url,
        phone_number_id,
        token: opened.token,
        app_secret: opened.app_secret,
        verify_token: opened.verify_token,
    }))
}

/// Every open connection this request may read, in company order. Empty,
/// switched off, or a server with no sealing key: omitted.
pub async fn connections(handle: &Handle) -> Result<Vec<Connection>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SETTINGS_FIELDS} FROM crm_whatsapp
             WHERE open = true AND {READ_IN_REF}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Row> = found.take(0).map_err(AppError::from)?;
    rows.sort_by(|left, right| left.company_ref.cmp(&right.company_ref));
    let mut out = Vec::new();
    for row in rows {
        let Some(public_url) = row.public_url.filter(|url| !url.is_empty()) else {
            continue;
        };
        let Some(phone_number_id) = row.phone_number_id.filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(opened) = opened(handle, &row.company_ref).await? else {
            continue;
        };
        out.push(Connection {
            company: row.company_ref,
            public_url,
            phone_number_id,
            token: opened.token,
            app_secret: opened.app_secret,
            verify_token: opened.verify_token,
        });
    }
    Ok(out)
}

fn typed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn a_secret(value: &str, field: &str, bad: &'static str) -> Result<()> {
    if value.len() > MOST_SECRET || value.contains(char::is_whitespace) {
        return Err(AppError::new(bad).on_field(field));
    }
    Ok(())
}

fn a_phone(value: &str) -> Result<String> {
    if value.is_empty() || value.len() > MOST_PHONE || !value.bytes().all(|c| c.is_ascii_digit()) {
        return Err(AppError::new("crm.whatsapp_bad_phone").on_field("phoneNumberId"));
    }
    Ok(value.to_string())
}

fn a_public_url(value: &str) -> Result<String> {
    let url = value.trim().trim_end_matches('/').to_string();
    if url.is_empty() || url.len() > MOST_URL {
        return Err(AppError::new("crm.whatsapp_bad_address").on_field("publicUrl"));
    }
    xlarge_platform::egress::check_https(&url).map_err(|err| err.on_field("publicUrl"))?;
    Ok(url)
}

/// Turn the channel on or off, and keep the secrets sealed. Answers it as a
/// screen is shown it.
pub async fn set(handle: &Handle, asked: Setting) -> Result<Shown> {
    let company = company::write_company(handle, None)?;
    let key = second_step::key().ok_or_else(|| AppError::new("crm.whatsapp_no_key"))?;

    let public_url = typed(asked.public_url.as_deref())
        .map(a_public_url)
        .transpose()?;
    let phone_number_id = typed(asked.phone_number_id.as_deref())
        .map(a_phone)
        .transpose()?;

    let access = typed(asked.access_token.as_deref());
    let app_secret = typed(asked.app_secret.as_deref());
    let verify = typed(asked.verify_token.as_deref());
    if let Some(value) = access {
        a_secret(value, "accessToken", "crm.whatsapp_bad_token")?;
    }
    if let Some(value) = app_secret {
        a_secret(value, "appSecret", "crm.whatsapp_bad_secret")?;
    }
    if let Some(value) = verify {
        a_secret(value, "verifyToken", "crm.whatsapp_bad_verify")?;
    }

    let previous = opened(handle, &company).await?;
    let has = |typed: Option<&str>, kept: bool| typed.is_some() || kept;
    let token_ok = has(access, previous.as_ref().is_some());
    let secret_ok = has(app_secret, previous.as_ref().is_some());
    let verify_ok = has(verify, previous.as_ref().is_some());

    if asked.open {
        if public_url.is_none() {
            return Err(AppError::new("crm.whatsapp_no_address").on_field("publicUrl"));
        }
        if phone_number_id.is_none() {
            return Err(AppError::new("crm.whatsapp_no_phone").on_field("phoneNumberId"));
        }
        if !token_ok {
            return Err(AppError::new("crm.whatsapp_needs_token").on_field("accessToken"));
        }
        if !secret_ok {
            return Err(AppError::new("crm.whatsapp_needs_secret").on_field("appSecret"));
        }
        if !verify_ok {
            return Err(AppError::new("crm.whatsapp_needs_verify").on_field("verifyToken"));
        }
    }

    // First time on, all three are typed. Later, empty keeps the one kept.
    // Sealed together so a restore under another key asks for all three.
    let sealed = if access.is_some() || app_secret.is_some() || verify.is_some() {
        let token = match access {
            Some(value) => value.to_string(),
            None => previous
                .as_ref()
                .map(|kept| kept.token.clone())
                .ok_or_else(|| AppError::new("crm.whatsapp_needs_token").on_field("accessToken"))?,
        };
        let app = match app_secret {
            Some(value) => value.to_string(),
            None => previous
                .as_ref()
                .map(|kept| kept.app_secret.clone())
                .ok_or_else(|| AppError::new("crm.whatsapp_needs_secret").on_field("appSecret"))?,
        };
        let verify_token = match verify {
            Some(value) => value.to_string(),
            None => previous
                .as_ref()
                .map(|kept| kept.verify_token.clone())
                .ok_or_else(|| {
                    AppError::new("crm.whatsapp_needs_verify").on_field("verifyToken")
                })?,
        };
        Some((
            key.seal(token.as_bytes())?,
            key.seal(app.as_bytes())?,
            key.seal(verify_token.as_bytes())?,
            key.id().to_string(),
        ))
    } else {
        None
    };

    let (sealed_access, sealed_app, sealed_verify, key_id) = match sealed {
        Some((a, b, c, id)) => (Some(a), Some(b), Some(c), Some(id)),
        None => (None, None, None, None),
    };

    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $was = (SELECT * FROM type::record('crm_whatsapp', $company)
                 WHERE {READ_IN_REF})[0];
             IF $was != NONE AND $version != $was.version {{
                 THROW '{{\"code\":\"crm.stale\",\"field\":\"version\"}}'
             }};
             UPSERT type::record('crm_whatsapp', $company) SET
                 company_ref = type::record('company', $company),
                 open = $open,
                 public_url = $public_url,
                 phone_number_id = $phone_number_id,
                 version = ($was.version ?? 0) + 1;
             IF $sealed_access {{
                 UPSERT type::record('crm_whatsapp_secret', $company) SET
                     company_ref = type::record('company', $company),
                     sealed_token = $sealed_access,
                     sealed_app_secret = $sealed_app,
                     sealed_verify = $sealed_verify,
                     key_id = $key_id,
                     set_at = time::now()
             }};",
        ))
        .bind("company", company)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("version", asked.version)
        .bind("open", asked.open)
        .bind("public_url", public_url)
        .bind("phone_number_id", phone_number_id)
        .bind("sealed_access", sealed_access)
        .bind("sealed_app", sealed_app)
        .bind("sealed_verify", sealed_verify)
        .bind("key_id", key_id)
        .run()
        .await?;
    shown(handle).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_number_id_is_digits() {
        assert_eq!(
            a_phone("123456789012345").expect("digits"),
            "123456789012345"
        );
        for wrong in ["", "12a", "+123", " 1", "1 2"] {
            assert!(a_phone(wrong).is_err(), "{wrong}");
        }
    }
}
