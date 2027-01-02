//! Payments, returns and what is owed (spec 026), with a test for each thing
//! that must not happen: more paid than is open; a payment changed or deleted;
//! an invoice cancelled under a payment; a paid invoice on the open list; an
//! amount in the wrong bucket; more coming back than was invoiced; what is
//! open shown below nought.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::collections;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{
    At, Invoice, InvoiceChange, Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine,
    ReceivableFilter, Voiding,
};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_module_sales::targets::{self, NewTarget};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(super) async fn controls(ctx: &Ctx, id: &str, expected: &[(&str, bool)]) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/invoice.toml"))
        .expect("invoice screen");
    let data = json!({"invoice": invoices::presented(ctx.handle(),id).await?});
    for &(name, visible) in expected {
        let control = screen
            .components
            .iter()
            .find(|c| c.id == name)
            .expect("invoice control");
        let path = control.properties["when"].as_str().expect("visibility");
        assert_eq!(
            data.pointer(path),
            Some(&json!(visible)),
            "{name} at {path}"
        );
    }
    Ok(())
}

const TODAY: &str = "2026-09-30T09:00:00Z";

struct World {
    db: Db,
    handle: Handle,
    ctx: Ctx,
    customer: String,
    other: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(TODAY).expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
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
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_invoice::seed(&handle).await?;
    for module in ["partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    for (email, name, role) in [
        ("owner@example.com", "Owner", Role::Owner),
        ("seller@example.com", "Seller", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: name.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let ctx = acting(&db, &handle, "owner@example.com").await?;
    let mut customers = Vec::new();
    for (name, tax) in [("Deniz Su", "1234567890"), ("Mavi Gida", "2222222224")] {
        customers.push(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(
                    json!({ "name": name, "kind": "customer", "taxNumber": tax }),
                )
                .expect("a partner"),
            )
            .await?
            .id,
        );
    }
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 1000dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    let other = customers.pop().expect("other");
    let customer = customers.pop().expect("customer");
    crate::filing::seller(&ctx).await?;
    for id in [&customer, &other] {
        crate::filing::untaxed(&ctx, id).await?;
    }
    Ok(World {
        db,
        handle,
        ctx,
        customer,
        other,
    })
}

async fn acting(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// The same workspace on another day.
async fn on(world: &World, instant: &str) -> Result<Ctx> {
    let then = world
        .db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    acting(&then, &world.handle, "owner@example.com").await
}

#[tokio::test]
async fn a_description_in_place_of_a_product_on_the_invoice_screen() -> Result<()> {
    let world = ready().await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer,
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/invoice.toml"))
        .expect("invoice screen");
    let field = screen
        .components
        .iter()
        .find(|c| {
            c.parent.as_deref() == Some("add_line")
                && c.properties.get("field").and_then(|v| v.as_str()) == Some("description")
        })
        .expect("description box");
    let mut input = json!({"id":draft.row.id,"qty":"1","unitPrice":"100","vatCode":"KDV20"});
    input[field.properties["field"].as_str().expect("wire field")] = json!("Analysis");
    let line = xlarge_platform::wire::read(input)?;
    invoices::add_line(&world.ctx, line).await?;
    controls(&world.ctx, &draft.row.id, &[("issue", true)]).await?;
    Ok(())
}

/// An invoice issued by `ctx` for `partner`: lines of (qty, price, VAT code).
async fn issued(
    ctx: &Ctx,
    partner: &str,
    days: i64,
    lines: &[(&str, &str, &str)],
) -> Result<Invoice> {
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: partner.into(),
            currency: None,
            payment_days: Some(days),
            note: None,
        },
    )
    .await?;
    for (qty, price, vat) in lines {
        invoices::add_line(
            ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d(qty),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: (*vat).into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

fn paying(invoice: &str, amount: &str, on: &str) -> NewPayment {
    NewPayment {
        id: invoice.into(),
        paid_on: on.into(),
        amount: d(amount),
        method: "transfer".into(),
        reference: Some("Bank 4512".into()),
    }
}

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

fn refused_with(result: Result<()>, code: &str) {
    match result {
        Ok(()) => panic!("expected {code}, but the write went through"),
        Err(err) => assert!(
            err.code == code || format!("{err:?}").contains(code),
            "expected {code}, got {err:?}"
        ),
    }
}

/// What is open as the database works it out: the invoice's `owed`, which its
/// rules and the overdue alerts read, never below nought.
async fn database_open(handle: &Handle, invoice: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "LET $owed = (SELECT VALUE owed FROM type::record('invoice', $id))[0];
             RETURN IF $owed > 0dec THEN $owed ELSE 0dec END;",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let open: Option<Decimal> = response.take(1).map_err(AppError::from)?;
    Ok(open.expect("an amount"))
}

/// A payment is taken only against an issued invoice and never above what is
/// open; open, partly paid and paid follow from it; it is never changed or
/// deleted, and an invoice with one is not cancelled until it is voided.
// invariant 375
#[tokio::test]
async fn a_payment_never_takes_more_than_is_open_and_is_voided_never_deleted() -> Result<()> {
    let world = ready().await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    controls(
        &world.ctx,
        &draft.row.id,
        &[("issue", true), ("cancel", false)],
    )
    .await?;
    let err = collections::record_payment(&world.ctx, paying(&draft.row.id, "10", "2026-09-30"))
        .await
        .expect_err("a draft is not paid");
    assert_eq!(err.code, "invoice.not_issued");

    let invoice = issued(&world.ctx, &world.customer, 30, &[("1", "1000", "KDV20")]).await?;
    assert_eq!(invoice.gross, d("1200.00"));
    assert_eq!(invoice.open, d("1200.00"));
    assert_eq!(invoice.payment_state, "open");
    controls(
        &world.ctx,
        &invoice.row.id,
        &[
            ("issue", false),
            ("cancel", true),
            ("start_return", true),
            ("debit_note", true),
        ],
    )
    .await?;
    assert!(invoice.payable);
    for (amount, on, code) in [
        ("0", "2026-09-30", "invoice.amount_must_be_positive"),
        ("1200.01", "2026-09-30", "invoice.pays_more_than_open"),
        ("10.001", "2026-09-30", "invoice.amount_places"),
        ("10", "2026-10-01", "invoice.paid_in_the_future"),
        ("10", "30.09.2026", "invoice.not_a_day"),
    ] {
        let err = collections::record_payment(&world.ctx, paying(&invoice.row.id, amount, on))
            .await
            .expect_err(code);
        assert_eq!(err.code, code, "{amount} on {on}");
    }
    let mut barter = paying(&invoice.row.id, "10", "2026-09-30");
    barter.method = "barter".into();
    let err = collections::record_payment(&world.ctx, barter)
        .await
        .expect_err("no such way");
    assert_eq!(err.code, "invoice.no_such_method");

    let first =
        collections::record_payment(&world.ctx, paying(&invoice.row.id, "500", "2026-09-29"))
            .await?;
    assert!(first.live);
    controls(&world.ctx, &invoice.row.id, &[("cancel", false)]).await?;
    assert_eq!(first.invoice_number, invoice.row.number);
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("700.00"));
    assert_eq!(now.paid, d("500.00"));
    assert_eq!(now.payment_state, "partly_paid");
    assert_eq!(
        database_open(&world.handle, &invoice.row.id).await?,
        d("700")
    );
    let second =
        collections::record_payment(&world.ctx, paying(&invoice.row.id, "700", "2026-09-30"))
            .await?;
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("0.00"));
    assert_eq!(now.payment_state, "paid");
    assert!(!now.payable);
    let err = collections::record_payment(&world.ctx, paying(&invoice.row.id, "1", "2026-09-30"))
        .await
        .expect_err("nothing is open");
    assert_eq!(err.code, "invoice.pays_more_than_open");

    // Straight to the database: no more than is open, never deleted.
    refused_with(
        direct(
            &world.handle,
            "CREATE invoice_payment SET invoice = type::record('invoice', $id),
                 paid_on = '2026-09-30', amount = 1dec, method = 'cash',
                 created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            &invoice.row.id,
        )
        .await,
        "invoice.pays_more_than_open",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('invoice_payment', $id)",
            &second.id,
        )
        .await,
        "invoice.payment_kept",
    );
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice_payment', $id) SET version = version + 1",
            &second.id,
        )
        .await,
        "invoice.void_needs_a_reason",
    );

    // Not cancelled under a payment, by the action or by a write.
    let err = invoices::cancel(
        &world.ctx,
        At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await
    .expect_err("paid");
    assert_eq!(err.code, "invoice.has_payments");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET state = 'cancelled', version = version + 1",
            &invoice.row.id,
        )
        .await,
        "invoice.has_payments",
    );

    let err = collections::void_payment(
        &world.ctx,
        Voiding {
            id: second.id.clone(),
            version: second.version,
            void_reason: Some("  ".into()),
        },
    )
    .await
    .expect_err("no reason");
    assert_eq!(err.code, "invoice.void_needs_a_reason");
    let voided = collections::void_payment(
        &world.ctx,
        Voiding {
            id: second.id.clone(),
            version: second.version,
            void_reason: Some("Recorded on the wrong invoice".into()),
        },
    )
    .await?;
    assert!(!voided.live);
    assert_eq!(voided.voided_by.as_deref(), Some("owner@example.com"));
    assert_eq!(voided.amount, d("700"), "the row stays as it was");
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("700.00"));
    assert_eq!(now.payments.len(), 2);
    let err = collections::void_payment(
        &world.ctx,
        Voiding {
            id: voided.id.clone(),
            version: voided.version,
            void_reason: Some("Again".into()),
        },
    )
    .await
    .expect_err("voided once");
    assert_eq!(err.code, "invoice.already_voided");
    Ok(())
}

