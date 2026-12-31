//! Havale/EFT (spec 185). The page shows an IBAN from a bank account of this
//! workspace. The attempt stays pending until a person confirms it. A refund
//! is that person recording the kurus returned. Nothing here reads the
//! company's subscription IBAN.

use xlarge_module_payment::engine;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
const TRY_IBAN: &str = "TR330006100519786457841326";
const EUR_IBAN: &str = "DE89370400440532013000";
/// A real IBAN that is not one of this workspace's accounts.
const OTHER_IBAN: &str = "DE44500105175407324931";

async fn workspace(db: &Db, key: &str) -> Result<Ctx> {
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
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    // A transfer for an invoice or a quote shows the IBAN of that document's
    // company, so the tables it is read from are there.
    books::tables(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $try_iban,
                 currency = 'TRY', ledger_account = '102';
             CREATE bank_account SET name = 'Euro', bank = 'Demo Bank', iban = $eur_iban,
                 currency = 'EUR', ledger_account = '102';",
        )
        .bind(("try_iban", TRY_IBAN))
        .bind(("eur_iban", EUR_IBAN))
        .await?
        .check()?;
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
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

fn save(kind: &str, version: i64, currency: Option<&str>, iban: Option<&str>) -> Save {
    Save {
        kind: kind.into(),
        enabled: true,
        live: false,
        api_key: None,
        secret: None,
        store_number: None,
        merchant_salt: None,
        fee_profile: None,
        iban: iban.map(str::to_string),
        currency: currency.map(str::to_string),
        version,
    }
}

#[tokio::test]
async fn excess_transfer_is_in_the_invoice_review_list() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = workspace(&db, "acme").await?;
    settings::save(&owner, save("transfer", 0, Some("TRY"), Some(TRY_IBAN))).await?;
    let invoice = books::one_invoice(&db, "acme", &owner, owner.handle()).await?;
    let payment = engine::open_link(&owner, "transfer", "invoice", &invoice.id).await?;
    xlarge_module_invoice::published::record_payment(
        &owner,
        xlarge_module_invoice::published::NewPayment {
            id: invoice.id.clone(),
            amount: 200.into(),
            paid_on: owner.today().to_string(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    engine::confirm(&owner, &payment.id).await?;
    let open = || engine::open_link(&owner, "transfer", "invoice", &invoice.id);
    assert_eq!(open().await.unwrap_err().code, "payment.invoice_waiting");
    let listed = engine::look_at(&owner).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].order, payment.id);
    assert_eq!(listed[0].why, "payment.unrecorded.more_than_open");
    engine::refund(&owner, &payment.id, 20_000).await?;
    assert_eq!(open().await.unwrap_err().code, "payment.invoice_waiting");
    let left = engine::look_at(&owner).await?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].order, payment.id);
    assert_eq!(left[0].amount, 1000.into());
    assert!(left[0].may_be_dealt_with);
    engine::dealt_with(&owner, &payment.id).await?;
    assert_eq!(open().await?.amount_kurus, 100_000);
    Ok(())
}

/// A quote's or an event's money given back in part: the rest still waits for a
/// person, and is on the list until they have seen to it.
#[tokio::test]
async fn the_rest_of_a_part_refund_stays_on_the_list() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = workspace(&db, "acme").await?;
    settings::save(&owner, save("transfer", 0, Some("TRY"), Some(TRY_IBAN))).await?;
    for (kind, id, no_reason) in [
        ("quote", "one", false),
        ("quote", "two", true),
        ("event_booth", "one", false),
    ] {
        let paid = engine::begin(&owner, "transfer", kind, id, 100_000, "TRY").await?;
        engine::confirm(&owner, &paid.id).await?;
        if no_reason {
            // A quote's money that waits for its order carries no reason.
            owner
                .handle()
                .conn()
                .query(
                    "UPDATE type::record('payment_transaction', $id) SET unrecorded = NONE,
                         version = version + 1",
                )
                .bind(("id", paid.id.clone()))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
        }
        let before = engine::look_at(&owner).await?;
        assert_eq!(before.len(), 1, "{kind} {id}");
        assert_eq!(before[0].why == "payment.unrecorded.not_yet", no_reason);
        engine::refund(&owner, &paid.id, 20_000).await?;
        let left = engine::look_at(&owner).await?;
        assert_eq!(left.len(), 1, "{kind} {id}");
        assert_eq!(left[0].amount, 800.into(), "{kind} {id}");
        assert_eq!(left[0].why, before[0].why, "{kind} {id}");
        engine::dealt_with(&owner, &left[0].order).await?;
        let history = engine::dealt(&owner).await?;
        assert_eq!(
            history
                .iter()
                .find(|row| row.order == left[0].order)
                .expect("closed payment")
                .amount,
            800.into()
        );
        assert!(engine::look_at(&owner).await?.is_empty(), "{kind}");
    }
    Ok(())
}

