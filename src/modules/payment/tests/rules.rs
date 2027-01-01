//! The rules the schema keeps (spec 185): whole minor units, a refund that matches
//! the state, and a move that is one of the ways a payment may go.

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    Ok(handle)
}

fn row(link: &str, document: &str, state: &str, amount: i64, refunded: i64, fee: i64) -> String {
    format!(
        "CREATE payment_transaction SET state = '{state}', amount_kurus = {amount}, \
         fee_kurus = {fee}, refunded_kurus = {refunded}, currency = 'TRY', provider = 'demo', \
         document_kind = 'invoice', document_id = '{document}', link = '{link}'"
    )
}

async fn refused(handle: &Handle, sql: &str) -> AppError {
    match handle.conn().query(sql).await {
        Err(err) => AppError::from(err),
        Ok(response) => match response.check() {
            Err(err) => AppError::from(err),
            Ok(_) => panic!("the database accepted {sql}"),
        },
    }
}

async fn ran(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn a_transaction_keeps_the_fee_apart_from_the_amount() -> Result<()> {
    let handle = ready().await?;
    ran(&handle, &row("tok-fee", "inv-fee", "pending", 1500, 0, 40)).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT amount_kurus, fee_kurus, refunded_kurus FROM payment_transaction
             WHERE link = 'tok-fee'",
        )
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(found[0]["amount_kurus"], 1500);
    assert_eq!(found[0]["fee_kurus"], 40);
    assert_eq!(found[0]["refunded_kurus"], 0);
    Ok(())
}

#[tokio::test]
async fn a_refund_that_does_not_match_the_state_is_refused() -> Result<()> {
    let handle = ready().await?;
    let err = refused(&handle, &row("tok-bad", "inv-bad", "pending", 1500, 10, 0)).await;
    assert_eq!(err.code, "payment.refund_state");
    let err = refused(&handle, &row("tok-over", "inv-over", "done", 1500, 1600, 0)).await;
    assert_eq!(err.code, "payment.refund_state");
    let err = refused(
        &handle,
        &row("tok-part", "inv-part", "partly_refunded", 1500, 1500, 0),
    )
    .await;
    assert_eq!(err.code, "payment.refund_state");
    Ok(())
}

#[tokio::test]
async fn a_payment_cannot_leave_pending_for_a_refund() -> Result<()> {
    let handle = ready().await?;
    ran(&handle, &row("tok-move", "inv-move", "pending", 1500, 0, 0)).await?;
    let err = refused(
        &handle,
        "UPDATE payment_transaction SET state = 'refunded', refunded_kurus = amount_kurus, \
         version = version + 1 WHERE link = 'tok-move'",
    )
    .await;
    assert_eq!(err.code, "payment.cannot_move");
    Ok(())
}

#[tokio::test]
async fn a_done_payment_may_be_refunded_in_part() -> Result<()> {
    let handle = ready().await?;
    ran(
        &handle,
        &row("tok-part", "inv-part", "pending", 1500, 0, 25),
    )
    .await?;
    ran(
        &handle,
        "UPDATE payment_transaction SET state = 'done', version = version + 1 \
         WHERE link = 'tok-part'",
    )
    .await?;
    ran(
        &handle,
        "UPDATE payment_transaction SET state = 'partly_refunded', refunded_kurus = 400, \
         version = version + 1 WHERE link = 'tok-part'",
    )
    .await?;
    let mut response = handle
        .conn()
        .query("SELECT state, refunded_kurus, fee_kurus, amount_kurus FROM payment_transaction WHERE link = 'tok-part'")
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(found[0]["state"], "partly_refunded");
    assert_eq!(found[0]["refunded_kurus"], 400);
    assert_eq!(found[0]["amount_kurus"], 1500);
    assert_eq!(found[0]["fee_kurus"], 25);
    Ok(())
}

