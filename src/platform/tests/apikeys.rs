//! API keys (spec 023): a key acts as its person with the role they hold at
//! each use, stops with a person who can no longer sign in, is refused once
//! revoked or past its last day, makes no keys, and what it writes is in the
//! chain as that person, made with the key — by its name, never its secret.

use xlarge_platform::apikeys::{self, NewKey};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role, UserState};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

async fn ready() -> Result<(Db, Handle)> {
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
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("clerk@example.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    Ok((db, handle))
}

/// A key a person made for themselves.
async fn a_key(db: &Db, person: &str, name: &str) -> Result<apikeys::Made> {
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let grant = identity::sign_in(&handle, person, "a long enough password").await?;
    let ctx = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    apikeys::add(
        &ctx,
        NewKey {
            name: name.into(),
            person: person.into(),
            expires_on: None,
        },
    )
    .await
}

#[tokio::test]
async fn a_key_acts_as_its_person_with_the_role_they_hold_now() -> Result<()> {
    let (db, handle) = ready().await?;
    let made = a_key(&db, "clerk@example.com", "Accounting export").await?;
    assert!(made.secret.starts_with("xl_"), "{}", made.secret);
    // 32 random bytes, in hex, after the prefix and the key's id.
    let (_, random) = made.secret[3..]
        .split_once('_')
        .expect("an id and a secret");
    assert_eq!(random.len(), 64);
    assert!(made.key.live);
    assert_eq!(made.key.person.as_deref(), Some("clerk@example.com"));

    let acting = identity::authenticate(&handle, &made.secret).await?;
    assert_eq!(acting.email, "clerk@example.com");
    assert_eq!(acting.role, Role::Staff);
    assert_eq!(acting.kind, "key:Accounting export");

    // A role changed is the key's role at the next use.
    identity::set_role(&handle, "clerk@example.com", Role::Manager).await?;
    assert_eq!(
        identity::authenticate(&handle, &made.secret).await?.role,
        Role::Manager
    );

    // Somebody who can no longer sign in is nobody a key acts as.
    identity::set_state(&handle, "clerk@example.com", UserState::Disabled).await?;
    let err = identity::authenticate(&handle, &made.secret)
        .await
        .expect_err("a disabled person's key");
    assert_eq!(err.code, "identity.disabled");
    identity::set_state(&handle, "clerk@example.com", UserState::Active).await?;
    identity::authenticate(&handle, &made.secret).await?;

    // Nor is a person deleted: their keys are revoked with the account.
    let clerk = identity::get_user(&handle, "clerk@example.com").await?;
    identity::delete_account(&handle, &clerk.id).await?;
    let err = identity::authenticate(&handle, &made.secret)
        .await
        .expect_err("a deleted person's key");
    assert_eq!(err.code, "apikeys.not_live");
    assert!(
        apikeys::get(&handle, &made.key.id)
            .await?
            .revoked_at
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn a_key_is_refused_revoked_past_its_last_day_or_with_another_secret() -> Result<()> {
    let (db, handle) = ready().await?;
    let made = a_key(&db, "clerk@example.com", "Shop").await?;

    // The right id with another secret is nobody.
    let (head, _) = made.secret.rsplit_once('_').expect("a secret");
    let forged = format!("{head}_{}", "0".repeat(64));
    let err = identity::authenticate(&handle, &forged)
        .await
        .expect_err("a forged key");
    assert_eq!(err.code, "identity.no_session");

    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let revoked = apikeys::revoke(&ctx, &made.key.id).await?;
    assert!(!revoked.live);
    let err = identity::authenticate(&handle, &made.secret)
        .await
        .expect_err("a revoked key");
    assert_eq!(err.code, "apikeys.not_live");
    let err = apikeys::revoke(&ctx, &made.key.id)
        .await
        .expect_err("revoked twice");
    assert_eq!(err.code, "apikeys.already_revoked");

    // Made on a day long gone by, for that day: run out by now.
    let then = Ctx::system(
        &db.clone()
            .with_clock(Clock::fixed("2020-01-01T09:00:00Z").expect("an instant")),
        &Store::in_memory(),
        "acme",
    )
    .await?;
    let short = apikeys::add(
        &then,
        NewKey {
            name: "A day".into(),
            person: "clerk@example.com".into(),
            expires_on: Some("2020-01-01".into()),
        },
    )
    .await?;
    let err = identity::authenticate(&handle, &short.secret)
        .await
        .expect_err("a key past its last day");
    assert_eq!(err.code, "apikeys.not_live");
    let err = apikeys::add(
        &ctx,
        NewKey {
            name: "Yesterday".into(),
            person: "clerk@example.com".into(),
            expires_on: Some("2020-01-01".into()),
        },
    )
    .await
    .expect_err("a last day gone by");
    assert_eq!(err.code, "apikeys.day_gone_by");
    Ok(())
}

#[tokio::test]
async fn what_a_key_writes_is_in_the_chain_as_its_person_made_with_it() -> Result<()> {
    let (db, handle) = ready().await?;
    let files = Store::in_memory();
    let owners = a_key(&db, "owner@example.com", "Integration").await?;
    let other = a_key(&db, "clerk@example.com", "Spare").await?;
    let mut registry = Registry::new();
    registry.add(apikeys::definitions())?;

    let with_key = Ctx::open(&db, &files, "acme", &owners.secret).await?;
    registry
        .call(
            &with_key,
            "apikeys.revoke",
            serde_json::json!({ "id": other.key.id }),
        )
        .await?;
    let mut response = handle
        .conn()
        .query("SELECT actor, actor_email, kind FROM audit WHERE action = 'apikeys.revoke'")
        .await?;
    let written: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(written.len(), 1, "{written:?}");
    // The chain names the key's person by their account alone (spec 029).
    assert_eq!(written[0]["actor_email"], "");
    let actor = written[0]["actor"].as_str().expect("an account");
    assert_eq!(
        identity::get_by_id(&handle, actor).await?.email,
        "owner@example.com"
    );
    assert_eq!(written[0]["kind"], "key:Integration");
    // The secret is nowhere in the chain.
    let mut response = handle.conn().query("SELECT * FROM audit").await?;
    let chain: Vec<serde_json::Value> = response.take(0)?;
    let all = serde_json::to_string(&chain).expect("JSON");
    assert!(!all.contains(&owners.secret[owners.secret.len() - 64..]));

    // A key makes no keys.
    let err = registry
        .call(
            &with_key,
            "apikeys.add",
            serde_json::json!({ "name": "Another", "person": "owner@example.com" }),
        )
        .await
        .expect_err("a key making a key");
    assert_eq!(err.code, "identity.person_only");
    Ok(())
}

/// An act that asks a person to prove themselves again needs a person: a key
/// is the hand of a person, not a person at a keyboard, and it cannot answer
/// the question (security review 2026-11-27, finding 3).
#[tokio::test]
async fn a_key_cannot_do_an_act_that_asks_a_person() -> Result<()> {
    let (db, handle) = ready().await?;
    let owners = a_key(&db, "owner@example.com", "Deploy").await?;
    let mut registry = Registry::new();
    registry.add(apikeys::definitions())?;
    registry.add(xlarge_platform::actions::definitions())?;
    let with_key = Ctx::open(&db, &Store::in_memory(), "acme", &owners.secret).await?;

    let err = registry
        .call(
            &with_key,
            "identity.set_role",
            serde_json::json!({ "email": "clerk@example.com", "role": "manager" }),
        )
        .await
        .expect_err("a key may not change a role");
    assert_eq!(err.code, "identity.person_only");
    // And nothing changed before the refusal.
    assert_eq!(
        identity::get_user(&handle, "clerk@example.com")
            .await?
            .role()?,
        Role::Staff
    );
    Ok(())
}

/// The operator at the server's own command line is the one principal that
/// is not a person but may still do a sensitive act: the machine's own work,
/// an API key and an agent stay refused (security review 2026-11-27, finding 3).
#[tokio::test]
async fn the_command_line_operator_may_change_a_role_but_a_machine_a_key_or_an_agent_may_not()
-> Result<()> {
    let (db, handle) = ready().await?;
    let files = Store::in_memory();
    let owners = a_key(&db, "owner@example.com", "Deploy").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;

    let as_a_key = Ctx::open(&db, &files, "acme", &owners.secret).await?;
    let as_a_machine = Ctx::system(&db, &files, "acme").await?;
    let as_an_agent = as_a_machine.as_an_agent();
    let as_the_operator = Ctx::operator(&db, &files, "acme").await?;

    for (who, ctx) in [
        ("a machine", &as_a_machine),
        ("a key", &as_a_key),
        ("an agent", &as_an_agent),
    ] {
        let err = registry
            .call(
                ctx,
                "identity.set_role",
                serde_json::json!({ "email": "clerk@example.com", "role": "manager" }),
            )
            .await
            .expect_err(who);
        assert_eq!(err.code, "identity.person_only", "{who}");
        assert_eq!(
            identity::get_user(&handle, "clerk@example.com")
                .await?
                .role()?,
            Role::Staff,
            "{who} changed nothing"
        );
    }

    registry
        .call(
            &as_the_operator,
            "identity.set_role",
            serde_json::json!({ "email": "clerk@example.com", "role": "manager" }),
        )
        .await?;
    assert_eq!(
        identity::get_user(&handle, "clerk@example.com")
            .await?
            .role()?,
        Role::Manager
    );
    let entry = xlarge_platform::audit::all(&handle)
        .await?
        .into_iter()
        .find(|entry| entry.action == "identity.set_role")
        .expect("the role change in the chain");
    assert_eq!(entry.kind, "operator");
    assert_eq!(entry.actor, "operator");
    Ok(())
}
