//! Passkey registration against real WebAuthn vectors and the tenant database.

use xlarge_platform::actions;
use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role, UserState};
use xlarge_platform::passkey::{self, CanonicalOrigin};
use xlarge_platform::registry::{self, Registry};
use xlarge_platform::reset;
use xlarge_platform::tenant::{self, NewTenant};

use crate::vectors::{
    ORIGIN, authenticate_with, authentication_vector, opened_token, origin, register_finished,
    register_one, registration_vector,
};

const CREDENTIAL: &[u8] = b"spec-206-fixed-credential";

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

async fn ready_for_actions() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok((db, handle))
}

async fn add_account(handle: &Handle, email: &str, role: Role) -> Result<String> {
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: "Passkey Owner".into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(user.id)
}

async fn signed_in_session(handle: &Handle, email: &str) -> Result<String> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    let principal = identity::authenticate(handle, &grant.token).await?;
    principal
        .session
        .ok_or_else(|| xlarge_platform::error::AppError::internal("test.session_missing"))
}

async fn person(handle: &Handle, email: &str) -> Result<String> {
    add_account(handle, email, Role::Owner).await?;
    signed_in_session(handle, email).await
}

fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    Ok(registry)
}

async fn context(db: &Db, token: &str) -> Result<Ctx> {
    Ctx::open(db, &Store::in_memory(), "acme", token).await
}

#[tokio::test]
async fn two_named_discoverable_passkeys_return_only_their_metadata() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let first = register_one(&handle, &session).await?;
    let options = serde_json::to_value(&first.options).expect("registration options");
    assert_eq!(
        options["publicKey"]["authenticatorSelection"]["userVerification"],
        "required"
    );
    assert_eq!(
        options["publicKey"]["authenticatorSelection"]["residentKey"],
        "required"
    );
    assert_eq!(
        options["publicKey"]["authenticatorSelection"]["requireResidentKey"],
        true
    );
    let first_response = registration_vector(&first, CREDENTIAL, ORIGIN, "acme.example.com");
    let first = passkey::finish_registration(
        &handle,
        &session,
        &first.ceremony,
        &first_response,
        &origin(),
    )
    .await?;

    let second = passkey::start_registration(&handle, &session, &origin(), "YubiKey").await?;
    assert_eq!(
        second
            .options
            .public_key
            .exclude_credentials
            .as_ref()
            .map(Vec::len),
        Some(1)
    );
    let second_response = registration_vector(
        &second,
        b"spec-206-second-credential",
        ORIGIN,
        "acme.example.com",
    );
    passkey::finish_registration(
        &handle,
        &session,
        &second.ceremony,
        &second_response,
        &origin(),
    )
    .await?;

    let listed = passkey::list_registered(&handle, &session).await?;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, first.id);
    assert_eq!(listed[0].name, "MacBook");
    assert_eq!(listed[1].name, "YubiKey");
    assert!(listed.iter().all(|row| row.last_used_at.is_none()));
    let wire = serde_json::to_value(&listed).expect("metadata");
    let text = wire.to_string();
    assert!(!text.contains("credential"));
    assert!(!text.contains("publicKey"));
    Ok(())
}

