//! Passkey credentials and their short-lived registration and authentication ceremonies.
//!
//! The browser sees a challenge, never the server state paired with it. The
//! state lives in this workspace's database and is deleted atomically when a
/// finish call spends it. Credential metadata never includes the credential id,
/// user handle or public key stored for authentication.
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use webauthn_rs::prelude::{
    CreationChallengeResponse, Passkey, PasskeyAuthentication, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, RequestChallengeResponse, Url, Uuid,
    Webauthn, WebauthnBuilder,
};

use crate::db::{Handle, TenantId};
use crate::error::{AppError, Result};
use crate::identity::STEP_UP_MINUTES;

pub const CEREMONY_MINUTES: i64 = 5;
const CREDENTIAL_ID: &base64::engine::general_purpose::GeneralPurpose =
    &base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The one address at which a workspace's passkeys are valid.
#[derive(Debug, Clone)]
pub struct CanonicalOrigin {
    origin: Url,
    rp_id: String,
}

impl CanonicalOrigin {
    /// Read the server's configured workspace address, never a request header.
    pub fn for_tenant(handle: &Handle) -> Result<Self> {
        let tenant = TenantId::parse(handle.tenant_key())?;
        let address = crate::mail::address_of(&tenant)
            .ok_or_else(|| AppError::new("passkey.origin_not_configured"))?;
        Self::parse(&address)
    }

    /// Check a configured canonical address. HTTPS is required except on a
    /// loopback address, and an origin cannot carry a path, query or fragment.
    pub fn parse(value: &str) -> Result<Self> {
        let origin =
            Url::parse(value.trim()).map_err(|_| AppError::new("passkey.origin_invalid"))?;
        let host = origin
            .host_str()
            .ok_or_else(|| AppError::new("passkey.origin_invalid"))?;
        let local = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        let valid_scheme = origin.scheme() == "https" || (local && origin.scheme() == "http");
        let bare = origin.path() == "/"
            && Url::query(&origin).is_none()
            && origin.fragment().is_none()
            && origin.username().is_empty()
            && origin.password().is_none();
        if !valid_scheme || !bare {
            return Err(AppError::new("passkey.origin_invalid"));
        }
        Ok(Self {
            origin: origin.clone(),
            rp_id: host.to_string(),
        })
    }

