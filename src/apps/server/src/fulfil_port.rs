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
/// Manufacturing opens an order only when exactly one active bill of the
/// selling company makes the product.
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

/// The company that sold the goods, which is the one that asks for them,
/// whichever one the person has open. Somebody of one company alone reads no
/// other's order, so nothing is asked of the database for them.
async fn seller(ctx: &Ctx, origin: &str) -> Result<Option<String>> {
    if let [only] = ctx.companies().as_slice() {
        return Ok(Some(only.clone()));
    }
    let of = xlarge_platform::company::reads_record(ctx.handle(), "sales_order", origin).await?;
    Ok(of.flatten())
}

async fn purchase(ctx: &Ctx, product: &str, qty: Decimal, origin: &str) -> Result<Option<String>> {
    let Some(found) = xlarge_module_products::published::by_id(ctx.handle(), product).await? else {
        return Ok(None);
    };
    if found.sku.trim().is_empty() {
        return Ok(None);
    }
    let company = seller(ctx, origin).await?;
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
    let company = seller(ctx, origin).await?;
    let company = company.as_deref();
    xlarge_module_purchase::published::raise_dropship(ctx, &found.sku, qty, origin, company).await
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
    // The seller's own bills: another company's of the same product is no
    // second one to guess between, and does not make the goods for it.
    let reading = match seller(ctx, origin).await? {
        Some(company) => ctx.handle().only_in(&company)?,
        None => ctx.handle().clone(),
    };
    let bills = xlarge_module_manufacturing::published::active_bills_of(&reading, product).await?;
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

    async fn fulfil_among_many_bills(two_matches: bool) -> super::Result<(String, Vec<String>)> {
        use serde_json::json;
        use xlarge_module_stock::{fulfil, routes};

        let server = crate::walk_helpers::ready().await;
        let owner = server.owner().await;
        let ctx = super::Ctx::open(&server.db, &server.files, "acme", &owner).await?;
        let handle = ctx.handle();
        for sku in ["TARGET", "OTHER"] {
            xlarge_module_products::actions::create(
                handle,
                serde_json::from_value(json!({ "sku": sku, "name": sku, "unit": "PCS" }))
                    .expect("a product"),
            )
            .await?;
        }
        handle
            .conn()
            .query(
                "LET $target = (SELECT VALUE id FROM product WHERE sku = 'TARGET')[0];
                 LET $other = (SELECT VALUE id FROM product WHERE sku = 'OTHER')[0];
                 INSERT INTO mfg_bill (<array>0..500).map(|$n| {
                     product: $other, name: 'Middle ' + <string>$n
                 }) RETURN NONE;
                 IF $two { CREATE mfg_bill SET product = $target, name = 'First' };
                 CREATE mfg_bill SET product = $target, name = 'Zinc';
                 CREATE stock_procurement SET product = $target, qty = 2dec,
                     kind = 'manufacture', origin = 'sale';",
            )
            .bind(("two", two_matches))
            .await?
            .check()?;

        fulfil::open_with(&ctx, "sale", &super::HOST).await?;
        let mut requests = routes::procurements_of(handle, "sale").await?;
        assert_eq!(requests.len(), 1);
        let mut orders = handle
            .conn()
            .query("SELECT VALUE bill.name FROM mfg_order WHERE note = 'sale'")
            .await?;
        Ok((requests.remove(0).state, orders.take(0)?))
    }

    #[tokio::test]
    async fn matching_bills_first_and_last_leave_the_request_open() -> super::Result<()> {
        let (state, orders) = fulfil_among_many_bills(true).await?;
        assert!(orders.is_empty());
        assert_eq!(state, "open");
        Ok(())
    }

    #[tokio::test]
    async fn the_only_matching_bill_in_position_501_makes_an_order() -> super::Result<()> {
        let (state, orders) = fulfil_among_many_bills(false).await?;
        assert_eq!(orders, ["Zinc"]);
        assert_eq!(state, "done");
        Ok(())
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

    /// What a sale of south's asks for is made, bought or shipped by south,
    /// confirmed by somebody with the first company open: by south's own bill,
    /// where the first company has one of the same product too.
    #[tokio::test]
    async fn a_sale_is_fulfilled_by_the_company_that_sold_it() {
        use crate::multi_company_walks::{approval_pair, call};
        use serde_json::json;
        let (server, seller, _) = approval_pair(true).await;
        let opens = async |company: &str| {
            let company = json!({ "company": company });
            call(&server, &seller, "shell.set_company", company).await;
        };
        let handle = server.db.tenant(&server.tenant).await.expect("a workspace");
        let texts = async |sql: &str| -> Vec<String> {
            let mut found = handle.conn().query(sql).await.expect("a read");
            found.take(0).expect("rows")
        };
        let product = json!({ "sku": "SOLD-1", "name": "A thing sold", "unit": "PCS" });
        let product = call(&server, &seller, "products.create", product).await;
        let product = product["id"].as_str().expect("a product").to_string();
        let maker = json!({ "name": "A maker", "kind": "supplier" });
        let maker = call(&server, &seller, "partners.create", maker).await;
        let price = json!({ "product": "SOLD-1", "partner": maker["id"], "minQty": "1",
                            "unitPrice": "5" });
        call(&server, &seller, "purchase.set_supplier_price", price).await;
        opens("south").await;
        let customer = json!({ "name": "A buyer", "kind": "customer" });
        let customer = call(&server, &seller, "partners.create", customer).await;
        let order = json!({ "partner": customer["id"] });
        let order = call(&server, &seller, "sales.create_order", order).await;
        let order = order["id"].as_str().expect("an order").to_string();
        let depot = json!({ "code": "SOUTH", "name": "South depot" });
        call(&server, &seller, "stock.add_warehouse", depot).await;

        // Only the first company makes it: south waits.
        opens("the").await;
        let open = async || {
            xlarge_platform::context::Ctx::open(&server.db, &server.files, "acme", &seller)
                .await
                .expect("a session")
        };
        let bill = json!({ "product": "SOLD-1", "name": "By the first" });
        call(&server, &seller, "manufacturing.add_bill", bill).await;
        let made = super::answer(&open().await, "manufacture", &product, 2.into(), &order).await;
        assert_eq!(made.expect("an answer"), None);

        opens("south").await;
        let bill = json!({ "product": "SOLD-1", "name": "By south" });
        call(&server, &seller, "manufacturing.add_bill", bill).await;
        opens("the").await;
        for kind in ["manufacture", "dropship"] {
            let done = super::answer(&open().await, kind, &product, 2.into(), &order).await;
            assert!(done.expect("an answer").is_some(), "{kind}");
        }
        for table in ["mfg_order", "purchase_order"] {
            let company = format!("SELECT VALUE record::id(company) FROM {table}");
            assert_eq!(texts(&company).await, ["south"], "{table}");
        }
    }

    /// A company with no warehouse of its own has nowhere to ask for goods
    /// from: whoever confirmed the order reads so, once, on the order.
    #[tokio::test]
    async fn an_order_with_no_warehouse_to_ask_from_tells_whoever_confirmed_it() {
        use crate::multi_company_walks::{approval_pair, call};
        use serde_json::json;
        let (server, seller, _) = approval_pair(true).await;
        let south = json!({ "company": "south" });
        call(&server, &seller, "shell.set_company", south).await;
        let product = json!({ "sku": "SOLD-1", "name": "A thing sold", "unit": "PCS" });
        call(&server, &seller, "products.create", product).await;
        let supply = json!({ "sku": "SOLD-1", "supply": "purchase" });
        call(&server, &seller, "stock.set_supply", supply).await;
        let customer = json!({ "name": "A buyer", "kind": "customer" });
        let customer = call(&server, &seller, "partners.create", customer).await;
        let mut told = Vec::new();
        for depot in [false, true] {
            if depot {
                let depot = json!({ "code": "SOUTH", "name": "South depot" });
                call(&server, &seller, "stock.add_warehouse", depot).await;
            }
            let order = json!({ "partner": customer["id"] });
            let order = call(&server, &seller, "sales.create_order", order).await;
            let line = json!({ "id": order["id"], "product": "SOLD-1", "qty": "2",
                               "unitPrice": "10", "vatCode": "KDV20" });
            call(&server, &seller, "sales.add_order_line", line).await;
            let id = json!({ "id": order["id"] });
            let read = call(&server, &seller, "sales.order", id).await;
            let at = json!({ "id": order["id"], "version": read["version"] });
            call(&server, &seller, "sales.confirm_order", at).await;
            let handle = server.db.tenant(&server.tenant).await.expect("a workspace");
            let mut found = handle
                .conn()
                .query(
                    "SELECT VALUE about FROM notification WHERE code = 'stock.told.no_warehouse'",
                )
                .await
                .expect("the notices");
            let about: Vec<String> = found.take(0).expect("rows");
            told.push((about, order["id"].as_str().expect("an order").to_string()));
        }
        assert_eq!(told[0].0, [told[0].1.clone()]);
        assert_eq!(told[1].0, told[0].0, "south has a warehouse by then");
    }

    #[test]
    fn the_host_wires_purchase_and_manufacturing_into_stock() {
        super::wire();
        assert!(xlarge_module_stock::fulfil::is_wired());
    }
}
