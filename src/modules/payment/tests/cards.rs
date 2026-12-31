//! Stored cards (spec 192, group F): the number goes to the provider once and
//! only its token is written; a charge names the token in whole minor units; a
//! delete forgets the card here and at the provider.

use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, Mutex};

use xlarge_module_payment::cards::{self, CardIn, Charge, Charged, Token};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct Fake;

static FAKE: Fake = Fake;

/// Descriptions this fake was asked to charge, so a second click is visible.
static CHARGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl cards::Cards for Fake {
    fn store<'a>(
        &'a self,
        card: &'a CardIn,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + 'a>> {
        Box::pin(async move {
            assert!(matches!(card.provider.as_str(), "iyzico" | "stripe"));
            Ok(Token {
                token: "token-1".into(),
                brand: "VISA".into(),
                last_four: "1111".into(),
            })
        })
    }

    fn charge<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        charge: &'a Charge,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Charged>> + Send + 'a>> {
        Box::pin(async move {
            if provider == "stripe" {
                let mut calls = REPLAYS.lock().expect("charge history");
                let count = calls
                    .iter()
                    .filter(|c| c.description == charge.description)
                    .count();
                calls.push(charge.clone());
                if charge.description.starts_with("after") {
                    DEBITS
                        .lock()
                        .expect("charge history")
                        .insert(charge.idempotency_key.clone().expect("provider key"));
                }
                if count == 0 || (count == 1 && charge.description.starts_with("before")) {
                    return Err(AppError::new("egress.unreachable"));
                }
                if charge.description.starts_with("refused") {
                    return Err(AppError::new("payment.card_declined"));
                }
                if let Some(status) = charge.description.strip_prefix("status-") {
                    return Err(AppError::new("payment.card_refused").with("status", status));
                }
                if charge.description == "absent" {
                    return Ok(Charged {
                        reference: "".into(),
                        state: "not_found".into(),
                        amount_kurus: charge.amount_kurus,
                    });
                }
                if charge.description == "unknown" {
                    return Ok(Charged {
                        reference: "pending".into(),
                        state: "unknown".into(),
                        amount_kurus: charge.amount_kurus,
                    });
                }
                // The provider remembers a debit under the request key.
                DEBITS
                    .lock()
                    .expect("charge history")
                    .insert(charge.idempotency_key.clone().expect("provider key"));
                return Ok(Charged {
                    reference: "stripe-1".into(),
                    state: "succeeded".into(),
                    amount_kurus: charge.amount_kurus,
                });
            }
            assert_eq!(provider, "iyzico");
            assert_eq!(token, "token-1");
            assert_eq!(charge.amount_kurus, 12345);
            CHARGED
                .lock()
                .expect("charges")
                .push(charge.description.clone());
            // What a charge that names no currency is sent in.
            if charge.description.starts_with("in-") {
                assert_eq!(
                    charge.description,
                    format!("in-{}-{}", charge.currency, charge.places)
                );
            }
            // Sent, and no answer in time: the money may have been taken.
            if charge.description.starts_with("timeout-") {
                assert!(
                    charge
                        .idempotency_key
                        .as_deref()
                        .is_some_and(|once| once.starts_with("xlarge-card-charge-")),
                    "the provider is sent the claim's key"
                );
                return Err(AppError::new("egress.unreachable").on_field("url"));
            }
            // The provider answered: the card was declined, nothing taken.
            if charge.description.starts_with("declined-") {
                return Err(AppError::new("payment.card_declined").with("provider", "iyzico"));
            }
            Ok(Charged {
                reference: "pay-1".into(),
                state: "success".into(),
                amount_kurus: charge.amount_kurus,
            })
        })
    }

    fn forget<'a>(
        &'a self,
        _provider: &'a str,
        token: &'a str,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(token, "token-1");
            Ok(())
        })
    }
}

static WIRED: LazyLock<()> = LazyLock::new(|| cards::wire(&FAKE));

/// Every charge of this process goes to the fake provider.
pub(crate) fn wired() {
    LazyLock::force(&WIRED);
}

async fn ready() -> Result<(Handle, Ctx)> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<(Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-16T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_payment::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let store = Store::in_memory();
    let ctx = Ctx::open(&db, &store, "acme", &grant.token).await?;
    Ok((handle, ctx))
}

