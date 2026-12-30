//! Invoices (spec 020), with a test for each thing that must not happen: an
//! issued invoice changed, deleted or sent back to draft; a number skipped or
//! taken twice; an invoice in dollars without the Central Bank's rate; an
//! export invoice with VAT or for a customer at home; a draft invoiced twice
//! from one order.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{
    At, IdentityChange, Invoice, InvoiceChange, Issuing, NewInvoice, NewLine, PartnerFiscalChange,
};
use xlarge_module_invoice::{identity as fiscal, invoices, published, ubl};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::audit;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

pub(super) struct World {
    db: Db,
    pub(super) handle: Handle,
    pub(super) ctx: Ctx,
    /// A company at home with a tax number and an address.
    pub(super) customer: String,
    /// A company in Germany.
    abroad: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// A laboratory on 30 September 2026 that sells a sampling visit for 800 and
/// exports a buffer with its customs code.
pub(super) async fn ready() -> Result<World> {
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
    let ctx = acting(&db, &handle).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir", "district": "Konak",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    let abroad = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(
            json!({ "name": "Rhein Labor GmbH", "kind": "customer", "city": "Cologne" }),
        )
        .expect("a partner"),
    )
    .await?
    .id;
    let found = fiscal::partner_fiscal(&handle, &abroad).await?;
    fiscal::set_partner_fiscal(
        &ctx,
        PartnerFiscalChange {
            id: abroad.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: Some("de".into()),
            fiscal_position: None,
        },
    )
    .await?;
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
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BUFFER".into(),
            name: "pH 7 buffer".into(),
            barcode: None,
            customs_code: Some("382200000000".into()),
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ADVICE".into(),
            name: "Method advice".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    crate::filing::seller(&ctx).await?;
    Ok(World {
        db,
        handle,
        ctx,
        customer,
        abroad,
    })
}

/// The seller an e-invoice names: its file has no gap the issue asks about.
async fn a_whole_seller(ctx: &Ctx) -> Result<()> {
    fiscal::set(
        ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "Acme Lab", "taxNumber": "1234567890",
            "city": "Istanbul", "district": "Kadikoy", "taxOffice": "Kozyatagi",
        }))
        .expect("an identity"),
    )
    .await
    .map(|_| ())
}

/// The company's one account, as the bank module would answer.
struct Account;

impl xlarge_module_invoice::payee::SellerAccount for Account {
    fn module(&self) -> &'static str {
        "bank"
    }

    fn seller_iban<'a>(
        &'a self,
        _handle: &'a Handle,
        _company: &'a str,
        _currency: &'a str,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async { Ok(Some("TR330006100519786457841326".to_string())) })
    }
}

async fn acting(db: &Db, handle: &Handle) -> Result<Ctx> {
    let grant = identity::sign_in(handle, "manager@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// A draft by hand for `partner` with one line of `qty` at `price` and `vat`.
async fn a_draft(
    world: &World,
    partner: &str,
    currency: Option<&str>,
    lines: &[(&str, &str, &str)],
) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
            currency: currency.map(str::to_string),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    for (qty, price, vat) in lines {
        invoices::add_line(&world.ctx, a_line(&draft, None, qty, price, vat)).await?;
    }
    invoices::get(&world.handle, &draft.row.id).await
}

fn a_line(invoice: &Invoice, product: Option<&str>, qty: &str, price: &str, vat: &str) -> NewLine {
    NewLine {
        id: invoice.row.id.clone(),
        product: product.map(str::to_string),
        description: product.is_none().then(|| "Analysis".to_string()),
        qty: d(qty),
        unit: None,
        unit_price: d(price),
        discount: None,
        vat_code: vat.into(),
        withholding_code: None,
    }
}

/// Each number fits its column; what they come to would not fit a sum. The
/// person is told the limit, also when the product is past what a decimal
/// holds, and a line just below it is taken.
#[tokio::test]
async fn a_line_too_large_to_total_is_refused() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(
        &world,
        &world.customer.clone(),
        None,
        &[("1", "10", "KDV20")],
    )
    .await?;
    for (qty, price) in [
        ("1000000000", "1000000000"),
        // The limit itself.
        ("1000000000", "1000000"),
        ("100000000000000", "1000000000000000000000000000"),
    ] {
        let large = a_line(&draft, None, qty, price, "KDV20");
        let err = invoices::add_line(&world.ctx, large)
            .await
            .expect_err("a line at or above 10^15 was stored");
        assert_eq!(err.code, "invoice.line_too_large", "{qty} x {price}");
        assert_eq!(err.field.as_deref(), Some("qty"));
        assert_eq!(
            err.params.get("most").map(String::as_str),
            Some("1000000000000000")
        );
        let after = invoices::get(&world.handle, &draft.row.id).await?;
        assert_eq!(after.lines.len(), 1);
    }
    let below = a_line(&draft, None, "999999999", "1000000", "KDV20");
    invoices::add_line(&world.ctx, below).await?;
    let after = invoices::get(&world.handle, &draft.row.id).await?;
    assert_eq!(after.lines.len(), 2);
    Ok(())
}

/// A row written before the decimal bound still has its value after the field
/// is redefined. Reading a total refuses it by name instead of overflowing.
#[tokio::test]
async fn an_old_line_too_large_to_total_is_refused() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(
        &world,
        &world.customer.clone(),
        None,
        &[("1", "10", "KDV20")],
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD owed ON invoice;
             REMOVE FIELD total ON invoice;
             REMOVE FIELD qty ON invoice_line;
             REMOVE FIELD unit_price ON invoice_line;
             DEFINE FIELD qty ON invoice_line TYPE decimal ASSERT $value > 0dec;
             DEFINE FIELD unit_price ON invoice_line TYPE decimal ASSERT $value >= 0dec;",
        )
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice_line', $id) SET qty = 40000000000000000000000000000dec",
        )
        .bind(("id", draft.lines[0].row.id.clone()))
        .await
        .expect("the old row request")
        .check()
        .expect("the old row is written");
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:invoice SET fingerprint = 'before decimal bound'")
        .await?
        .check()?;
    xlarge_module_invoice::migrate(&world.handle)
        .await
        .expect("the schema is applied to the old row");
    let stored: Option<Decimal> = world
        .handle
        .conn()
        .query("SELECT VALUE qty FROM ONLY type::record('invoice_line', $id)")
        .bind(("id", draft.lines[0].row.id.clone()))
        .await
        .expect("the old value is read")
        .take(0)
        .expect("the old value is decoded");
    assert_eq!(stored, Some(d("40000000000000000000000000000")));
    let err = invoices::get(&world.handle, &draft.row.id)
        .await
        .expect_err("an old line beyond the decimal range was totalled");
    assert_eq!(err.code, "invoice.amount_too_large");
    Ok(())
}

async fn issued(world: &World, invoice: &Invoice, rate: Option<&str>) -> Result<Invoice> {
    invoices::issue(
        &world.ctx,
        Issuing {
            id: invoice.row.id.clone(),
            version: invoice.row.version,
            rate: rate.map(d),
        },
    )
    .await
}

fn at(invoice: &Invoice) -> At {
    At {
        id: invoice.row.id.clone(),
        version: invoice.row.version,
    }
}

/// How an export leaves: what its draft must say before it is issued.
async fn leaving(world: &World, draft: &Invoice) -> Result<Invoice> {
    xlarge_module_invoice::rounding::set_incoterm(
        &world.ctx,
        serde_json::from_value(json!({
            "id": draft.row.id, "version": draft.row.version,
            "incoterm": "CIF", "transportMode": "3",
        }))
        .expect("the terms"),
    )
    .await
}

/// A write straight to the database, past every action.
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

/// A confirmed order of two visits for the customer.
async fn a_confirmed_order(world: &World) -> Result<String> {
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: Some("Two visits".into()),
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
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
    Ok(order.row.id)
}

async fn confirm(world: &World, order: &str) -> Result<()> {
    let found = orders::get(&world.ctx, order).await?;
    orders::confirm(
        &world.ctx,
        xlarge_module_sales::model::At {
            id: found.row.id.clone(),
            version: found.row.version,
        },
    )
    .await
    .map(|_| ())
}

