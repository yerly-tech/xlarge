//! An invoice from company A to company B creates B's bill once (spec 189).
//! The supplier is A's partner. The lines, the dates and the currency are
//! the invoice's. There is no purchase order. Issuing again leaves the one
//! bill. The source is unique in the database. A person who is not in B
//! cannot read the bill. Cancelling the invoice cancels a draft bill, and
//! warns when the bill is already posted.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{intercompany as invoice_side, invoices};
use xlarge_module_purchase::intercompany;
use xlarge_module_purchase::model::At;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(crate) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(crate) struct World {
    pub(crate) db: Db,
    files: Store,
    pub(crate) handle: Handle,
    pub(crate) owner: Ctx,
}

pub(crate) async fn ready() -> Result<World> {
    ready_with_purchase(true).await
}

pub(crate) async fn ready_with_purchase(purchase: bool) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-16T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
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
    if purchase {
        xlarge_module_purchase::migrate(&handle).await?;
        xlarge_module_purchase::seed(&handle).await?;
        xlarge_platform::entitlement::grant(&db, "acme", "purchase", None, None).await?;
    }
    invoice_side::wire(&crate::intercompany_issued::Meanwhile);
    xlarge_platform::company_partner::wire(&xlarge_module_invoice::company_partner::MAKER);

    let files = Store::in_memory();
    let owner_user = identity::create_user(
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
    let owner = Ctx::open(&db, &files, "acme", &grant.token).await?;
    let session = owner.principal().session.clone();
    identity::add_company(
        &handle,
        session.as_deref(),
        &owner_user.id,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let owner = Ctx::open(&db, &files, "acme", &grant.token).await?;
    // Every file names both sides by their tax numbers.
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    handle
        .conn()
        .query(
            "UPDATE partner SET tax_number = '1111111114', version = version + 1
             WHERE name = 'South';
             UPDATE partner SET tax_number = '2222222224', version = version + 1
             WHERE tax_number = NONE;",
        )
        .await?
        .check()?;
    Ok(World {
        db,
        files,
        handle,
        owner,
    })
}

async fn bill_rows(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query("SELECT source FROM intercompany_bill")
        .await?;
    response.take(0).map_err(Into::into)
}

async fn issue_to(world: &World, partner: &str) -> Result<xlarge_module_invoice::model::Invoice> {
    let draft = invoices::create(
        &world.owner,
        NewInvoice {
            partner: partner.to_string(),
            currency: None,
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.owner,
        NewLine {
            id: draft.row.id.clone(),
            product: Some("ACID".into()),
            description: None,
            qty: d("2"),
            unit: None,
            unit_price: d("50"),
            discount: Some(d("10")),
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(world.owner.handle(), &draft.row.id).await?;
    invoices::issue(
        &world.owner,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// The other company's bill is due the day the issued invoice is, not the day
/// its draft would have been.
#[tokio::test]
async fn the_bill_of_an_invoice_issued_later_is_due_from_the_issue_day() -> Result<()> {
    let world = ready().await?;
    let theirs = identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("company B has a partner");
    let draft = invoices::create(
        &world.owner,
        NewInvoice {
            partner: theirs,
            currency: None,
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.owner,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("50"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(world.owner.handle(), &draft.row.id).await?;
    // Half past midnight on the 2nd in Istanbul, still the 1st in UTC.
    world
        .db
        .set_clock(Clock::fixed("2026-12-01T21:30:00Z").expect("an instant"));
    let issued = invoices::issue(
        &world.owner,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM intercompany_bill WHERE source = $source")
        .bind(("source", issued.row.id.clone()))
        .await?;
    let bill: Option<String> = response.take(0)?;
    let bill = intercompany::get(world.owner.handle(), &bill.expect("the bill")).await?;
    assert_eq!(bill.issued_on, "2026-12-02");
    assert_eq!(bill.due_on, "2026-12-16");
    assert_eq!(issued.row.due_on, bill.due_on);
    Ok(())
}

#[tokio::test]
async fn an_invoice_to_the_other_company_creates_its_bill_once() -> Result<()> {
    let world = ready().await?;
    assert_eq!(world.owner.current_company().as_deref(), Some("the"));
    let product = xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let ours = identity::company_of(&world.handle, "the")
        .await?
        .partner
        .expect("company A has a partner");
    let theirs = identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("company B has a partner");

    let issued = issue_to(&world, &theirs).await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(bill_rows(&world.handle).await?.len(), 1);

    let again = invoices::issue(
        &world.owner,
        Issuing {
            id: issued.row.id.clone(),
            version: issued.row.version,
            rate: None,
        },
    )
    .await;
    assert_eq!(again.expect_err("it is issued").code, "invoice.not_a_draft");
    assert_eq!(bill_rows(&world.handle).await?.len(), 1);

    let rows = bill_rows(&world.handle).await?;
    assert_eq!(rows[0]["source"], issued.row.id);
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM intercompany_bill WHERE source = $source")
        .bind(("source", issued.row.id.clone()))
        .await?;
    let bill_id: Option<String> = response.take(0)?;
    let bill_id = bill_id.expect("the bill");
    let bill = intercompany::get(world.owner.handle(), &bill_id).await?;
    assert_eq!(bill.company, "south");
    assert_eq!(bill.supplier, ours);
    assert_eq!(bill.currency, "TRY");
    assert_eq!(bill.issued_on, "2026-11-16");
    assert_eq!(bill.due_on, "2026-11-30");
    assert_eq!(bill.state, "draft");
    assert_eq!(bill.lines.len(), 1);
    assert_eq!(bill.lines[0].product.as_deref(), Some(product.id.as_str()));
    assert_eq!(bill.lines[0].qty, d("2"));
    assert_eq!(bill.lines[0].unit_price, d("50"));
    assert_eq!(bill.lines[0].vat_rate, d("20"));
    assert_eq!(bill.lines[0].discount, d("10"));
    assert_eq!(bill.lines[0].withholding_code, None);
    assert_eq!(bill.lines[0].withholding_fraction, None);
    assert_eq!(bill.withheld, d("0"));

    let mut response = world
        .handle
        .conn()
        .query("SELECT * FROM intercompany_bill WHERE source = $source")
        .bind(("source", issued.row.id.clone()))
        .await?;
    let raw: Vec<serde_json::Value> = response.take(0)?;
    assert!(
        raw[0].get("purchase_order").is_none(),
        "this bill has no purchase order"
    );

    let duplicate = world
        .handle
        .conn()
        .query(
            "CREATE intercompany_bill SET
                 company = type::record('company', 'south'),
                 source = $source,
                 supplier = type::record('partner', $supplier),
                 currency = 'TRY',
                 issued_on = '2026-11-16',
                 due_on = '2026-11-30',
                 state = 'draft'",
        )
        .bind(("source", issued.row.id.clone()))
        .bind(("supplier", ours.clone()))
        .await?
        .check();
    let err = AppError::from(duplicate.expect_err("the source is unique"));
    assert_eq!(err.code, "db.duplicate");
    assert_eq!(
        err.params.get("index").map(String::as_str),
        Some("intercompany_bill_source")
    );
    assert_eq!(bill_rows(&world.handle).await?.len(), 1);

    let staff_user = identity::create_user(
        &world.handle,
        NewUser {
            email: "staff@example.com".into(),
            name: "Staff".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "the", &staff_user.id).await?;
    let staff_grant =
        identity::sign_in(&world.handle, "staff@example.com", "a long enough password").await?;
    let staff = Ctx::open(&world.db, &world.files, "acme", &staff_grant.token).await?;
    let hidden = intercompany::get(staff.handle(), &bill_id).await;
    assert_eq!(
        hidden.expect_err("company A does not open B's bill").code,
        "purchase.no_such_intercompany"
    );
    let seen = intercompany::get(world.owner.handle(), &bill_id).await?;
    assert_eq!(seen.state, "draft");

    let cancelled = invoices::cancel(
        &world.owner,
        xlarge_module_invoice::model::At {
            id: issued.row.id.clone(),
            version: issued.row.version,
        },
    )
    .await?;
    assert!(cancelled.intercompany_warning.is_none());
    let cancelled_bill = intercompany::get(world.owner.handle(), &bill_id).await?;
    assert_eq!(cancelled_bill.state, "cancelled");

    let second = issue_to(&world, &theirs).await?;
    assert_eq!(bill_rows(&world.handle).await?.len(), 2);
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM intercompany_bill WHERE source = $source")
        .bind(("source", second.row.id.clone()))
        .await?;
    let second_id: Option<String> = response.take(0)?;
    let second_id = second_id.expect("the second bill");
    let posted = intercompany::post(
        &world.owner,
        At {
            id: second_id.clone(),
            version: 1,
        },
    )
    .await?;
    assert_eq!(posted.state, "posted");
    let warned = invoices::cancel(
        &world.owner,
        xlarge_module_invoice::model::At {
            id: second.row.id,
            version: second.row.version,
        },
    )
    .await?;
    assert_eq!(
        warned.intercompany_warning.as_deref(),
        Some("purchase.intercompany_posted")
    );
    let left = intercompany::get(world.owner.handle(), &second_id).await?;
    assert_eq!(left.state, "posted");

    let ordinary = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Deniz Su",
            "kind": "customer",
            "taxNumber": "1234567890"
        }))
        .expect("a customer"),
    )
    .await?;
    let plain = issue_to(&world, &ordinary.id).await?;
    assert_eq!(plain.row.state, "issued");
    assert!(plain.intercompany_warning.is_none());
    assert_eq!(bill_rows(&world.handle).await?.len(), 2);
    Ok(())
}

/// Posting the bill is a supplier invoice of B: stock or the cost of goods,
/// the VAT and the payable, in B's purchase journal, while the person
/// posting is working in A (spec 189, 2026-11-16).
#[tokio::test]
async fn a_posted_bill_uses_the_supplier_invoice_path_in_the_other_company() -> Result<()> {
    let world = ready().await?;
    assert_eq!(world.owner.current_company().as_deref(), Some("the"));
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::ledger::seed(&world.handle).await?;
    xlarge_module_accounting::posting::seed(&world.handle).await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ADVICE".into(),
            name: "Advice".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    let supplier = identity::company_of(&world.handle, "the")
        .await?
        .partner
        .expect("company A has a partner");
    let customer = identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("company B has a partner");

    let stocked = issue_product(&world, &customer, "ACID", d("2"), d("50"), Some(d("10"))).await?;
    let stocked_bill = bill_for(&world.handle, &stocked.row.id).await?;
    let posted = intercompany::post(
        &world.owner,
        At {
            id: stocked_bill,
            version: 1,
        },
    )
    .await?;
    assert_eq!(posted.state, "posted");
    assert_eq!(world.owner.current_company().as_deref(), Some("the"));
    post_due(&world).await?;
    let stock_doc = format!("supplier_invoice:{}:stock", posted.id);
    let vat_doc = format!("supplier_invoice:{}", posted.id);
    assert_eq!(
        journal_of(&world.handle, &stock_doc).await?,
        ("south".into(), "purchase".into())
    );
    assert_eq!(
        journal_of(&world.handle, &vat_doc).await?,
        ("south".into(), "purchase".into())
    );
    assert_eq!(
        lines_of(&world.handle, &stock_doc).await?,
        vec![
            ("153".into(), d("90"), d("0"), None),
            ("320".into(), d("0"), d("90"), Some(supplier.clone())),
        ]
    );
    assert_eq!(
        lines_of(&world.handle, &vat_doc).await?,
        vec![
            ("191".into(), d("18"), d("0"), None),
            ("320".into(), d("0"), d("18"), Some(supplier.clone())),
        ]
    );

    let service = issue_product(&world, &customer, "ADVICE", d("1"), d("40"), None).await?;
    let service_bill = bill_for(&world.handle, &service.row.id).await?;
    let posted = intercompany::post(
        &world.owner,
        At {
            id: service_bill,
            version: 1,
        },
    )
    .await?;
    post_due(&world).await?;
    let cost_doc = format!("supplier_invoice:{}:cost", posted.id);
    assert_eq!(
        journal_of(&world.handle, &cost_doc).await?,
        ("south".into(), "purchase".into())
    );
    assert_eq!(
        lines_of(&world.handle, &cost_doc).await?,
        vec![
            ("621".into(), d("40"), d("0"), None),
            ("320".into(), d("0"), d("40"), Some(supplier)),
        ]
    );
    Ok(())
}

/// An invoice that withholds VAT is mirrored with its withholding, and the
/// bill waits: the books have no account for the part the buyer pays to the
/// tax office, so posting it would owe the supplier the whole VAT.
#[tokio::test]
async fn a_bill_whose_invoice_withheld_vat_is_not_posted() -> Result<()> {
    let world = ready().await?;
    xlarge_module_invoice::published::load_withholding_codes(
        &world.handle,
        &[xlarge_module_invoice::published::WithholdingToLoad {
            code: "604".into(),
            name: "Half of the VAT".into(),
            fraction: d("0.5"),
        }],
    )
    .await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ADVICE".into(),
            name: "Advice".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    let customer = identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("company B has a partner");
    let draft = invoices::create(
        &world.owner,
        NewInvoice {
            partner: customer,
            currency: None,
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    // One line withholds and one does not: the whole bill waits.
    for withholding_code in [Some("604".to_string()), None] {
        invoices::add_line(
            &world.owner,
            NewLine {
                id: draft.row.id.clone(),
                product: Some("ADVICE".into()),
                description: None,
                qty: d("1"),
                unit: None,
                unit_price: d("1000"),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code,
            },
        )
        .await?;
    }
    let draft = invoices::get(world.owner.handle(), &draft.row.id).await?;
    let issued = invoices::issue(
        &world.owner,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(issued.row.state, "issued", "company A's invoice goes out");
    assert_eq!(issued.withheld, d("100"));

    let bill = bill_for(&world.handle, &issued.row.id).await?;
    let mirrored = intercompany::get(world.owner.handle(), &bill).await?;
    assert_eq!(mirrored.state, "draft");
    assert_eq!(mirrored.withheld, issued.withheld);
    assert_eq!(mirrored.lines.len(), 2);
    assert_eq!(mirrored.lines[0].withholding_code.as_deref(), Some("604"));
    assert_eq!(mirrored.lines[0].withholding_fraction, Some(d("0.5")));
    assert_eq!(mirrored.lines[1].withholding_code, None);
    assert_eq!(mirrored.lines[1].withholding_fraction, None);
    let refused = intercompany::post(
        &world.owner,
        At {
            id: bill.clone(),
            version: 1,
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("the bill withholds VAT").code,
        "purchase.intercompany_withholding"
    );
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due' \
             AND string::contains(payload.document, $bill)",
        )
        .bind(("bill", bill.clone()))
        .await?;
    let due: Vec<serde_json::Value> = response.take(0)?;
    assert!(due.is_empty(), "nothing is told to the books: {due:?}");
    let left = intercompany::get(world.owner.handle(), &bill).await?;
    assert_eq!((left.state.as_str(), left.version), ("draft", 1));
    Ok(())
}

async fn issue_product(
    world: &World,
    partner: &str,
    sku: &str,
    qty: Decimal,
    price: Decimal,
    discount: Option<Decimal>,
) -> Result<xlarge_module_invoice::model::Invoice> {
    let draft = invoices::create(
        &world.owner,
        NewInvoice {
            partner: partner.to_string(),
            currency: None,
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.owner,
        NewLine {
            id: draft.row.id.clone(),
            product: Some(sku.into()),
            description: None,
            qty,
            unit: None,
            unit_price: price,
            discount,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(world.owner.handle(), &draft.row.id).await?;
    invoices::issue(
        &world.owner,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

async fn bill_for(handle: &Handle, source: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM intercompany_bill WHERE source = $source")
        .bind(("source", source.to_string()))
        .await?;
    response
        .take::<Option<String>>(0)?
        .ok_or_else(|| AppError::not_found("purchase.no_such_intercompany"))
}

pub(crate) async fn post_due(world: &World) -> Result<()> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await?;
    let payloads: Vec<serde_json::Value> = response.take(0)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.owner, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.owner).await?;
    Ok(())
}

async fn journal_of(handle: &Handle, document: &str) -> Result<(String, String)> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(company) AS company, journal FROM journal_entry \
             WHERE document = $document AND source = 'posting' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.to_string()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    let row = rows
        .first()
        .ok_or_else(|| AppError::not_found("accounting.no_such_entry"))?;
    Ok((
        row["company"].as_str().unwrap_or_default().to_string(),
        row["journal"].as_str().unwrap_or_default().to_string(),
    ))
}

pub(crate) async fn lines_of(
    handle: &Handle,
    document: &str,
) -> Result<Vec<(String, Decimal, Decimal, Option<String>)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry \
             WHERE document = $document AND source = 'posting' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.to_string()))
        .await?;
    let id: Option<String> = response.take(0)?;
    let entry = xlarge_module_accounting::ledger::entry(handle, &id.unwrap_or_default()).await?;
    Ok(entry
        .lines
        .into_iter()
        .map(|line| (line.account, line.debit, line.credit, line.partner))
        .collect())
}

#[tokio::test]
async fn cancelling_after_purchase_is_off_still_settles_the_mirror() -> Result<()> {
    let world = ready().await?;
    let south = identity::company_of(&world.handle, "south")
        .await?
        .partner
        .unwrap();
    xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({"sku":"ACID","name":"Acid","unit":"KG"})).unwrap(),
    )
    .await?;
    let draft = issue_to(&world, &south).await?;
    let posted = issue_to(&world, &south).await?;
    let draft_id = bill_for(&world.handle, &draft.row.id).await?;
    let posted_id = bill_for(&world.handle, &posted.row.id).await?;
    assert_eq!(
        intercompany::get(world.owner.handle(), &draft_id)
            .await?
            .state,
        "draft"
    );
    intercompany::post(
        &world.owner,
        At {
            id: posted_id.clone(),
            version: 1,
        },
    )
    .await?;
    xlarge_platform::entitlement::revoke(&world.db, "acme", "purchase").await?;
    let ctx = Ctx::system(&world.db, &world.files, "acme").await?;
    assert!(!ctx.workspace_has("purchase"));
    for (invoice, id, state, warning) in [
        (draft, draft_id, "cancelled", None),
        (
            posted,
            posted_id,
            "posted",
            Some("purchase.intercompany_posted"),
        ),
    ] {
        let answer = invoices::cancel(
            &ctx,
            xlarge_module_invoice::model::At {
                id: invoice.row.id,
                version: invoice.row.version,
            },
        )
        .await?;
        assert_eq!(answer.intercompany_warning.as_deref(), warning);
        assert_eq!(
            intercompany::get(world.owner.handle(), &id).await?.state,
            state
        );
    }
    Ok(())
}
