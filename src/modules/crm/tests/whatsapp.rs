//! The owner's WhatsApp switch and the sealed secrets (spec 175): off by
//! default; empty calls nobody; sealed in storage and absent from answers,
//! logs, the chain, a takeout and a backup; refused without crm.admin.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use xlarge_module_crm::deals::{ROBOT_GRANTS, ROBOT_NAME};
use xlarge_module_crm::whatsapp;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{Answer, Deliver, Egress, Outgoing, Resolve};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);
static TOKEN: LazyLock<String> = LazyLock::new(|| format!("at-{}", xlarge_platform::ids::new_id()));
static APP_SECRET: LazyLock<String> =
    LazyLock::new(|| format!("as-{}", xlarge_platform::ids::new_id()));
static VERIFY: LazyLock<String> =
    LazyLock::new(|| format!("vt-{}", xlarge_platform::ids::new_id()));

struct Ready {
    db: Db,
    handle: Handle,
    owner: Ctx,
    seller: Ctx,
    registry: Registry,
}

impl Ready {
    async fn call(
        &self,
        as_who: &Ctx,
        name: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.registry.call(as_who, name, input).await
    }
}

async fn ready() -> Result<Ready> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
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
    xlarge_platform::entitlement::grant(&db, "acme", "crm", Some("for a test".into()), None)
        .await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    let files = Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("owner@acme.com", Role::Owner),
        ("seller@acme.com", Role::Operator),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some(PASSWORD.into()),
            },
        )
        .await?;
        let grant = identity::sign_in(&handle, email, PASSWORD).await?;
        sessions.push(Ctx::open(&db, &files, "acme", &grant.token).await?);
    }
    let mut registry = Registry::new();
    registry.add(xlarge_module_crm::actions::definitions())?;
    let seller = sessions.swap_remove(1);
    let owner = sessions.swap_remove(0);
    Ok(Ready {
        db,
        handle,
        owner,
        seller,
        registry,
    })
}

fn turning_on() -> serde_json::Value {
    serde_json::json!({
        "open": true,
        "publicUrl": "https://acme.example",
        "phoneNumberId": "123456789012345",
        "accessToken": &*TOKEN,
        "appSecret": &*APP_SECRET,
        "verifyToken": &*VERIFY,
    })
}

fn code_of(err: &AppError) -> &str {
    &err.code
}

/// Off by default; empty calls nobody; a salesperson is refused; turning it
/// on names the address and the phone number id, and the screen is told the
/// secrets are kept.
#[tokio::test]
async fn off_by_default_and_empty_calls_nobody() -> Result<()> {
    let ready = ready().await?;
    let shown = ready
        .call(&ready.owner, "crm.whatsapp", serde_json::json!({}))
        .await?;
    assert_eq!(shown["open"], false, "{shown}");
    assert_eq!(shown["canKeepASecret"], true, "{shown}");
    assert_eq!(shown["tokenSet"], false, "{shown}");
    assert_eq!(shown["appSecretSet"], false, "{shown}");
    assert_eq!(shown["verifyTokenSet"], false, "{shown}");
    assert_eq!(shown["version"], 0, "{shown}");
    assert!(whatsapp::connection(&ready.handle).await?.is_none());

    let refused = ready
        .call(&ready.seller, "crm.set_whatsapp", turning_on())
        .await
        .expect_err("crm.admin");
    assert_eq!(code_of(&refused), "action.not_allowed", "{refused:?}");
    let refused = ready
        .call(&ready.seller, "crm.whatsapp", serde_json::json!({}))
        .await
        .expect_err("crm.admin");
    assert_eq!(code_of(&refused), "action.not_allowed", "{refused:?}");

    let shown = ready
        .call(&ready.owner, "crm.set_whatsapp", turning_on())
        .await?;
    assert_eq!(shown["open"], true, "{shown}");
    assert_eq!(shown["publicUrl"], "https://acme.example");
    assert_eq!(shown["phoneNumberId"], "123456789012345");
    assert_eq!(shown["tokenSet"], true);
    assert_eq!(shown["appSecretSet"], true);
    assert_eq!(shown["verifyTokenSet"], true);
    assert_eq!(shown["version"], 1);
    let connected = whatsapp::connection(&ready.handle)
        .await?
        .expect("the switch is on");
    assert_eq!(connected.public_url, "https://acme.example");
    assert_eq!(connected.phone_number_id, "123456789012345");
    assert_eq!(connected.token, *TOKEN);
    assert_eq!(connected.app_secret, *APP_SECRET);
    assert_eq!(connected.verify_token, *VERIFY);

    let off = serde_json::json!({
        "open": false,
        "publicUrl": "https://acme.example",
        "phoneNumberId": "123456789012345",
        "version": 1,
    });
    let shown = ready.call(&ready.owner, "crm.set_whatsapp", off).await?;
    assert_eq!(shown["open"], false, "{shown}");
    assert_eq!(
        shown["tokenSet"], true,
        "secrets stay while the switch is off"
    );
    assert!(
        whatsapp::connection(&ready.handle).await?.is_none(),
        "empty calls nobody"
    );
    Ok(())
}

/// The access token, App Secret and verify token are sealed at rest, and in
/// no answer, chain entry, takeout (and so the nightly backup) or log line.
/// A secret sealed under another server's key is asked for again.
#[tokio::test]
async fn the_secrets_are_sealed_and_nowhere_else() -> Result<()> {
    let ready = ready().await?;
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    let shown = ready
        .call(&ready.owner, "crm.set_whatsapp", turning_on())
        .await?;
    let read = ready
        .call(&ready.owner, "crm.whatsapp", serde_json::json!({}))
        .await?;
    for secret in [&*TOKEN, &*APP_SECRET, &*VERIFY] {
        for answer in [&shown, &read] {
            assert!(!answer.to_string().contains(secret), "{answer}");
        }
    }

    let mut rows = ready
        .handle
        .conn()
        .query(
            "SELECT * FROM crm_whatsapp_secret; SELECT * FROM crm_whatsapp; SELECT * FROM audit;",
        )
        .await
        .map_err(AppError::from)?;
    for statement in 0..3 {
        let found: Vec<serde_json::Value> = rows.take(statement).map_err(AppError::from)?;
        let text = serde_json::to_string(&found).expect("text");
        assert!(!found.is_empty(), "statement {statement}");
        for secret in [&*TOKEN, &*APP_SECRET, &*VERIFY] {
            assert!(!text.contains(secret), "statement {statement}: {text}");
        }
    }

    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    for secret in [&*TOKEN, &*APP_SECRET, &*VERIFY] {
        assert!(!takeout.contains(secret));
    }
    assert!(
        !takeout.contains("crm_whatsapp_secret:"),
        "no takeout carries the secrets, and so neither does a backup"
    );
    assert!(
        takeout.contains("crm_whatsapp:"),
        "the switch and the public address travel"
    );

    let logs = log.text();
    assert!(!logs.is_empty(), "the test read the log");
    for secret in [&*TOKEN, &*APP_SECRET, &*VERIFY] {
        assert!(!logs.contains(secret), "{secret} in {logs}");
    }

    ready
        .handle
        .conn()
        .query("UPDATE crm_whatsapp_secret SET key_id = 'another00servers'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let shown = ready
        .call(&ready.owner, "crm.whatsapp", serde_json::json!({}))
        .await?;
    assert_eq!(shown["tokenSet"], false, "{shown}");
    assert_eq!(shown["appSecretSet"], false, "{shown}");
    assert_eq!(shown["verifyTokenSet"], false, "{shown}");
    assert!(whatsapp::connection(&ready.handle).await?.is_none());
    Ok(())
}

/// Turning the channel on without the address, the phone number id or a
/// secret is refused; an empty secret keeps the one kept; a write at an old
/// version is refused.
#[tokio::test]
async fn turning_it_on_needs_the_address_the_number_and_the_secrets() -> Result<()> {
    let ready = ready().await?;
    let mut missing = turning_on();
    missing["publicUrl"] = serde_json::json!("");
    let refused = ready
        .call(&ready.owner, "crm.set_whatsapp", missing)
        .await
        .expect_err("no address");
    assert_eq!(code_of(&refused), "crm.whatsapp_no_address");

    let mut missing = turning_on();
    missing["phoneNumberId"] = serde_json::json!("");
    let refused = ready
        .call(&ready.owner, "crm.set_whatsapp", missing)
        .await
        .expect_err("no phone");
    assert_eq!(code_of(&refused), "crm.whatsapp_no_phone");

    let mut missing = turning_on();
    missing["accessToken"] = serde_json::json!("");
    let refused = ready
        .call(&ready.owner, "crm.set_whatsapp", missing)
        .await
        .expect_err("no token");
    assert_eq!(code_of(&refused), "crm.whatsapp_needs_token");

    let shown = ready
        .call(&ready.owner, "crm.set_whatsapp", turning_on())
        .await?;
    assert_eq!(shown["version"], 1);
    let mut again = turning_on();
    again["accessToken"] = serde_json::json!("");
    again["appSecret"] = serde_json::json!("");
    again["verifyToken"] = serde_json::json!("");
    again["publicUrl"] = serde_json::json!("https://lab.acme.example");
    again["version"] = serde_json::json!(1);
    let shown = ready
        .call(&ready.owner, "crm.set_whatsapp", again.clone())
        .await?;
    assert_eq!(shown["publicUrl"], "https://lab.acme.example");
    assert_eq!(shown["tokenSet"], true);
    assert_eq!(shown["version"], 2);
    let connected = whatsapp::connection(&ready.handle)
        .await?
        .expect("still on");
    assert_eq!(connected.token, *TOKEN);

    let stale = ready
        .call(&ready.owner, "crm.set_whatsapp", again)
        .await
        .expect_err("read at version 1, now at 2");
    assert_eq!(code_of(&stale), "crm.stale");

    let mut http = turning_on();
    http["publicUrl"] = serde_json::json!("http://acme.example");
    http["version"] = serde_json::json!(2);
    let refused = ready
        .call(&ready.owner, "crm.set_whatsapp", http)
        .await
        .expect_err("https only");
    assert_eq!(code_of(&refused), "egress.https_only");
    Ok(())
}

const DOOR_SECRET: &str = "app-secret-fixed-for-the-door";
const DOOR_VERIFY: &str = "verify-token-fixed-for-the-door";
const DOOR_PHONE: &str = "123456789012345";
const USER: &str = "US.1349123456789012";
const FROM: &str = "16315551234";
const BODY: &str = "Hello from WhatsApp";

fn sign(raw: &[u8]) -> String {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, DOOR_SECRET.as_bytes());
    format!(
        "sha256={}",
        hex::encode(aws_lc_rs::hmac::sign(&key, raw).as_ref())
    )
}

