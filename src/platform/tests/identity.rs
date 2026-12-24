//! What the door does when it is pushed: right password, wrong password, a
//! password tried six times, a code that has been spent, a session that was
//! revoked, and a role that changed under a token still in someone's hand.

use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, MAX_FAILED_SIGN_INS, NewUser, Principal, Role, UserState};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant, State};

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

/// The same workspace, registered in the platform database as well, so that a
/// context can be opened against it and the platform's own actions can be
/// called the way a request calls them.
async fn registered() -> Result<(Db, Handle)> {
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

/// The platform's own actions, exactly as the server registers them.
fn actions() -> Registry {
    let mut registry = Registry::new();
    registry
        .add(xlarge_platform::actions::definitions())
        .expect("the platform's own actions, with no two names alike");
    registry
}

fn owner() -> NewUser {
    NewUser {
        email: "Ahmet@Example.com".into(),
        name: "Ahmet".into(),
        role: Role::Owner,
        password: Some("a long enough password".into()),
    }
}

/// Somebody else who works here, with a password of their own.
fn colleague(email: &str, name: &str, role: Role, password: &str) -> NewUser {
    NewUser {
        email: email.into(),
        name: name.into(),
        role,
        password: Some(password.into()),
    }
}

#[tokio::test]
// invariant 84
async fn a_password_lets_its_owner_in_and_nobody_else() -> Result<()> {
    let handle = ready().await?;
    let user = identity::create_user(&handle, owner()).await?;
    // The address is kept as one thing, whatever case it was typed in.
    assert_eq!(user.email, "ahmet@example.com");
    assert_eq!(user.state()?, UserState::Active);

    let grant = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    assert_eq!(grant.token.len(), 64);
    assert!(grant.expires_at > chrono::Utc::now());

    let principal = identity::authenticate(&handle, &grant.token).await?;
    assert_eq!(principal.email, "ahmet@example.com");
    assert_eq!(principal.role, Role::Owner);
    assert!(!principal.is_system());

    let wrong = identity::sign_in(&handle, "ahmet@example.com", "a long enough passwore").await;
    assert_eq!(wrong.expect_err("refused").code, "identity.bad_credentials");
    Ok(())
}

#[tokio::test]
async fn an_unknown_address_is_answered_exactly_like_a_wrong_password() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    let unknown = identity::sign_in(&handle, "nobody@example.com", "whatever").await;
    let wrong = identity::sign_in(&handle, "ahmet@example.com", "whatever").await;

    // Two different truths, one answer. Telling them apart tells a stranger
    // who works here.
    let unknown = unknown.expect_err("refused");
    let wrong = wrong.expect_err("refused");
    assert_eq!(unknown.code, wrong.code);
    assert_eq!(unknown.status, wrong.status);
    assert_eq!(unknown.code, "identity.bad_credentials");
    assert_eq!(unknown.status, 401);

    // And asking for a code for an address nobody has does not say so either.
    assert!(
        identity::request_code(&handle, "nobody@example.com")
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
// invariant 72 93
async fn enough_wrong_passwords_lock_the_account_for_a_while() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    for attempt in 1..=MAX_FAILED_SIGN_INS {
        let err = identity::sign_in(&handle, "ahmet@example.com", "wrong")
            .await
            .expect_err("refused");
        assert_eq!(err.code, "identity.bad_credentials", "attempt {attempt}");
    }

    // The right password no longer helps, which is the whole point. And the
    // answer is the ordinary one, so the person guessing is not told they have
    // found a real account or when to come back.
    let locked = identity::sign_in(&handle, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("locked");
    assert_eq!(locked.code, "identity.bad_credentials");
    assert_eq!(locked.status, 401);

    // The count is in the database, not in one process's memory: a second
    // server sees the same lock and a restart does not clear it.
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(user.failed_attempts, MAX_FAILED_SIGN_INS);
    assert!(user.locked_until.is_some());
    Ok(())
}

#[tokio::test]
async fn a_code_lets_someone_in_once() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "invited@example.com".into(),
            name: "Invited".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;

    // Invited, with no password at all: the code is the only way in.
    let user = identity::get_user(&handle, "invited@example.com").await?;
    assert_eq!(user.state()?, UserState::Invited);

    let code = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a code for a known address");
    assert_eq!(code.code.len(), 6);

    let wrong = identity::sign_in_with_code(&handle, "invited@example.com", "000000")
        .await
        .expect_err("refused");
    assert_eq!(wrong.code, "identity.bad_credentials", "{:?}", wrong.params);

    let grant = identity::sign_in_with_code(&handle, "invited@example.com", &code.code).await?;
    assert_eq!(grant.user.email, "invited@example.com");
    // Using the code proves the address, so the invitation is accepted by it.
    assert_eq!(
        identity::get_user(&handle, "invited@example.com")
            .await?
            .state()?,
        UserState::Active
    );

    // A code is spent when it is used. A second sign-in needs a second code.
    let again = identity::sign_in_with_code(&handle, "invited@example.com", &code.code)
        .await
        .expect_err("spent");
    assert_eq!(again.code, "identity.bad_credentials", "{:?}", again.params);
    Ok(())
}

/// Five wrong codes spend every live code of the person and nothing else:
/// the account is not locked, a fresh code lets them in at once. The lock is
/// the password's, where guesses are unlimited otherwise; a code limits
/// itself (ADR 0030; measured 2026-09-29: with the lock, anybody who knew an
/// address could shut its owner out for fifteen minutes).
#[tokio::test]
async fn five_wrong_codes_spend_the_code_and_not_the_account() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "invited@example.com".into(),
            name: "Invited".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let code = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a code");
    for guess in ["000000", "111111", "222222", "333333", "444444"] {
        let (refused, locked) = identity::sign_in_at_the_door(
            &handle,
            "invited@example.com",
            identity::Credential::Code(guess),
        )
        .await;
        assert_eq!(refused.expect_err("wrong").code, "identity.bad_credentials");
        assert!(!locked, "a wrong code never locks the account");
    }
    let user = identity::get_user(&handle, "invited@example.com").await?;
    assert!(user.locked_until.is_none(), "not locked");
    assert_eq!(user.failed_attempts, 0, "not counted against the account");
    let spent = identity::sign_in_with_code(&handle, "invited@example.com", &code.code)
        .await
        .expect_err("five guesses spent the code");
    assert_eq!(spent.code, "identity.bad_credentials");
    let fresh = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a fresh code, at once");
    let grant = identity::sign_in_with_code(&handle, "invited@example.com", &fresh.code).await?;
    assert_eq!(grant.user.email, "invited@example.com");
    Ok(())
}

#[tokio::test]
async fn a_session_that_was_revoked_or_has_run_out_is_not_a_session() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    let grant = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    identity::authenticate(&handle, &grant.token).await?;

    identity::revoke_token(&handle, &grant.token).await?;
    let err = identity::authenticate(&handle, &grant.token)
        .await
        .expect_err("revoked");
    assert_eq!(err.code, "identity.no_session");
    assert_eq!(err.status, 401);

    // And a session that simply ran out, without anyone revoking it.
    let second = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    handle
        .conn()
        .query("UPDATE session SET expires_at = time::now() - 1d WHERE revoked_at IS NONE")
        .await?
        .check()?;
    let err = identity::authenticate(&handle, &second.token)
        .await
        .expect_err("expired");
    assert_eq!(err.code, "identity.no_session");

    // A token nobody ever issued is refused the same way.
    let err = identity::authenticate(&handle, &"0".repeat(64))
        .await
        .expect_err("invented");
    assert_eq!(err.code, "identity.no_session");
    Ok(())
}

