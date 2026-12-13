//! Reservations, the pick list and delivery notes for sales orders (spec 015).
//!
//! The order is `sales`'s, read through its published functions; what is held
//! for it, what is taken off the shelves and the note that goes with the goods
//! are this module's. A reservation is one row per order line, and the sum held
//! for a product never passes what its internal shelves have (the schema's
//! rule). Shipping writes the note, its lines and their moves in one
//! transaction, so a refusal on the last line takes the first with it.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_sales::published::{LineToDeliver, OrderToDeliver};
use xlarge_platform::company;

use crate::{ORDER_AND, ORDER_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{books, ids, series};

/// The delivery note series: IRS-2026-0001, counted again each year.
pub const SERIES: &str = "stock.delivery";

/// Where one order line stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineState {
    pub line: String,
    pub position: i64,
    pub sku: Option<String>,
    pub description: String,
    pub unit: Option<String>,
    /// The product's kind; none for a test panel or words, which are neither
    /// reserved nor shipped.
    pub kind: Option<String>,
    pub ordered: Decimal,
    pub reserved: Decimal,
    pub shipped: Decimal,
    pub to_ship: Decimal,
}

/// A batch on a shelf the pick list says to take, for one line.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub line: String,
    pub description: String,
    pub sku: String,
    pub lot: Option<String>,
    pub place: String,
    pub expires_on: Option<String>,
    pub qty: Decimal,
    #[serde(skip_serializing)]
    product: String,
    #[serde(skip_serializing)]
    lot_id: Option<String>,
    #[serde(skip_serializing)]
    location: String,
    /// The size this pick takes. None is the product's default (spec 187).
    #[serde(skip)]
    variant: Option<String>,
    /// Kits this pick stands for. None means `qty` itself is what the line ships.
    #[serde(default, skip_serializing)]
    counts: Option<Decimal>,
    /// The reservation this pick lowers. None is the sales line.
    #[serde(skip)]
    reserve: Option<String>,
}

/// A delivery note, as a link.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRef {
    pub id: String,
    pub code: String,
    pub shipped_on: String,
}

/// What stock says about one sales order: its lines, what to pick, its notes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDelivery {
    pub order: String,
    pub code: String,
    pub state: String,
    pub lines: Vec<LineState>,
    pub picks: Vec<Pick>,
    pub deliveries: Vec<DeliveryRef>,
    /// No longer a draft: what is held and shipped means something.
    pub placed: bool,
    /// Confirmed, with a stocked line that holds less than it still needs.
    pub reservable: bool,
    /// Confirmed, with something the shelves can give now.
    pub shippable: bool,
    /// Still a draft, so a shipping line can still be added.
    pub draft: bool,
}

/// One delivery note and its lines.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: String,
    pub code: String,
    pub order: String,
    pub order_code: String,
    pub partner_name: String,
    pub shipped_on: String,
    /// The carrier's code, when the order was charged for one.
    pub carrier: Option<String>,
    pub tracking: Option<String>,
    pub weight_kg: Option<Decimal>,
    pub parcels: Option<i64>,
    pub lines: Vec<DeliveryLine>,
    pub order_ref: Vec<DeliveryRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryLine {
    pub position: i64,
    pub description: String,
    pub sku: String,
    pub lot: Option<String>,
    pub place: String,
    pub qty: Decimal,
    pub unit: Option<String>,
}

/// One line shipped by hand: which batch, from which shelf, how much.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShipLine {
    pub line: String,
    #[serde(default)]
    pub lot: Option<String>,
    pub from: String,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfOrder {
    #[serde(alias = "id")]
    pub order: String,
}

/// A shipment. Weight and parcels are what a carrier is booked with. A button
/// that only names the order leaves them out, and a note with no carrier
/// still ships.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShipOrder {
    #[serde(alias = "id")]
    order: String,
    #[serde(default)]
    weight_kg: Option<Decimal>,
    #[serde(default)]
    parcels: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