#[tokio::test]
async fn a_transfer_shows_the_account_iban_and_waits_for_a_person() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = workspace(&db, "acme").await?;

    let off = engine::begin(&owner, "transfer", "invoice", "inv-off", 100, "TRY")
        .await
        .expect_err("transfer is off");
    assert_eq!(off.code, "payment.provider_off");

    let shown = settings::save(&owner, save("transfer", 0, Some("TRY"), Some(TRY_IBAN))).await?;
    assert_eq!(shown.ibans.len(), 1);
    assert_eq!(shown.ibans[0].currency, "TRY");
    assert_eq!(shown.ibans[0].iban, TRY_IBAN);

    let unnamed = engine::begin(&owner, "transfer", "invoice", "inv-eur", 100, "EUR")
        .await
        .expect_err("no euro account is named");
    assert_eq!(unnamed.code, "payment.iban_currency");

    let missing = engine::begin(&owner, "transfer", "invoice", "inv-1", 1500, "try").await?;
    engine::confirm(&owner, &missing.id).await?;
    let refused = engine::refund(&owner, &missing.id, 400)
        .await
        .expect_err("the invoice must exist before a refund");
    assert_eq!(refused.code, "invoice.no_such_invoice");

    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let invoice = books::one_invoice(&db, "acme", &owner, &handle).await?;
    let opened = engine::begin(&owner, "transfer", "invoice", &invoice.id, 1500, "try").await?;
    assert_eq!(opened.state, "pending");
    assert_eq!(opened.fee_kurus, 0);
    let page = engine::notice(&owner, &opened.id).await?;
    assert_eq!(page.iban, TRY_IBAN);
    assert_eq!(page.state, "pending");
    assert_eq!(page.amount_kurus, 1500);
    assert_eq!(page.currency, "TRY");
    assert_eq!(page.reference.len(), 8);
    assert!(opened.id.to_ascii_uppercase().ends_with(&page.reference));

    let still = engine::collect(&owner, &opened.id).await?;
    assert_eq!(still.state, "pending");
    assert_eq!(still.version, opened.version);

    // The transfer arrived after cancellation. Giving it back must still
    // work, even in parts, without creating an invoice payment.
    let row = xlarge_module_invoice::invoices::get(&handle, &invoice.id)
        .await?
        .row;
    xlarge_module_invoice::invoices::cancel(
        &owner,
        xlarge_module_invoice::model::At {
            id: row.id,
            version: row.version,
        },
    )
    .await?;
    let done = engine::confirm(&owner, &opened.id).await?;
    assert_eq!(done.unrecorded.as_deref(), Some("invoice.not_issued"));
    assert_eq!(done.state, "done");
    assert_eq!(done.fee_kurus, 0);
    assert_eq!(done.amount_kurus, 1500);
    let again = engine::confirm(&owner, &opened.id).await?;
    assert_eq!(again.version, done.version);

    let part = engine::refund(&owner, &opened.id, 400).await?;
    assert_eq!(part.state, "partly_refunded");
    assert_eq!(part.refunded_kurus, 400);
    assert_eq!(part.fee_kurus, 0);
    let over = engine::refund(&owner, &opened.id, 2000)
        .await
        .expect_err("above what is still taken");
    assert_eq!(over.code, "payment.refund_state");
    let _ = engine::confirm(&owner, &opened.id).await;
    let returned = engine::refund(&owner, &opened.id, 1100).await?;
    assert_eq!(returned.state, "refunded");
    assert!(
        xlarge_module_invoice::invoices::get(&handle, &invoice.id)
            .await?
            .payments
            .is_empty()
    );

    let euro = settings::save(
        &owner,
        save(
            "transfer",
            shown.providers[1].version,
            Some("eur"),
            Some(EUR_IBAN),
        ),
    )
    .await?;
    assert_eq!(euro.ibans.len(), 2);
    let foreign = engine::begin(&owner, "transfer", "quote", "q-eur", 900, "EUR").await?;
    let euro_page = engine::notice(&owner, &foreign.id).await?;
    assert_eq!(euro_page.iban, EUR_IBAN);
    assert_ne!(euro_page.iban, TRY_IBAN);

    let kept = settings::save(
        &owner,
        save("transfer", euro.providers[1].version, None, None),
    )
    .await?;
    assert_eq!(kept.ibans.len(), 2);

    let shape = settings::save(
        &owner,
        save(
            "transfer",
            kept.providers[1].version,
            Some("TRY"),
            Some("not an iban"),
        ),
    )
    .await
    .expect_err("the shape is refused by the bank");
    assert_eq!(shape.code, "bank.bad_iban");

    let missing = settings::save(
        &owner,
        save(
            "transfer",
            kept.providers[1].version,
            Some("EUR"),
            Some(OTHER_IBAN),
        ),
    )
    .await
    .expect_err("not this workspace's account");
    assert_eq!(missing.code, "payment.iban_currency");

    let mismatch = settings::save(
        &owner,
        save(
            "transfer",
            kept.providers[1].version,
            Some("EUR"),
            Some(TRY_IBAN),
        ),
    )
    .await
    .expect_err("that account is lira");
    assert_eq!(mismatch.code, "payment.iban_currency");

    let demo = engine::begin(&owner, "demo", "invoice", "inv-demo", 100, "TRY")
        .await
        .expect_err("demo is off, and this workspace is not a trial");
    assert_eq!(demo.code, "payment.provider_off");
    Ok(())
}

