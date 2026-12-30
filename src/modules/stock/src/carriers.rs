//! Carriers (gap list C, task 19).
//!
//! A carrier names a service product. Charging one on a draft order adds one
//! shipping line. With no price rule the line takes that product's list price.
//! A rule — fixed, by weight band, by amount band, or free over an amount —
//! is the line's price, in hundredths, and it is worked out again while the
//! order is still a draft (spec 178, A35). Booking a delivery goes through
//! [`DomesticCarrier`]. This build has one client, [`FakeDomestic`], and it
//! never opens a connection.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, wire};

/// What a domestic carrier is asked to book. The reference is the delivery
/// note's own id, so two notes never share a tracking number.
pub struct Consignment<'a> {
    pub reference: &'a str,
    pub parcels: i64,
    pub weight_kg: Decimal,
}

/// The door a domestic carrier is booked through. A live client would be
/// another type. Tests, and this build, use [`FakeDomestic`].
pub trait DomesticCarrier {
    fn book(&self, job: &Consignment) -> Result<String>;
}

/// The one domestic client. The tracking number is the note's id with a
/// prefix. There is no address to call.
pub struct FakeDomestic;

impl DomesticCarrier for FakeDomestic {
    fn book(&self, job: &Consignment) -> Result<String> {
        if job.reference.is_empty() || job.parcels < 1 || job.weight_kg <= Decimal::ZERO {
            return Err(AppError::new("stock.carrier_refused").on_field("tracking"));
        }
        Ok(format!("YK-{}", job.reference))
    }
}