/// The receivables list shows what is still open and hides a paid invoice
/// unless asked; drafts and cancelled invoices are owed nothing.
// invariant 374
// invariant 376
#[tokio::test]
async fn the_open_list_hides_what_is_paid_and_never_shows_a_draft() -> Result<()> {
    let world = ready().await?;
    let open = issued(&world.ctx, &world.customer, 30, &[("1", "100", "KDV20")]).await?;
    let paid = issued(&world.ctx, &world.customer, 30, &[("1", "50", "KDV20")]).await?;
    collections::record_payment(&world.ctx, paying(&paid.row.id, "60", "2026-09-30")).await?;
    let cancelled = issued(&world.ctx, &world.other, 30, &[("1", "70", "KDV20")]).await?;
    invoices::cancel(
        &world.ctx,
        At {
            id: cancelled.row.id.clone(),
            version: cancelled.row.version,
        },
    )
    .await?;
    invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.other.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let ids = |rows: &[xlarge_module_invoice::model::Receivable]| {
        rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>()
    };
    let shown = collections::receivables(&world.ctx, ReceivableFilter::default(), None).await?;
    assert_eq!(ids(&shown.rows), std::slice::from_ref(&open.row.id));
    assert_eq!(shown.rows[0].open, d("120.00"));
    let every = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?;
    let mut expected = vec![open.row.id.clone(), paid.row.id.clone()];
    expected.sort();
    let mut found = ids(&every.rows);
    found.sort();
    assert_eq!(
        found, expected,
        "issued ones only, paid included when asked"
    );
    let searched = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        Some("ear2026000000002"),
    )
    .await?;
    assert_eq!(ids(&searched.rows), std::slice::from_ref(&paid.row.id));
    Ok(())
}