    fn webauthn(&self) -> Result<Webauthn> {
        WebauthnBuilder::new(&self.rp_id, &self.origin)
            .map_err(|_| AppError::new("passkey.origin_invalid"))?
            .build()
            .map_err(|_| AppError::new("passkey.origin_invalid"))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationStart {
    pub ceremony: String,
    pub options: CreationChallengeResponse,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticationStart {
    pub ceremony: String,
    pub options: RequestChallengeResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyMetadata {
    pub id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct SessionOwner {
    user: String,
    email: String,
    name: String,
    proven_at: DateTime<Utc>,
}

async fn session_owner(handle: &Handle, session: &str) -> Result<SessionOwner> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(user) AS user, user.email AS email, user.name AS name,
                    (proven_at ?? created_at) AS proven_at
             FROM ONLY type::record('session', $id)
             WHERE revoked_at IS NONE AND expires_at > time::now()
               AND user.state = 'active' AND kind = 'person'",
        )
        .bind(("id", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<SessionOwner> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::unauthorized("identity.no_session"))
}

fn require_recent_proof(handle: &Handle, owner: &SessionOwner) -> Result<()> {
    if handle.now() - owner.proven_at > Duration::minutes(STEP_UP_MINUTES) {
        return Err(AppError::forbidden("identity.step_up_needed"));
    }
    Ok(())
}

fn checked_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(AppError::new("passkey.name_invalid").on_field("name"));
    }
    Ok(name)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct UserHandle {
    passkey_user_id: String,
}

async fn user_handle(handle: &Handle, user: &str) -> Result<Uuid> {
    let proposed = Uuid::new_v4();
    let mut response = handle
        .conn()
        .query(
            "UPDATE ONLY type::record('app_user', $id)
             SET passkey_user_id = passkey_user_id ?? $proposed
             WHERE state = 'active'
             RETURN passkey_user_id",
        )
        .bind(("id", user.to_string()))
        .bind(("proposed", proposed.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<UserHandle> = response.take(0).map_err(AppError::from)?;
    let stored = row
        .ok_or_else(|| AppError::unauthorized("identity.no_session"))?
        .passkey_user_id;
    Uuid::parse_str(&stored).map_err(|_| AppError::internal("passkey.user_handle_invalid"))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredCredential {
    credential: String,
}

async fn existing_credentials(handle: &Handle, user: &str) -> Result<Vec<Passkey>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT credential FROM passkey
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StoredCredential> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .map(|row| {
            serde_json::from_str(&row.credential)
                .map_err(|_| AppError::internal("passkey.credential_not_readable"))
        })
        .collect()
}

/// Start one named, discoverable, user-verified registration for this session.
pub async fn start_registration(
    handle: &Handle,
    session: &str,
    origin: &CanonicalOrigin,
    name: &str,
) -> Result<RegistrationStart> {
    let owner = session_owner(handle, session).await?;
    require_recent_proof(handle, &owner)?;
    let name = checked_name(name)?;
    let user_handle = user_handle(handle, &owner.user).await?;
    let existing = existing_credentials(handle, &owner.user).await?;
    let excluded = existing
        .iter()
        .map(|credential| credential.cred_id().clone())
        .collect();
    let (mut options, state) = origin
        .webauthn()?
        .start_passkey_registration(user_handle, &owner.email, &owner.name, Some(excluded))
        .map_err(|_| AppError::new("passkey.registration_failed"))?;
    if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
        // 0.6.2 does not re-export ResidentKeyRequirement. Its public wire value
        // is `required`; both the modern and legacy requirements must be set.
        selection.resident_key = Some(
            serde_json::from_value(serde_json::Value::String("required".into()))
                .map_err(|_| AppError::internal("passkey.registration_options"))?,
        );
        selection.require_resident_key = true;
    }
    let ceremony = crate::ids::new_id();
    let state = serde_json::to_string(&state)
        .map_err(|_| AppError::internal("passkey.ceremony_not_written"))?;
    handle
        .conn()
        .query(
            "DELETE passkey_ceremony
             WHERE user = type::record('app_user', $user) AND expires_at <= time::now();
             CREATE type::record('passkey_ceremony', $ceremony) SET
               user = type::record('app_user', $user),
               session = type::record('session', $session_id), kind = 'registration',
               name = $name, origin = $origin, rp_id = $rp_id, state = $state,
               created_at = <datetime>$created_at, expires_at = <datetime>$expires_at;",
        )
        .bind(("user", owner.user))
        .bind(("session_id", session.to_string()))
        .bind(("ceremony", ceremony.clone()))
        .bind(("name", name.to_string()))
        .bind(("origin", origin.origin.as_str().to_string()))
        .bind(("rp_id", origin.rp_id.clone()))
        .bind(("state", state))
        .bind(("created_at", handle.now()))
        .bind((
            "expires_at",
            handle.now() + Duration::minutes(CEREMONY_MINUTES),
        ))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(RegistrationStart { ceremony, options })
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Ceremony {
    user: String,
    name: String,
    origin: String,
    rp_id: String,
    state: String,
}

async fn spend_registration(handle: &Handle, session: &str, ceremony: &str) -> Result<Ceremony> {
    let rows: Vec<Ceremony> = handle
        .guarded(
            "LET $gone = (DELETE type::record('passkey_ceremony', $ceremony)
             WHERE session = type::record('session', $session_id)
               AND session.revoked_at IS NONE AND session.expires_at > time::now()
               AND user.state = 'active' AND kind = 'registration'
               AND expires_at > time::now()
             RETURN BEFORE);
             SELECT record::id(user) AS user, name, origin, rp_id, state FROM $gone",
        )
        .bind("ceremony", ceremony.to_string())
        .bind("session_id", session.to_string())
        .run()
        .await?
        .take(1)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::new("passkey.ceremony_invalid"))
}

async fn follows_password_recovery(handle: &Handle, user: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE used_at FROM password_reset
             WHERE user = type::record('app_user', $user) AND used_at IS NOT NONE
             ORDER BY used_at DESC LIMIT 1;
             SELECT VALUE created_at FROM passkey
             WHERE user = type::record('app_user', $user)
             ORDER BY created_at DESC LIMIT 1;",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let resets: Vec<DateTime<Utc>> = response.take(0).map_err(AppError::from)?;
    let existing: Vec<DateTime<Utc>> = response.take(1).map_err(AppError::from)?;
    Ok(resets
        .first()
        .is_some_and(|reset| existing.first().is_none_or(|created| created <= reset)))
}

async fn note_lifecycle(
    handle: &Handle,
    action: &'static str,
    principal: &crate::identity::Principal,
    passkey: &str,
    input: serde_json::Value,
) {
    let record = crate::audit::Record {
        tenant: handle.tenant_key(),
        action,
        principal,
        input: Some(input),
        before: None,
        after: None,
        subject: Some(crate::audit::Subject {
            kind: "passkey".into(),
            id: passkey.to_string(),
        }),
    };
    if let Err(err) = crate::audit::write(handle, record).await {
        tracing::error!(action, error = %err, "AUDIT NOT WRITTEN: a passkey lifecycle event was not recorded");
    }
}

/// Verify a browser registration response and store its public credential.
pub async fn finish_registration(
    handle: &Handle,
    session: &str,
    ceremony: &str,
    response: &RegisterPublicKeyCredential,
    origin: &CanonicalOrigin,
) -> Result<PasskeyMetadata> {
    let owner = session_owner(handle, session).await?;
    require_recent_proof(handle, &owner)?;
    let ceremony = spend_registration(handle, session, ceremony).await?;
    if ceremony.origin != origin.origin.as_str() || ceremony.rp_id != origin.rp_id {
        return Err(AppError::new("passkey.registration_failed"));
    }
    let state: PasskeyRegistration = serde_json::from_str(&ceremony.state)
        .map_err(|_| AppError::internal("passkey.ceremony_not_readable"))?;
    let credential = origin
        .webauthn()?
        .finish_passkey_registration(response, &state)
        .map_err(|_| AppError::new("passkey.registration_failed"))?;
    let credential_key = CREDENTIAL_ID.encode(credential.cred_id());
    let stored = serde_json::to_string(&credential)
        .map_err(|_| AppError::internal("passkey.credential_not_written"))?;
    let recovery_replacement = follows_password_recovery(handle, &ceremony.user).await?;
    let id = crate::ids::new_id();
    let now = handle.now();
    // A key made where somebody else may be signed in is marked as theirs too.
    let mut created = handle
        .guarded(concat!(
            crate::identity::who_else_knows!(),
            "CREATE type::record('passkey', $id) SET
               user = type::record('app_user', $user), credential_key = $credential_key,
               credential = IF $mark = NONE THEN $credential
                   ELSE '{\"given\":\"' + string::slice($mark, 6) + '\",'
                       + string::slice($credential, 1) END,
               counter = 0, name = $name,
               created_at = <datetime>$created_at, last_used_at = NONE, revoked_at = NONE
             RETURN record::id(id) AS id, name, created_at, last_used_at",
        ))
        .bind("from", crate::identity::made_in(session))
        .bind("id", id)
        .bind("user", ceremony.user)
        .bind("credential_key", credential_key)
        .bind("credential", stored)
        .bind("name", ceremony.name)
        .bind("created_at", now)
        .run()
        .await?;
    let row: Option<PasskeyMetadata> = created.answer()?;
    let metadata = row.ok_or_else(|| AppError::internal("passkey.credential_not_written"))?;
    if recovery_replacement {
        let user = crate::identity::get_by_id(handle, &owner.user).await?;
        let mut principal = crate::identity::Principal::of_account(&user, handle.now())?;
        principal.session = Some(session.to_string());
        note_lifecycle(
            handle,
            "auth.passkey_recovery_replacement",
            &principal,
            &metadata.id,
            serde_json::json!({
                "account": owner.user,
                "passkey": metadata.id.clone(),
                "session": session,
            }),
        )
        .await;
    }
    Ok(metadata)
}

async fn authentication_credentials(handle: &Handle) -> Result<Vec<Passkey>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT credential FROM passkey
             WHERE revoked_at IS NONE AND user.state = 'active'",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StoredCredential> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .map(|row| {
            serde_json::from_str(&row.credential)
                .map_err(|_| AppError::internal("passkey.credential_not_readable"))
        })
        .collect()
}