async fn order_named(handle: &Handle, id: &str) -> Result<OrderToDeliver> {
    xlarge_module_sales::published::order_to_deliver(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_order").on_field("order"))
}

/// What is held and what has left, per line of one order.
async fn held_and_shipped(
    handle: &Handle,
    order: &str,
) -> Result<(BTreeMap<String, Decimal>, BTreeMap<String, Decimal>)> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        line: String,
        qty: Decimal,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS line, qty FROM stock_reservation
                 WHERE sales_order = type::record('sales_order', $order);
             SELECT order_line AS line,
                    math::sum(IF counts = NONE THEN qty ELSE counts END) AS qty
                 FROM stock_delivery_line
                 WHERE delivery.sales_order = type::record('sales_order', $order)
                 GROUP BY order_line",
        )
        .bind(("order", order.to_string()))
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

async fn line_states(handle: &Handle, order: &OrderToDeliver) -> Result<Vec<LineState>> {
    let (held, shipped) = held_and_shipped(handle, &order.id).await?;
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

/// What one company's internal shelves have free for this product.
///
/// `company` is the sales order's company (spec 189). Another company's
/// shelves are not this order's to promise, and a place with no warehouse
/// reads as `company:the`.
async fn free_of(handle: &Handle, product: &str, company: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "LET $product = type::record('product', $id);
             LET $company = type::record('company', $shelf_company);
             -- An empty shelf has no row. `?? 0dec` over that empty set comes
             -- back as an integer, and a decimal will not take one (the same
             -- cast the cost read uses). A product that is only its default
             -- variant, with nothing received, is that empty shelf.
             LET $there = <decimal>((SELECT math::sum(qty) AS q FROM stock_on_hand
                           WHERE product = $product AND location.kind = 'internal'
                                 AND owner = NONE
                                 AND (location.warehouse.company ?? type::record('company', 'the')) = $company
                                 AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)
                           GROUP ALL)[0].q ?? 0);
             LET $held = <decimal>((SELECT math::sum(qty) AS q FROM stock_reservation
                          WHERE product = $product
                                AND (sales_order.company ?? type::record('company', 'the')) = $company
                          GROUP ALL)[0].q ?? 0);
             RETURN $there - $held;",
        )
        .bind(("id", product.to_string()))
        .bind(("shelf_company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let free: Option<Decimal> = response.take(4).map_err(AppError::from)?;
    Ok(free.unwrap_or_default())
}

/// Hold this much more for one line. Refused by the schema if it would hold
/// more than the shelves have (`stock.over_reserved`).
pub async fn hold(
    handle: &Handle,
    order: &str,
    line: &str,
    product: &str,
    qty: Decimal,
) -> Result<()> {
    handle
        .guarded(
            "UPSERT type::record('stock_reservation', $line) SET
                 sales_order = type::record('sales_order', $order),
                 product = type::record('product', $product),
                 qty = (qty ?? 0dec) + type::decimal($qty), at = time::now();",
        )
        .bind("line", line)
        .bind("order", order)
        .bind("product", product)
        .bind("qty", qty.to_string())
        .run()
        .await
        .map(|_| ())
}

/// For each stocked line of a confirmed order, hold as much as the shelves
/// have free, up to what the line still needs; whatever is short waits, and
/// is held when this runs again.
pub async fn reserve_order(handle: &Handle, id: &str) -> Result<OrderDelivery> {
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
        let Some(product) = order
            .lines
            .iter()
            .find(|line| line.id == state.line)
            .and_then(|line| line.product.clone())
        else {
            continue;
        };
        let parts = crate::kits::components(handle, &product).await?;
        if parts.is_empty() {
            let take = needs.min(free_of(handle, &product, &order.company).await?);
            if take > Decimal::ZERO {
                hold(handle, &order.id, &state.line, &product, take).await?;
            }
            continue;
        }
        let mut take = needs;
        for part in &parts {
            let can = crate::kits::kits_from(
                free_of(handle, &part.component, &order.company).await?,
                part.qty,
            );
            take = take.min(can);
        }
        if take > Decimal::ZERO {
            for part in &parts {
                hold(
                    handle,
                    &order.id,
                    &format!("{}-kit-{}", state.line, part.component),
                    &part.component,
                    take * part.qty,
                )
                .await?;
            }
        }
    }
    view(handle, id, "0000-01-01").await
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

/// What one shelf offers for a product: the batches still offered, and the
/// batches whose removal day has come or gone, with that day.
#[derive(Default)]
struct Shelves {
    picks: Vec<Pick>,
    withheld: Vec<(String, String)>,
}

/// The batches on one company's shelves for one product, the soonest to expire
/// first, none that has expired by `today`.
///
/// `company` is the sales order's. A restricted person working in another
/// company is offered nothing: shipping refuses that shelf the way a move
/// does (spec 189). `variant` none is the product's default.
async fn on_shelves(
    handle: &Handle,
    product: &str,
    today: &str,
    variant: Option<&str>,
    company: &str,
) -> Result<Shelves> {
    let scope = handle.company_scope();
    if scope.restricted && scope.current.as_deref() != Some(company) {
        return Ok(Shelves::default());
    }
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        lot_id: Option<String>,
        lot: Option<String>,
        location: String,
        place: String,
        expires_on: Option<String>,
        qty: Decimal,
        arrived: Option<String>,
        path: String,
        removal: Option<String>,
        removal_days: Option<i64>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot_id,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot,
                    record::id(location) AS location, location.code AS place,
                    IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on, qty,
                    IF lot = NONE THEN NONE ELSE <string>lot.created_at END AS arrived,
                    array::join(array::filter([
                        location.parent.parent.parent.parent.code,
                        location.parent.parent.parent.code,
                        location.parent.parent.code, location.parent.code, location.code
                    ], |$v| $v != NONE), ' / ') AS path,
                    { LET $p = $this.product;
                      (SELECT VALUE removal_days FROM stock_item WHERE product = $p LIMIT 1)[0] } AS removal_days,
                    IF product.category = NONE THEN location.removal
                    ELSE IF product.category.stock_removal = NONE THEN location.removal
                    ELSE product.category.stock_removal END AS removal
             FROM stock_on_hand
             -- Consignment is on the shelf and is not ours to promise (spec 178).
             -- The shelf is the order's company (spec 189). None is the default
             -- size; a named size is that variant. The id is a bound value.
             WHERE product = type::record('product', $product)
               AND location.kind = 'internal' AND qty > 0dec
               AND owner = NONE
               AND (location.warehouse.company ?? type::record('company', 'the')) = type::record('company', $shelf_company)
               AND variant = IF ($variant ?? NONE) = NONE THEN NONE
                             ELSE type::record('product_variant', $variant) END
               AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)",
        )
        .bind(("product", product.to_string()))
        .bind(("variant", variant.map(str::to_string)))
        .bind(("shelf_company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut withheld = Vec::new();
    rows.retain(|row| {
        let expired = row.expires_on.as_deref().is_some_and(|on| on < today);
        if let Some(day) =
            crate::published::removal_day(row.expires_on.as_deref(), row.removal_days)
                .filter(|day| today >= day.as_str())
        {
            if !expired {
                withheld.push((row.lot.clone().unwrap_or_default(), day));
            }
            return false;
        }
        !expired
    });
    // A category's strategy is already folded into each line. Where the lines
    // do not agree, the list keeps the order it had: soonest expiry, then shelf.
    let way = crate::removal::agreed(rows.iter().map(|row| row.removal.as_deref()));
    rows.sort_by(|a, b| {
        crate::removal::before(
            way,
            &crate::removal::Key {
                arrived: a.arrived.clone(),
                lot_id: a.lot_id.clone(),
                expires_on: a.expires_on.clone(),
                place: a.place.clone(),
                path: a.path.clone(),
            },
            &crate::removal::Key {
                arrived: b.arrived.clone(),
                lot_id: b.lot_id.clone(),
                expires_on: b.expires_on.clone(),
                place: b.place.clone(),
                path: b.path.clone(),
            },
        )
    });
    Ok(Shelves {
        picks: rows
            .into_iter()
            .map(|row| Pick {
                line: String::new(),
                description: String::new(),
                sku: String::new(),
                lot: row.lot,
                place: row.place,
                expires_on: row.expires_on,
                qty: row.qty,
                product: product.to_string(),
                lot_id: row.lot_id,
                location: row.location,
                variant: variant.map(str::to_string),
                counts: None,
                reserve: None,
            })
            .collect(),
        withheld,
    })
}

/// What the pick list offers, and the first batch a removal day kept off it.
struct Picked {
    picks: Vec<Pick>,
    withheld: Option<(String, String)>,
}

/// What to take off the shelves for every line still to ship, today.
async fn pick_list(
    handle: &Handle,
    order: &OrderToDeliver,
    states: &[LineState],
    today: &str,
) -> Result<Picked> {
    let mut picks = Vec::new();
    let mut withheld = None;
    // What earlier lines of the same product already took from a batch.
    let mut taken: BTreeMap<(Option<String>, String), Decimal> = BTreeMap::new();
    for state in states.iter().filter(|state| state.to_ship > Decimal::ZERO) {
        let Some(line) = order.lines.iter().find(|line| line.id == state.line) else {
            continue;
        };
        let (Some(product), Some(sku)) = (&line.product, &line.sku) else {
            continue;
        };
        let parts = crate::kits::components(handle, product).await?;
        if !parts.is_empty() {
            let mut possible = state.to_ship;
            for part in &parts {
                let mut free = Decimal::ZERO;
                let shelves =
                    on_shelves(handle, &part.component, today, None, &order.company).await?;
                if withheld.is_none() {
                    withheld = shelves.withheld.into_iter().next();
                }
                for found in shelves.picks {
                    let key = (found.lot_id.clone(), found.location.clone());
                    let left = found.qty - taken.get(&key).copied().unwrap_or_default();
                    if left > Decimal::ZERO {
                        free += left;
                    }
                }
                possible = possible.min(crate::kits::kits_from(free, part.qty));
            }
            if possible <= Decimal::ZERO {
                continue;
            }
            let mut first = true;
            for part in &parts {
                let mut need = possible * part.qty;
                let shelves =
                    on_shelves(handle, &part.component, today, None, &order.company).await?;
                if withheld.is_none() {
                    withheld = shelves.withheld.into_iter().next();
                }
                for found in shelves.picks {
                    if need <= Decimal::ZERO {
                        break;
                    }
                    let key = (found.lot_id.clone(), found.location.clone());
                    let left = found.qty - taken.get(&key).copied().unwrap_or_default();
                    if left <= Decimal::ZERO {
                        continue;
                    }
                    let qty = need.min(left);
                    *taken.entry(key).or_default() += qty;
                    need -= qty;
                    picks.push(Pick {
                        line: line.id.clone(),
                        description: part.name.clone(),
                        sku: part.sku.clone(),
                        qty,
                        counts: Some(if first { possible } else { Decimal::ZERO }),
                        reserve: Some(format!("{}-kit-{}", line.id, part.component)),
                        ..found
                    });
                    first = false;
                }
            }
            continue;
        }
        let mut needs = state.to_ship;
        let shelf_variant =
            crate::actions::receipt_variant(handle, product, line.variant.as_deref()).await?;
        let shelves = on_shelves(
            handle,
            product,
            today,
            shelf_variant.as_deref(),
            &order.company,
        )
        .await?;
        if withheld.is_none() {
            withheld = shelves.withheld.into_iter().next();
        }
        for found in shelves.picks {
            if needs <= Decimal::ZERO {
                break;
            }
            let key = (found.lot_id.clone(), found.location.clone());
            let left = found.qty - taken.get(&key).copied().unwrap_or_default();
            if left <= Decimal::ZERO {
                continue;
            }
            let qty = needs.min(left);
            *taken.entry(key).or_default() += qty;
            needs -= qty;
            picks.push(Pick {
                line: line.id.clone(),
                description: line.description.clone(),
                sku: sku.clone(),
                qty,
                ..found
            });
        }
    }
    Ok(Picked { picks, withheld })
}

async fn deliveries_of(handle: &Handle, order: &str) -> Result<Vec<DeliveryRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, shipped_on FROM stock_delivery
             WHERE sales_order = type::record('sales_order', $order) ORDER BY code",
        )
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What stock says about one order, on `today`.
pub async fn view(handle: &Handle, id: &str, today: &str) -> Result<OrderDelivery> {
    let order = order_named(handle, id).await?;
    let lines = line_states(handle, &order).await?;
    let confirmed = order.state == "confirmed";
    let picked = if confirmed {
        pick_list(handle, &order, &lines, today).await?
    } else {
        Picked {
            picks: Vec::new(),
            withheld: None,
        }
    };
    let shippable = confirmed && !picked.picks.is_empty();
    Ok(OrderDelivery {
        reservable: confirmed
            && lines.iter().any(|line| {
                line.kind.as_deref() == Some("stocked") && line.reserved < line.to_ship
            }),
        shippable,
        draft: order.state == "draft",
        placed: order.state != "draft",
        deliveries: deliveries_of(handle, &order.id).await?,
        order: order.id,
        code: order.code,
        state: order.state,
        lines,
        picks: picked.picks,
    })
}