fn card() -> CardIn {
    CardIn {
        provider: "iyzico".into(),
        card_number: "4111 1111 1111 1111".into(),
        holder: "Ada Lens".into(),
        expire_month: "12".into(),
        expire_year: "2030".into(),
        cvc: "123".into(),
        label: Some("Company card".into()),
    }
}

#[tokio::test]
async fn the_number_is_not_kept_and_the_token_is() -> Result<()> {
    LazyLock::force(&WIRED);
    let (handle, ctx) = ready().await?;
    let stored = cards::store(&ctx, card()).await?;
    assert_eq!(stored.card_token, "token-1");
    assert_eq!(stored.last_four, "1111");
    assert_eq!(stored.brand, "VISA");
    // Nothing stored in the row holds the card number, as a field of its own
    // or inside another field.
    let mut rows = handle
        .conn()
        .query("SELECT provider, card_token, brand, last_four, label, version FROM stored_card")
        .await
        .map_err(AppError::from)?;
    let kept: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    assert_eq!(kept.len(), 1, "one stored card row: {kept:?}");
    let mut stored_fields = Vec::new();
    for row in &kept {
        fields_outside_ids_and_times(row, "stored_card", &mut stored_fields);
    }
    for (field, value) in &stored_fields {
        assert!(
            !value.contains("4111"),
            "{field} holds the card number: {value}"
        );
    }
    // The list is what `payment.read` is shown. Nothing shown holds the card
    // number, and the provider token pays without being shown.
    let listed = cards::listed(&handle).await?;
    assert_eq!(listed.len(), 1, "the stored card is listed");
    let listed_json = serde_json::to_value(&listed).map_err(|_| AppError::internal("test"))?;
    let mut listed_fields = Vec::new();
    fields_outside_ids_and_times(&listed_json, "listed", &mut listed_fields);
    for (field, value) in &listed_fields {
        assert!(
            !value.contains("4111"),
            "{field} shows the card number: {value}"
        );
    }
    let raw = serde_json::to_string(&listed_json).map_err(|_| AppError::internal("test"))?;
    assert!(!raw.contains("token-1"), "{raw}");
    assert!(!raw.contains("cardToken"), "{raw}");
    Ok(())
}

/// Every string and whole number a value holds, except an id or a timestamp:
/// the ULID of a row and its fractional seconds are not card fields and may
/// hold any digits, including those of the number the person typed.
fn fields_outside_ids_and_times(
    value: &serde_json::Value,
    at: &str,
    out: &mut Vec<(String, String)>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                if key == "id" || key == "createdAt" || key == "created_at" {
                    continue;
                }
                let path = if at.is_empty() {
                    key.clone()
                } else {
                    format!("{at}.{key}")
                };
                fields_outside_ids_and_times(child, &path, out);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                fields_outside_ids_and_times(child, &format!("{at}[{index}]"), out);
            }
        }
        serde_json::Value::String(text) => out.push((at.to_string(), text.clone())),
        serde_json::Value::Number(number) => out.push((at.to_string(), number.to_string())),
        serde_json::Value::Bool(flag) => out.push((at.to_string(), flag.to_string())),
        serde_json::Value::Null => {}
    }
}

/// A log of what the person typed would be the number and the CVC. `Debug`
/// on `CardIn` prints both. The same rule as `Save` and `NoticeIn`.
#[test]
fn the_typed_card_is_not_debug() {
    let source = include_str!("../src/cards.rs");
    let at = source.find("pub struct CardIn").expect("CardIn");
    let head = &source[..at];
    let derive = head.rfind("derive(").expect("the derive above CardIn");
    let line_end = head[derive..].find('\n').unwrap_or(0);
    let line = &head[derive..derive + line_end];
    assert!(
        !line.contains("Debug"),
        "CardIn must not derive Debug: {line}"
    );
}