#[tokio::test]
async fn a_role_change_ends_every_session_that_person_was_holding() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "second@example.com".into(),
            name: "Second".into(),
            role: Role::Manager,
            password: Some("another long password".into()),
        },
    )
    .await?;

    let grant = identity::sign_in(&handle, "second@example.com", "another long password").await?;
    assert_eq!(
        identity::sessions_of(&handle, &grant.user.id).await?.len(),
        1
    );

    identity::set_role(&handle, "second@example.com", Role::Staff).await?;

    // The old token cannot go on acting with the authority it had.
    let err = identity::authenticate(&handle, &grant.token)
        .await
        .expect_err("the token is done");
    assert_eq!(err.code, "identity.no_session");
    assert!(
        identity::sessions_of(&handle, &grant.user.id)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
// invariant 109
async fn a_password_change_ends_the_sessions_that_came_before_it() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    let old = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;

    identity::set_password(&handle, "ahmet@example.com", "a different long password").await?;

    let err = identity::authenticate(&handle, &old.token)
        .await
        .expect_err("the old token is done");
    assert_eq!(err.code, "identity.no_session");
    identity::sign_in(&handle, "ahmet@example.com", "a different long password").await?;
    Ok(())
}

/// A password or role write that cannot end the old sessions must not keep
/// the new authority. The two writes are one transaction: a refusal on the
/// session row rolls the authority back with it.
#[tokio::test]
async fn a_refused_session_end_rolls_the_password_and_the_role_back() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "second@example.com",
            "Second",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;
    let owner_session =
        identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let manager_session =
        identity::sign_in(&handle, "second@example.com", "another long password").await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refuse_ending_a_session ON TABLE session
             WHEN $event = 'UPDATE'
                  AND $before.revoked_at = NONE
                  AND $after.revoked_at != NONE
             THEN { THROW '{\"code\":\"test.session_stays\"}' };",
        )
        .await?
        .check()?;

    let err = identity::set_password(&handle, "ahmet@example.com", "a different long password")
        .await
        .expect_err("the session could not be ended");
    assert_eq!(err.code, "test.session_stays");
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    identity::authenticate(&handle, &owner_session.token).await?;

    let err = identity::set_role(&handle, "second@example.com", Role::Staff)
        .await
        .expect_err("the session could not be ended");
    assert_eq!(err.code, "test.session_stays");
    let manager = identity::get_user(&handle, "second@example.com").await?;
    assert_eq!(manager.role()?, Role::Manager);
    identity::authenticate(&handle, &manager_session.token).await?;
    Ok(())
}

/// Closing an account that cannot end the old sessions must not keep the
/// account closed. Reopening it would otherwise bring those tokens back.
#[tokio::test]
async fn a_refused_session_end_rolls_a_closed_account_back() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "leaver@example.com",
            "Leaver",
            Role::Staff,
            "another long password",
        ),
    )
    .await?;
    let session = identity::sign_in(&handle, "leaver@example.com", "another long password").await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refuse_ending_a_session ON TABLE session
             WHEN $event = 'UPDATE'
                  AND $before.revoked_at = NONE
                  AND $after.revoked_at != NONE
             THEN { THROW '{\"code\":\"test.session_stays\"}' };",
        )
        .await?
        .check()?;

    let err = identity::set_state(&handle, "leaver@example.com", UserState::Disabled)
        .await
        .expect_err("the session could not be ended");
    assert_eq!(err.code, "test.session_stays");
    let leaver = identity::get_user(&handle, "leaver@example.com").await?;
    assert_eq!(leaver.state()?, UserState::Active);
    identity::authenticate(&handle, &session.token).await?;
    Ok(())
}

/// A role write that cannot end the delegations that named this owner must
/// not keep the new role. The two writes are one transaction: a refusal on
/// the manager's row rolls the authority back with it.
#[tokio::test]
async fn a_refused_delegation_end_rolls_the_role_back() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "other@example.com",
            "Other",
            Role::Owner,
            "another long password",
        ),
    )
    .await?;
    let manager = identity::create_user(
        &handle,
        colleague(
            "manager@example.com",
            "Manager",
            Role::Manager,
            "a manager password",
        ),
    )
    .await?;
    let owner = identity::get_user(&handle, "ahmet@example.com").await?;
    handle
        .conn()
        .query(
            "UPDATE type::record('app_user', $id) SET
                 delegation = { owner: $owner }, version += 1",
        )
        .bind(("id", manager.id.clone()))
        .bind(("owner", owner.id.clone()))
        .await?
        .check()?;
    let session = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refuse_ending_a_delegation ON TABLE app_user
             WHEN $event = 'UPDATE'
                  AND $before.delegation != NONE
                  AND $after.delegation = NONE
             THEN { THROW '{\"code\":\"test.delegation_stays\"}' };",
        )
        .await?
        .check()?;

    let err = identity::set_role(&handle, "ahmet@example.com", Role::Staff)
        .await
        .expect_err("the delegation could not be ended");
    assert_eq!(err.code, "test.delegation_stays");
    let still = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(still.role()?, Role::Owner);
    identity::authenticate(&handle, &session.token).await?;
    let held = identity::get_user(&handle, "manager@example.com").await?;
    assert!(held.delegation.is_some());
    Ok(())
}

#[tokio::test]
// invariant 63
async fn the_last_owner_cannot_be_demoted_or_disabled() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    let err = identity::set_role(&handle, "ahmet@example.com", Role::Manager)
        .await
        .expect_err("a tenant without an owner is a tenant nobody can administer");
    assert_eq!(err.code, "identity.last_owner");

    // With a second owner in place the same move is allowed.
    identity::create_user(
        &handle,
        NewUser {
            email: "other@example.com".into(),
            name: "Other".into(),
            role: Role::Owner,
            password: Some("yet another long password".into()),
        },
    )
    .await?;
    let moved = identity::set_role(&handle, "ahmet@example.com", Role::Manager).await?;
    assert_eq!(moved.role()?, Role::Manager);
    Ok(())
}

#[tokio::test]
// invariant 53 101 102 103
async fn people_belong_to_their_tenant_and_to_no_other() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let globex = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&globex).await?;

    identity::create_user(&acme, owner()).await?;
    let grant = identity::sign_in(&acme, "ahmet@example.com", "a long enough password").await?;

    // The same address is a different person in another tenant, and a token
    // from one is worth nothing in the other. Not because a query filters it
    // out, but because the row is not in that database at all.
    assert!(identity::list_users(&globex).await?.is_empty());
    let err = identity::authenticate(&globex, &grant.token)
        .await
        .expect_err("another tenant's token");
    assert_eq!(err.code, "identity.no_session");

    identity::create_user(
        &globex,
        NewUser {
            email: "ahmet@example.com".into(),
            name: "Ahmet at Globex".into(),
            role: Role::Staff,
            password: Some("a completely different password".into()),
        },
    )
    .await?;
    assert_eq!(identity::list_users(&globex).await?.len(), 1);
    assert_eq!(identity::list_users(&acme).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_disabled_person_is_turned_away_at_the_door() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "leaver@example.com".into(),
            name: "Leaver".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "leaver@example.com", "a long enough password").await?;

    handle
        .conn()
        .query("UPDATE app_user SET state = 'disabled' WHERE email = 'leaver@example.com'")
        .await?
        .check()?;

    let err = identity::authenticate(&handle, &grant.token)
        .await
        .expect_err("disabled");
    assert_eq!(err.code, "identity.disabled");
    // At the door a closed account is answered like any wrong attempt: the
    // person holding a token already proved who they are, a stranger has not.
    let err = identity::sign_in(&handle, "leaver@example.com", "a long enough password")
        .await
        .expect_err("disabled");
    assert_eq!(err.code, "identity.bad_credentials");
    Ok(())
}