#[tokio::test]
async fn registration_needs_a_live_session_and_recent_proof() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let missing = passkey::start_registration(&handle, "missing", &origin(), "MacBook").await;
    assert_eq!(missing.expect_err("no session").code, "identity.no_session");

    let stale = handle.now() - chrono::Duration::minutes(11);
    handle
        .conn()
        .query("UPDATE type::record('session', $id) SET proven_at = <datetime>$stale")
        .bind(("id", session.clone()))
        .bind(("stale", stale))
        .await?
        .check()?;
    let refused = passkey::start_registration(&handle, &session, &origin(), "MacBook").await;
    assert_eq!(
        refused.expect_err("stale proof").code,
        "identity.step_up_needed"
    );
    assert!(
        passkey::list_registered(&handle, &session)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_replayed_registration_response_cannot_create_a_second_key() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let start = register_one(&handle, &session).await?;
    let response = registration_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com");
    passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin()).await?;
    let replay =
        passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin())
            .await;
    assert_eq!(
        replay.expect_err("the ceremony was spent").code,
        "passkey.ceremony_invalid"
    );
    assert_eq!(passkey::list_registered(&handle, &session).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn parallel_finish_calls_spend_one_ceremony_only_once() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let start = register_one(&handle, &session).await?;
    let response = registration_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com");
    let origin = origin();
    let (left, right) = tokio::join!(
        passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin),
        passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin)
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    assert_eq!(passkey::list_registered(&handle, &session).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn expired_and_wrong_binding_responses_leave_no_usable_key() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;

    let expired = register_one(&handle, &session).await?;
    handle
        .conn()
        .query("UPDATE type::record('passkey_ceremony', $id) SET expires_at = time::now() - 1s")
        .bind(("id", expired.ceremony.clone()))
        .await?
        .check()?;
    let response = registration_vector(&expired, CREDENTIAL, ORIGIN, "acme.example.com");
    let refused =
        passkey::finish_registration(&handle, &session, &expired.ceremony, &response, &origin())
            .await;
    assert_eq!(
        refused.expect_err("expired").code,
        "passkey.ceremony_invalid"
    );

    for (client_origin, rp_id) in [
        ("https://evil.example", "acme.example.com"),
        (ORIGIN, "evil.example"),
    ] {
        let start = register_one(&handle, &session).await?;
        let response = registration_vector(&start, CREDENTIAL, client_origin, rp_id);
        let refused =
            passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin())
                .await;
        assert_eq!(
            refused.expect_err("wrong binding").code,
            "passkey.registration_failed"
        );
    }
    assert!(
        passkey::list_registered(&handle, &session)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_credential_cannot_move_to_another_account_or_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let first = db.tenant(&TenantId::parse("acme")?).await?;
    let second = db.tenant(&TenantId::parse("other")?).await?;
    identity::migrate(&first).await?;
    identity::migrate(&second).await?;
    let first_session = person(&first, "owner@example.com").await?;
    let other_session = person(&second, "owner@example.com").await?;
    let start = register_one(&first, &first_session).await?;
    let response = registration_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com");

    let cross_workspace = passkey::finish_registration(
        &second,
        &other_session,
        &start.ceremony,
        &response,
        &origin(),
    )
    .await;
    assert_eq!(
        cross_workspace.expect_err("other workspace").code,
        "passkey.ceremony_invalid"
    );
    passkey::finish_registration(
        &first,
        &first_session,
        &start.ceremony,
        &response,
        &origin(),
    )
    .await?;

    let second_account = person(&first, "second@example.com").await?;
    let duplicate = register_one(&first, &second_account).await?;
    let response = registration_vector(&duplicate, CREDENTIAL, ORIGIN, "acme.example.com");
    let refused = passkey::finish_registration(
        &first,
        &second_account,
        &duplicate.ceremony,
        &response,
        &origin(),
    )
    .await;
    assert_eq!(refused.expect_err("duplicate").code, "db.duplicate");
    assert!(
        passkey::list_registered(&first, &second_account)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_verified_passkey_opens_a_stepped_session_and_updates_its_metadata() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let key = register_finished(&handle, &session, CREDENTIAL).await?;
    handle
        .conn()
        .query(
            "CREATE type::record('second_step_setting', 'the') SET
               required = true, by = 'test', at = time::now()",
        )
        .await?
        .check()?;

    let start = passkey::start_authentication(&handle, &origin()).await?;
    assert!(start.options.public_key.allow_credentials.is_empty());
    assert_eq!(
        serde_json::to_value(&start.options).expect("authentication options")["publicKey"]["userVerification"],
        "required"
    );
    let response = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 7, true);
    let opened =
        passkey::finish_authentication(&handle, &start.ceremony, &response, &origin()).await?;
    let token = opened_token(opened);
    identity::authenticate(&handle, &token).await?;

    let mut stored = handle
        .conn()
        .query(
            "SELECT stepped, record::id(passkey) AS passkey FROM session
             WHERE token_hash = $hash;
             SELECT counter FROM ONLY type::record('passkey', $id);",
        )
        .bind(("hash", identity::digest_of(&token)))
        .bind(("id", key.id.clone()))
        .await?;
    let session_row: Option<serde_json::Value> = stored.take(0)?;
    let counter: Option<serde_json::Value> = stored.take(1)?;
    let session_row = session_row.expect("session");
    assert_eq!(session_row["stepped"], true);
    assert_eq!(session_row["passkey"], key.id);
    assert_eq!(counter.expect("counter")["counter"], 7);
    let listed = passkey::list_registered(&handle, &session).await?;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].last_used_at.is_some());
    Ok(())
}

