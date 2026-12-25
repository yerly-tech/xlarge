//! The model a workspace's agent talks to (spec 033): registered by the owner,
//! a cloud provider only with a key this server can seal, the key in no row a
//! person reads, no chain entry, no log line and no takeout, and *full* on a
//! cloud model only with the owner's consent.

use std::sync::Arc;

use xlarge_platform::agents::{self, LocalModel, Settings, Shape};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::Key;
use xlarge_platform::tenant::{self, NewTenant};

/// The provider key these tests register, drawn for each run and findable
/// wherever it leaks.
static DRAWN: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("sk-test-{}", xlarge_platform::ids::new_id()));

fn the_key() -> &'static str {
    &DRAWN
}

fn configured() {
    agents::configure(Settings {
        sealing: Some(Arc::new(Key::generate())),
        cloud_closed: false,
        local: vec![LocalModel {
            name: "in-the-building".into(),
            base_url: "http://ollama:11434/v1".into(),
            shape: Shape::Openai,
        }],
        company: None,
    });
}

struct Ready {
    db: Db,
    handle: Handle,
    owner: Ctx,
    manager: Ctx,
    registry: Registry,
}

async fn ready() -> Result<Ready> {
    configured();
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
    let files = Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("manager@example.com", Role::Manager),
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
        let grant = identity::sign_in(&handle, email, "a long enough password").await?;
        sessions.push(Ctx::open(&db, &files, "acme", &grant.token).await?);
    }
    let manager = sessions.pop().expect("a manager");
    let owner = sessions.pop().expect("an owner");
    let mut registry = Registry::new();
    registry.add(agents::definitions())?;
    Ok(Ready {
        db,
        handle,
        owner,
        manager,
        registry,
    })
}

fn cloud(key: Option<&str>, version: Option<i64>) -> serde_json::Value {
    serde_json::json!({
        "place": "cloud",
        "shape": "anthropic",
        "model": "a-model",
        "apiKey": key,
        "version": version,
    })
}

#[tokio::test]
async fn nothing_is_registered_until_the_owner_registers_it() -> Result<()> {
    let ready = ready().await?;
    let shown = ready
        .registry
        .call(&ready.owner, "agents.model", serde_json::json!({}))
        .await?;
    assert!(shown["model"].is_null(), "{shown}");
    assert_eq!(shown["keySet"], false);
    assert_eq!(shown["local"], serde_json::json!(["in-the-building"]));

    // A manager runs the business, and does not choose where its data goes.
    let refused = ready
        .registry
        .call(
            &ready.manager,
            "agents.set_model",
            cloud(Some(the_key()), None),
        )
        .await
        .expect_err("the owner's");
    assert_eq!(refused.code, "action.not_allowed");
    Ok(())
}

#[tokio::test]
async fn a_local_model_is_one_the_operator_named_and_never_an_address() -> Result<()> {
    let ready = ready().await?;
    let refused = ready
        .registry
        .call(
            &ready.owner,
            "agents.set_model",
            serde_json::json!({ "place": "local", "endpoint": "http://10.0.0.5:11434", "model": "qwen" }),
        )
        .await
        .expect_err("an address typed on a screen");
    assert_eq!(refused.code, "agents.no_such_local_model");
    let shown = ready
        .registry
        .call(
            &ready.owner,
            "agents.set_model",
            serde_json::json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
        )
        .await?;
    assert_eq!(shown["model"]["place"], "local");
    assert_eq!(shown["model"]["shape"], "openai", "the operator's shape");
    assert_eq!(
        shown["model"]["level"], "blind",
        "blind until the owner says"
    );
    // A local model may be shown records whole without anybody's consent:
    // nothing leaves the building.
    let shown = ready
        .registry
        .call(
            &ready.owner,
            "agents.set_level",
            serde_json::json!({ "level": "full", "version": shown["model"]["version"] }),
        )
        .await?;
    assert_eq!(shown["model"]["level"], "full");
    Ok(())
}

#[tokio::test]
async fn a_cloud_model_is_registered_only_at_an_address_this_server_may_call() -> Result<()> {
    let ready = ready().await?;
    for (endpoint, code) in [
        ("http://api.example.com", "egress.https_only"),
        ("https://api.example.com:8443", "egress.port_443_only"),
    ] {
        let mut asked = cloud(Some(the_key()), None);
        asked["endpoint"] = endpoint.into();
        let refused = ready
            .registry
            .call(&ready.owner, "agents.set_model", asked)
            .await
            .expect_err("refused");
        assert_eq!(refused.code, code, "{endpoint}");
    }
    let refused = ready
        .registry
        .call(&ready.owner, "agents.set_model", cloud(None, None))
        .await
        .expect_err("no key");
    assert_eq!(refused.code, "agents.needs_a_key");
    Ok(())
}