#[tokio::test]
async fn inviting_the_same_person_twice_does_not_make_a_second_account() -> Result<()> {
    let handle = ready().await?;
    let first = identity::create_user(&handle, owner()).await?;
    let again = identity::create_user(
        &handle,
        NewUser {
            email: "AHMET@example.com".into(),
            name: "Someone else".into(),
            role: Role::Staff,
            password: Some("a different long password".into()),
        },
    )
    .await?;

    assert_eq!(again.id, first.id, "the same person, not a second account");
    assert_eq!(again.name, "Ahmet", "and not quietly renamed or demoted");
    assert_eq!(again.role()?, Role::Owner);
    assert_eq!(identity::list_users(&handle).await?.len(), 1);
    Ok(())
}

#[test]
fn the_machine_has_a_principal_of_its_own() {
    let system = Principal::system();
    assert!(system.is_system());
    assert!(system.session.is_none(), "no session issued it");
    assert_eq!(system.role, Role::Owner);
}

#[tokio::test]
async fn a_locked_account_is_answered_exactly_like_an_address_nobody_has() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    for _ in 0..MAX_FAILED_SIGN_INS {
        let _ = identity::sign_in(&handle, "ahmet@example.com", "wrong").await;
    }

    let locked = identity::sign_in(&handle, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("locked");
    let unknown = identity::sign_in(&handle, "nobody@example.com", "a long enough password")
        .await
        .expect_err("unknown");
    // Telling them apart would tell a stranger that the address exists, and
    // tell the person guessing at it when to come back.
    assert_eq!(locked.code, unknown.code);
    assert_eq!(locked.status, unknown.status);
    assert_eq!(locked.params, unknown.params);
    Ok(())
}

#[tokio::test]
// invariant 74
async fn guesses_arriving_together_are_all_counted() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    // Twenty wrong passwords at once. Counted by adding one in Rust to what each
    // request read, most of them would land as the same number.
    let mut guesses = Vec::new();
    for _ in 0..20 {
        let handle = handle.clone();
        guesses.push(tokio::spawn(async move {
            identity::sign_in(&handle, "ahmet@example.com", "wrong").await
        }));
    }
    for guess in guesses {
        let refused = guess.await.expect("ran").expect_err("wrong");
        assert_eq!(refused.code, "identity.bad_credentials");
    }

    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert!(
        user.locked_until.is_some(),
        "twenty parallel guesses must lock the account"
    );
    let err = identity::sign_in(&handle, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("locked now");
    assert_eq!(err.code, "identity.bad_credentials");
    Ok(())
}

/// And counted once each where the console counts a wrong code from its app
/// (`count_failure`, spec 080). A mistake there was three statements that each
/// committed on their own, run again whole when one collided: a count that had
/// already landed landed twice, and an account could lock before its fifth
/// mistake (the company's SurrealDB notes, 2026-10-15). One transaction now,
/// which a collision leaves unwritten.
#[tokio::test]
// invariant 74
async fn mistakes_counted_together_are_each_counted_once() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    let id = identity::get_user(&handle, "ahmet@example.com").await?.id;

    let counts = (1..MAX_FAILED_SIGN_INS).map(|_| {
        let handle = handle.clone();
        let id = id.clone();
        tokio::spawn(async move { identity::count_failure(&handle, &id).await })
    });
    for counted in futures::future::join_all(counts).await {
        assert!(!counted.expect("ran")?, "not the one that locks");
    }

    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(user.failed_attempts, MAX_FAILED_SIGN_INS - 1);
    assert!(
        user.locked_until.is_none(),
        "not locked before the last mistake"
    );
    Ok(())
}

/// The same for a code: wrong ones arriving together, one fewer than spend it,
/// leave it good.
#[tokio::test]
async fn wrong_codes_arriving_together_are_each_counted_once() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "invited@example.com".into(),
            name: "Invited".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let code = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a code");

    let wrong: Vec<String> = ["000000", "111111", "222222", "333333", "444444", "555555"]
        .into_iter()
        .filter(|guess| *guess != code.code)
        .take(usize::try_from(identity::MAX_CODE_ATTEMPTS - 1).expect("small"))
        .map(str::to_string)
        .collect();
    let guesses = wrong.into_iter().map(|guess| {
        let handle = handle.clone();
        tokio::spawn(async move {
            identity::sign_in_with_code(&handle, "invited@example.com", &guess).await
        })
    });
    for guess in futures::future::join_all(guesses).await {
        let refused = guess.expect("ran").expect_err("wrong");
        assert_eq!(refused.code, "identity.bad_credentials");
    }

    let grant = identity::sign_in_with_code(&handle, "invited@example.com", &code.code).await?;
    assert_eq!(grant.user.email, "invited@example.com");
    Ok(())
}

#[tokio::test]
async fn the_first_mistake_after_a_lockout_is_the_first_mistake() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    for _ in 0..MAX_FAILED_SIGN_INS {
        let _ = identity::sign_in(&handle, "ahmet@example.com", "wrong").await;
    }
    // The quarter of an hour passes.
    handle
        .conn()
        .query(
            "UPDATE app_user SET locked_until = time::now() - 1m WHERE email = 'ahmet@example.com'",
        )
        .await?
        .check()?;

    let _ = identity::sign_in(&handle, "ahmet@example.com", "one typo").await;
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(user.failed_attempts, 1, "the count starts again");
    assert!(
        user.locked_until.is_none(),
        "and one typo does not lock the account again"
    );
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    Ok(())
}

#[tokio::test]
// invariant 88
async fn somebody_who_leaves_stops_being_able_to_come_in_straight_away() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "leaver@example.com".into(),
            name: "Leaver".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let session =
        identity::sign_in(&handle, "leaver@example.com", "a long enough password").await?;

    identity::set_state(&handle, "leaver@example.com", UserState::Disabled).await?;
    assert!(
        identity::authenticate(&handle, &session.token)
            .await
            .is_err(),
        "the session they already had ends with the account"
    );
    let err = identity::sign_in(&handle, "leaver@example.com", "a long enough password")
        .await
        .expect_err("closed");
    assert_eq!(err.code, "identity.bad_credentials");

    identity::set_state(&handle, "leaver@example.com", UserState::Active).await?;
    identity::sign_in(&handle, "leaver@example.com", "a long enough password").await?;

    // The last owner cannot be closed, by this path as by any other.
    let err = identity::set_state(&handle, "ahmet@example.com", UserState::Disabled)
        .await
        .expect_err("somebody has to own the workspace");
    assert_eq!(err.code, "identity.last_owner");
    Ok(())
}

