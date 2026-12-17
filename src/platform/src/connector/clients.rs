//! A program, registering itself.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

use super::MOST_WAITING_CLIENTS;

/// A program that registered itself, as it is told it was.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// Whether an address is a loopback one, on which a program on somebody's
/// machine listens on whatever port it was given (RFC 8252).
pub fn is_loopback(uri: &str) -> bool {
    reqwest::Url::parse(uri).is_ok_and(|url| {
        url.scheme() == "http"
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    })
}

/// Whether an address may be one a program is sent back to: `https`, or
/// loopback `http`, with no fragment and no secret in it.
pub(super) fn may_be_sent_back_to(uri: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(uri) else {
        return false;
    };
    let scheme_fits = url.scheme() == "https" || is_loopback(uri);
    scheme_fits
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some()
        && uri.len() <= 500
}

/// Whether the address asked for is one the program registered: the same, or
/// for a loopback address the same but for its port, which a program on
/// somebody's machine draws anew each time (RFC 8252 §7.3).
pub fn sends_back_to(registered: &[String], asked: &str) -> bool {
    if registered.iter().any(|one| one == asked) {
        return true;
    }
    if !is_loopback(asked) {
        return false;
    }
    let portless = |uri: &str| {
        reqwest::Url::parse(uri).ok().map(|mut url| {
            let _ = url.set_port(None);
            url
        })
    };
    let Some(asked) = portless(asked) else {
        return false;
    };
    registered
        .iter()
        .filter(|one| is_loopback(one))
        .any(|one| portless(one).as_ref() == Some(&asked))
}

/// Register a program (RFC 7591). It is given an id and no secret. A
/// workspace keeps at most `MOST_WAITING_CLIENTS` waiting for anybody's
/// consent; one nobody consented to within a day is cleared by the server's
/// sweeper (`door::sweep`), never by a request, which clears no row that is
/// not its own (ADR 0014).
pub async fn register(handle: &Handle, name: &str, redirect_uris: &[String]) -> Result<Client> {
    let name = name.trim();
    let name = if name.is_empty() { "?" } else { name };
    if name.chars().count() > 80 {
        return Err(AppError::new("oauth.invalid_client_metadata").on_field("client_name"));
    }
    if redirect_uris.is_empty()
        || redirect_uris.len() > 5
        || !redirect_uris.iter().all(|uri| may_be_sent_back_to(uri))
    {
        return Err(AppError::new("oauth.invalid_redirect_uri").on_field("redirect_uris"));
    }
    let id = crate::ids::new_id().to_lowercase();
    let mut done = handle
        .guarded(
            "IF count(SELECT id FROM oauth_client WHERE used_at = NONE) >= $most {
                 THROW '{\"code\":\"oauth.too_many_clients\"}'
             };
             CREATE type::record('oauth_client', $id) SET
                 name = $name, redirect_uris = $uris;
             RETURN (SELECT record::id(id) AS id, name, redirect_uris, created_at
                     FROM ONLY type::record('oauth_client', $id));",
        )
        .bind("id", &id)
        .bind("name", name)
        .bind("uris", redirect_uris)
        .bind("most", MOST_WAITING_CLIENTS)
        .run()
        .await
        .map_err(|err| {
            if err.code == "oauth.too_many_clients" {
                AppError::too_many("oauth.too_many_clients")
            } else {
                err
            }
        })?;
    let client: Option<Client> = done.answer()?;
    client.ok_or_else(|| AppError::internal("oauth.client_not_written"))
}

/// A program, by the id it was given.
pub async fn client(handle: &Handle, id: &str) -> Result<Option<Client>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, redirect_uris, created_at
             FROM ONLY type::record('oauth_client', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}
