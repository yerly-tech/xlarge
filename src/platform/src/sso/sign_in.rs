// ─────────────────────────── a sign-in ───────────────────────────

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::{Handle, TenantId};
use crate::egress::Egress;
use crate::identity::{self, Opened};

use super::provider::{Row, row, secret};
use super::verify::checked;
use super::*;

/// Random bytes as base64url, which is what `state`, `nonce` and a PKCE
/// verifier are written in.
pub(super) fn random_text(bytes: usize) -> String {
    let mut drawn = vec![0u8; bytes];
    getrandom::fill(&mut drawn).expect("the operating system has a random source");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(drawn)
}

fn digest(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// A sign-in on its way to the provider: the address the browser goes to,
/// and the flow the tab that started it keeps until it comes back.
#[derive(Debug, Clone)]
pub struct Started {
    pub url: String,
    /// The `state`, `nonce`, PKCE verifier, workspace and end of this
    /// sign-in, sealed under the server's key. Nothing is written for a
    /// sign-in until it comes back, so a stranger starting a thousand writes
    /// nothing; and only the tab that started it can finish it, so a link
    /// carrying somebody else's code and `state` signs nobody in as them (a
    /// login CSRF, found by the security review of this spec).
    pub flow: String,
}

/// What a flow holds, sealed.
#[derive(Debug, Serialize, Deserialize)]
struct Flow {
    tenant: String,
    state: String,
    nonce: String,
    verifier: String,
    /// Its end, in seconds since 1970.
    until: i64,
}

/// The address the browser goes to: the provider's, with the request in it;
/// and the flow its tab keeps.
pub async fn start(
    handle: &Handle,
    tenant: &TenantId,
    now: DateTime<Utc>,
) -> std::result::Result<Started, Refused> {
    let Some(row) = row(handle).await.map_err(|_| refused("provider"))? else {
        return Err(refused("no_provider"));
    };
    let returns_to = return_address(tenant).ok_or_else(|| refused("no_address"))?;
    let key = crate::second_step::key().ok_or_else(|| refused("no_key"))?;
    if secret(handle).await.ok().flatten().is_none() {
        return Err(refused("no_secret"));
    }
    let flow = Flow {
        tenant: tenant.as_str().to_string(),
        state: random_text(32),
        nonce: random_text(32),
        verifier: random_text(32),
        until: (now + Duration::minutes(FLOW_MINUTES)).timestamp(),
    };
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(flow.verifier.as_bytes()));
    let mut url =
        reqwest::Url::parse(&row.authorization_endpoint).map_err(|_| refused("provider"))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &row.client_id)
        .append_pair("redirect_uri", &returns_to)
        .append_pair("scope", "openid email profile")
        .append_pair("state", &flow.state)
        .append_pair("nonce", &flow.nonce)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    let sealed = serde_json::to_vec(&flow)
        .map_err(|_| refused("not_sealed"))
        .and_then(|bytes| key.seal(&bytes).map_err(|_| refused("not_sealed")))?;
    Ok(Started {
        url: url.to_string(),
        flow: sealed,
    })
}

/// The flow a tab brought back, opened and checked against the workspace, the
/// `state` the provider sent back and the clock; then spent, once.
async fn spent(
    handle: &Handle,
    tenant: &TenantId,
    sealed: &str,
    state: &str,
    now: DateTime<Utc>,
) -> std::result::Result<Flow, Refused> {
    let key = crate::second_step::key().ok_or_else(|| refused("no_key"))?;
    let flow: Flow = key
        .open(sealed)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| refused("flow"))?;
    // Another workspace's flow, or another sign-in's `state` — a link that
    // carries somebody else's — finishes nothing here.
    if flow.tenant != tenant.as_str()
        || !crate::egress::same(flow.state.as_bytes(), state.as_bytes())
    {
        return Err(refused("flow"));
    }
    if flow.until <= now.timestamp() {
        return Err(refused("flow_expired"));
    }
    // Spent in one statement on a record keyed by the `state`'s digest,
    // before anything is asked of the provider: a second request with it is
    // refused by the record that is already there, and one at the same
    // instant loses to the first.
    let until = DateTime::from_timestamp(flow.until, 0).ok_or_else(|| refused("flow"))?;
    handle
        .conn()
        .query("CREATE type::record('sso_spent', $id) SET expires_at = $until")
        .bind(("id", digest(state)))
        .bind(("until", until))
        .await
        .and_then(|response| response.check())
        .map_err(|_| refused("state"))?;
    Ok(flow)
}