/// A password hash written by an earlier build of this product, kept verbatim.
///
/// argon2id, the crate's default parameters at the time: m=19456, t=2, p=1.
/// Nothing generates this; it is a record of what is already sitting in the
/// databases of anybody who installed the product.
const A_HASH_FROM_AN_EARLIER_BUILD: &str = "$argon2id$v=19$m=19456,t=2,p=1$TxmjtX5JNrs/rwaQnkA50g$0m9oRbvvj0JfQrhzSG0PGe+1SsvHY2s2Gt8iwLnCQ98";

#[tokio::test]
async fn a_password_hashed_by_an_earlier_build_still_opens_the_door() -> Result<()> {
    // The one upgrade that cannot be rolled back by reinstalling: a hashing
    // change locks every existing person out of their own workspace, and the
    // only symptom is that the right password stops working. So the stored
    // shape is pinned here rather than trusted to a version number.
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    handle
        .conn()
        .query("UPDATE app_user SET password_hash = $hash WHERE email = 'ahmet@example.com'")
        .bind(("hash", A_HASH_FROM_AN_EARLIER_BUILD))
        .await?
        .check()?;

    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let wrong = identity::sign_in(&handle, "ahmet@example.com", "the wrong password").await;
    assert!(wrong.is_err(), "and the wrong one still does not");
    Ok(())
}

#[tokio::test]
async fn a_password_hashed_today_is_argon2id_with_a_salt_of_its_own() -> Result<()> {
    // Not the parameters, which may be raised deliberately, but the algorithm
    // and the fact that two people with one password do not share a hash.
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "ayse@example.com".into(),
            name: "Ayse".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let mut response = handle
        .conn()
        .query("SELECT email, password_hash FROM app_user ORDER BY email")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    let hashes: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["password_hash"].as_str())
        .collect();
    assert_eq!(hashes.len(), 2);
    for hash in &hashes {
        assert!(hash.starts_with("$argon2id$v=19$"), "{hash}");
    }
    assert_ne!(
        hashes[0], hashes[1],
        "the same password must not hash to the same thing twice"
    );
    Ok(())
}

#[tokio::test]
// invariant 21
async fn closing_an_account_leaves_the_workspace_and_everybody_else_in_it() -> Result<()> {
    let (db, handle) = registered().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "leaver@example.com",
            "Leaver",
            Role::Staff,
            "a long enough password",
        ),
    )
    .await?;
    identity::create_user(
        &handle,
        colleague(
            "ayse@example.com",
            "Ayse",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;

    identity::set_state(&handle, "leaver@example.com", UserState::Disabled).await?;

    // The workspace is not something one of its people takes with them when
    // they go: the record, its name and its state are where they were.
    let acme = tenant::get(&db, "acme").await?;
    assert_eq!(acme.name, "Acme");
    assert_eq!(acme.state()?, State::Active);

    // Nobody else moved, and the account itself is kept rather than removed:
    // a person who leaves stays in the record they wrote.
    assert_eq!(identity::list_users(&handle).await?.len(), 3);
    assert_eq!(
        identity::get_user(&handle, "leaver@example.com")
            .await?
            .state()?,
        UserState::Disabled
    );
    let ayse = identity::get_user(&handle, "ayse@example.com").await?;
    assert_eq!(ayse.state()?, UserState::Active);
    assert_eq!(ayse.role()?, Role::Manager);
    identity::sign_in(&handle, "ayse@example.com", "another long password").await?;

    // And the last owner closing their own account is the case the rule was
    // written for. It is refused, so the workspace is never left standing
    // without anybody who can administer it — and it is still standing.
    let err = identity::set_state(&handle, "ahmet@example.com", UserState::Disabled)
        .await
        .expect_err("somebody has to own the workspace");
    assert_eq!(err.code, "identity.last_owner");
    assert_eq!(
        identity::get_user(&handle, "ahmet@example.com")
            .await?
            .state()?,
        UserState::Active
    );
    assert_eq!(tenant::get(&db, "acme").await?.key, "acme");
    assert_eq!(identity::list_users(&handle).await?.len(), 3);
    Ok(())
}

#[tokio::test]
// invariant 64
async fn changing_a_role_leaves_the_role_it_replaced_on_the_chain() -> Result<()> {
    let (db, handle) = registered().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "ayse@example.com",
            "Ayse",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;
    let grant = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    actions()
        .call(
            &ctx,
            "identity.set_role",
            serde_json::json!({ "email": "ayse@example.com", "role": "operator" }),
        )
        .await?;

    // The new role is what the row says, and the role it replaced is not lost
    // with it: the entry carries both, so a demotion can be read back months
    // later without anybody having written the old word down by hand.
    assert_eq!(
        identity::get_user(&handle, "ayse@example.com")
            .await?
            .role()?,
        Role::Operator
    );
    let entries = audit::all(ctx.handle()).await?;
    let entry = entries
        .iter()
        .find(|entry| entry.action == "identity.set_role")
        .expect("a role change is an event");
    assert_eq!(
        entry.before.as_ref().expect("what the role was")["role"],
        "manager"
    );
    assert_eq!(
        entry.after.as_ref().expect("what it became")["role"],
        "operator"
    );
    assert_eq!(
        entry.actor_email, "",
        "named by the account alone (spec 029)"
    );
    assert_eq!(
        identity::get_by_id(&handle, &entry.actor).await?.email,
        "ahmet@example.com"
    );
    Ok(())
}

#[tokio::test]
// invariant 70
async fn nobody_can_end_a_session_they_are_not_holding() -> Result<()> {
    let (db, handle) = registered().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "ayse@example.com",
            "Ayse",
            Role::Staff,
            "another long password",
        ),
    )
    .await?;
    let his = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let hers = identity::sign_in(&handle, "ayse@example.com", "another long password").await?;

    // The id of his session, read straight out of the database — more than any
    // verb would ever hand her.
    let sessions = identity::sessions_of(&handle, &his.user.id).await?;
    let id = sessions.first().expect("he is signed in").id.clone();

    // Naming a session is not holding it. Ending one takes the token, and an
    // id is not a token however it is spelled.
    identity::revoke_token(&handle, &id).await?;
    identity::revoke_token(&handle, &format!("session:{id}")).await?;
    identity::authenticate(&handle, &his.token).await?;
    assert_eq!(identity::sessions_of(&handle, &his.user.id).await?.len(), 1);

    // And the one verb that ends somebody else's sessions belongs to the
    // workspace rather than to a colleague: she is refused before the handler
    // runs at all, and he is still signed in afterwards.
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &hers.token).await?;
    let err = actions()
        .call(
            &ctx,
            "identity.revoke",
            serde_json::json!({ "email": "ahmet@example.com" }),
        )
        .await
        .expect_err("not hers to end");
    assert_eq!(err.code, "action.not_allowed");
    assert_eq!(err.status, 403);
    identity::authenticate(&handle, &his.token).await?;

    // Her own token ends her own session, and only hers.
    identity::revoke_token(&handle, &hers.token).await?;
    assert!(
        identity::sessions_of(&handle, &hers.user.id)
            .await?
            .is_empty()
    );
    identity::authenticate(&handle, &his.token).await?;
    Ok(())
}

