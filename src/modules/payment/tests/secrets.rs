//! A sealed iyzico key (spec 185): absent from a read, a log, a row a person
//! can select, and a takeout. A second workspace opens its own key.

use std::sync::{Arc, LazyLock, Mutex};

use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

pub(crate) struct Ready {
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    pub(crate) owner: Ctx,
    registry: Registry,
}

impl Ready {
    pub(crate) async fn call(
        &self,
        name: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.registry.call(&self.owner, name, input).await
    }
}

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

async fn workspace(db: &Db, key: &str) -> Result<(Handle, Ctx)> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_payment::migrate(&handle).await?;
    let email = format!("owner@{key}.test");
    identity::create_user(
        &handle,
        NewUser {
            email: email.clone(),
            name: email.clone(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &email, PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    Ok((handle, owner))
}

pub(crate) async fn ready() -> Result<Ready> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db, "acme").await?;
    plan::keep(&db, "acme", trial()).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;
    Ok(Ready {
        db,
        handle,
        owner,
        registry,
    })
}

fn saving(
    kind: &str,
    enabled: bool,
    version: i64,
    api_key: &str,
    secret: &str,
) -> serde_json::Value {
    serde_json::json!({
        "kind": kind,
        "enabled": enabled,
        "version": version,
        "apiKey": api_key,
        "secret": secret,
    })
}

pub(crate) struct Lines(pub(crate) Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_secret_is_sealed_and_nowhere_else() -> Result<()> {
    let ready = ready().await?;
    let api_key = format!("iyzi-key-{}", xlarge_platform::ids::new_id());
    let secret = format!("iyzi-secret-{}", xlarge_platform::ids::new_id());
    let logged = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer = {
        let logged = logged.clone();
        move || Lines(logged.clone())
    };
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(writer)
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);

    let shown = ready
        .call("payment.save", saving("iyzico", true, 0, &api_key, &secret))
        .await?;
    assert_eq!(shown["providers"][2]["secretSet"], true, "{shown}");
    assert_eq!(shown["providers"][2]["enabled"], true, "{shown}");
    let read = ready
        .call("payment.settings", serde_json::json!({}))
        .await?;
    for answer in [&shown, &read] {
        let text = answer.to_string();
        assert!(!text.contains(&api_key), "{text}");
        assert!(!text.contains(&secret), "{text}");
    }

    let mut rows = ready
        .handle
        .conn()
        .query("SELECT * FROM payment_secret; SELECT * FROM payment_provider; SELECT * FROM audit;")
        .await
        .map_err(AppError::from)?;
    for statement in 0..3 {
        let found: Vec<serde_json::Value> = rows.take(statement).map_err(AppError::from)?;
        assert!(!found.is_empty(), "statement {statement}");
        let text = serde_json::to_string(&found).expect("text");
        assert!(!text.contains(&api_key), "statement {statement}: {text}");
        assert!(!text.contains(&secret), "statement {statement}: {text}");
    }

    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(!takeout.contains(&api_key));
    assert!(!takeout.contains(&secret));
    assert!(!takeout.contains("payment_secret:"));
    assert!(takeout.contains("payment_provider:"));

    let logs = String::from_utf8(logged.lock().expect("logs").clone()).expect("text");
    assert!(!logs.is_empty(), "the test read the log");
    assert!(!logs.contains(&api_key), "{logs}");
    assert!(!logs.contains(&secret), "{logs}");

    let opened = settings::open_keys(&ready.handle).await?;
    let opened = opened.expect("the workspace opens its own key");
    assert_eq!(opened.api_key, api_key);
    assert_eq!(opened.secret, secret);
    let debug = format!("{opened:?}");
    assert!(!debug.contains(&api_key));
    assert!(!debug.contains(&secret));
    assert!(debug.contains("[redacted]"));
    Ok(())
}

