//! An invoice written before it named a company still reads as it did, under
//! `company:the` (spec 189). The field arrives by migration and no existing
//! row is rewritten.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{
    InvoiceFilter, Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine,
};
use xlarge_module_invoice::{collections, down, grids, invoices, notes, published};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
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
    xlarge_module_invoice::migrate(&handle).await?;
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
    Ok(World { handle, ctx })
}

#[tokio::test]
async fn an_invoice_from_before_the_field_still_reads() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE partner:a SET code = 'C1', name = 'Deniz Su', kind = 'customer';
             CREATE invoice:kept SET number = 'EAR2026000000001', profile = 'earsiv',
                 state = 'issued', kind = 'sale', partner = partner:a,
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-09-30', issued_on = '2026-09-30',
                 due_on = '2026-10-30', payment_days = 30,
                 customer_name = 'Deniz Su', customer_country = 'TR',
                 created_by = $owner, version = 1;",
        )
        .await?
        .check()?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON invoice")
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE invoice:old SET number = 'EAR2026000000002', profile = 'earsiv',
                 state = 'issued', kind = 'sale', partner = partner:a,
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-09-29', issued_on = '2026-09-29',
                 due_on = '2026-10-29', payment_days = 30,
                 customer_name = 'Before companies', customer_country = 'TR',
                 created_by = $owner, version = 1;",
        )
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON invoice TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;

    let page = invoices::list(
        world.ctx.handle(),
        Page::default(),
        InvoiceFilter::default(),
        None,
    )
    .await?;
    let numbers: Vec<String> = page
        .rows
        .iter()
        .filter_map(|row| row.number.clone())
        .collect();
    assert!(numbers.iter().any(|number| number == "EAR2026000000001"));
    assert!(numbers.iter().any(|number| number == "EAR2026000000002"));

    let old = invoices::get(world.ctx.handle(), "old").await?;
    assert_eq!(old.row.number.as_deref(), Some("EAR2026000000002"));
    assert_eq!(old.row.customer_name, "Before companies");
    assert_eq!(old.row.state, "issued");
    let kept = invoices::get(world.ctx.handle(), "kept").await?;
    assert_eq!(kept.row.customer_name, "Deniz Su");

    // A later write of the old row still lands. Issued, only the version
    // moves; the number and the customer stay.
    handle
        .conn()
        .query("UPDATE invoice:old SET version = version + 1;")
        .await?
        .check()?;
    let old = invoices::get(world.ctx.handle(), "old").await?;
    assert_eq!(old.row.version, 2);
    assert_eq!(old.row.number.as_deref(), Some("EAR2026000000002"));

    xlarge_module_invoice::migrate(handle).await?;
    let again = invoices::get(world.ctx.handle(), "old").await?;
    assert_eq!(again.row.customer_name, "Before companies");
    let kept = invoices::get(world.ctx.handle(), "kept").await?;
    assert_eq!(kept.row.number.as_deref(), Some("EAR2026000000001"));
    Ok(())
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

