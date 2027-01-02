//! Holding stock for an order, and what is held and shipped.

use super::*;

pub(super) async fn order_named(handle: &Handle, id: &str) -> Result<OrderToDeliver> {
    xlarge_module_sales::published::order_to_deliver(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_order").on_field("order"))
}

const SHIPPED: &str = "SELECT order_line AS line,
                    math::sum(IF counts = NONE THEN qty ELSE counts END) AS qty
                 FROM stock_delivery_line
                 WHERE order_line IN $lines AND delivery.sales_order = type::record('sales_order', $order)
                 GROUP BY order_line";

/// What is held and what has left, per line of one order.
async fn held_and_shipped(
    handle: &Handle,
    order: &OrderToDeliver,
) -> Result<(BTreeMap<String, Decimal>, BTreeMap<String, Decimal>)> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        line: String,
        qty: Decimal,
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS line, qty FROM stock_reservation
                 WHERE sales_order = type::record('sales_order', $order);
             {SHIPPED}",
        ))
        .bind(("order", order.id.clone()))
        .bind((
            "lines",
            order
                .lines
                .iter()
                .map(|line| line.id.clone())
                .collect::<Vec<_>>(),
        ))
        .await
        .map_err(AppError::from)?;
    let held: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let shipped: Vec<Row> = response.take(1).map_err(AppError::from)?;
    Ok((
        held.into_iter().map(|row| (row.line, row.qty)).collect(),
        shipped.into_iter().map(|row| (row.line, row.qty)).collect(),
    ))
}

async fn kinds_of(handle: &Handle, lines: &[LineToDeliver]) -> Result<BTreeMap<String, String>> {
    let mut kinds = BTreeMap::new();
    for product in lines.iter().filter_map(|line| line.product.clone()) {
        if kinds.contains_key(&product) {
            continue;
        }
        if let Some(kind) = xlarge_module_products::published::kind_of(handle, &product).await? {
            kinds.insert(product, kind);
        }
    }
    Ok(kinds)
}

pub(super) async fn line_states(handle: &Handle, order: &OrderToDeliver) -> Result<Vec<LineState>> {
    let (held, shipped) = held_and_shipped(handle, order).await?;
    let kinds = kinds_of(handle, &order.lines).await?;
    let mut states = Vec::new();
    for line in &order.lines {
        let kind = line
            .product
            .as_ref()
            .and_then(|product| kinds.get(product).cloned());
        let parts = match &line.product {
            Some(product) => crate::kits::components(handle, product).await?,
            None => Vec::new(),
        };
        let shipped = shipped.get(&line.id).copied().unwrap_or_default();
        let reserved = if parts.is_empty() {
            held.get(&line.id).copied().unwrap_or_default()
        } else {
            parts
                .iter()
                .fold(None, |so_far, part| {
                    let id = format!("{}-kit-{}", line.id, part.component);
                    let kits = crate::kits::kits_from(
                        held.get(&id).copied().unwrap_or_default(),
                        part.qty,
                    );
                    Some(so_far.map_or(kits, |least: Decimal| least.min(kits)))
                })
                .unwrap_or_default()
        };
        // A dropship line never sits on a shelf here, so nothing is held and
        // a later shipment cannot post the shelf's cost to 621 (spec 178, C18).
        let ships =
            !line.dropship && matches!(kind.as_deref(), Some("stocked") | Some("consumable"));
        states.push(LineState {
            line: line.id.clone(),
            position: line.position,
            sku: line.sku.clone(),
            description: line.description.clone(),
            unit: line.unit.clone(),
            reserved,
            to_ship: if ships {
                (line.qty - shipped).max(Decimal::ZERO)
            } else {
                Decimal::ZERO
            },
            shipped,
            ordered: line.qty,
            kind,
        });
    }
    Ok(states)
}

/// What a customer may be told about one order: whether the goods have left,
/// and the carrier's tracking codes. Nothing about shelves, picks or lots
/// (spec 178, B14). `none` is not shipped, `partial` is some of it, `shipped`
/// is all of it. A service line ships nothing, so it does not count.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Shipment {
    pub status: String,
    pub tracking: Vec<String>,
}