#[tokio::test]
async fn invalid_unverified_replayed_and_wrong_binding_assertions_share_one_refusal() -> Result<()>
{
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    register_finished(&handle, &session, CREDENTIAL).await?;

    for (credential, client_origin, rp_id, verified) in [
        (CREDENTIAL, ORIGIN, "acme.example.com", false),
        (b"unknown-credential", ORIGIN, "acme.example.com", true),
        (CREDENTIAL, "https://evil.example", "acme.example.com", true),
        (CREDENTIAL, ORIGIN, "evil.example", true),
    ] {
        let start = passkey::start_authentication(&handle, &origin()).await?;
        let response = authentication_vector(&start, credential, client_origin, rp_id, 0, verified);
        let refused =
            passkey::finish_authentication(&handle, &start.ceremony, &response, &origin()).await;
        assert_eq!(
            refused.expect_err("invalid assertion").code,
            "identity.bad_credentials"
        );
    }

    let expired = passkey::start_authentication(&handle, &origin()).await?;
    handle
        .conn()
        .query("UPDATE type::record('passkey_ceremony', $id) SET expires_at = time::now() - 1s")
        .bind(("id", expired.ceremony.clone()))
        .await?
        .check()?;
    let response = authentication_vector(&expired, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);
    assert_eq!(
        passkey::finish_authentication(&handle, &expired.ceremony, &response, &origin())
            .await
            .expect_err("expired authentication")
            .code,
        "identity.bad_credentials"
    );

    let start = passkey::start_authentication(&handle, &origin()).await?;
    let response = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);
    passkey::finish_authentication(&handle, &start.ceremony, &response, &origin()).await?;
    let replay =
        passkey::finish_authentication(&handle, &start.ceremony, &response, &origin()).await;
    assert_eq!(
        replay.expect_err("replayed assertion").code,
        "identity.bad_credentials"
    );
    Ok(())
}

#[tokio::test]
async fn an_authentication_ceremony_belongs_to_one_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let first = db.tenant(&TenantId::parse("acme")?).await?;
    let second = db.tenant(&TenantId::parse("other")?).await?;
    identity::migrate(&first).await?;
    identity::migrate(&second).await?;
    let session = person(&first, "owner@example.com").await?;
    person(&second, "owner@example.com").await?;
    register_finished(&first, &session, CREDENTIAL).await?;
    let start = passkey::start_authentication(&first, &origin()).await?;
    let response = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);

    let cross_workspace =
        passkey::finish_authentication(&second, &start.ceremony, &response, &origin()).await;
    assert_eq!(
        cross_workspace.expect_err("other workspace").code,
        "identity.bad_credentials"
    );
    passkey::finish_authentication(&first, &start.ceremony, &response, &origin()).await?;
    Ok(())
}

#[tokio::test]
async fn parallel_zero_counter_sign_ins_both_open_sessions_without_corruption() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let key = register_finished(&handle, &session, CREDENTIAL).await?;
    let left = passkey::start_authentication(&handle, &origin()).await?;
    let right = passkey::start_authentication(&handle, &origin()).await?;
    let left_response =
        authentication_vector(&left, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);
    let right_response =
        authentication_vector(&right, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);
    let origin = origin();
    let (left, right) = tokio::join!(
        passkey::finish_authentication(&handle, &left.ceremony, &left_response, &origin),
        passkey::finish_authentication(&handle, &right.ceremony, &right_response, &origin)
    );
    let left = opened_token(left?);
    let right = opened_token(right?);
    identity::authenticate(&handle, &left).await?;
    identity::authenticate(&handle, &right).await?;

    let mut stored = handle
        .conn()
        .query(
            "SELECT counter FROM ONLY type::record('passkey', $id);
             SELECT count() AS sessions FROM session
             WHERE passkey = type::record('passkey', $id) AND revoked_at IS NONE GROUP ALL;",
        )
        .bind(("id", key.id))
        .await?;
    let counter: Option<serde_json::Value> = stored.take(0)?;
    let sessions: Option<serde_json::Value> = stored.take(1)?;
    assert_eq!(counter.expect("counter")["counter"], 0);
    assert_eq!(sessions.expect("sessions")["sessions"], 2);
    Ok(())
}

