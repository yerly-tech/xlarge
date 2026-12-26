//! Payment terms on an invoice (spec 178, A5). Net 30, 2/10 net 30, and
//! installments by percentage and days. The due day is the latest installment,
//! from the draft day until issue and the issue day thereafter. Amounts are whole minor units, and
//! the remainder is on the latest installment. Applying a term again replaces
//! the copied lines.

use rust_decimal::Decimal;
use xlarge_module_invoice::model::{
    ApplyPaymentTerm, Invoice, Issuing, NewInvoice, NewLine, NewPaymentTerm, PaymentInstallment,
};
use xlarge_module_invoice::{invoices, terms};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn part(percent: &str, days: i64) -> PaymentInstallment {
    PaymentInstallment {
        percent: d(percent),
        days,
    }
}

async fn ready() -> Result<(Handle, Ctx, String)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    crate::filing::untaxed(&ctx, &customer).await?;
    Ok((handle, ctx, customer))
}

async fn draft(ctx: &Ctx, customer: &str, price: &str) -> Result<Invoice> {
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: customer.into(),
            currency: None,
            payment_days: None,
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
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: "KDV0".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::get(ctx.handle(), &draft.row.id).await
}

async fn copied(handle: &Handle, invoice: &str) -> Result<usize> {
    let mut found = handle
        .conn()
        .query(
            "SELECT count() AS n FROM invoice_payment_line
             WHERE invoice = type::record('invoice', $id) GROUP ALL",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.first().and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}

#[tokio::test]
async fn a_term_sets_the_due_day_and_a_second_apply_does_not_add_lines() -> Result<()> {
    let (handle, ctx, customer) = ready().await?;
    let invoice = draft(&ctx, &customer, "10.01").await?;
    let net = terms::save(
        &ctx,
        NewPaymentTerm {
            name: "Net 30".into(),
            discount_percent: None,
            discount_days: None,
            lines: vec![part("100", 30)],
        },
    )
    .await?;
    let applied = terms::apply(
        &ctx,
        ApplyPaymentTerm {
            id: invoice.row.id.clone(),
            term: net.id.clone(),
            version: invoice.row.version,
        },
    )
    .await?;
    assert_eq!(applied.row.due_on, "2026-10-30");
    assert_eq!(applied.row.payment_days, 30);
    let terms = applied.terms.expect("a schedule");
    assert_eq!(terms.name, "Net 30");
    assert_eq!(terms.lines.len(), 1);
    assert_eq!(terms.lines[0].amount, d("10.01"));
    assert_eq!(terms.lines[0].due_on, "2026-10-30");
    assert!(terms.discount.is_none());

    let early = terms::save(
        &ctx,
        NewPaymentTerm {
            name: "2/10 net 30".into(),
            discount_percent: Some(d("2")),
            discount_days: Some(10),
            lines: vec![part("100", 30)],
        },
    )
    .await?;
    let applied = terms::apply(
        &ctx,
        ApplyPaymentTerm {
            id: invoice.row.id.clone(),
            term: early.id,
            version: applied.row.version,
        },
    )
    .await?;
    let terms = applied.terms.expect("a discount");
    let discount = terms.discount.expect("2 percent");
    assert_eq!(discount.until, "2026-10-10");
    assert_eq!(discount.amount, d("0.20"));
    assert_eq!(applied.row.due_on, "2026-10-30");
    assert_eq!(terms.lines[0].amount, d("10.01"));

    let split = terms::save(
        &ctx,
        NewPaymentTerm {
            name: "Half and half".into(),
            discount_percent: None,
            discount_days: None,
            lines: vec![part("50", 30), part("50", 0)],
        },
    )
    .await?;
    let applied = terms::apply(
        &ctx,
        ApplyPaymentTerm {
            id: invoice.row.id.clone(),
            term: split.id.clone(),
            version: applied.row.version,
        },
    )
    .await?;
    let again = terms::apply(
        &ctx,
        ApplyPaymentTerm {
            id: invoice.row.id.clone(),
            term: split.id,
            version: applied.row.version,
        },
    )
    .await?;
    assert_eq!(copied(&handle, &invoice.row.id).await?, 2);
    let terms = again.terms.expect("installments");
    assert_eq!(terms.lines[0].due_on, "2026-10-30");
    assert_eq!(terms.lines[0].amount, d("5.01"));
    assert_eq!(terms.lines[1].due_on, "2026-09-30");
    assert_eq!(terms.lines[1].amount, d("5.00"));
    assert_eq!(again.row.due_on, "2026-10-30");

    // A new line changes what is owed, so the amounts are worked out again.
    // The due days stay the ones the term named.
    invoices::add_line(
        &ctx,
        NewLine {
            id: invoice.row.id.clone(),
            product: None,
            description: Some("Extra".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("0.01"),
            discount: None,
            vat_code: "KDV0".into(),
            withholding_code: None,
        },
    )
    .await?;
    let grown = invoices::get(&handle, &invoice.row.id).await?;
    let terms = grown.terms.expect("still the term");
    assert_eq!(terms.lines[0].amount + terms.lines[1].amount, d("10.02"));
    assert_eq!(terms.lines[0].due_on, "2026-10-30");
    assert_eq!(grown.row.due_on, "2026-10-30");

    let err = terms::save(
        &ctx,
        NewPaymentTerm {
            name: "Short".into(),
            discount_percent: None,
            discount_days: None,
            lines: vec![part("40", 0), part("40", 30)],
        },
    )
    .await
    .expect_err("not a hundred");
    assert_eq!(err.code, "invoice.payment_term_lines");

    let issued = invoices::issue(
        &ctx,
        Issuing {
            id: grown.row.id,
            version: grown.row.version,
            rate: None,
        },
    )
    .await?;
    let err = terms::apply(
        &ctx,
        ApplyPaymentTerm {
            id: issued.row.id,
            term: net.id,
            version: issued.row.version,
        },
    )
    .await
    .expect_err("issued");
    assert_eq!(err.code, "invoice.frozen");
    Ok(())
}