/// Spec 185: a person confirms a transfer and records the kurus returned.
/// Both go through the door (`Registry::call`), not only the engine.
#[tokio::test]
async fn a_person_confirms_a_transfer_and_records_a_refund_through_the_door() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = workspace(&db, "door").await?;
    settings::save(&owner, save("transfer", 0, Some("TRY"), Some(TRY_IBAN))).await?;
    let handle = db.tenant(&TenantId::parse("door")?).await?;
    let invoice = books::one_invoice(&db, "door", &owner, &handle).await?;
    let opened = engine::begin(&owner, "transfer", "invoice", &invoice.id, 1500, "TRY").await?;
    assert_eq!(opened.state, "pending");

    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;
    let confirmed = registry
        .call(
            &owner,
            "payment.confirm",
            serde_json::json!({ "id": opened.id }),
        )
        .await?;
    assert_eq!(confirmed["state"], "done");
    assert_eq!(confirmed["amountKurus"], 1500);
    assert_eq!(confirmed["provider"], "transfer");

    let refunded = registry
        .call(
            &owner,
            "payment.refund",
            serde_json::json!({ "id": opened.id, "amountKurus": 400 }),
        )
        .await?;
    assert_eq!(refunded["state"], "partly_refunded");
    assert_eq!(refunded["refundedKurus"], 400);
    assert_eq!(refunded["feeKurus"], 0);

    let again = registry
        .call(
            &owner,
            "payment.confirm",
            serde_json::json!({ "id": opened.id }),
        )
        .await
        .expect_err("a refunded transfer is not confirmed again");
    assert_eq!(again.code, "payment.cannot_move");
    Ok(())
}