/// Start a discoverable sign-in without naming an account. The public options
/// list no credential ids; only the server-side state holds the public keys.
pub async fn start_authentication(
    handle: &Handle,
    origin: &CanonicalOrigin,
) -> Result<AuthenticationStart> {
    let credentials = authentication_credentials(handle).await?;
    let (mut options, state) = origin
        .webauthn()?
        .start_passkey_authentication(&credentials)
        .map_err(|_| AppError::unauthorized("identity.bad_credentials"))?;
    options.public_key.allow_credentials.clear();
    let ceremony = crate::ids::new_id();
    let state = serde_json::to_string(&state)
        .map_err(|_| AppError::internal("passkey.ceremony_not_written"))?;
    handle
        .conn()
        .query(
            "DELETE passkey_ceremony
             WHERE kind = 'authentication' AND expires_at <= time::now();
             CREATE type::record('passkey_ceremony', $ceremony) SET
               user = NONE, session = NONE, kind = 'authentication', name = NONE,
               origin = $origin, rp_id = $rp_id, state = $state,
               created_at = <datetime>$created_at, expires_at = <datetime>$expires_at;",
        )
        .bind(("ceremony", ceremony.clone()))
        .bind(("origin", origin.origin.as_str().to_string()))
        .bind(("rp_id", origin.rp_id.clone()))
        .bind(("state", state))
        .bind(("created_at", handle.now()))
        .bind((
            "expires_at",
            handle.now() + Duration::minutes(CEREMONY_MINUTES),
        ))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(AuthenticationStart { ceremony, options })
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AuthenticationCeremony {
    origin: String,
    rp_id: String,
    state: String,
}

async fn spend_authentication(handle: &Handle, ceremony: &str) -> Result<AuthenticationCeremony> {
    let rows: Vec<AuthenticationCeremony> = handle
        .guarded(
            "LET $gone = (DELETE type::record('passkey_ceremony', $ceremony)
             WHERE kind = 'authentication' AND expires_at > time::now()
             RETURN BEFORE);
             SELECT origin, rp_id, state FROM $gone",
        )
        .bind("ceremony", ceremony.to_string())
        .run()
        .await?
        .take(1)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::unauthorized("identity.bad_credentials"))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DiscoveredCredential {
    id: String,
    user: String,
}