/// **The provider key is sealed, and never in a log, the chain, a backup or a
/// takeout**, nor in any answer to a client; one sealed by another server's key
/// is asked for again.
#[tokio::test]
async fn the_provider_key_is_sealed_and_nowhere_else() -> Result<()> {
    let ready = ready().await?;
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    let shown = ready
        .registry
        .call(
            &ready.owner,
            "agents.set_model",
            cloud(Some(the_key()), None),
        )
        .await?;
    assert_eq!(shown["keySet"], true);
    let answers = [
        shown.to_string(),
        ready
            .registry
            .call(&ready.owner, "agents.model", serde_json::json!({}))
            .await?
            .to_string(),
    ];
    for answer in &answers {
        assert!(!answer.contains(the_key()), "{answer}");
    }
    assert_eq!(
        agents::provider_key(&ready.handle).await?.as_deref(),
        Some(the_key()),
        "the server can open it for a call"
    );

    let mut rows = ready
        .handle
        .conn()
        .query("SELECT * FROM agent_key; SELECT * FROM agent_model; SELECT * FROM audit;")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    for statement in 0..3 {
        let found: Vec<serde_json::Value> = rows
            .take(statement)
            .map_err(xlarge_platform::error::AppError::from)?;
        let text = serde_json::to_string(&found).expect("text");
        assert!(!found.is_empty() || statement == 1, "statement {statement}");
        assert!(!text.contains(the_key()), "statement {statement}: {text}");
    }

    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(!takeout.contains(the_key()));
    assert!(
        !takeout.contains("agent_key:"),
        "no takeout carries the sealed key"
    );
    assert!(
        takeout.contains("agent_model:"),
        "the model's settings travel"
    );

    let logs = log.text();
    assert!(!logs.is_empty(), "the test read the log");
    assert!(!logs.contains(the_key()), "{logs}");

    // A key sealed by another server's key — a restore — is asked for again.
    ready
        .handle
        .conn()
        .query("UPDATE agent_key SET key_id = 'another-servers-key'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let shown = ready
        .registry
        .call(&ready.owner, "agents.model", serde_json::json!({}))
        .await?;
    assert_eq!(shown["keySet"], false);
    assert!(agents::provider_key(&ready.handle).await?.is_none());
    Ok(())
}

/// *Full* on a cloud model only with the owner's consent, kept in the chain;
/// taken back, a model at full falls back to blind; and the database refuses
/// full without consent whoever writes.
#[tokio::test]
async fn full_on_a_cloud_model_needs_the_owner_s_consent() -> Result<()> {
    let ready = ready().await?;
    let call = |name: &'static str, input: serde_json::Value| {
        ready.registry.call(&ready.owner, name, input)
    };
    let shown = call("agents.set_model", cloud(Some(the_key()), None)).await?;
    let version = shown["model"]["version"].clone();
    let refused = call(
        "agents.set_level",
        serde_json::json!({ "level": "full", "version": version }),
    )
    .await
    .expect_err("no consent");
    assert_eq!(refused.code, "agents.needs_consent");

    let shown = call("agents.consent", serde_json::json!({ "version": version })).await?;
    assert_eq!(
        shown["model"]["consent"]["wording"],
        agents::CONSENT_WORDING
    );
    let shown = call(
        "agents.set_level",
        serde_json::json!({ "level": "full", "version": shown["model"]["version"] }),
    )
    .await?;
    assert_eq!(shown["model"]["level"], "full");

    let shown = call(
        "agents.withdraw_consent",
        serde_json::json!({ "version": shown["model"]["version"] }),
    )
    .await?;
    assert_eq!(shown["model"]["level"], "blind");
    assert!(shown["model"]["consent"].is_null());

    let mut chain = ready
        .handle
        .conn()
        .query("SELECT VALUE action FROM audit WHERE action CONTAINS 'consent' ORDER BY seq")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let consents: Vec<String> = chain
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(consents, ["agents.consent", "agents.withdraw_consent"]);

    let mut forced = ready
        .handle
        .conn()
        .query("UPDATE type::record('agent_model', 'the') SET level = 'full'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let refused = forced.take::<Vec<serde_json::Value>>(0);
    assert!(
        refused.is_err_and(|err| err.to_string().contains("agents.needs_consent")),
        "the database holds the line too"
    );
    Ok(())
}

/// Lendings are a page. The two-hundred-and-first used to be unreachable:
/// the read stopped at 200 and the answer had no cursor.
#[tokio::test]
async fn lendings_are_a_page() -> Result<()> {
    let ready = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_platform::lending::definitions())?;
    let person = ready.owner.principal().user.clone();
    ready
        .handle
        .conn()
        .query(
            "CREATE lending SET person = $person, rights = 'one', rate = 1,
                 lent_at = <datetime>'2026-10-14T01:00:00Z',
                 until = <datetime>'2026-10-20T00:00:00Z';
             CREATE lending SET person = $person, rights = 'two', rate = 1,
                 lent_at = <datetime>'2026-10-14T02:00:00Z',
                 until = <datetime>'2026-10-20T00:00:00Z';",
        )
        .bind(("person", person))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let page = registry
        .call(
            &ready.owner,
            "agents.lendings",
            serde_json::json!({ "limit": 1 }),
        )
        .await?;
    let rows = page["rows"].as_array().expect("a page of rows");
    assert_eq!(rows.len(), 1, "{page}");
    let cursor = page["nextCursor"].as_str().expect("a cursor");
    let rest = registry
        .call(
            &ready.owner,
            "agents.lendings",
            serde_json::json!({ "limit": 1, "cursor": cursor }),
        )
        .await?;
    assert_eq!(rest["rows"].as_array().map(Vec::len), Some(1), "{rest}");
    assert!(
        rest.get("nextCursor").is_none_or(|cursor| cursor.is_null()),
        "{rest}"
    );
    Ok(())
}