/// Each customer's open amount by how long past due, net of what was paid,
/// the total the sum of the buckets, one row per customer and currency.
// invariant 373
// invariant 377
#[tokio::test]
async fn the_aging_puts_what_is_open_in_its_bucket() -> Result<()> {
    let world = ready().await?;
    // Written on earlier days with no terms: due the day each was written.
    for (instant, price) in [
        ("2026-06-01T09:00:00Z", "100"),
        ("2026-07-15T09:00:00Z", "200"),
        ("2026-08-20T09:00:00Z", "300"),
        ("2026-09-20T09:00:00Z", "400"),
    ] {
        let then = on(&world, instant).await?;
        issued(&then, &world.customer, 0, &[("1", price, "KDV0")]).await?;
    }
    let not_due = issued(&world.ctx, &world.customer, 30, &[("1", "500", "KDV0")]).await?;
    collections::record_payment(&world.ctx, paying(&not_due.row.id, "125", "2026-09-30")).await?;
    issued(&world.ctx, &world.other, 0, &[("1", "10", "KDV0")]).await?;

    let aged = collections::aging(&world.ctx).await?;
    assert_eq!(aged.rows.len(), 2);
    let deniz = aged
        .rows
        .iter()
        .find(|row| row.customer_name == "Deniz Su")
        .expect("Deniz Su");
    assert_eq!(deniz.over_90, d("100.00"), "due 1 June, 121 days");
    assert_eq!(deniz.days_61_90, d("200.00"), "due 15 July, 77 days");
    assert_eq!(deniz.days_31_60, d("300.00"), "due 20 August, 41 days");
    assert_eq!(deniz.days_1_30, d("400.00"), "due 20 September, 10 days");
    assert_eq!(deniz.not_due, d("375.00"), "500 less what was paid");
    assert_eq!(
        deniz.total,
        deniz.not_due + deniz.days_1_30 + deniz.days_31_60 + deniz.days_61_90 + deniz.over_90
    );
    assert_eq!(deniz.credit, d("0"));
    let mavi = aged
        .rows
        .iter()
        .find(|row| row.customer_name == "Mavi Gida")
        .expect("Mavi Gida");
    assert_eq!(mavi.not_due, d("10.00"), "due today is not yet overdue");
    Ok(())
}

/// An invoice keeps the name it was written with (385), so a customer renamed
/// between two of them is still one row, and two of one name are two.
#[tokio::test]
async fn the_aging_goes_by_the_customer_and_not_by_the_name() -> Result<()> {
    let world = ready().await?;
    issued(&world.ctx, &world.customer, 0, &[("1", "100", "KDV0")]).await?;
    let kept = xlarge_module_partners::actions::get(&world.handle, &world.customer).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &world.customer,
        serde_json::from_value(json!({ "version": kept.version, "name": "Mavi Gida" }))
            .expect("a change"),
    )
    .await?;
    issued(&world.ctx, &world.customer, 0, &[("1", "40", "KDV0")]).await?;
    issued(&world.ctx, &world.other, 0, &[("1", "10", "KDV0")]).await?;

    let aged = collections::aging(&world.ctx).await?;
    let mut open: Vec<(&str, &str, Decimal)> = aged
        .rows
        .iter()
        .map(|row| (row.id.as_str(), row.customer_name.as_str(), row.total))
        .collect();
    open.sort_by_key(|(_, _, total)| *total);
    assert_eq!(
        open,
        [
            (world.other.as_str(), "Mavi Gida", d("10.00")),
            (world.customer.as_str(), "Mavi Gida", d("140.00")),
        ]
    );
    Ok(())
}

/// The overdue rule tells the managers about an invoice still open past its
/// due day, once; the escalation tells the owner after thirty days, as
/// danger; a paid invoice is nobody's news.
#[tokio::test]
async fn the_overdue_alert_tells_the_managers_and_then_the_owner() -> Result<()> {
    let world = ready().await?;
    let then = on(&world, "2026-08-01T09:00:00Z").await?;
    let late = issued(&then, &world.customer, 0, &[("1", "100", "KDV20")]).await?;
    let recent = on(&world, "2026-09-20T09:00:00Z").await?;
    let lately = issued(&recent, &world.customer, 0, &[("1", "100", "KDV20")]).await?;
    let settled = issued(&then, &world.other, 0, &[("1", "100", "KDV20")]).await?;
    collections::record_payment(&world.ctx, paying(&settled.row.id, "120", "2026-09-30")).await?;

    let first = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(first.broken, 0, "every rule ran");
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT code, role, level, params.number AS number FROM notification
             WHERE string::starts_with(code, 'invoice.') ORDER BY code, number",
        )
        .await
        .map_err(AppError::from)?;
    let told: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let said: Vec<(String, String, String, String)> = told
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap_or("").to_string(),
                row["role"].as_str().unwrap_or("").to_string(),
                row["level"].as_str().unwrap_or("").to_string(),
                row["number"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    let number = |invoice: &Invoice| invoice.row.number.clone().expect("a number");
    assert_eq!(
        said,
        [
            (
                "invoice.alert.overdue".into(),
                "manager".into(),
                "warning".into(),
                number(&late)
            ),
            (
                "invoice.alert.overdue".into(),
                "manager".into(),
                "warning".into(),
                number(&lately)
            ),
            (
                "invoice.alert.overdue_escalated".into(),
                "owner".into(),
                "danger".into(),
                number(&late)
            ),
        ]
    );
    let again = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(again.raised, 0, "once per invoice");
    Ok(())
}

