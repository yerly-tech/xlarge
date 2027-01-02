//! Five journals. Each entry belongs to one and takes its number from that
//! journal's own series. A posting chooses the journal from the document's kind.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::model::{NewEntry, NewLine as JournalLine, Reversing};
use xlarge_module_accounting::{intake, ledger, posting};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_platform::books::kind;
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
    supplier: String,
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
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    posting::seed(&handle).await?;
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
    xlarge_module_invoice::identity::set(
        &ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let partner = |body: serde_json::Value| async {
        Ok::<String, AppError>(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(body).expect("a partner"),
            )
            .await?
            .id,
        )
    };
    let customer = partner(json!({
        "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
    }))
    .await?;
    let supplier = partner(json!({ "name": "Reagent Co", "kind": "supplier" })).await?;
    Ok(World {
        handle,
        ctx,
        customer,
        supplier,
    })
}

fn hand(description: &str) -> NewEntry {
    NewEntry {
        year_end: None,
        day: Some("2026-09-30".into()),
        description: description.into(),
        lines: vec![
            JournalLine {
                account: "100".into(),
                partner: None,
                debit: Some(Decimal::from(10)),
                credit: None,
                note: None,
            },
            JournalLine {
                account: "102".into(),
                partner: None,
                debit: None,
                credit: Some(Decimal::from(10)),
                note: None,
            },
        ],
    }
}

#[derive(Deserialize, SurrealValue)]
struct Standing {
    id: String,
    journal: String,
    number: String,
}

async fn standing(handle: &Handle, document: &str) -> Result<Standing> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, journal, number FROM journal_entry
             WHERE document = $document AND source = 'posting' ORDER BY id LIMIT 1",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Standing> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("accounting.no_such_entry"))
}

async fn an_invoice(world: &World) -> Result<String> {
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
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: Decimal::from(1),
            unit: None,
            unit_price: Decimal::from(100),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    Ok(draft.row.id)
}

#[tokio::test]
async fn each_journal_numbers_its_own_entries() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(&world.ctx, hand("Opening cash")).await?;
    assert_eq!(first.journal, "general");
    assert!(first.number.starts_with("YEV-2026-"));

    let sale_a = an_invoice(&world).await?;
    let sale_b = an_invoice(&world).await?;
    intake::keep(
        &world.ctx,
        &json!({
            "document": "bill:1",
            "kind": kind::RECEIPT_STOCK,
            "day": "2026-09-30",
            "reference": "BILL-1",
            "amount": "50.00",
            "partner": world.supplier,
        }),
    )
    .await?;
    intake::keep(
        &world.ctx,
        &json!({
            "document": "pay:cash1",
            "kind": kind::SUPPLIER_PAYMENT_CASH,
            "day": "2026-09-30",
            "reference": "PAY-1",
            "amount": "10.00",
            "partner": world.supplier,
        }),
    )
    .await?;
    intake::keep(
        &world.ctx,
        &json!({
            "document": "expense:paid1",
            "kind": kind::EXPENSE_PAID,
            "day": "2026-09-30",
            "reference": "EXP-1",
            "amount": "40.00",
            "account": "102",
        }),
    )
    .await?;
    posting::run(&world.ctx).await?;

    let sale_a = standing(&world.handle, &format!("invoice:{sale_a}")).await?;
    let sale_b = standing(&world.handle, &format!("invoice:{sale_b}")).await?;
    assert_eq!(sale_a.journal, "sales");
    assert_eq!(sale_b.journal, "sales");
    let mut sales = [sale_a.number, sale_b.number];
    sales.sort();
    assert_eq!(sales[0], "SAT-2026-000001");
    assert_eq!(sales[1], "SAT-2026-000002");

    let bill = standing(&world.handle, "bill:1").await?;
    assert_eq!(bill.journal, "purchase");
    assert_eq!(bill.number, "ALS-2026-000001");

    let cash = standing(&world.handle, "pay:cash1").await?;
    assert_eq!(cash.journal, "cash");
    assert_eq!(cash.number, "NAK-2026-000001");

    let bank = standing(&world.handle, "expense:paid1").await?;
    assert_eq!(bank.journal, "bank");
    assert_eq!(bank.number, "BNK-2026-000001");

    let second = ledger::add_entry(&world.ctx, hand("Petty cash")).await?;
    assert_eq!(second.journal, "general");
    assert_eq!(second.number, "YEV-2026-000002");

    let reversed = ledger::reverse(
        &world.ctx,
        Reversing {
            id: first.id.clone(),
            day: None,
            reason: Some("wrong day".into()),
        },
    )
    .await?;
    assert_eq!(reversed.journal, "general");
    assert_eq!(reversed.number, "YEV-2026-000003");
    assert_eq!(reversed.reverses.as_deref(), Some(first.number.as_str()));

    let sale_back = ledger::reverse(
        &world.ctx,
        Reversing {
            id: sale_a.id,
            day: None,
            reason: None,
        },
    )
    .await?;
    assert_eq!(sale_back.journal, "sales");
    assert_eq!(sale_back.number, "SAT-2026-000003");
    Ok(())
}
