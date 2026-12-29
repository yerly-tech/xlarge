//! A request for a person's consent.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

use super::actions::ById;
use super::clients::{Client, client, is_loopback};
use super::setting::{is_open, setting};
use super::tokens::{Connector, Held, one};
use super::{CODE_SECONDS, READ_SCOPE, READING, REQUEST_MINUTES, WRITE_SCOPE, rights_of, scope_of};

/// What a program asked for, checked: a code, for this program, sent back to
/// an address it registered, with a PKCE challenge made with SHA-256.
#[derive(Debug, Clone)]
pub struct Asked {
    pub client: String,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub challenge: String,
    /// The origin the request reached this workspace at: who the program is
    /// told answered (RFC 9207), as its metadata named it.
    pub issuer: String,
    /// The scopes it asked for, checked (`asked_scopes`).
    pub scopes: Vec<String>,
}

/// Keep a request for its person, for ten minutes. Its id is all the browser
/// carries to the consent screen.
pub async fn ask(handle: &Handle, asked: &Asked) -> Result<String> {
    let id = crate::ids::new_id().to_lowercase();
    handle
        .guarded(
            "CREATE type::record('oauth_request', $id) SET
                 client = $client, redirect_uri = $redirect, state = $state ?? NONE,
                 challenge = $challenge, issuer = $issuer, scopes = $scopes,
                 expires_at = time::now() + <duration> $lasts;",
        )
        .bind("id", &id)
        .bind("issuer", &asked.issuer)
        .bind("scopes", &asked.scopes)
        .bind("client", &asked.client)
        .bind("redirect", &asked.redirect_uri)
        .bind("state", &asked.state)
        .bind("challenge", &asked.challenge)
        .bind("lasts", format!("{REQUEST_MINUTES}m"))
        .run()
        .await?;
    Ok(id)
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct RequestRow {
    client: String,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    issuer: String,
    /// None on a request kept before scopes: it asked for reading.
    scopes: Option<Vec<String>>,
    expires_at: DateTime<Utc>,
    answered_at: Option<DateTime<Utc>>,
}

impl RequestRow {
    /// What it asked for: reading, when it was kept before scopes.
    fn asked(&self) -> Vec<String> {
        match &self.scopes {
            Some(scopes) if !scopes.is_empty() => scopes.clone(),
            _ => vec![READ_SCOPE.to_string()],
        }
    }
}

async fn request(handle: &Handle, id: &str) -> Result<RequestRow> {
    let mut found = handle
        .conn()
        .query(
            "SELECT client, redirect_uri, state, challenge, issuer, scopes, expires_at, answered_at
             FROM ONLY type::record('oauth_request', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<RequestRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("oauth.no_such_request"))
}

/// The host a program sends its person back to, as the consent screen names it.
fn host_of(uri: &str) -> String {
    reqwest::Url::parse(uri)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// A request, as its person is shown it before they agree.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Consenting {
    pub id: String,
    /// The program's name, as it registered itself: its own word, and the
    /// screen says so.
    pub client: String,
    /// Where it sends the person back: the host, said plainly (the MCP
    /// authorization spec asks for it).
    pub redirect_host: String,
    /// Sent back to this machine alone, which any program on it can claim to
    /// be: the screen warns.
    pub loopback: bool,
    pub expires_at: DateTime<Utc>,
    /// The set lent unless another is chosen.
    pub rights: String,
    /// The scopes the program asked for (spec 211).
    pub scopes: Vec<String>,
    /// Whether it asked to write anywhere: the screen then offers each module
    /// it named, none ticked.
    pub asks_to_write: bool,
    /// How much of an answer the agent is shown here.
    pub level: String,
}

/// One module a program asked to write in, as the consent screen offers it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offered {
    pub scope: String,
    pub module: String,
}

/// A request still waiting for its person, or why not.
async fn waiting(ctx: &Ctx, id: &str) -> Result<(RequestRow, Client)> {
    if !is_open(ctx.handle()).await? {
        return Err(AppError::not_found("oauth.no_such_request"));
    }
    let row = request(ctx.handle(), id).await?;
    if row.answered_at.is_some() {
        return Err(AppError::new("oauth.request_answered"));
    }
    if row.expires_at <= ctx.now() {
        return Err(AppError::new("oauth.request_expired"));
    }
    let client = client(ctx.handle(), &row.client)
        .await?
        .ok_or_else(|| AppError::not_found("oauth.no_such_request"))?;
    Ok((row, client))
}

pub(super) async fn consenting(ctx: &Ctx, id: &str) -> Result<Consenting> {
    let (row, client) = waiting(ctx, id).await?;
    let scopes = row.asked();
    Ok(Consenting {
        id: id.to_string(),
        client: client.name,
        redirect_host: host_of(&row.redirect_uri),
        loopback: is_loopback(&row.redirect_uri),
        expires_at: row.expires_at,
        rights: READING.into(),
        asks_to_write: scopes.iter().any(|scope| scope.starts_with(WRITE_SCOPE)),
        scopes,
        level: setting(ctx.handle()).await?.level,
    })
}

/// The modules a waiting request asked to write in, for the consent screen to
/// offer one by one.
pub(super) async fn offered(ctx: &Ctx, id: &str) -> Result<Vec<Offered>> {
    let (row, _client) = waiting(ctx, id).await?;
    Ok(row
        .asked()
        .into_iter()
        .filter_map(|scope| {
            let module = scope.strip_prefix(WRITE_SCOPE)?.to_string();
            Some(Offered { scope, module })
        })
        .collect())
}

/// The address a person is sent back to with the answer: the program's own,
/// with what it is told added to the query, and the state it sent, and who
/// is answering (RFC 9207).
pub fn sent_back(
    redirect_uri: &str,
    said: &[(&str, &str)],
    state: Option<&str>,
    issuer: &str,
) -> Result<String> {
    let mut url = reqwest::Url::parse(redirect_uri)
        .map_err(|_| AppError::internal("oauth.bad_redirect_uri"))?;
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in said {
            query.append_pair(key, value);
        }
        if let Some(state) = state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", issuer);
    }
    Ok(url.into())
}

