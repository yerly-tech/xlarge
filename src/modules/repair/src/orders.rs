//! Repair orders (spec 094): a product brought in, and one unit of it by its
//! batch or serial, its warranty read from the day it was delivered, its
//! spare parts and labour, repaired once and invoiced once.
//!
//! Repairing is three writes, each whole, because the parts are stock's: the
//! order out of repair at the version read, so two repairs at once leave one
//! (1076); each part off the order's shelf into production through stock's
//! `consume`, which refuses a shelf going below nought and answers the part's
//! cost at the moving average of its moment (215); and the order repaired,
//! its moment written (1120), the books told what the parts cost: those
//! charged to the customer as the cost of what was sold (`repair.cost`, 621),
//! the others as the business's own expense (`repair.warranty`, 770), both
//! out of 153 (417). A part short puts back the parts before it and the order
//! back under repair.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    At, Cancelling, Invoiced, LabelRow, LineGone, ListedOrder, NewLabour, NewOrder, NewPart, Order,
    OrderChange, OrderFilter, OrderRow, StageStep, Used, UsedView, Warranty, WarrantyMonths,
};

/// The series an order is numbered from: TMR-2026-0001.
pub const SERIES: &str = "repair.order";

const ORDER_FIELDS: &str = "record::id(id) AS id, code, record::id(product) AS product, sku, \
     product.name AS product_name, lot, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     priority, reference, description, planned_at, shelf, state, fitted AS used, parts_cost, repaired_at, \
     reason, invoice, product.repair_warranty_months AS warranty_months, version";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("repair.stale")
        .with("id", id)
        .on_field("version")
}

fn at_places(amount: Decimal, places: u32) -> Decimal {
    let mut rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(places);
    rounded
}

async fn places(ctx: &Ctx) -> Result<u32> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    Ok(
        xlarge_module_currency::published::by_code(ctx.handle(), &base)
            .await?
            .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2)),
    )
}

fn still_open(order: &OrderRow) -> Result<()> {
    match order.state.as_str() {
        "draft" | "confirmed" | "under_repair" => Ok(()),
        "repaired" | "cancelled" => Err(AppError::new("repair.repaired").on_field("state")),
        _ => Err(AppError::new("repair.not_open").on_field("state")),
    }
}

/// The company of an order this request has read: its shelf's.
pub(crate) async fn company_of(handle: &Handle, id: &str) -> Result<String> {
    let kept = company::reads_record(handle, "repair_order", id)
        .await?
        .flatten();
    company::write_company(handle, kept.as_deref())
}

pub async fn order_row(ctx: &Ctx, id: &str) -> Result<OrderRow> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ORDER_FIELDS} FROM type::record('repair_order', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<OrderRow> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("repair.no_such_order"))?;
    let places = places(ctx).await?;
    row.parts_cost = row.parts_cost.map(|cost| at_places(cost, places));
    Ok(row)
}

/// The unit's warranty: from the latest day stock delivered that batch or
/// serial to that customer, for the product's months.
async fn warranty(ctx: &Ctx, row: &OrderRow) -> Result<Option<Warranty>> {
    let (Some(lot), Some(partner), Some(months)) = (&row.lot, &row.partner, row.warranty_months)
    else {
        return Ok(None);
    };
    let Some(delivered) =
        xlarge_module_stock::published::delivered_on(ctx.handle(), &row.sku, lot, partner).await?
    else {
        return Ok(None);
    };
    let Ok(day) = chrono::NaiveDate::parse_from_str(&delivered, "%Y-%m-%d") else {
        return Ok(None);
    };
    let until = day
        .checked_add_months(chrono::Months::new(u32::try_from(months).unwrap_or(0)))
        .unwrap_or(day);
    Ok(Some(Warranty {
        delivered_on: delivered,
        until: until.format("%Y-%m-%d").to_string(),
        under: ctx.today().date <= until,
    }))
}