/// An invoice is drafted from a confirmed order once, as a draft with no
/// number, its lines numbered from one and its customer as they were; issued,
/// it takes sixteen characters from the e-Archive series and changes no more —
/// not through an action, not by a write straight to the database.
// invariant 381
// invariant 382
// invariant 383
// invariant 384
// invariant 385
// invariant 389
// invariant 390
// invariant 391
// invariant 393
#[tokio::test]
async fn a_confirmed_order_is_drafted_once_and_issued_it_changes_no_more() -> Result<()> {
    let world = ready().await?;
    let order = a_confirmed_order(&world).await?;
    let err = invoices::from_order(&world.ctx, &order)
        .await
        .expect_err("a draft order is not invoiced");
    assert_eq!(err.code, "invoice.order_not_confirmed");
    confirm(&world, &order).await?;

    let draft = invoices::from_order(&world.ctx, &order).await?;
    assert_eq!(draft.row.state, "draft");
    assert_eq!(draft.row.number, None, "a draft has no number (391)");
    assert_eq!(draft.row.sales_order.as_deref(), Some(order.as_str()));
    assert_eq!(draft.lines.len(), 1);
    assert_eq!(draft.lines[0].row.position, 1);
    assert_eq!(draft.lines[0].row.qty, d("2"));
    assert_eq!(draft.lines[0].row.vat_code, "KDV20");
    let mut linked = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM sales_order_line
                 WHERE sales_order = type::record('sales_order', $order);
             SELECT VALUE record::id(order_line) FROM invoice_line
                 WHERE invoice = type::record('invoice', $invoice)",
        )
        .bind(("order", order.clone()))
        .bind(("invoice", draft.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let source: Vec<String> = linked.take(0).map_err(AppError::from)?;
    let covered: Vec<String> = linked.take(1).map_err(AppError::from)?;
    assert_eq!(covered, source, "the invoice line names its source line");
    assert_eq!(draft.net, d("1600.00"));
    assert_eq!(draft.gross, d("1920.00"));
    assert_eq!(draft.row.customer_tax_number.as_deref(), Some("1234567890"));
    assert_eq!(draft.row.customer_city.as_deref(), Some("Izmir"));
    let err = invoices::from_order(&world.ctx, &order)
        .await
        .expect_err("an order is invoiced once");
    assert_eq!(err.code, "invoice.order_has_an_invoice");

    // A second line, numbered after the first (390).
    let second = invoices::add_line(
        &world.ctx,
        a_line(&draft, Some("BUFFER"), "1", "100", "KDV20"),
    )
    .await?;
    assert_eq!(second.row.position, 2);
    assert_eq!(second.row.unit.as_deref(), Some("KG"));

    // The partner renamed afterwards: the invoice keeps the name it had (385).
    let partner = xlarge_module_partners::actions::get(&world.handle, &world.customer).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &world.customer,
        serde_json::from_value(json!({ "version": partner.version, "name": "Deniz Su Inc." }))
            .expect("a change"),
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    assert_eq!(draft.row.customer_name, "Deniz Su");

    let invoice = issued(&world, &draft, None).await?;
    let number = invoice.row.number.clone().expect("a number");
    assert_eq!(
        number, "EAR2026000000001",
        "three letters, the year, nine digits (389)"
    );
    assert_eq!(number.len(), 16);
    assert_eq!(invoice.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(invoice.row.issued_on.as_deref(), Some("2026-09-30"));
    assert!(invoice.issued);
    // Issuing wrote `invoice.issued` in the same transaction, for a webhook
    // (spec 023).
    let mut response = world
        .ctx
        .handle()
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'invoice.issued'")
        .await?;
    let told: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["number"], number.as_str());
    assert_eq!(told[0]["invoice"], invoice.row.id.as_str());

    // Through the actions (381, 383, 384).
    let err = invoices::update(
        &world.ctx,
        InvoiceChange {
            id: invoice.row.id.clone(),
            version: invoice.row.version,
            partner: None,
            salesperson: None,
            currency: None,
            payment_days: Some(60),
            note: None,
            registered_export: None,
        },
    )
    .await
    .expect_err("an issued invoice is not changed");
    assert_eq!(err.code, "invoice.frozen");
    let err = invoices::add_line(&world.ctx, a_line(&invoice, None, "1", "1", "KDV20"))
        .await
        .expect_err("no line is added to an issued invoice");
    assert_eq!(err.code, "invoice.frozen");
    let err = invoices::remove_line(&world.ctx, &invoice.lines[0].row.id)
        .await
        .expect_err("no line is taken off an issued invoice");
    assert_eq!(err.code, "invoice.frozen");
    let err = invoices::delete_draft(&world.ctx, at(&invoice))
        .await
        .expect_err("an issued invoice is kept (382)");
    assert_eq!(err.code, "invoice.kept");

    // And straight to the database (393).
    for statement in [
        "UPDATE type::record('invoice', $id) SET note = 'changed', version = version + 1",
        "UPDATE type::record('invoice', $id) SET number = 'EAR2026000000009', version = version + 1",
        "UPDATE type::record('invoice', $id) SET customer_address = 'Elsewhere', version = version + 1",
        "UPDATE type::record('invoice', $id) SET currency = 'USD', version = version + 1",
    ] {
        refused_with(
            direct(&world.handle, statement, &invoice.row.id).await,
            "invoice.frozen",
        );
    }
    refused_with(
        direct(
            &world.handle,
            "UPDATE invoice_line SET qty = 9dec WHERE invoice = type::record('invoice', $id)",
            &invoice.row.id,
        )
        .await,
        "invoice.frozen",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE invoice_line WHERE invoice = type::record('invoice', $id)",
            &invoice.row.id,
        )
        .await,
        "invoice.frozen",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('invoice', $id)",
            &invoice.row.id,
        )
        .await,
        "invoice.kept",
    );
    let after = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(after.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(after.lines.len(), 2);
    assert_eq!(after.gross, invoice.gross);
    Ok(())
}

// invariant 389
#[tokio::test]
async fn an_issued_invoice_without_a_number_is_refused() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(&world, &world.customer, None, &[("1", "100", "KDV20")]).await?;
    let invoice = issued(&world, &draft, None).await?;
    assert_eq!(invoice.row.number.as_deref(), Some("EAR2026000000001"));

    let draft = a_draft(&world, &world.customer, None, &[("1", "100", "KDV20")]).await?;
    for statement in [
        "UPDATE type::record('invoice', $id) SET state = 'issued',
             profile = 'earsiv', issued_on = '2026-09-30', version = version + 1",
        "UPDATE type::record('invoice', $id) SET state = 'issued',
             number = 'EAR2026000000090', issued_on = '2026-09-30', version = version + 1",
        "UPDATE type::record('invoice', $id) SET state = 'issued',
             number = 'EAR2026000000090', profile = 'earsiv', version = version + 1",
    ] {
        refused_with(
            direct(&world.handle, statement, &draft.row.id).await,
            "invoice.not_numbered",
        );
    }
    Ok(())
}

/// The city, the tax office and whether the buyer is an e-invoice user are
/// printed on the file. The rate's kind is part of the exchange snapshot.
/// A direct write after issue meets the same wall as the note (invariant 393).
#[tokio::test]
async fn an_issued_invoice_keeps_the_printed_header() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(&world, &world.customer, None, &[("1", "800", "KDV20")]).await?;
    let invoice = issued(&world, &draft, None).await?;
    assert_eq!(invoice.row.customer_city.as_deref(), Some("Izmir"));
    assert!(!invoice.row.customer_e_invoice);
    assert_eq!(invoice.row.rate_kind, None);
    for statement in [
        "UPDATE type::record('invoice', $id) SET customer_city = 'Ankara', version = version + 1",
        "UPDATE type::record('invoice', $id) SET customer_tax_office = 'Kadikoy', version = version + 1",
        "UPDATE type::record('invoice', $id) SET customer_e_invoice = true, version = version + 1",
        "UPDATE type::record('invoice', $id) SET rate_kind = 'tcmb_forex_buying', version = version + 1",
    ] {
        refused_with(
            direct(&world.handle, statement, &invoice.row.id).await,
            "invoice.frozen",
        );
    }
    let after = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(after.row.customer_city.as_deref(), Some("Izmir"));
    assert_eq!(
        after.row.customer_tax_office,
        invoice.row.customer_tax_office
    );
    assert!(!after.row.customer_e_invoice);
    assert_eq!(after.row.rate_kind, None);
    Ok(())
}