#[tokio::test]
async fn parallel_positive_counters_never_leave_a_stale_value() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let key = register_finished(&handle, &session, CREDENTIAL).await?;
    let left = passkey::start_authentication(&handle, &origin()).await?;
    let right = passkey::start_authentication(&handle, &origin()).await?;
    let left_response =
        authentication_vector(&left, CREDENTIAL, ORIGIN, "acme.example.com", 1, true);
    let right_response =
        authentication_vector(&right, CREDENTIAL, ORIGIN, "acme.example.com", 2, true);
    let origin = origin();
    let (left, right) = tokio::join!(
        passkey::finish_authentication(&handle, &left.ceremony, &left_response, &origin),
        passkey::finish_authentication(&handle, &right.ceremony, &right_response, &origin)
    );
    let succeeded = usize::from(left.is_ok()) + usize::from(right.is_ok());
    assert!((1..=2).contains(&succeeded));
    if succeeded == 1 {
        assert_eq!(
            left.err()
                .or_else(|| right.err())
                .expect("one refusal")
                .code,
            "identity.bad_credentials",
            "counter 2 won; the later counter 1 is a regression"
        );
    }

    let mut stored = handle
        .conn()
        .query("SELECT counter, revoked_at FROM ONLY type::record('passkey', $id)")
        .bind(("id", key.id))
        .await?;
    let stored: Option<serde_json::Value> = stored.take(0)?;
    let stored = stored.expect("credential");
    assert_eq!(stored["counter"], 2);
    assert_eq!(stored["revoked_at"].is_null(), succeeded == 2);
    Ok(())
}

#[tokio::test]
async fn parallel_finish_calls_spend_one_authentication_challenge_only_once() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    register_finished(&handle, &session, CREDENTIAL).await?;
    let start = passkey::start_authentication(&handle, &origin()).await?;
    let response = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 0, true);
    let origin = origin();
    let (left, right) = tokio::join!(
        passkey::finish_authentication(&handle, &start.ceremony, &response, &origin),
        passkey::finish_authentication(&handle, &start.ceremony, &response, &origin)
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    assert_eq!(
        left.err()
            .or_else(|| right.err())
            .expect("one refusal")
            .code,
        "identity.bad_credentials"
    );
    Ok(())
}

#[tokio::test]
async fn a_counter_regression_revokes_only_that_key_and_its_sessions() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let first = register_finished(&handle, &session, CREDENTIAL).await?;
    let second = register_finished(&handle, &session, b"spec-206-second-credential").await?;

    let first_old = authenticate_with(&handle, CREDENTIAL, 1).await?;
    let second_live = authenticate_with(&handle, b"spec-206-second-credential", 1).await?;
    let password_live = identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await?
        .token;
    let first_new = authenticate_with(&handle, CREDENTIAL, 2).await?;

    let start = passkey::start_authentication(&handle, &origin()).await?;
    let regressed = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 1, true);
    let refused =
        passkey::finish_authentication(&handle, &start.ceremony, &regressed, &origin()).await;
    assert_eq!(
        refused.expect_err("counter regression").code,
        "identity.bad_credentials"
    );
    for token in [first_old, first_new] {
        assert_eq!(
            identity::authenticate(&handle, &token)
                .await
                .expect_err("revoked key session")
                .code,
            "identity.no_session"
        );
    }
    identity::authenticate(&handle, &second_live).await?;
    identity::authenticate(&handle, &password_live).await?;
    let listed = passkey::list_registered(&handle, &session).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, second.id);
    assert!(listed.iter().all(|listed| listed.id != first.id));
    let entries = audit::all(&handle).await?;
    let event = entries
        .iter()
        .find(|entry| entry.action == "auth.passkey_counter_regressed")
        .expect("counter regression event");
    assert_eq!(event.actor, "system");
    assert_eq!(event.subject_id.as_deref(), Some(first.id.as_str()));
    let input = event.input.as_ref().expect("internal ids");
    assert_eq!(input["passkey"], first.id);
    assert_eq!(input["sessions"].as_array().map(Vec::len), Some(2));

    let start = passkey::start_authentication(&handle, &origin()).await?;
    let revoked = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 3, true);
    assert_eq!(
        passkey::finish_authentication(&handle, &start.ceremony, &revoked, &origin())
            .await
            .expect_err("revoked credential")
            .code,
        "identity.bad_credentials"
    );
    authenticate_with(&handle, b"spec-206-second-credential", 2).await?;
    Ok(())
}

