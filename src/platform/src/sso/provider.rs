// ─────────────────────────── the owner's provider ───────────────────────────

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::{Handle, TenantId};
use crate::egress::Egress;
use crate::error::{AppError, Result};

use super::*;

#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub(super) struct Row {
    pub(super) issuer: String,
    pub(super) client_id: String,
    name: String,
    pub(super) domains: Vec<String>,
    pub(super) authorization_endpoint: String,
    pub(super) token_endpoint: String,
    pub(super) jwks_uri: String,
    pub(super) auth_method: String,
    connected_at: DateTime<Utc>,
    version: i64,
}

/// The provider as a screen is shown it: never the secret, only whether one
/// is kept that this server can open.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub issuer: String,
    pub client_id: String,
    pub name: String,
    /// The domains, as the owner writes them: `acme.com, acme.co.uk`.
    pub domains: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    pub connected_at: DateTime<Utc>,
    pub version: i64,
}

/// What `identity.single_sign_on` answers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub provider: Option<Provider>,
    /// A secret is kept, and this server can open it.
    pub secret_set: bool,
    /// The server has a sealing key, so a secret can be kept at all.
    pub can_keep_a_secret: bool,
    /// What the owner gives the provider as the address to come back to,
    /// when the server knows it.
    pub return_address: Option<String>,
}

const ROW_FIELDS: &str = "issuer, client_id, name, domains, authorization_endpoint, \
     token_endpoint, jwks_uri, auth_method, connected_at, version";

pub(super) async fn row(handle: &Handle) -> Result<Option<Row>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {ROW_FIELDS} FROM type::record('sso_provider', 'the')"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct KeptSecret {
    sealed: String,
    key_id: String,
}

/// The client secret, opened, for the one call that needs it. `None` when
/// there is none, or when it was sealed under another server's key (a
/// restore): the owner enters it again.
pub(super) async fn secret(handle: &Handle) -> Result<Option<String>> {
    let mut found = handle
        .conn()
        .query("SELECT sealed, key_id FROM type::record('sso_secret', 'the')")
        .await
        .map_err(AppError::from)?;
    let kept: Option<KeptSecret> = found.take(0).map_err(AppError::from)?;
    let (Some(kept), Some(key)) = (kept, crate::second_step::key()) else {
        return Ok(None);
    };
    if kept.key_id != key.id() {
        return Ok(None);
    }
    String::from_utf8(key.open(&kept.sealed)?)
        .map(Some)
        .map_err(|_| AppError::internal("identity.sso_secret_unreadable"))
}

pub async fn shown(handle: &Handle, tenant: &TenantId) -> Result<Shown> {
    let provider = row(handle).await?.map(|row| Provider {
        domains: row.domains.join(", "),
        issuer: row.issuer,
        client_id: row.client_id,
        name: row.name,
        authorization_endpoint: row.authorization_endpoint,
        token_endpoint: row.token_endpoint,
        jwks_uri: row.jwks_uri,
        connected_at: row.connected_at,
        version: row.version,
    });
    Ok(Shown {
        provider,
        secret_set: secret(handle).await?.is_some(),
        can_keep_a_secret: crate::second_step::key().is_some(),
        return_address: return_address(tenant),
    })
}

/// The button's name, for the sign-in screen: only where a sign-in could
/// finish — a provider connected, its secret one this server opens, and an
/// address to come back to.
pub async fn offered(handle: &Handle, tenant: &TenantId) -> Result<Option<String>> {
    let Some(row) = row(handle).await? else {
        return Ok(None);
    };
    if return_address(tenant).is_none() || secret(handle).await?.is_none() {
        return Ok(None);
    }
    Ok(Some(row.name))
}

/// What an owner sends to connect a provider, or to change it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Connecting {
    issuer: String,
    client_id: String,
    /// Named so the registry's redaction hides it from every hook and from
    /// the chain (`registry::SECRETS`).
    #[serde(default)]
    client_secret: Option<String>,
    name: String,
    domains: String,
    #[serde(default)]
    version: Option<i64>,
}

/// The provider's published configuration, as much of it as is used.
#[derive(Debug, Deserialize)]
struct Discovered {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

/// The domains an owner wrote, each checked: `acme.com, acme.co.uk`.
pub(super) fn domains_of(written: &str) -> Result<Vec<String>> {
    let wrong = |domain: &str| {
        AppError::new("identity.sso_bad_domain")
            .with("domain", domain)
            .on_field("domains")
    };
    let mut domains: Vec<String> = Vec::new();
    for domain in written
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|domain| domain.trim().trim_start_matches('@').to_lowercase())
        .filter(|domain| !domain.is_empty())
    {
        let labels: Vec<&str> = domain.split('.').collect();
        let fits = domain.len() <= 253
            && labels.len() >= 2
            && labels.iter().all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            });
        if !fits {
            return Err(wrong(&domain));
        }
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    if domains.is_empty() {
        return Err(AppError::new("identity.sso_no_domain").on_field("domains"));
    }
    if domains.len() > MOST_DOMAINS {
        return Err(AppError::new("identity.sso_too_many_domains")
            .with("most", MOST_DOMAINS)
            .on_field("domains"));
    }
    Ok(domains)
}

