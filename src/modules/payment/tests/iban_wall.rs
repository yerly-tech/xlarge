//! The IBAN a bank transfer shows.
//!
//! Each company names its own transfer IBAN, one per currency: a company's
//! IBAN is never another company's, and a person outside a company cannot
//! name one for it. A change to an IBAN already named waits for somebody
//! else's yes through the approvals tier. A transfer already prepared keeps
//! the IBAN it was prepared with, whatever is named later.

use serde_json::{Value, json};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_payment::engine;
use xlarge_platform::approval::{self, EffectDef};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
/// The first company's lira account, named first.
pub(crate) const MAIN: &str = "TR330006100519786457841326";
/// A second lira account of the first company.
const SECOND: &str = "TR320010009999901234567890";
/// The lira account of the second company.
pub(crate) const SOUTH: &str = "TR290006400000112345678901";

struct Workspace {
    db: Db,
    handle: Handle,
    key: String,
    owner: Ctx,
    token: String,
}

async fn workspace(key: &str) -> Result<Workspace> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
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
    xlarge_platform::entitlement::grant(&db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    xlarge_module_payment::seed(&handle).await?;
    let email = format!("owner@{key}.test");
    identity::create_user(
        &handle,
        NewUser {
            email: email.clone(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &email, PASSWORD).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), key, &grant.token).await?;
    Ok(Workspace {
        db,
        handle,
        key: key.into(),
        owner,
        token: grant.token,
    })
}

async fn person(space: &Workspace, name: &str, role: Role) -> Result<Ctx> {
    let token = signed_in(space, name, role).await?;
    Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await
}

/// A new person's sign-in token.
async fn signed_in(space: &Workspace, name: &str, role: Role) -> Result<String> {
    let email = format!("{name}@{}.test", space.key);
    identity::create_user(
        &space.handle,
        NewUser {
            email: email.clone(),
            name: name.into(),
            role,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&space.handle, &email, PASSWORD).await?;
    Ok(grant.token)
}

pub(crate) async fn account(handle: &Handle, company: &str, iban: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = $iban, bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102',
                 company = type::record('company', $company);",
        )
        .bind(("iban", iban.to_string()))
        .bind(("company", company.to_string()))
        .await?
        .check()?;
    Ok(())
}

/// The payment actions and the approvals door, with this module's approved work.
fn registry() -> Registry {
    let effects: &'static [EffectDef] =
        Box::leak(xlarge_module_payment::approvals::definitions().into_boxed_slice());
    let mut registry = Registry::new();
    registry
        .add(xlarge_module_payment::actions::definitions())
        .expect("payment actions");
    registry
        .declare_write_companies(xlarge_module_payment::actions::WRITE_COMPANIES)
        .expect("payment company");
    registry
        .add(approval::definitions(effects))
        .expect("approval actions");
    registry
}

fn transfer_version(shown: &Value) -> i64 {
    shown["providers"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["kind"] == "transfer"))
        .and_then(|row| row["version"].as_i64())
        .unwrap_or(0)
}

