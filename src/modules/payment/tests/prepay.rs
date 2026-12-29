//! Portal acceptance takes a prepayment through the payment engine (spec 191).
//! The order stays a draft until that payment is done, then the final invoice
//! is the order total minus the prepaid kurus.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::down;
use xlarge_module_invoice::invoices;
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_module_sales::model::{At, NewLine, NewQuote};
use xlarge_module_sales::{actions, orders};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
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

/// Begins the order payment and does not collect it, so the order stays a draft.
struct BeginOnly;

impl xlarge_module_sales::prepay::Take for BeginOnly {
    fn take<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
        amount_minor: i64,
        currency: &'a str,
        idempotency_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        let order = order.to_string();
        let currency = currency.to_string();
        Box::pin(async move {
            engine::begin_keyed(
                ctx,
                "demo",
                "order",
                &order,
                amount_minor,
                &currency,
                idempotency_key,
            )
            .await?;
            Ok(())
        })
    }
}

static BEGIN: BeginOnly = BeginOnly;

#[test]
fn the_order_confirms_when_thirty_percent_of_an_uneven_total_is_paid() -> Result<()> {
    // The Demo answer queue is one for the process. Hold the gate outside
    // any `.await`, the same way the other scripted tests do.
    let _hold = crate::pay::hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(order_confirms_after_the_prepayment());
    engine::clear_script();
    ran
}

async fn order_confirms_after_the_prepayment() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db, "acme").await?;
    plan::keep(&db, "acme", trial()).await?;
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
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    xlarge_module_sales::prepay::wire(&BEGIN);
    let customer = books(&db, &handle).await?;
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("an identity"),
    )
    .await?;

    let quote = actions::create(
        &owner,
        NewQuote {
            partner: customer,
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: Some(30),
        },
    )
    .await?;
    // 833.34 at 20% is a gross of 1,000.01. Thirty percent of that is 300.00.
    actions::add_line(
        &owner,
        NewLine {
            id: quote.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: Some(d("833.34")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let sent = actions::send(
        &owner,
        At {
            id: quote.row.id.clone(),
            version: quote.row.version,
        },
    )
    .await?;
    let accepted = actions::accept(
        &owner,
        At {
            id: sent.row.id.clone(),
            version: sent.row.version,
        },
    )
    .await?;
    let again = actions::accept(
        &owner,
        At {
            id: sent.row.id.clone(),
            version: sent.row.version,
        },
    )
    .await?;
    assert_eq!(again.orders.len(), 1, "a retry returns the same order");
    let refs = orders::of_quote(&handle, &accepted.row.id).await?;
    assert_eq!(refs.len(), 1);
    let order = orders::get(&handle, &refs[0].id).await?;
    assert_eq!(order.gross, d("1000.01"));
    assert_eq!(order.row.state, "draft");
    assert_eq!(order.row.prepayment_state.as_deref(), Some("due"));
    let held = orders::confirm(
        &owner,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await;
    assert_eq!(held.expect_err("still due").code, "sales.prepayment_due");

    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM payment_transaction
             WHERE document_kind = 'order' AND document_id = $order",
        )
        .bind(("order", order.row.id.clone()))
        .await?;
    let payments: Vec<String> = response.take(0)?;
    assert_eq!(payments.len(), 1, "a retry opens no second payment");
    let payment = payments[0].clone();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE key FROM sales_payment_intent
             WHERE `order` = type::record('sales_order', $order) ORDER BY id LIMIT 1",
        )
        .bind(("order", order.row.id.clone()))
        .await?;
    let intent_key: Option<String> = response.take(0)?;
    assert_eq!(
        Some(&payment),
        intent_key.as_ref(),
        "the stable key is the attempt id"
    );
    engine::collect(&owner, &payment).await?;

    let confirmed = orders::get(&handle, &order.row.id).await?;
    assert_eq!(confirmed.row.state, "confirmed");
    assert_eq!(confirmed.row.prepayment_state.as_deref(), Some("paid"));

    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(invoice) FROM invoice_down_payment
             WHERE order = type::record('sales_order', $order) ORDER BY id LIMIT 1",
        )
        .bind(("order", order.row.id.clone()))
        .await?;
    let down_id: Option<String> = response.take(0)?;
    let down_invoice = invoices::get(&handle, &down_id.expect("a down payment")).await?;
    assert_eq!(down_invoice.gross, d("300.00"));
    assert_eq!(down_invoice.lines[0].row.line_kind, "down_payment");

    let final_invoice = invoices::from_order(&owner, &order.row.id).await?;
    assert_eq!(final_invoice.lines[0].row.unit_price, d("833.34"));
    assert_eq!(final_invoice.gross, d("700.01"));
    let again = down::deduct_down_payments(&owner, &final_invoice.row.id, &order.row.id).await;
    assert_eq!(
        again.expect_err("deducted once").code,
        "invoice.down_payment_deducted"
    );
    Ok(())
}

#[test]
fn money_is_not_taken_for_an_invoice_that_cannot_be_issued() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(asked_before_the_charge());
    engine::clear_script();
    ran
}