/// Each profile has its own series, gapless even when invoices are issued at
/// once; a customer marked as an e-invoice user gets e-Fatura; a profile the
/// tax authority does not know is refused; the count starts again with the
/// year.
// invariant 386
// invariant 388
// invariant 404
#[tokio::test]
async fn each_profile_counts_on_its_own_without_a_gap() -> Result<()> {
    let world = ready().await?;
    let mut drafts = Vec::new();
    for _ in 0..6 {
        drafts.push(a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?);
    }
    let mut running = Vec::new();
    for draft in drafts {
        let ctx = world.ctx.clone();
        running.push(tokio::spawn(async move {
            invoices::issue(
                &ctx,
                Issuing {
                    id: draft.row.id.clone(),
                    version: draft.row.version,
                    rate: None,
                },
            )
            .await
        }));
    }
    let mut numbers = Vec::new();
    for task in running {
        numbers.push(task.await.expect("a task")?.row.number.expect("a number"));
    }
    numbers.sort();
    let expected: Vec<String> = (1..=6).map(|n| format!("EAR2026{n:09}")).collect();
    assert_eq!(
        numbers, expected,
        "one to six, no gap, none twice (386, 388)"
    );

    // The customer becomes an e-invoice user: their next invoice is e-Fatura,
    // first of its own series.
    a_whole_seller(&world.ctx).await?;
    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: Some(true),
            e_despatch: None,
            e_profile: None,
            tax_office: Some(Some("Konak".into())),
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    let draft = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    assert!(draft.row.customer_e_invoice);
    let invoice = issued(&world, &draft, None).await?;
    assert_eq!(invoice.row.profile.as_deref(), Some("efatura"));
    assert_eq!(invoice.row.number.as_deref(), Some("EFT2026000000001"));
    assert_eq!(invoice.row.customer_tax_office.as_deref(), Some("Konak"));

    // Only the tax authority's profiles (404); one number is one invoice (388).
    let draft = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET profile = 'proforma', version = version + 1",
            &draft.row.id,
        )
        .await,
        "profile",
    );
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET number = 'EAR2026000000001', version = version + 1",
            &draft.row.id,
        )
        .await,
        "invoice_number",
    );

    // A new year, a new count.
    let next_year = world
        .db
        .clone()
        .with_clock(Clock::fixed("2027-01-04T09:00:00Z").expect("an instant"));
    let later = acting(&next_year, &world.handle).await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &later,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(invoice.row.number.as_deref(), Some("EFT2027000000001"));
    Ok(())
}

/// Payment days cannot be negative. Same-day issue keeps the due day.
/// An invoice in dollars is issued only with the Central Bank's
/// buying rate typed in, kept at six places with its kind and its day.
// invariant 394
// invariant 403
// invariant 405
// invariant 409
// invariant 411
#[tokio::test]
async fn an_invoice_in_dollars_keeps_the_central_bank_buying_rate_of_its_day() -> Result<()> {
    let world = ready().await?;
    let err = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: Some(-1),
            note: None,
        },
    )
    .await
    .expect_err("terms below nought");
    assert_eq!(err.code, "invoice.payment_days_below_zero");
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: Some("usd".into()),
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
    assert_eq!(draft.row.currency, "USD");
    assert_eq!(
        draft.row.due_on, "2026-10-30",
        "written on the 30th, thirty days (394)"
    );
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET payment_days = -5, version = version + 1",
            &draft.row.id,
        )
        .await,
        "paymentDays",
    );
    let changed = invoices::update(
        &world.ctx,
        InvoiceChange {
            id: draft.row.id.clone(),
            version: draft.row.version,
            partner: None,
            salesperson: None,
            currency: None,
            payment_days: Some(45),
            note: None,
            registered_export: None,
        },
    )
    .await?;
    assert_eq!(changed.row.due_on, "2026-11-14");
    invoices::add_line(&world.ctx, a_line(&changed, None, "3", "125", "KDV20")).await?;
    let draft = invoices::get(&world.handle, &changed.row.id).await?;

    let err = issued(&world, &draft, None)
        .await
        .expect_err("dollars without a rate (405)");
    assert_eq!(err.code, "invoice.needs_a_rate");
    let err = issued(&world, &draft, Some("0"))
        .await
        .expect_err("a rate of nought");
    assert_eq!(err.code, "invoice.needs_a_rate");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET state = 'issued',
                 number = 'EAR2026000000077', profile = 'earsiv', issued_on = '2026-09-30',
                 version = version + 1",
            &draft.row.id,
        )
        .await,
        "invoice.needs_a_rate",
    );

    let invoice = issued(&world, &draft, Some("41.12345678")).await?;
    assert_eq!(
        invoice.row.rate,
        Some(d("41.123457")),
        "six places, half up (403)"
    );
    assert_eq!(
        invoice.row.rate_kind.as_deref(),
        Some("typed"),
        "a rate a person typed is not called the bank's"
    );
    assert_eq!(invoice.row.rate_day.as_deref(), Some("2026-09-30"));
    assert_eq!(
        invoice.row.due_on, "2026-11-14",
        "same-day issue keeps the due day (411)"
    );
    assert_eq!(invoice.row.payment_days, 45);

    // None typed: the Central Bank's buying rate the daily job read, for the
    // issue day or the last day before it the bank published one; a rate a
    // person typed into the currency's list is not taken (spec 023).
    let second = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: Some("USD".into()),
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
    invoices::add_line(&world.ctx, a_line(&second, None, "1", "100", "KDV20")).await?;
    let second = invoices::get(&world.handle, &second.row.id).await?;
    world
        .handle
        .conn()
        .query(
            "UPSERT exchange_rate:USD_2026_09_29 SET currency = (SELECT VALUE id FROM currency WHERE code = 'USD')[0],
                 day = '2026-09-29', rate = 40.9001dec, source = 'manual', entered_by = 'someone'",
        )
        .await?
        .check()?;
    let err = issued(&world, &second, None)
        .await
        .expect_err("a rate somebody typed is not the bank's");
    assert_eq!(err.code, "invoice.needs_a_rate");
    world
        .handle
        .conn()
        .query(
            "UPSERT exchange_rate:USD_2026_09_28 SET currency = (SELECT VALUE id FROM currency WHERE code = 'USD')[0],
                 day = '2026-09-28', rate = 40.8123dec, source = 'tcmb', entered_by = 'tcmb';
             DELETE exchange_rate:USD_2026_09_29;",
        )
        .await?
        .check()?;
    let invoice = issued(&world, &second, None).await?;
    assert_eq!(invoice.row.rate, Some(d("40.8123")));
    assert_eq!(invoice.row.rate_kind.as_deref(), Some("tcmb_forex_buying"));
    assert_eq!(
        invoice.row.rate_day.as_deref(),
        Some("2026-09-28"),
        "the bulletin's own day"
    );
    Ok(())
}

/// An issued invoice is cancelled keeping its number; only that step is
/// allowed, never back to draft, never a draft straight to cancelled.
// invariant 397
// invariant 398
#[tokio::test]
async fn an_issued_invoice_is_cancelled_and_keeps_its_number() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(&world, &world.customer, None, &[("1", "500", "KDV20")]).await?;
    let err = invoices::cancel(&world.ctx, at(&draft))
        .await
        .expect_err("a draft is thrown away, not cancelled");
    assert_eq!(err.code, "invoice.cannot_move");
    let invoice = issued(&world, &draft, None).await?;
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET state = 'draft', version = version + 1",
            &invoice.row.id,
        )
        .await,
        "invoice.cannot_move",
    );
    let cancelled = invoices::cancel(&world.ctx, at(&invoice)).await?;
    assert_eq!(cancelled.row.state, "cancelled");
    assert_eq!(cancelled.row.number, invoice.row.number);
    assert_eq!(cancelled.row.cancelled_on.as_deref(), Some("2026-09-30"));
    assert_eq!(cancelled.gross, invoice.gross);
    let err = invoices::cancel(&world.ctx, at(&cancelled))
        .await
        .expect_err("cancelled once");
    assert_eq!(err.code, "invoice.cannot_move");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET cancelled_on = '2026-10-01', version = version + 1",
            &cancelled.row.id,
        )
        .await,
        "invoice.frozen",
    );
    // The next invoice takes the next number: the cancelled one keeps its own.
    let next = a_draft(&world, &world.customer, None, &[("1", "500", "KDV20")]).await?;
    let next = issued(&world, &next, None).await?;
    assert_eq!(next.row.number.as_deref(), Some("EAR2026000000002"));
    Ok(())
}

/// A draft is thrown away with its lines, and the order it came from may be
/// invoiced again; a line taken off leaves the rest numbered from one.
// invariant 396
#[tokio::test]
async fn a_draft_is_thrown_away_with_its_lines() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(
        &world,
        &world.customer,
        None,
        &[
            ("1", "10", "KDV20"),
            ("2", "20", "KDV10"),
            ("3", "30", "KDV1"),
        ],
    )
    .await?;
    let after = invoices::remove_line(&world.ctx, &draft.lines[0].row.id).await?;
    let positions: Vec<i64> = after.lines.iter().map(|line| line.row.position).collect();
    assert_eq!(positions, [1, 2]);
    assert_eq!(after.lines[0].row.vat_code, "KDV10");

    invoices::delete_draft(&world.ctx, at(&after)).await?;
    let err = invoices::get(&world.handle, &after.row.id)
        .await
        .expect_err("gone");
    assert_eq!(err.code, "invoice.no_such_invoice");
    let mut left = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM invoice_line")
        .await
        .map_err(AppError::from)?;
    let left: Vec<serde_json::Value> = left.take(0).map_err(AppError::from)?;
    assert!(left.is_empty(), "its lines went with it");

    let order = a_confirmed_order(&world).await?;
    confirm(&world, &order).await?;
    let first = invoices::from_order(&world.ctx, &order).await?;
    invoices::delete_draft(&world.ctx, at(&first)).await?;
    let again = invoices::from_order(&world.ctx, &order).await?;
    assert_eq!(again.row.sales_order.as_deref(), Some(order.as_str()));
    Ok(())
}

