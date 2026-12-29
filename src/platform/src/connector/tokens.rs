//! A connector, and its tokens.

use base64::Engine;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{Principal, Role};
use crate::lending::Lent;

use super::{ACCESS_MINUTES, REFRESH_DAYS, scope_of};

/// One lending a connector holds, as it is kept on the connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct Held {
    pub id: String,
    pub rights: String,
}

/// One person's consent to one program.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Connector {
    pub id: String,
    pub person: String,
    pub client: String,
    pub name: String,
    pub redirect_host: String,
    /// The first lending it holds: its only one, for a connector agreed
    /// before scopes.
    pub lending: String,
    pub rights: String,
    /// Every lending it holds (spec 211): reading and each module it may
    /// write. None on a connector agreed before scopes, which holds
    /// `lending` alone.
    pub lendings: Option<Vec<Held>>,
    pub connected_at: DateTime<Utc>,
    pub disconnected_at: Option<DateTime<Utc>>,
    pub used_at: Option<DateTime<Utc>>,
    /// What the person was on the day they agreed ([`terms_of`]): the server's
    /// own to read, and no part of what a screen is told.
    #[serde(skip)]
    pub terms: Option<Vec<Held>>,
}

/// The terms stand on the connector in the list of its lendings, after them:
/// the list is written once and never again. Each is named by one of these
/// words where a lending has its id.
const FIELDS: &str = "record::id(id) AS id, person, client, name, redirect_host, lending, rights, \
                      lendings[WHERE id NOT IN ['given', 'role', 'added', 'lent', 'module']] AS lendings, \
                      lendings[WHERE id IN ['given', 'role', 'added', 'lent', 'module']] AS terms, \
                      connected_at, disconnected_at, used_at";

/// What a person is as they agree, kept with the connector: their role, each
/// permission added to it, the owner whose authority is lent to them and the
/// modules they are narrowed to. Who else may hold the session they agreed in
/// (`given`) is written beside these, in the transaction that reads it.
pub(super) fn terms_of(person: &Principal) -> Vec<Held> {
    let term = |id: &str, rights: &str| Held {
        id: id.into(),
        rights: rights.into(),
    };
    let mut terms = vec![term("role", person.role.as_str())];
    let added = person.added.iter().flatten();
    terms.extend(added.map(|permission| term("added", permission)));
    let lent = person.delegation.iter();
    terms.extend(lent.map(|held| term("lent", &held.owner)));
    let modules = person.modules.iter().flatten();
    terms.extend(modules.map(|module| term("module", module)));
    terms
}

/// What a connector holds at this request.
pub(crate) struct Holding {
    pub(crate) id: String,
    pub(crate) lent: Vec<Lent>,
    terms: Vec<Held>,
}

impl Holding {
    fn named<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> {
        let of_that_name = self.terms.iter().filter(move |term| term.id == id);
        of_that_name.map(|term| term.rights.as_str())
    }

    /// The agent is never more than its person was when they agreed, nor more
    /// than they are now. A connector with no terms was agreed to before they
    /// were written down; it ends when its person is given more
    /// (`identity::end_what_others_hold`), so what they are now is no more.
    pub(crate) fn narrow(&self, agent: &mut Principal) -> Result<()> {
        let Some(role) = self.named("role").next() else {
            return Ok(());
        };
        agent.role = agent.role.shared_with(role.parse()?);
        if let Some(added) = &mut agent.added {
            added.retain(|permission| self.named("added").any(|had| had == permission));
        }
        let lender = self.named("lent").next();
        agent.delegation = agent
            .delegation
            .take()
            .filter(|held| Some(held.owner.as_str()) == lender);
        if self.named("module").next().is_some() {
            let now = agent.modules.take();
            let had = self.named("module").map(str::to_string);
            agent.modules = Some(
                had.filter(|module| now.as_ref().is_none_or(|now| now.contains(module)))
                    .collect(),
            );
        }
        Ok(())
    }
}

impl Connector {
    /// Every lending it holds: the list, or the one a connector agreed before
    /// scopes holds.
    pub fn held(&self) -> Vec<Held> {
        match &self.lendings {
            Some(lendings) if !lendings.is_empty() => lendings.clone(),
            _ => vec![Held {
                id: self.lending.clone(),
                rights: self.rights.clone(),
            }],
        }
    }