/// What the provider answered at its token endpoint, as much as is used.
#[derive(Deserialize)]
struct Tokens {
    id_token: String,
}

/// The claims of an ID token that are read.
#[derive(Debug, Deserialize)]
pub(super) struct Claims {
    pub(super) iss: String,
    pub(super) sub: String,
    pub(super) aud: Audience,
    #[serde(default)]
    pub(super) azp: Option<String>,
    pub(super) exp: i64,
    pub(super) iat: i64,
    #[serde(default)]
    pub(super) nonce: Option<String>,
    #[serde(default)]
    pub(super) email: Option<String>,
    #[serde(default)]
    pub(super) email_verified: Option<serde_json::Value>,
    /// Microsoft Entra ID's word for it, which sends no `email_verified`:
    /// whether the address's domain is one its owner verified. Sent only when
    /// the app registration asks for the optional claims `email` and
    /// `xms_edov` (Microsoft's optional claims reference, read 2026-10-09;
    /// not measured against a real tenant, which waits for the owner's
    /// account).
    #[serde(default)]
    pub(super) xms_edov: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Audience {
    One(String),
    Many(Vec<String>),
}

/// What a tab brings back from the provider: the `state` and the code the
/// provider sent it back with, and the flow it kept.
#[derive(Debug, Clone, Copy)]
pub struct Back<'a> {
    pub flow: &'a str,
    pub state: &'a str,
    pub code: &'a str,
}

/// Come back from the provider: spend the `state`, exchange the code, check
/// the ID token, find the account, and open it as the workspace asks — a
/// session, or a sign-in that waits for the second step.
pub async fn sign_in(
    handle: &Handle,
    tenant: &TenantId,
    back: Back<'_>,
    now: DateTime<Utc>,
) -> std::result::Result<Opened, Refused> {
    let (state, code) = (back.state, back.code);
    if state.is_empty()
        || state.len() > 512
        || code.is_empty()
        || code.len() > 4096
        || back.flow.is_empty()
        || back.flow.len() > 4096
    {
        return Err(refused("shape"));
    }
    let flow = spent(handle, tenant, back.flow, state, now).await?;

    let row = row(handle)
        .await
        .map_err(|_| refused("provider"))?
        .ok_or_else(|| refused("no_provider"))?;
    let client_secret = secret(handle)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| refused("no_secret"))?;
    let returns_to = return_address(tenant).ok_or_else(|| refused("no_address"))?;
    let egress = crate::egress::current();

    let id_token = exchange(
        &egress,
        &row,
        &client_secret,
        code,
        &flow.verifier,
        &returns_to,
    )
    .await?;
    let claims = checked(&egress, &row, &id_token, &flow.nonce, now).await?;

    let says_yes = |claim: &Option<serde_json::Value>| match claim {
        Some(serde_json::Value::Bool(yes)) => *yes,
        // Some providers write it as text.
        Some(serde_json::Value::String(text)) => text == "true",
        _ => false,
    };
    let verified = says_yes(&claims.email_verified) || says_yes(&claims.xms_edov);
    if !verified {
        return Err(refused("email_not_verified"));
    }
    let email = claims
        .email
        .as_deref()
        .map(|email| email.trim().to_lowercase())
        .filter(|email| !email.is_empty())
        .ok_or_else(|| refused("no_email"))?;
    let domain = email
        .rsplit_once('@')
        .map(|(_, domain)| domain)
        .ok_or_else(|| refused("no_email"))?;
    if !row.domains.iter().any(|allowed| allowed == domain) {
        return Err(refused("domain"));
    }

    let user = account(handle, &row.issuer, &claims.sub, &email).await?;
    identity::sign_in_vouched_for(handle, &user)
        .await
        .map_err(|err| {
            tracing::info!(code = err.code, "a vouched-for account was not opened");
            refused("account")
        })
}