/// What `ship` asks the client. Always the fake: this build has no other.
pub fn book_domestic(job: &Consignment) -> Result<String> {
    FakeDomestic.book(job)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Carrier {
    pub id: String,
    pub code: String,
    pub name: String,
    /// The product's SKU, which is what the form sent.
    pub product: String,
    pub domestic: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Save {
    pub code: String,
    pub name: String,
    pub product: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Charge {
    #[serde(alias = "id")]
    pub order: String,
    pub carrier: String,
}

/// One step of a carrier's delivery rule. `from_value` is grams for a weight
/// band and hundredths for an amount band or a free-over threshold. The fee
/// is hundredths.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Band {
    pub kind: String,
    pub from_value: i64,
    pub fee_kurus: i64,
}

/// Replace a carrier's rule. An empty list clears it, and the line then takes
/// the product's list price again.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetRule {
    pub carrier: String,
    pub bands: Vec<Band>,
}

/// The host wires this into the port sales owns (ADR 0050).
pub struct CarrierRule;

/// One process-wide answer. The host passes a reference to sales' `wire`.
pub static RULE: CarrierRule = CarrierRule;

impl xlarge_module_sales::published::DeliveryFee for CarrierRule {
    fn quote<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<Option<xlarge_module_sales::published::DeliveryPrice>>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            if !ctx.workspace_keeps_records("stock").await? {
                return Ok(None);
            }
            quote_delivery(ctx.handle(), order).await
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShippingLine {
    pub order: String,
    pub line: String,
    pub carrier: String,
    pub unit_price: Decimal,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    id: String,
    code: String,
    name: String,
    product: String,
    domestic: bool,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Hired {
    carrier: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Shipping {
    carrier: String,
    line: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct BandRow {
    kind: String,
    from_value: i64,
    fee_kurus: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct WeightRow {
    weight_kg: Option<Decimal>,
}

fn named(value: &str, field: &'static str, limit: usize) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > limit {
        return Err(AppError::new("stock.carrier_needed").on_field(field));
    }
    Ok(value.to_string())
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The carrier a sales order was charged, by id. None when it was not.
pub async fn hired(handle: &Handle, order: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(carrier) AS carrier FROM stock_order_shipping
             WHERE sales_order = type::record('sales_order', $order)",
        )
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Hired> = response.take(0).map_err(AppError::from)?;
    Ok(row.map(|row| row.carrier))
}

async fn by_code(handle: &Handle, code: &str) -> Result<Option<Kept>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, product.sku AS product, domestic
             FROM stock_carrier WHERE code_key = fn::fold_key($code)",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Carriers, newest first.
pub async fn list(handle: &Handle) -> Result<Vec<Carrier>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, product.sku AS product, domestic
             FROM stock_carrier ORDER BY id DESC",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(shown).collect())
}

fn shown(row: Kept) -> Carrier {
    Carrier {
        id: row.id,
        code: row.code,
        name: row.name,
        product: row.product,
        domestic: row.domestic,
    }
}

/// Record a carrier. The product is named by its SKU. Booking is always the
/// domestic client, so the row says so.
pub async fn save(handle: &Handle, input: Save) -> Result<Carrier> {
    let code = named(&input.code, "code", 20)?;
    let name = named(&input.name, "name", 80)?;
    if by_code(handle, &code).await?.is_some() {
        return Err(AppError::new("stock.carrier_exists").on_field("code"));
    }
    let product = xlarge_module_products::published::by_sku(handle, &input.product)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("product"))?;
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('stock_carrier', $id) SET
                 code = $code, name = $name,
                 product = type::record('product', $product),
                 domestic = true",
        )
        .bind(("id", id.clone()))
        .bind(("code", code))
        .bind(("name", name))
        .bind(("product", product.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, product.sku AS product, domestic
             FROM type::record('stock_carrier', $id)",
        )
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let kept: Option<Kept> = response.take(0).map_err(AppError::from)?;
    Ok(shown(kept.ok_or_else(|| {
        AppError::internal("stock.carrier_unreadable")
    })?))
}

async fn uncharged(handle: &Handle, state: &str, id: &str) -> Result<()> {
    if state != "draft" {
        return Err(AppError::new("stock.shipping_on_draft").on_field("order"));
    }
    if hired(handle, id).await?.is_some() {
        return Err(AppError::new("stock.shipping_already").on_field("carrier"));
    }
    Ok(())
}

fn service(kind: Option<&str>) -> Result<()> {
    if kind != Some("service") {
        return Err(AppError::new("stock.shipping_is_a_service").on_field("carrier"));
    }
    Ok(())
}

async fn local_currency(ctx: &Ctx, id: &str) -> Result<()> {
    let currency = xlarge_module_sales::published::order_currency(ctx.handle(), id)
        .await?
        .unwrap_or_default();
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    if currency != base {
        return Err(AppError::new("stock.shipping_currency").on_field("order"));
    }
    Ok(())
}

fn shipping_price<T>(rule: Option<T>, list: Option<T>) -> Result<T> {
    rule.or(list)
        .ok_or_else(|| AppError::new("stock.no_shipping_price").on_field("carrier"))
}

#[derive(Serialize, SurrealValue)]
pub(crate) struct Choice {
    code: String,
    name: String,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    product: String,
    #[serde(skip)]
    kind: Option<String>,
}

/// Fetch the whole set of bands and list entries in batches. Actual
/// pricing, including weights and rounding, remains with the charge.
pub(crate) async fn choices(ctx: &Ctx, state: &str, order: &str) -> Result<Vec<Choice>> {
    let handle = ctx.handle();
    if let Err(error) = async {
        uncharged(handle, state, order).await?;
        local_currency(ctx, order).await
    }
    .await
    {
        return match error.code.as_str() {
            "stock.shipping_on_draft" | "stock.shipping_already" | "stock.shipping_currency" => {
                Ok(Vec::new())
            }
            _ => Err(error),
        };
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, record::id(product) AS product,
                product.kind AS kind FROM stock_carrier ORDER BY name;
         SELECT VALUE record::id(carrier) FROM stock_carrier_band",
        )
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Choice> = response.take(0).map_err(AppError::from)?;
    let rules: Vec<String> = response.take(1).map_err(AppError::from)?;
    let rules: std::collections::BTreeSet<_> = rules.into_iter().collect();
    rows.retain(|row| service(row.kind.as_deref()).is_ok());
    if !rows.is_empty() {
        let prices = xlarge_module_sales::published::shipping_products(
            handle,
            rows.iter().map(|row| row.product.clone()).collect(),
        )
        .await?;
        rows.retain(|row| {
            prices.get(&row.product).is_some_and(|priced| {
                shipping_price(rules.contains(&row.id).then_some(()), priced.then_some(())).is_ok()
            })
        });
    }
    Ok(rows)
}

/// Add the carrier's shipping line to a draft order, once. A rule on the
/// carrier is the price; without one, the product's list price is. A second
/// charge, a confirmed order, a stocked product, a missing price, or another
/// currency is refused.
pub async fn charge(ctx: &Ctx, input: Charge) -> Result<ShippingLine> {
    let handle = ctx.handle();
    let order = xlarge_module_sales::published::order_to_deliver(handle, input.order.trim())
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_order").on_field("order"))?;
    uncharged(handle, &order.state, &order.id).await?;
    let carrier = by_code(handle, input.carrier.trim())
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_carrier").on_field("carrier"))?;
    let product = xlarge_module_products::published::by_sku(handle, &carrier.product)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("carrier"))?;
    let kind = xlarge_module_products::published::kind_of(handle, &product.id).await?;
    service(kind.as_deref())?;
    local_currency(ctx, &order.id).await?;
    let (list, vat) = xlarge_module_sales::published::list_price(handle, &product.id).await?;
    // The shipping line is not on the order yet, so every line is goods.
    let price = shipping_price(rule_price(handle, &order.id, &carrier.id, "").await?, list)?;
    let (write, mut prices) = xlarge_module_sales::published::priced_lines(
        ctx,
        vec![xlarge_module_sales::published::PricedLine {
            order: Some(order.id.clone()),
            product: Some(product.sku),
            description: None,
            qty: Decimal::ONE,
            unit_price: price,
            vat_code: vat,
        }],
        "draft",
    )
    .await?;
    let (line, unit_price) = prices
        .pop()
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    write
        .and(
            "CREATE stock_order_shipping SET
                 sales_order = type::record('sales_order', $order),
                 carrier = type::record('stock_carrier', $carrier),
                 line = $line",
        )
        .bind("order", &order.id)
        .bind("carrier", carrier.id)
        .bind("line", &line)
        .run()
        .await?;
    xlarge_module_sales::published::lines_added(ctx, &order.id).await?;
    Ok(ShippingLine {
        order: order.id,
        line,
        carrier: carrier.code,
        unit_price,
    })
}

const MOST_BANDS: usize = 20;

/// The fee for one measure, in hundredths. `bands` are `(from, fee)` of one
/// kind, and a weight or amount rule includes a band that starts at nothing,
/// so a small order still has a price.
pub(crate) fn fee_kurus(kind: &str, bands: &[(i64, i64)], measure: Decimal) -> Result<i64> {
    let Some(&(first_from, first_fee)) = bands.first() else {
        return Err(AppError::new("stock.delivery_rule").on_field("bands"));
    };
    match kind {
        "fixed" => Ok(first_fee),
        "free" => Ok(if measure >= Decimal::new(first_from, 2) {
            0
        } else {
            first_fee
        }),
        "weight" | "amount" => bands
            .iter()
            .filter(|(from, _)| {
                let scale = if kind == "weight" { 0 } else { 2 };
                Decimal::new(*from, scale) <= measure
            })
            .max_by_key(|(from, _)| *from)
            .map(|(_, fee)| *fee)
            .ok_or_else(|| AppError::new("stock.delivery_rule").on_field("bands")),
        _ => Err(AppError::new("stock.delivery_rule").on_field("kind")),
    }
}

/// Stored carrier fees are hundredths in every currency.
fn from_hundredths(kurus: i64) -> Decimal {
    Decimal::new(kurus, 2)
}

fn check_bands(bands: &[Band]) -> Result<()> {
    if bands.is_empty() {
        return Ok(());
    }
    if bands.len() > MOST_BANDS {
        return Err(AppError::new("stock.delivery_rule").on_field("bands"));
    }
    let kind = bands[0].kind.as_str();
    if !matches!(kind, "fixed" | "weight" | "amount" | "free") {
        return Err(AppError::new("stock.delivery_rule").on_field("kind"));
    }
    let mut seen = Vec::with_capacity(bands.len());
    let mut starts_at_nothing = false;
    for band in bands {
        if band.kind != kind {
            return Err(AppError::new("stock.delivery_rule").on_field("kind"));
        }
        if band.fee_kurus < 0 || band.from_value < 0 {
            return Err(AppError::new("stock.delivery_rule").on_field("fee"));
        }
        if seen.contains(&band.from_value) {
            return Err(AppError::new("stock.delivery_rule").on_field("from"));
        }
        seen.push(band.from_value);
        if band.from_value == 0 {
            starts_at_nothing = true;
        }
    }
    if matches!(kind, "fixed" | "free") && bands.len() != 1 {
        return Err(AppError::new("stock.delivery_rule").on_field("bands"));
    }
    if kind == "fixed" && !starts_at_nothing {
        return Err(AppError::new("stock.delivery_rule").on_field("from"));
    }
    if matches!(kind, "weight" | "amount") && !starts_at_nothing {
        return Err(AppError::new("stock.delivery_rule").on_field("from"));
    }
    Ok(())
}

/// Record the carrier's rule, replacing whatever was there. The carrier is
/// named by its code.
pub async fn set_rule(handle: &Handle, code: &str, bands: Vec<Band>) -> Result<Vec<Band>> {
    check_bands(&bands)?;
    let carrier = by_code(handle, code.trim())
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_carrier").on_field("carrier"))?;
    // One transaction: the old bands go and the new ones arrive together.
    // The rows are bound, so nothing a caller typed is written into the query.
    let rows: Vec<serde_json::Value> = bands
        .iter()
        .enumerate()
        .map(|(position, band)| {
            serde_json::json!({
                "position": position as i64,
                "kind": band.kind,
                "from": band.from_value,
                "fee": band.fee_kurus,
            })
        })
        .collect();
    handle
        .guarded(
            "DELETE stock_carrier_band WHERE carrier = type::record('stock_carrier', $id);
             FOR $band IN $bands {
                 CREATE stock_carrier_band SET
                     carrier = type::record('stock_carrier', $id),
                     position = <int>$band.position,
                     kind = $band.kind,
                     from_value = <int>$band.from,
                     fee_kurus = <int>$band.fee;
             };",
        )
        .bind("id", carrier.id.clone())
        .bind("bands", rows)
        .run()
        .await?;
    bands_of(handle, &carrier.id).await
}

async fn bands_of(handle: &Handle, carrier: &str) -> Result<Vec<Band>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT kind, from_value, fee_kurus FROM stock_carrier_band
             WHERE carrier = type::record('stock_carrier', $id)
             ORDER BY position",
        )
        .bind(("id", carrier.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<BandRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| Band {
            kind: row.kind,
            from_value: row.from_value,
            fee_kurus: row.fee_kurus,
        })
        .collect())
}