#[tokio::test]
async fn rename_keeps_sessions_and_revoke_ends_only_that_keys_sessions() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let first = register_finished(&handle, &session, CREDENTIAL).await?;
    let second = register_finished(&handle, &session, b"spec-206-second-credential").await?;
    let first_live = authenticate_with(&handle, CREDENTIAL, 1).await?;
    let second_live = authenticate_with(&handle, b"spec-206-second-credential", 1).await?;
    let password_live = identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await?
        .token;

    let stale = handle.now() - chrono::Duration::minutes(11);
    handle
        .conn()
        .query("UPDATE type::record('session', $id) SET proven_at = <datetime>$stale")
        .bind(("id", session.clone()))
        .bind(("stale", stale))
        .await?
        .check()?;
    let renamed = passkey::rename_registered(&handle, &session, &first.id, "Work laptop").await?;
    assert_eq!(renamed.name, "Work laptop");
    identity::authenticate(&handle, &first_live).await?;
    assert_eq!(
        passkey::revoke_registered(&handle, &session, &first.id)
            .await
            .expect_err("revocation needs recent proof")
            .code,
        "identity.step_up_needed"
    );

    identity::prove(&handle, &session, handle.now()).await?;
    passkey::revoke_registered(&handle, &session, &first.id).await?;
    assert_eq!(
        identity::authenticate(&handle, &first_live)
            .await
            .expect_err("the revoked key's in-flight request ends")
            .code,
        "identity.no_session"
    );
    identity::authenticate(&handle, &second_live).await?;
    identity::authenticate(&handle, &password_live).await?;
    authenticate_with(&handle, b"spec-206-second-credential", 2).await?;
    let listed = passkey::list_registered(&handle, &session).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, second.id);

    let start = passkey::start_authentication(&handle, &origin()).await?;
    let revoked = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 2, true);
    assert_eq!(
        passkey::finish_authentication(&handle, &start.ceremony, &revoked, &origin())
            .await
            .expect_err("a revoked key cannot sign in")
            .code,
        "identity.bad_credentials"
    );
    Ok(())
}

#[tokio::test]
async fn finishing_registration_also_requires_recent_proof() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let start = register_one(&handle, &session).await?;
    let response = registration_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com");
    let stale = handle.now() - chrono::Duration::minutes(11);
    handle
        .conn()
        .query("UPDATE type::record('session', $id) SET proven_at = <datetime>$stale")
        .bind(("id", session.clone()))
        .bind(("stale", stale))
        .await?
        .check()?;
    assert_eq!(
        passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin())
            .await
            .expect_err("proof went stale after the ceremony started")
            .code,
        "identity.step_up_needed"
    );
    assert!(
        passkey::list_registered(&handle, &session)
            .await?
            .is_empty()
    );
    identity::prove(&handle, &session, handle.now()).await?;
    passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin()).await?;
    assert_eq!(passkey::list_registered(&handle, &session).await?.len(), 1);
    for action in [
        "auth.passkey_register",
        "auth.passkey_register_finish",
        "auth.passkey_revoke",
    ] {
        assert!(identity::needs_step_up(action), "{action}");
    }
    assert!(!identity::needs_step_up("auth.passkey_rename"));
    Ok(())
}