async fn card_controls(ctx: &Ctx, saved: Option<&str>) -> Result<()> {
    use serde_json::json;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/cards.toml"))
        .expect("cards screen");
    let props = |id: &str| {
        json!(
            screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("control")
                .properties
        )
    };
    let read = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("card read");
    let data = json!({"cards":(read.handler)(ctx.clone(),json!({})).await?});
    let visible = |id: &str| {
        data.pointer(props(id)["when"].as_str().expect("visibility"))
            .and_then(|v| v.as_bool())
    };
    assert_eq!(visible("store"), Some(true));
    assert_eq!(
        data.pointer(props("provider")["options_at"].as_str().expect("providers")),
        Some(&json!(["iyzico", "stripe"]))
    );
    for (action, box_id, field) in [("charge", "card", "card"), ("delete", "delete_card", "id")] {
        assert_eq!(visible(action), Some(saved.is_some()));
        let picker = props(box_id);
        assert_eq!(picker["input"], "choice");
        assert_eq!(picker["field"], field);
        let choices = data
            .pointer(picker["options_at"].as_str().expect("choices"))
            .and_then(|value| value.as_array())
            .expect("cards");
        assert_eq!(choices.len(), usize::from(saved.is_some()));
        if let Some(id) = saved {
            let row = &choices[0];
            assert_eq!(row[picker["value"].as_str().expect("value")], id);
            let label = row[picker["show"].as_str().expect("display")]
                .as_str()
                .expect("card label");
            assert!(label.contains("Company card") && label.contains("1111"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_charge_names_the_token_and_deleting_forgets_the_card() -> Result<()> {
    LazyLock::force(&WIRED);
    let (handle, ctx) = ready().await?;
    card_controls(&ctx, None).await?;
    let stored = cards::store(&ctx, card()).await?;
    card_controls(&ctx, Some(&stored.id)).await?;
    let charged = cards::charge(
        &ctx,
        cards::Charging {
            card: stored.id.clone(),
            amount_kurus: 12345,
            currency: None,
            description: None,
            idempotency_key: None,
        },
    )
    .await?;
    assert_eq!(charged.amount_kurus, 12345);
    assert_eq!(charged.reference, "pay-1");
    cards::delete(&ctx, &stored.id).await?;
    card_controls(&ctx, None).await?;
    assert!(cards::listed(&handle).await?.is_empty());
    Ok(())
}

/// The same idempotency key is one charge. A second click does not ask the
/// provider again and does not write a second row.
#[tokio::test]
async fn a_second_click_with_the_same_key_does_not_charge_again() -> Result<()> {
    LazyLock::force(&WIRED);
    let (handle, ctx) = ready().await?;
    let stored = cards::store(&ctx, card()).await?;
    let mark = format!("idem-{}", xlarge_platform::ids::new_id());
    let asking = cards::Charging {
        card: stored.id.clone(),
        amount_kurus: 12345,
        currency: None,
        description: Some(mark.clone()),
        idempotency_key: Some("charge-once".into()),
    };
    let first = cards::charge(&ctx, asking.clone()).await?;
    let second = cards::charge(&ctx, asking).await?;
    assert_eq!(first.reference, second.reference);
    assert_eq!(first.amount_kurus, second.amount_kurus);
    let times = CHARGED
        .lock()
        .expect("charges")
        .iter()
        .filter(|description| *description == &mark)
        .count();
    assert_eq!(times, 1, "the provider was asked more than once");
    let mut rows = handle
        .conn()
        .query("SELECT * FROM card_charge WHERE idempotency_key = $key")
        .bind(("key", "charge-once"))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let found: Vec<serde_json::Value> = rows
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(found.len(), 1, "{found:?}");
    Ok(())
}

fn times(mark: &str) -> usize {
    CHARGED
        .lock()
        .expect("charges")
        .iter()
        .filter(|description| *description == mark)
        .count()
}

/// The provider did not answer in time, so it may have taken the money. The
/// claim stays until it has answered: the same key again, at once or later,
/// does not ask the provider a second time.
#[tokio::test]
async fn a_charge_that_timed_out_is_not_taken_again_with_the_same_key() -> Result<()> {
    LazyLock::force(&WIRED);
    let (_handle, ctx) = ready().await?;
    let stored = cards::store(&ctx, card()).await?;
    let mark = format!("timeout-{}", xlarge_platform::ids::new_id());
    let asking = cards::Charging {
        card: stored.id.clone(),
        amount_kurus: 12345,
        currency: None,
        description: Some(mark.clone()),
        idempotency_key: Some(format!("key-{mark}")),
    };
    let (left, right) = tokio::join!(
        cards::charge(&ctx, asking.clone()),
        cards::charge(&ctx, asking.clone()),
    );
    let codes = [
        left.expect_err("no answer").code,
        right.expect_err("no answer").code,
    ];
    assert!(
        codes.contains(&"egress.unreachable".to_string()),
        "{codes:?}"
    );
    let again = cards::charge(&ctx, asking)
        .await
        .expect_err("still no answer");
    assert_eq!(again.code, "payment.charge_in_flight");
    assert_eq!(times(&mark), 1, "the provider was asked more than once");
    Ok(())
}

/// A card the provider declined took nothing, so the same key may try again.
#[tokio::test]
async fn a_declined_charge_may_be_tried_again_with_the_same_key() -> Result<()> {
    LazyLock::force(&WIRED);
    let (_handle, ctx) = ready().await?;
    let stored = cards::store(&ctx, card()).await?;
    let mark = format!("declined-{}", xlarge_platform::ids::new_id());
    let asking = cards::Charging {
        card: stored.id.clone(),
        amount_kurus: 12345,
        currency: None,
        description: Some(mark.clone()),
        idempotency_key: Some(format!("key-{mark}")),
    };
    for _ in 0..2 {
        let declined = cards::charge(&ctx, asking.clone())
            .await
            .expect_err("declined");
        assert_eq!(declined.code, "payment.card_declined");
    }
    assert_eq!(times(&mark), 2);
    Ok(())
}

/// The door stores the action's input on the chain. The card number, the CVC
/// and the provider token are not that record, and they are not the answer.
#[tokio::test]
async fn storing_a_card_does_not_write_the_number_or_the_cvc_on_the_chain() -> Result<()> {
    LazyLock::force(&WIRED);
    let (handle, ctx) = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;
    let number = "4242424242424242";
    let cvc = "918273";
    let answer = registry
        .call(
            &ctx,
            "payment.store_card",
            serde_json::json!({
                "provider": "iyzico",
                "cardNumber": number,
                "holder": "Ada Lens",
                "expireMonth": "12",
                "expireYear": "2030",
                "cvc": cvc,
            }),
        )
        .await?;
    let shown = answer.to_string();
    assert!(!shown.contains(number), "{shown}");
    assert!(!shown.contains(cvc), "{shown}");
    assert!(!shown.contains("token-1"), "{shown}");
    let mut rows = handle
        .conn()
        .query("SELECT * FROM audit")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let found: Vec<serde_json::Value> = rows
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(!found.is_empty(), "the chain has the write");
    let chain = serde_json::to_string(&found).expect("text");
    assert!(!chain.contains(number), "{chain}");
    assert!(!chain.contains(cvc), "{chain}");
    assert!(!chain.contains("token-1"), "{chain}");
    assert!(chain.contains("[redacted]"), "{chain}");
    Ok(())
}

/// A charge that names no currency is in the workspace's own, at the places
/// that currency has: 12345 is so many yen, never so many kurus.
#[tokio::test]
async fn a_charge_without_a_currency_is_in_the_workspace_s_own() -> Result<()> {
    LazyLock::force(&WIRED);
    for (currency, places) in [("JPY", 0), ("KWD", 3), ("TRY", 2)] {
        let (_handle, ctx) = ready_in(currency).await?;
        let stored = cards::store(&ctx, card()).await?;
        let charged = cards::charge(
            &ctx,
            cards::Charging {
                card: stored.id,
                amount_kurus: 12345,
                currency: None,
                description: Some(format!("in-{currency}-{places}")),
                idempotency_key: None,
            },
        )
        .await?;
        assert_eq!(charged.amount_kurus, 12345, "{currency}");
    }
    Ok(())
}

async fn terminal_controls(ctx: &Ctx, currency: &str, connected: bool) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/cards.toml"))
        .expect("cards screen");
    let read = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("card read");
    let data =
        serde_json::json!({"cards":(read.handler)(ctx.clone(),serde_json::json!({})).await?});
    for name in ["terminal_start", "terminal_read", "terminal_reverse"] {
        let form = screen
            .components
            .iter()
            .find(|c| c.id == name)
            .expect("terminal form");
        let path = form
            .properties
            .get("when")
            .and_then(|v| v.as_str())
            .expect("visibility");
        assert_eq!(
            data.pointer(path).and_then(|v| v.as_bool()),
            Some(connected && (name != "terminal_start" || currency == "TRY"))
        );
    }
    Ok(())
}

/// The terminal's adapter asks for lira. A till in another currency is
/// refused by name; one in lira goes on to the missing key.
#[tokio::test]
async fn the_terminal_is_asked_for_lira_alone() -> Result<()> {
    for (currency, code) in [
        ("JPY", "payment.provider_currency"),
        ("KWD", "payment.provider_currency"),
        ("TRY", "payment.terminal_no_key"),
    ] {
        let (_handle, ctx) = ready_in(currency).await?;
        terminal_controls(&ctx, currency, false).await?;
        let asked = xlarge_module_payment::terminal::Starting {
            amount_kurus: 1234,
            reference: "POS-1".into(),
        };
        let why = xlarge_module_payment::terminal::start(&ctx, asked)
            .await
            .expect_err("no payment is started");
        assert_eq!(why.code, code, "{currency}");
    }
    // A connected port is enough to inspect the forms. No request is made.
    use xlarge_module_payment::terminal::{self, CardTerminal};
    static CONNECTED: LazyLock<CardTerminal> = LazyLock::new(CardTerminal::new);
    terminal::wire(&*CONNECTED);
    for currency in ["JPY", "TRY"] {
        let (_handle, ctx) = ready_in(currency).await?;
        terminal_controls(&ctx, currency, true).await?;
    }
    Ok(())
}

static REPLAYS: Mutex<Vec<Charge>> = Mutex::new(Vec::new());
static DEBITS: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Default::default);

#[tokio::test]
async fn lost_card_answers_before_and_after_the_debit_use_one_key() -> Result<()> {
    wired();
    let (handle, ctx) = ready().await?;
    let stored = cards::store(
        &ctx,
        CardIn {
            provider: "stripe".into(),
            ..card()
        },
    )
    .await?;
    for when in ["after", "before", "refused"] {
        let request = cards::Charging {
            card: stored.id.clone(),
            amount_kurus: 12345,
            currency: None,
            description: Some(when.into()),
            idempotency_key: Some(format!("key-{when}")),
        };
        assert_eq!(
            cards::charge(&ctx, request.clone())
                .await
                .expect_err("answer lost")
                .code,
            "egress.unreachable"
        );
        for expected in 2..=if when == "before" { 3 } else { 2 } {
            xlarge_module_payment::engine::paytr_ask(&ctx).await?;
            let calls = REPLAYS.lock().expect("charge history");
            let calls = calls
                .iter()
                .filter(|c| c.description == when)
                .collect::<Vec<_>>();
            assert_eq!(calls.len(), expected);
            assert!(calls.iter().all(|c| **c == *calls[0]));
        }
        xlarge_module_payment::engine::paytr_ask(&ctx).await?;
        let states: Vec<String> = handle
            .conn()
            .query("SELECT VALUE state FROM card_charge WHERE idempotency_key=$key")
            .bind(("key", request.idempotency_key.clone().expect("charge key")))
            .await?
            .take(0)?;
        assert_eq!(
            states,
            [if when == "refused" {
                "failed"
            } else {
                "succeeded"
            }]
        );
        assert_eq!(
            REPLAYS
                .lock()
                .expect("charge history")
                .iter()
                .filter(|c| c.description == when)
                .count(),
            if when == "before" { 3 } else { 2 }
        );
    }
    let stopped = cards::Charging {
        card: stored.id,
        amount_kurus: 12345,
        currency: None,
        description: Some("stopped".into()),
        idempotency_key: None,
    };
    assert!(
        xlarge_platform::db::stopped_after(
            |body| body.contains("CREATE type::record('card_charge'"),
            cards::charge(&ctx, stopped)
        )
        .await
        .is_none()
    );
    for _ in 0..3 {
        xlarge_module_payment::engine::paytr_ask(&ctx).await?;
    }
    assert_eq!(
        REPLAYS
            .lock()
            .expect("charge history")
            .iter()
            .filter(|c| c.description == "stopped")
            .count(),
        2
    );
    assert_eq!(DEBITS.lock().expect("charge history").len(), 3);
    Ok(())
}

#[tokio::test]
async fn only_a_charge_answer_can_end_recovery() -> Result<()> {
    wired();
    let (handle, ctx) = ready().await?;
    let stored = cards::store(
        &ctx,
        CardIn {
            provider: "stripe".into(),
            ..card()
        },
    )
    .await?;
    for description in [
        "status-401",
        "status-403",
        "status-429",
        "status-500",
        "unknown",
    ] {
        let request = cards::Charging {
            card: stored.id.clone(),
            amount_kurus: 12345,
            currency: None,
            description: Some(description.into()),
            idempotency_key: Some(description.into()),
        };
        assert_eq!(
            cards::charge(&ctx, request).await.unwrap_err().code,
            "egress.unreachable"
        );
    }
    xlarge_module_payment::engine::paytr_ask(&ctx).await?;
    let states: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM card_charge")
        .await?
        .take(0)?;
    assert_eq!(states, ["held"; 5]);
    let absent = cards::Charging {
        card: stored.id,
        amount_kurus: 12345,
        currency: None,
        description: Some("absent".into()),
        idempotency_key: Some("absent".into()),
    };
    assert_eq!(
        cards::charge(&ctx, absent.clone()).await.unwrap_err().code,
        "egress.unreachable"
    );
    xlarge_module_payment::engine::paytr_ask(&ctx).await?;
    assert_eq!(cards::charge(&ctx, absent).await?.state, "failed");
    Ok(())
}

#[tokio::test]
async fn an_expired_charge_is_never_submitted_as_a_new_payment() -> Result<()> {
    wired();
    let (handle, ctx) = ready().await?;
    let stored = cards::store(
        &ctx,
        CardIn {
            provider: "stripe".into(),
            ..card()
        },
    )
    .await?;
    handle
        .guarded(
            "CREATE card_charge:older SET card = type::record('stored_card', $card),
             provider = 'stripe', amount_kurus = 12345, currency = 'TRY',
             reference = '2:old', state = 'held', idempotency_key = 'old',
             created_at = <datetime>$day, created_by = type::record('app_user', $by)",
        )
        .bind("day", ctx.now() - chrono::Duration::hours(24))
        .bind("card", stored.id)
        .bind("by", &ctx.principal().user)
        .run()
        .await?;
    handle
        .guarded(
            "CREATE card_charge:other SET card = stored_card:gone, provider = 'iyzico',
             amount_kurus = 12345, currency = 'TRY', reference = '2:old', state = 'held',
             created_at = <datetime>$day, created_by = type::record('app_user', $by)",
        )
        .bind("day", ctx.now() - chrono::Duration::hours(24))
        .bind("by", &ctx.principal().user)
        .run()
        .await?;
    xlarge_module_payment::engine::paytr_ask(&ctx).await?;
    let states: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM card_charge")
        .await?
        .take(0)?;
    assert_eq!(states, ["review"; 2]);
    let listed = xlarge_module_payment::engine::look_at(&ctx).await?;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].why, "payment.charge_unknown");
    assert!(listed.iter().all(|row| row.may_be_dealt_with));
    xlarge_module_payment::engine::dealt_with(&ctx, "older").await?;
    let history = xlarge_module_payment::engine::dealt(&ctx).await?;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].order, "older");
    assert_eq!(history[0].why, "payment.charge_unknown");
    assert_eq!(history[0].dealt_by.as_deref(), Some("Owner"));
    assert!(history[0].dealt_at.is_some());
    let left = xlarge_module_payment::engine::look_at(&ctx).await?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].order, "other");
    assert!(
        xlarge_module_payment::engine::dealt_with(&ctx, "older")
            .await
            .is_err()
    );
    assert_eq!(
        cards::charge(
            &ctx,
            cards::Charging {
                card: "ignored".into(),
                amount_kurus: 12345,
                currency: None,
                description: None,
                idempotency_key: Some("old".into())
            }
        )
        .await
        .unwrap_err()
        .code,
        "payment.charge_unknown"
    );
    assert!(
        REPLAYS
            .lock()
            .expect("charge history")
            .iter()
            .all(|c| c.description != "old")
    );
    Ok(())
}