/// A return comes with its document: the customer's own return invoice, once
/// per customer, or the workspace's expense voucher or return form from its
/// series. It never takes back more than was invoiced, lowers what is open,
/// is never changed, and voided it stops counting.
#[tokio::test]
async fn a_return_comes_with_its_document_and_lowers_what_is_open() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(
        &world.ctx,
        &world.customer,
        30,
        &[("2", "100", "KDV20"), ("1", "50", "KDV10")],
    )
    .await?;
    assert_eq!(invoice.gross, d("295.00"));
    let starting = |kind: &str, number: Option<&str>| NewReturn {
        id: invoice.row.id.clone(),
        document_kind: kind.into(),
        document_number: number.map(str::to_string),
        document_on: "2026-09-30".into(),
        note: None,
    };
    let err = collections::start_return(&world.ctx, starting("return_invoice", Some("ABC123")))
        .await
        .expect_err("not an invoice number");
    assert_eq!(err.code, "invoice.not_an_invoice_number");
    let err = collections::start_return(&world.ctx, starting("credit_note", None))
        .await
        .expect_err("no such document");
    assert_eq!(err.code, "invoice.no_such_document_kind");
    let theirs = collections::start_return(
        &world.ctx,
        starting("return_invoice", Some("abc2026000000012")),
    )
    .await?;
    assert_eq!(theirs.row.document_number, "ABC2026000000012");
    controls(&world.ctx, &invoice.row.id, &[("cancel", false)]).await?;
    assert!(!theirs.printable);
    let err = collections::start_return(
        &world.ctx,
        starting("return_invoice", Some("ABC2026000000012")),
    )
    .await
    .expect_err("one customer's number once");
    assert_eq!(err.code, "invoice.return_recorded");
    let voucher = collections::start_return(&world.ctx, starting("expense_voucher", None)).await?;
    assert_eq!(voucher.row.document_number, "GP-2026-0001");
    assert!(voucher.printable);
    let form = collections::start_return(&world.ctx, starting("return_form", None)).await?;
    assert_eq!(form.row.document_number, "IAF-2026-0001");

    let adding = |id: &str, position: i64, qty: &str| NewReturnLine {
        id: id.into(),
        position,
        qty: d(qty),
    };
    let line = collections::add_return_line(&world.ctx, adding(&theirs.row.id, 1, "1")).await?;
    assert_eq!(line.gross, d("120.00"));
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.returned, d("120.00"));
    assert_eq!(now.open, d("175.00"));
    assert_eq!(
        database_open(&world.handle, &invoice.row.id).await?,
        d("175")
    );
    for (id, position, qty, code) in [
        (
            &voucher.row.id,
            1,
            "1.5",
            "invoice.returns_more_than_invoiced",
        ),
        (&voucher.row.id, 3, "1", "invoice.no_such_line"),
        (&voucher.row.id, 1, "0", "invoice.quantity_must_be_positive"),
        (&theirs.row.id, 1, "1", "invoice.line_already_returned"),
    ] {
        let err = collections::add_return_line(&world.ctx, adding(id, position, qty))
            .await
            .expect_err(code);
        assert_eq!(err.code, code);
    }
    let back = collections::get_return(&world.handle, &voucher.row.id).await?;
    let first = &back.invoice_lines[0];
    assert_eq!(
        (first.invoiced, first.returned, first.left),
        (d("2"), d("1"), d("1"))
    );
    // Straight to the database: never more of a line than was invoiced.
    refused_with(
        direct(
            &world.handle,
            "CREATE invoice_return_line SET document = type::record('invoice_return', $id),
                 invoice = (type::record('invoice_return', $id)).invoice,
                 line = (SELECT VALUE id FROM invoice_line
                         WHERE invoice = (type::record('invoice_return', $id)).invoice
                           AND position = 1)[0],
                 qty = 2dec",
            &form.row.id,
        )
        .await,
        "invoice.returns_more_than_invoiced",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE invoice_return_line WHERE document = type::record('invoice_return', $id)",
            &theirs.row.id,
        )
        .await,
        "invoice.return_kept",
    );

    let voided = collections::void_return(
        &world.ctx,
        Voiding {
            id: theirs.row.id.clone(),
            version: theirs.row.version,
            void_reason: Some("Recorded against the wrong invoice".into()),
        },
    )
    .await?;
    assert!(!voided.row.live);
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("295.00"), "a voided return counts for nothing");
    let err = collections::add_return_line(&world.ctx, adding(&theirs.row.id, 2, "1"))
        .await
        .expect_err("voided");
    assert_eq!(err.code, "invoice.already_voided");
    // With it voided, the same customer's number may be recorded again.
    collections::start_return(
        &world.ctx,
        starting("return_invoice", Some("ABC2026000000012")),
    )
    .await?;
    Ok(())
}

/// The company's rule: a part returned of an invoice already paid
/// in full leaves nothing open — never below nought — and the rest is the
/// customer's credit, shown apart on the receivables screen and in the aging.
#[tokio::test]
async fn a_part_returned_of_a_paid_invoice_is_the_customer_s_credit() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(&world.ctx, &world.customer, 30, &[("2", "100", "KDV20")]).await?;
    collections::record_payment(&world.ctx, paying(&invoice.row.id, "240", "2026-09-30")).await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    let now = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(now.open, d("0.00"), "never below nought");
    assert_eq!(now.credit, d("120.00"));
    assert_eq!(now.payment_state, "paid");
    assert_eq!(database_open(&world.handle, &invoice.row.id).await?, d("0"));
    let err = collections::record_payment(&world.ctx, paying(&invoice.row.id, "1", "2026-09-30"))
        .await
        .expect_err("nothing open");
    assert_eq!(err.code, "invoice.pays_more_than_open");

    let open = collections::receivables(&world.ctx, ReceivableFilter::default(), None).await?;
    assert!(
        open.rows.is_empty(),
        "nothing open, nothing on the open list"
    );
    let credits = collections::credits(&world.ctx).await?;
    assert_eq!(credits.rows.len(), 1);
    assert_eq!(credits.rows[0].credit, d("120.00"));
    assert_eq!(
        credits.rows[0].invoices,
        invoice.row.number.clone().expect("a number")
    );
    let aged = collections::aging(&world.ctx).await?;
    assert_eq!(aged.rows.len(), 1);
    assert_eq!(aged.rows[0].total, d("0"));
    assert_eq!(aged.rows[0].credit, d("120.00"));
    Ok(())
}

