//! Pay links (spec 185). One confirmation records one invoice payment.
//! A quote waits for its order. A second ask adds nothing.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine as InvoiceLine};
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
const TRY_IBAN: &str = "TR330006100519786457841326";

#[derive(Debug, Deserialize, SurrealValue)]
struct Kept {
    link: String,
    fee_profile: Option<String>,
    fee_posted: bool,
    invoice_payment: Option<String>,
    version: i64,
}

async fn kept(handle: &Handle, id: &str) -> Result<Kept> {
    let mut response = handle
        .conn()
        .query(
            "SELECT link, fee_profile, fee_posted, invoice_payment, version
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let found: Option<Kept> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    found.ok_or_else(|| xlarge_platform::error::AppError::not_found("payment.cannot_move"))
}

async fn workspace(db: &Db) -> Result<(Handle, Ctx)> {
    tenant::create(
        db,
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
    xlarge_platform::entitlement::grant(db, "acme", "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102';",
        )
        .bind(("iban", TRY_IBAN))
        .await?
        .check()?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((handle, owner))
}

#[tokio::test]
async fn one_document_has_one_link_and_one_invoice_payment() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db).await?;
    let invoice = books::one_invoice(&db, "acme", &owner, &handle).await?;
    settings::save(
        &owner,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("payment.fee".into()),
            iban: Some(TRY_IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;

    let draft = invoices::create(
        &owner,
        xlarge_module_invoice::model::NewInvoice {
            partner: invoices::get(&handle, &invoice.id).await?.row.partner,
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let early = engine::open_link(&owner, "transfer", "invoice", &draft.row.id)
        .await
        .expect_err("a draft has nothing due");
    assert_eq!(early.code, "payment.nothing_due");

    assert!(
        engine::for_document(
            &owner,
            &serde_json::json!({ "documentKind": "invoice", "documentId": invoice.id })
        )
        .await?
        .is_empty()
    );
    let opened = engine::open_link(&owner, "transfer", "invoice", &invoice.id).await?;
    assert_eq!(opened.state, "pending");
    assert_eq!(
        opened.amount_kurus,
        engine::minor_of(invoice.open, invoice.places)?
    );
    let row = kept(&handle, &opened.id).await?;
    assert!(!row.link.is_empty());
    assert_eq!(row.fee_profile.as_deref(), Some("payment.fee"));
    assert!(!row.fee_posted);
    let shown = engine::for_document(
        &owner,
        &serde_json::json!({ "documentKind": "invoice", "id": invoice.id }),
    )
    .await?;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].link, row.link);

    let again = engine::begin(&owner, "demo", "invoice", &invoice.id, 0, "XXX").await?;
    assert_eq!(again.id, opened.id);
    let same = engine::open_link(&owner, "demo", "invoice", &invoice.id).await?;
    assert_eq!(same.id, opened.id);

    let done = engine::confirm(&owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.fee_kurus, 0);
    let paid = invoices::get(&handle, &invoice.id).await?;
    assert_eq!(paid.payments.len(), 1);
    assert_eq!(paid.payments[0].method, "transfer");
    assert_eq!(paid.payments[0].amount, invoice.open);
    let stored = kept(&handle, &opened.id).await?;
    assert!(stored.invoice_payment.is_some());
    assert!(!stored.fee_posted);

    let twice = engine::confirm(&owner, &opened.id).await?;
    assert_eq!(twice.version, stored.version);
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 1);

    let quote = engine::begin(&owner, "transfer", "quote", "q-1", 500, "TRY").await?;
    let quoted = engine::confirm(&owner, &quote.id).await?;
    assert_eq!(quoted.state, "done");
    assert!(kept(&handle, &quote.id).await?.invoice_payment.is_none());
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 1);
    assert!(
        engine::for_document(&owner, &serde_json::json!({}))
            .await?
            .is_empty()
    );
    Ok(())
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

fn money(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn fee_entries(handle: &Handle) -> Result<Vec<Decimal>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE description = 'payment fee' AND (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let ids: Vec<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let mut amounts = Vec::new();
    for id in ids {
        let entry = xlarge_module_accounting::ledger::entry(handle, &id).await?;
        amounts.push(entry.debit);
    }
    amounts.sort();
    Ok(amounts)
}

/// One scripted Demo test at a time. Hold it in the test function, outside
/// any `.await`: the answer queue is one for the whole process.
pub(crate) fn hold_demo_script() -> std::sync::MutexGuard<'static, ()> {
    static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whoever holds a pay link, or reads a payment's id or its reference, learns
/// nothing of another link: none of them counts on from the last. A link made
/// before keeps its payment.
#[tokio::test]
async fn a_pay_link_says_nothing_of_another() -> Result<()> {
    let ready = crate::secrets::ready().await?;
    ready
        .call(
            "payment.save",
            serde_json::json!({ "kind": "demo", "enabled": true, "version": 0 }),
        )
        .await?;
    let mut seen: Vec<String> = Vec::new();
    for cart in 0..20 {
        let opened = engine::begin(
            &ready.owner,
            "demo",
            "cart",
            &format!("cart-{cart}"),
            1234,
            "TRY",
        )
        .await?;
        seen.push(opened.id.to_ascii_lowercase());
        let link = kept(&ready.handle, &opened.id).await?.link;
        assert_eq!(link.len(), 32, "128 bits, in hex: {link}");
        assert!(link.bytes().all(|byte| byte.is_ascii_hexdigit()), "{link}");
        seen.push(link);
    }
    // Two that count on share their first half, the clock's.
    for (at, one) in seen.iter().enumerate().filter(|(at, _)| at % 2 == 1) {
        for (other_at, other) in seen.iter().enumerate() {
            assert!(
                at == other_at || one[..10] != other[..10],
                "{one} is near {other}"
            );
        }
    }
    Ok(())
}

/// The pay link on a real quote and a real invoice (spec 185, task 5).
///
/// A second open returns the same transaction. Demo then takes the payment.
/// The invoice records it once, and the fee posts once on the profile the
/// workspace named.
async fn demo_link_posts_the_fee_once() -> Result<()> {
    let quote_screen = xlarge_module_payment::SURFACES
        .iter()
        .find(|(name, _)| *name == "payment.quote_link")
        .map(|(_, text)| *text)
        .expect("the quote pay link");
    let invoice_screen = xlarge_module_payment::SURFACES
        .iter()
        .find(|(name, _)| *name == "payment.invoice_link")
        .map(|(_, text)| *text)
        .expect("the invoice pay link");
    assert!(quote_screen.contains("fills = \"sales.quote#work\""));
    assert!(invoice_screen.contains("fills = \"invoice.invoice#pay\""));

    let db = Db::in_memory().await?;
    let key = "acme";
    tenant::create(
        &db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(&db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_platform::entitlement::grant(&db, key, "accounting", Some("for a test".into()), None)
        .await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.test"),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    plan::keep(&db, key, trial()).await?;
    let grant = identity::sign_in(&handle, &format!("owner@{key}.test"), PASSWORD).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), key, &grant.token).await?;
    assert!(owner.workspace_has("accounting"));
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("payment.fee".into()),
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE type::record('posting_profile', 'payment.fee') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false },
                 { side: 'credit', amount: 'fee', account: '102', partner: false }
             ];",
        )
        .await?
        .check()?;

    let invoice = books::one_invoice(&db, key, &owner, &handle).await?;
    let partner = invoices::get(&handle, &invoice.id).await?.row.partner;
    let empty = xlarge_module_sales::published::draft_quote(&owner, &partner, None).await?;
    let early = engine::open_link(&owner, "demo", "quote", &empty)
        .await
        .expect_err("a quote with nothing on it is not due");
    assert_eq!(early.code, "payment.nothing_due");
    assert!(
        engine::for_document(
            &owner,
            &serde_json::json!({ "documentKind": "quote", "quote": empty })
        )
        .await?
        .is_empty()
    );

    xlarge_module_sales::actions::add_line(
        &owner,
        xlarge_module_sales::model::NewLine {
            id: empty.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Analysis".into()),
            qty: money("1"),
            unit: None,
            unit_price: Some(money("500")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let quote = xlarge_module_sales::published::quote_to_pay(&handle, &empty).await?;
    engine::clear_script();
    let opened = engine::open_link(&owner, "demo", "quote", &quote.id).await?;
    assert_eq!(opened.state, "pending");
    assert_eq!(
        opened.amount_kurus,
        engine::minor_of(quote.gross, quote.places)?
    );
    let again = engine::open_link(&owner, "transfer", "quote", &quote.id).await?;
    assert_eq!(again.id, opened.id);
    assert_eq!(again.provider, "demo");
    let shown = engine::for_document(
        &owner,
        &serde_json::json!({ "documentKind": "quote", "quote": quote.id }),
    )
    .await?;
    assert_eq!(shown.len(), 1);
    assert!(!shown[0].link.is_empty());

    engine::script(Step {
        paid: true,
        fee_kurus: 40,
    });
    let paid_quote = engine::collect(&owner, &opened.id).await?;
    assert_eq!(paid_quote.state, "done");
    assert_eq!(paid_quote.fee_kurus, 40);
    assert_eq!(engine::scripted(), 0);
    let quote_row = kept(&handle, &opened.id).await?;
    assert!(quote_row.fee_posted);
    assert!(quote_row.invoice_payment.is_none());
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 0);

    engine::script(Step {
        paid: true,
        fee_kurus: 99,
    });
    let quoted_again = engine::collect(&owner, &opened.id).await?;
    assert_eq!(quoted_again.id, opened.id);
    assert_eq!(quoted_again.fee_kurus, 40);
    assert_eq!(quoted_again.version, quote_row.version);
    assert_eq!(engine::scripted(), 1);
    engine::clear_script();

    let draft = invoices::create(
        &owner,
        NewInvoice {
            partner,
            currency: None,
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
    let refused = engine::open_link(&owner, "demo", "invoice", &draft.row.id)
        .await
        .expect_err("a draft invoice is not due");
    assert_eq!(refused.code, "payment.nothing_due");
    invoices::add_line(
        &owner,
        InvoiceLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: money("1"),
            unit: None,
            unit_price: money("1000"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&handle, &draft.row.id).await?;
    let issued = invoices::issue(
        &owner,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let second = engine::open_link(&owner, "demo", "invoice", &issued.row.id).await?;
    assert_ne!(second.id, opened.id);
    assert_eq!(second.state, "pending");
    assert_eq!(
        second.amount_kurus,
        engine::minor_of(issued.open, issued.row.places)?
    );
    let same = engine::open_link(&owner, "demo", "invoice", &issued.row.id).await?;
    assert_eq!(same.id, second.id);
    let listed = engine::for_document(
        &owner,
        &serde_json::json!({ "documentKind": "invoice", "id": issued.row.id }),
    )
    .await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].link, kept(&handle, &second.id).await?.link);

    engine::script(Step {
        paid: true,
        fee_kurus: 25,
    });
    let done = engine::collect(&owner, &second.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.fee_kurus, 25);
    let bill = invoices::get(&handle, &issued.row.id).await?;
    assert_eq!(bill.payments.len(), 1);
    assert_eq!(bill.payments[0].method, "card");
    assert_eq!(bill.payments[0].amount, issued.open);
    let stored = kept(&handle, &second.id).await?;
    assert!(stored.invoice_payment.is_some());
    assert!(stored.fee_posted);
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 0);

    engine::script(Step {
        paid: true,
        fee_kurus: 70,
    });
    let twice = engine::collect(&owner, &second.id).await?;
    assert_eq!(twice.id, second.id);
    assert_eq!(twice.version, stored.version);
    assert_eq!(twice.fee_kurus, 25);
    assert_eq!(engine::scripted(), 1);
    assert_eq!(
        invoices::get(&handle, &issued.row.id).await?.payments.len(),
        1
    );
    engine::clear_script();

    let mut posted = fee_entries(&handle).await?;
    posted.sort();
    let mut expected = vec![
        engine::decimal_of(40, quote.places)?,
        engine::decimal_of(25, issued.row.places)?,
    ];
    expected.sort();
    assert_eq!(posted, expected);
    Ok(())
}

#[test]
fn a_demo_pay_link_on_a_quote_and_an_invoice_posts_the_fee_once() -> Result<()> {
    let _hold = hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(demo_link_posts_the_fee_once());
    engine::clear_script();
    ran
}

#[tokio::test]
async fn invoice_reopens_for_a_partial_transfer_and_a_refund() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db).await?;
    let invoice = books::one_invoice(&db, "acme", &owner, &handle).await?;
    settings::save(
        &owner,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("payment.fee".into()),
            iban: Some(TRY_IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;

    let open = || engine::open_link(&owner, "transfer", "invoice", &invoice.id);
    let partial = engine::begin(&owner, "transfer", "invoice", &invoice.id, 10000, "TRY").await?;
    engine::confirm(&owner, &partial.id).await?;
    let rest = open().await?;
    assert_eq!(rest.amount_kurus, 110000);
    engine::confirm(&owner, &rest.id).await?;
    engine::refund(&owner, &rest.id, rest.amount_kurus).await?;
    let next = open().await?;
    assert_eq!(next.amount_kurus, 110000);
    assert_eq!(next.state, "pending");
    assert_ne!(next.id, rest.id);
    Ok(())
}

#[tokio::test]
async fn a_credit_transfer_keeps_its_instructions_after_a_stop() -> Result<()> {
    use serde_json::json;
    use xlarge_module_payment::credits::{Buy, buy};
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db).await?;
    xlarge_module_partners::migrate(&handle).await?;
    settings::save(
        &owner,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("payment.fee".into()),
            iban: Some(TRY_IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;

    let package = || Buy {
        credits: 100,
        provider: "transfer".into(),
    };
    assert!(
        xlarge_platform::db::stopped_after(
            |body| body.contains("CREATE type::record('payment_transaction'"),
            buy(&owner, package())
        )
        .await
        .is_none()
    );
    let read = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|def| def.name == "payment.credits")
        .unwrap();
    let view = (read.handler)(owner.clone(), json!({})).await?;
    let shown = view["purchases"][0]["instructions"].as_str().unwrap();
    assert!(shown.contains(TRY_IBAN));
    let bought = buy(&owner, package()).await?;
    let note = engine::notice(&owner, &bought.transaction).await?;
    let text = bought.instructions.unwrap();
    assert!(text.contains(TRY_IBAN) && text.contains(&note.reference));
    Ok(())
}