/// An export invoice: for a customer abroad, the export position sets the
/// zero rate and exemption 301, each line carrying that and its product's
/// customs code, and in euros the rate of its day; issued, none of it
/// changes. A customer at home never gets one.
// invariant 379
// invariant 392
// invariant 406
#[tokio::test]
async fn an_export_invoice_carries_no_vat_and_its_customs_codes() -> Result<()> {
    let world = ready().await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.abroad.clone(),
            currency: Some("EUR".into()),
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    assert_eq!(draft.row.customer_country, "DE");
    let charged = invoices::add_line(
        &world.ctx,
        a_line(&draft, Some("BUFFER"), "5", "12", "KDV20"),
    )
    .await?;
    assert_eq!(charged.row.vat_code, "KDV0");
    assert_eq!(charged.row.vat_rate, d("0"));
    assert_eq!(charged.row.exemption_code.as_deref(), Some("301"));
    a_whole_seller(&world.ctx).await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let draft = leaving(&world, &draft).await?;
    let invoice = issued(&world, &draft, Some("47.5")).await?;
    assert_eq!(invoice.row.profile.as_deref(), Some("export"));
    assert_eq!(invoice.row.number.as_deref(), Some("EXP2026000000001"));
    assert_eq!(invoice.row.rate, Some(d("47.5")));
    assert_eq!(invoice.vat, d("0.00"));
    let line = &invoice.lines[0].row;
    assert_eq!(line.exemption_code.as_deref(), Some("301"));
    assert_eq!(line.customs_code.as_deref(), Some("382200000000"));

    for statement in [
        "UPDATE type::record('invoice', $id) SET customer_country = 'TR', version = version + 1",
        "UPDATE type::record('invoice', $id) SET customer_name = 'Somebody', version = version + 1",
        "UPDATE type::record('invoice', $id) SET rate = 50dec, version = version + 1",
    ] {
        refused_with(
            direct(&world.handle, statement, &invoice.row.id).await,
            "invoice.frozen",
        );
    }

    // A customer at home is never given an export invoice (406).
    let home = a_draft(&world, &world.customer, None, &[("1", "10", "KDV0")]).await?;
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET state = 'issued',
                 number = 'EXP2026000000099', profile = 'export', issued_on = '2026-09-30',
                 version = version + 1",
            &home.row.id,
        )
        .await,
        "invoice.export_is_abroad",
    );
    Ok(())
}

/// An invoice written straight to the database already issued or already
/// cancelled carries what one issued through the action carries: its number,
/// its profile and its day, a rate for another currency, a buyer abroad for an
/// export. Refused, it takes no number from the series.
// invariant 389
// invariant 393
#[tokio::test]
async fn an_invoice_created_already_issued_is_as_whole_as_an_issued_one() -> Result<()> {
    let world = ready().await?;
    let draft = a_draft(&world, &world.customer, None, &[("1", "100", "KDV20")]).await?;
    let first = issued(&world, &draft, None).await?;
    assert_eq!(first.row.state, "issued");
    assert_eq!(first.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(first.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(first.row.issued_on.as_deref(), Some("2026-09-30"));

    // The same customer, currency and days as the invoice above, and only
    // what each case adds.
    let created = |extra: &str| {
        format!(
            "LET $like = (SELECT * FROM ONLY type::record('invoice', $id));
             CREATE invoice SET kind = 'sale', partner = $like.partner,
                 company = $like.company, base_currency = $like.base_currency,
                 places = $like.places, written_on = $like.written_on,
                 due_on = $like.due_on, payment_days = $like.payment_days,
                 customer_name = $like.customer_name, created_by = $like.created_by,
                 {extra}"
        )
    };
    let whole = "number = 'EAR2026000000090', profile = 'earsiv', issued_on = '2026-09-30'";
    let abroad = "number = 'EXP2026000000090', profile = 'export', issued_on = '2026-09-30'";
    for state in ["issued", "cancelled"] {
        for (extra, code) in [
            ("currency = 'TRY'".to_string(), "invoice.not_numbered"),
            (
                "currency = 'TRY', number = 'EAR2026000000090', issued_on = '2026-09-30'".into(),
                "invoice.not_numbered",
            ),
            (
                "currency = 'TRY', profile = 'earsiv', issued_on = '2026-09-30'".into(),
                "invoice.not_numbered",
            ),
            (
                "currency = 'TRY', number = 'EAR2026000000090', profile = 'earsiv'".into(),
                "invoice.not_numbered",
            ),
            (
                "currency = 'TRY', brought = true, issued_on = '2026-09-30'".into(),
                "invoice.not_numbered",
            ),
            (format!("currency = 'USD', {whole}"), "invoice.needs_a_rate"),
            (
                format!("currency = 'TRY', {abroad}"),
                "invoice.export_is_abroad",
            ),
        ] {
            refused_with(
                direct(
                    &world.handle,
                    &created(&format!("state = '{state}', {extra}")),
                    &first.row.id,
                )
                .await,
                code,
            );
        }
    }
    let mut counted = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM invoice")
        .await
        .map_err(AppError::from)?;
    let kept: Vec<surrealdb::types::RecordId> = counted.take(0).map_err(AppError::from)?;
    assert_eq!(kept.len(), 1, "a refused invoice leaves no row");

    // The next invoice issued through the action follows the first.
    let draft = a_draft(&world, &world.customer, None, &[("1", "100", "KDV20")]).await?;
    let second = issued(&world, &draft, None).await?;
    assert_eq!(second.row.number.as_deref(), Some("EAR2026000000002"));

    // A whole one is taken, and so is one brought from another program, which
    // keeps the number it arrived with and has no profile.
    for extra in [
        whole,
        "brought = true, number = 'OLD-7', issued_on = '2026-09-30'",
    ] {
        direct(
            &world.handle,
            &created(&format!("state = 'issued', currency = 'TRY', {extra}")),
            &first.row.id,
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_fiscal_tax_mapping_marks_an_invalid_source_vat_code() -> Result<()> {
    refused_fiscal_tax_codes("fromCode").await
}

#[tokio::test]
async fn a_fiscal_tax_mapping_marks_an_invalid_destination_vat_code() -> Result<()> {
    refused_fiscal_tax_codes("toCode").await
}

async fn refused_fiscal_tax_codes(field: &str) -> Result<()> {
    use xlarge_module_invoice::fiscal::{self as positions, PositionInput, TaxMapInput};

    let world = ready().await?;
    let position = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Germany".into(),
            country: Some(Some("DE".into())),
            abroad: Some(false),
            exemption_code: None,
            archived: None,
        },
    )
    .await?;
    let mut fields = Vec::new();
    for (invalid, code) in [
        ("NO_SUCH_VAT", "invoice.no_such_vat"),
        ("KDV20A", "invoice.vat_not_for_selling"),
    ] {
        let (from, to) = if field == "fromCode" {
            (invalid, "KDV0")
        } else {
            ("KDV20", invalid)
        };
        let err = positions::map_tax(
            &world.handle,
            TaxMapInput {
                position: position.id.clone(),
                from_code: from.into(),
                to_code: to.into(),
                exemption_code: None,
            },
        )
        .await
        .expect_err("an invalid selling rate must be refused");
        assert_eq!(err.code, code);
        fields.push(err.field);
    }
    assert_eq!(fields, [Some(field.to_string()), Some(field.to_string())]);
    Ok(())
}

/// A position for a country wins over the export one. A position the partner
/// names wins over both, including at home (spec 178).
#[tokio::test]
async fn a_country_position_wins_over_export_and_a_partner_one_wins_at_home() -> Result<()> {
    use xlarge_module_invoice::fiscal::{self as positions, PositionInput, TaxMapInput};
    let world = ready().await?;
    let germany = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Germany".into(),
            country: Some(Some("DE".into())),
            abroad: Some(false),
            exemption_code: Some(Some("302".into())),
            archived: None,
        },
    )
    .await?;
    let unused = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Unused".into(),
            country: None,
            abroad: None,
            exemption_code: None,
            archived: Some(true),
        },
    )
    .await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/partner_fiscal.toml"))
        .expect("partner card");
    let detail = screen
        .components
        .iter()
        .find(|c| c.id == "fiscal")
        .expect("fiscal detail");
    let rows = serde_json::json!(detail.properties["rows"]);
    let edit = &rows
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["edit"]["field"] == "fiscalPosition")
        .expect("position")["edit"];
    assert_eq!(edit["input"], "choice");
    let action = xlarge_module_invoice::actions::definitions()
        .into_iter()
        .find(|a| a.name == "invoice.partner_fiscal")
        .expect("read");
    let data = serde_json::json!({"fiscal":(action.handler)(world.ctx.clone(),serde_json::json!({"id":world.customer})).await?});
    let options = data
        .pointer(edit["options_at"].as_str().expect("positions"))
        .and_then(|v| v.as_array())
        .expect("choices");
    let value = edit["value"].as_str().expect("key");
    let label = edit["show"].as_str().expect("label");
    assert!(
        options
            .iter()
            .any(|row| row[value] == germany.id && row[label] == "Germany")
    );
    assert!(!options.iter().any(|row| row[value] == unused.id));
    positions::map_tax(
        &world.handle,
        TaxMapInput {
            position: germany.id.clone(),
            from_code: "KDV20".into(),
            to_code: "KDV0".into(),
            exemption_code: Some(Some("302".into())),
        },
    )
    .await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.abroad.clone(),
            currency: Some("EUR".into()),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let line = invoices::add_line(&world.ctx, a_line(&draft, None, "1", "10", "KDV20")).await?;
    assert_eq!(line.row.vat_code, "KDV0");
    assert_eq!(line.row.exemption_code.as_deref(), Some("302"));
    let another = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Second export".into(),
            country: None,
            abroad: Some(true),
            exemption_code: None,
            archived: None,
        },
    )
    .await
    .expect_err("one export position");
    assert_eq!(another.code, "invoice.fiscal_abroad_taken");

    let reduced = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Reduced".into(),
            country: None,
            abroad: Some(false),
            exemption_code: None,
            archived: None,
        },
    )
    .await?;
    positions::map_tax(
        &world.handle,
        TaxMapInput {
            position: reduced.id.clone(),
            from_code: "KDV20".into(),
            to_code: "KDV10".into(),
            exemption_code: Some(None),
        },
    )
    .await?;
    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: None,
            fiscal_position: Some(Some(reduced.id)),
        },
    )
    .await?;
    let home = a_draft(&world, &world.customer, None, &[("2", "500", "KDV20")]).await?;
    assert_eq!(home.lines[0].row.vat_code, "KDV10");
    assert_eq!(home.lines[0].row.vat_rate, d("10"));
    assert_eq!(home.lines[0].row.exemption_code, None);
    let home = issued(&world, &home, None).await?;
    assert_eq!(home.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(home.vat, d("100.00"));
    Ok(())
}