/// A salesperson's month: the invoices issued in it under their name — the
/// order's salesperson, carried onto its invoice, or one named by hand — net
/// of what came back, against their target, with the commission. A draft and
/// a cancelled invoice count for nobody.
#[tokio::test]
async fn a_salesperson_s_month_is_what_was_invoiced_less_what_came_back() -> Result<()> {
    let world = ready().await?;
    let seller = acting(&world.db, &world.handle, "seller@example.com").await?;
    let order = orders::create(
        &seller,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &seller,
        xlarge_module_sales::model::NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("2"),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &seller,
        xlarge_module_sales::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    // The owner writes the invoice; the sale stays the seller's.
    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(draft.row.salesperson.as_deref(), Some("seller@example.com"));
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "expense_voucher".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("0.5"),
        },
    )
    .await?;
    // By hand, named for the seller.
    let hand = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.other.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let err = invoices::update(
        &world.ctx,
        InvoiceChange {
            id: hand.row.id.clone(),
            version: hand.row.version,
            partner: None,
            salesperson: Some(Some("nobody@example.com".into())),
            currency: None,
            payment_days: None,
            note: None,
            registered_export: None,
        },
    )
    .await
    .expect_err("nobody");
    assert_eq!(err.code, "invoice.no_such_person");
    let hand = invoices::update(
        &world.ctx,
        InvoiceChange {
            id: hand.row.id.clone(),
            version: hand.row.version,
            partner: None,
            salesperson: Some(Some("seller@example.com".into())),
            currency: None,
            payment_days: None,
            note: None,
            registered_export: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: hand.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("300"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let hand = invoices::get(&world.handle, &hand.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: hand.row.id.clone(),
            version: hand.row.version,
            rate: None,
        },
    )
    .await?;
    // A draft and a cancelled invoice of the owner's count for nobody.
    let gone = issued(&world.ctx, &world.other, 0, &[("1", "9999", "KDV20")]).await?;
    invoices::cancel(
        &world.ctx,
        At {
            id: gone.row.id.clone(),
            version: gone.row.version,
        },
    )
    .await?;
    targets::set_target(
        &world.ctx,
        NewTarget {
            person: "seller@example.com".into(),
            month: "2026-09".into(),
            amount: d("4000"),
            commission_rate: Some(d("5")),
        },
    )
    .await?;

    let month = collections::invoiced_month(&world.ctx, None).await?;
    assert_eq!(month.month, "2026-09");
    assert_eq!(month.rows.len(), 1, "{:?}", month.rows);
    let row = &month.rows[0];
    assert_eq!(row.person, "seller@example.com");
    assert_eq!(row.name, "Seller");
    assert_eq!(row.invoices, 2);
    // 2 × 1000 less half a visit, and 300 by hand: net, without VAT.
    assert_eq!(row.invoiced, d("1800.00"));
    assert_eq!(row.reached, Some(d("45.0")));
    assert_eq!(row.commission, Some(d("90.00")));
    Ok(())
}

/// A price that already includes the tax, and a document rounded once, are
/// what `owed` and the receivables book call open. The screen, the payment
/// wall and the overdue alert then chase one amount (spec 178).
#[tokio::test]
async fn the_tax_policy_and_the_database_agree() -> Result<()> {
    let world = ready().await?;
    xlarge_module_invoice::tax_engine::set_policy(
        &world.ctx,
        xlarge_module_invoice::tax_engine::PolicyChange {
            price_included: true,
            rounding: "line".into(),
        },
    )
    .await?;
    let included = issued(&world.ctx, &world.customer, 0, &[("1", "120", "KDV20")]).await?;
    // 120 already contains 20 percent. The exclusive reading would be 144.
    assert_eq!(included.net, d("100.00"));
    assert_eq!(included.gross, d("120.00"));
    assert_eq!(included.open, d("120.00"));
    assert_eq!(
        database_open(&world.handle, &included.row.id).await?,
        included.open
    );
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = '604', \
             name = 'half for a policy test', fraction = 0.5dec;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let held_draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: held_draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("120"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: Some("604".into()),
        },
    )
    .await?;
    let held_draft = invoices::get(&world.handle, &held_draft.row.id).await?;
    let held = invoices::issue(
        &world.ctx,
        Issuing {
            id: held_draft.row.id.clone(),
            version: held_draft.row.version,
            rate: None,
        },
    )
    .await?;
    // The customer pays 120 and withholds half of the 20 inside it.
    assert_eq!(held.gross, d("120.00"));
    assert_eq!(held.withheld, d("10.00"));
    assert_eq!(held.open, d("110.00"));
    assert_eq!(database_open(&world.handle, &held.row.id).await?, held.open);
    let err = collections::record_payment(&world.ctx, paying(&held.row.id, "120", "2026-09-30"))
        .await
        .expect_err("the included gross is more than is open once withholding is taken");
    assert_eq!(err.code, "invoice.pays_more_than_open");
    collections::record_payment(&world.ctx, paying(&held.row.id, "110", "2026-09-30")).await?;
    let cleared = invoices::get(&world.handle, &held.row.id).await?;
    assert_eq!(cleared.open, d("0.00"));
    assert_eq!(database_open(&world.handle, &held.row.id).await?, d("0.00"));

    xlarge_module_invoice::tax_engine::set_policy(
        &world.ctx,
        xlarge_module_invoice::tax_engine::PolicyChange {
            price_included: false,
            rounding: "total".into(),
        },
    )
    .await?;
    let drifted = issued(
        &world.ctx,
        &world.customer,
        0,
        &[("1", "1.05", "KDV10"), ("1", "1.05", "KDV10")],
    )
    .await?;
    // Each line alone would round 0.105 to 0.11. Once per document it is 0.21.
    assert_eq!(drifted.vat, d("0.21"));
    assert_eq!(drifted.open, d("2.31"));
    assert_eq!(
        database_open(&world.handle, &drifted.row.id).await?,
        drifted.open
    );
    let book = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?;
    let row = book
        .rows
        .iter()
        .find(|row| row.id == drifted.row.id)
        .expect("the rounded invoice is in the book");
    assert_eq!(row.open, drifted.open);
    assert_eq!(row.gross, drifted.gross);
    Ok(())
}

/// The database's arithmetic — which keeps "never more paid than is open" and
/// asks the overdue question — is the screen's, line for line, half up at the
/// currency's places.
#[tokio::test]
async fn the_database_and_the_screen_agree() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(
        &world.ctx,
        &world.customer,
        0,
        &[
            ("3", "0.335", "KDV20"),
            ("1", "10.005", "KDV20"),
            ("7", "1.11", "KDV10"),
            ("0.333", "2.5", "KDV1"),
            ("12", "19.99", "KDV0"),
        ],
    )
    .await?;
    let discounted = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: discounted.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("3"),
            unit: None,
            unit_price: d("33.33"),
            discount: Some(d("12.5")),
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let discounted = invoices::get(&world.handle, &discounted.row.id).await?;
    for checked in [&invoice, &discounted] {
        let open = database_open(&world.handle, &checked.row.id).await?;
        assert_eq!(open, checked.gross, "{}", checked.row.id);
        assert_eq!(open, checked.open, "{}", checked.row.id);
    }
    Ok(())
}

