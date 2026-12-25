//! What is owed, returned and booked follows the invoice's own arithmetic:
//! a price that includes the VAT, a loyalty
//! discount and a formula tax are the same amounts on the invoice screen, in
//! the database's `owed`, in the receivables book and the aging, on a return
//! and in what is posted.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{
    Invoice, Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine, ReceivableFilter,
};
use xlarge_module_invoice::{collections, invoices, published, tax_engine};
use xlarge_module_tax::model::NewRecord;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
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
    xlarge_module_invoice::seed(&handle).await?;
    for module in ["partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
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
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = '604', name = 'half, for a test',
                 fraction = 0.5dec;",
        )
        .await?
        .check()?;
    crate::filing::seller(&ctx).await?;
    crate::filing::untaxed(&ctx, &customer).await?;
    Ok(World {
        handle,
        ctx,
        customer,
    })
}

/// A sale rate of 20 per cent whose amount is a formula instead.
async fn formula_rate(handle: &Handle, code: &str, formula: &str) -> Result<()> {
    xlarge_module_tax::actions::create(
        handle,
        NewRecord {
            code: code.into(),
            name: code.into(),
            rate: d("20"),
            side: "sale".into(),
            declaration_tag: None,
            formula: Some(formula.into()),
        },
    )
    .await?;
    Ok(())
}

/// A draft of one line: qty, price, VAT code, a withholding code and a
/// loyalty share in kurus.
async fn draft(
    world: &World,
    qty: &str,
    price: &str,
    vat: &str,
    withholding: Option<&str>,
    loyalty: i64,
) -> Result<Invoice> {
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
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d(qty),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: vat.into(),
            withholding_code: withholding.map(str::to_string),
        },
    )
    .await?;
    if loyalty > 0 {
        // The share an order's loyalty discount leaves on its invoice line
        // (spec 200), written on the draft as `from_order` writes it.
        world
            .handle
            .conn()
            .query(
                "UPDATE invoice_line SET loyalty_discount = $loyalty
                 WHERE invoice = type::record('invoice', $id)",
            )
            .bind(("id", draft.row.id.clone()))
            .bind(("loyalty", loyalty))
            .await?
            .check()?;
    }
    invoices::get(&world.handle, &draft.row.id).await
}

async fn issue(world: &World, draft: &Invoice) -> Result<Invoice> {
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

fn paying(invoice: &str, amount: &str) -> NewPayment {
    NewPayment {
        id: invoice.into(),
        paid_on: "2026-09-30".into(),
        amount: d(amount),
        method: "transfer".into(),
        reference: None,
    }
}

/// The database's `owed` and `total` of one invoice, as stored rules and
/// alerts read them.
async fn database(handle: &Handle, invoice: &str) -> Result<(Decimal, Decimal)> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE owed FROM type::record('invoice', $id);
             SELECT VALUE total FROM type::record('invoice', $id);",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let owed: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    let total: Option<Decimal> = response.take(1).map_err(AppError::from)?;
    Ok((owed.expect("owed"), total.expect("total")))
}