pub fn totals(lines: &[Used], places: u32) -> (Vec<UsedView>, Decimal, Decimal, Decimal) {
    let mut views = Vec::new();
    let (mut net, mut vat, mut charged) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for (at, line) in lines.iter().enumerate() {
        let line_net = at_places(line.qty * line.price, places);
        let line_vat = at_places(line_net * line.rate / Decimal::ONE_HUNDRED, places);
        net += line_net;
        vat += line_vat;
        if line.chargeable {
            charged += line_net + line_vat;
        }
        views.push(UsedView {
            position: at + 1,
            line: line.clone(),
            net: line_net,
            tax: line_vat,
            gross: line_net + line_vat,
        });
    }
    (views, net, vat, charged)
}

/// What an open order's parts are expected to cost: each part's quantity at
/// its moving average today.
async fn expected_cost(ctx: &Ctx, lines: &[Used]) -> Result<Decimal> {
    let mut cost = Decimal::ZERO;
    for line in lines.iter().filter(|line| line.kind == "part") {
        if let Some(sku) = &line.sku {
            let average = xlarge_module_stock::published::moving_average(ctx.handle(), sku)
                .await?
                .unwrap_or_default();
            cost += line.qty * average;
        }
    }
    Ok(at_places(cost, places(ctx).await?))
}

/// The order's way through the workshop, draft to repaired. `repairing` is
/// the short move while the parts are being taken off the shelf, not a stage
/// a person waits at, so the card shows the four a reader recognises. A
/// cancelled order has reached none of them.
pub fn stages_of(state: &str) -> Vec<StageStep> {
    const WAY: [&str; 4] = ["draft", "confirmed", "under_repair", "repaired"];
    let current = match state {
        "repairing" => Some("under_repair"),
        "draft" | "confirmed" | "under_repair" | "repaired" => Some(state),
        _ => None,
    };
    let at = current.and_then(|state| WAY.iter().position(|key| *key == state));
    WAY.iter()
        .enumerate()
        .map(|(position, key)| StageStep {
            key: (*key).to_string(),
            position,
            current: at == Some(position),
            reached: at.is_some_and(|at| position <= at),
        })
        .collect()
}

pub async fn order(ctx: &Ctx, id: &str) -> Result<Order> {
    let row = order_row(ctx, id).await?;
    let (views, net, vat, charged) = totals(&row.used, places(ctx).await?);
    let open = ["draft", "confirmed", "under_repair"].contains(&row.state.as_str());
    let expected = if open {
        Some(expected_cost(ctx, &row.used).await?)
    } else {
        None
    };
    let warranty = warranty(ctx, &row).await?;
    let stages = stages_of(&row.state);
    Ok(Order {
        warranty_text: warranty.as_ref().map(|w| {
            if w.under {
                format!("{} → {}", w.delivered_on, w.until)
            } else {
                format!("{} ✕ {}", w.delivered_on, w.until)
            }
        }),
        warranty,
        draft: row.state == "draft",
        confirmed: row.state == "confirmed",
        under_repair: row.state == "under_repair",
        open,
        invoiceable: row.state == "repaired"
            && invoicing(ctx).is_ok()
            && row.invoice.is_none()
            && row.partner.is_some()
            && row.used.iter().any(|line| line.chargeable),
        expected_cost: expected,
        stages,
        views,
        net,
        vat,
        gross: net + vat,
        charged,
        row,
    })
}

pub async fn orders(ctx: &Ctx, page: Page, filter: OrderFilter) -> Result<Listing<ListedOrder>> {
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push("(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(lot ?? '') CONTAINS fn::fold_key($query))");
    }
    let found = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "repair_order",
            fields: ORDER_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &OrderRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut rows = Vec::with_capacity(found.rows.len());
    for row in found.rows {
        let open = matches!(row.state.as_str(), "draft" | "confirmed" | "under_repair");
        let expected_cost = if open {
            Some(expected_cost(ctx, &row.used).await?)
        } else {
            None
        };
        rows.push(ListedOrder { row, expected_cost });
    }
    Ok(Listing {
        rows,
        next_cursor: found.next_cursor,
    })
}