fn door_on() -> serde_json::Value {
    serde_json::json!({
        "open": true,
        "publicUrl": "https://acme.example",
        "phoneNumberId": DOOR_PHONE,
        "accessToken": "access-token-fixed-for-the-door",
        "appSecret": DOOR_SECRET,
        "verifyToken": DOOR_VERIFY,
    })
}

async fn opened() -> Result<(Ready, Ctx)> {
    let mut ready = ready().await?;
    ready.registry.about(xlarge_module_crm::actions::SUBJECTS)?;
    xlarge_module_crm::seed(&ready.handle).await?;
    ready
        .call(&ready.owner, "crm.set_whatsapp", door_on())
        .await?;
    let system = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    Ok((ready, system))
}

async fn deliver(
    ready: &Ready,
    system: &Ctx,
    raw: &str,
    signature: Option<&str>,
) -> Result<xlarge_module_crm::inbound::DoorAnswer> {
    xlarge_module_crm::inbound::post(system, &ready.registry, raw.as_bytes(), signature).await
}

async fn rows_of(handle: &Handle, which: &str) -> Result<i64> {
    // `SELECT VALUE count()` comes back as an object on an empty table, so a
    // length is what the assertion can read.
    let sql = match which {
        "lead" => "RETURN array::len(SELECT VALUE id FROM crm_lead)",
        "message" => "RETURN array::len(SELECT VALUE id FROM crm_whatsapp_message)",
        "thread" => "RETURN array::len(SELECT VALUE id FROM crm_whatsapp_thread)",
        "receipt" => "RETURN array::len(SELECT VALUE id FROM crm_whatsapp_receipt)",
        "reply" => "RETURN array::len(SELECT VALUE id FROM crm_whatsapp_reply)",
        other => panic!("a test named {other}"),
    };
    let found: Vec<i64> = handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found.into_iter().next().unwrap_or(0))
}

fn envelope(phone_number_id: &str, contacts: &str, messages: &str, statuses: &str) -> String {
    format!(
        "{{\n  \"object\": \"whatsapp_business_account\",\n  \"entry\": [{{\n    \"id\": \"WABA\",\n    \"changes\": [{{\n      \"field\": \"messages\",\n      \"value\": {{\n        \"messaging_product\": \"whatsapp\",\n        \"metadata\": {{ \"display_phone_number\": \"15550783881\", \"phone_number_id\": \"{phone_number_id}\" }},\n        \"contacts\": {contacts},\n        \"messages\": {messages},\n        \"statuses\": {statuses}\n      }}\n    }}]\n  }}]\n}}\n"
    )
}

fn contact(name: &str, user: Option<&str>, wa: Option<&str>) -> String {
    let mut parts = vec![format!("\"profile\": {{ \"name\": \"{name}\" }}")];
    if let Some(wa) = wa {
        parts.push(format!("\"wa_id\": \"{wa}\""));
    }
    if let Some(user) = user {
        parts.push(format!("\"user_id\": \"{user}\""));
    }
    format!("{{{}}}", parts.join(", "))
}

fn text_message(id: &str, user: Option<&str>, from: Option<&str>, body: &str) -> String {
    let mut parts = Vec::new();
    if let Some(from) = from {
        parts.push(format!("\"from\": \"{from}\""));
    }
    if let Some(user) = user {
        parts.push(format!("\"from_user_id\": \"{user}\""));
    }
    parts.push(format!("\"id\": \"{id}\""));
    parts.push("\"timestamp\": \"1749413343\"".to_string());
    parts.push("\"type\": \"text\"".to_string());
    parts.push(format!("\"text\": {{ \"body\": \"{body}\" }}"));
    format!("{{{}}}", parts.join(", "))
}

fn hello(id: &str) -> String {
    envelope(
        DOOR_PHONE,
        &format!("[{}]", contact("Ada Lovelace", Some(USER), Some(FROM))),
        &format!("[{}]", text_message(id, Some(USER), Some(FROM), BODY)),
        "[]",
    )
}

/// A trial that left CRM read-only closes the inbound door: the registry
/// refuses the write, nothing is kept, and Meta is told to retry later.
#[tokio::test]
async fn a_read_only_crm_keeps_no_inbound_message() -> Result<()> {
    let (ready, _) = opened().await?;
    let platform = ready.db.platform().await?;
    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &["crm".to_string()]).await?;
    let system = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    let raw = hello("wamid.read-only");
    let refused = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(refused.status, 503, "the caller is asked to retry later");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    Ok(())
}

/// A bad signature, and a missing one, keep nothing.
#[tokio::test]
async fn a_bad_signature_keeps_nothing() -> Result<()> {
    let (ready, system) = opened().await?;
    let raw = hello("wamid.HBgLMTYzMTU1NTEyMzQVAgARGBI");
    let wrong = deliver(
        &ready,
        &system,
        &raw,
        Some("sha256=0000000000000000000000000000000000000000000000000000000000000000"),
    )
    .await?;
    assert_eq!(wrong.status, 403, "a bad signature is refused");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    let missing = deliver(&ready, &system, &raw, None).await?;
    assert_eq!(missing.status, 403, "a missing signature is refused");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);

    let forged = ready
        .call(
            &ready.owner,
            "crm.receive_whatsapp",
            serde_json::json!({
                "messages": [{
                    "metaId": "wamid.forged",
                    "userId": USER,
                    "phone": FROM,
                    "kind": "text",
                    "body": BODY,
                    "arrived": "2026-06-08T12:00:00Z",
                }]
            }),
        )
        .await
        .expect_err("a person cannot forge an inbound message");
    assert_eq!(code_of(&forged), "action.not_allowed");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    Ok(())
}

/// The signature is over the raw bytes. A tag of the re-serialized JSON is
/// refused, and the same bytes with their own tag are kept.
#[tokio::test]
async fn a_signature_over_reserialized_json_is_refused() -> Result<()> {
    let (ready, system) = opened().await?;
    let raw = hello("wamid.HBgLMTYzMTU1NTEyMzQVAgARGBI");
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("the note's shape");
    let again = serde_json::to_vec(&parsed).expect("compact json");
    assert_ne!(
        raw.as_bytes(),
        again.as_slice(),
        "the raw body is not the re-serialized JSON"
    );
    let refused = deliver(&ready, &system, &raw, Some(&sign(&again))).await?;
    assert_eq!(refused.status, 403);
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);

    let kept = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(kept.status, 200);
    assert_eq!(rows_of(&ready.handle, "message").await?, 1);
    Ok(())
}