#[tokio::test]
async fn administrator_metadata_and_revocation_follow_account_authority() -> Result<()> {
    let (db, handle) = ready_for_actions().await?;
    let owner_session = person(&handle, "owner@example.com").await?;
    let owner = identity::get_user(&handle, "owner@example.com").await?;
    let owner_key = register_finished(&handle, &owner_session, CREDENTIAL).await?;
    let owner_key_live = authenticate_with(&handle, CREDENTIAL, 1).await?;
    let other_owner = add_account(&handle, "other-owner@example.com", Role::Owner).await?;
    let other_owner_session = signed_in_session(&handle, "other-owner@example.com").await?;
    let other_owner_key = register_finished(
        &handle,
        &other_owner_session,
        b"spec-206-other-owner-credential",
    )
    .await?;
    let manager = add_account(&handle, "manager@example.com", Role::Manager).await?;
    let peer = add_account(&handle, "peer@example.com", Role::Manager).await?;
    let peer_session = signed_in_session(&handle, "peer@example.com").await?;
    let peer_key = register_finished(&handle, &peer_session, b"spec-206-peer-credential").await?;
    let staff = add_account(&handle, "staff@example.com", Role::Staff).await?;
    let staff_session = signed_in_session(&handle, "staff@example.com").await?;
    let staff_key =
        register_finished(&handle, &staff_session, b"spec-206-staff-credential").await?;
    assert_eq!(
        passkey::rename_registered(&handle, &other_owner_session, &owner_key.id, "Not mine")
            .await
            .expect_err("another account's key cannot be renamed")
            .code,
        "passkey.not_found"
    );
    assert_eq!(
        passkey::revoke_registered(&handle, &other_owner_session, &owner_key.id)
            .await
            .expect_err("another account's key cannot be revoked")
            .code,
        "passkey.not_found"
    );
    identity::authenticate(&handle, &owner_key_live).await?;
    let registry = registry()?;
    let manager_token = identity::sign_in(&handle, "manager@example.com", "a long enough password")
        .await?
        .token;
    let manager_ctx = context(&db, &manager_token).await?;

    for (account, key) in [(&owner.id, &owner_key.id), (&peer, &peer_key.id)] {
        assert_eq!(
            registry
                .call(
                    &manager_ctx,
                    "identity.passkeys",
                    serde_json::json!({ "id": account })
                )
                .await
                .expect_err("an owner and a peer are outside a manager's authority")
                .code,
            "action.not_allowed"
        );
        assert_eq!(
            registry
                .call(
                    &manager_ctx,
                    "identity.passkey_revoke",
                    serde_json::json!({ "account": account, "id": key }),
                )
                .await
                .expect_err("unauthorised revocation")
                .code,
            "action.not_allowed"
        );
    }
    assert_eq!(
        passkey::list_for_account(&handle, &owner.id).await?.len(),
        1
    );
    assert_eq!(passkey::list_for_account(&handle, &peer).await?.len(), 1);

    let shown = registry
        .call(
            &manager_ctx,
            "identity.passkeys",
            serde_json::json!({ "id": staff }),
        )
        .await?;
    assert_eq!(shown.as_array().map(Vec::len), Some(1));
    assert_eq!(shown[0]["id"], staff_key.id);
    let text = shown.to_string();
    for forbidden in ["credential", "publicKey", "userHandle", "attestation"] {
        assert!(!text.contains(forbidden), "{forbidden} leaked: {text}");
    }
    registry
        .call(
            &manager_ctx,
            "identity.passkey_revoke",
            serde_json::json!({ "account": staff, "id": staff_key.id }),
        )
        .await?;
    assert!(passkey::list_for_account(&handle, &staff).await?.is_empty());
    let entries = audit::all(&handle).await?;
    let event = entries
        .iter()
        .find(|entry| entry.action == "identity.passkey_revoke")
        .expect("administrator revocation event");
    assert_eq!(event.actor, manager);
    assert_eq!(event.input.as_ref().expect("target")["account"], staff);
    assert_eq!(event.after.as_ref().expect("metadata")["id"], staff_key.id);
    assert_eq!(
        event.before.as_ref().expect("acting session")["session"].as_str(),
        manager_ctx.principal().session.as_deref()
    );

    let owner_token = identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await?
        .token;
    let owner_ctx = context(&db, &owner_token).await?;
    assert_eq!(
        registry
            .call(
                &owner_ctx,
                "identity.passkey_revoke",
                serde_json::json!({ "account": owner.id, "id": owner_key.id }),
            )
            .await
            .expect_err("the administrator route is never for oneself")
            .code,
        "action.not_allowed"
    );
    registry
        .call(
            &owner_ctx,
            "identity.passkey_revoke",
            serde_json::json!({ "account": other_owner, "id": other_owner_key.id }),
        )
        .await?;
    assert!(
        passkey::list_for_account(&handle, &other_owner)
            .await?
            .is_empty()
    );
    assert_eq!(
        registry
            .call(
                &owner_ctx,
                "identity.passkey_register",
                serde_json::json!({})
            )
            .await
            .expect_err("an administrator can never add a key")
            .code,
        "action.unknown"
    );
    assert_eq!(manager_ctx.principal().user, manager);
    Ok(())
}