/// The account a subject opens: the one bound to it, or, the first time, the
/// one with its address — which is bound to it then, if no other subject
/// holds it.
async fn account(
    handle: &Handle,
    issuer: &str,
    subject: &str,
    email: &str,
) -> std::result::Result<identity::User, Refused> {
    let key = digest(&[issuer, "\n", subject].concat());
    if let Some(user) = bound_to(handle, &key).await? {
        // The subject opens its account whatever address the provider now
        // gives it: a person renamed at the provider is still themselves.
        return identity::get_by_id(handle, &user)
            .await
            .map_err(|_| refused("no_account"));
    }
    let user = identity::get_user(handle, email)
        .await
        .map_err(|_| refused("no_account"))?;
    if !user.state().is_ok_and(|state| state.may_sign_in()) {
        return Err(refused("closed"));
    }
    // An account another subject holds is not taken by an address that moved
    // to somebody else at the provider; the unique index on `user` and the
    // record's own key settle two at once.
    let made = handle
        .conn()
        .query(
            "CREATE type::record('sso_binding', $key) SET
                 user = type::record('app_user', $user), issuer = $issuer, subject = $subject",
        )
        .bind(("key", key.clone()))
        .bind(("user", user.id.clone()))
        .bind(("issuer", issuer.to_string()))
        .bind(("subject", subject.to_string()))
        .await
        .and_then(|response| response.check());
    if made.is_err() {
        // The same person coming back twice at once on their first sign-in
        // (two tabs): the other request bound this subject to this very
        // account, which is the same answer.
        return match bound_to(handle, &key).await? {
            Some(bound) if bound == user.id => Ok(user),
            _ => Err(refused("bound_to_another")),
        };
    }
    tracing::info!(user = user.id, "an account was bound to its single sign-on");
    Ok(user)
}

/// The account a subject's binding names, if it has one.
async fn bound_to(handle: &Handle, key: &str) -> std::result::Result<Option<String>, Refused> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(user) FROM type::record('sso_binding', $key)")
        .bind(("key", key.to_string()))
        .await
        .map_err(|_| refused("binding"))?;
    let bound: Vec<String> = found.take(0).map_err(|_| refused("binding"))?;
    Ok(bound.into_iter().next())
}

/// The code exchanged for the provider's answer, at its token endpoint.
async fn exchange(
    egress: &Egress,
    row: &Row,
    client_secret: &str,
    code: &str,
    verifier: &str,
    returns_to: &str,
) -> std::result::Result<String, Refused> {
    let mut form = reqwest::Url::parse("https://form.invalid/").map_err(|_| refused("exchange"))?;
    {
        let mut pairs = form.query_pairs_mut();
        pairs
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", returns_to)
            .append_pair("code_verifier", verifier);
        if row.auth_method == "post" {
            pairs
                .append_pair("client_id", &row.client_id)
                .append_pair("client_secret", client_secret);
        }
    }
    // What follows the `?` (read so, not by `Url::query`, which the source
    // check takes for a database statement).
    let body = form
        .as_str()
        .split_once('?')
        .map_or("", |(_, pairs)| pairs)
        .as_bytes()
        .to_vec();
    let mut headers = vec![
        (
            "content-type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        ),
        ("accept".to_string(), "application/json".to_string()),
    ];
    if row.auth_method != "post" {
        // Each half form-encoded before they are joined (RFC 6749 2.3.1).
        let encoded = |text: &str| {
            let mut one = reqwest::Url::parse("https://form.invalid/").expect("an address");
            one.query_pairs_mut().append_pair("v", text);
            one.as_str()
                .split_once("?v=")
                .map_or("", |(_, value)| value)
                .to_string()
        };
        let pair = [encoded(&row.client_id), ":".into(), encoded(client_secret)].concat();
        headers.push((
            "authorization".to_string(),
            [
                "Basic ",
                &base64::engine::general_purpose::STANDARD.encode(pair),
            ]
            .concat(),
        ));
    }
    let answer = egress
        .call("POST", &row.token_endpoint, headers, body)
        .await
        .map_err(|err| {
            tracing::info!(
                code = err.code,
                "a provider's token endpoint was not reached"
            );
            refused("exchange_unreachable")
        })?;
    if answer.status != 200 {
        tracing::info!(status = answer.status, "a provider refused a code");
        return Err(refused("exchange"));
    }
    let tokens: Tokens =
        serde_json::from_slice(&answer.body).map_err(|_| refused("no_id_token"))?;
    Ok(tokens.id_token)
}