/// The verify token is compared with the sealed one. A wrong one is refused
/// and stores nothing. The right one answers the challenge as text.
#[tokio::test]
async fn a_wrong_verify_token_is_refused() -> Result<()> {
    let (ready, _) = opened().await?;
    let right = xlarge_module_crm::inbound::verify(
        &ready.handle,
        Some("subscribe"),
        Some(DOOR_VERIFY),
        Some("challenge-token"),
    )
    .await?;
    assert_eq!(right.status, 200);
    assert!(right.plain);
    assert_eq!(right.body, "challenge-token");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);

    let wrong = xlarge_module_crm::inbound::verify(
        &ready.handle,
        Some("subscribe"),
        Some("not-the-token"),
        Some("challenge-token"),
    )
    .await?;
    assert_eq!(wrong.status, 403);
    assert!(!wrong.plain);
    assert!(wrong.body.is_empty(), "a refusal reflects nothing");
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);

    let mode = xlarge_module_crm::inbound::verify(
        &ready.handle,
        Some("unsubscribe"),
        Some(DOOR_VERIFY),
        Some("challenge-token"),
    )
    .await?;
    assert_eq!(mode.status, 403);
    Ok(())
}

/// Two messages from one sender are one lead, and the managers are told once.
/// The chain records the arrival, not the words.
#[tokio::test]
async fn two_messages_from_one_sender_are_one_lead() -> Result<()> {
    let (ready, system) = opened().await?;
    for id in ["wamid.one", "wamid.two"] {
        let raw = hello(id);
        let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
        assert_eq!(answer.status, 200, "{id}");
    }
    assert_eq!(rows_of(&ready.handle, "lead").await?, 1);
    assert_eq!(rows_of(&ready.handle, "message").await?, 2);
    assert_eq!(rows_of(&ready.handle, "thread").await?, 1);
    let thread = &threads(&ready.handle).await?[0];
    let lead = xlarge_module_crm::pipeline::lead_row(
        &ready.handle,
        thread["lead"].as_str().expect("lead"),
    )
    .await?;
    assert_eq!(lead.source, "whatsapp");
    assert_eq!(lead.stage_name, "crm.stage.new");
    assert_eq!(lead.contact.as_deref(), Some("Ada Lovelace"));
    assert_eq!(lead.phone.as_deref(), Some(FROM));
    let owner = ready.owner.principal().user.clone();
    let told = xlarge_platform::notify::unread(&ready.handle, &owner, Role::Owner)
        .await?
        .into_iter()
        .filter(|notice| notice.code == "crm.told.whatsapp")
        .count();
    assert_eq!(told, 1, "the managers are told once");

    let chain = chain_text(&ready.handle).await?;
    assert!(chain.contains("[personal]"), "{chain}");
    assert!(
        !chain.contains(BODY),
        "the words are not in the chain: {chain}"
    );
    assert!(!chain.contains("Ada Lovelace"), "{chain}");
    assert!(!chain.contains(FROM), "{chain}");
    assert!(!chain.contains(USER), "{chain}");
    Ok(())
}

/// The same Meta id delivered twice is one message.
#[tokio::test]
async fn the_same_message_id_twice_is_kept_once() -> Result<()> {
    let (ready, system) = opened().await?;
    let raw = hello("wamid.HBgLMTYzMTU1NTEyMzQVAgARGBI");
    let signature = sign(raw.as_bytes());
    let first = deliver(&ready, &system, &raw, Some(&signature)).await?;
    let second = deliver(&ready, &system, &raw, Some(&signature)).await?;
    assert_eq!(first.status, 200);
    assert_eq!(second.status, 200, "already kept is still 200");
    assert_eq!(rows_of(&ready.handle, "message").await?, 1);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 1);
    Ok(())
}