pub async fn shipment_of(handle: &Handle, order: &str) -> Result<Shipment> {
    let order_id = order.trim().trim_start_matches("sales_order:").to_string();
    let Some(found) = xlarge_module_sales::published::order_to_deliver(handle, &order_id).await?
    else {
        return Ok(Shipment {
            status: "none".to_string(),
            tracking: Vec::new(),
        });
    };
    let states = line_states(handle, &found).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE tracking FROM stock_delivery
             WHERE sales_order = type::record('sales_order', $order) AND tracking != NONE
                   {ORDER_AND}",
        ))
        .bind(("order", order_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let tracking: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(Shipment {
        status: delivery_status(&states).to_string(),
        tracking: tracking
            .into_iter()
            .flatten()
            .filter(|code| !code.is_empty())
            .collect(),
    })
}

fn delivery_status(states: &[LineState]) -> &'static str {
    let shipping: Vec<&LineState> = states
        .iter()
        .filter(|line| line.to_ship > Decimal::ZERO || line.shipped > Decimal::ZERO)
        .collect();
    if shipping.is_empty() || shipping.iter().all(|line| line.shipped == Decimal::ZERO) {
        "none"
    } else if shipping.iter().all(|line| line.to_ship == Decimal::ZERO) {
        "shipped"
    } else {
        "partial"
    }
}