#[tokio::test]
async fn mail_recovery_allows_a_replacement_only_after_new_proof() -> Result<()> {
    let handle = ready().await?;
    let original_session = person(&handle, "owner@example.com").await?;
    register_finished(&handle, &original_session, CREDENTIAL).await?;
    let asked = reset::ask(&handle, "owner@example.com", "192.0.2.10", handle.now()).await?;
    let mail = asked
        .mail
        .expect("the active account receives recovery mail");
    reset::reset(&handle, &mail.token, "a replacement long password").await?;

    let grant =
        identity::sign_in(&handle, "owner@example.com", "a replacement long password").await?;
    let principal = identity::authenticate(&handle, &grant.token).await?;
    let recovered = principal.session.expect("person session");
    let stale = handle.now() - chrono::Duration::minutes(11);
    handle
        .conn()
        .query("UPDATE type::record('session', $id) SET proven_at = <datetime>$stale")
        .bind(("id", recovered.clone()))
        .bind(("stale", stale))
        .await?
        .check()?;
    assert_eq!(
        register_one(&handle, &recovered)
            .await
            .expect_err("a recovered session must prove itself")
            .code,
        "identity.step_up_needed"
    );
    identity::prove(&handle, &recovered, handle.now()).await?;
    let replacement = register_finished(&handle, &recovered, b"spec-206-replacement").await?;

    let entries = audit::all(&handle).await?;
    let event = entries
        .iter()
        .find(|entry| entry.action == "auth.passkey_recovery_replacement")
        .expect("recovery replacement event");
    assert_eq!(event.actor, principal.user);
    assert_eq!(event.subject_id.as_deref(), Some(replacement.id.as_str()));
    assert_eq!(
        event.input.as_ref().expect("ids")["account"],
        principal.user
    );
    assert_eq!(
        event.input.as_ref().expect("ids")["passkey"],
        replacement.id
    );
    assert_eq!(event.input.as_ref().expect("ids")["session"], recovered);
    register_finished(&handle, &recovered, b"spec-206-another-replacement").await?;
    let entries = audit::all(&handle).await?;
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.action == "auth.passkey_recovery_replacement")
            .count(),
        1,
        "only the first key after this recovery is its replacement"
    );
    Ok(())
}

#[tokio::test]
async fn closing_an_account_makes_its_passkey_unusable() -> Result<()> {
    let handle = ready().await?;
    person(&handle, "owner@example.com").await?;
    add_account(&handle, "staff@example.com", Role::Staff).await?;
    let staff_session = signed_in_session(&handle, "staff@example.com").await?;
    register_finished(&handle, &staff_session, CREDENTIAL).await?;
    let start = passkey::start_authentication(&handle, &origin()).await?;
    let response = authentication_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com", 1, true);
    identity::set_state(&handle, "staff@example.com", UserState::Disabled).await?;
    assert_eq!(
        passkey::finish_authentication(&handle, &start.ceremony, &response, &origin())
            .await
            .expect_err("a closed account's key cannot sign in")
            .code,
        "identity.bad_credentials"
    );
    assert_eq!(
        passkey::list_registered(&handle, &staff_session)
            .await
            .expect_err("closure ends the old session")
            .code,
        "identity.no_session"
    );
    Ok(())
}

#[tokio::test]
async fn management_audit_names_actors_and_internal_ids_without_credential_material() -> Result<()>
{
    let (db, handle) = ready_for_actions().await?;
    let session = person(&handle, "owner@example.com").await?;
    let first = register_finished(&handle, &session, CREDENTIAL).await?;
    let second = register_finished(&handle, &session, b"spec-206-second-credential").await?;
    let token = identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await?
        .token;
    let ctx = context(&db, &token).await?;
    let registry = registry()?;
    let listed = registry
        .call(&ctx, "auth.passkeys", serde_json::json!({}))
        .await?;
    assert_eq!(listed.as_array().map(Vec::len), Some(2));
    registry
        .call(
            &ctx,
            "auth.passkey_rename",
            serde_json::json!({ "id": first.id, "name": "Work laptop" }),
        )
        .await?;
    registry
        .call(
            &ctx,
            "auth.passkey_revoke",
            serde_json::json!({ "id": second.id }),
        )
        .await?;

    let entries = audit::all(&handle).await?;
    for (action, id) in [
        ("auth.passkey_rename", first.id),
        ("auth.passkey_revoke", second.id),
    ] {
        let entry = entries
            .iter()
            .find(|entry| entry.action == action)
            .expect("lifecycle event");
        assert_eq!(entry.actor, ctx.principal().user);
        assert_eq!(entry.kind, "person");
        assert_eq!(entry.after.as_ref().expect("metadata")["id"], id);
        let before = entry.before.as_ref().expect("actor and internal ids");
        assert_eq!(before["account"], ctx.principal().user);
        assert_eq!(
            before["session"].as_str(),
            ctx.principal().session.as_deref()
        );
        assert_eq!(before["passkey"], id);
    }
    let text = serde_json::to_string(&entries).expect("audit JSON");
    for forbidden in [
        "spec-206-fixed-credential",
        "spec-206-second-credential",
        "credentialKey",
        "publicKey",
        "userHandle",
        "attestationObject",
        "authenticatorData",
        "clientDataJSON",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} leaked: {text}");
    }
    assert!(audit::verify(&handle).await?.is_whole());
    Ok(())
}

