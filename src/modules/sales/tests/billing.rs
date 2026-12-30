//! Billing policy (spec 191): ordered invoices the order, delivered invoices
//! what has left, and never more than was ordered.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_module_products::model::Change;
use xlarge_module_sales::billing::Delivered;
use xlarge_module_sales::model::NewLine;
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

fn line(order: &str, qty: &str) -> NewLine {
    NewLine {
        id: order.into(),
        version: None,
        panel: None,
        product: Some("VISIT".into()),
        variant: None,
        description: None,
        qty: d(qty),
        unit: None,
        unit_price: Some(d("800")),
        discount: None,
        vat_code: Some("KDV20".into()),
    }
}

#[tokio::test]
async fn an_order_invoices_ordered_quantity_or_only_what_was_delivered() -> Result<()> {
    let world = rules::ready().await?;
    xlarge_module_sales::billing::wire(&SUM);
    world
        .handle
        .conn()
        .query("DEFINE TABLE IF NOT EXISTS stock_delivery_line SCHEMALESS;")
        .await?
        .check()?;

    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let added = orders::add_line(&world.ctx, line(&order.row.id, "5")).await?;
    assert_eq!(added.line.to_invoice, d("5"));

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
    world
        .handle
        .conn()
        .query("CREATE stock_delivery_line SET order_line = $line, qty = 2dec")
        .bind(("line", added.line.row.id.clone()))
        .await?
        .check()?;

    let shown = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(shown.lines[0].to_invoice, d("2"));
    let due = xlarge_module_sales::published::order_to_invoice(&world.ctx, &order.row.id)
        .await?
        .expect("the order");
    assert_eq!(due.lines.len(), 1);
    assert_eq!(due.lines[0].qty, d("2"));

    let second = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(&world.ctx, line(&second.row.id, "5")).await?;
    let waiting = orders::get(&world.ctx, &second.row.id).await?;
    assert_eq!(waiting.lines[0].to_invoice, d("0"));
    let none = xlarge_module_sales::published::order_to_invoice(&world.ctx, &second.row.id)
        .await?
        .expect("the order");
    assert!(none.lines.is_empty());
    Ok(())
}
