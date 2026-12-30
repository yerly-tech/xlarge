//! An invoice from an order takes only what is due (spec 191).

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_module_invoice::invoices;
use xlarge_module_products::model::Change;
use xlarge_module_sales::billing::Delivered;
use xlarge_module_sales::model::{At, NewLine};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Sum;

impl Delivered for Sum {
    fn delivered<'a>(
        &'a self,
        ctx: &'a xlarge_platform::context::Ctx,
        order_line: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Decimal>> + Send + 'a>> {
        let order_line = order_line.to_string();
        Box::pin(async move { summed(ctx.handle(), &order_line).await })
    }
}

async fn summed(handle: &Handle, order_line: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            // The sum of nothing is the integer 0, which no decimal reads.
            "RETURN <decimal> math::sum(
                 SELECT VALUE qty FROM stock_delivery_line WHERE order_line = $line
             );",
        )
        .bind(("line", order_line.to_string()))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or(Decimal::ZERO))
}

static SUM: Sum = Sum;

#[tokio::test]
async fn an_invoice_takes_the_delivered_quantity_and_refuses_when_nothing_is_due() -> Result<()> {
    let world = rules::ready().await?;
    xlarge_module_sales::billing::wire(&SUM);
    world
        .handle
        .conn()
        .query("DEFINE TABLE IF NOT EXISTS stock_delivery_line SCHEMALESS;")
        .await?
        .check()?;
    let product = xlarge_module_products::actions::get(&world.handle, "visit").await?;
    xlarge_module_products::actions::update(
        &world.handle,
        "visit",
        Change {
            version: product.version,
            invoice_policy: Some("delivered".into()),
            ..Change::default()
        },
    )
    .await?;

    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let added = orders::add_line(
        &world.ctx,
        NewLine {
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
    world
        .handle
        .conn()
        .query("CREATE stock_delivery_line SET order_line = $line, qty = 1dec")
        .bind(("line", added.line.row.id.clone()))
        .await?
        .check()?;
    let found = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: found.row.id.clone(),
            version: found.row.version,
        },
    )
    .await?;
    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(draft.lines.len(), 1);
    assert_eq!(draft.lines[0].row.qty, d("1"));

    let waiting = orders::create(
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
        NewLine {
            id: waiting.row.id.clone(),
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
    let waiting = orders::get(&world.ctx, &waiting.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: waiting.row.id.clone(),
            version: waiting.row.version,
        },
    )
    .await?;
    let err = invoices::from_order(&world.ctx, &waiting.row.id)
        .await
        .expect_err("nothing delivered");
    assert_eq!(err.code, "invoice.nothing_due");
    Ok(())
}