/// Read the provider's published configuration, through the egress check.
async fn discover(egress: &Egress, issuer: &str) -> Result<Discovered> {
    let not_read = || AppError::new("identity.sso_not_discovered").on_field("issuer");
    let url = [
        issuer.trim_end_matches('/'),
        "/.well-known/openid-configuration",
    ]
    .concat();
    let answer = egress
        .call(
            "GET",
            &url,
            vec![("accept".into(), "application/json".into())],
            Vec::new(),
        )
        .await
        .map_err(|err| err.on_field("issuer"))?;
    if answer.status != 200 {
        tracing::info!(
            status = answer.status,
            "a provider's configuration was not served"
        );
        return Err(not_read());
    }
    let found: Discovered = serde_json::from_slice(&answer.body).map_err(|_| not_read())?;
    // The document names the issuer it is for, and it is the one the owner
    // typed, character for character (OpenID Connect Discovery 4.3).
    if found.issuer != issuer {
        return Err(AppError::new("identity.sso_issuer_differs")
            .with("found", found.issuer)
            .on_field("issuer"));
    }
    for endpoint in [
        &found.authorization_endpoint,
        &found.token_endpoint,
        &found.jwks_uri,
    ] {
        crate::egress::check_https(endpoint).map_err(|err| err.on_field("issuer"))?;
    }
    Ok(found)
}

/// Connect the workspace's provider, or change it. Answers it as a screen is
/// shown it.
pub(super) async fn connect(
    handle: &Handle,
    tenant: &TenantId,
    asked: Connecting,
) -> Result<Shown> {
    let key = crate::second_step::key().ok_or_else(|| AppError::new("identity.sso_no_key"))?;
    if return_address(tenant).is_none() {
        return Err(AppError::new("identity.sso_no_address"));
    }
    let issuer = asked.issuer.trim().to_string();
    crate::egress::check_https(&issuer).map_err(|err| err.on_field("issuer"))?;
    let client_id = asked.client_id.trim().to_string();
    if client_id.is_empty() || client_id.len() > 200 || client_id.contains(char::is_whitespace) {
        return Err(AppError::new("identity.sso_bad_client_id").on_field("clientId"));
    }
    let name = asked.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(AppError::new("identity.sso_bad_name")
            .with("most", 40)
            .on_field("name"));
    }
    let domains = domains_of(&asked.domains)?;

    let previous = row(handle).await?;
    // Another provider, or another client at it, is a new trust: its secret
    // is given again, and the accounts bound to the old one are let go.
    let same_client = previous
        .as_ref()
        .is_some_and(|row| row.issuer == issuer && row.client_id == client_id);
    let sealed = match asked.client_secret.as_deref().map(str::trim) {
        Some(secret) if !secret.is_empty() => {
            if secret.len() > 500 || secret.contains(char::is_whitespace) {
                return Err(AppError::new("identity.sso_bad_secret").on_field("clientSecret"));
            }
            Some(key.seal(secret.as_bytes())?)
        }
        _ => {
            if !same_client || secret(handle).await?.is_none() {
                return Err(AppError::new("identity.sso_needs_secret").on_field("clientSecret"));
            }
            None
        }
    };

    let found = discover(&crate::egress::current(), &issuer).await?;
    let methods = found
        .token_endpoint_auth_methods_supported
        .unwrap_or_default();
    // The standard's default is `basic`; a provider that lists only `post`
    // is spoken to that way.
    let auth_method = if !methods.is_empty()
        && !methods.iter().any(|m| m == "client_secret_basic")
        && methods.iter().any(|m| m == "client_secret_post")
    {
        "post"
    } else {
        "basic"
    };

    handle
        .guarded(
            "LET $was = type::record('sso_provider', 'the').*;
             IF $was != NONE AND $version != $was.version {
                 THROW '{\"code\":\"identity.sso_stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('sso_provider', 'the') SET
                 issuer = $issuer, client_id = $client_id, name = $name, domains = $domains,
                 authorization_endpoint = $authorization_at, token_endpoint = $token_at,
                 jwks_uri = $jwks_at, auth_method = $method, connected_at = time::now(),
                 version = ($was.version ?? 0) + 1;
             IF $sealed {
                 UPSERT type::record('sso_secret', 'the') SET
                     sealed = $sealed, key_id = $key_id, set_at = time::now()
             };
             IF $same = false { DELETE sso_binding };",
        )
        .bind("version", asked.version)
        .bind("issuer", &issuer)
        .bind("client_id", &client_id)
        .bind("name", &name)
        .bind("domains", &domains)
        // `$token` is the database's own name, which a query cannot bind.
        .bind("authorization_at", &found.authorization_endpoint)
        .bind("token_at", &found.token_endpoint)
        .bind("jwks_at", &found.jwks_uri)
        .bind("method", auth_method)
        .bind("sealed", sealed)
        .bind("key_id", key.id())
        .bind("same", same_client)
        .run()
        .await?;
    shown(handle, tenant).await
}

/// Take the provider away, with its secret and every account's binding to
/// it. Passwords and codes still open the workspace, as they did all along
/// (spec 074, question 2).
pub(super) async fn disconnect(handle: &Handle, tenant: &TenantId) -> Result<Shown> {
    handle
        .guarded(
            "DELETE type::record('sso_provider', 'the');
             DELETE type::record('sso_secret', 'the');
             DELETE sso_binding;",
        )
        .run()
        .await?;
    shown(handle, tenant).await
}