async fn discover(handle: &Handle, credential_key: &str) -> Result<Option<DiscoveredCredential>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(user) AS user FROM ONLY passkey
             WHERE credential_key = $credential_key AND revoked_at IS NONE
               AND user.state = 'active'
             LIMIT 1",
        )
        .bind(("credential_key", credential_key.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct CounterUpdate {
    user: String,
}

async fn revoke_and_end_sessions(handle: &Handle, passkey: &str) -> Result<Vec<String>> {
    let mut response = handle
        .guarded(
            "LET $key = (UPDATE type::record('passkey', $id) SET revoked_at = time::now()
             WHERE revoked_at IS NONE RETURN BEFORE);
             LET $ended = (UPDATE session SET revoked_at = time::now()
             WHERE passkey = type::record('passkey', $id) AND revoked_at IS NONE RETURN BEFORE);
             SELECT VALUE record::id(id) FROM $ended",
        )
        .bind("id", passkey.to_string())
        .run()
        .await?;
    response.take(2)
}

/// Verify an assertion, advance its counter atomically and open the existing
/// session type. Unknown, revoked and invalid credentials have one public answer.
pub async fn finish_authentication(
    handle: &Handle,
    ceremony: &str,
    response: &PublicKeyCredential,
    origin: &CanonicalOrigin,
) -> Result<crate::identity::Opened> {
    let ceremony = spend_authentication(handle, ceremony).await?;
    if ceremony.origin != origin.origin.as_str() || ceremony.rp_id != origin.rp_id {
        return Err(AppError::unauthorized("identity.bad_credentials"));
    }
    let state: PasskeyAuthentication = serde_json::from_str(&ceremony.state)
        .map_err(|_| AppError::internal("passkey.ceremony_not_readable"))?;
    let authentication = origin
        .webauthn()?
        .finish_passkey_authentication(response, &state)
        .map_err(|_| AppError::unauthorized("identity.bad_credentials"))?;
    let credential_key = CREDENTIAL_ID.encode(authentication.cred_id());
    let discovered = discover(handle, &credential_key)
        .await?
        .ok_or_else(|| AppError::unauthorized("identity.bad_credentials"))?;
    let counter = i64::from(authentication.counter());
    let updated: Option<CounterUpdate> = handle
        .guarded(
            "UPDATE ONLY type::record('passkey', $id) SET
               counter = IF $counter = 0 THEN counter ELSE $counter END,
               last_used_at = <datetime>$last_used_at
             WHERE revoked_at IS NONE AND user.state = 'active'
               AND ($counter = 0 OR counter = 0 OR $counter > counter)
             RETURN record::id(user) AS user",
        )
        .bind("id", discovered.id.clone())
        .bind("counter", counter)
        .bind("last_used_at", handle.now())
        .run()
        .await?
        .take(0)?;
    let Some(updated) = updated else {
        let sessions = revoke_and_end_sessions(handle, &discovered.id).await?;
        note_lifecycle(
            handle,
            "auth.passkey_counter_regressed",
            &crate::identity::Principal::system(),
            &discovered.id,
            serde_json::json!({
                "account": discovered.user,
                "passkey": discovered.id,
                "sessions": sessions,
            }),
        )
        .await;
        return Err(AppError::unauthorized("identity.bad_credentials"));
    };
    if updated.user != discovered.user {
        return Err(AppError::internal("passkey.credential_not_readable"));
    }
    let user = crate::identity::get_by_id(handle, &updated.user).await?;
    crate::identity::sign_in_with_passkey(
        handle,
        &user,
        &discovered.id,
        authentication.user_verified(),
    )
    .await
}

async fn list_for_user(handle: &Handle, user: &str) -> Result<Vec<PasskeyMetadata>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, created_at, last_used_at FROM passkey
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
             ORDER BY created_at ASC, id ASC",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The person's active passkeys, without any credential or ceremony material.
pub async fn list_registered(handle: &Handle, session: &str) -> Result<Vec<PasskeyMetadata>> {
    let owner = session_owner(handle, session).await?;
    list_for_user(handle, &owner.user).await
}

/// Metadata an authorised administrator may see for another account.
pub async fn list_for_account(handle: &Handle, user: &str) -> Result<Vec<PasskeyMetadata>> {
    list_for_user(handle, user).await
}

/// Rename one active key owned by this session's account. Sessions do not change.
pub async fn rename_registered(
    handle: &Handle,
    session: &str,
    passkey: &str,
    name: &str,
) -> Result<PasskeyMetadata> {
    let owner = session_owner(handle, session).await?;
    let name = checked_name(name)?;
    let mut response = handle
        .conn()
        .query(
            "UPDATE ONLY type::record('passkey', $id) SET name = $name
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
             RETURN record::id(id) AS id, name, created_at, last_used_at",
        )
        .bind(("id", passkey.to_string()))
        .bind(("user", owner.user))
        .bind(("name", name.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<PasskeyMetadata> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("passkey.not_found"))
}

async fn revoke_for_user(handle: &Handle, user: &str, passkey: &str) -> Result<PasskeyMetadata> {
    let mut response = handle
        .guarded(
            "LET $key = (UPDATE ONLY type::record('passkey', $id) SET revoked_at = time::now()
             WHERE user = type::record('app_user', $user) AND revoked_at IS NONE
             RETURN BEFORE);
             UPDATE session SET revoked_at = time::now()
             WHERE passkey = type::record('passkey', $id) AND revoked_at IS NONE
               AND $key IS NOT NONE;
             SELECT record::id(id) AS id, name, created_at, last_used_at FROM $key",
        )
        .bind("id", passkey.to_string())
        .bind("user", user.to_string())
        .run()
        .await?;
    let rows: Vec<PasskeyMetadata> = response.take(2)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("passkey.not_found"))
}

/// Revoke one of the person's own keys after a recent proof, ending its sessions.
pub async fn revoke_registered(
    handle: &Handle,
    session: &str,
    passkey: &str,
) -> Result<PasskeyMetadata> {
    let owner = session_owner(handle, session).await?;
    require_recent_proof(handle, &owner)?;
    revoke_for_user(handle, &owner.user, passkey).await
}

/// Revoke a key after the action layer has checked the administrator's authority.
pub async fn revoke_for_account(
    handle: &Handle,
    user: &str,
    passkey: &str,
) -> Result<PasskeyMetadata> {
    revoke_for_user(handle, user, passkey).await
}