/// Spend a request: only once, and only while it waits.
async fn answer(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "LET $done = (UPDATE type::record('oauth_request', $id)
                 SET answered_at = <datetime> $now
                 WHERE answered_at = NONE AND expires_at > <datetime> $now
                 RETURN VALUE id);
             IF array::len($done) = 0 {
                 THROW '{\"code\":\"oauth.request_answered\"}'
             };",
        )
        .bind("id", id)
        .bind("now", ctx.now())
        .run()
        .await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
pub(super) struct Agreeing {
    id: String,
    /// One set to lend instead of what the program asked for, as the screen
    /// before scopes offered.
    rights: Option<String>,
    /// Whether the person lends reading (spec 211): ticked unless they untick
    /// it.
    reading: Option<bool>,
    /// The write scopes the person ticked, of those the program asked for.
    /// None ticked is none lent.
    writes: Option<Vec<String>>,
}

/// The sets a person grants, as scopes, of those the program asked for: they
/// may grant less than asked, never more. Reading is offered whatever was
/// asked and is ticked unless they untick it.
fn granted(asked: &[String], agreeing: &Agreeing) -> Result<Vec<String>> {
    let chosen = agreeing
        .rights
        .as_deref()
        .map(str::trim)
        .filter(|rights| !rights.is_empty());
    if let Some(rights) = chosen {
        return Ok(vec![scope_of(rights)]);
    }
    let mut scopes = Vec::new();
    if agreeing.reading.unwrap_or(true) {
        scopes.push(READ_SCOPE.to_string());
    }
    for scope in agreeing.writes.iter().flatten() {
        let scope = scope.trim();
        if scope.is_empty() || scopes.iter().any(|known| known == scope) {
            continue;
        }
        if !scope.starts_with(WRITE_SCOPE) || !asked.iter().any(|one| one == scope) {
            return Err(AppError::new("agent.scope_not_asked")
                .with("scope", scope)
                .on_field("writes"));
        }
        scopes.push(scope.to_string());
    }
    if scopes.is_empty() {
        return Err(AppError::new("agent.nothing_granted").on_field("reading"));
    }
    Ok(scopes)
}

/// What agreeing answers: the connector, and where the browser goes next.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Agreed {
    connector: Connector,
    /// The program's address with the code in it: a link with a secret in it,
    /// which the chain keeps as `[redacted]`.
    secret_link: String,
    away: bool,
}