/// What one repair order's printed label says (spec 178). Its number comes
/// first because that is what the label's QR code carries: a scanner reads
/// back the order, and nothing about the customer.
pub async fn label(ctx: &Ctx, id: &str) -> Result<LabelRow> {
    let order = order(ctx, id).await?;
    Ok(LabelRow {
        code: order.row.code,
        sku: order.row.sku,
        lot: order.row.lot,
        partner_name: order.row.partner_name,
        description: order.row.description,
        state: order.row.state,
    })
}

/// A batch's or serial's repairs, newest first, one page at a time, for its
/// screen. The screen reads `any` and `items`; the cursor is what asks for
/// the rest.
pub async fn of_lot(handle: &Handle, lot: &str, page: Page) -> Result<serde_json::Value> {
    let Some(named) = xlarge_module_stock::published::lot_named(handle, lot).await? else {
        return Ok(serde_json::json!({ "any": false, "items": [] }));
    };
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    binds.push(("sku", serde_json::json!(named.sku)));
    binds.push(("lot", serde_json::json!(named.code)));
    let found = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "repair_order",
            fields: ORDER_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &["sku = $sku", "lot = $lot", READ_IN],
        },
        &page,
        binds,
        |row: &OrderRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut value = serde_json::json!({
        "any": !found.rows.is_empty(),
        "items": found.rows,
    });
    if let Some(cursor) = found.next_cursor {
        value["nextCursor"] = serde_json::json!(cursor);
    }
    Ok(value)
}

/// The company of the orders from before they kept one, given once: their
/// shelf's, or the first where the shelf is gone.
pub(crate) async fn give_old_orders_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::distinct(
                     (SELECT VALUE shelf FROM repair_order WHERE company = NONE))",
        )
        .await
        .map_err(AppError::from)?;
    let shelves: Vec<String> = response.take(0).map_err(AppError::from)?;
    if shelves.is_empty() {
        return Ok(());
    }
    let mut given: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for shelf in shelves {
            let company = xlarge_module_stock::published::company_of_shelf(handle, &shelf).await?;
            if let Some(company) = company {
                given.insert(shelf, company);
            }
        }
    }
    handle
        .guarded(
            "UPDATE repair_order SET
                 company = type::record('company', $given[shelf] ?? 'the'), version = version + 1
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TMR-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub(crate) async fn default_shelf(handle: &Handle) -> Result<Option<String>> {
    xlarge_module_stock::published::first_shelf(handle).await
}

/// The unit's batch or serial: of the product brought in, or refused.
async fn a_unit(handle: &Handle, sku: &str, lot: Option<String>) -> Result<Option<String>> {
    let Some(code) = tidy(lot) else {
        return Ok(None);
    };
    let of = xlarge_module_stock::published::products_of_lot(handle, &code).await?;
    if of.iter().any(|product| product.eq_ignore_ascii_case(sku)) {
        Ok(Some(code))
    } else if of.is_empty() {
        Err(AppError::not_found("repair.no_such_lot").on_field("lot"))
    } else {
        Err(AppError::new("repair.lot_of_another_product").on_field("lot"))
    }
}

/// A repair order for a product brought in, a draft (1095), numbered.
/// Who opened it is kept on the row, and the company of the shelf its parts
/// come from.
pub async fn open(ctx: &Ctx, input: NewOrder) -> Result<OrderRow> {
    let handle = ctx.handle();
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_such_product").on_field("product"))?;
    let lot = a_unit(handle, &product.sku, input.lot).await?;
    let partner = tidy(input.partner);
    if let Some(partner) = &partner {
        xlarge_module_partners::published::kind_of(handle, partner)
            .await?
            .ok_or_else(|| AppError::not_found("repair.no_such_customer").on_field("partner"))?;
    }
    let priority = input.priority.unwrap_or(1);
    if !(0..=3).contains(&priority) {
        return Err(AppError::new("repair.bad_priority").on_field("priority"));
    }
    let planned_at = match tidy(input.planned_at) {
        Some(typed) => Some(
            xlarge_platform::clock::instant(&typed, ctx.timezone())
                .ok_or_else(|| AppError::new("repair.bad_time").on_field("plannedAt"))?,
        ),
        None => None,
    };
    let shelf = match tidy(input.shelf) {
        Some(code) => xlarge_module_stock::published::shelf(handle, &code)
            .await?
            .ok_or_else(|| AppError::not_found("repair.no_such_shelf").on_field("shelf"))?,
        None => default_shelf(handle)
            .await?
            .ok_or_else(|| AppError::new("repair.no_shelf").on_field("shelf"))?,
    };
    let company = xlarge_module_stock::published::company_of_shelf(handle, &shelf).await?;
    let company = company::write_company(handle, company.as_deref())?;
    the_series(handle).await?;
    let period = series::period_at(
        series::Reset::Yearly,
        planned_at.unwrap_or_else(|| ctx.now()),
        ctx.timezone(),
    );
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM repair_order")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('repair_order', $id) SET code = $code,
                 company = type::record('company', $company),
                 product = type::record('product', $product), sku = $sku, lot = $lot ?? NONE,
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 priority = $priority, reference = $reference ?? NONE,
                 description = $description,
                 planned_at = IF $planned_at THEN <datetime>$planned_at ELSE NONE END,
                 shelf = $shelf, opened_by = type::record('app_user', $by);"
        ))
        .bind("id", &id)
        .bind("company", company)
        .bind("product", &product.id)
        .bind("sku", &product.sku)
        .bind("lot", lot)
        .bind("partner", partner)
        .bind("priority", priority)
        .bind("reference", tidy(input.reference))
        .bind("description", input.description.trim())
        .bind("planned_at", planned_at.map(|at| at.to_rfc3339()))
        .bind("shelf", shelf)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    drop(_one_at_a_time);
    order_row(ctx, &id).await
}