#[tokio::test]
// invariant 71
async fn a_session_list_is_one_persons_own() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    identity::create_user(
        &handle,
        colleague(
            "ayse@example.com",
            "Ayse",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;

    let laptop = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let phone = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let hers = identity::sign_in(&handle, "ayse@example.com", "another long password").await?;

    let his = identity::sessions_of(&handle, &laptop.user.id).await?;
    let theirs = identity::sessions_of(&handle, &hers.user.id).await?;
    assert_eq!(his.len(), 2, "his laptop and his phone, and nothing else");
    assert_eq!(theirs.len(), 1);

    // Three sessions in one workspace, and neither list is the whole of them.
    for session in &theirs {
        assert!(
            !his.iter().any(|mine| mine.id == session.id),
            "a colleague's session must never appear in his list"
        );
    }

    // Ending every session of his leaves hers where it was, which is the same
    // promise seen from the other side.
    identity::revoke_all(&handle, &laptop.user.id).await?;
    assert!(
        identity::sessions_of(&handle, &laptop.user.id)
            .await?
            .is_empty()
    );
    assert_eq!(
        identity::sessions_of(&handle, &hers.user.id).await?.len(),
        1
    );
    identity::authenticate(&handle, &hers.token).await?;
    assert!(identity::authenticate(&handle, &phone.token).await.is_err());
    Ok(())
}

#[tokio::test]
// invariant 92
async fn a_good_password_clears_the_count_and_the_lock() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    // Four mistakes, one short of the lock.
    for _ in 0..MAX_FAILED_SIGN_INS - 1 {
        let _ = identity::sign_in(&handle, "ahmet@example.com", "wrong").await;
    }
    assert_eq!(
        identity::get_user(&handle, "ahmet@example.com")
            .await?
            .failed_attempts,
        MAX_FAILED_SIGN_INS - 1
    );

    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(
        user.failed_attempts, 0,
        "remembering somebody's mistakes after they got it right locks them out of their own workspace tomorrow"
    );
    assert!(user.locked_until.is_none());

    // Now the harder half: a lock that has already run out. Getting in is not
    // enough, the lock has to be taken off the account as well.
    for _ in 0..MAX_FAILED_SIGN_INS {
        let _ = identity::sign_in(&handle, "ahmet@example.com", "wrong").await;
    }
    assert!(
        identity::get_user(&handle, "ahmet@example.com")
            .await?
            .locked_until
            .is_some(),
        "five mistakes lock the account"
    );
    handle
        .conn()
        .query(
            "UPDATE app_user SET locked_until = time::now() - 1m WHERE email = 'ahmet@example.com'",
        )
        .await?
        .check()?;

    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert!(
        user.locked_until.is_none(),
        "a lock that has run out is removed, not left sitting on the row"
    );
    assert_eq!(user.failed_attempts, 0);

    // Proof that it really went: the next mistake is the first one rather than
    // the sixth, so one typo does not lock the account straight away.
    let _ = identity::sign_in(&handle, "ahmet@example.com", "one typo").await;
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(user.failed_attempts, 1);
    assert!(user.locked_until.is_none());
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    Ok(())
}

#[tokio::test]
// invariant 100
async fn a_wrong_password_in_another_workspace_does_not_count_against_this_one() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let globex = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&globex).await?;

    identity::create_user(&acme, owner()).await?;
    identity::create_user(
        &globex,
        colleague(
            "ahmet@example.com",
            "Ahmet at Globex",
            Role::Staff,
            "a completely different password",
        ),
    )
    .await?;

    // Twice what it takes to lock an account, all of it next door. One address,
    // two people, and a stranger guessing at one of them must not be able to
    // shut the other out of their own workspace.
    for _ in 0..MAX_FAILED_SIGN_INS * 2 {
        let _ = identity::sign_in(&globex, "ahmet@example.com", "wrong").await;
    }
    let there = identity::get_user(&globex, "ahmet@example.com").await?;
    assert!(
        there.locked_until.is_some(),
        "the guessed account is locked"
    );
    assert!(there.failed_attempts >= MAX_FAILED_SIGN_INS);

    let here = identity::get_user(&acme, "ahmet@example.com").await?;
    assert_eq!(here.failed_attempts, 0, "not one of them was counted here");
    assert!(here.locked_until.is_none());
    identity::sign_in(&acme, "ahmet@example.com", "a long enough password").await?;
    Ok(())
}

#[tokio::test]
// invariant 106
async fn changing_the_role_of_somebody_who_is_not_here_says_so() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let globex = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&globex).await?;
    identity::create_user(&acme, owner()).await?;
    identity::create_user(
        &globex,
        colleague(
            "ayse@example.com",
            "Ayse at Globex",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;

    // Somebody who works next door does not work here, and making them an
    // owner of this workspace is not a thing that quietly half-happens.
    let err = identity::set_role(&acme, "ayse@example.com", Role::Owner)
        .await
        .expect_err("nobody here by that name");
    assert_eq!(err.code, "identity.user_not_found");
    assert_eq!(err.status, 404);

    // An address nobody has anywhere is answered the same way.
    let err = identity::set_role(&acme, "nobody@example.com", Role::Staff)
        .await
        .expect_err("nobody at all");
    assert_eq!(err.code, "identity.user_not_found");
    assert_eq!(err.status, 404);

    // Neither attempt invented an account here or moved one over there.
    assert_eq!(identity::list_users(&acme).await?.len(), 1);
    assert_eq!(
        identity::get_user(&globex, "ayse@example.com")
            .await?
            .role()?,
        Role::Manager
    );
    Ok(())
}

#[tokio::test]
// invariant 107
async fn setting_a_password_for_somebody_who_is_not_here_says_so() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let globex = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&globex).await?;
    identity::create_user(&acme, owner()).await?;
    identity::create_user(
        &globex,
        colleague(
            "ayse@example.com",
            "Ayse at Globex",
            Role::Manager,
            "her own long password",
        ),
    )
    .await?;

    // Giving a password to somebody who is not here is the one thing that must
    // not reach next door: it would be signing in as them tomorrow.
    let err = identity::set_password(&acme, "ayse@example.com", "a password of my choosing")
        .await
        .expect_err("nobody here by that name");
    assert_eq!(err.code, "identity.user_not_found");
    assert_eq!(err.status, 404);
    assert_eq!(identity::list_users(&acme).await?.len(), 1);
    identity::sign_in(&globex, "ayse@example.com", "her own long password").await?;

    // An address nobody has anywhere is answered the same way.
    let err = identity::set_password(&acme, "nobody@example.com", "another new password")
        .await
        .expect_err("nobody at all");
    assert_eq!(err.code, "identity.user_not_found");

    // For somebody who is here it really replaces what was stored: the old
    // password stops opening the door on the spot.
    identity::set_password(&acme, "ahmet@example.com", "a replacement password").await?;
    let old = identity::sign_in(&acme, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("replaced");
    assert_eq!(old.code, "identity.bad_credentials");
    identity::sign_in(&acme, "ahmet@example.com", "a replacement password").await?;
    Ok(())
}