/// A customer owes the gross less the withheld VAT (spec 163). A payment
/// above that is refused, by the screen and by a direct write. Returning the
/// whole line credits what the customer paid, not the withheld VAT.
#[tokio::test]
async fn withholding_reduces_what_is_open_and_a_payment_above_it_is_refused() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = '604', \
             name = 'half for a test', fraction = 0.5dec;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    let mut line = NewLine {
        id: draft.row.id.clone(),
        product: None,
        description: Some("Analysis".into()),
        qty: d("1"),
        unit: None,
        unit_price: d("100"),
        discount: None,
        vat_code: "KDV20".into(),
        withholding_code: Some("604".into()),
    };
    invoices::add_line(&world.ctx, line.clone()).await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    // 100 plus 20 of VAT, of which the customer withholds half.
    assert_eq!(invoice.gross, d("120.00"));
    assert_eq!(invoice.withheld, d("10.00"));
    assert_eq!(invoice.open, d("110.00"));
    assert_eq!(
        database_open(&world.handle, &invoice.row.id).await?,
        invoice.open
    );
    let err = collections::record_payment(&world.ctx, paying(&invoice.row.id, "120", "2026-09-30"))
        .await
        .expect_err("the gross is more than is open");
    assert_eq!(err.code, "invoice.pays_more_than_open");
    refused_with(
        direct(
            &world.handle,
            "CREATE invoice_payment SET invoice = type::record('invoice', $id),
                 paid_on = '2026-09-30', amount = 120dec, method = 'transfer',
                 created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            &invoice.row.id,
        )
        .await,
        "invoice.pays_more_than_open",
    );
    collections::record_payment(&world.ctx, paying(&invoice.row.id, "110", "2026-09-30")).await?;
    let paid = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(paid.open, d("0.00"));
    assert_eq!(paid.payment_state, "paid");

    line.id = {
        let again = invoices::create(
            &world.ctx,
            NewInvoice {
                partner: world.customer.clone(),
                currency: None,
                payment_days: Some(0),
                note: None,
            },
        )
        .await?;
        again.row.id
    };
    invoices::add_line(&world.ctx, line.clone()).await?;
    let again = invoices::get(&world.handle, &line.id).await?;
    let again = invoices::issue(
        &world.ctx,
        Issuing {
            id: again.row.id.clone(),
            version: again.row.version,
            rate: None,
        },
    )
    .await?;
    let open = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?;
    let row = open
        .rows
        .iter()
        .find(|row| row.id == again.row.id)
        .expect("the invoice is on the receivables");
    assert_eq!(row.gross, d("120.00"));
    assert_eq!(row.withheld, d("10.00"));
    assert_eq!(row.open, d("110.00"));
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: again.row.id.clone(),
            document_kind: "return_invoice".into(),
            document_number: Some("abc2026000000099".into()),
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id,
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    let returned = invoices::get(&world.handle, &again.row.id).await?;
    // The credit is the 110 the customer owed, not the 120 of gross: the
    // withheld 10 was never paid.
    assert_eq!(returned.returned, d("110.00"));
    assert_eq!(returned.open, d("0.00"));
    assert_eq!(returned.credit, d("0.00"));
    assert_eq!(
        database_open(&world.handle, &again.row.id).await?,
        returned.open
    );
    Ok(())
}

async fn still_counting(handle: &Handle, table: &str, id: &str) -> Result<bool> {
    let statement = match table {
        "invoice_payment" => {
            "SELECT voided_at = NONE AS live FROM type::record('invoice_payment', $id)"
        }
        "invoice_return" => {
            "SELECT voided_at = NONE AS live FROM type::record('invoice_return', $id)"
        }
        _ => unreachable!("the two documents this wall covers"),
    };
    let mut response = handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    Ok(rows
        .first()
        .and_then(|row| row["live"].as_bool())
        .unwrap_or(false))
}

/// A payment or a return of another company is not this company's to read
/// or to void. The id alone is not enough: the editor connection would
/// otherwise hand the row over and void it (spec 189).
#[tokio::test]
async fn another_companys_payment_and_return_are_not_ours_to_void() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let seller = identity::get_user(&world.handle, "seller@example.com").await?;
    identity::add_company_member(&world.handle, "south", &seller.id).await?;
    let south = acting(&world.db, &world.handle, "seller@example.com").await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let invoice = issued(&south, &world.customer, 30, &[("1", "100", "KDV20")]).await?;
    let paid =
        collections::record_payment(&south, paying(&invoice.row.id, "10", "2026-09-30")).await?;
    let back = collections::start_return(
        &south,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_invoice".into(),
            document_number: Some("abc2026000000099".into()),
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let hidden = invoices::get(world.ctx.handle(), &invoice.row.id)
        .await
        .expect_err("company the cannot see south");
    assert_eq!(hidden.code, "invoice.no_such_invoice");

    let read = collections::payment(world.ctx.handle(), &paid.id)
        .await
        .expect_err("the payment is south's");
    assert_eq!(read.code, "invoice.no_such_payment");

    let voided = collections::void_payment(
        &world.ctx,
        Voiding {
            id: paid.id.clone(),
            version: paid.version,
            void_reason: Some("Not our invoice".into()),
        },
    )
    .await
    .expect_err("the void is refused");
    assert_eq!(voided.code, "invoice.no_such_payment");
    assert!(
        still_counting(&world.handle, "invoice_payment", &paid.id).await?,
        "south's payment still counts"
    );

    let returned = collections::void_return(
        &world.ctx,
        Voiding {
            id: back.row.id.clone(),
            version: back.row.version,
            void_reason: Some("Not our invoice".into()),
        },
    )
    .await
    .expect_err("the return void is refused");
    assert_eq!(returned.code, "invoice.no_such_return");
    assert!(
        still_counting(&world.handle, "invoice_return", &back.row.id).await?,
        "south's return still counts"
    );
    Ok(())
}

