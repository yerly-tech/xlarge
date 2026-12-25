//! A tax whose amount is a formula, on an invoice (spec 178).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_tax::actions;
use xlarge_module_tax::model::NewRecord;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    ctx: Ctx,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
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
        serde_json::from_value(json!({
            "name": "Ada Kaya", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    Ok(World { ctx, customer })
}

async fn rate(handle: &Handle, code: &str, formula: &str) -> Result<()> {
    actions::create(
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

#[tokio::test]
async fn a_formula_tax_is_the_invoice_vat_in_whole_kurus() -> Result<()> {
    let world = ready().await?;
    let handle = world.ctx.handle();
    rate(handle, "FIVE", "base * 5 / 100").await?;
    rate(handle, "EACH", "quantity * 1.005").await?;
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
            description: Some("Five per cent of the net".into()),
            qty: d("2"),
            unit: None,
            unit_price: d("10"),
            discount: None,
            vat_code: "FIVE".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("A kurus and a half, half up".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("10"),
            discount: None,
            vat_code: "EACH".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(handle, &draft.row.id).await?;
    let five = &draft.lines[0];
    // The rate is still 20. The formula is five per cent of 20.00, which is 1.00.
    assert_eq!(five.row.vat_rate, d("20"));
    assert_eq!(five.row.vat_formula.as_deref(), Some("base * 5 / 100"));
    assert_eq!(five.net, d("20.00"));
    assert_eq!(five.vat, d("1.00"));
    let each = &draft.lines[1];
    assert_eq!(each.vat, d("1.01"));
    let issued = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    assert!(issued.row.number.is_some());
    assert_eq!(issued.lines[0].vat, d("1.00"));
    assert_eq!(issued.lines[1].vat, d("1.01"));
    assert_eq!(issued.vat, d("2.01"));
    assert_eq!(issued.net, d("30.00"));
    assert_eq!(issued.gross, d("32.01"));
    Ok(())
}

#[tokio::test]
async fn a_formula_reads_the_products_weight_volume_and_category() -> Result<()> {
    let world = ready().await?;
    let handle = world.ctx.handle();
    rate(handle, "MEAS", "weight * quantity + volume + category").await?;
    let category = xlarge_module_products::categories::add(
        handle,
        xlarge_module_products::model::NewCategory {
            name: "Measured".into(),
            income_account: None,
            expense_account: None,
            tax: None,
        },
    )
    .await?;
    xlarge_module_products::categories::update(
        handle,
        xlarge_module_products::model::CategoryChange {
            id: category.id.clone(),
            version: category.version,
            name: None,
            income_account: None,
            expense_account: None,
            tax: None,
            formula_code: Some(Some(d("4"))),
        },
    )
    .await?;
    let made = xlarge_module_products::actions::create(
        handle,
        xlarge_module_products::model::NewRecord {
            sku: "wgt-1".into(),
            name: "Weighed".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_products::actions::update(
        handle,
        &made.id,
        xlarge_module_products::model::Change {
            version: made.version,
            category: Some(Some(category.id)),
            weight: Some(Some(d("1.5"))),
            volume: Some(Some(d("0.2"))),
            ..Default::default()
        },
    )
    .await?;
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
            product: Some("wgt-1".into()),
            description: Some("Weighed goods".into()),
            qty: d("2"),
            unit: None,
            unit_price: d("10"),
            discount: None,
            vat_code: "MEAS".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Words only".into()),
            qty: d("2"),
            unit: None,
            unit_price: d("10"),
            discount: None,
            vat_code: "MEAS".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(handle, &draft.row.id).await?;
    // 1.5 * 2 + 0.2 + 4 = 7.20. A line with no product reads zero.
    assert_eq!(draft.lines[0].net, d("20.00"));
    assert_eq!(draft.lines[0].vat, d("7.20"));
    assert_eq!(draft.lines[1].vat, d("0.00"));
    Ok(())
}