/// One person signing in from several places at once is let in every time.
///
/// A person with the product open on two machines, or a shift's worth of
/// browsers opening together, sign in at the same moment. Each sign-in cleared
/// the account's failed attempts with a write to the account's own row, whether
/// there was anything to clear or not, and never tried again when that write
/// collided with another's: one of them was answered "somebody else changed
/// this at the same time", on the right password. Found by the browser walks
/// running side by side as one developer account (2026-09-28, spec 007).
///
/// What fails here without a retry is the transaction that counts a password
/// before and after it is compared: every sign-in writes it to that same row.
/// The clearing write is one statement, which the in-memory SurrealDB runs
/// again by itself when it collides (measured on surrealdb 4.1.4), so taking
/// out the retry around that one does not fail this test.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_person_signing_in_from_several_places_at_once_is_let_in_every_time() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;

    // One mistake from before, so that every right password has something to
    // clear: with nothing to clear, a sign-in writes nothing there.
    let before = identity::sign_in(&handle, "ahmet@example.com", "not the password").await;
    assert_eq!(
        before.expect_err("refused").code,
        "identity.bad_credentials"
    );

    // Right passwords, with wrong ones among them, all writing the account's
    // row together. With the one before, the wrong ones stay one under the
    // lockout. And no more start than may be compared at once: one more is
    // refused by design when the machine is slow enough for all of them to be
    // in hand together (`a_password_is_counted_before_it_is_compared`). So
    // every right one must get in.
    let wrong_ones = MAX_FAILED_SIGN_INS - 2;
    let attempts = (0..identity::AT_ONCE).map(|n| {
        let handle = handle.clone();
        let password = if n % 2 == 0 && n / 2 < wrong_ones {
            "not the password"
        } else {
            "a long enough password"
        };
        tokio::spawn(async move {
            (
                password,
                identity::sign_in(&handle, "ahmet@example.com", password).await,
            )
        })
    });
    let answers = futures::future::join_all(attempts).await;
    let refused: Vec<String> = answers
        .into_iter()
        .map(|joined| joined.expect("the task ran"))
        .filter(|(password, _)| *password != "not the password")
        .filter_map(|(_, answer)| answer.err().map(|err| err.code))
        .collect();
    assert!(
        refused.is_empty(),
        "the right password was refused while the same person signed in elsewhere: {refused:?}"
    );

    // And a person who had got it wrong before is still cleared of it, once.
    // A right one first: which of them landed last is the scheduler's choice,
    // and the wrong ones landing after every right one leave their mistakes
    // counted, so the one below could lock the account.
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let wrong = identity::sign_in(&handle, "ahmet@example.com", "not the password").await;
    assert_eq!(wrong.expect_err("refused").code, "identity.bad_credentials");
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(
        user.failed_attempts, 0,
        "the right password clears the wrong ones"
    );
    Ok(())
}

#[tokio::test]
// spec 014: the company's C2
async fn an_address_typed_at_the_door_is_a_pseudonym_of_this_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let other = db.tenant(&TenantId::parse("other")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&other).await?;

    let first = identity::pseudonym(&acme, "Stranger@Example.com").await?;
    // The same address is the same stranger here, however it was written...
    assert_eq!(
        first,
        identity::pseudonym(&acme, "stranger@example.com").await?
    );
    assert!(first.starts_with("p_"), "{first}");
    assert!(!first.contains("stranger"), "{first}");
    // ...and somebody else entirely in another workspace, whose key is its own.
    assert_ne!(
        first,
        identity::pseudonym(&other, "stranger@example.com").await?
    );
    assert_ne!(
        first,
        identity::pseudonym(&acme, "another@example.com").await?
    );
    Ok(())
}

#[tokio::test]
// spec 014
async fn where_anybody_may_join_the_account_opens_only_when_its_code_comes_back() -> Result<()> {
    let handle = ready().await?;

    // Asking makes a code and nothing else.
    let code = identity::request_code_to_join(&handle, "new@example.com")
        .await?
        .expect("a code to join");
    assert_eq!(code.user, None);
    assert!(identity::list_users(&handle).await?.is_empty());

    // A wrong code opens nothing.
    let wrong = if code.code == "000000" {
        "111111"
    } else {
        "000000"
    };
    let err = identity::join_with_code(&handle, "new@example.com", wrong, "New", Role::Staff)
        .await
        .expect_err("a wrong code");
    assert_eq!(err.code, "identity.bad_credentials");
    assert!(identity::list_users(&handle).await?.is_empty());

    // The right one does, once, and the account is in use straight away.
    let grant =
        identity::join_with_code(&handle, "NEW@example.com", &code.code, "New", Role::Staff)
            .await?;
    assert_eq!(grant.user.email, "new@example.com");
    let made = identity::get_user(&handle, "new@example.com").await?;
    assert_eq!(made.state()?, UserState::Active);
    assert_eq!(made.role()?, Role::Staff);
    identity::authenticate(&handle, &grant.token).await?;
    assert!(
        identity::join_with_code(&handle, "other@example.com", &code.code, "x", Role::Staff)
            .await
            .is_err(),
        "a code is for the address it was asked for"
    );

    // Somebody with an account asking again gets their sign-in code.
    let again = identity::request_code_to_join(&handle, "new@example.com")
        .await?
        .expect("a sign-in code");
    assert_eq!(again.user.as_deref(), Some(made.id.as_str()));

    // A late code opens nothing either.
    let late = identity::request_code_to_join(&handle, "late@example.com")
        .await?
        .expect("a code to join");
    handle
        .conn()
        .query("UPDATE join_code SET expires_at = time::now() - 1m")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(
        identity::join_with_code(&handle, "late@example.com", &late.code, "Late", Role::Staff)
            .await
            .is_err()
    );
    assert!(
        identity::get_user(&handle, "late@example.com")
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
// spec 014
async fn a_deleted_account_keeps_only_its_id_and_never_opens_again() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    let leaver = identity::create_user(
        &handle,
        colleague(
            "leaver@example.com",
            "Leaver",
            Role::Staff,
            "a long enough password",
        ),
    )
    .await?;
    let grant = identity::sign_in(&handle, "leaver@example.com", "a long enough password").await?;
    identity::request_code(&handle, "leaver@example.com").await?;

    identity::delete_account(&handle, &leaver.id).await?;

    let left = identity::get_by_id(&handle, &leaver.id).await?;
    assert_eq!(left.state()?, UserState::Deleted);
    assert!(left.email.ends_with("@deleted.invalid"), "{}", left.email);
    assert!(!left.email.contains("leaver") && !left.name.contains("Leaver"));
    assert!(identity::authenticate(&handle, &grant.token).await.is_err());
    assert!(
        identity::sign_in(&handle, "leaver@example.com", "a long enough password")
            .await
            .is_err()
    );
    assert!(
        identity::request_code(&handle, "leaver@example.com")
            .await?
            .is_none()
    );
    assert!(identity::get_user(&handle, &left.email).await.is_err());
    assert_eq!(identity::list_users(&handle).await?.len(), 1);
    let codes: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT * FROM login_code")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(codes.is_empty(), "{codes:?}");

    // The address is free: whoever is invited with it is somebody new.
    let again = identity::create_user(
        &handle,
        colleague(
            "leaver@example.com",
            "Back",
            Role::Staff,
            "another long password",
        ),
    )
    .await?;
    assert_ne!(again.id, leaver.id);
    Ok(())
}

#[tokio::test]
// spec 014
async fn the_last_owner_hands_over_first_unless_nobody_else_is_here() -> Result<()> {
    let handle = ready().await?;
    let ahmet = identity::create_user(&handle, owner()).await?;
    let ayse = identity::create_user(
        &handle,
        colleague(
            "ayse@example.com",
            "Ayse",
            Role::Manager,
            "another long password",
        ),
    )
    .await?;

    let err = identity::delete_account(&handle, &ahmet.id)
        .await
        .expect_err("somebody else is still here");
    assert_eq!(err.code, "identity.last_owner");
    assert_eq!(
        identity::get_by_id(&handle, &ahmet.id).await?.state()?,
        UserState::Active
    );

    // Ayse goes first; now the owner is alone, and may.
    identity::delete_account(&handle, &ayse.id).await?;
    identity::delete_account(&handle, &ahmet.id).await?;
    assert!(identity::list_users(&handle).await?.is_empty());
    Ok(())
}

/// **Thirty-two people asking for a code at once, some with an account and
/// some joining, are all answered, and none with a conflict** (Yerly,
/// 2026-10-06): the workspace's pseudonym key is read by every request and
/// written only the first time, so the first round, where it is made, is the
/// one that races, and every round after only reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn thirty_two_people_asking_for_a_code_at_once_are_all_answered() -> Result<()> {
    let handle = ready().await?;
    for n in 0..8 {
        identity::create_user(
            &handle,
            NewUser {
                email: format!("member{n}@example.com"),
                name: format!("Member {n}"),
                role: Role::Staff,
                password: None,
            },
        )
        .await?;
    }
    for round in 0..4 {
        let mut asking = Vec::new();
        for n in 0..32 {
            let handle = handle.clone();
            asking.push(tokio::spawn(async move {
                let email = if n % 4 == 0 {
                    format!("member{}@example.com", n % 8)
                } else {
                    format!("stranger{round}-{n}@example.com")
                };
                identity::request_code_to_join(&handle, &email)
                    .await
                    .map(|_| ())
            }));
        }
        for asked in asking {
            asked.await.expect("joined")?;
        }
        let first = identity::pseudonym(&handle, "same@example.com").await?;
        assert_eq!(
            first,
            identity::pseudonym(&handle, "Same@Example.com ").await?
        );
    }
    Ok(())
}