pub async fn update(ctx: &Ctx, change: OrderChange) -> Result<OrderRow> {
    let handle = ctx.handle();
    still_open(&order_row(ctx, &change.id).await?)?;
    if change
        .priority
        .is_some_and(|priority| !(0..=3).contains(&priority))
    {
        return Err(AppError::new("repair.bad_priority").on_field("priority"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('repair_order', $id) SET
                 description = $description ?? description,
                 priority = $priority ?? priority,
                 reference = IF $set_reference THEN $reference ?? NONE ELSE reference END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"repair.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("description", tidy(change.description))
        .bind("priority", change.priority)
        .bind("set_reference", change.reference.is_some())
        .bind("reference", tidy(change.reference.flatten()))
        .run()
        .await?;
    order_row(ctx, &change.id).await
}

/// One step of an order from the state it is in, refused out of turn.
pub async fn step(
    ctx: &Ctx,
    at: At,
    from: &[&str],
    to: &str,
    reason: Option<String>,
) -> Result<OrderRow> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    if !from.contains(&order.state.as_str()) {
        return Err(AppError::new("repair.not_now").on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('repair_order', $id) SET state = $to,
                 reason = $reason ?? reason, version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"repair.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("from", &order.state)
        .bind("to", to)
        .bind("reason", reason)
        .run()
        .await?;
    order_row(ctx, &at.id).await
}

pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<OrderRow> {
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("repair.reason_needed").on_field("reason"))?;
    step(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        &["draft", "confirmed", "under_repair"],
        "cancelled",
        Some(reason),
    )
    .await
}

async fn add(ctx: &Ctx, id: &str, version: i64, line: Used) -> Result<Order> {
    let handle = ctx.handle();
    still_open(&order_row(ctx, id).await?)?;
    handle
        .guarded(
            "LET $added = (UPDATE type::record('repair_order', $id) SET
                 fitted += {
                     kind: $line.kind, sku: $line.sku ?? NONE, lot: $line.lot ?? NONE,
                     name: $line.name, qty: <decimal>$line.qty, price: <decimal>$line.price,
                     vat: $line.vat, rate: <decimal>$line.rate, chargeable: $line.chargeable
                 },
                 version = version + 1
             WHERE version = $version AND state IN ['draft', 'confirmed', 'under_repair'] RETURN VALUE id);
             IF array::len($added) = 0 { THROW '{\"code\":\"repair.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id)
        .bind("version", version)
        .bind(
            "line",
            serde_json::json!({
                "kind": line.kind, "sku": line.sku, "lot": line.lot, "name": line.name,
                "qty": line.qty.to_string(), "price": line.price.to_string(), "vat": line.vat,
                "rate": line.rate.to_string(), "chargeable": line.chargeable,
            }),
        )
        .run()
        .await?;
    self::order(ctx, id).await
}

async fn vat_rate(handle: &Handle, code: &str) -> Result<(String, Decimal)> {
    let rate = xlarge_module_tax::published::by_code(handle, code)
        .await?
        .ok_or_else(|| {
            AppError::not_found("repair.no_such_vat")
                .with("vat", code)
                .on_field("vat")
        })?;
    Ok((rate.code, rate.rate))
}

/// Whether the order's unit is under warranty now: what a new line starts
/// as, not charged.
async fn under_warranty(ctx: &Ctx, id: &str) -> Result<bool> {
    let row = order_row(ctx, id).await?;
    Ok(warranty(ctx, &row).await?.is_some_and(|w| w.under))
}

/// A spare part, at its list price and VAT rate unless others are given,
/// from its batch or serial where it is kept so; not charged while the unit
/// is under warranty unless said.
pub async fn add_part(ctx: &Ctx, input: NewPart) -> Result<Order> {
    let handle = ctx.handle();
    still_open(&order_row(ctx, &input.id).await?)?;
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("repair.bad_qty").on_field("qty"));
    }
    let product =
        xlarge_module_products::published::by_sku_or_barcode(handle, input.product.trim())
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| AppError::not_found("repair.no_such_product").on_field("product"))?;
    let lot = match tidy(input.lot) {
        Some(code) => Some(
            a_unit(handle, &product.sku, Some(code))
                .await
                .map_err(|err| err.on_field("partLot"))?
                .unwrap_or_default(),
        ),
        None => None,
    };
    let (listed, listed_vat) = if ctx.workspace_has("sales") {
        xlarge_module_sales::published::list_price(handle, &product.id).await?
    } else {
        (None, None)
    };
    let price = input
        .price
        .or(listed)
        .ok_or_else(|| AppError::new("repair.price_needed").on_field("price"))?;
    let vat = tidy(input.vat)
        .or(listed_vat)
        .ok_or_else(|| AppError::new("repair.vat_needed").on_field("vat"))?;
    let (vat, rate) = vat_rate(handle, &vat).await?;
    let chargeable = match input.chargeable {
        Some(chargeable) => chargeable,
        None => !under_warranty(ctx, &input.id).await?,
    };
    add(
        ctx,
        &input.id,
        input.version,
        Used {
            kind: "part".into(),
            sku: Some(product.sku),
            lot,
            name: product.name,
            qty: input.qty,
            price,
            vat,
            rate,
            chargeable,
        },
    )
    .await
}

pub async fn add_labour(ctx: &Ctx, input: NewLabour) -> Result<Order> {
    let four = Decimal::from(4);
    if input.hours <= Decimal::ZERO || (input.hours * four).fract() != Decimal::ZERO {
        return Err(AppError::new("repair.bad_hours").on_field("hours"));
    }
    if input.rate < Decimal::ZERO {
        return Err(AppError::new("repair.bad_price").on_field("rate"));
    }
    let name = input.description.trim().to_string();
    if name.is_empty() {
        return Err(AppError::new("field.required").on_field("description"));
    }
    let (vat, rate) = vat_rate(ctx.handle(), input.vat.trim()).await?;
    let chargeable = match input.chargeable {
        Some(chargeable) => chargeable,
        None => !under_warranty(ctx, &input.id).await?,
    };
    add(
        ctx,
        &input.id,
        input.version,
        Used {
            kind: "labour".into(),
            sku: None,
            lot: None,
            name,
            qty: input.hours,
            price: input.rate,
            vat,
            rate,
            chargeable,
        },
    )
    .await
}

pub async fn remove_line(ctx: &Ctx, input: LineGone) -> Result<Order> {
    let handle = ctx.handle();
    let order = order_row(ctx, &input.id).await?;
    still_open(&order)?;
    let at = usize::try_from(input.position).unwrap_or(0);
    if at == 0 || at > order.used.len() {
        return Err(AppError::not_found("repair.no_such_line").on_field("position"));
    }
    handle
        .guarded(
            "LET $gone = (UPDATE type::record('repair_order', $id) SET
                 fitted = array::remove(fitted, $at), version = version + 1
             WHERE version = $version AND state IN ['draft', 'confirmed', 'under_repair'] RETURN VALUE id);
             IF array::len($gone) = 0 { THROW '{\"code\":\"repair.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("at", at - 1)
        .run()
        .await?;
    self::order(ctx, &input.id).await
}

/// Repaired: its parts off the shelf into production, the books told what
/// they cost, and the order kept as it was from then on.
pub async fn repair(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    still_open(&order)?;
    if order.state != "under_repair" {
        return Err(AppError::new("repair.not_now").on_field("state"));
    }
    if order.used.iter().any(|line| line.kind == "part") {
        ctx.refuse_read_only("stock", "repair.repair")?;
    }
    let company = company_of(handle, &at.id).await?;
    let handle = &handle.working_in(&company)?;
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('repair_order', $id) SET state = 'repairing',
                 version = version + 1 WHERE version = $version AND state = 'under_repair' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"repair.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    let by = ctx.principal().user.clone();
    let day = today(ctx);
    let mut taken: Vec<(xlarge_module_stock::published::Selling, Decimal, bool)> = Vec::new();
    let mut refused = None;
    for line in order.used.iter().filter(|line| line.kind == "part") {
        let part = xlarge_module_stock::published::Selling {
            sku: line.sku.clone().unwrap_or_default(),
            lot: line.lot.clone(),
            shelf: order.shelf.clone(),
            qty: line.qty,
            reference: order.code.clone(),
        };
        match xlarge_module_stock::published::consume(handle, &by, part.clone(), &day).await {
            Ok(cost) => taken.push((part, cost, line.chargeable)),
            Err(err) => {
                refused = Some(err);
                break;
            }
        }
    }
    if let Some(err) = refused {
        for (part, cost, _) in &taken {
            xlarge_module_stock::published::put_back_from_production(
                handle,
                &by,
                part.clone(),
                *cost,
                &day,
            )
            .await?;
        }
        handle
            .guarded("UPDATE type::record('repair_order', $id) SET state = 'under_repair', version = version + 1;")
            .bind("id", &at.id)
            .run()
            .await?;
        return Err(err);
    }
    let charged: Decimal = taken
        .iter()
        .filter(|(_, _, c)| *c)
        .map(|(_, cost, _)| *cost)
        .sum();
    let free: Decimal = taken
        .iter()
        .filter(|(_, _, c)| !*c)
        .map(|(_, cost, _)| *cost)
        .sum();
    let (charged_books, free_books) = (the_books("$charged_"), the_books("$free_"));
    handle
        .guarded(format!(
            "UPDATE type::record('repair_order', $id) SET state = 'repaired',
                 parts_cost = <decimal>$parts_cost, repaired_at = time::now(), repaired_on = $day,
                 version = version + 1;
             IF <decimal>$charged_amount > 0dec {{ {charged_books}; }};
             IF <decimal>$free_amount > 0dec {{ {free_books}; }};"
        ))
        .bind("id", &at.id)
        .bind("parts_cost", (charged + free).to_string())
        .bind("day", &day)
        .bind(
            "charged_document",
            format!("repair_order:{}:charged", at.id),
        )
        .bind("charged_company", &company)
        .bind("free_company", &company)
        .bind("charged_kind", books::kind::REPAIR_COST)
        .bind("charged_day", &day)
        .bind("charged_reference", &order.code)
        .bind("charged_partner", Option::<String>::None)
        .bind("charged_amount", charged.to_string())
        .bind("free_document", format!("repair_order:{}:free", at.id))
        .bind("free_kind", books::kind::REPAIR_WARRANTY)
        .bind("free_day", &day)
        .bind("free_reference", &order.code)
        .bind("free_partner", Option::<String>::None)
        .bind("free_amount", free.to_string())
        .run()
        .await?;
    self::order(ctx, &at.id).await
}

/// The platform's books statement with its parameters named for one half.
fn the_books(named: &'static str) -> String {
    books::statement().replace("$books_", named)
}

fn invoicing(ctx: &Ctx) -> Result<()> {
    if !ctx.workspace_has("invoice") {
        return Err(AppError::new("repair.no_invoice"));
    }
    Ok(())
}

/// A repaired order's chargeable lines as an invoice draft of the order's own
/// company for its customer, once.
pub async fn invoice(ctx: &Ctx, at: At) -> Result<Invoiced> {
    let handle = ctx.handle();
    invoicing(ctx)?;
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    if order.state != "repaired" {
        return Err(AppError::new("repair.not_repaired").on_field("state"));
    }
    if order.invoice.is_some() {
        return Err(AppError::new("repair.invoiced"));
    }
    let partner = order
        .partner
        .clone()
        .ok_or_else(|| AppError::new("repair.no_customer").on_field("partner"))?;
    let lines: Vec<xlarge_module_invoice::published::DraftLine> = order
        .used
        .iter()
        .filter(|line| line.chargeable)
        .map(|line| xlarge_module_invoice::published::DraftLine {
            product: line.sku.clone(),
            description: format!("{}: {}", order.code, line.name),
            qty: line.qty,
            unit_price: line.price,
            discount: None,
            loyalty_discount: 0,
            vat_code: line.vat.clone(),
        })
        .collect();
    if lines.is_empty() {
        return Err(AppError::new("repair.nothing_to_invoice"));
    }
    let count = lines.len();
    let company = company_of(handle, &order.id).await?;
    let drafted = xlarge_module_invoice::published::draft_in_company(
        ctx,
        xlarge_module_invoice::published::DraftInvoice {
            partner,
            note: Some(format!("{}: {}", order.code, order.description)),
            lines,
        },
        &company,
    )
    .await?;
    let marked = handle
        .guarded(
            "LET $marked = (UPDATE type::record('repair_order', $id) SET invoice = $invoice,
                 version = version + 1 WHERE version = $version AND invoice = NONE RETURN VALUE id);
             IF array::len($marked) = 0 { THROW '{\"code\":\"repair.invoiced\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("invoice", &drafted)
        .run()
        .await;
    if let Err(err) = marked {
        if let Err(dropped) = xlarge_module_invoice::published::drop_draft(ctx, &drafted).await {
            tracing::warn!(code = %dropped.code, "a second invoice draft for a repair was left");
        }
        return Err(err);
    }
    Ok(Invoiced {
        invoice: drafted,
        lines: count,
    })
}

/// How many months a product is under warranty, a manager's to set.
pub async fn set_warranty_months(
    handle: &Handle,
    input: WarrantyMonths,
) -> Result<serde_json::Value> {
    if input
        .months
        .is_some_and(|months| !(0..=120).contains(&months))
    {
        return Err(AppError::new("repair.bad_months").on_field("months"));
    }
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_such_product").on_field("product"))?;
    handle
        .guarded(
            "UPDATE type::record('product', $product) SET repair_warranty_months = $months, version += 1;",
        )
        .bind("product", &product.id)
        .bind("months", input.months)
        .run()
        .await?;
    Ok(serde_json::json!({ "product": product.sku, "months": input.months }))
}