/// A user id with no number, then the same user id with a number: one thread,
/// and the number is written onto it and its lead.
#[tokio::test]
async fn a_user_id_then_its_number_is_one_thread() -> Result<()> {
    let (ready, system) = opened().await?;
    let first = envelope(
        DOOR_PHONE,
        &format!("[{}]", contact("Ada Lovelace", Some(USER), None)),
        &format!(
            "[{}]",
            text_message("wamid.bare", Some(USER), None, "No number yet")
        ),
        "[]",
    );
    let answer = deliver(&ready, &system, &first, Some(&sign(first.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    let bare = &threads(&ready.handle).await?[0];
    let lead = bare["lead"].as_str().expect("lead");
    let shown = ready
        .call(
            &ready.owner,
            "crm.whatsapp_thread",
            serde_json::json!({ "id": lead }),
        )
        .await?;
    assert_eq!(shown["phone"], serde_json::Value::Null, "{shown}");
    assert_eq!(shown["profileName"], "Ada Lovelace", "{shown}");
    assert_eq!(shown["noNumber"], true, "{shown}");
    assert_eq!(shown["link"], serde_json::Value::Null, "{shown}");
    let second = hello("wamid.with-number");
    let answer = deliver(&ready, &system, &second, Some(&sign(second.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    assert_eq!(rows_of(&ready.handle, "thread").await?, 1);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 1);
    assert_eq!(rows_of(&ready.handle, "message").await?, 2);
    let thread = &threads(&ready.handle).await?[0];
    assert_eq!(thread["user_id"], USER);
    assert_eq!(thread["phone"], FROM);
    let lead = xlarge_module_crm::pipeline::lead_row(
        &ready.handle,
        thread["lead"].as_str().expect("lead"),
    )
    .await?;
    assert_eq!(lead.phone.as_deref(), Some(FROM));
    Ok(())
}

/// A call for another phone number id is ignored: 200, and nothing kept.
#[tokio::test]
async fn another_phone_number_id_is_ignored() -> Result<()> {
    let (ready, system) = opened().await?;
    let raw = envelope(
        "999999999999999",
        &format!("[{}]", contact("Ada Lovelace", Some(USER), Some(FROM))),
        &format!(
            "[{}]",
            text_message("wamid.other", Some(USER), Some(FROM), BODY)
        ),
        "[]",
    );
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200, "ignored is not a refusal");
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    assert_eq!(rows_of(&ready.handle, "thread").await?, 0);
    Ok(())
}

/// The switch off keeps nothing, even with a signature that would otherwise match.
#[tokio::test]
async fn the_switch_off_keeps_nothing() -> Result<()> {
    let (ready, system) = opened().await?;
    let shown = ready
        .call(&ready.owner, "crm.whatsapp", serde_json::json!({}))
        .await?;
    let off = serde_json::json!({
        "open": false,
        "publicUrl": "https://acme.example",
        "phoneNumberId": DOOR_PHONE,
        "version": shown["version"],
    });
    ready.call(&ready.owner, "crm.set_whatsapp", off).await?;
    let raw = hello("wamid.while-off");
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_ne!(answer.status, 200);
    assert_eq!(answer.status, 404);
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    Ok(())
}

/// A known number lands on its lead. A number on a deal with no lead opens
/// one lead on that deal's customer, and the managers are not told.
#[tokio::test]
async fn a_known_number_lands_on_its_lead_and_its_deal() -> Result<()> {
    let (ready, system) = opened().await?;
    let made = ready
        .call(
            &ready.owner,
            "crm.create",
            serde_json::json!({
                "title": "Already here",
                "phone": "+1 631-555-1234",
            }),
        )
        .await?;
    let lead_id = made["id"].as_str().expect("a lead").to_string();
    let raw = hello("wamid.known");
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 1);
    let thread = &threads(&ready.handle).await?[0];
    assert_eq!(thread["lead"], lead_id);

    let partner = xlarge_module_partners::published::bring(
        &ready.handle,
        xlarge_module_partners::published::Brought {
            name: "Delta Labs".into(),
            kind: "customer".into(),
            tax_number: None,
            email: None,
            phone: Some("+90 555 111 2233".into()),
            address: None,
            city: None,
        },
    )
    .await?;
    let deal = ready
        .call(
            &ready.owner,
            "crm.open_deal",
            serde_json::json!({
                "title": "A deal",
                "partner": partner,
                "phone": "+90 555 111 2233",
            }),
        )
        .await?;
    let deal_id = deal["id"].as_str().expect("a deal").to_string();
    let raw = envelope(
        DOOR_PHONE,
        &format!(
            "[{}]",
            contact("Grace Hopper", Some("US.grace"), Some("905551112233"))
        ),
        &format!(
            "[{}]",
            text_message(
                "wamid.deal",
                Some("US.grace"),
                Some("905551112233"),
                "About the deal"
            )
        ),
        "[]",
    );
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 2);
    let linked: Vec<Option<String>> = ready
        .handle
        .conn()
        .query("SELECT VALUE record::id(lead) FROM type::record('crm_deal', $id)")
        .bind(("id", deal_id))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let linked = linked
        .into_iter()
        .next()
        .expect("the deal")
        .expect("its lead");
    assert_ne!(linked, lead_id);
    let opened = xlarge_module_crm::pipeline::lead_row(&ready.handle, &linked).await?;
    assert_eq!(opened.partner.as_deref(), Some(partner.as_str()));
    let owner = ready.owner.principal().user.clone();
    let told = xlarge_platform::notify::unread(&ready.handle, &owner, Role::Owner)
        .await?
        .into_iter()
        .filter(|notice| notice.code == "crm.told.whatsapp")
        .count();
    assert_eq!(told, 0, "a known sender does not open a stranger's notice");
    Ok(())
}

/// Anything other than text keeps a marker and no content, and nothing is downloaded.
#[tokio::test]
async fn another_kind_keeps_a_marker_and_no_content() -> Result<()> {
    let (ready, system) = opened().await?;
    let image = format!(
        "{{\"from\":\"{FROM}\",\"from_user_id\":\"{USER}\",\"id\":\"wamid.image\",\"timestamp\":\"1749413343\",\"type\":\"image\",\"image\":{{\"id\":\"MEDIA99\",\"mime_type\":\"image/jpeg\"}}}}"
    );
    let raw = envelope(
        DOOR_PHONE,
        &format!("[{}]", contact("Ada Lovelace", Some(USER), Some(FROM))),
        &format!("[{image}]"),
        "[]",
    );
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    assert_eq!(rows_of(&ready.handle, "message").await?, 1);
    let stored = table_text(&ready.handle, "message").await?;
    assert!(
        stored.contains("\"other\"") || stored.contains("other"),
        "{stored}"
    );
    assert!(!stored.contains("MEDIA99"), "{stored}");
    assert!(!stored.contains(BODY), "{stored}");
    Ok(())
}

/// A status is stored against the reply it names, with no text.
#[tokio::test]
async fn a_status_is_kept_against_the_reply_and_no_text() -> Result<()> {
    let (ready, system) = opened().await?;
    let raw = envelope(
        DOOR_PHONE,
        "[]",
        "[]",
        "[{\"id\":\"wamid.OUT\",\"status\":\"delivered\",\"timestamp\":\"1718039042\",\"recipient_id\":\"16315551234\",\"errors\":[{\"title\":\"secret words\"}]}]",
    );
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    assert_eq!(rows_of(&ready.handle, "receipt").await?, 1);
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    let stored = table_text(&ready.handle, "receipt").await?;
    assert!(stored.contains("delivered"), "{stored}");
    assert!(stored.contains("wamid.OUT"), "{stored}");
    assert!(!stored.contains("secret words"), "{stored}");
    assert!(!stored.contains("16315551234"), "{stored}");
    Ok(())
}

async fn threads(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    let found: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, user_id, phone, profile_name, record::id(lead) AS lead
             FROM crm_whatsapp_thread",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

async fn chain_text(handle: &Handle) -> Result<String> {
    let found: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT input, result FROM audit WHERE action = 'crm.receive_whatsapp'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(serde_json::to_string(&found).expect("text"))
}

async fn table_text(handle: &Handle, which: &str) -> Result<String> {
    let sql = match which {
        "message" => "SELECT kind, body, meta_id FROM crm_whatsapp_message",
        "receipt" => "SELECT reply, state FROM crm_whatsapp_receipt",
        other => panic!("a test named {other}"),
    };
    let found: Vec<serde_json::Value> = handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(serde_json::to_string(&found).expect("text"))
}

/// One call the stand-in saw. The token is allowed here: this is the egress,
/// which is where the Bearer header is supposed to be, and nowhere else.
#[derive(Clone, Debug)]
struct Posted {
    url: String,
    authorization: String,
    body: String,
}

static META_GATE: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
static POSTS: Mutex<Vec<Posted>> = Mutex::new(Vec::new());
static NEXT: Mutex<(u16, Vec<u8>)> = Mutex::new((200, Vec::new()));
/// Set by a test that wants to know how many send intents exist at the moment
/// Meta is called. None for every other test.
static PROBE: Mutex<Option<Handle>> = Mutex::new(None);
static INTENT_AT_CALL: AtomicI64 = AtomicI64::new(0);

/// Graph, and only Graph, resolves. Anything else is a name this test does
/// not know, so a send pointed at the wrong host never leaves the process.
fn install_meta() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let resolve: Resolve = Arc::new(|host: String| {
            Box::pin(async move {
                if host == "graph.facebook.com" {
                    Ok(vec![std::net::IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))])
                } else {
                    Err(AppError::new("egress.name_not_found").on_field("url"))
                }
            })
        });
        let send: Deliver = Arc::new(|outgoing: Outgoing| {
            let authorization = outgoing
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            let body = String::from_utf8_lossy(&outgoing.body).into_owned();
            POSTS.lock().expect("posts").push(Posted {
                url: outgoing.url,
                authorization,
                body,
            });
            let (status, bytes) = NEXT.lock().expect("next").clone();
            let probe = PROBE.lock().expect("probe").clone();
            Box::pin(async move {
                if let Some(handle) = probe {
                    let counted = handle
                        .conn()
                        .query("RETURN array::len(SELECT VALUE id FROM crm_whatsapp_intent)")
                        .await;
                    let n = match counted {
                        Ok(mut response) => response
                            .take::<Vec<i64>>(0)
                            .ok()
                            .and_then(|rows| rows.into_iter().next())
                            .unwrap_or(0),
                        Err(_) => 0,
                    };
                    INTENT_AT_CALL.store(n, Ordering::SeqCst);
                }
                Ok(Answer {
                    status,
                    body: bytes,
                })
            })
        });
        let installed =
            xlarge_platform::egress::stand_in_for_this_process(Egress::stand_in(resolve, send));
        assert!(
            installed,
            "this process already has an egress; the test will not call the network"
        );
    });
}

async fn meta_gate() -> tokio::sync::MutexGuard<'static, ()> {
    let guard = META_GATE.lock().await;
    install_meta();
    POSTS.lock().expect("posts").clear();
    *PROBE.lock().expect("probe") = None;
    INTENT_AT_CALL.store(0, Ordering::SeqCst);
    answer_with(200, r#"{"messages":[{"id":"wamid.OUT"}]}"#);
    guard
}

fn answer_with(status: u16, body: &str) {
    *NEXT.lock().expect("next") = (status, body.as_bytes().to_vec());
}

fn posts() -> Vec<Posted> {
    POSTS.lock().expect("posts").clone()
}

fn graph_messages() -> String {
    format!(
        "https://graph.facebook.com/{}/{DOOR_PHONE}/messages",
        whatsapp::GRAPH_VERSION
    )
}

fn text_at(id: &str, user: Option<&str>, from: Option<&str>, body: &str, stamp: &str) -> String {
    let mut parts = Vec::new();
    if let Some(from) = from {
        parts.push(format!("\"from\": \"{from}\""));
    }
    if let Some(user) = user {
        parts.push(format!("\"from_user_id\": \"{user}\""));
    }
    parts.push(format!("\"id\": \"{id}\""));
    parts.push(format!("\"timestamp\": \"{stamp}\""));
    parts.push("\"type\": \"text\"".to_string());
    parts.push(format!("\"text\": {{ \"body\": \"{body}\" }}"));
    format!("{{{}}}", parts.join(", "))
}

fn one_message(
    id: &str,
    user: Option<&str>,
    from: Option<&str>,
    body: &str,
    stamp: &str,
) -> String {
    envelope(
        DOOR_PHONE,
        &format!("[{}]", contact("Ada Lovelace", user, from)),
        &format!("[{}]", text_at(id, user, from, body, stamp)),
        "[]",
    )
}

async fn arrive(
    ready: &Ready,
    system: &Ctx,
    id: &str,
    user: Option<&str>,
    from: Option<&str>,
    body: &str,
    stamp: &str,
) -> Result<()> {
    let raw = one_message(id, user, from, body, stamp);
    let answer = deliver(ready, system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200, "{id}");
    Ok(())
}

fn recent_stamp() -> String {
    (Utc::now() - TimeDelta::minutes(1)).timestamp().to_string()
}

async fn reseal(ready: &Ready, token: &str) -> Result<()> {
    let shown = ready
        .call(&ready.owner, "crm.whatsapp", serde_json::json!({}))
        .await?;
    ready
        .call(
            &ready.owner,
            "crm.set_whatsapp",
            serde_json::json!({
                "open": true,
                "publicUrl": "https://acme.example",
                "phoneNumberId": DOOR_PHONE,
                "accessToken": token,
                "appSecret": "",
                "verifyToken": "",
                "version": shown["version"],
            }),
        )
        .await?;
    Ok(())
}