/// The series, made the first time a note is written.
async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "IRS-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

fn above_nothing(value: Decimal, field: &'static str) -> Result<Decimal> {
    if value <= Decimal::ZERO {
        return Err(AppError::new("stock.bad_weight").on_field(field));
    }
    Ok(value)
}

fn parcels_of(value: i64) -> Result<i64> {
    if value < 1 {
        return Err(AppError::new("stock.bad_parcels").on_field("parcels"));
    }
    Ok(value)
}

/// Write one delivery note for these picks: the moves from each shelf to the
/// customer, the note's lines, and what was held for them lowered — in one
/// transaction. No line ships more than it still needs. When the order was
/// charged for a carrier, the weight and the parcels are required and the
/// tracking number comes from the domestic client.
async fn ship(
    ctx: &Ctx,
    order: &OrderToDeliver,
    picks: Vec<Pick>,
    weight_kg: Option<Decimal>,
    parcels: Option<i64>,
) -> Result<Delivery> {
    let handle = ctx.handle();
    if order.state != "confirmed" {
        return Err(AppError::new("stock.order_not_confirmed").on_field("order"));
    }
    if picks.is_empty() {
        return Err(AppError::new("stock.nothing_to_ship"));
    }
    let states = line_states(handle, order).await?;
    let mut asked: BTreeMap<&str, Decimal> = BTreeMap::new();
    for pick in &picks {
        *asked.entry(pick.line.as_str()).or_default() += pick.counts.unwrap_or(pick.qty);
    }
    // What each line may have shipped in all, once this note is written. The
    // check here is a read; the transaction checks it again against the notes
    // written by then, so a second press at the same moment ships nothing.
    let mut limits = Vec::new();
    for (line, qty) in &asked {
        let state = states
            .iter()
            .find(|state| state.line == *line)
            .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))?;
        if *qty > state.to_ship {
            return Err(AppError::new("stock.ships_more_than_ordered")
                .with("asked", qty.to_string())
                .with("left", state.to_ship.to_string())
                .on_field("qty"));
        }
        limits.push(serde_json::json!({
            "line": line, "asked": qty.to_string(),
            "cap": (state.shipped + state.to_ship).to_string(),
        }));
    }
    // The unit each product is counted in, from products: a move carries it,
    // and its guard refuses one the product is no longer counted in.
    let mut units: BTreeMap<String, String> = BTreeMap::new();
    for pick in &picks {
        if !units.contains_key(&pick.sku) {
            let found = xlarge_module_products::published::by_sku(handle, &pick.sku)
                .await?
                .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
            units.insert(pick.sku.clone(), found.unit);
        }
    }
    let picks: Vec<serde_json::Value> = picks
        .iter()
        .enumerate()
        .map(|(at, pick)| {
            serde_json::json!({
                "position": at + 1,
                "unit": units.get(&pick.sku),
                "line": pick.line, "product": pick.product, "lot": pick.lot_id,
                "variant": pick.variant, "location": pick.location, "qty": pick.qty.to_string(),
                "description": pick.description,
                "set_counts": pick.counts.is_some(),
                "counts": pick.counts.map(|qty| qty.to_string()).unwrap_or_default(),
                "reserve": pick.reserve.clone().unwrap_or_else(|| pick.line.clone()),
            })
        })
        .collect();
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    let hired = crate::carriers::hired(handle, &order.id).await?;
    let (carrier_id, tracking) = if let Some(carrier) = &hired {
        let weight = weight_kg
            .ok_or_else(|| AppError::new("stock.consignment_needed").on_field("weightKg"))?;
        let parcels =
            parcels.ok_or_else(|| AppError::new("stock.consignment_needed").on_field("parcels"))?;
        above_nothing(weight, "weightKg")?;
        parcels_of(parcels)?;
        let tracking = crate::carriers::book_domestic(&crate::carriers::Consignment {
            reference: &id,
            parcels,
            weight_kg: weight,
        })?;
        (Some(carrier.clone()), Some(tracking))
    } else {
        if let Some(weight) = weight_kg {
            above_nothing(weight, "weightKg")?;
        }
        if let Some(count) = parcels {
            parcels_of(count)?;
        }
        (None, None)
    };
    let weight_bind = weight_kg.map(|qty| qty.to_string());
    // What the note cost leaves the books with it (spec 079): the shelf lines
    // its moves just costed at the average of their moment, in this
    // transaction, so the cost of the sale cannot be lost or posted for a
    // note that was not written.
    let books = books::statement();
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    handle
        .guarded(format!(
            "LET $to = (SELECT VALUE id FROM stock_location
                        WHERE kind = 'customer' AND archived = false ORDER BY code LIMIT 1)[0];
             IF $to = NONE {{ THROW '{{\"code\":\"stock.no_customer_place\"}}' }};
             {take}
             CREATE type::record('stock_delivery', $id) SET
                 code = $code, sales_order = type::record('sales_order', $order),
                 partner_name = $partner_name, shipped_on = $today,
                 by = type::record('app_user', $by),
                 carrier = IF ($carrier ?? NONE) = NONE THEN NONE
                           ELSE type::record('stock_carrier', $carrier) END,
                 tracking = IF ($tracking ?? NONE) = NONE THEN NONE ELSE $tracking END,
                 weight_kg = IF ($weight_kg ?? NONE) = NONE THEN NONE
                             ELSE <decimal>$weight_kg END,
                 parcels = IF ($parcels ?? NONE) = NONE THEN NONE ELSE <int>$parcels END;
             FOR $pick IN $picks {{
                 LET $product = type::record('product', $pick.product);
                 -- JSON's null is not NONE: a pick with no batch sends null.
                 LET $lot = IF ($pick.lot ?? NONE) = NONE THEN NONE
                            ELSE type::record('stock_lot', $pick.lot) END;
                 -- None is the product's default. A named size is that variant,
                 -- the same shelf the receipt wrote (spec 187).
                 LET $variant = IF ($pick.variant ?? NONE) = NONE THEN NONE
                                ELSE type::record('product_variant', $pick.variant) END;
                 LET $from = type::record('stock_location', $pick.location);
                 LET $qty = type::decimal($pick.qty);
                 -- The customer place sits on Ana depo. The move keeps the shelf's company.
                 LET $move_company = (SELECT VALUE warehouse.company FROM $from)[0]
                     ?? type::record('company', 'the');
                 -- The same check a hand move uses (spec 189): a restricted
                 -- person ships only the company they are working in.
                 IF $restricted = true AND record::id($move_company) != $writer {{
                     THROW '{{\"code\":\"identity.not_in_company\",\"field\":\"company\"}}'
                 }};
                 CREATE stock_move SET product = $product, variant = $variant, lot = $lot, location = $from,
                     company = $move_company,
                     qty = -$qty, reason = 'issue', reference = $code,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $pick.unit);
                 CREATE stock_move SET product = $product, variant = $variant, lot = $lot, location = $to,
                     company = $move_company,
                     qty = $qty, reason = 'issue', reference = $code,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $pick.unit);
                 CREATE stock_delivery_line SET
                     delivery = type::record('stock_delivery', $id), order_line = $pick.line,
                     position = $pick.position,
                     product = $product, lot = $lot, location = $from, qty = $qty,
                     description = $pick.description,
                     counts = IF $pick.set_counts THEN <decimal>$pick.counts ELSE NONE END;
                 UPDATE type::record('stock_reservation', $pick.reserve)
                     SET qty = math::max([0dec, qty - $qty]), at = time::now();
             }};
             -- No line has shipped more than it may, counting the notes
             -- written by now and this one. Two notes at once both take a
             -- number from the series row, so the second is run again after
             -- the first has committed, and finds its lines here.
             FOR $limit IN $limits {{
                 LET $cap = type::decimal($limit.cap);
                 LET $shipped = math::sum(SELECT VALUE IF counts = NONE THEN qty ELSE counts END
                     FROM stock_delivery_line WHERE order_line = $limit.line);
                 IF $shipped > $cap {{
                     THROW '{{\"code\":\"stock.ships_more_than_ordered\",\"field\":\"qty\",'
                         + '\"params\":{{\"asked\":\"' + $limit.asked + '\",\"left\":\"'
                         + <string> math::max([0dec, $cap - $shipped + type::decimal($limit.asked)])
                         + '\"}}}}'
                 }};
             }};
             LET $books_document = 'delivery:' + $id;
             LET $books_reference = $code;
             LET $books_lines = SELECT record::id(product) AS product,
                     product.sku AS sku, product.name AS name,
                     <string> math::abs(qty) AS qty, <string> math::abs(value) AS cost
                 FROM stock_move_cost
                 WHERE reference = $code AND reason = 'issue' AND qty < 0dec;
             LET $books_amount = math::abs(math::sum(SELECT VALUE value FROM stock_move_cost
                 WHERE reference = $code AND reason = 'issue' AND qty < 0dec));
             {books};"
        ))
        .bind("id", id.clone())
        .bind("books_kind", books::kind::DELIVERY_COST)
        .bind("books_day", ctx.today().to_string())
        .bind("books_partner", Some(order.partner.clone()))
        .bind("order", order.id.clone())
        .bind("partner_name", order.partner_name.clone())
        .bind("today", ctx.today().to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("picks", picks)
        .bind("limits", limits)
        .bind("carrier", carrier_id)
        .bind("tracking", tracking)
        .bind("weight_kg", weight_bind)
        .bind("parcels", parcels)
        .bind("writer", writer)
        .bind("restricted", restricted)
        .run()
        .await?;
    delivery(handle, &id).await
}