async fn shipping_of(handle: &Handle, order: &str) -> Result<Option<Shipping>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(carrier) AS carrier, line FROM stock_order_shipping
             WHERE sales_order = type::record('sales_order', $order)",
        )
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The price the rule gives this draft, or nothing when the carrier has no
/// rule. `skip` is the shipping line, left out of the goods so the fee is not
/// priced on itself.
async fn rule_price(
    handle: &Handle,
    order: &str,
    carrier: &str,
    skip: &str,
) -> Result<Option<Decimal>> {
    let bands = bands_of(handle, carrier).await?;
    if bands.is_empty() {
        return Ok(None);
    }
    let kind = bands[0].kind.clone();
    let pairs: Vec<(i64, i64)> = bands
        .iter()
        .map(|band| (band.from_value, band.fee_kurus))
        .collect();
    let currency = xlarge_module_sales::published::order_currency(handle, order)
        .await?
        .unwrap_or_default();
    let places = xlarge_module_sales::published::places_of(handle, &currency).await?;
    let lines = xlarge_module_sales::published::line_prices(handle, order).await?;
    let measure = match kind.as_str() {
        "weight" => Decimal::from(weight_grams(handle, &lines, skip).await?),
        "fixed" => Decimal::ZERO,
        _ => goods_amount(&lines, skip, places)?,
    };
    let fee = from_hundredths(fee_kurus(&kind, &pairs, measure)?);
    Ok(Some(
        xlarge_platform::money::Rounding::HalfUp.apply(fee, places),
    ))
}