async fn book_row(
    world: &World,
    invoice: &str,
) -> Result<xlarge_module_invoice::model::Receivable> {
    let book = collections::receivables(
        &world.ctx,
        ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?;
    Ok(book
        .rows
        .into_iter()
        .find(|row| row.id == invoice)
        .expect("the invoice is in the book"))
}

/// A return of one item of a price that already includes the VAT is that
/// price, on the voucher, in the book, in the database and in what is posted.
#[tokio::test]
async fn a_return_under_an_included_price_is_the_price_paid() -> Result<()> {
    let world = ready().await?;
    tax_engine::set_policy(
        &world.ctx,
        tax_engine::PolicyChange {
            price_included: true,
            rounding: "line".into(),
        },
    )
    .await?;
    let sold = issue(&world, &draft(&world, "2", "120", "KDV20", None, 0).await?).await?;
    assert_eq!(sold.gross, d("240.00"));
    let voucher = collections::start_return(
        &world.ctx,
        NewReturn {
            id: sold.row.id.clone(),
            document_kind: "expense_voucher".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let line = collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: voucher.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    assert_eq!(
        (line.net, line.vat, line.gross),
        (d("100.00"), d("20.00"), d("120.00"))
    );
    let back = collections::get_return(&world.handle, &voucher.row.id).await?;
    assert_eq!(back.gross, d("120.00"), "the voucher");
    let now = invoices::get(&world.handle, &sold.row.id).await?;
    assert_eq!((now.returned, now.open), (d("120.00"), d("120.00")));
    let row = book_row(&world, &sold.row.id).await?;
    assert_eq!(
        (row.returned, row.open),
        (d("120.00"), d("120.00")),
        "the book"
    );
    assert_eq!(
        database(&world.handle, &sold.row.id).await?,
        (d("120.00"), d("120.00")),
        "owed and total"
    );
    let posted = published::to_post(&world.handle, "Europe/Istanbul").await?;
    let entry = posted
        .iter()
        .find(|entry| entry.document == format!("return:{}", voucher.row.id))
        .expect("the return is posted");
    assert_eq!(
        (entry.net, entry.vat, entry.gross),
        (d("100.00"), d("20.00"), d("120.00"))
    );
    Ok(())
}

/// A formula tax is what the customer is asked for and what the database
/// takes: paid in full, nothing is left owed, above or below the rate.
#[tokio::test]
async fn a_formula_taxed_invoice_paid_in_full_is_paid() -> Result<()> {
    let world = ready().await?;
    formula_rate(&world.handle, "ABOVE", "base * 30 / 100").await?;
    formula_rate(&world.handle, "BELOW", "base * 5 / 100").await?;
    let above = issue(&world, &draft(&world, "1", "1000", "ABOVE", None, 0).await?).await?;
    assert_eq!(above.gross, d("1300.00"));
    assert_eq!(
        database(&world.handle, &above.row.id).await?,
        (d("1300.00"), d("1300.00"))
    );
    collections::record_payment(&world.ctx, paying(&above.row.id, "1300")).await?;
    let paid = invoices::get(&world.handle, &above.row.id).await?;
    assert_eq!(
        (paid.open, paid.payment_state.as_str()),
        (d("0.00"), "paid")
    );
    assert_eq!(database(&world.handle, &above.row.id).await?.0, d("0.00"));

    let below = issue(&world, &draft(&world, "1", "100", "BELOW", None, 0).await?).await?;
    assert_eq!(below.gross, d("105.00"));
    collections::record_payment(&world.ctx, paying(&below.row.id, "105")).await?;
    assert_eq!(
        database(&world.handle, &below.row.id).await?,
        (d("0.00"), d("105.00")),
        "nothing left owed for ever"
    );
    let row = book_row(&world, &below.row.id).await?;
    assert_eq!((row.gross, row.open), (d("105.00"), d("0.00")));
    Ok(())
}

/// A loyalty-discounted invoice paid in full is closed in the book and the
/// aging; returned whole, it gives back what was billed.
#[tokio::test]
async fn a_loyalty_discounted_invoice_paid_in_full_is_closed() -> Result<()> {
    let world = ready().await?;
    let sold = issue(
        &world,
        &draft(&world, "1", "100", "KDV20", None, 1200).await?,
    )
    .await?;
    assert_eq!(sold.gross, d("108.00"));
    let row = book_row(&world, &sold.row.id).await?;
    assert_eq!((row.gross, row.open), (d("108.00"), d("108.00")));
    let aged = collections::aging(&world.ctx).await?;
    assert_eq!(aged.rows[0].total, d("108.00"));
    collections::record_payment(&world.ctx, paying(&sold.row.id, "108")).await?;
    let row = book_row(&world, &sold.row.id).await?;
    assert_eq!((row.open, row.payment_state.as_str()), (d("0.00"), "paid"));
    assert!(collections::aging(&world.ctx).await?.rows.is_empty());
    assert_eq!(
        database(&world.handle, &sold.row.id).await?,
        (d("0.00"), d("108.00"))
    );

    let kept = issue(
        &world,
        &draft(&world, "1", "100", "KDV20", None, 1200).await?,
    )
    .await?;
    let voucher = collections::start_return(
        &world.ctx,
        NewReturn {
            id: kept.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let line = collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: voucher.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    assert_eq!(
        (line.net, line.vat, line.gross),
        (d("90.00"), d("18.00"), d("108.00"))
    );
    let back = invoices::get(&world.handle, &kept.row.id).await?;
    assert_eq!(
        (back.returned, back.open, back.credit),
        (d("108.00"), d("0.00"), d("0.00"))
    );
    let row = book_row(&world, &kept.row.id).await?;
    assert_eq!(
        (row.returned, row.open, row.credit),
        (d("108.00"), d("0.00"), d("0.00"))
    );
    assert_eq!(
        database(&world.handle, &kept.row.id).await?,
        (d("0.00"), d("0.00"))
    );
    Ok(())
}

/// The VAT withheld is a fraction of the VAT the line charges after its
/// loyalty discount, not before.
#[tokio::test]
async fn withholding_is_on_the_vat_after_a_loyalty_discount() -> Result<()> {
    let world = ready().await?;
    let draft = draft(&world, "1", "100", "KDV20", Some("604"), 1200).await?;
    // 120 less 12: 90 net and 18 VAT, of which half is withheld.
    assert_eq!(
        (draft.net, draft.vat, draft.withheld),
        (d("90.00"), d("18.00"), d("9.00"))
    );
    let sold = issue(&world, &draft).await?;
    assert_eq!((sold.withheld, sold.open), (d("9.00"), d("99.00")));
    assert_eq!(database(&world.handle, &sold.row.id).await?.0, d("99.00"));
    let row = book_row(&world, &sold.row.id).await?;
    assert_eq!((row.withheld, row.open), (d("9.00"), d("99.00")));
    collections::record_payment(&world.ctx, paying(&sold.row.id, "99")).await?;
    assert_eq!(database(&world.handle, &sold.row.id).await?.0, d("0.00"));
    Ok(())
}

/// An invoice issued before its lines kept what they came to reads right
/// once the upgrade's backfill has run, and the backfill runs once.
#[tokio::test]
async fn an_old_issued_invoice_reads_right_after_the_backfill() -> Result<()> {
    let world = ready().await?;
    formula_rate(&world.handle, "ABOVE", "base * 30 / 100").await?;
    let old = draft(&world, "1", "1000", "ABOVE", None, 0).await?;
    // Issued the way an older build left it: no figures on its lines.
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice', $id) SET state = 'issued', profile = 'earsiv',
                 number = 'OLD2026000000001', issued_on = '2026-09-01', version = version + 1",
        )
        .bind(("id", old.row.id.clone()))
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query("DELETE invoice_figures_backfill")
        .await?
        .check()?;
    assert_eq!(invoices::backfill_figures(&world.handle).await?, 1);
    assert_eq!(invoices::backfill_figures(&world.handle).await?, 0, "once");
    let read = invoices::get(&world.handle, &old.row.id).await?;
    assert_eq!(read.gross, d("1300.00"));
    assert_eq!(
        database(&world.handle, &old.row.id).await?,
        (d("1300.00"), d("1300.00"))
    );
    // What the backfill kept does not move again.
    let moved = world
        .handle
        .conn()
        .query(
            "UPDATE invoice_line SET issued_vat = 1dec
             WHERE invoice = type::record('invoice', $id)",
        )
        .bind(("id", old.row.id.clone()))
        .await?
        .check();
    assert!(moved.is_err(), "an issued line's figures are kept");
    Ok(())
}