    /// What it was granted, as the scopes a token response names.
    pub fn scope(&self) -> String {
        self.held()
            .iter()
            .map(|held| scope_of(&held.rights))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub(super) async fn one(handle: &Handle, id: &str) -> Result<Option<Connector>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM ONLY type::record('connector', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// What a connector's access token holds, read at every request: its
/// lendings and its terms. A connector disconnected, or one that
/// is not this person's, holds nothing.
pub(crate) async fn held(handle: &Handle, id: &str, person: &str) -> Result<Holding> {
    let found = one(handle, id)
        .await?
        .filter(|connector| connector.person == person && connector.disconnected_at.is_none())
        .ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
    // Best effort, and at most once in ten minutes, as a session's last use is.
    let touch = handle
        .conn()
        .query(
            "UPDATE type::record('connector', $id) SET used_at = time::now()
             WHERE used_at IS NONE OR used_at < time::now() - 10m",
        )
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check());
    if let Err(err) = touch {
        tracing::warn!(
            kind = err.kind_str(),
            code = %crate::error::map_database_error(&err).code,
            "could not record when a connector was last used"
        );
    }
    let lent = found
        .held()
        .into_iter()
        .map(|held| Lent {
            id: held.id,
            rights: held.rights,
        })
        .collect();
    Ok(Holding {
        id: found.id,
        lent,
        terms: found.terms.unwrap_or_default(),
    })
}

/// A person's connectors, newest first; an owner's, everybody's.
pub(super) async fn connectors(ctx: &Ctx) -> Result<Vec<Connector>> {
    let everybody = ctx.role() == Role::Owner;
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM connector
             WHERE $everybody OR person = $person
             ORDER BY connected_at DESC LIMIT 200"
        ))
        .bind(("everybody", everybody))
        .bind(("person", ctx.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// One connector: the person's own, or anybody's for an owner.
pub(super) async fn connected(ctx: &Ctx, id: &str) -> Result<Connector> {
    one(ctx.handle(), id)
        .await?
        .filter(|found| found.person == ctx.actor() || ctx.role() == Role::Owner)
        .ok_or_else(|| AppError::not_found("agent.no_such_connector"))
}

/// End a connector: its access tokens at once, its refresh tokens with them.
/// The person's own, or anybody's for an owner. The lending it held stays: the
/// person may have lent the same set elsewhere, and takes it back on its own.
pub(super) async fn disconnect(ctx: &Ctx, id: &str) -> Result<Connector> {
    let before = one(ctx.handle(), id)
        .await?
        .ok_or_else(|| AppError::not_found("agent.no_such_connector"))?;
    if before.person != ctx.actor() && ctx.role() != Role::Owner {
        return Err(AppError::not_found("agent.no_such_connector"));
    }
    ctx.remember(&before);
    ctx.handle()
        .guarded(
            "UPDATE type::record('connector', $id)
                 SET disconnected_at = disconnected_at ?? <datetime> $now;
             UPDATE oauth_refresh SET spent_at = <datetime> $now
                 WHERE connector = $id AND spent_at = NONE;",
        )
        .bind("id", id)
        .bind("now", ctx.now())
        .run()
        .await?;
    crate::identity::end_connector_sessions(ctx.handle(), id).await?;
    one(ctx.handle(), id)
        .await?
        .ok_or_else(|| AppError::internal("oauth.connector_not_written"))
}

/// What the token endpoint hands a program.
#[derive(Debug, Clone, Serialize)]
pub struct Tokens {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: i64,
    pub refresh_token: String,
    /// What the person granted, as scopes (RFC 6749 §5.1): it may be less
    /// than the program asked for.
    pub scope: String,
}

/// The S256 challenge a verifier makes (RFC 7636 §4.2).
pub fn challenge_of(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Whether a verifier is the one a challenge was made from (RFC 7636, S256).
pub fn verifies(verifier: &str, challenge: &str) -> bool {
    // 43 to 128 of the unreserved characters, as the RFC says a verifier is.
    let shaped = (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    if !shaped {
        return false;
    }
    let made = challenge_of(verifier);
    // Both public by the time they meet here; equal or not is all that is
    // asked, and in constant time anyway.
    made.len() == challenge.len()
        && made
            .bytes()
            .zip(challenge.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// A code, brought back by the program that asked for it, for its tokens.
///
/// Spent once: the code's row is written as spent in the same statement that
/// finds it unspent, so two exchanges at once collide on it and the one run
/// again finds it spent. Every refusal is the same `invalid_grant`, so a
/// wrong verifier tells nobody the code was right.
pub async fn exchange(
    handle: &Handle,
    code: &str,
    client: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<Tokens> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Spent {
        client: String,
        redirect_uri: String,
        challenge: String,
        connector: String,
    }
    let now = Utc::now();
    let mut done = handle
        .guarded(
            "LET $spent = (UPDATE oauth_code SET spent_at = <datetime> $now
                 WHERE code_hash = $hash AND spent_at = NONE AND expires_at > <datetime> $now
                 RETURN client, redirect_uri, challenge, connector);
             IF array::len($spent) = 0 {
                 THROW '{\"code\":\"oauth.invalid_grant\"}'
             };
             RETURN $spent[0];",
        )
        .bind("hash", crate::identity::digest_of(code))
        .bind("now", now)
        .run()
        .await?;
    let spent: Option<Spent> = done.answer()?;
    let spent = spent.ok_or_else(|| AppError::new("oauth.invalid_grant"))?;
    if spent.client != client
        || spent.redirect_uri != redirect_uri
        || !verifies(verifier, &spent.challenge)
    {
        return Err(AppError::new("oauth.invalid_grant"));
    }
    // A wrong verifier returns above and leaves the code spent. Only a failed
    // issue puts it back, so the same exchange can be tried again.
    match issue(handle, &spent.connector, client).await {
        Ok(tokens) => Ok(tokens),
        Err(err) => {
            handle
                .guarded(
                    "UPDATE oauth_code SET spent_at = NONE
                     WHERE code_hash = $hash AND spent_at = <datetime> $now",
                )
                .bind("hash", crate::identity::digest_of(code))
                .bind("now", now)
                .run()
                .await?;
            Err(err)
        }
    }
}

/// A refresh token, for the next access token and the next refresh token.
/// Spent once, the same way a code is.
pub async fn refresh(handle: &Handle, token: &str, client: &str) -> Result<Tokens> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Spent {
        connector: String,
        client: String,
    }
    let now = Utc::now();
    let mut done = handle
        .guarded(
            "LET $spent = (UPDATE oauth_refresh SET spent_at = <datetime> $now
                 WHERE token_hash = $hash AND spent_at = NONE AND expires_at > <datetime> $now
                 RETURN connector, client);
             IF array::len($spent) = 0 {
                 THROW '{\"code\":\"oauth.invalid_grant\"}'
             };
             RETURN $spent[0];",
        )
        .bind("hash", crate::identity::digest_of(token))
        .bind("now", now)
        .run()
        .await?;
    let spent: Option<Spent> = done.answer()?;
    let spent = spent.ok_or_else(|| AppError::new("oauth.invalid_grant"))?;
    if spent.client != client {
        return Err(AppError::new("oauth.invalid_grant"));
    }
    // A wrong client returns above and leaves the token spent. Only a failed
    // issue puts it back, so the same refresh can be tried again.
    match issue(handle, &spent.connector, client).await {
        Ok(tokens) => Ok(tokens),
        Err(err) => {
            handle
                .guarded(
                    "UPDATE oauth_refresh SET spent_at = NONE
                     WHERE token_hash = $hash AND spent_at = <datetime> $now",
                )
                .bind("hash", crate::identity::digest_of(token))
                .bind("now", now)
                .run()
                .await?;
            Err(err)
        }
    }
}

/// An access token and a refresh token for a connector that still holds.
async fn issue(handle: &Handle, connector: &str, client: &str) -> Result<Tokens> {
    let found = one(handle, connector)
        .await?
        .filter(|found| found.disconnected_at.is_none() && found.client == client)
        .ok_or_else(|| AppError::new("oauth.invalid_grant"))?;
    // The token carries the mark of the session its person agreed in.
    let terms = found.terms.iter().flatten();
    let mut mark = terms
        .filter(|term| term.id == "given")
        .map(|term| term.rights.as_str());
    let (access, _) = crate::identity::open_for_a_connector(
        handle,
        &found.person,
        &found.id,
        TimeDelta::minutes(ACCESS_MINUTES),
        mark.next_back(),
    )
    .await
    .map_err(|_| AppError::new("oauth.invalid_grant"))?;
    let (refresh, kept) = crate::identity::new_link_secret();
    handle
        .guarded(
            "CREATE type::record('oauth_refresh', $id) SET
                 token_hash = $kept, connector = $connector, client = $client,
                 expires_at = time::now() + <duration> $lasts;",
        )
        .bind("id", crate::ids::new_id())
        .bind("kept", &kept)
        .bind("connector", &found.id)
        .bind("client", client)
        .bind("lasts", format!("{REFRESH_DAYS}d"))
        .run()
        .await?;
    Ok(Tokens {
        access_token: access,
        token_type: "Bearer",
        expires_in: ACCESS_MINUTES * 60,
        refresh_token: refresh,
        scope: found.scope(),
    })
}

/// A header's value, undone from MCP's Base64 form when it is in it
/// (`=?base64?…?=`), so it can be compared with the body it mirrors.
pub fn header_value(value: &str) -> Option<String> {
    match value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
    {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        None => Some(value.to_string()),
    }
}