fn goods_amount(
    lines: &[xlarge_module_sales::published::OrderLineMeasure],
    skip: &str,
    places: u32,
) -> Result<Decimal> {
    let mut total = Decimal::ZERO;
    for line in lines {
        if line.id == skip {
            continue;
        }
        let (net, _) = xlarge_module_sales::published::line_amounts(
            line.qty,
            line.unit_price,
            line.discount,
            line.vat_rate,
            places,
        )?;
        total = total
            .checked_add(net)
            .ok_or_else(|| AppError::new("formula.overflow"))?;
    }
    Ok(total)
}

async fn weight_grams(
    handle: &Handle,
    lines: &[xlarge_module_sales::published::OrderLineMeasure],
    skip: &str,
) -> Result<i64> {
    let mut total = 0_i64;
    for line in lines {
        if line.id == skip {
            continue;
        }
        let Some(product) = line.product.as_deref() else {
            continue;
        };
        let Some(kg) = unit_weight(handle, product).await? else {
            continue;
        };
        total = total
            .checked_add(grams_of(kg * line.qty)?)
            .ok_or_else(|| AppError::new("formula.overflow"))?;
    }
    Ok(total)
}

async fn unit_weight(handle: &Handle, product: &str) -> Result<Option<Decimal>> {
    let mut response = handle
        .conn()
        .query("SELECT weight_kg FROM type::record('stock_item', $id)")
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<WeightRow> = response.take(0).map_err(AppError::from)?;
    Ok(row.and_then(|row| row.weight_kg))
}