/// Ship what the pick list says, today.
pub async fn ship_order(ctx: &Ctx, id: &str) -> Result<Delivery> {
    ship_weighed(ctx, id, None, None).await
}

/// The same shipment, with the weight and the parcels a carrier is booked with.
pub async fn ship_weighed(
    ctx: &Ctx,
    id: &str,
    weight_kg: Option<Decimal>,
    parcels: Option<i64>,
) -> Result<Delivery> {
    let handle = ctx.handle();
    let order = order_named(handle, id).await?;
    let today = ctx.today().to_string();
    let states = line_states(handle, &order).await?;
    let picked = pick_list(handle, &order, &states, &today).await?;
    if picked.picks.is_empty()
        && let Some((lot, removal_on)) = picked.withheld
    {
        return Err(AppError::new("stock.batch_past_removal")
            .with("lot", lot)
            .with("removalOn", removal_on)
            .on_field("order"));
    }
    ship(ctx, &order, picked.picks, weight_kg, parcels).await
}

/// Ship one line by hand: the batch and shelf a person chose.
pub async fn ship_line(ctx: &Ctx, input: ShipLine) -> Result<Delivery> {
    let handle = ctx.handle();
    let order_id = order_of_line(handle, &input.line).await?;
    let order = order_named(handle, &order_id).await?;
    let line = order
        .lines
        .iter()
        .find(|line| line.id == input.line)
        .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))?;
    let (Some(product), Some(sku)) = (&line.product, &line.sku) else {
        return Err(AppError::new("stock.line_ships_nothing").on_field("line"));
    };
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let from = input.from.trim().to_string();
    let lot = input
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty());
    let shelf_variant =
        crate::actions::receipt_variant(handle, product, line.variant.as_deref()).await?;
    let found = on_shelves(
        handle,
        product,
        "0000-01-01",
        shelf_variant.as_deref(),
        &order.company,
    )
    .await?
    .picks
    .into_iter()
    .find(|shelf| shelf.place.eq_ignore_ascii_case(&from) && shelf.lot.as_deref() == lot)
    .ok_or_else(|| AppError::not_found("stock.not_on_that_shelf").on_field("from"))?;
    let pick = Pick {
        line: line.id.clone(),
        description: line.description.clone(),
        sku: sku.clone(),
        qty: input.qty,
        ..found
    };
    ship(ctx, &order, vec![pick], None, None).await
}