#[tokio::test]
async fn a_second_workspace_opens_its_own_key() -> Result<()> {
    let ready = ready().await?;
    let (other_handle, other) = workspace(&ready.db, "beta").await?;
    let first_key = format!("key-a-{}", xlarge_platform::ids::new_id());
    let first_secret = format!("secret-a-{}", xlarge_platform::ids::new_id());
    let second_key = format!("key-b-{}", xlarge_platform::ids::new_id());
    let second_secret = format!("secret-b-{}", xlarge_platform::ids::new_id());
    settings::save(
        &ready.owner,
        Save {
            kind: "iyzico".into(),
            enabled: false,
            live: false,
            api_key: Some(first_key.clone()),
            secret: Some(first_secret.clone()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    settings::save(
        &other,
        Save {
            kind: "iyzico".into(),
            enabled: false,
            live: false,
            api_key: Some(second_key.clone()),
            secret: Some(second_secret.clone()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let opened = settings::open_keys(&other_handle)
        .await?
        .expect("beta's key");
    assert_eq!(opened.api_key, second_key);
    assert_eq!(opened.secret, second_secret);
    assert_ne!(opened.api_key, first_key);
    assert_ne!(opened.secret, first_secret);
    let mut rows = other_handle
        .conn()
        .query("SELECT * FROM payment_secret")
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    let text = serde_json::to_string(&found).expect("text");
    assert!(!text.contains(&first_key));
    assert!(!text.contains(&first_secret));
    assert!(!text.contains(&second_key));
    assert!(!text.contains(&second_secret));
    Ok(())
}

#[tokio::test]
async fn demo_is_refused_on_a_live_workspace_and_kept_on_a_trial() -> Result<()> {
    let ready = ready().await?;
    let err = settings::save(
        &ready.owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await;
    // The ready workspace is on a trial, so Demo is allowed.
    let shown = err.expect("a trial may turn Demo on");
    assert!(shown.providers[0].enabled);
    assert_eq!(shown.providers[0].kind, "demo");

    let (live_handle, live) = workspace(&ready.db, "live").await?;
    let err = settings::save(
        &live,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: true,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await
    .expect_err("a workspace with no plan is not a trial");
    assert_eq!(err.code, "payment.demo_live");
    let mut rows = live_handle
        .conn()
        .query("SELECT * FROM payment_provider WHERE kind = 'demo'")
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    assert!(found.is_empty(), "a refused Demo writes nothing: {found:?}");
    Ok(())
}

#[tokio::test]
async fn an_unknown_provider_and_a_stale_save_are_refused() -> Result<()> {
    let ready = ready().await?;
    let err = settings::save(
        &ready.owner,
        Save {
            kind: "worldline".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await
    .expect_err("worldline is not a provider");
    assert_eq!(err.code, "payment.unknown_provider");
    let shown = settings::save(
        &ready.owner,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let err = settings::save(
        &ready.owner,
        Save {
            kind: "transfer".into(),
            enabled: false,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await
    .expect_err("version 0 is no longer the row");
    assert_eq!(err.code, "payment.stale");
    assert_eq!(shown.providers[1].version, 1);
    Ok(())
}

#[tokio::test]
async fn iyzico_on_without_a_key_is_refused_and_an_empty_paste_keeps_the_old_one() -> Result<()> {
    let ready = ready().await?;
    let err = settings::save(
        &ready.owner,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await
    .expect_err("on needs a pair");
    assert_eq!(err.code, "payment.keys_missing");
    let api_key = format!("kept-{}", xlarge_platform::ids::new_id());
    let secret = format!("kept-secret-{}", xlarge_platform::ids::new_id());
    let shown = settings::save(
        &ready.owner,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: true,
            api_key: Some(api_key.clone()),
            secret: Some(secret.clone()),
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("fee.card".into()),
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    assert!(shown.providers[2].live);
    assert_eq!(shown.providers[2].fee_profile.as_deref(), Some("fee.card"));
    let again = settings::save(
        &ready.owner,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: true,
            api_key: Some("  ".into()),
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("fee.card".into()),
            iban: None,
            currency: None,
            version: shown.providers[2].version,
        },
    )
    .await?;
    assert!(again.providers[2].secret_set);
    let opened = settings::open_keys(&ready.handle).await?.expect("kept");
    assert_eq!(opened.api_key, api_key);
    assert_eq!(opened.secret, secret);
    Ok(())
}