/// The void statement itself refuses, not only the read in front of it. Bank
/// runs this statement inside its own transaction (spec 071). A company this
/// request cannot see must make that first statement fail, and the payment
/// stays live.
#[tokio::test]
async fn the_payment_void_statement_refuses_another_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let seller = identity::get_user(&world.handle, "seller@example.com").await?;
    identity::add_company_member(&world.handle, "south", &seller.id).await?;
    let south = acting(&world.db, &world.handle, "seller@example.com").await?;
    let invoice = issued(&south, &world.customer, 30, &[("1", "100", "KDV20")]).await?;
    let paid =
        collections::record_payment(&south, paying(&invoice.row.id, "10", "2026-09-30")).await?;
    let written =
        xlarge_module_invoice::published::transfer_voided(&south, &paid.id, "Not our invoice")
            .await?;
    let refused = world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .bind("xl_open", false)
        .bind("xl_companies", vec!["the".to_string()])
        .run()
        .await;
    let err = match refused {
        Ok(_) => panic!("the statement voided another company's payment"),
        Err(err) => err,
    };
    assert_eq!(err.code, "invoice.no_such_payment");
    assert!(
        still_counting(&world.handle, "invoice_payment", &paid.id).await?,
        "south's payment still counts"
    );
    Ok(())
}

/// Issue a supplier return invoice (kind = 'return') on `ctx`'s clock, the
/// way `purchase` writes and a person issues one.
async fn issued_supplier_return(
    ctx: &Ctx,
    partner: &str,
    qty: &str,
    unit_price: &str,
    code: &str,
) -> Result<Invoice> {
    let (id, written) = xlarge_module_invoice::published::return_to_supplier(
        ctx,
        xlarge_module_invoice::published::ReturnToSupplier {
            partner: partner.into(),
            currency: "TRY".into(),
            refers_to_number: "SUP2026000000001".into(),
            refers_to_date: "2026-07-15".into(),
            note: Some("Damaged goods".into()),
            lines: vec![xlarge_module_invoice::published::ReturnLine {
                sku: "VISIT".into(),
                description: "Returned stock".into(),
                qty: d(qty),
                unit: None,
                unit_price: d(unit_price),
                vat_code: "KDV20".into(),
                vat_rate: d("20"),
            }],
        },
    )
    .await?;
    ctx.handle()
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .bind("return_code", code.to_string())
        .bind("xl_open", true)
        .bind("xl_companies", Vec::<String>::new())
        .run()
        .await?;
    let draft = invoices::get(ctx.handle(), &id).await?;
    invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// A return to a supplier (kind = 'return') settles supplier payables in the
/// ledger; it is never a customer receivable, never aged, never payable by a
/// customer and never open on the screen or in the database.
#[tokio::test]
async fn a_supplier_return_is_not_a_receivable_or_aged_or_payable() -> Result<()> {
    let world = ready().await?;
    let supplier = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Kuzey Kimya", "kind": "both", "taxNumber": "1111111114",
        }))
        .expect("a supplier"),
    )
    .await?
    .id;
    let then = on(&world, "2026-08-01T09:00:00Z").await?;
    let back = issued_supplier_return(&then, &supplier, "1", "100", "TIA-2026-0001").await?;
    let sale = issued(&then, &world.customer, 30, &[("1", "50", "KDV20")]).await?;

    // Screen and database agree: the document's own gross is 120.00, while
    // what a customer owes on it is nought.
    assert_eq!(back.row.kind, "return");
    controls(
        &then,
        &back.row.id,
        &[("start_return", false), ("debit_note", false)],
    )
    .await?;
    assert_eq!(back.gross, d("120.00"));
    assert_eq!(back.open, d("0.00"), "screen open amount");
    assert_eq!(back.credit, d("0.00"), "screen credit");
    assert!(
        !back.payable,
        "a supplier return is not payable by a customer"
    );
    assert_eq!(
        database_open(&world.handle, &back.row.id).await?,
        d("0.00"),
        "database owed"
    );

    // Receivables (open, all, searched by supplier name or number, and bank's
    // published open list) exclude the supplier return.
    for show in [None, Some("all".into())] {
        let listed = collections::receivables(&world.ctx, ReceivableFilter { show }, None).await?;
        assert_eq!(listed.rows.len(), 1, "only the customer sale");
        assert_eq!(listed.rows[0].id, sale.row.id);
    }
    let by_name = collections::receivables_page(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        xlarge_platform::page::Page {
            query: Some("Kuzey".into()),
            ..Default::default()
        },
    )
    .await?;
    assert!(by_name.rows.is_empty(), "searched by supplier name");
    let number = back.row.number.clone().expect("a number");
    let by_number = collections::receivables_page(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        xlarge_platform::page::Page {
            query: Some(number),
            ..Default::default()
        },
    )
    .await?;
    assert!(by_number.rows.is_empty(), "searched by return number");
    let bank = xlarge_module_invoice::published::open_receivables(&world.ctx).await?;
    assert_eq!(bank.len(), 1);
    assert_eq!(bank[0].id, sale.row.id);

    // Aging and customer credits exclude the supplier return.
    let aged = collections::aging(&world.ctx).await?;
    assert_eq!(aged.rows.len(), 1);
    assert_eq!(aged.rows[0].customer_name, "Deniz Su");
    assert!(collections::credits(&world.ctx).await?.rows.is_empty());

    // Customer portal and pay link see nothing to collect from the supplier.
    let portal =
        xlarge_module_invoice::published::issued_for_customer(&world.handle, &supplier).await?;
    assert!(
        portal.is_empty(),
        "a supplier return does not appear in the customer portal"
    );
    let to_pay =
        xlarge_module_invoice::published::invoice_to_pay(&world.handle, &back.row.id).await?;
    assert_eq!(to_pay.open, d("0.00"));

    // Customer payments and customer returns against a supplier return are
    // refused both by the actions and directly in the database.
    let err = collections::record_payment(&world.ctx, paying(&back.row.id, "10", "2026-09-30"))
        .await
        .expect_err("payment on supplier return");
    assert_eq!(err.code, "invoice.return_is_not_a_receivable");
    let err = direct(
        &world.handle,
        "CREATE invoice_payment SET invoice = type::record('invoice', $id),
             paid_on = '2026-09-30', amount = 10dec, method = 'transfer',
             created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
        &back.row.id,
    )
    .await
    .expect_err("direct payment on supplier return");
    assert_eq!(err.code, "invoice.return_is_not_a_receivable");

    let err = collections::start_return(
        &world.ctx,
        NewReturn {
            id: back.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await
    .expect_err("customer return on supplier return");
    assert_eq!(err.code, "invoice.return_is_not_a_receivable");
    let err = direct(
        &world.handle,
        "CREATE invoice_return SET invoice = type::record('invoice', $id),
             partner = type::record('invoice', $id).partner,
             kind = 'return_form', number = 'IAF-2026-0001',
             document_on = '2026-09-30',
             created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
        &back.row.id,
    )
    .await
    .expect_err("direct customer return on supplier return");
    assert_eq!(err.code, "invoice.return_is_not_a_receivable");

    // The ledger still posts the supplier return under its own supplier profile.
    let posted = xlarge_module_invoice::published::to_post(&world.ctx, "Europe/Istanbul").await?;
    let entry = posted
        .iter()
        .find(|entry| entry.document == format!("invoice:{}", back.row.id))
        .expect("supplier return is posted");
    assert_eq!(entry.profile, "return.supplier");
    assert_eq!(
        (entry.net, entry.vat, entry.gross),
        (d("100.00"), d("20.00"), d("120.00"))
    );
    Ok(())
}

/// A supplier return past its due day raises neither the overdue alert nor its
/// thirty-day escalation — including on a workspace whose alert rules were
/// seeded before the rule query named the kind, because `owed` itself is zero.
#[tokio::test]
async fn a_supplier_return_raises_no_overdue_alert() -> Result<()> {
    let world = ready().await?;
    let supplier = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Kuzey Kimya", "kind": "supplier", "taxNumber": "1111111114",
        }))
        .expect("a supplier"),
    )
    .await?
    .id;
    let then = on(&world, "2026-08-01T09:00:00Z").await?;
    let _back = issued_supplier_return(&then, &supplier, "1", "100", "TIA-2026-0001").await?;

    let first = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(first.broken, 0, "every rule ran");
    let count_alerts = async || -> Result<i64> {
        let mut response = world
            .handle
            .conn()
            .query(
                "RETURN count(SELECT id FROM notification
                  WHERE string::starts_with(code, 'invoice.alert.overdue'));",
            )
            .await
            .map_err(AppError::from)?;
        let n: Option<i64> = response.take(0).map_err(AppError::from)?;
        Ok(n.unwrap_or(0))
    };
    assert_eq!(count_alerts().await?, 0, "no overdue alert for a return");

    // Simulate an older workspace whose stored alert rules still ask only
    // `state = 'issued'` and `owed > 0dec` without naming `kind`.
    world
        .handle
        .conn()
        .query(
            "UPDATE alert_rule:`invoice.overdue` SET query =
                 'SELECT record::id(id) AS id, number, customer_name AS customer, due_on AS dueOn FROM invoice WHERE state = \\'issued\\' AND due_on < $today AND owed > 0dec';
             UPDATE alert_rule:`invoice.overdue_escalated` SET query =
                 'SELECT record::id(id) AS id, number, customer_name AS customer, due_on AS dueOn FROM invoice WHERE state = \\'issued\\' AND due_on < time::format(<datetime> ($today + \\'T00:00:00Z\\') - 30d, \\'%Y-%m-%d\\') AND owed > 0dec';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let second = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(second.broken, 0, "legacy rules still run");
    assert_eq!(
        count_alerts().await?,
        0,
        "owed is zero, so older workspaces do not alert either"
    );
    Ok(())
}