async fn only_lead(handle: &Handle) -> Result<String> {
    let rows = threads(handle).await?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    Ok(rows[0]["lead"].as_str().expect("a lead").to_string())
}

async fn deal_of(ready: &Ready, lead: &str) -> Result<String> {
    let card = ready
        .call(&ready.owner, "crm.lead", serde_json::json!({ "id": lead }))
        .await?;
    let card = if card["salesperson"].is_null() {
        ready
            .call(
                &ready.owner,
                "crm.update",
                serde_json::json!({
                    "id": lead,
                    "version": card["version"],
                    "salesperson": "seller@acme.com",
                }),
            )
            .await?
    } else {
        card
    };
    let won = ready
        .call(
            &ready.owner,
            "crm.win",
            serde_json::json!({ "id": lead, "version": card["version"] }),
        )
        .await?;
    ready
        .call(
            &ready.owner,
            "crm.make_partner",
            serde_json::json!({ "id": lead, "version": won["version"] }),
        )
        .await?;
    let found: Vec<String> = ready
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_deal
             WHERE lead = type::record('crm_lead', $lead) LIMIT 1",
        )
        .bind(("lead", lead.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found.into_iter().next().expect("the lead opened a deal"))
}

fn know_crm() {
    static ONCE: OnceLock<bool> = OnceLock::new();
    let won = ONCE.get_or_init(|| {
        xlarge_scripts::know(xlarge_scripts::Build {
            registry: crm_registry,
            now: xlarge_scripts::stopped_clock,
        })
    });
    assert!(
        *won,
        "the stage robot needs this build's registry, and the first caller wins"
    );
}

fn crm_registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_module_crm::actions::definitions())?;
    registry.about(xlarge_module_crm::actions::SUBJECTS)?;
    Ok(registry)
}

async fn send_chain(handle: &Handle) -> Result<String> {
    let found: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT input, result FROM audit WHERE action = 'crm.send_whatsapp'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(serde_json::to_string(&found).expect("text"))
}

/// A person who may write leads still cannot forge an inbound message.
#[tokio::test]
async fn a_person_holding_crm_write_cannot_call_receive_whatsapp() -> Result<()> {
    let (ready, _) = opened().await?;
    let refused = ready
        .call(
            &ready.seller,
            "crm.receive_whatsapp",
            serde_json::json!({
                "messages": [{
                    "metaId": "wamid.forged-by-the-seller",
                    "userId": USER,
                    "phone": FROM,
                    "kind": "text",
                    "body": BODY,
                    "arrived": "2026-06-08T12:00:00Z",
                }],
                "statuses": []
            }),
        )
        .await
        .expect_err("crm.write is not the inbound door");
    assert_eq!(code_of(&refused), "action.not_allowed");
    assert_eq!(refused.status, 403);
    assert_eq!(rows_of(&ready.handle, "message").await?, 0);
    assert_eq!(rows_of(&ready.handle, "lead").await?, 0);
    Ok(())
}

/// One reply is posted, Meta's id is kept, and the token is nowhere a
/// browser or a log can read. The lead's card and the deal that lead opened
/// show the thread; another deal does not.
#[tokio::test]
async fn a_reply_goes_and_keeps_its_id() -> Result<()> {
    let _gate = meta_gate().await;
    assert_eq!(whatsapp::GRAPH_VERSION, "v27.0");
    let (ready, system) = opened().await?;
    let token = format!("watoken{}", xlarge_platform::ids::new_id());
    reseal(&ready, &token).await?;
    let stamp = recent_stamp();
    arrive(
        &ready,
        &system,
        "wamid.IN.kept",
        Some(USER),
        Some(FROM),
        "hello there",
        &stamp,
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    let words = "kept-on-the-card";
    answer_with(200, r#"{"messages":[{"id":"wamid.KEPT1"}]}"#);
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);
    tracing::debug!("whatsapp.test_listening");
    let sent = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": words }),
        )
        .await?;
    assert_eq!(sent["metaId"], "wamid.KEPT1", "{sent}");
    assert_eq!(sent["lead"], lead, "{sent}");
    assert!(!sent.to_string().contains(&token), "{sent}");
    assert!(!sent.to_string().contains(words), "{sent}");
    let posted = posts();
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert_eq!(posted[0].url, graph_messages());
    assert_eq!(posted[0].authorization, format!("Bearer {token}"));
    let body: serde_json::Value = serde_json::from_str(&posted[0].body).expect("json");
    assert_eq!(body["messaging_product"], "whatsapp");
    assert_eq!(body["recipient_type"], "individual");
    assert_eq!(body["recipient"], USER);
    assert!(body.get("to").is_none(), "{body}");
    assert_eq!(body["type"], "text");
    assert_eq!(body["text"]["body"], words);
    assert_eq!(body["text"]["preview_url"], false);
    assert_eq!(rows_of(&ready.handle, "reply").await?, 1);

    let on_lead = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "lead": lead }),
        )
        .await?;
    let again = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "id": lead }),
        )
        .await?;
    assert_eq!(
        on_lead, again,
        "a follow read of an unchanged thread matches"
    );
    assert_eq!(on_lead["open"], true, "{on_lead}");
    assert!(on_lead["windowUntil"].is_string(), "{on_lead}");
    assert_eq!(
        on_lead["rows"].as_array().map(Vec::len),
        Some(2),
        "{on_lead}"
    );
    assert_eq!(on_lead["rows"][0]["direction"], "in");
    assert_eq!(on_lead["rows"][1]["direction"], "out");
    assert_eq!(on_lead["rows"][1]["metaId"], "wamid.KEPT1");
    assert_eq!(on_lead["rows"][1]["body"], words);
    assert!(on_lead["rows"][1]["state"].is_null(), "{on_lead}");
    assert_eq!(on_lead["follow"]["read"], "crm.whatsapp_thread");
    let record = on_lead["follow"]["record"].as_str().expect("a record");
    assert!(record.starts_with("crm_whatsapp_thread:"), "{record}");
    assert!(!on_lead.to_string().contains(&token), "{on_lead}");

    let followed = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "record": record, "id": lead }),
        )
        .await?;
    assert_eq!(followed["rows"], on_lead["rows"]);

    let deal = deal_of(&ready, &lead).await?;
    let on_deal = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "deal": deal }),
        )
        .await?;
    assert_eq!(on_deal["rows"], on_lead["rows"], "{on_deal}");
    let partner =
        xlarge_module_partners::published::new_customer(&ready.handle, "Other Co", None, None)
            .await?;
    let other = ready
        .call(
            &ready.owner,
            "crm.open_deal",
            serde_json::json!({ "title": "Not this lead", "partner": partner }),
        )
        .await?;
    let elsewhere = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "id": other["id"] }),
        )
        .await?;
    assert_eq!(elsewhere["rows"], serde_json::json!([]), "{elsewhere}");
    assert!(elsewhere.get("follow").is_none(), "{elsewhere}");

    let raw = envelope(
        DOOR_PHONE,
        "[]",
        "[]",
        r#"[{"id":"wamid.KEPT1","status":"delivered","timestamp":"1718039042"}]"#,
    );
    let answer = deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes()))).await?;
    assert_eq!(answer.status, 200);
    let after = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "id": lead }),
        )
        .await?;
    let outbound = after["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["direction"] == "out")
        .expect("the reply");
    assert_eq!(outbound["state"], "delivered", "{after}");
    assert_eq!(outbound["metaId"], "wamid.KEPT1");
    let once = ready
        .call(
            &ready.seller,
            "crm.whatsapp_thread",
            serde_json::json!({ "id": lead }),
        )
        .await?;
    assert_eq!(once, after);

    let chain = send_chain(&ready.handle).await?;
    assert!(chain.contains("[personal]"), "{chain}");
    assert!(!chain.contains(words), "{chain}");
    assert!(!chain.contains(&token), "{chain}");
    let logs = log.text();
    assert!(logs.contains("whatsapp.test_listening"), "{logs}");
    assert!(!logs.contains(&token), "{logs}");
    assert!(!logs.contains(words), "{logs}");
    Ok(())
}