/// The order a line is on, through the line's own published read.
async fn order_of_line(handle: &Handle, line: &str) -> Result<String> {
    xlarge_module_sales::published::order_of_line(handle, line)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))
}

/// One delivery note and its lines.
pub async fn delivery(handle: &Handle, id: &str) -> Result<Delivery> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        code: String,
        sales_order: String,
        partner_name: String,
        shipped_on: String,
        carrier: Option<String>,
        tracking: Option<String>,
        weight_kg: Option<Decimal>,
        parcels: Option<i64>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, record::id(sales_order) AS sales_order,
                    partner_name, shipped_on,
                    IF carrier = NONE THEN NONE ELSE carrier.code END AS carrier,
                    tracking ?? NONE AS tracking,
                    weight_kg ?? NONE AS weight_kg,
                    parcels ?? NONE AS parcels
                 FROM type::record('stock_delivery', $id)
                 WHERE {ORDER_IN};
             SELECT position, description, product.sku AS sku,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot,
                    location.code AS place, qty, product.unit.code AS unit
                 FROM stock_delivery_line
                 WHERE delivery = type::record('stock_delivery', $id) ORDER BY position",
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_delivery"))?;
    let lines: Vec<DeliveryLine> = response.take(1).map_err(AppError::from)?;
    let order_code = xlarge_module_sales::published::order_to_deliver(handle, &head.sales_order)
        .await?
        .map(|order| order.code)
        .unwrap_or_default();
    Ok(Delivery {
        order_ref: vec![DeliveryRef {
            id: head.sales_order.clone(),
            code: order_code.clone(),
            shipped_on: head.shipped_on.clone(),
        }],
        id: head.id,
        code: head.code,
        order: head.sales_order,
        order_code,
        partner_name: head.partner_name,
        shipped_on: head.shipped_on,
        carrier: head.carrier,
        tracking: head.tracking,
        weight_kg: head.weight_kg,
        parcels: head.parcels,
        lines,
    })
}