fn named(shown: &Value) -> Vec<(String, String)> {
    shown["ibans"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    (
                        row["company"].as_str().unwrap_or_default().to_string(),
                        row["iban"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn save(registry: &Registry, ctx: &Ctx, version: i64, iban: &str) -> Result<Value> {
    registry
        .call(
            ctx,
            "payment.save",
            json!({ "kind": "transfer", "enabled": true, "currency": "TRY",
                    "iban": iban, "version": version }),
        )
        .await
}

async fn open_transfer(registry: &Registry, ctx: &Ctx, invoice: &str) -> Result<String> {
    let opened = registry
        .call(
            ctx,
            "payment.open_link",
            json!({ "provider": "transfer", "documentKind": "invoice", "documentId": invoice }),
        )
        .await?;
    Ok(opened["id"].as_str().expect("an attempt id").to_string())
}

/// One more issued invoice to the customer `books::one_invoice` wrote, in the
/// company `ctx` is working in.
pub(crate) async fn issue(ctx: &Ctx, handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM partner WHERE name = 'Deniz Su' ORDER BY id LIMIT 1",
        )
        .await?;
    let partner: Option<String> = response.take(0)?;
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: partner.expect("the customer"),
            currency: None,
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: rust_decimal::Decimal::ONE,
            unit: None,
            unit_price: rust_decimal::Decimal::new(500, 0),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(handle, &draft.row.id).await?;
    let issued = invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    Ok(issued.row.id)
}

/// Every request there is, decided or not.
async fn requests(handle: &Handle) -> Result<usize> {
    let mut rows = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_request")
        .await?;
    let ids: Vec<String> = rows.take(0)?;
    Ok(ids.len())
}

/// Somebody saves a form they opened before another person named the IBAN.
/// They are told the form is old, whether or not a change could be approved
/// here, and nobody is asked for a change nobody meant.
#[tokio::test]
async fn an_old_form_asks_nobody_for_a_change() -> Result<()> {
    let space = workspace("oldform").await?;
    account(&space.handle, "the", MAIN).await?;
    account(&space.handle, "the", SECOND).await?;
    let registry = registry();
    let first = save(&registry, &space.owner, 0, MAIN).await?;
    // The owner is alone with their own change: nobody could decide it.
    let alone = save(&registry, &space.owner, 0, SECOND).await;
    let alone = alone.expect_err("an old form");
    assert_eq!(alone.code, "payment.stale");
    assert_eq!(alone.field.as_deref(), Some("version"));
    let operator = person(&space, "operator", Role::Operator).await?;
    let old = save(&registry, &operator, 0, SECOND).await;
    assert_eq!(old.expect_err("an old form").code, "payment.stale");
    assert_eq!(requests(&space.handle).await?, 0);
    // The same change from a form that is up to date is asked for, once.
    let asked = save(&registry, &operator, transfer_version(&first), SECOND).await?;
    assert!(asked["waiting"].is_string(), "{asked}");
    assert_eq!(requests(&space.handle).await?, 1);
    Ok(())
}

/// Two people with the same form ask for a change at once: one save lands
/// with its request, and the other leaves none behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn an_overtaken_change_leaves_no_request() -> Result<()> {
    let space = workspace("overtaken").await?;
    account(&space.handle, "the", MAIN).await?;
    account(&space.handle, "the", SECOND).await?;
    let registry = registry();
    let first = save(&registry, &space.owner, 0, MAIN).await?;
    let version = transfer_version(&first);
    let one = person(&space, "one", Role::Operator).await?;
    let two = person(&space, "two", Role::Operator).await?;
    let (one, two) = tokio::join!(
        save(&registry, &one, version, SECOND),
        save(&registry, &two, version, SECOND),
    );
    let refused = match (one, two) {
        (Ok(_), Err(refused)) | (Err(refused), Ok(_)) => refused,
        (one, two) => panic!("expected one save and one refusal: {one:?}, {two:?}"),
    };
    assert_eq!(refused.code, "payment.stale");
    assert_eq!(requests(&space.handle).await?, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_first_namings_of_one_iban_keep_one() -> Result<()> {
    let space = workspace("firstiban").await?;
    account(&space.handle, "the", MAIN).await?;
    account(&space.handle, "the", SECOND).await?;
    let registry = registry();
    let other = person(&space, "operator", Role::Operator).await?;
    let (first, second) = tokio::join!(
        save(&registry, &space.owner, 0, MAIN),
        save(&registry, &other, 0, SECOND),
    );
    let (winner, refused) = match (first, second) {
        (Ok(_), Err(refused)) => (MAIN, refused),
        (Err(refused), Ok(_)) => (SECOND, refused),
        (first, second) => panic!("expected one save and one refusal: {first:?}, {second:?}"),
    };
    assert_eq!(refused.code, "payment.stale");

    let mut rows = space
        .handle
        .conn()
        .query(
            "SELECT VALUE iban FROM payment_iban WHERE company = company:the AND currency = 'TRY'",
        )
        .await?;
    let ibans: Vec<String> = rows.take(0)?;
    assert_eq!(ibans, vec![winner.to_string()]);
    assert_eq!(requests(&space.handle).await?, 0);

    let owner = &space.owner;
    let invoice = books::one_invoice(&space.db, &space.key, owner, &space.handle).await?;
    let transfer = open_transfer(&registry, owner, &invoice.id).await?;
    assert_eq!(engine::notice(owner, &transfer).await?.iban, winner);

    let duplicate = space
        .handle
        .conn()
        .query("CREATE payment_iban SET company = company:the, currency = 'TRY', iban = $iban")
        .bind(("iban", if winner == MAIN { SECOND } else { MAIN }))
        .await?
        .check()
        .expect_err("a second TRY IBAN for company:the must be refused");
    let duplicate = AppError::from(duplicate);
    assert_eq!(duplicate.code, "db.duplicate");
    assert_eq!(duplicate.params["index"], "payment_iban_currency");

    space
        .handle
        .conn()
        .query("CREATE payment_iban SET company = company:south, currency = 'TRY', iban = $iban")
        .bind(("iban", SOUTH))
        .await?
        .check()?;
    Ok(())
}

/// An operator holds `payment.write`. Pointing the lira IBAN at another live
/// account of the company does not land: it waits for a manager's yes, and
/// the transfer already prepared keeps the IBAN it showed. Once approved, a
/// new transfer shows the new IBAN and the prepared ones still do not.
#[tokio::test]
async fn a_prepared_transfer_keeps_its_iban_and_a_change_waits_for_a_yes() -> Result<()> {
    let space = workspace("keep").await?;
    account(&space.handle, "the", MAIN).await?;
    account(&space.handle, "the", SECOND).await?;
    let registry = registry();
    let owner = &space.owner;

    let first = save(&registry, owner, 0, MAIN).await?;
    assert!(
        first["waiting"].is_null(),
        "the first IBAN is named at once: {first}"
    );
    let invoice = books::one_invoice(&space.db, &space.key, owner, &space.handle).await?;
    let prepared = open_transfer(&registry, owner, &invoice.id).await?;
    assert_eq!(engine::notice(owner, &prepared).await?.iban, MAIN);

    let operator = person(&space, "operator", Role::Operator).await?;
    let asked = save(&registry, &operator, transfer_version(&first), SECOND).await?;
    assert_eq!(
        engine::notice(owner, &prepared).await?.iban,
        MAIN,
        "a transfer already prepared changed its IBAN"
    );
    assert!(
        asked["waiting"].is_string(),
        "a change of a named IBAN waits for a yes: {asked}"
    );
    assert_eq!(named(&asked), vec![("the".to_string(), MAIN.to_string())]);
    let before_yes = engine::begin(owner, "transfer", "cart", "cart-before", 100, "TRY").await?;
    assert_eq!(engine::notice(owner, &before_yes.id).await?.iban, MAIN);

    let manager = person(&space, "manager", Role::Manager).await?;
    let inbox = approval::inbox(&space.handle, &manager.principal().user).await?;
    let step = inbox
        .iter()
        .find(|pending| pending.subject == "payment.iban")
        .expect("the change waits in a manager's inbox");
    let decided = registry
        .call(
            &manager,
            "approvals.decide",
            json!({ "step": step.id, "decision": "approved" }),
        )
        .await?;
    assert_eq!(decided["outcome"], "approved", "{decided}");

    let shown = registry.call(owner, "payment.settings", json!({})).await?;
    assert_eq!(named(&shown), vec![("the".to_string(), SECOND.to_string())]);
    assert_eq!(engine::notice(owner, &prepared).await?.iban, MAIN);
    assert_eq!(engine::notice(owner, &before_yes.id).await?.iban, MAIN);
    let next = engine::begin(owner, "transfer", "cart", "cart-after", 100, "TRY").await?;
    assert_eq!(engine::notice(owner, &next.id).await?.iban, SECOND);

    // The one who asked cannot say yes to their own change.
    let again = save(&registry, &operator, transfer_version(&shown), MAIN).await?;
    let mine = approval::inbox(&space.handle, &operator.principal().user).await?;
    assert!(
        mine.iter().all(|pending| pending.subject != "payment.iban"),
        "the asker decides their own change"
    );
    assert!(again["waiting"].is_string(), "{again}");
    Ok(())
}

/// Two companies each name a lira IBAN. Neither overwrites the other: a
/// transfer for the first company's invoice shows the first company's
/// account, and one for the second company's invoice shows the second's. A
/// person of the first company cannot name the second company's account.
#[tokio::test]
async fn each_company_names_its_own_transfer_iban() -> Result<()> {
    let space = workspace("walls").await?;
    let registry = registry();
    let home_invoice =
        books::one_invoice(&space.db, &space.key, &space.owner, &space.handle).await?;
    let user = space.owner.principal().user.clone();
    let session = space.owner.principal().session.clone().expect("a session");
    identity::add_company(
        &space.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    account(&space.handle, "the", MAIN).await?;
    account(&space.handle, "south", SOUTH).await?;
    let token = signed_in(&space, "operator", Role::Operator).await?;
    let joined = Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await?;
    identity::add_company_member(&space.handle, "the", &joined.principal().user).await?;
    let operator = Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await?;

    let home = Ctx::open(&space.db, &Store::in_memory(), &space.key, &space.token).await?;
    let first = save(&registry, &home, 0, MAIN).await?;
    identity::set_current_company(&space.handle, &session, &user, "south").await?;
    let south = Ctx::open(&space.db, &Store::in_memory(), &space.key, &space.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let theirs = save(&registry, &south, transfer_version(&first), SOUTH).await?;
    assert!(theirs["waiting"].is_null(), "{theirs}");

    let home_transfer = open_transfer(&registry, &home, &home_invoice.id).await?;
    assert_eq!(
        engine::notice(&home, &home_transfer).await?.iban,
        MAIN,
        "the second company's IBAN replaced the first's"
    );
    let south_invoice = issue(&south, &space.handle).await?;
    let south_transfer = open_transfer(&registry, &south, &south_invoice).await?;
    assert_eq!(engine::notice(&south, &south_transfer).await?.iban, SOUTH);

    engine::stop_once_for_test(&south_transfer, engine::Stop::AfterFee);
    assert_eq!(
        engine::confirm(&south, &south_transfer)
            .await
            .expect_err("refused")
            .code,
        "payment.stale"
    );
    for linked in [false, true] {
        if linked {
            engine::confirm(&south, &south_transfer).await?;
        }
        let err = registry
            .call(
                &operator,
                "payment.refund",
                json!({"id": south_transfer, "amountKurus": 1700}),
            )
            .await
            .expect_err("refused");
        assert_eq!(err.code, "payment.cannot_move");
    }
    assert_eq!(
        engine::refund(&south, &south_transfer, 1700)
            .await?
            .refunded_kurus,
        1700
    );
    let mut both = named(&theirs);
    both.sort();
    assert_eq!(
        both,
        vec![
            ("south".to_string(), SOUTH.to_string()),
            ("the".to_string(), MAIN.to_string()),
        ]
    );
    let seen = registry
        .call(&operator, "payment.settings", json!({}))
        .await?;
    assert_eq!(named(&seen), vec![("the".to_string(), MAIN.to_string())]);

    let refused = save(&registry, &operator, transfer_version(&theirs), SOUTH)
        .await
        .expect_err("not the operator's company");
    assert_eq!(refused.code, "payment.iban_currency");
    Ok(())
}

/// A workspace from before schema version 9: one lira IBAN with no company,
/// and a transfer prepared with it that stored no copy. The upgrade gives the
/// IBAN the first company and the transfer the IBAN it showed then, so a
/// change approved afterwards does not reach it.
#[tokio::test]
async fn a_transfer_prepared_before_the_copy_keeps_the_iban_it_showed() -> Result<()> {
    let db = Db::in_memory().await?;
    let key = "older";
    tenant::create(
        &db,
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
    xlarge_module_bank::migrate(&handle).await?;
    account(&handle, "the", MAIN).await?;
    // What schema version 8 stored: the row's id was its currency.
    handle
        .conn()
        .query(
            "CREATE payment_iban:TRY SET currency = 'TRY', iban = $iban, version = 1;
             CREATE payment_transaction:older SET state = 'pending', amount_kurus = 100,
                 fee_kurus = 0, refunded_kurus = 0, currency = 'TRY', provider = 'transfer',
                 document_kind = 'cart', document_id = 'cart-older', link = 'older-link',
                 reference = 'OLDER000', fee_posted = false, version = 1;",
        )
        .bind(("iban", MAIN))
        .await?
        .check()?;
    xlarge_module_payment::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;

    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM payment_iban:TRY;
             SELECT VALUE iban FROM payment_transaction:older;",
        )
        .await?;
    let company: Option<String> = response.take(0)?;
    let copied: Option<String> = response.take(1)?;
    assert_eq!(company.as_deref(), Some("the"));
    assert_eq!(copied.as_deref(), Some(MAIN));

    let moved = handle
        .conn()
        .query("UPDATE payment_transaction:older SET iban = $iban, version = version + 1;")
        .bind(("iban", SECOND))
        .await?
        .check();
    assert!(moved.is_err(), "the copy on a prepared transfer moved");
    Ok(())
}

#[tokio::test]
async fn gated_payment_save_belongs_to_the_account() -> Result<()> {
    let space = workspace("gatediban").await?;
    let handle = &space.handle;
    let user = &space.owner.principal().user;
    let session = space.owner.principal().session.as_deref();
    identity::add_company(
        handle,
        session,
        user,
        &["the".into()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    account(handle, "the", MAIN).await?;
    account(handle, "south", SOUTH).await?;
    let token = signed_in(&space, "operator", Role::Operator).await?;
    let operator = Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await?;
    let id = &operator.principal().user;
    identity::add_company_member(handle, "the", id).await?;
    let subject = "action:payment.save";
    approval::ensure_default_policy(handle, subject, &["manager"]).await?;
    let registry = registry();
    let home = Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await?;
    assert!(save(&registry, &home, 0, SOUTH).await.is_err());
    assert!(save(&registry, &home, 0, "bad").await.is_err());
    assert!(approval::waiting_under(handle, subject).await?.is_empty());
    identity::add_company_member(handle, "south", id).await?;
    let both = Ctx::open(&space.db, &Store::in_memory(), &space.key, &token).await?;
    for (iban, company) in [(MAIN, "the"), (SOUTH, "south")] {
        let answer = save(&registry, &both, 0, iban).await?;
        let rows = approval::waiting_under_with_company(handle, subject).await?;
        let row = rows
            .iter()
            .find(|row| row.id == answer["request"])
            .expect("gated save");
        assert_eq!(row.company, company);
    }
    Ok(())
}