#[tokio::test]
async fn the_version_cannot_be_left_behind() -> Result<()> {
    let handle = ready().await?;
    ran(&handle, &row("tok-ver", "inv-ver", "pending", 100, 0, 0)).await?;
    let err = refused(
        &handle,
        "UPDATE payment_transaction SET fee_kurus = 1 WHERE link = 'tok-ver'",
    )
    .await;
    assert_eq!(err.code, "payment.stale");
    Ok(())
}

#[tokio::test]
async fn a_nought_or_a_negative_amount_is_refused() -> Result<()> {
    let handle = ready().await?;
    for amount in [0, -1] {
        let err = refused(&handle, &row("tok-neg", "inv-neg", "pending", amount, 0, 0)).await;
        assert_eq!(err.code, "db.invalid_value", "{amount}");
        assert_eq!(err.field.as_deref(), Some("amountKurus"));
    }
    Ok(())
}

#[tokio::test]
async fn a_provider_outside_the_list_is_not_a_provider() -> Result<()> {
    let handle = ready().await?;
    let err = refused(
        &handle,
        "CREATE payment_transaction SET state = 'pending', amount_kurus = 100, currency = 'TRY', \
         provider = 'worldline', document_kind = 'invoice', document_id = 'inv-s', link = 'tok-s'",
    )
    .await;
    assert_eq!(err.code, "db.invalid_value");
    assert_eq!(err.field.as_deref(), Some("provider"));
    let schema = include_str!("../schema.surql");
    assert!(
        schema.contains("'stripe'") && schema.contains("'paytr'") && schema.contains("'param'")
    );
    Ok(())
}

#[tokio::test]
async fn one_link_and_one_document() -> Result<()> {
    let handle = ready().await?;
    ran(&handle, &row("tok-one", "inv-one", "pending", 100, 0, 0)).await?;
    let err = refused(&handle, &row("tok-one", "inv-two", "pending", 100, 0, 0)).await;
    assert_eq!(err.code, "db.duplicate");
    assert_eq!(
        err.params.get("index").map(String::as_str),
        Some("payment_transaction_link")
    );
    let err = refused(&handle, &row("tok-two", "inv-one", "pending", 100, 0, 0)).await;
    assert_eq!(err.code, "db.duplicate");
    assert_eq!(
        err.params.get("index").map(String::as_str),
        Some("payment_transaction_document")
    );
    Ok(())
}

#[test]
fn the_readme_matches_the_schema_and_the_providers_this_module_depends_on() {
    let version = xlarge_module_payment::manifest().unwrap().schema_version;
    let readme = include_str!("../README.md");
    assert!(
        readme.contains(&format!("| Schema version | {version} |")),
        "module.toml is schema {version}"
    );
    assert!(
        readme.contains("| Depends on | bank, invoice, sales, partners |"),
        "depends_on in module.toml"
    );
    assert!(
        readme.contains("| Uses | accounting |"),
        "uses in module.toml"
    );
    for name in [
        "demo", "transfer", "iyzico", "paypal", "adyen", "mollie", "stripe", "paytr", "param",
    ] {
        assert!(
            readme.contains(&format!("`{name}`")),
            "the nine provider names include {name}"
        );
    }
    let schema = include_str!("../schema.surql");
    assert!(
        schema.starts_with(&format!("-- payment, schema version {version}:")),
        "the schema header still names an older version"
    );
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_payment::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

/// Spec 171 stays the company's subscription. A customer's quote or invoice
/// is not paid here, and this file is not a Stripe provider.
#[test]
fn the_subscription_collector_does_not_take_a_customer_payment() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platform/src/pay.rs");
    let text = std::fs::read_to_string(&path).expect("platform/src/pay.rs");
    assert!(
        text.contains("paid_until"),
        "a paid month is the subscription"
    );
    assert!(text.contains("workspace_billing"));
    assert!(!text.contains("payment_transaction"));
    assert!(!text.contains("record_payment"));
    assert!(!text.contains("stripe"));
    assert!(!text.contains("Stripe"));
    assert!(!text.contains("invoice"));
    assert!(!text.contains("quote"));
}