/// A delivery note as a printed document: its lines, and its heading.
pub async fn sheet(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let note = delivery(handle, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let mut heading = vec![
        line("stock.field.delivery_code", note.code.clone()),
        line("stock.field.customer", note.partner_name.clone()),
        line("stock.field.shipped_on", note.shipped_on.clone()),
        line("stock.field.order_code", note.order_code.clone()),
    ];
    if let Some(carrier) = note.carrier.clone() {
        heading.push(line("stock.field.carrier", carrier));
    }
    if let Some(tracking) = note.tracking.clone() {
        heading.push(line("stock.field.tracking", tracking));
    }
    if let Some(weight) = note.weight_kg {
        heading.push(line("stock.field.weight_kg", weight.to_string()));
    }
    if let Some(parcels) = note.parcels {
        heading.push(line("stock.field.parcels", parcels.to_string()));
    }
    Ok(serde_json::json!({
        "rows": note.lines,
        "printed": {
            "heading": heading,
            "closing": [],
        },
    }))
}

/// A page of delivery notes, newest first. A note is its order's company
/// (spec 189): another company's customer name is not on this list.
pub async fn deliveries(handle: &Handle, page: Page) -> Result<Listing<DeliveryRef>> {
    // `$stock_open`, not `$xl_open`: a paged read that names `$xl_open` runs
    // on the company session, which cannot see the other company's order, so
    // the note would read as the first company and the customer name would
    // leak (spec 189).
    let mut filter = vec![crate::ORDER_PAGE];
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
            OR fn::fold_key(partner_name) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = page.query_binds();
    binds.extend(crate::page_company_binds(handle));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "stock_delivery",
            fields: "record::id(id) AS id, code, shipped_on",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &DeliveryRef| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.order_delivery",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What is reserved, to pick and shipped for one sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfOrder = xlarge_platform::wire::read(input)?;
                    out(&view(ctx.handle(), &of.order, &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "stock.reserve_order",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hold for a confirmed sales order what the shelves have free",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfOrder = xlarge_platform::wire::read(input)?;
                    out(&reserve_order(ctx.handle(), &of.order).await?)
                })
            },
        },
        ActionDef {
            name: "stock.ship_order",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ship what the pick list says for a sales order, with a delivery note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: ShipOrder = xlarge_platform::wire::read(input)?;
                    out(&ship_weighed(&ctx, &of.order, of.weight_kg, of.parcels).await?)
                })
            },
        },
        ActionDef {
            name: "stock.ship_line",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ship one sales order line from a chosen batch and shelf, with a delivery note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ShipLine = xlarge_platform::wire::read(input)?;
                    out(&ship_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.delivery",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One delivery note and its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&delivery(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.delivery_sheet",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A delivery note as a printed document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    sheet(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "stock.deliveries",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of delivery notes, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    out(&deliveries(ctx.handle(), page).await?)
                })
            },
        },
    ]
}