#[test]
fn webauthn_secrets_are_redacted_at_every_depth() {
    let hidden = registry::redact(serde_json::json!({
        "account": "account-internal-id",
        "passkey": "passkey-internal-id",
        "ceremony": "ceremony-secret",
        "response": {
            "rawId": "credential-secret",
            "response": {
                "authenticatorData": "authenticator-secret",
                "clientDataJSON": "client-data-secret",
                "signature": "signature-secret",
                "userHandle": "user-handle-secret",
            },
        },
        "options": { "publicKey": { "challenge": "challenge-secret" } },
        "credentialId": "credential-id-secret",
        "publicKey": "public-key-secret",
        "attestation": "attestation-secret",
        "userAgent": "user-agent-secret",
    }));
    let text = hidden.to_string();
    for secret in [
        "ceremony-secret",
        "credential-secret",
        "authenticator-secret",
        "client-data-secret",
        "signature-secret",
        "user-handle-secret",
        "challenge-secret",
        "credential-id-secret",
        "public-key-secret",
        "attestation-secret",
        "user-agent-secret",
    ] {
        assert!(!text.contains(secret), "{secret} survived: {text}");
    }
    assert_eq!(hidden["account"], "account-internal-id");
    assert_eq!(hidden["passkey"], "passkey-internal-id");
    assert_eq!(hidden["response"], "[redacted]");
    assert_eq!(hidden["options"], "[redacted]");
}

#[tokio::test]
async fn account_erasure_removes_credentials_ceremonies_and_the_user_handle() -> Result<()> {
    let handle = ready().await?;
    let session = person(&handle, "owner@example.com").await?;
    let start = register_one(&handle, &session).await?;
    let response = registration_vector(&start, CREDENTIAL, ORIGIN, "acme.example.com");
    passkey::finish_registration(&handle, &session, &start.ceremony, &response, &origin()).await?;
    register_one(&handle, &session).await?;
    let user = identity::get_user(&handle, "owner@example.com").await?;

    identity::delete_account(&handle, &user.id).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT count() AS credentials FROM passkey GROUP ALL;
             SELECT count() AS ceremonies FROM passkey_ceremony GROUP ALL;
             SELECT passkey_user_id FROM ONLY type::record('app_user', $id);",
        )
        .bind(("id", user.id))
        .await?;
    let credentials: Option<serde_json::Value> = response.take(0)?;
    let ceremonies: Option<serde_json::Value> = response.take(1)?;
    let account: Option<serde_json::Value> = response.take(2)?;
    assert_eq!(credentials.expect("count")["credentials"], 0);
    assert_eq!(ceremonies.expect("count")["ceremonies"], 0);
    assert!(account.expect("account")["passkey_user_id"].is_null());
    Ok(())
}

#[test]
fn canonical_origins_are_https_or_loopback_and_have_no_path() {
    assert!(CanonicalOrigin::parse("http://acme.example.com").is_err());
    assert!(CanonicalOrigin::parse("https://acme.example.com/a").is_err());
    assert!(CanonicalOrigin::parse("https://acme.example.com/?x=1").is_err());
    assert!(CanonicalOrigin::parse("http://localhost:3000").is_ok());
    assert!(CanonicalOrigin::parse("http://127.0.0.1:3000").is_ok());
    assert!(CanonicalOrigin::parse("https://acme.example.com").is_ok());
}