/// The intent is stored before Meta is called. A reply row that was lost
/// after a 2xx is written again from that intent, and Meta is not posted a
/// second message.
#[tokio::test]
async fn a_reply_is_intended_before_meta_and_a_lost_store_is_not_sent_again() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    let stamp = recent_stamp();
    arrive(
        &ready,
        &system,
        "wamid.IN.intent",
        Some(USER),
        Some(FROM),
        "hello there",
        &stamp,
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    let words = "say-it-once";
    *PROBE.lock().expect("probe") = Some(ready.handle.clone());
    INTENT_AT_CALL.store(0, Ordering::SeqCst);
    answer_with(200, r#"{"messages":[{"id":"wamid.ONCE"}]}"#);
    let sent = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": words }),
        )
        .await?;
    assert_eq!(sent["metaId"], "wamid.ONCE", "{sent}");
    assert!(
        INTENT_AT_CALL.load(Ordering::SeqCst) >= 1,
        "the intent is stored before Meta is called"
    );
    assert_eq!(posts().len(), 1, "{:?}", posts());
    assert_eq!(rows_of(&ready.handle, "reply").await?, 1);

    ready
        .handle
        .conn()
        .query("DELETE crm_whatsapp_reply")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(rows_of(&ready.handle, "reply").await?, 0);
    let before = posts().len();
    answer_with(200, r#"{"messages":[{"id":"wamid.TWICE"}]}"#);
    let again = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": words }),
        )
        .await?;
    assert_eq!(again["metaId"], "wamid.ONCE", "{again}");
    assert_eq!(
        posts().len(),
        before,
        "a lost store is not a second message"
    );
    assert_eq!(rows_of(&ready.handle, "reply").await?, 1);
    *PROBE.lock().expect("probe") = None;
    Ok(())
}

/// A thread that knows Meta's user id is addressed with `recipient`. A
/// thread that knows only digits is addressed with `to`. Never both.
#[tokio::test]
async fn a_reply_goes_to_the_user_id_when_known_or_else_the_digits() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    let stamp = recent_stamp();
    arrive(
        &ready,
        &system,
        "wamid.IN.user",
        Some(USER),
        Some(FROM),
        "with a user id",
        &stamp,
    )
    .await?;
    let phone = "16315559999";
    arrive(
        &ready,
        &system,
        "wamid.IN.digits",
        None,
        Some(phone),
        "digits only",
        &stamp,
    )
    .await?;
    let rows = threads(&ready.handle).await?;
    let user_lead = rows
        .iter()
        .find(|row| row["user_id"] == USER)
        .expect("the user thread")["lead"]
        .as_str()
        .expect("lead")
        .to_string();
    let digit_lead = rows
        .iter()
        .find(|row| row["phone"] == phone)
        .expect("the digit thread")["lead"]
        .as_str()
        .expect("lead")
        .to_string();
    answer_with(200, r#"{"messages":[{"id":"wamid.TO.USER"}]}"#);
    ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": user_lead, "text": "to the user" }),
        )
        .await?;
    answer_with(200, r#"{"messages":[{"id":"wamid.TO.DIGITS"}]}"#);
    ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": digit_lead, "text": "to the digits" }),
        )
        .await?;
    let posted = posts();
    assert_eq!(posted.len(), 2, "{posted:?}");
    let first: serde_json::Value = serde_json::from_str(&posted[0].body).expect("json");
    let second: serde_json::Value = serde_json::from_str(&posted[1].body).expect("json");
    assert_eq!(first["recipient"], USER);
    assert!(first.get("to").is_none(), "{first}");
    assert_eq!(second["to"], phone);
    assert!(second.get("recipient").is_none(), "{second}");
    assert_eq!(posted[0].url, graph_messages());
    assert_eq!(posted[1].url, graph_messages());
    Ok(())
}

/// A to-do of the robot's that waits for somebody's yes is not a deal it acted
/// on, and the next night does not ask for it again.
#[tokio::test]
async fn a_robot_whose_write_waits_for_an_approval_has_not_acted() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    arrive(
        &ready,
        &system,
        "wamid.IN.waits",
        Some(USER),
        Some(FROM),
        "the to-do of this one waits",
        &recent_stamp(),
    )
    .await?;
    let deal = deal_of(&ready, &only_lead(&ready.handle).await?).await?;
    let conn = ready.handle.conn();
    conn.query(
        "UPDATE type::record('crm_deal', $deal).stage SET days = 0, robot = 'todo',
             version += 1;
         CREATE approval_policy SET subject = 'action:crm.robot_todo', from_amount = 0dec,
             steps = ['manager']",
    )
    .bind(("deal", deal.clone()))
    .await
    .and_then(|response| response.check())
    .map_err(AppError::from)?;
    know_crm();
    for night in ["the first", "the next"] {
        let ran = ready
            .call(&system, "crm.stage_robot", serde_json::json!({}))
            .await?;
        assert_eq!(ran["acted"], 0, "{night}");
        let mut found = conn
            .query("SELECT VALUE subject FROM approval_request")
            .await
            .map_err(AppError::from)?;
        let asked: Vec<String> = found.take(0).map_err(AppError::from)?;
        assert_eq!(asked, ["action:crm.robot_todo"], "{night}");
    }
    let after = ready
        .call(&ready.owner, "crm.deal", serde_json::json!({ "id": deal }))
        .await?;
    assert!(
        after["items"]
            .as_array()
            .is_none_or(|items| items.iter().all(|item| item["kind"] != "todo")),
        "{after}"
    );
    Ok(())
}

/// The night still writes its to-do, and nothing that night posts to Meta.
/// A job, the robot, a person without crm.write, and an agent are refused
/// the same send, and Meta is not called.
#[tokio::test]
async fn the_robots_night_is_quiet_and_a_job_is_refused() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    arrive(
        &ready,
        &system,
        "wamid.IN.night",
        Some(USER),
        Some(FROM),
        "still inside the window",
        &recent_stamp(),
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    let deal = deal_of(&ready, &lead).await?;
    let card = ready
        .call(&ready.owner, "crm.deal", serde_json::json!({ "id": deal }))
        .await?;
    let stages = ready
        .call(&ready.owner, "crm.stages", serde_json::json!({}))
        .await?;
    let stage = stages
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == card["stage"]))
        .expect("the deal's stage");
    ready
        .call(
            &ready.owner,
            "crm.set_stage_robot",
            serde_json::json!({
                "id": stage["id"],
                "version": stage["version"],
                "days": 0,
                "robot": "todo",
            }),
        )
        .await?;
    know_crm();
    let ran = ready
        .call(&system, "crm.stage_robot", serde_json::json!({}))
        .await?;
    if ran["acted"] != 1 {
        let runs: Vec<serde_json::Value> = ready
            .handle
            .conn()
            .query("SELECT answer, ended, log FROM script_run")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        panic!("the night did not act: {ran} {card} {runs:?}");
    }
    let after = ready
        .call(&ready.owner, "crm.deal", serde_json::json!({ "id": deal }))
        .await?;
    assert!(
        after["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["kind"] == "todo")),
        "{after}"
    );
    assert!(posts().is_empty(), "the night posted: {:?}", posts());

    let ask = serde_json::json!({ "id": lead, "text": "the night must not send" });
    let job = ready
        .call(&system, "crm.send_whatsapp", ask.clone())
        .await
        .expect_err("a job");
    assert_eq!(code_of(&job), "action.not_allowed");
    assert_eq!(job.status, 403);
    let grants: Vec<String> = ROBOT_GRANTS
        .iter()
        .map(|grant| (*grant).to_string())
        .collect();
    let robot = ready.owner.as_script(ROBOT_NAME, grants);
    let script = ready
        .call(&robot, "crm.send_whatsapp", ask.clone())
        .await
        .expect_err("the robot");
    assert_eq!(code_of(&script), "scripts.not_granted");
    assert_eq!(script.status, 403);
    identity::create_user(
        &ready.handle,
        NewUser {
            email: "reader@acme.com".into(),
            name: "Reader".into(),
            role: Role::Staff,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&ready.handle, "reader@acme.com", PASSWORD).await?;
    let staff = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    let person = ready
        .call(&staff, "crm.send_whatsapp", ask.clone())
        .await
        .expect_err("no crm.write");
    assert_eq!(code_of(&person), "action.not_allowed");
    assert_eq!(person.status, 403);
    let agent = ready.owner.as_an_agent();
    let held = ready
        .call(&agent, "crm.send_whatsapp", ask)
        .await
        .expect_err("an agent");
    assert_eq!(code_of(&held), "action.not_allowed");
    assert_eq!(held.status, 403);
    assert!(posts().is_empty(), "a refused send posted: {:?}", posts());
    assert_eq!(rows_of(&ready.handle, "reply").await?, 0);
    Ok(())
}

/// One second inside the 24 hours is sent, the exact hour is sent, and one
/// second past is refused with Meta uncalled. A customer who never wrote is
/// refused the same way. A new message from them opens the window again.
#[tokio::test]
async fn one_second_inside_and_outside_the_window() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    let made = ready
        .call(
            &ready.owner,
            "crm.create",
            serde_json::json!({ "title": "Never wrote" }),
        )
        .await?;
    let never = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": made["id"], "text": "hello" }),
        )
        .await
        .expect_err("the customer never wrote");
    assert_eq!(code_of(&never), "crm.whatsapp_window");
    assert!(posts().is_empty(), "{:?}", posts());

    let last: DateTime<Utc> = Utc.with_ymd_and_hms(2026, 11, 9, 12, 0, 0).unwrap();
    arrive(
        &ready,
        &system,
        "wamid.IN.window",
        Some(USER),
        Some(FROM),
        "the customer's message",
        &last.timestamp().to_string(),
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    let until = last + TimeDelta::hours(24);

    ready
        .db
        .set_clock(Clock::Fixed(until - TimeDelta::seconds(1)));
    answer_with(200, r#"{"messages":[{"id":"wamid.INSIDE"}]}"#);
    let inside = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "one second inside" }),
        )
        .await?;
    assert_eq!(inside["metaId"], "wamid.INSIDE", "{inside}");
    assert_eq!(posts().len(), 1);

    ready.db.set_clock(Clock::Fixed(until));
    answer_with(200, r#"{"messages":[{"id":"wamid.EDGE"}]}"#);
    let edge = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "on the hour" }),
        )
        .await?;
    assert_eq!(edge["metaId"], "wamid.EDGE", "{edge}");
    assert_eq!(posts().len(), 2);

    let outside = until + TimeDelta::seconds(1);
    ready.db.set_clock(Clock::Fixed(outside));
    let late = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "one second outside" }),
        )
        .await
        .expect_err("the window has closed");
    assert_eq!(code_of(&late), "crm.whatsapp_window");
    assert_eq!(posts().len(), 2, "Meta was called outside the window");

    arrive(
        &ready,
        &system,
        "wamid.IN.again",
        Some(USER),
        Some(FROM),
        "the customer wrote again",
        &outside.timestamp().to_string(),
    )
    .await?;
    answer_with(200, r#"{"messages":[{"id":"wamid.REOPEN"}]}"#);
    let reopened = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "the window is open" }),
        )
        .await?;
    assert_eq!(reopened["metaId"], "wamid.REOPEN", "{reopened}");
    assert_eq!(posts().len(), 3);
    Ok(())
}

