//! Stock answers sales' cost port with the moving average it already keeps.
//!
//! No new valuation. An unpriced receipt is unknown, never zero. A recorded
//! value of nothing is a real zero.

use rust_decimal::Decimal;
use xlarge_module_products::model::NewRecord;
use xlarge_module_stock::unit_cost;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

async fn ready() -> Result<(Db, Handle, String)> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:stock SET code = 'STOCK', name = 'Warehouse',
                 kind = 'internal';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    Ok((db, handle, user.id))
}

async fn product(handle: &Handle, sku: &str) -> Result<String> {
    let made = xlarge_module_products::actions::create(
        handle,
        NewRecord {
            sku: sku.into(),
            name: sku.into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    Ok(made.id)
}

async fn receive(
    handle: &Handle,
    by: &str,
    product: &str,
    qty: &str,
    value: Option<&str>,
) -> Result<()> {
    let with_value = value.is_some();
    handle
        .guarded(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 location = type::record('stock_location', 'stock'),
                 qty = type::decimal($qty),
                 value = IF $with_value THEN type::decimal($value) ELSE NONE END,
                 reason = 'receipt',
                 by = type::record('app_user', $by)",
        )
        .bind("product", product)
        .bind("qty", qty)
        .bind("with_value", with_value)
        .bind("value", value.unwrap_or("0"))
        .bind("by", by)
        .run()
        .await?;
    Ok(())
}

#[tokio::test]
async fn the_moving_average_is_the_unit_cost_and_an_unpriced_one_is_unknown() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle, "ACID-1").await?;
    let bare = product(&handle, "BARE").await?;
    let free = product(&handle, "FREE").await?;

    assert_eq!(unit_cost::moving_kurus(&handle, &acid, 2).await?, None);
    assert_eq!(unit_cost::moving_kurus(&handle, "  ", 2).await?, None);

    receive(&handle, &who, &bare, "4", None).await?;
    let unpriced = unit_cost::moving_kurus(&handle, &bare, 2).await?;
    assert_eq!(unpriced, None);
    assert_ne!(unpriced, Some(0));

    // Four kilograms paid 10 lira: 2.50 a unit, 250 kuruş.
    receive(&handle, &who, &acid, "4", Some("10")).await?;
    assert_eq!(unit_cost::moving_kurus(&handle, &acid, 2).await?, Some(250));

    // A recorded value of nothing is a real zero, not the unknown answer.
    receive(&handle, &who, &free, "4", Some("0")).await?;
    assert_eq!(unit_cost::moving_kurus(&handle, &free, 2).await?, Some(0));

    // 10.00 lira net on two units at 250 kuruş: cost 500, margin 500.
    let margin =
        xlarge_module_sales::cost::line_margin(Decimal::from(10), Decimal::from(2), Some(250), 2)?;
    assert_eq!(margin, Some(500));
    Ok(())
}