fn grams_of(kg: Decimal) -> Result<i64> {
    let grams = (kg * Decimal::from(1000))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    grams
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// What the wired port answers. A confirmed order keeps the price it was
/// confirmed with. A shipping line that was taken off drops the link, so the
/// order can be charged once more.
async fn quote_delivery(
    handle: &Handle,
    order: &str,
) -> Result<Option<xlarge_module_sales::published::DeliveryPrice>> {
    let Some(shipping) = shipping_of(handle, order).await? else {
        return Ok(None);
    };
    let Some(found) = xlarge_module_sales::published::order_to_deliver(handle, order).await? else {
        return Ok(None);
    };
    if found.state != "draft" {
        return Ok(None);
    }
    if !found.lines.iter().any(|line| line.id == shipping.line) {
        handle
            .conn()
            .query(
                "DELETE stock_order_shipping
                 WHERE sales_order = type::record('sales_order', $order)",
            )
            .bind(("order", order.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        return Ok(None);
    }
    let Some(unit_price) = rule_price(handle, order, &shipping.carrier, &shipping.line).await?
    else {
        return Ok(None);
    };
    Ok(Some(xlarge_module_sales::published::DeliveryPrice {
        line: shipping.line,
        unit_price,
    }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.carriers",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The carriers a delivery can be booked with",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&list(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "stock.save_carrier",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a carrier and the service product its shipping line sells",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Save = wire::read(input)?;
                    out(&save(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.charge_shipping",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a carrier's shipping line to a draft order, at its rule or its list price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Charge = wire::read(input)?;
                    out(&charge(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.set_carrier_rule",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a carrier's delivery price: fixed, by weight, by amount, or free over an amount",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetRule = wire::read(input)?;
                    out(&set_rule(ctx.handle(), &input.carrier, input.bands).await?)
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_domestic_client_names_a_tracking_number_and_calls_nobody() {
        let job = Consignment {
            reference: "note-1",
            parcels: 2,
            weight_kg: Decimal::from(4),
        };
        assert_eq!(FakeDomestic.book(&job).expect("a number"), "YK-note-1");
        let empty = Consignment {
            reference: "",
            parcels: 1,
            weight_kg: Decimal::ONE,
        };
        assert_eq!(
            FakeDomestic.book(&empty).expect_err("no reference").code,
            "stock.carrier_refused"
        );
        let none = Consignment {
            reference: "note-1",
            parcels: 0,
            weight_kg: Decimal::ONE,
        };
        assert_eq!(
            book_domestic(&none).expect_err("no parcels").code,
            "stock.carrier_refused"
        );
    }

    #[test]
    fn a_rule_picks_the_band_the_order_has_reached() {
        let weight = [(0, 1000), (5000, 3500)];
        assert_eq!(
            fee_kurus("fixed", &[(0, 1500)], Decimal::new(0, 0)).expect("a fee"),
            1500
        );
        assert_eq!(
            fee_kurus("weight", &weight, Decimal::new(4000, 0)).expect("a fee"),
            1000
        );
        assert_eq!(
            fee_kurus("weight", &weight, Decimal::new(5000, 0)).expect("a fee"),
            3500
        );
        let amount = [(0, 2000), (5000, 500)];
        assert_eq!(
            fee_kurus("amount", &amount, Decimal::new(4999, 2)).expect("a fee"),
            2000
        );
        assert_eq!(
            fee_kurus("amount", &amount, Decimal::new(5000, 2)).expect("a fee"),
            500
        );
        assert_eq!(
            fee_kurus("free", &[(3000, 4000)], Decimal::new(2999, 2)).expect("a fee"),
            4000
        );
        assert_eq!(
            fee_kurus("free", &[(3000, 4000)], Decimal::new(3000, 2)).expect("a fee"),
            0
        );
        assert_eq!(super::from_hundredths(1500).to_string(), "15.00");
        assert_eq!(super::from_hundredths(0).to_string(), "0.00");
    }
}