/// Every line's net and VAT at the currency's places, half up; the totals the
/// sums of those, the gross their sum, VAT gathered by rate.
// invariant 410
#[tokio::test]
async fn the_totals_are_the_sums_of_the_rounded_lines() -> Result<()> {
    let world = ready().await?;
    let invoice = a_draft(
        &world,
        &world.customer,
        None,
        &[
            ("3", "0.335", "KDV20"),
            ("1", "10.005", "KDV20"),
            ("7", "1.11", "KDV10"),
        ],
    )
    .await?;
    for line in &invoice.lines {
        assert_eq!(line.gross, line.net + line.vat);
        assert_eq!(line.net.scale(), 2);
    }
    let net: Decimal = invoice.lines.iter().map(|line| line.net).sum();
    let vat: Decimal = invoice.lines.iter().map(|line| line.vat).sum();
    assert_eq!(invoice.net, net);
    assert_eq!(invoice.vat, vat);
    assert_eq!(invoice.gross, invoice.net + invoice.vat);
    assert_eq!(
        invoice.lines[0].net,
        d("1.01"),
        "3 × 0.335 = 1.005, half up"
    );
    assert_eq!(invoice.vat_by_rate.len(), 2);
    let twenty = invoice
        .vat_by_rate
        .iter()
        .find(|share| share.code == "KDV20")
        .expect("twenty");
    assert_eq!(twenty.base, invoice.lines[0].net + invoice.lines[1].net);
    Ok(())
}

/// Whether the text is well-formed: every tag closed in the order it was
/// opened, one root.
fn well_formed(xml: &str) -> bool {
    let mut open: Vec<&str> = Vec::new();
    let mut rest = xml.trim_start();
    if let Some(after) = rest.strip_prefix("<?xml") {
        match after.find("?>") {
            Some(end) => rest = &after[end + 2..],
            None => return false,
        }
    }
    let mut roots = 0;
    while let Some(start) = rest.find('<') {
        let text = &rest[..start];
        if open.is_empty() && !text.trim().is_empty() {
            return false;
        }
        if text.contains('&') && !text.split('&').skip(1).all(|part| part.contains(';')) {
            return false;
        }
        let Some(end) = rest[start..].find('>') else {
            return false;
        };
        let tag = &rest[start + 1..start + end];
        if let Some(name) = tag.strip_prefix('/') {
            if open.pop() != Some(name.trim()) {
                return false;
            }
        } else {
            let name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if open.is_empty() {
                roots += 1;
            }
            if !tag.ends_with('/') {
                open.push(name);
            }
        }
        rest = &rest[start + end + 1..];
    }
    open.is_empty() && roots == 1 && rest.trim().is_empty()
}

/// The UBL-TR file names the seller and the customer, the lines, VAT by rate
/// and the totals, is well-formed even when a name holds an ampersand, and is
/// the same file when written twice.
#[tokio::test]
async fn the_ubl_file_holds_both_parties_the_lines_and_the_totals() -> Result<()> {
    let world = ready().await?;
    fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "Acme Lab & Co.", "taxNumber": "1234567890",
            "taxOffice": "Kozyatagi", "address": "Ataturk Cad. 12", "city": "Istanbul",
        }))
        .expect("an identity"),
    )
    .await?;
    let draft = a_draft(
        &world,
        &world.customer,
        None,
        &[("2", "100", "KDV20"), ("1", "50", "KDV10")],
    )
    .await?;
    let invoice = issued(&world, &draft, None).await?;
    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::document(&invoice, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert_eq!(xml, ubl::document(&invoice, &seller));
    for part in [
        "<cbc:CustomizationID>TR1.2</cbc:CustomizationID>",
        "<cbc:ProfileID>EARSIVFATURA</cbc:ProfileID>",
        "<cbc:ID>EAR2026000000001</cbc:ID>",
        "<cbc:IssueDate>2026-09-30</cbc:IssueDate>",
        "Acme Lab &amp; Co.",
        r#"<cbc:ID schemeID="VKN">1234567890</cbc:ID>"#,
        "<cbc:Name>Deniz Su</cbc:Name>",
        "<cbc:CityName>Izmir</cbc:CityName>",
        r#"<cbc:TaxableAmount currencyID="TRY">200.00</cbc:TaxableAmount>"#,
        r#"<cbc:TaxAmount currencyID="TRY">45.00</cbc:TaxAmount>"#,
        "<cbc:Percent>10</cbc:Percent>",
        r#"<cbc:PayableAmount currencyID="TRY">295.00</cbc:PayableAmount>"#,
        r#"<cbc:InvoicedQuantity unitCode="C62">2</cbc:InvoicedQuantity>"#,
        "<cbc:LineCountNumeric>2</cbc:LineCountNumeric>",
    ] {
        assert!(xml.contains(part), "missing {part} in {xml}");
    }
    assert_eq!(ubl::uuid_of(&invoice.row.id).len(), 36);
    Ok(())
}

/// The workspace's fiscal identity is set field by field; a tax number with a
/// wrong check digit is refused, a series is three letters, and the letters
/// set are the ones the next number begins with.
#[tokio::test]
async fn the_fiscal_identity_is_set_and_checked() -> Result<()> {
    let world = ready().await?;
    let empty = fiscal::get(&world.handle).await?;
    assert_eq!(empty.earsiv_letters, "EAR");
    let err = fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({ "taxNumber": "1234567891" }))
            .expect("a change"),
    )
    .await
    .expect_err("a wrong check digit");
    assert_eq!(err.code, "partners.not_a_tax_number");
    let err = fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({ "earsivLetters": "AB" }))
            .expect("a change"),
    )
    .await
    .expect_err("two letters");
    assert_eq!(err.code, "invoice.not_three_letters");
    let set = fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "Acme Lab", "earsivLetters": "acm",
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(set.earsiv_letters, "ACM");
    assert_eq!(set.legal_name.as_deref(), Some("Acme Lab"));
    let kept = fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(
            json!({ "version": set.version, "city": "Ankara" }),
        )
        .expect("a change"),
    )
    .await?;
    assert_eq!(
        kept.legal_name.as_deref(),
        Some("Acme Lab"),
        "a field nobody mentioned stays"
    );
    let err = fiscal::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(
            json!({ "version": set.version, "city": "Bursa" }),
        )
        .expect("a change"),
    )
    .await
    .expect_err("an old version");
    assert_eq!(err.code, "invoice.stale");

    let draft = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    let invoice = issued(&world, &draft, None).await?;
    assert_eq!(invoice.row.number.as_deref(), Some("ACM2026000000001"));
    Ok(())
}