/// **A crowd at the door, on a real SurrealDB with its store on disk**
/// (Yerly, 2026-10-06): forty people at once, ten rounds, asking for a code
/// and signing in with it, getting it wrong, asking to join and joining, while
/// the round's table has its guests' passes ended, guests sit down at the next
/// one, notices go to the staff and to a person, and all sixteen of the staff read
/// the notice waiting for all of them, opening it or marking everything read. Each is answered as it should be, a wrong code as a
/// wrong code, and none with a conflict.
///
/// A rehearsal, not a test: the in-memory engine the tests run on tells two
/// writers apart differently from the store a server keeps on disk, and that
/// difference is what this is about. `just rehearse crowd` starts the database
/// and names it in `XLARGE_REHEARSAL_DB`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a rehearsal: just rehearse crowd"]
async fn a_crowd_at_the_door() -> Result<()> {
    use xlarge_platform::notify::{self, Message, To};
    const ROUNDS: usize = 10;
    const AT_ONCE: usize = 40;
    const GUESTS: usize = 8;
    const READERS: usize = 16;
    let endpoint = std::env::var("XLARGE_REHEARSAL_DB").expect("XLARGE_REHEARSAL_DB");
    let db = Db::connect_as(
        &endpoint,
        "rehearsal",
        Some(xlarge_platform::db::Credentials {
            username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
            password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
            level: xlarge_platform::db::Level::Root,
        }),
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("crowd")?).await?;
    identity::migrate(&handle).await?;
    let mut members = Vec::new();
    for n in 0..16 {
        let member = identity::create_user(
            &handle,
            NewUser {
                email: format!("member{n}@example.com"),
                name: format!("Member {n}"),
                role: Role::Staff,
                password: None,
            },
        )
        .await?;
        members.push(member.id);
    }

    // A wrong code is answered as one; anything else refused is the finding.
    fn wrong(answer: Result<identity::Grant>) -> Result<()> {
        match answer {
            Err(err) if err.code == "identity.bad_credentials" => Ok(()),
            other => other.map(drop),
        }
    }

    let mut refused = Vec::new();
    let mut asked = 0;
    for round in 0..ROUNDS {
        let table = format!("table_session:{round}");
        for _ in 0..GUESTS {
            identity::open_guest_pass(&handle, &table, chrono::Duration::hours(1)).await?;
        }
        // Something for everybody on the staff to read, so that the readers
        // below all mark the same notice.
        let waiting = notify::raise(
            &handle,
            Message::to(To::Role(Role::Staff), "rehearsal.waiting"),
        )
        .await?
        .expect("a notice")
        .id;
        let mut crowd = tokio::task::JoinSet::new();
        for n in 0..AT_ONCE {
            let handle = handle.clone();
            // Each of the five kinds of caller is eight different people, so
            // nobody's wrong code spends somebody else's right one.
            let member = format!("member{}@example.com", n % 8);
            let guesser = format!("member{}@example.com", 8 + n % 8);
            let stranger = format!("stranger{round}-{n}@example.com");
            crowd.spawn(async move {
                let answered = match n % 5 {
                    0 => {
                        async {
                            let sent = identity::request_code(&handle, &member).await?;
                            let code = sent.expect("a code for somebody with an account").code;
                            identity::sign_in_with_code(&handle, &member, &code)
                                .await
                                .map(drop)
                        }
                        .await
                    }
                    1 => {
                        async {
                            identity::request_code(&handle, &guesser).await?;
                            wrong(identity::sign_in_with_code(&handle, &guesser, "000000").await)
                        }
                        .await
                    }
                    2 => {
                        async {
                            let sent = identity::request_code_to_join(&handle, &stranger).await?;
                            let code = sent.expect("a code to join").code;
                            identity::join_with_code(
                                &handle,
                                &stranger,
                                &code,
                                "Stranger",
                                Role::Staff,
                            )
                            .await
                            .map(drop)
                        }
                        .await
                    }
                    3 => {
                        async {
                            identity::request_code_to_join(&handle, &stranger).await?;
                            wrong(
                                identity::join_with_code(
                                    &handle,
                                    &stranger,
                                    "000000",
                                    "Stranger",
                                    Role::Staff,
                                )
                                .await,
                            )
                        }
                        .await
                    }
                    _ => identity::request_code(&handle, &member).await.map(drop),
                };
                answered.map_err(|err| format!("caller {n}: {}", err.code))
            });
        }
        {
            let handle = handle.clone();
            let table = table.clone();
            crowd.spawn(async move {
                match identity::end_guest_passes(&handle, &table).await {
                    Ok(ended) if ended == GUESTS => Ok(()),
                    Ok(ended) => Err(format!("the table: {ended} of {GUESTS} passes ended")),
                    Err(err) => Err(format!("the table: {}", err.code)),
                }
            });
        }
        for n in 0..4 {
            let handle = handle.clone();
            let next = format!("table_session:{round}_next");
            crowd.spawn(async move {
                identity::open_guest_pass(&handle, &next, chrono::Duration::hours(1))
                    .await
                    .map(drop)
                    .map_err(|err| format!("guest {n}: {}", err.code))
            });
        }
        for (n, member) in members.iter().take(4).enumerate() {
            let handle = handle.clone();
            let to = if n % 2 == 0 {
                To::Role(Role::Staff)
            } else {
                To::Person(member.clone())
            };
            crowd.spawn(async move {
                notify::raise(&handle, Message::to(to, "rehearsal.notice"))
                    .await
                    .map(drop)
                    .map_err(|err| format!("notice {n}: {}", err.code))
            });
        }
        // Let go together, as people do who were all told at once.
        let gate = std::sync::Arc::new(tokio::sync::Barrier::new(READERS));
        for (n, reader) in members.iter().take(READERS).enumerate() {
            let handle = handle.clone();
            let reader = reader.clone();
            let waiting = waiting.clone();
            let gate = gate.clone();
            crowd.spawn(async move {
                gate.wait().await;
                let read = if n % 2 == 0 {
                    notify::mark_all_read(&handle, &reader, Role::Staff)
                        .await
                        .map(drop)
                } else {
                    notify::open(&handle, &waiting, &reader, Role::Staff)
                        .await
                        .map(drop)
                };
                read.map_err(|err| format!("reader {n}: {}", err.code))
            });
        }
        while let Some(joined) = crowd.join_next().await {
            asked += 1;
            if let Err(why) = joined.expect("a caller ran to the end") {
                refused.push(format!("round {round}, {why}"));
            }
        }
    }
    assert!(
        refused.is_empty(),
        "{} of {asked} refused: {refused:#?}",
        refused.len()
    );
    Ok(())
}