/// Meta's numeric code is kept. Meta's sentence is not, in the answer or
/// in the log. Nothing is stored as a reply.
#[tokio::test]
async fn a_meta_error_keeps_its_code_and_not_its_text() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    let token = format!("watoken{}", xlarge_platform::ids::new_id());
    reseal(&ready, &token).await?;
    arrive(
        &ready,
        &system,
        "wamid.IN.refused",
        Some(USER),
        Some(FROM),
        "please reply",
        &recent_stamp(),
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    answer_with(
        400,
        r#"{"error":{"message":"SECRET customer text","code":131047}}"#,
    );
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);
    tracing::debug!("whatsapp.test_listening");
    let refused = ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "a plain reply" }),
        )
        .await
        .expect_err("Meta refused");
    assert_eq!(code_of(&refused), "crm.whatsapp_refused");
    assert_eq!(
        refused.params.get("meta").map(String::as_str),
        Some("131047")
    );
    let shown = refused.to_string();
    assert!(!shown.contains("SECRET customer text"), "{shown}");
    assert!(!shown.contains(&token), "{shown}");
    assert_eq!(posts().len(), 1, "Meta was asked, and only then refused");
    assert_eq!(rows_of(&ready.handle, "reply").await?, 0);
    let logs = log.text();
    assert!(logs.contains("whatsapp.test_listening"), "{logs}");
    assert!(!logs.contains("SECRET customer text"), "{logs}");
    assert!(!logs.contains(&token), "{logs}");
    Ok(())
}

fn sign_with(secret: &str, raw: &[u8]) -> String {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    format!(
        "sha256={}",
        hex::encode(aws_lc_rs::hmac::sign(&key, raw).as_ref())
    )
}

async fn receipt_row(handle: &Handle, reply: &str) -> Result<Option<(String, String)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT state, type::string(at) AS at FROM crm_whatsapp_receipt
             WHERE reply = $reply LIMIT 1",
        )
        .bind(("reply", reply.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| {
        (
            row["state"].as_str().unwrap_or_default().to_string(),
            row["at"].as_str().unwrap_or_default().to_string(),
        )
    }))
}