/// The e-invoice box is set through the door like every other write, so the
/// chain says who changed it, on which partner; the screen beside it warns to
/// check the tax authority's list.
#[tokio::test]
async fn the_e_invoice_box_is_in_the_chain() -> Result<()> {
    let world = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_invoice::actions::definitions())?;
    registry.about(xlarge_module_invoice::actions::SUBJECTS)?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    let ctx = acting(&world.db, &world.handle).await?;
    let found = registry
        .call(
            &ctx,
            "invoice.partner_fiscal",
            json!({ "id": world.customer }),
        )
        .await?;
    registry
        .call(
            &ctx,
            "invoice.set_partner_fiscal",
            json!({ "id": world.customer, "version": found["version"], "eInvoice": true }),
        )
        .await?;
    let entries = audit::all(&world.handle).await?;
    let entry = entries
        .iter()
        .find(|entry| entry.action == "invoice.set_partner_fiscal")
        .expect("the change is in the chain");
    assert_eq!(entry.subject_kind.as_deref(), Some("partner"));
    assert_eq!(entry.subject_id.as_deref(), Some(world.customer.as_str()));
    // The entry keeps what the partner was before the change, so its history
    // says which fields the change touched.
    let before = entry
        .before
        .as_ref()
        .expect("the change keeps a before-image");
    assert_eq!(before["eInvoice"], json!(false), "{before}");

    let marked = registry
        .call(
            &ctx,
            "invoice.partner_fiscal",
            json!({ "id": world.customer }),
        )
        .await?;
    registry
        .call(
            &ctx,
            "invoice.set_partner_fiscal",
            json!({ "id": world.customer, "version": marked["version"], "country": "DE" }),
        )
        .await?;
    let history = audit::read_back(
        &world.handle,
        &audit::Asked {
            subject_kind: Some("partner".into()),
            subject_id: Some(world.customer.clone()),
            ..audit::Asked::default()
        },
        "UTC",
        &xlarge_platform::page::Page::default(),
    )
    .await?;
    let newest = history
        .rows
        .iter()
        .find(|row| row.action == "invoice.set_partner_fiscal")
        .expect("the country change is in the history");
    assert!(
        newest.changed.iter().any(|field| field == "country"),
        "{:?}",
        newest.changed
    );
    assert!(
        !newest.changed.iter().any(|field| field == "eInvoice"),
        "{:?}",
        newest.changed
    );
    let surface = xlarge_module_invoice::SURFACES
        .iter()
        .find(|(name, _)| *name == "invoice.partner_fiscal")
        .expect("the card")
        .1;
    assert!(surface.contains("invoice.e_invoice_hint"));

    // turkish-on-purpose: the warning the company asked for, in the
    // words it gave, read from the Turkish dictionary.
    assert!(xlarge_module_invoice::TR.contains("GİB e-Fatura kayıtlı kullanıcı listesinden"));
    Ok(())
}

/// The e-despatch series starts at EIR and the switch ships off (spec 163).
/// Two letters are refused. Turning the switch on, and marking a partner,
/// changes only those fields. This build still writes no file.
#[tokio::test]
async fn the_despatch_series_starts_at_eir_and_the_switch_ships_off() -> Result<()> {
    let world = ready().await?;
    let own = fiscal::get(&world.handle).await?;
    assert_eq!(own.eirsaliye_letters, "EIR");
    assert!(!own.e_despatch);
    let refused = fiscal::set(
        &world.ctx,
        IdentityChange {
            version: Some(own.version),
            eirsaliye_letters: Some("EI".into()),
            ..IdentityChange::default()
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("two letters").code,
        "invoice.not_three_letters"
    );
    let set = fiscal::set(
        &world.ctx,
        IdentityChange {
            version: Some(own.version),
            eirsaliye_letters: Some("irs".into()),
            e_despatch: Some(true),
            ..IdentityChange::default()
        },
    )
    .await?;
    assert_eq!(set.eirsaliye_letters, "IRS");
    assert!(set.e_despatch);
    assert_eq!(set.efatura_letters, "EFT");
    let partner = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    assert!(!partner.e_despatch);
    let marked = fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: partner.version,
            e_invoice: None,
            e_despatch: Some(true),
            e_profile: None,
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    assert!(marked.e_despatch);
    assert!(!marked.e_invoice);
    let identity = xlarge_module_invoice::SURFACES
        .iter()
        .find(|(name, _)| *name == "invoice.identity")
        .expect("the identity")
        .1;
    assert!(identity.contains("invoice.e_despatch_hint"));
    assert!(identity.contains("eirsaliye_letters"));
    let card = xlarge_module_invoice::SURFACES
        .iter()
        .find(|(name, _)| *name == "invoice.partner_fiscal")
        .expect("the card")
        .1;
    assert!(card.contains("invoice.e_despatch_partner_hint"));
    Ok(())
}

/// The customer's portal lists their own issued invoices: not a draft, not
/// somebody else's.
#[tokio::test]
async fn the_portal_shows_a_customer_only_their_issued_invoices() -> Result<()> {
    let world = ready().await?;
    let mine = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    let mine = issued(&world, &mine, None).await?;
    a_draft(&world, &world.customer, None, &[("1", "20", "KDV20")]).await?;
    let theirs = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.abroad.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        a_line(&theirs, Some("ADVICE"), "1", "10", "KDV0"),
    )
    .await?;
    let theirs = invoices::get(&world.handle, &theirs.row.id).await?;
    issued(&world, &theirs, None).await?;
    let shown = published::issued_for_customer(&world.handle, &world.customer).await?;
    let ids: Vec<&str> = shown
        .iter()
        .map(|invoice| invoice.row.id.as_str())
        .collect();
    assert_eq!(ids, [mine.row.id.as_str()]);
    Ok(())
}

/// Every rule this module names is held, waits for a phase, or is refuted —
/// and each one held has a test above that says so.
#[test]
fn every_rule_named_is_accounted_for() {
    let manifest = xlarge_module_invoice::manifest().expect("a manifest");
    let source = [include_str!("rules.rs"), include_str!("collections.rs")].concat();
    for rule in &manifest.invariants.held {
        assert!(
            source.contains(&format!("// invariant {rule}\n")),
            "rule {rule} is held without a test"
        );
    }
}