/// A session's device is written in this product's two words at its first
/// use, and never again (spec 037).
#[tokio::test]
async fn a_session_names_its_device_at_its_first_use() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "device@example.com".into(),
            name: "Device".into(),
            role: Role::Operator,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "device@example.com", "a long enough password").await?;
    let phone = identity::device_of(
        "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) Version/17.0 Mobile Safari/604.1",
    );
    assert_eq!(phone, "safari/iphone");
    identity::authenticate_from(&handle, &grant.token, Some(&phone)).await?;
    identity::authenticate_from(&handle, &grant.token, Some("chrome/windows")).await?;
    let sessions = identity::sessions_of(&handle, &grant.user.id).await?;
    assert_eq!(sessions[0].device.as_deref(), Some("safari/iphone"));
    Ok(())
}

/// A password is counted before it is compared (spec 080): while as many as
/// `AT_ONCE` of an account's passwords are being compared, the next is refused
/// without one, right or not. A count whose last start is a minute old belongs
/// to requests that are gone, and holds nobody out.
#[tokio::test]
async fn a_password_is_counted_before_it_is_compared() -> Result<()> {
    let handle = ready().await?;
    let user = identity::create_user(&handle, owner()).await?;
    let busy = |at: &'static str| {
        let (handle, id) = (handle.clone(), user.id.clone());
        async move {
            handle
                .conn()
                .query(format!(
                    "UPDATE type::record('app_user', $id) SET trying = $many, trying_at = {at}"
                ))
                .bind(("id", id))
                .bind(("many", identity::AT_ONCE))
                .await?
                .check()?;
            Ok::<(), xlarge_platform::error::AppError>(())
        }
    };
    busy("time::now()").await?;
    let refused = identity::sign_in(&handle, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("ten are being compared");
    assert_eq!(refused.code, "identity.bad_credentials");
    busy("time::now() - 2m").await?;
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let after = identity::get_user(&handle, "ahmet@example.com").await?;
    assert_eq!(after.failed_attempts, 0);
    Ok(())
}

/// Fifty wrong passwords at once at one account (spec 080): at most the five
/// a lock takes and the ten compared at once are compared, and the account
/// locks. Read before the compare and counted after it, all fifty were.
#[tokio::test]
async fn a_burst_of_wrong_passwords_is_cut_short() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(&handle, owner()).await?;
    let tries = (0..50).map(|_| {
        let handle = handle.clone();
        tokio::spawn(async move {
            identity::sign_in(&handle, "ahmet@example.com", "not the password")
                .await
                .expect_err("wrong")
                .code
        })
    });
    for answer in futures::future::join_all(tries).await {
        assert_eq!(answer.expect("joined"), "identity.bad_credentials");
    }
    let user = identity::get_user(&handle, "ahmet@example.com").await?;
    assert!(
        user.failed_attempts <= MAX_FAILED_SIGN_INS + identity::AT_ONCE,
        "{} passwords were compared",
        user.failed_attempts
    );
    assert!(user.locked_until.is_some(), "the account locked");
    Ok(())
}

/// A product counts a wrong answer it checked itself against the account's
/// lock (spec 080, the console's ask): the fifth locks it and says so, and a
/// right password before then clears the count.
#[tokio::test]
async fn a_product_counts_its_own_wrong_answers_against_the_lock() -> Result<()> {
    let handle = ready().await?;
    let user = identity::create_user(&handle, owner()).await?;
    for _ in 1..MAX_FAILED_SIGN_INS {
        assert!(!identity::count_failure(&handle, &user.id).await?);
    }
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    assert_eq!(
        identity::get_user(&handle, "ahmet@example.com")
            .await?
            .failed_attempts,
        0
    );
    for _ in 1..MAX_FAILED_SIGN_INS {
        assert!(!identity::count_failure(&handle, &user.id).await?);
    }
    assert!(
        identity::count_failure(&handle, &user.id).await?,
        "the fifth locks it"
    );
    let refused = identity::sign_in(&handle, "ahmet@example.com", "a long enough password")
        .await
        .expect_err("locked");
    assert_eq!(refused.code, "identity.bad_credentials");
    Ok(())
}

/// An e-mailed code's five guesses are counted in the transaction that looks
/// it up (spec 080): a code that five guesses have reached opens nothing,
/// even the right one, and fifty wrong ones at once spend it.
#[tokio::test]
async fn a_code_is_counted_before_it_is_looked_up() -> Result<()> {
    let handle = ready().await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "invited@example.com".into(),
            name: "Invited".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    let code = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a code");
    // Five guesses on their way: the sixth, right or not, matches nothing.
    handle
        .conn()
        .query("UPDATE login_code SET attempts = 5")
        .await?
        .check()?;
    let refused = identity::sign_in_with_code(&handle, "invited@example.com", &code.code)
        .await
        .expect_err("past its five");
    assert_eq!(refused.code, "identity.bad_credentials");

    let code = identity::request_code(&handle, "invited@example.com")
        .await?
        .expect("a fresh code");
    let wrong = if code.code == "000000" {
        "111111"
    } else {
        "000000"
    };
    let guesses = (0..50).map(|_| {
        let handle = handle.clone();
        tokio::spawn(async move {
            identity::sign_in_with_code(&handle, "invited@example.com", wrong)
                .await
                .expect_err("wrong")
                .code
        })
    });
    futures::future::join_all(guesses).await;
    let refused = identity::sign_in_with_code(&handle, "invited@example.com", &code.code)
        .await
        .expect_err("fifty guesses spent it");
    assert_eq!(refused.code, "identity.bad_credentials");
    Ok(())
}