/// Every company's WhatsApp channel works through the inbound door: a second
/// company verifies and receives messages when the default company is off, and
/// when both are on each phone number id lands only in its own company.
#[tokio::test]
async fn inbound_routes_each_company_by_phone_number_id() -> Result<()> {
    let mut ready = ready().await?;
    ready.registry.about(xlarge_module_crm::actions::SUBJECTS)?;
    xlarge_module_crm::seed(&ready.handle).await?;

    let owner_user = ready.owner.principal().user.clone();
    let owner_session = ready
        .owner
        .principal()
        .session
        .clone()
        .expect("owner session");
    identity::add_company(
        &ready.handle,
        Some(&owner_session),
        &owner_user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;

    let files = Store::in_memory();
    for email in ["the-owner@acme.com", "south-owner@acme.com"] {
        identity::create_user(
            &ready.handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role: Role::Owner,
                password: Some(PASSWORD.into()),
            },
        )
        .await?;
    }
    let the_grant = identity::sign_in(&ready.handle, "the-owner@acme.com", PASSWORD).await?;
    let south_grant = identity::sign_in(&ready.handle, "south-owner@acme.com", PASSWORD).await?;
    identity::add_company_member(&ready.handle, "the", &the_grant.user.id).await?;
    identity::add_company_member(&ready.handle, "south", &south_grant.user.id).await?;
    let the_grant = identity::sign_in(&ready.handle, "the-owner@acme.com", PASSWORD).await?;
    let south_grant = identity::sign_in(&ready.handle, "south-owner@acme.com", PASSWORD).await?;
    let the_ctx = Ctx::open(&ready.db, &files, "acme", &the_grant.token).await?;
    let south_ctx = Ctx::open(&ready.db, &files, "acme", &south_grant.token).await?;
    xlarge_module_crm::pipeline::sow(south_ctx.handle()).await?;

    let south_phone = "222222222222222";
    let south_secret = "app-secret-for-south-company";
    let south_verify = "verify-token-for-south-company";
    ready
        .call(
            &south_ctx,
            "crm.set_whatsapp",
            serde_json::json!({
                "open": true,
                "publicUrl": "https://south.acme.example",
                "phoneNumberId": south_phone,
                "accessToken": "access-token-for-south-company",
                "appSecret": south_secret,
                "verifyToken": south_verify,
            }),
        )
        .await?;

    let system = Ctx::system(&ready.db, &files, "acme").await?;

    // Only the second company is open: verification and POST must work for it.
    let verified = xlarge_module_crm::inbound::verify(
        system.handle(),
        Some("subscribe"),
        Some(south_verify),
        Some("south-challenge"),
    )
    .await?;
    assert_eq!(verified.status, 200);
    assert!(verified.plain);
    assert_eq!(verified.body, "south-challenge");

    let south_raw = envelope(
        south_phone,
        &format!(
            "[{}]",
            contact("South Caller", Some("US.south1"), Some("905551000001"))
        ),
        &format!(
            "[{}]",
            text_message(
                "wamid.south.1",
                Some("US.south1"),
                Some("905551000001"),
                "Hello South"
            )
        ),
        "[]",
    );
    let answer = deliver(
        &ready,
        &system,
        &south_raw,
        Some(&sign_with(south_secret, south_raw.as_bytes())),
    )
    .await?;
    assert_eq!(answer.status, 200);

    let the_leads = ready
        .call(&the_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    let south_leads = ready
        .call(&south_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    assert_eq!(
        the_leads["rows"].as_array().map(Vec::len),
        Some(0),
        "default company must not see south's lead: {the_leads}"
    );
    assert_eq!(
        south_leads["rows"].as_array().map(Vec::len),
        Some(1),
        "south must receive its own lead: {south_leads}"
    );

    // Turn the default company on with its own phone number id and secrets.
    let the_phone = "111111111111111";
    let the_secret = "app-secret-for-the-company";
    let the_verify = "verify-token-for-the-company";
    ready
        .call(
            &the_ctx,
            "crm.set_whatsapp",
            serde_json::json!({
                "open": true,
                "publicUrl": "https://the.acme.example",
                "phoneNumberId": the_phone,
                "accessToken": "access-token-for-the-company",
                "appSecret": the_secret,
                "verifyToken": the_verify,
            }),
        )
        .await?;

    // Both verify tokens work; a wrong token is refused.
    for (token, challenge) in [(the_verify, "ch-the"), (south_verify, "ch-south")] {
        let ok = xlarge_module_crm::inbound::verify(
            system.handle(),
            Some("subscribe"),
            Some(token),
            Some(challenge),
        )
        .await?;
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, challenge);
    }
    let bad = xlarge_module_crm::inbound::verify(
        system.handle(),
        Some("subscribe"),
        Some("wrong-token"),
        Some("ch-bad"),
    )
    .await?;
    assert_eq!(bad.status, 403);

    // A message for `the` lands in `the`; a message for `south` signed with
    // `the`'s secret is NOT written to `south`.
    let the_raw = envelope(
        the_phone,
        &format!(
            "[{}]",
            contact("The Caller", Some("US.the1"), Some("905552000001"))
        ),
        &format!(
            "[{}]",
            text_message(
                "wamid.the.1",
                Some("US.the1"),
                Some("905552000001"),
                "Hello The"
            )
        ),
        "[]",
    );
    let answer = deliver(
        &ready,
        &system,
        &the_raw,
        Some(&sign_with(the_secret, the_raw.as_bytes())),
    )
    .await?;
    assert_eq!(answer.status, 200);

    let forged_south = envelope(
        south_phone,
        &format!(
            "[{}]",
            contact("Spoofed", Some("US.spoof"), Some("905559999999"))
        ),
        &format!(
            "[{}]",
            text_message(
                "wamid.spoof.1",
                Some("US.spoof"),
                Some("905559999999"),
                "Signed with wrong company secret"
            )
        ),
        "[]",
    );
    let answer = deliver(
        &ready,
        &system,
        &forged_south,
        Some(&sign_with(the_secret, forged_south.as_bytes())),
    )
    .await?;
    assert_eq!(answer.status, 200);

    let the_leads = ready
        .call(&the_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    let south_leads = ready
        .call(&south_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    assert_eq!(the_leads["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(south_leads["rows"].as_array().map(Vec::len), Some(1));

    // When both companies share the same Meta App Secret, the phone number id
    // still routes each message and status strictly to its own company.
    let shared_secret = "shared-meta-app-secret";
    for (ctx, phone, url) in [
        (&the_ctx, the_phone, "https://the.acme.example"),
        (&south_ctx, south_phone, "https://south.acme.example"),
    ] {
        let shown = ready
            .call(ctx, "crm.whatsapp", serde_json::json!({}))
            .await?;
        ready
            .call(
                ctx,
                "crm.set_whatsapp",
                serde_json::json!({
                    "open": true,
                    "publicUrl": url,
                    "phoneNumberId": phone,
                    "appSecret": shared_secret,
                    "version": shown["version"],
                }),
            )
            .await?;
    }

    let shared_south = envelope(
        south_phone,
        &format!(
            "[{}]",
            contact("South Second", Some("US.south2"), Some("905551000002"))
        ),
        &format!(
            "[{}]",
            text_message(
                "wamid.south.2",
                Some("US.south2"),
                Some("905551000002"),
                "Second for South"
            )
        ),
        r#"[{"id":"wamid.south.OUT","status":"delivered","timestamp":"1718039042"}]"#,
    );
    let answer = deliver(
        &ready,
        &system,
        &shared_south,
        Some(&sign_with(shared_secret, shared_south.as_bytes())),
    )
    .await?;
    assert_eq!(answer.status, 200);

    let the_leads = ready
        .call(&the_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    let south_leads = ready
        .call(&south_ctx, "crm.leads", serde_json::json!({ "limit": 50 }))
        .await?;
    assert_eq!(the_leads["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(south_leads["rows"].as_array().map(Vec::len), Some(2));

    let receipt_company: Vec<String> = ready
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(company_ref) FROM crm_whatsapp_receipt
             WHERE reply = 'wamid.south.OUT'",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(receipt_company, vec!["south".to_string()]);
    Ok(())
}

/// An older or backward status never replaces a newer one: `read` is never
/// overwritten by a late `delivered`, `sent`, or `failed`, and an earlier
/// event timestamp never replaces a later one.
#[tokio::test]
async fn an_older_status_never_replaces_a_newer_one() -> Result<()> {
    let _gate = meta_gate().await;
    let (ready, system) = opened().await?;
    let stamp = recent_stamp();
    arrive(
        &ready,
        &system,
        "wamid.IN.order",
        Some(USER),
        Some(FROM),
        "status ordering",
        &stamp,
    )
    .await?;
    let lead = only_lead(&ready.handle).await?;
    answer_with(200, r#"{"messages":[{"id":"wamid.OUT.1"}]}"#);
    ready
        .call(
            &ready.seller,
            "crm.send_whatsapp",
            serde_json::json!({ "id": lead, "text": "reply one" }),
        )
        .await?;

    let send_status = |reply: &str, status: &str, ts: &str| {
        envelope(
            DOOR_PHONE,
            "[]",
            "[]",
            &format!(r#"[{{"id":"{reply}","status":"{status}","timestamp":"{ts}"}}]"#),
        )
    };

    // 1. `read` arrives first.
    let raw = send_status("wamid.OUT.1", "read", "1718039200");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    let (state, at_after_read) = receipt_row(&ready.handle, "wamid.OUT.1")
        .await?
        .expect("receipt stored");
    assert_eq!(state, "read");

    let version_before: Vec<i64> = ready
        .handle
        .conn()
        .query("SELECT VALUE version FROM crm_whatsapp_thread ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;

    // 2. Late `delivered` with earlier, equal, and later timestamps never replaces `read`.
    for (status, ts) in [
        ("delivered", "1718039100"),
        ("delivered", "1718039200"),
        ("delivered", "1718039300"),
        ("sent", "1718039050"),
        ("sent", "1718039400"),
        ("failed", "1718039150"),
        ("failed", "1718039400"),
        ("read", "1718039100"),
        ("read", "1718039200"),
    ] {
        let raw = send_status("wamid.OUT.1", status, ts);
        assert_eq!(
            deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
                .await?
                .status,
            200,
            "{status} at {ts}"
        );
        let (kept_state, kept_at) = receipt_row(&ready.handle, "wamid.OUT.1")
            .await?
            .expect("receipt still there");
        assert_eq!(kept_state, "read", "{status} at {ts} overwrote read");
        assert_eq!(kept_at, at_after_read, "{status} at {ts} changed timestamp");
    }

    let version_after: Vec<i64> = ready
        .handle
        .conn()
        .query("SELECT VALUE version FROM crm_whatsapp_thread ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        version_after, version_before,
        "ignored statuses must not bump the thread version"
    );

    // 3. Normal forward progression (including same-second advance) works, and
    // an older timestamp never replaces a newer one.
    let raw = send_status("wamid.OUT.2", "sent", "1718039000");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    assert_eq!(
        receipt_row(&ready.handle, "wamid.OUT.2")
            .await?
            .map(|(s, _)| s),
        Some("sent".to_string())
    );

    let raw = send_status("wamid.OUT.2", "delivered", "1718039000");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    let (state, delivered_at) = receipt_row(&ready.handle, "wamid.OUT.2")
        .await?
        .expect("delivered");
    assert_eq!(state, "delivered");

    // Older event time than `delivered` must not replace it.
    let raw = send_status("wamid.OUT.2", "read", "1718038900");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    let (state, kept_at) = receipt_row(&ready.handle, "wamid.OUT.2")
        .await?
        .expect("still delivered");
    assert_eq!(state, "delivered");
    assert_eq!(kept_at, delivered_at);

    // Newer `read` advances from `delivered` to `read`.
    let raw = send_status("wamid.OUT.2", "read", "1718039010");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    assert_eq!(
        receipt_row(&ready.handle, "wamid.OUT.2")
            .await?
            .map(|(s, _)| s),
        Some("read".to_string())
    );

    // 4. `sent` -> `failed` advances, and a late `sent` never replaces `failed`.
    let raw = send_status("wamid.OUT.3", "sent", "1718039000");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    let raw = send_status("wamid.OUT.3", "failed", "1718039005");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    assert_eq!(
        receipt_row(&ready.handle, "wamid.OUT.3")
            .await?
            .map(|(s, _)| s),
        Some("failed".to_string())
    );
    let raw = send_status("wamid.OUT.3", "sent", "1718039000");
    assert_eq!(
        deliver(&ready, &system, &raw, Some(&sign(raw.as_bytes())))
            .await?
            .status,
        200
    );
    assert_eq!(
        receipt_row(&ready.handle, "wamid.OUT.3")
            .await?
            .map(|(s, _)| s),
        Some("failed".to_string())
    );
    Ok(())
}