/// An order of one line for a customer who receives e-invoices.
async fn e_invoice_order(owner: &Ctx, handle: &Handle, customer: &str) -> Result<String> {
    xlarge_module_invoice::identity::set(
        owner,
        serde_json::from_value(json!({
            "legalName": "Acme Lab", "taxNumber": "1234567890", "taxOffice": "Kozyatagi",
            "address": "Ataturk Cad. 12", "city": "Istanbul", "district": "Kadikoy",
        }))
        .expect("an identity"),
    )
    .await?;
    xlarge_module_invoice::identity::set_partner_fiscal(
        owner,
        serde_json::from_value(json!({ "id": customer, "version": 0, "eInvoice": true }))
            .expect("a change"),
    )
    .await?;
    let order = orders::create(
        owner,
        orders::NewOrder {
            partner: customer.into(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        owner,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    Ok(orders::get(handle, &order.row.id).await?.row.id)
}

async fn district(handle: &Handle, customer: &str, district: Option<&str>) -> Result<()> {
    let now = xlarge_module_partners::actions::get(handle, customer).await?;
    xlarge_module_partners::actions::update(
        handle,
        customer,
        serde_json::from_value(json!({ "version": now.version, "district": district }))
            .expect("a change"),
    )
    .await
    .map(|_| ())
}

/// Each payment of an order: its state and what it still waits for.
async fn attempts(handle: &Handle) -> Result<Vec<(String, Option<String>)>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE [state, unrecorded ?? ''] FROM payment_transaction WHERE document_kind = 'order'")
        .await?;
    let rows: Vec<Vec<String>> = response.take(0)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let waits = Some(row[1].clone()).filter(|code| !code.is_empty());
            (row[0].clone(), waits)
        })
        .collect())
}

async fn asked_before_the_charge() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db, "acme").await?;
    plan::keep(&db, "acme", trial()).await?;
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
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let customer = books(&db, &handle).await?;
    let order = e_invoice_order(&owner, &handle, &customer).await?;

    // The card has no district: refused, naming it, with no payment opened.
    let refused = engine::take_order(&owner, &order, 6000, "TRY")
        .await
        .expect_err("no district");
    assert_eq!(refused.code, "invoice.file_needs_district");
    assert_eq!(refused.params["partner"], "Deniz Su");
    assert!(attempts(&handle).await?.is_empty());

    // Opened while the card was whole, and not collected once it is not.
    district(&handle, &customer, Some("Konak")).await?;
    let opened = engine::begin(&owner, "demo", "order", &order, 6000, "TRY").await?;
    district(&handle, &customer, None).await?;
    let refused = engine::collect(&owner, &opened.id)
        .await
        .expect_err("no district any more");
    assert_eq!(refused.code, "invoice.file_needs_district");
    assert_eq!(attempts(&handle).await?, [("pending".into(), None)]);

    // The provider had taken it already: the money is kept and says what it
    // waits for, and the order stays a draft.
    handle
        .conn()
        .query("UPDATE payment_transaction SET state = 'done', version += 1")
        .await?
        .check()?;
    let waiting = engine::collect(&owner, &opened.id).await?;
    assert_eq!(waiting.state, "done");
    assert_eq!(
        waiting.unrecorded.as_deref(),
        Some("invoice.file_needs_district")
    );
    assert_eq!(orders::get(&handle, &order).await?.row.state, "draft");
    // Whoever asks again is told why, by name.
    let said = engine::take_order(&owner, &order, 6000, "TRY")
        .await
        .expect_err("still no district");
    assert_eq!(said.code, "invoice.file_needs_district");
    assert_eq!(said.params["partner"], "Deniz Su");

    // The card is filled in, and asking again finishes it: one payment, one
    // issued invoice, the order confirmed.
    district(&handle, &customer, Some("Konak")).await?;
    let finished = engine::take_order(&owner, &order, 6000, "TRY").await?;
    assert_eq!(finished.id, opened.id);
    assert_eq!(finished.unrecorded, None);
    assert_eq!(attempts(&handle).await?, [("done".into(), None)]);
    assert_eq!(orders::get(&handle, &order).await?.row.state, "confirmed");
    let mut response = handle
        .conn()
        .query("SELECT VALUE state FROM invoice WHERE kind = 'down_payment'")
        .await?;
    let states: Vec<String> = response.take(0)?;
    assert_eq!(states, ["issued"]);
    Ok(())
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

async fn books(db: &Db, handle: &Handle) -> Result<String> {
    xlarge_module_partners::migrate(handle).await?;
    xlarge_module_uom::migrate(handle).await?;
    xlarge_module_uom::actions::seed(handle).await?;
    xlarge_module_tax::migrate(handle).await?;
    xlarge_module_tax::actions::seed(handle).await?;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_currency::actions::seed(handle).await?;
    xlarge_module_products::migrate(handle).await?;
    xlarge_module_sales::migrate(handle).await?;
    xlarge_module_sales::extend(handle).await?;
    xlarge_module_sales::actions::seed(handle).await?;
    xlarge_module_invoice::migrate(handle).await?;
    xlarge_module_invoice::extend(handle).await?;
    xlarge_module_invoice::seed(handle).await?;
    for module in ["partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(db, "acme", module, None, None).await?;
    }
    let customer = xlarge_module_partners::actions::create(
        handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 800dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    Ok(customer)
}

mod advances;