/// Two people changing one draft at the version they both read: one change is
/// kept and the other is told the invoice moved, not that it was saved (spec
/// 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_changes_at_one_version_keep_one_and_refuse_the_other() -> Result<()> {
    let world = ready().await?;
    for round in 0..10 {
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
        let mut tasks = Vec::new();
        for days in [30, 60] {
            let ctx = world.ctx.clone();
            let change = InvoiceChange {
                id: draft.row.id.clone(),
                version: draft.row.version,
                partner: None,
                salesperson: None,
                currency: None,
                payment_days: Some(days),
                note: None,
                registered_export: None,
            };
            tasks.push(tokio::spawn(async move {
                invoices::update(&ctx, change).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("invoice.stale".to_string())],
            "round {round}"
        );
    }
    let _ = (&world.db, &world.handle, &world.abroad);
    Ok(())
}

/// Withholding (spec 163, spec 178). The table ships empty. A line takes a
/// code only from it, at the table's fraction. An export exemption and a
/// withholding do not share a line. The UBL file is type TEVKIFAT and carries
/// WithholdingTaxTotal from that code; PayableAmount is the gross less the
/// withheld VAT.
#[tokio::test]
async fn withholding_comes_only_from_the_table_and_the_ubl_carries_it() -> Result<()> {
    let world = ready().await?;
    let listed =
        invoices::withholding_codes(&world.handle, &xlarge_platform::page::Page::default()).await?;
    assert!(listed.rows.is_empty(), "the table ships empty");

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
    let mut unknown = a_line(&draft, None, "1", "10", "KDV20");
    unknown.withholding_code = Some("NO-SUCH".into());
    let err = invoices::add_line(&world.ctx, unknown)
        .await
        .expect_err("a code that is not in the table");
    assert_eq!(err.code, "invoice.unknown_withholding");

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

    let mut held = a_line(&draft, None, "1", "100", "KDV20");
    held.withholding_code = Some("604".into());
    let added = invoices::add_line(&world.ctx, held).await?;
    assert_eq!(added.row.withholding_code.as_deref(), Some("604"));
    assert_eq!(added.row.withholding_fraction, Some(d("0.5")));
    assert_eq!(added.withheld, d("10.00"));

    for (statement, code) in [
        (
            "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 50, \
             description = 'bad', qty = 1dec, unit_price = 10dec, vat_code = 'KDV20', \
             vat_rate = 20dec, withholding_code = '604', withholding_fraction = 0.2dec",
            "invoice.unknown_withholding",
        ),
        (
            "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 51, \
             description = 'bad', qty = 1dec, unit_price = 10dec, vat_code = 'KDV20', \
             vat_rate = 20dec, withholding_code = '604', withholding_fraction = NONE",
            "invoice.withholding_needs_both",
        ),
        (
            "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 52, \
             description = 'bad', qty = 1dec, unit_price = 10dec, vat_code = 'KDV20', \
             vat_rate = 20dec, withholding_code = NONE, withholding_fraction = 0.5dec",
            "invoice.withholding_needs_both",
        ),
        (
            "UPDATE invoice_line SET exemption_code = '301' \
             WHERE invoice = type::record('invoice', $id) AND withholding_code != NONE",
            "invoice.withholding_and_exemption",
        ),
    ] {
        refused_with(direct(&world.handle, statement, &draft.row.id).await, code);
    }

    let mut edge = a_line(&draft, None, "1", "0.05", "KDV20");
    edge.withholding_code = Some("604".into());
    let edge = invoices::add_line(&world.ctx, edge).await?;
    // VAT on 0.05 at 20% is 0.01. Half of that is 0.005, which rounds half up
    // to 0.01, the same way the invoice rounds VAT.
    assert_eq!(edge.vat, d("0.01"));
    assert_eq!(edge.withheld, d("0.01"));

    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = issued(&world, &draft, None).await?;
    assert_eq!(invoice.net, d("100.05"));
    assert_eq!(invoice.vat, d("20.01"));
    assert_eq!(invoice.withheld, d("10.01"));
    assert_eq!(invoice.gross, invoice.net + invoice.vat);
    assert_eq!(invoice.open, invoice.gross - invoice.withheld);
    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::document(&invoice, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert!(
        xml.contains("<cbc:InvoiceTypeCode>TEVKIFAT</cbc:InvoiceTypeCode>"),
        "{xml}"
    );
    assert!(
        xml.contains("<cac:WithholdingTaxTotal>"),
        "document-level withholding: {xml}"
    );
    assert!(
        xml.contains("<cbc:TaxTypeCode>604</cbc:TaxTypeCode>"),
        "the table's code is the TaxTypeCode: {xml}"
    );
    assert!(
        xml.contains("<cbc:Percent>50</cbc:Percent>"),
        "the table's fraction as a percent: {xml}"
    );
    assert!(
        xml.contains(&format!(
            r#"<cbc:TaxInclusiveAmount currencyID="TRY">{}</cbc:TaxInclusiveAmount>"#,
            invoice.gross
        )),
        "{xml}"
    );
    assert!(
        xml.contains(&format!(
            r#"<cbc:PayableAmount currencyID="TRY">{}</cbc:PayableAmount>"#,
            invoice.gross - invoice.withheld
        )),
        "{xml}"
    );
    assert_eq!(xml, ubl::document(&invoice, &seller));

    let abroad = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.abroad.clone(),
            currency: Some("EUR".into()),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let mut export = a_line(&abroad, Some("BUFFER"), "1", "10", "KDV0");
    export.withholding_code = Some("604".into());
    invoices::add_line(&world.ctx, export).await?;
    let abroad = invoices::get(&world.handle, &abroad.row.id).await?;
    let err = issued(&world, &abroad, Some("47.5"))
        .await
        .expect_err("an export line does not also withhold");
    assert_eq!(err.code, "invoice.withholding_and_exemption");
    Ok(())
}

/// TICARI and KAMU profiles, IHRACKAYITLI, and TEVKIFATIADE (spec 178).
#[tokio::test]
async fn ticari_kamu_ihrackayitli_and_tevkifat_iade_are_written() -> Result<()> {
    let world = ready().await?;
    a_whole_seller(&world.ctx).await?;
    let seller = fiscal::get(&world.handle).await?;

    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: Some(true),
            e_despatch: None,
            e_profile: Some("ticari".into()),
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    let ticari = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    let ticari = issued(&world, &ticari, None).await?;
    assert_eq!(ticari.row.profile.as_deref(), Some("ticari"));
    let xml = ubl::document(&ticari, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert!(
        xml.contains("<cbc:ProfileID>TICARIFATURA</cbc:ProfileID>"),
        "{xml}"
    );

    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: Some(true),
            e_despatch: None,
            e_profile: Some("kamu".into()),
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    let kamu = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    // A public body is told which account to pay, so the file is not written
    // without one.
    let err = issued(&world, &kamu, None).await.expect_err("no account");
    assert_eq!(err.code, "invoice.file_needs_iban");
    assert_eq!(err.params["partner"], "Deniz Su");
    xlarge_module_invoice::payee::wire(&Account);
    xlarge_platform::entitlement::grant(&world.db, "acme", "bank", None, None).await?;
    let world = World {
        ctx: acting(&world.db, &world.handle).await?,
        ..world
    };
    let kamu = issued(&world, &kamu, None).await?;
    assert_eq!(kamu.row.profile.as_deref(), Some("kamu"));
    let xml = ubl::document(&kamu, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert!(xml.contains("<cbc:ProfileID>KAMU</cbc:ProfileID>"), "{xml}");

    let draft = a_draft(&world, &world.customer, None, &[("1", "10", "KDV20")]).await?;
    let marked = invoices::update(
        &world.ctx,
        InvoiceChange {
            id: draft.row.id.clone(),
            version: draft.row.version,
            partner: None,
            salesperson: None,
            currency: None,
            payment_days: None,
            note: None,
            registered_export: Some(true),
        },
    )
    .await?;
    let ihrac = issued(&world, &marked, None).await?;
    assert!(ihrac.row.registered_export);
    let xml = ubl::document(&ihrac, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert!(
        xml.contains("<cbc:InvoiceTypeCode>IHRACKAYITLI</cbc:InvoiceTypeCode>"),
        "{xml}"
    );

    world
        .handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = '601', \
             name = 'four tenths', fraction = 0.4dec;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let held = a_draft(&world, &world.customer, None, &[]).await?;
    let mut line = a_line(&held, None, "1", "100", "KDV20");
    line.withholding_code = Some("601".into());
    invoices::add_line(&world.ctx, line).await?;
    let held = invoices::get(&world.handle, &held.row.id).await?;
    let held = issued(&world, &held, None).await?;
    let mut returned = held.clone();
    returned.row.kind = "return".into();
    returned.row.refers_to_number = Some("ABC2026000000001".into());
    returned.row.refers_to_date = Some("2026-09-01".into());
    let xml = ubl::document(&returned, &seller);
    assert!(well_formed(&xml), "{xml}");
    assert!(
        xml.contains("<cbc:InvoiceTypeCode>TEVKIFATIADE</cbc:InvoiceTypeCode>"),
        "{xml}"
    );
    // GeneralWithholdingTaxTotalCheck: the withheld part is on the sale's own
    // file, and a withheld return may not carry it.
    assert!(!xml.contains("<cac:WithholdingTaxTotal>"), "{xml}");
    assert!(!xml.contains("<cbc:TaxTypeCode>601<"), "{xml}");
    let sold = ubl::document(&held, &seller);
    assert!(sold.contains("<cac:WithholdingTaxTotal>"), "{sold}");
    assert!(sold.contains("<cbc:TaxTypeCode>601<"), "{sold}");

    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    let err = fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: Some("no-such".into()),
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await
    .expect_err("an unknown profile");
    assert_eq!(err.code, "invoice.not_an_e_profile");
    Ok(())
}

/// A line refused is the answer, even when the database also refuses to throw
/// its draft away: the caller is told the line's refusal, and the leftover is
/// named in the log rather than lost (design rule 7).
#[tokio::test]
async fn a_line_refused_is_answered_even_when_its_draft_cannot_be_thrown_away() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_invoice_delete ON TABLE invoice
             WHEN $event = 'DELETE' THEN { THROW '{\"code\":\"test.refused\"}' };",
        )
        .await?
        .check()?;

    let refused = published::draft(
        &world.ctx,
        published::DraftInvoice {
            partner: world.customer.clone(),
            note: None,
            lines: vec![published::DraftLine {
                product: None,
                description: "Something".into(),
                qty: d("0"),
                unit_price: d("10"),
                discount: None,
                loyalty_discount: 0,
                vat_code: "KDV20".into(),
            }],
        },
    )
    .await
    .expect_err("a line of zero quantity");
    assert_eq!(refused.code, "invoice.quantity_must_be_positive");

    // The cleanup failed too, so the draft is still there; what matters is
    // that the first refusal was not replaced by the cleanup's.
    let mut response = world
        .handle
        .conn()
        .query("SELECT count() FROM invoice GROUP ALL")
        .await?;
    let counted: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(counted[0]["count"], 1, "the refused cleanup left the draft");

    // A line refused on a brought-in invoice, whose own discard goes
    // through `delete_draft` rather than `published::drop_draft`.
    let refused = invoices::bring(
        &world.ctx,
        published::BroughtInvoice {
            partner: Some(world.customer.clone()),
            partner_kind: None,
            number: "B-1".into(),
            currency: "TRY".into(),
            written_on: "2026-09-30".into(),
            due_on: "2026-10-30".into(),
            total: d("12"),
            paid: Decimal::ZERO,
            lines: vec![published::BroughtLine {
                sku: Some("NO-SUCH".into()),
                description: "Something".into(),
                qty: d("1"),
                unit_price: d("10"),
                vat_code: "KDV20".into(),
            }],
        },
    )
    .await
    .expect_err("a line naming no product");
    assert_eq!(refused.code, "invoice.no_such_product");

    let mut response = world
        .handle
        .conn()
        .query("SELECT count() FROM invoice GROUP ALL")
        .await?;
    let counted: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(counted[0]["count"], 2, "the refused discard left the draft");
    Ok(())
}

/// A loyalty discount reaches the invoice (spec 200): a 12,000-kurus order
/// with a 1,200-kurus discount bills 10,800, and a retry finds the one invoice.
#[tokio::test]
async fn a_loyalty_discount_reaches_the_invoice_once() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        xlarge_module_sales::model::NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    // 1,200 kurus off a 12,000-kurus order, while it is still a draft.
    let statement =
        xlarge_module_sales::published::loyalty_discount_statement("order").expect("an order");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", order.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(order.gross, d("108.00"), "the discounted order gross");
    confirm(&world, &order.row.id).await?;

    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(draft.gross, d("108.00"), "the invoice bills the discount");
    assert_eq!(draft.lines[0].row.loyalty_discount, 1200);
    let again = invoices::from_order(&world.ctx, &order.row.id)
        .await
        .expect_err("one invoice per order");
    assert_eq!(again.code, "invoice.order_has_an_invoice");
    Ok(())
}

/// The discount spreads over mixed-VAT lines and an indivisible kurus still
/// sums exactly: each line keeps its VAT rule and the invoice gross is the
/// order's discounted gross (spec 200).
#[tokio::test]
async fn a_loyalty_discount_over_mixed_vat_sums_exactly() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    for (description, price, vat) in [
        ("Visit".to_string(), "100", "KDV20"),
        ("A small part".to_string(), "50", "KDV1"),
    ] {
        orders::add_line(
            &world.ctx,
            xlarge_module_sales::model::NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: None,
                variant: None,
                description: Some(description),
                qty: d("1"),
                unit: None,
                unit_price: Some(d(price)),
                discount: None,
                vat_code: Some(vat.into()),
            },
        )
        .await?;
    }
    // 120.00 + 50.50 = 170.50 gross; 1,200 kurus off does not divide evenly.
    let statement =
        xlarge_module_sales::published::loyalty_discount_statement("order").expect("an order");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", order.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(order.gross, d("158.50"));
    confirm(&world, &order.row.id).await?;

    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(draft.gross, d("158.50"), "the discounted gross, exactly");
    // Each line's share, in whole kurus, sums to the discount.
    let shares: i64 = draft
        .lines
        .iter()
        .map(|line| line.row.loyalty_discount)
        .sum();
    assert_eq!(shares, 1200);
    Ok(())
}