/// The person agrees: one of their sets is lent (or lent again), the connector
/// is made, and a code for it goes back to the program through the browser.
pub(super) async fn agree(ctx: &Ctx, asked: Agreeing) -> Result<Agreed> {
    crate::lending::the_person_s_own(ctx)?;
    let session = ctx
        .principal()
        .session
        .as_deref()
        .ok_or_else(|| AppError::unauthorized("identity.no_session"))?;
    let (row, client) = waiting(ctx, &asked.id).await?;
    // Each scope granted is one of the person's sets, lent (or lent again)
    // at its own rate and for its own days.
    let mut sets = Vec::new();
    for scope in granted(&row.asked(), &asked)? {
        let wanted = match asked.rights.as_deref().map(str::trim) {
            Some(rights) if !rights.is_empty() => Some(rights.to_string()),
            _ => rights_of(&scope),
        };
        let rights = wanted
            .and_then(|wanted| crate::lending::catalog().remove(&wanted))
            .ok_or_else(|| {
                AppError::new("agent.no_such_rights")
                    .with("rights", &scope)
                    .on_field("rights")
            })?;
        sets.push(rights);
    }
    answer(ctx, &asked.id).await?;
    let mut lent = Vec::new();
    for rights in &sets {
        let lending = crate::lending::lend(ctx, rights).await?;
        lent.push(Held {
            id: lending.id,
            rights: lending.rights,
        });
    }
    // The first is kept where a connector before scopes kept its one lending,
    // so whatever reads those two still reads the first.
    let first = lent
        .first()
        .cloned()
        .ok_or_else(|| AppError::internal("agent.lending_not_written"))?;
    let connector = crate::ids::new_id().to_lowercase();
    let (code, kept) = crate::identity::new_link_secret();
    // Who else may hold this session may hold what is lent in it, and what the
    // person is today is the most the program will ever be.
    let written = [lent.clone(), super::tokens::terms_of(ctx.principal())].concat();
    ctx.handle()
        .guarded(concat!(
            crate::identity::who_else_knows!(),
            "CREATE type::record('connector', $connector) SET
                 person = $person, client = $client, name = $name,
                 redirect_host = $host, lending = $lending, rights = $rights,
                 lendings = array::concat($lendings, IF $mark = NONE { [] }
                     ELSE { [{ id: 'given', rights: $mark }] }),
                 connected_at = <datetime> $now;
             CREATE type::record('oauth_code', $code_id) SET
                 code_hash = $kept, client = $client, redirect_uri = $redirect,
                 challenge = $challenge, connector = $connector,
                 expires_at = <datetime> $now + <duration> $lasts;
             UPDATE type::record('oauth_client', $client) SET used_at = <datetime> $now;",
        ))
        .bind("from", crate::identity::made_in(session))
        .bind("connector", &connector)
        .bind("person", ctx.actor())
        .bind("client", &client.id)
        .bind("name", &client.name)
        .bind("host", host_of(&row.redirect_uri))
        .bind("lending", &first.id)
        .bind("rights", &first.rights)
        .bind("lendings", &written)
        .bind("now", ctx.now())
        .bind("code_id", crate::ids::new_id())
        .bind("kept", &kept)
        .bind("redirect", &row.redirect_uri)
        .bind("challenge", &row.challenge)
        .bind("lasts", format!("{CODE_SECONDS}s"))
        .run()
        .await?;
    let made = one(ctx.handle(), &connector)
        .await?
        .ok_or_else(|| AppError::internal("oauth.connector_not_written"))?;
    let secret_link = sent_back(
        &row.redirect_uri,
        &[("code", &code)],
        row.state.as_deref(),
        &row.issuer,
    )?;
    Ok(Agreed {
        connector: made,
        secret_link,
        away: true,
    })
}

/// The person refuses: the program is told so, and nothing is lent.
pub(super) async fn refuse(ctx: &Ctx, asked: ById) -> Result<serde_json::Value> {
    let (row, _client) = waiting(ctx, &asked.id).await?;
    answer(ctx, &asked.id).await?;
    let secret_link = sent_back(
        &row.redirect_uri,
        &[("error", "access_denied")],
        row.state.as_deref(),
        &row.issuer,
    )?;
    Ok(serde_json::json!({ "secretLink": secret_link, "away": true }))
}
