//! Wires purchase and manufacturing into the fulfilment port stock owns
//! (spec 178, ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.
//! Stock does not depend on either crate. A request this cannot take stays
//! open: no supplier is guessed, and two bills are not guessed between.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_module_stock::fulfil::Fulfil;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

/// The one answer the host wires. Purchase raises a material request by SKU.
/// Manufacturing opens an order only when exactly one active bill makes the
/// product.
pub struct Host;

/// One process-wide answer. `wire` passes a reference to stock.
pub static HOST: Host = Host;

impl Fulfil for Host {
    fn available(&self, ctx: &Ctx, kind: &str) -> bool {
        match kind {
            "purchase" | "dropship" => ctx.workspace_has("purchase"),
            "manufacture" => ctx.workspace_has("manufacturing"),
            _ => false,
        }
    }

    fn fulfil<'a>(
        &'a self,
        ctx: &'a Ctx,
        kind: &'a str,
        product: &'a str,
        qty: Decimal,
        origin: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move { answer(ctx, kind, product, qty, origin).await })
    }
}

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_stock::fulfil::wire(&HOST);
}

async fn answer(
    ctx: &Ctx,
    kind: &str,
    product: &str,
    qty: Decimal,
    origin: &str,
) -> Result<Option<String>> {
    let product = product.trim();
    if product.is_empty() || qty <= Decimal::ZERO || !HOST.available(ctx, kind) {
        return Ok(None);
    }
    match kind {
        "purchase" => purchase(ctx, product, qty, origin).await,
        "manufacture" => manufacture(ctx, product, qty, origin).await,
        "dropship" => dropship(ctx, product, qty, origin).await,
        _ => Ok(None),
    }
}

async fn purchase(ctx: &Ctx, product: &str, qty: Decimal, origin: &str) -> Result<Option<String>> {
    let Some(found) = xlarge_module_products::published::by_id(ctx.handle(), product).await? else {
        return Ok(None);
    };
    if found.sku.trim().is_empty() {
        return Ok(None);
    }
    // The goods are asked for by the company that sold them.
    let company = xlarge_platform::company::reads_record(ctx.handle(), "sales_order", origin)
        .await?
        .flatten();
    let code = xlarge_module_purchase::published::raise_request(
        ctx,
        &found.sku,
        qty,
        Some(origin.to_string()),
        company.as_deref(),
    )
    .await?;
    Ok(Some(code))
}

async fn dropship(ctx: &Ctx, product: &str, qty: Decimal, origin: &str) -> Result<Option<String>> {
    let Some(found) = xlarge_module_products::published::by_id(ctx.handle(), product).await? else {
        return Ok(None);
    };
    if found.sku.trim().is_empty() {
        return Ok(None);
    }
    xlarge_module_purchase::published::raise_dropship(ctx, &found.sku, qty, origin).await
}

async fn manufacture(
    ctx: &Ctx,
    product: &str,
    qty: Decimal,
    origin: &str,
) -> Result<Option<String>> {
    let Some(found) = xlarge_module_products::published::by_id(ctx.handle(), product).await? else {
        return Ok(None);
    };
    let bills = xlarge_module_manufacturing::published::active_bills(ctx.handle()).await?;
    let picks: Vec<Bill> = bills
        .iter()
        .map(|bill| Bill {
            id: bill.id.clone(),
            sku: bill.sku.clone(),
            active: bill.active,
        })
        .collect();
    let Some(bill) = only_bill(&picks, &found.sku) else {
        return Ok(None);
    };
    let order = xlarge_module_manufacturing::making::make(
        ctx,
        xlarge_module_manufacturing::model::NewOrder {
            bill: bill.to_string(),
            qty,
            planned_on: None,
            shelf: None,
            note: Some(origin.to_string()),
        },
    )
    .await?;
    Ok(Some(order.code))
}

/// One bill the picker may choose.
struct Bill {
    id: String,
    sku: String,
    active: bool,
}

/// The id of the one active bill that makes `sku`.
///
/// None when none do, and none when more than one does: two bills are not a
/// guess. An inactive bill is not a candidate.
fn only_bill<'a>(bills: &'a [Bill], sku: &str) -> Option<&'a str> {
    let sku = sku.trim();
    if sku.is_empty() {
        return None;
    }
    let mut found: Option<&str> = None;
    for bill in bills {
        if !bill.active || bill.sku.trim() != sku {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(bill.id.as_str());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Bill, only_bill};

    fn bill(id: &str, sku: &str, active: bool) -> Bill {
        Bill {
            id: id.into(),
            sku: sku.into(),
            active,
        }
    }

    #[test]
    fn one_active_bill_is_taken_and_two_are_not_guessed() {
        let one = vec![bill("b1", "BASE", true), bill("b2", "ACID", false)];
        assert_eq!(only_bill(&one, "BASE"), Some("b1"));
        assert_eq!(
            only_bill(&one, "ACID"),
            None,
            "an inactive bill is not a candidate"
        );
        assert_eq!(only_bill(&one, "OTHER"), None);
        assert_eq!(only_bill(&one, "  "), None);
        let two = vec![bill("b1", "BASE", true), bill("b3", "BASE", true)];
        assert_eq!(only_bill(&two, "BASE"), None);
    }

    /// A sale's goods are asked for by the company that sold them, whichever one
    /// the person has open by then.
    #[tokio::test]
    async fn goods_for_a_sale_are_asked_for_by_the_company_that_sold_them() {
        use crate::multi_company_walks::{approval_pair, call};
        use serde_json::{Value, json};
        let (server, seller, _) = approval_pair(true).await;
        call(
            &server,
            &seller,
            "shell.set_company",
            json!({ "company": "south" }),
        )
        .await;
        let customer = json!({ "name": "A buyer", "kind": "customer" });
        let customer = call(&server, &seller, "partners.create", customer).await;
        let order = json!({ "partner": customer["id"] });
        let order = call(&server, &seller, "sales.create_order", order).await;
        call(
            &server,
            &seller,
            "shell.set_company",
            json!({ "company": "the" }),
        )
        .await;
        let ctx = xlarge_platform::context::Ctx::open(&server.db, &server.files, "acme", &seller)
            .await
            .expect("a session");
        assert_eq!(ctx.current_company().as_deref(), Some("the"));
        let mut found = ctx
            .handle()
            .conn()
            .query("SELECT VALUE record::id(id) FROM product LIMIT 1")
            .await
            .expect("the products");
        let products: Vec<String> = found.take(0).expect("a product");
        let origin = order["id"].as_str().expect("an order");
        let code = super::answer(&ctx, "purchase", &products[0], 2.into(), origin)
            .await
            .expect("an answer")
            .expect("a request");
        let mut found = ctx
            .handle()
            .conn()
            .query("SELECT VALUE record::id(company) FROM material_request WHERE code = $code")
            .bind(("code", code))
            .await
            .expect("the request");
        let company: Vec<Value> = found.take(0).expect("its company");
        assert_eq!(company, ["south"]);
    }

    #[test]
    fn the_host_wires_purchase_and_manufacturing_into_stock() {
        super::wire();
        assert!(xlarge_module_stock::fulfil::is_wired());
    }
}