/// Looking up whether a customer's sales order already has an issued sale
/// invoice reads directly by `sales_order`, ignoring drafts, down payments,
/// cancelled invoices and other partners, and still finds the order after
/// more than 200 newer issued invoices for the same customer.
#[tokio::test]
async fn an_orders_issued_invoice_is_found_however_many_invoices_came_after() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        xlarge_module_sales::model::NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Filter paper".into()),
            qty: d("2"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    confirm(&world, &order.row.id).await?;

    assert!(
        !published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "no invoice yet"
    );

    // A down-payment invoice on the order is not the final sale invoice.
    published::issue_down_payment(&world.ctx, &order.row.id, "pay-1", 5_000).await?;
    assert!(
        !published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "a down-payment invoice does not count as invoicing the order"
    );

    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert!(
        !published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "a draft invoice does not count as issued"
    );

    let done = issued(&world, &draft, None).await?;
    assert!(
        published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "the issued sale invoice is found"
    );
    assert!(
        !published::has_issued_for_order(&world.handle, &world.abroad, &order.row.id).await?,
        "another partner does not see this order as invoiced"
    );

    // Write 205 newer issued invoices for the same customer so the order's
    // invoice falls past issued_for_customer's 200-row cap.
    let mut query = String::new();
    for n in 1..=205u32 {
        let seq = 1000 + n;
        query.push_str(&format!(
            "CREATE type::record('invoice', 'later{n}') SET
                 company = type::record('company', 'the'),
                 number = 'EAR2026{seq:09}',
                 profile = 'earsiv',
                 state = 'issued',
                 kind = 'sale',
                 partner = type::record('partner', $partner),
                 currency = 'TRY',
                 base_currency = 'TRY',
                 places = 2,
                 written_on = '2026-10-01',
                 issued_on = '2026-10-01',
                 due_on = '2026-10-01',
                 payment_days = 0,
                 customer_name = 'Customer',
                 customer_country = 'TR',
                 customer_e_invoice = false,
                 created_by = type::record('app_user', $user),
                 created_at = d'2099-01-01T00:{:02}:{:02}Z';\n",
            n / 60,
            n % 60,
        ));
    }
    world
        .handle
        .conn()
        .query(query)
        .bind(("partner", world.customer.clone()))
        .bind(("user", world.ctx.principal().user.clone()))
        .await?
        .check()?;

    let recent = published::issued_for_customer(&world.handle, &world.customer).await?;
    assert!(
        !recent.iter().any(|row| row.row.id == done.row.id),
        "the order's invoice is now past the 200-row portal window"
    );
    assert!(
        published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "the direct order lookup still finds it past 200 newer invoices"
    );

    // Check that the index on sales_order is used by the query plan.
    let mut explained = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(partner) FROM invoice
             WHERE sales_order = type::record('sales_order', $order)
               AND state = 'issued'
               AND (kind ?? 'sale') = 'sale'
             EXPLAIN",
        )
        .bind(("order", order.row.id.clone()))
        .await?;
    let plan: Vec<serde_json::Value> = explained.take(0)?;
    let plan_text = serde_json::to_string(&plan).expect("plan json");
    assert!(
        plan_text.contains("invoice_sales_order"),
        "expected invoice_sales_order in query plan, got {plan_text}"
    );

    // Once cancelled, the order no longer has an issued invoice.
    invoices::cancel(
        &world.ctx,
        At {
            id: done.row.id.clone(),
            version: done.row.version,
        },
    )
    .await?;
    assert!(
        !published::has_issued_for_order(&world.handle, &world.customer, &order.row.id).await?,
        "a cancelled invoice does not count as issued"
    );
    Ok(())
}

#[tokio::test]
async fn a_brought_number_keeps_its_printed_shape() -> Result<()> {
    let world = ready().await?;
    let input = published::BroughtInvoice {
        partner: Some(world.customer),
        partner_kind: None,
        number: "inv-1".into(),
        currency: "TRY".into(),
        written_on: "2026-09-30".into(),
        due_on: "2026-10-30".into(),
        total: d("12"),
        paid: Decimal::ZERO,
        lines: vec![published::BroughtLine {
            sku: None,
            description: "Something".into(),
            qty: d("1"),
            unit_price: d("10"),
            vat_code: "KDV20".into(),
        }],
    };
    let preview = published::check_brought(&world.ctx, &input)
        .await
        .expect_err("lowercase number");
    let refusal = published::bring(&world.ctx, input)
        .await
        .expect_err("lowercase number");
    assert_eq!(preview.code, refusal.code);
    assert_eq!(preview.field, refusal.field);
    assert_eq!(refusal.code, "invoice.number_shape");
    assert_eq!(refusal.field.as_deref(), Some("number"));
    Ok(())
}

#[test]
fn partner_choices_match_the_form() {
    for source in [
        include_str!("../surfaces/invoice.toml"),
        include_str!("../surfaces/invoices.toml"),
    ] {
        let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
        let pickers = screen.pickers();
        let picker = pickers
            .iter()
            .find(|p| p.from == "partners.list")
            .expect("filtered partners");
        let read = screen
            .reads
            .iter()
            .find(|r| r.key() == picker.key)
            .expect("picker read");
        assert_eq!(read.action, picker.from);
        let args = read.with.as_ref().expect("picker filters");
        assert_eq!(args["kind"].as_str(), Some("customer"));
    }
}