#[test]
fn the_engine_does_not_read_the_companys_keys() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut stacked = vec![root.to_path_buf()];
    let mut text = String::new();
    while let Some(dir) = stacked.pop() {
        for entry in std::fs::read_dir(&dir).expect("a directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str());
                if name != Some("target") && name != Some("tests") {
                    stacked.push(path);
                }
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".rs") || name.ends_with(".surql") || name.ends_with(".toml") {
                text.push_str(&std::fs::read_to_string(&path).expect("text"));
            }
        }
    }
    assert!(!text.contains("XLARGE_TRANSFER_IBAN"));
    assert!(!text.contains("XLARGE_IYZICO"));
}

#[test]
fn the_manifest_names_the_numbers_the_schema_stores() {
    let manifest = xlarge_module_payment::manifest().expect("module.toml");
    assert_eq!(
        manifest.edition,
        xlarge_platform::manifest::Edition::Community
    );
    assert!(
        manifest
            .invariants
            .quantities
            .iter()
            .any(|q| q == "payment_transaction.amount_kurus")
    );
    assert!(
        manifest
            .invariants
            .quantities
            .iter()
            .any(|q| q == "payment_transaction.fee_kurus")
    );
}

#[tokio::test]
async fn an_upgrade_keeps_one_pending_invoice_and_releases_a_finished_one() -> Result<()> {
    let h = ready().await?;
    ran(&h, &row("first", "pending-invoice", "pending", 100, 0, 0)).await?;
    ran(&h, &row("second", "finished-invoice", "done", 100, 0, 0)).await?;
    ran(&h,"REMOVE INDEX payment_transaction_document ON payment_transaction;
        REMOVE FIELD document_slot ON payment_transaction;
        DEFINE INDEX payment_transaction_document ON payment_transaction FIELDS document_kind,document_id UNIQUE;
        UPDATE _schema_version:payment SET version=16,fingerprint=NONE").await?;
    xlarge_module_payment::migrate(&h).await?;
    assert_eq!(
        refused(&h, &row("third", "pending-invoice", "pending", 100, 0, 0))
            .await
            .code,
        "db.duplicate"
    );
    ran(&h, &row("fourth", "finished-invoice", "pending", 100, 0, 0)).await?;
    Ok(())
}

#[test]
fn the_refund_box_accepts_a_decimal_and_shows_the_actual_default() {
    let def = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/return_payment.toml"))
        .expect("screen");
    let field = |id: &str| {
        &def.components
            .iter()
            .find(|c| c.id == id)
            .expect("component")
            .properties
    };
    assert_eq!(field("amount")["input"].as_str(), Some("money"));
    assert_eq!(
        field("choice")["default"].as_str(),
        Some("/payment/defaultChoice")
    );
    assert_eq!(field("panel")["when"].as_str(), Some("/payment/panel"));
}

#[tokio::test]
async fn upgrade_releases_only_finished_order_requests_twice() -> Result<()> {
    let h = ready().await?;
    ran(&h,"DEFINE FIELD OVERWRITE document_slot ON payment_transaction TYPE option<string>
         VALUE string::concat($this.document_kind, ':', $this.document_id);
         CREATE payment_transaction:old SET document_kind='order',document_id='one',provider='transfer',
         amount_kurus=100,currency='TRY',link='old',state='done';
         UPDATE _schema_version:payment SET version=22,fingerprint=NONE").await?;
    xlarge_module_payment::migrate(&h).await?;
    let next = row("next", "one", "pending", 200, 0, 0).replace("'invoice'", "'order'");
    ran(&h, &next).await?;
    xlarge_module_payment::migrate(&h).await?;
    assert_eq!(
        refused(&h, &next.replace("next", "third")).await.code,
        "db.duplicate"
    );
    let amounts: Vec<i64> = h
        .conn()
        .query("SELECT VALUE amount_kurus FROM payment_transaction ORDER BY amount_kurus")
        .await?
        .take(0)?;
    assert_eq!(amounts, [100, 200]);
    Ok(())
}
