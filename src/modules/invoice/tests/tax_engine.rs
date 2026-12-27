//! The workspace's tax policy. Today's invoices stay price-excluded and
//! rounded per line. Included prices and rounding per document change what
//! `get` works out, in whole kurus.

use rust_decimal::Decimal;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{NewInvoice, NewLine};
use xlarge_module_invoice::tax_engine::{self, NewTaxGroup, PolicyChange};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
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
        serde_json::from_value(serde_json::json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    Ok(World { ctx, customer })
}

async fn draft(
    world: &World,
    lines: &[(&str, &str)],
) -> Result<xlarge_module_invoice::model::Invoice> {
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
    for (price, vat) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: Decimal::ONE,
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: (*vat).into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    invoices::get(world.ctx.handle(), &draft.row.id).await
}

#[tokio::test]
async fn the_policy_changes_what_an_invoice_comes_to() -> Result<()> {
    let world = ready().await?;
    let today = tax_engine::policy(world.ctx.handle()).await?;
    assert!(today.is_today());

    let ordinary = draft(&world, &[("100", "KDV20")]).await?;
    assert_eq!(ordinary.net, d("100.00"));
    assert_eq!(ordinary.vat, d("20.00"));
    assert_eq!(ordinary.lines[0].gross, d("120.00"));

    tax_engine::set_policy(
        &world.ctx,
        PolicyChange {
            price_included: true,
            rounding: "line".into(),
        },
    )
    .await?;
    let included = draft(&world, &[("120", "KDV20")]).await?;
    assert_eq!(included.net, d("100.00"));
    assert_eq!(included.vat, d("20.00"));
    assert_eq!(included.lines[0].gross, d("120.00"));

    tax_engine::set_policy(
        &world.ctx,
        PolicyChange {
            price_included: false,
            rounding: "total".into(),
        },
    )
    .await?;
    let drifted = draft(&world, &[("1.05", "KDV10"), ("1.05", "KDV10")]).await?;
    assert_eq!(drifted.lines[0].vat, d("0.11"));
    assert_eq!(drifted.lines[1].vat, d("0.10"));
    assert_eq!(drifted.vat, d("0.21"));

    // turkish-on-purpose: a tax group named as a Turkish workspace names its
    // special consumption tax; the name is a workspace's data.
    let group = tax_engine::add_group(
        &world.ctx,
        NewTaxGroup {
            code: "otv".into(),
            name: "ÖTV".into(),
        },
    )
    .await?;
    assert_eq!(group.code, "OTV");
    let again = tax_engine::add_group(
        &world.ctx,
        NewTaxGroup {
            code: "OTV".into(),
            name: "again".into(),
        },
    )
    .await
    .expect_err("a code is taken once");
    assert_eq!(again.code, "invoice.tax_group_taken");
    Ok(())
}