/// Returning goods to a supplier is not a sale: it adds nothing to a
/// salesperson's invoiced month, target attainment or commission.
#[tokio::test]
async fn a_supplier_return_earns_no_monthly_sales_or_commission() -> Result<()> {
    let world = ready().await?;
    let supplier = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Kuzey Kimya", "kind": "supplier", "taxNumber": "1111111114",
        }))
        .expect("a supplier"),
    )
    .await?
    .id;
    targets::set_target(
        &world.ctx,
        NewTarget {
            person: "seller@example.com".into(),
            month: "2026-09".into(),
            amount: d("1000"),
            commission_rate: Some(d("10")),
        },
    )
    .await?;
    let seller = acting(&world.db, &world.handle, "seller@example.com").await?;
    let _back = issued_supplier_return(&seller, &supplier, "5", "100", "TIA-2026-0001").await?;
    let _sale = issued(&seller, &world.customer, 30, &[("2", "100", "KDV20")]).await?;
    // Owner issues ONLY a supplier return and no sales: must not appear at all.
    let _owner_back =
        issued_supplier_return(&world.ctx, &supplier, "3", "100", "TIA-2026-0002").await?;

    let month = collections::invoiced_month(&world.ctx, Some("2026-09")).await?;
    assert_eq!(
        month.rows.len(),
        1,
        "owner with only a supplier return is absent"
    );
    let row = &month.rows[0];
    assert_eq!(row.person, "seller@example.com");
    assert_eq!(row.invoices, 1, "only the customer sale counts");
    assert_eq!(row.invoiced, d("200.00"), "supplier return net is excluded");
    assert_eq!(row.reached, Some(d("20.0")));
    assert_eq!(row.commission, Some(d("20.00")));
    Ok(())
}

#[tokio::test]
async fn late_documents_date_return_forms_by_document() -> Result<()> {
    let world = ready().await?;
    let invoice = issued(&world.ctx, &world.customer, 30, &[("1", "100", "KDV20")]).await?;
    let form = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id,
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2025-12-31".into(),
            note: None,
        },
    )
    .await?;
    assert_eq!(form.row.document_number, "IAF-2025-0001");
    Ok(())
}

#[tokio::test]
async fn an_unknown_payment_has_no_invoice_to_look_up() -> Result<()> {
    let world = ready().await?;
    let error = collections::payment(world.ctx.handle(), "missing")
        .await
        .unwrap_err();
    assert_eq!(error.code, "invoice.no_such_payment");
    Ok(())
}