#[tokio::test]
async fn each_company_keeps_its_own_invoice_sequence() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let files = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &files, "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;

    let issue = |ctx: Ctx| {
        let customer = customer.clone();
        async move {
            let draft = invoices::create(
                &ctx,
                NewInvoice {
                    partner: customer,
                    currency: None,
                    payment_days: None,
                    note: None,
                },
            )
            .await?;
            invoices::add_line(
                &ctx,
                NewLine {
                    id: draft.row.id.clone(),
                    product: None,
                    description: Some("Analysis".into()),
                    qty: d("1"),
                    unit: None,
                    unit_price: d("100"),
                    discount: None,
                    vat_code: "KDV20".into(),
                    withholding_code: None,
                },
            )
            .await?;
            let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
            invoices::issue(
                &ctx,
                Issuing {
                    id: draft.row.id.clone(),
                    version: draft.row.version,
                    rate: None,
                },
            )
            .await
        }
    };

    let rate = xlarge_module_tax::actions::by_code(&handle, "KDV20")
        .await?
        .expect("the rate");
    xlarge_module_tax::actions::update(
        &handle,
        serde_json::from_value(json!({
            "id": rate.id, "version": rate.version, "declarationTag": "sales-20",
        }))
        .expect("a change"),
    )
    .await?;
    let first = issue(ctx.clone()).await?;
    let second = issue(ctx.clone()).await?;
    assert_eq!(first.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(second.row.number.as_deref(), Some("EAR2026000000002"));

    handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;
    let there = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    let theirs = issue(there.clone()).await?;
    assert_eq!(theirs.row.number.as_deref(), Some("EAR2026000000001"));
    let note = notes::credit_note(
        &there,
        notes::NewNote {
            invoice: theirs.row.id.clone(),
            lines: vec![notes::NewNoteLine {
                position: 1,
                net: d("50"),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    // The note draws the subsidiary's next invoice number, not the first
    // company's. That company's series is still waiting at 3.
    assert_eq!(note.number, "EAR2026000000002");
    collections::record_payment(
        &there,
        NewPayment {
            id: theirs.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("10"),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    let back = collections::start_return(
        &there,
        NewReturn {
            id: theirs.row.id.clone(),
            document_kind: "expense_voucher".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &there,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("0.1"),
        },
    )
    .await?;

    // Somebody of the first company alone: what the books post, what was sold
    // and the VAT by declaration tag are their company's documents only.
    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk@example.com".into(),
            name: "Clerk".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk@example.com", "a long enough password").await?;
    let clerk = Ctx::open(&db, &files, "acme", &clerk_grant.token).await?;
    assert_eq!(clerk.companies(), vec!["the".to_string()]);
    let mut posted: Vec<String> = published::to_post(&clerk, "Europe/Istanbul")
        .await?
        .into_iter()
        .map(|entry| entry.document)
        .collect();
    posted.sort();
    let mut own = vec![
        format!("invoice:{}", first.row.id),
        format!("invoice:{}", second.row.id),
    ];
    own.sort();
    assert_eq!(posted, own);
    let sold = published::sold(clerk.handle(), "2026-09-01", "2026-09-30").await?;
    assert_eq!(sold.iter().map(|line| line.net).sum::<Decimal>(), d("200"));
    let declared = grids::by_tag(clerk.handle()).await?;
    assert_eq!(declared.len(), 1, "{declared:?}");
    assert_eq!((declared[0].base, declared[0].vat), (d("200"), d("40")));
    let all = grids::by_tag(&handle).await?;
    assert_eq!((all[0].base, all[0].vat), (d("300"), d("60")));

    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    let back = Ctx::open(&db, &files, "acme", &grant.token).await?;
    let third = issue(back).await?;
    assert_eq!(third.row.number.as_deref(), Some("EAR2026000000003"));
    Ok(())
}

/// An invoice drafted from an order takes the order's company, even when the
/// session is working in another company the person also belongs to.
#[tokio::test]
async fn an_invoice_from_an_order_takes_the_orders_company() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let files = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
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
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;
    let there = Ctx::open(&db, &files, "acme", &grant.token).await?;
    crate::filing::seller(&there).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    let order = xlarge_module_sales::orders::create(
        &there,
        xlarge_module_sales::orders::NewOrder {
            partner: customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    xlarge_module_sales::orders::add_line(
        &there,
        xlarge_module_sales::model::NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = xlarge_module_sales::orders::get(&there, &order.row.id).await?;
    xlarge_module_sales::orders::confirm(
        &there,
        xlarge_module_sales::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    let home = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(home.current_company().as_deref(), Some("the"));
    let invoice = invoices::from_order(&home, &order.row.id).await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('invoice', $id)")
        .bind(("id", invoice.row.id.clone()))
        .await?;
    let company: Option<String> = response.take(0)?;
    assert_eq!(company.as_deref(), Some("subsidiary"));
    Ok(())
}

/// A down-payment invoice takes the order's company, the same way an invoice
/// drafted from that order does (spec 191). The session is working in another
/// company the person also belongs to.
#[tokio::test]
async fn a_down_payment_invoice_takes_the_orders_company() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let files = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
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
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;
    let there = Ctx::open(&db, &files, "acme", &grant.token).await?;
    crate::filing::seller(&there).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    let order = xlarge_module_sales::orders::create(
        &there,
        xlarge_module_sales::orders::NewOrder {
            partner: customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    xlarge_module_sales::orders::add_line(
        &there,
        xlarge_module_sales::model::NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    let home = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(home.current_company().as_deref(), Some("the"));
    let down_id = down::issue_down_payment(&home, &order.row.id, "dp10000", 10_000).await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('invoice', $id)")
        .bind(("id", down_id))
        .await?;
    let company: Option<String> = response.take(0)?;
    assert_eq!(company.as_deref(), Some("subsidiary"));
    Ok(())
}

/// What is wrong with a refusal, if anything. `asked` names another company's
/// record where it says THEIRS; the answer has to be `refusal`, and word for
/// word what the same question about a record that is not there is answered.
async fn wrongly_refused(
    registry: &Registry,
    who: &Ctx,
    (action, asked, theirs, refusal): (&str, serde_json::Value, &str, &str),
) -> Option<String> {
    let mut told = Vec::new();
    for about in [theirs, "not-there"] {
        let asked = asked.to_string().replace("THEIRS", about);
        let asked = serde_json::from_str(&asked).expect("an input");
        told.push(match registry.call(who, action, asked).await {
            Ok(answer) => format!("answered {answer}"),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.code, err.status, err.field, err.params
            )
            .replace(about, "it"),
        });
    }
    let refused = told[0].starts_with(&format!("{refusal} "));
    (!refused || told[0] != told[1]).then(|| format!("{action} of {theirs}: {told:?}"))
}

/// What one company sold: an invoice, a payment, a return and a price note.
struct SoldBy {
    invoice: String,
    payment: String,
    back: String,
    note: String,
}

async fn sold_by(registry: &Registry, who: &Ctx, customer: &str, price: &str) -> Result<SoldBy> {
    let text = |value: &serde_json::Value| value.as_str().expect("an id").to_string();
    let draft = registry
        .call(who, "invoice.create", json!({ "partner": customer }))
        .await?;
    registry
        .call(
            who,
            "invoice.add_line",
            json!({ "id": draft["id"], "description": "Analysis", "qty": "1",
                    "unitPrice": price, "vatCode": "KDV20" }),
        )
        .await?;
    let draft = invoices::get(who.handle(), &text(&draft["id"])).await?;
    let id = draft.row.id.clone();
    registry
        .call(
            who,
            "invoice.issue",
            json!({ "id": id, "version": draft.row.version }),
        )
        .await?;
    let payment = registry
        .call(
            who,
            "invoice.record_payment",
            json!({ "id": id, "paidOn": "2026-09-30", "amount": "10", "method": "cash" }),
        )
        .await?;
    let back = registry
        .call(
            who,
            "invoice.start_return",
            json!({ "id": id, "documentKind": "expense_voucher", "documentOn": "2026-09-30" }),
        )
        .await?;
    registry
        .call(
            who,
            "invoice.add_return_line",
            json!({ "id": back["id"], "position": 1, "qty": "0.1" }),
        )
        .await?;
    let note = registry
        .call(
            who,
            "invoice.credit_note",
            json!({ "invoice": id, "lines": [{ "position": 1, "net": "5" }] }),
        )
        .await?;
    Ok(SoldBy {
        invoice: id,
        payment: text(&payment["id"]),
        back: text(&back["id"]),
        note: text(&note["id"]),
    })
}

/// Everything a refused write could have touched.
async fn sold_so_far(handle: &Handle) -> Result<Option<String>> {
    handle
        .conn()
        .query(
            "RETURN <string> [(SELECT * FROM invoice ORDER BY id),
                 (SELECT * FROM invoice_line ORDER BY id),
                 (SELECT * FROM invoice_payment ORDER BY id),
                 (SELECT * FROM invoice_return ORDER BY id),
                 (SELECT * FROM invoice_return_line ORDER BY id),
                 (SELECT * FROM invoice_note ORDER BY id)]",
        )
        .await?
        .take(0)
        .map_err(Into::into)
}

/// Every door on a payment, a return and a price note, and what sums them,
/// asked by a person of one company about the other's, both ways.
#[tokio::test]
async fn what_hangs_from_an_invoice_is_not_there_for_the_other_company() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_platform::entitlement::grant(&db, "acme", "invoice", None, None).await?;
    handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    let rate = xlarge_module_tax::actions::by_code(&handle, "KDV20")
        .await?
        .expect("the rate");
    xlarge_module_tax::actions::update(
        &handle,
        serde_json::from_value(json!({
            "id": rate.id, "version": rate.version, "declarationTag": "sales-20",
        }))
        .expect("a change"),
    )
    .await?;
    let mut people = Vec::new();
    for companies in [&["the"][..], &["south"][..], &["the", "south"][..]] {
        let email = format!("{}@example.com", companies.join("-"));
        let person = identity::create_user(
            &handle,
            NewUser {
                email: email.clone(),
                name: "Somebody".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        for company in companies {
            identity::add_company_member(&handle, company, &person.id).await?;
        }
        let grant = identity::sign_in(&handle, &email, "a long enough password").await?;
        people.push(Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?);
    }
    let [first, south, both] = &people[..] else {
        panic!("three people");
    };
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(both).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_invoice::actions::definitions())?;
    let of_first = sold_by(&registry, first, &customer, "100").await?;
    let of_south = sold_by(&registry, south, &customer, "300").await?;

    let before = sold_so_far(&handle).await?;
    let mut wrong = Vec::new();
    for (who, own, other, base) in [
        (first, &of_first, &of_south, "100"),
        (south, &of_south, &of_first, "300"),
    ] {
        let (invoice, payment) = (other.invoice.as_str(), other.payment.as_str());
        let lines = json!([{ "position": 1, "net": "1" }]);
        for row in [
            (
                "invoice.record_payment",
                json!({ "id": "THEIRS", "paidOn": "2026-09-30", "amount": "1", "method": "cash" }),
                invoice,
                "invoice.no_such_invoice",
            ),
            (
                "invoice.start_return",
                json!({ "id": "THEIRS", "documentKind": "expense_voucher",
                        "documentOn": "2026-09-30" }),
                invoice,
                "invoice.no_such_invoice",
            ),
            (
                "invoice.credit_note",
                json!({ "invoice": "THEIRS", "lines": lines }),
                invoice,
                "invoice.no_such_invoice",
            ),
            (
                "invoice.debit_note",
                json!({ "invoice": "THEIRS", "lines": lines }),
                invoice,
                "invoice.no_such_invoice",
            ),
            (
                "invoice.invoice",
                json!({ "id": "THEIRS" }),
                invoice,
                "invoice.no_such_invoice",
            ),
        ] {
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        // A payment and a return are refused, and in the words of one that is
        // not there.
        for row in [
            (
                "invoice.payment",
                json!({ "id": "THEIRS" }),
                payment,
                "invoice.no_such_payment",
            ),
            (
                "invoice.void_payment",
                json!({ "id": "THEIRS", "version": 1, "voidReason": "not theirs" }),
                payment,
                "invoice.no_such_payment",
            ),
            (
                "invoice.return",
                json!({ "id": "THEIRS" }),
                other.back.as_str(),
                "invoice.no_such_return",
            ),
            (
                "invoice.return_sheet",
                json!({ "id": "THEIRS" }),
                other.back.as_str(),
                "invoice.no_such_return",
            ),
            (
                "invoice.add_return_line",
                json!({ "id": "THEIRS", "position": 1, "qty": "0.1" }),
                other.back.as_str(),
                "invoice.no_such_return",
            ),
            (
                "invoice.void_return",
                json!({ "id": "THEIRS", "version": 1, "voidReason": "not theirs" }),
                other.back.as_str(),
                "invoice.no_such_return",
            ),
        ] {
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        for (action, asked) in [
            ("invoice.invoices", json!({})),
            ("invoice.receivables", json!({ "show": "all" })),
            ("invoice.receivables", json!({ "query": "Deniz" })),
            ("invoice.credits", json!({})),
            ("invoice.aging", json!({})),
        ] {
            let told = registry.call(who, action, asked).await?.to_string();
            for word in [invoice, payment, &other.back, &other.note] {
                if told.contains(word) {
                    wrong.push(format!("{action} shows {word}: {told}"));
                }
            }
        }
        // The sums are of one's own documents alone.
        let declared = grids::by_tag(who.handle()).await?;
        assert_eq!(declared.len(), 1, "{declared:?}");
        assert_eq!(declared[0].base, d(base));
        let month = registry
            .call(who, "invoice.invoiced_month", json!({ "month": "2026-09" }))
            .await?;
        assert_eq!(month["rows"].as_array().map(Vec::len), Some(1), "{month}");
        let posted: Vec<String> = published::to_post(who, "Europe/Istanbul")
            .await?
            .into_iter()
            .map(|entry| entry.document)
            .collect();
        for (of, there) in [(own, true), (other, false)] {
            for id in [&of.invoice, &of.payment, &of.back, &of.note] {
                assert_eq!(
                    posted.iter().any(|document| document.contains(id.as_str())),
                    there,
                    "{id} in {posted:?}"
                );
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(sold_so_far(&handle).await?, before, "a refused write wrote");

    // Each on their own, somebody of both, and the server's own handle.
    for (who, own) in [
        (first, &of_first),
        (south, &of_south),
        (both, &of_first),
        (both, &of_south),
    ] {
        for (action, id) in [
            ("invoice.payment", &own.payment),
            ("invoice.return", &own.back),
            ("invoice.invoice", &own.invoice),
        ] {
            registry.call(who, action, json!({ "id": id })).await?;
        }
        collections::payment(&handle, &own.payment).await?;
        notes::get(&handle, &own.note).await?;
    }
    let system = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    for everything in [both, &system] {
        assert_eq!(grids::by_tag(everything.handle()).await?[0].base, d("400"));
        let posted = published::to_post(everything, "Europe/Istanbul").await?;
        assert_eq!(posted.len(), 8, "{posted:?}");
    }
    // A tag rewritten in one company stays as it was in the other.
    registry
        .call(
            south,
            "invoice.rewrite_tax_tags",
            json!({ "fromOn": "2026-09-01", "oldTag": "sales-20", "newTag": "southern" }),
        )
        .await?;
    assert_eq!(grids::by_tag(first.handle()).await?[0].tag, "sales-20");
    assert_eq!(grids::by_tag(south.handle()).await?[0].tag, "southern");
    Ok(())
}