/// What one company's internal shelves have free for this product and size on
/// `today`: what may be shipped, less what is held. A batch that expired or is
/// past its removal day is on the shelf and is nobody's to take, so it is not
/// counted against a hold either.
///
/// `variant` none is the product's default, the shelf a receipt of that default
/// writes. `company` is the sales order's company (spec 189). Another company's
/// shelves are not this order's to promise, and a place with no warehouse
/// reads as `company:the`.
pub(super) async fn free_of(
    handle: &Handle,
    product: &str,
    variant: Option<&str>,
    company: &str,
    today: &str,
) -> Result<Decimal> {
    #[derive(Deserialize, SurrealValue)]
    struct There {
        qty: Decimal,
        expires_on: Option<String>,
        removal_days: Option<i64>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "LET $product = type::record('product', $id);
             LET $company = type::record('company', $shelf_company);
             SELECT qty, IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on,
                    type::record('stock_item', $id).removal_days AS removal_days
                 FROM stock_on_hand
                 WHERE product = $product AND location.kind = 'internal'
                   AND variant = IF ($variant ?? NONE) = NONE THEN NONE
                                 ELSE type::record('product_variant', $variant) END
                   AND owner = NONE
                   AND (location.warehouse.company ?? type::record('company', 'the')) = $company
                   AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies);
             RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_reservation
                 WHERE product = $product
                   AND variant = IF ($variant ?? NONE) = NONE THEN NONE
                                 ELSE type::record('product_variant', $variant) END
                   AND (sales_order.company ?? type::record('company', 'the')) = $company);",
        )
        .bind(("id", product.to_string()))
        .bind(("variant", variant.map(str::to_string)))
        .bind(("shelf_company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let there: Vec<There> = response.take(2).map_err(AppError::from)?;
    let held: Option<Decimal> = response.take(3).map_err(AppError::from)?;
    let good: Decimal = there
        .iter()
        .filter(|row| crate::removal::may_ship(row.expires_on.as_deref(), row.removal_days, today))
        .map(|row| row.qty)
        .sum();
    Ok(good - held.unwrap_or_default())
}

/// Hold this much more for one line of one size. Refused by the schema if it
/// would hold more than that size has on the shelves (`stock.over_reserved`).
pub async fn hold(
    handle: &Handle,
    order: &str,
    line: &str,
    product: &str,
    variant: Option<&str>,
    qty: Decimal,
) -> Result<()> {
    handle
        .guarded(
            "UPSERT type::record('stock_reservation', $line) SET
                 sales_order = type::record('sales_order', $order),
                 product = type::record('product', $product),
                 variant = IF ($variant ?? NONE) = NONE THEN NONE
                           ELSE type::record('product_variant', $variant) END,
                 qty = (qty ?? 0dec) + type::decimal($qty), at = time::now();",
        )
        .bind("line", line)
        .bind("order", order)
        .bind("product", product)
        .bind("variant", variant.map(str::to_string))
        .bind("qty", qty.to_string())
        .run()
        .await
        .map(|_| ())
}

/// For each stocked line of a confirmed order, hold as much as the shelves
/// have free, up to what the line still needs; whatever is short waits, and
/// is held when this runs again.
pub async fn reserve_order(handle: &Handle, id: &str, today: &str) -> Result<OrderDelivery> {
    let order = order_named(handle, id).await?;
    if order.state != "confirmed" {
        return Err(AppError::new("stock.order_not_confirmed").on_field("order"));
    }
    for state in line_states(handle, &order).await? {
        if state.kind.as_deref() != Some("stocked") {
            continue;
        }
        let needs = state.to_ship - state.reserved;
        if needs <= Decimal::ZERO {
            continue;
        }
        let Some(line) = order.lines.iter().find(|line| line.id == state.line) else {
            continue;
        };
        let Some(product) = line.product.clone() else {
            continue;
        };
        let variant =
            crate::actions::receipt_variant(handle, &product, line.variant.as_deref()).await?;
        let parts = crate::kits::components(handle, &product).await?;
        let mut take = needs;
        let mut components = Vec::new();
        if parts.is_empty() {
            take = take
                .min(free_of(handle, &product, variant.as_deref(), &order.company, today).await?);
            components.push(serde_json::json!({
                "line": state.line, "product": product, "variant": variant, "units": "1"
            }));
        } else {
            for part in parts {
                let free = free_of(handle, &part.component, None, &order.company, today).await?;
                take = take.min(crate::kits::kits_from(free, part.qty));
                components.push(serde_json::json!({
                    "line": format!("{}-kit-{}", state.line, part.component),
                    "product": part.component, "units": part.qty.to_string()
                }));
            }
        }
        if take > Decimal::ZERO {
            // Delivery counts kits once across all their components. Recheck
            // that count in the write, including on a conflict retry.
            handle.guarded(
                "LET $shipped = math::sum(SELECT VALUE counts ?? qty FROM stock_delivery_line
                     WHERE order_line = $line);
                 LET $still_held = math::max([0dec, type::decimal($covered) - $shipped]);
                 LET $target = math::min([$still_held + type::decimal($take), type::decimal($ordered) - $shipped]);
                 IF $target > 0dec {
                     FOR $part IN $components {
                         UPSERT type::record('stock_reservation', $part.line) SET
                             sales_order = type::record('sales_order', $order),
                             product = type::record('product', $part.product),
                             variant = IF $part.variant THEN type::record('product_variant', $part.variant) ELSE NONE END,
                             qty = math::max([qty ?? 0dec, $target * type::decimal($part.units)]),
                             at = time::now();
                     };
                 };",
            )
            .bind("line", &state.line)
            .bind("covered", (state.shipped + state.reserved).to_string())
            .bind("take", take.to_string())
            .bind("ordered", state.ordered.to_string())
            .bind("order", &order.id)
            .bind("components", components)
            .run()
            .await?;
        }
    }
    view(handle, id, today).await
}

/// Everything held for an order goes back.
pub async fn release_order(handle: &Handle, id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE stock_reservation SET qty = 0dec, at = time::now()
             WHERE sales_order = type::record('sales_order', $order)",
        )
        .bind(("order", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// An order with anything shipped is not cancelled: the goods have left.
pub async fn refuse_if_shipped(handle: &Handle, id: &str) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE count() FROM stock_delivery
             WHERE sales_order = type::record('sales_order', $order) GROUP ALL",
        )
        .bind(("order", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let shipped: Vec<i64> = response.take(0).map_err(AppError::from)?;
    if shipped.first().copied().unwrap_or(0) > 0 {
        return Err(AppError::new("stock.order_has_shipped").on_field("state"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};

    #[tokio::test]
    async fn shipped_quantities_read_only_the_orders_lines() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::migrate(&handle).await?;
        let plan: Option<String> = handle
            .conn()
            .query(format!("EXPLAIN {SHIPPED}"))
            .bind(("order", "one"))
            .bind(("lines", vec!["first", "second"]))
            .await?
            .take(0)?;
        let plan = plan.unwrap();
        assert!(
            plan.contains("stock_delivery_line_order_line") && !plan.contains("TableScan"),
            "{plan}"
        );
        Ok(())
    }
}
