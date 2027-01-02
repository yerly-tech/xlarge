//! Transfers between shelves, with goods in transit (spec 017).
//!
//! A transfer is a document, TRF-2026-0001: a draft gathers lines; sent, its
//! goods leave the first shelf for the place in transit, where they are on no
//! shelf and free for nothing; received, they reach the second shelf. Each
//! step is one transaction with its moves, and the steps only go forward
//! (docs/invariants.md 246): a draft may be cancelled, a sent transfer may
//! not. Nothing but a transfer moves stock into or out of in transit — the
//! ledger's guard says so — and a line sent is never more than its shelf has
//! (252), by the same guard.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, series};

use crate::actions::{
    SHELF_RULE, location_by_code, lot_by_code, place_warehouse, product_named, shelf_loads,
};

/// The transfer series: TRF-2026-0001, counted again each year.
pub const SERIES: &str = "stock.transfer";

/// The place in transit, which every workspace has.
pub const TRANSIT: &str = "TRANSIT";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TransferRef {
    pub id: String,
    pub code: String,
    pub from_code: String,
    pub to_code: String,
    pub state: String,
}

/// One transfer and its lines.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub code: String,
    /// The two shelves' codes.
    pub from: String,
    pub to: String,
    pub state: String,
    /// The company of the shelf it leaves, whose people read and move it.
    pub company: String,
    pub note: Option<String>,
    pub sent_on: Option<String>,
    pub received_on: Option<String>,
    /// Lines can be added and the transfer can be cancelled.
    pub draft: bool,
    pub sendable: bool,
    /// On its way: it can be received.
    pub sent: bool,
    pub lines: Vec<TransferLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TransferLine {
    pub position: i64,
    pub sku: String,
    pub name: String,
    pub lot: Option<String>,
    pub qty: Decimal,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTransfer {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTransferLine {
    pub id: String,
    pub sku: String,
    #[serde(default)]
    pub lot: Option<String>,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that leads the client to the transfer's own screen next.
fn leading_to(transfer: &Transfer) -> Result<serde_json::Value> {
    let mut answer = out(transfer)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:stock.transfer_document",
        "about": { "id": transfer.id },
    });
    Ok(answer)
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TRF-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// The place in transit, made for a workspace that does not have it yet: a
/// workspace sown before spec 017 is given it on its next start.
///
/// It is on the default warehouse from its first write. The schema's own pass
/// over places without a warehouse has run by now, and would otherwise move
/// the row only when the file is next applied. A place an earlier build made
/// without one is put on it here, once.
pub async fn ensure_transit_place(handle: &Handle) -> Result<()> {
    let found = match location_by_code(handle, TRANSIT, "code").await {
        Ok(place) => Some(place),
        Err(refusal) if refusal.code == "stock.no_such_location" => None,
        Err(refusal) => return Err(refusal),
    };
    if let Some(place) = &found
        && place_warehouse(handle, place).await?.is_some()
    {
        return Ok(());
    }
    let warehouse = crate::warehouses::default_warehouse(handle).await?;
    if let Some(place) = found {
        // Two starts at once: the second finds the warehouse there and
        // writes nothing.
        handle
            .guarded(
                "UPDATE type::record('stock_location', $place) SET
                     warehouse = type::record('stock_warehouse', $warehouse),
                     usage = usage ?? 'transit',
                     version = version + 1
                 WHERE warehouse = NONE AND kind = 'transit';",
            )
            .bind("place", place)
            .bind("warehouse", warehouse)
            .run()
            .await?;
        return Ok(());
    }
    match crate::actions::add_location_in(
        handle,
        crate::model::NewLocation {
            code: TRANSIT.into(),
            name: "In transit".into(),
            kind: "transit".into(),
            issues_to_work: false,
            parent: None,
        },
        &warehouse,
    )
    .await
    {
        Ok(_) => Ok(()),
        // Another start made it between the read and the write.
        Err(refusal) if refusal.code == "stock.location_code_taken" => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The company of a shelf: its warehouse's, or `company:the` for a shelf with
/// no warehouse. Read on the editor connection, which sees every warehouse: a
/// company session would read another company's warehouse as nothing, and the
/// fallback would make it `company:the`. A shelf that is not there is
/// `stock.no_such_location` on `field`.
pub(crate) async fn shelf_company(handle: &Handle, shelf: &str, field: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(warehouse.company ?? type::record('company', 'the'))
                 FROM type::record('stock_location', $shelf)",
        )
        .bind(("shelf", shelf.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_location").on_field(field))
}

/// Start a transfer from one shelf to another, as a draft. It belongs to the
/// company of the shelf it leaves, which must be one of the person's.
pub async fn new_transfer(ctx: &Ctx, input: NewTransfer) -> Result<Transfer> {
    let handle = ctx.handle();
    let from = location_by_code(handle, &input.from, "from").await?;
    let to = location_by_code(handle, &input.to, "to").await?;
    let shelf_company = shelf_company(handle, &from, "from").await?;
    let company = company::write_company(handle, Some(&shelf_company))?;
    let note = input
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .map(str::to_string);
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('stock_transfer', $id) SET
                 code = $code, from_location = type::record('stock_location', $from),
                 to_location = type::record('stock_location', $to), state = 'draft', note = $note ?? NONE,
                 company = type::record('company', $company),
                 by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("from", from)
        .bind("to", to)
        .bind("note", note)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    transfer(handle, &id).await
}

/// Add a line to a draft: a product, its batch where it is kept in batches,
/// and how much, in the product's own unit. Answers the line.
pub async fn add_line(ctx: &Ctx, input: NewTransferLine) -> Result<TransferLine> {
    let handle = ctx.handle();
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let id = input.id.trim().to_string();
    transfer(handle, &id).await?;
    let product = product_named(handle, &input.sku).await?.id;
    let lot = match input
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty())
    {
        None => None,
        Some(code) => Some(
            lot_by_code(handle, &product, code)
                .await?
                .ok_or_else(|| AppError::not_found("stock.no_such_lot").on_field("lot"))?
                .id,
        ),
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $transfer = (SELECT VALUE id FROM type::record('stock_transfer', $id)
                              WHERE {READ_IN})[0];
             IF $transfer = NONE {{
                 THROW '{{\"code\":\"stock.no_such_transfer\",\"field\":\"id\"}}'
             }};
             LET $next = array::len(SELECT VALUE id FROM stock_transfer_line
                                    WHERE transfer = $transfer) + 1;
             CREATE stock_transfer_line SET transfer = $transfer, position = $next,
                 product = type::record('product', $product),
                 lot = IF ($lot ?? NONE) = NONE THEN NONE ELSE type::record('stock_lot', $lot) END,
                 qty = type::decimal($qty);"
        ))
        .bind("id", id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("product", product)
        .bind("lot", lot)
        .bind("qty", input.qty.to_string())
        .run()
        .await?;
    transfer(handle, &id)
        .await?
        .lines
        .pop()
        .ok_or_else(|| AppError::internal("stock.transfer_line_not_written"))
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Moving {
    product: String,
    lot: Option<String>,
    qty: Decimal,
}

fn has_lines<T>(lines: &[T]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("stock.nothing_to_send"));
    }
    Ok(())
}

/// What a transfer moves, and the unit each product is counted in, which every
/// move carries and the ledger checks.
async fn its_lines(handle: &Handle, id: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(product) AS product,
                    IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot, qty
                 FROM stock_transfer_line
                 WHERE transfer = type::record('stock_transfer', $id) ORDER BY position",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<Moving> = response.take(0).map_err(AppError::from)?;
    has_lines(&lines)?;
    let mut units: BTreeMap<String, String> = BTreeMap::new();
    for line in &lines {
        if !units.contains_key(&line.product) {
            let found = xlarge_module_products::published::by_id(handle, &line.product)
                .await?
                .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
            units.insert(line.product.clone(), found.unit);
        }
    }
    Ok(lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "product": line.product, "lot": line.lot, "qty": line.qty.to_string(),
                "unit": units.get(&line.product),
            })
        })
        .collect())
}

/// Send a draft: its goods leave the first shelf for in transit, today.
pub async fn send(ctx: &Ctx, id: &str) -> Result<Transfer> {
    step(ctx, id, "sent").await
}

/// Receive a sent transfer: its goods leave in transit for the second shelf.
pub async fn receive(ctx: &Ctx, id: &str) -> Result<Transfer> {
    step(ctx, id, "received").await
}

/// One step forward with its moves, in one transaction. The state moves first,
/// so the ledger's guard finds the transfer in the state its moves need, and
/// only from the state this step starts from: the check below is a read, and a
/// second press that passed it at the same moment is refused by the write
/// itself, inside the transaction that would have moved the goods again.
async fn step(ctx: &Ctx, id: &str, to_state: &str) -> Result<Transfer> {
    let handle = ctx.handle();
    let id = id.trim().to_string();
    let found = transfer(handle, &id).await?;
    let ready = match to_state {
        "sent" => found.draft,
        _ => found.sent,
    };
    if !ready {
        return Err(AppError::new("stock.transfer_cannot")
            .with("from", &found.state)
            .on_field("state"));
    }
    let lines = its_lines(handle, &id).await?;
    let _writer = company::write_company(handle, Some(&found.company))?;
    let (open, companies) = company::bound(handle);
    let transit = location_by_code(handle, TRANSIT, "to")
        .await
        .map_err(|_| AppError::new("stock.no_transit_place"))?;
    let loads = shelf_loads();
    // Out of where the goods are, into where they go next.
    let (out_of, into) = if to_state == "sent" {
        ("from", "transit")
    } else {
        ("transit", "to")
    };
    handle
        .guarded(format!(
            "LET $transfer = type::record('stock_transfer', $id);
             LET $from = (SELECT VALUE from_location FROM $transfer)[0];
             LET $to = (SELECT VALUE to_location FROM $transfer)[0];
             LET $transit = type::record('stock_location', $transit_id);
             LET $out = IF $out_of = 'from' THEN $from ELSE $transit END;
             LET $in = IF $into = 'to' THEN $to ELSE $transit END;
             -- The shelf it reaches is the transfer's company's, a shelf with
             -- no warehouse being the first company's. A draft written before
             -- the document's own check held that is refused here, with the
             -- step, before a line moves.
             LET $transfer_company = (SELECT VALUE company FROM $transfer)[0]
                 ?? type::record('company', 'the');
             LET $to_company = (SELECT VALUE warehouse.company FROM stock_location
                 WHERE id = $to)[0] ?? type::record('company', 'the');
             IF $to_company != $transfer_company {{
                 THROW '{{\"code\":\"stock.other_company\",\"field\":\"to\"}}'
             }};
             IF $state = 'sent' {{
                 LET $going = [$to];
                 {loads}
                 LET $incoming = $lines.map(|$line| type::record('product', $line.product));
                 {SHELF_RULE}
             }};
             -- Transit has no company of its own. The goods keep the shelf's.
             -- The shelf is a record already read; the company is read from
             -- the location table, which this module owns.
             LET $shelf = IF $state = 'sent' THEN $from ELSE $to END;
             LET $move_company = (SELECT VALUE warehouse.company FROM stock_location
                 WHERE id = $shelf)[0] ?? type::record('company', 'the');
             LET $stepped = (UPDATE $transfer SET state = $state,
                 sent_on = IF $state = 'sent' THEN $today ELSE sent_on END,
                 received_on = IF $state = 'received' THEN $today ELSE received_on END
             WHERE state = $from_state{READ_AND} RETURN VALUE id);
             IF array::len($stepped) = 0 {{
                 THROW '{{\"code\":\"stock.transfer_cannot\",\"field\":\"state\",\"params\":{{\"from\":\"'
                     + ((SELECT VALUE state FROM $transfer)[0] ?? '') + '\"}}}}'
             }};
             LET $stock_slot = rand::int(0, 127);
             FOR $line IN $lines {{
                 LET $product = type::record('product', $line.product);
                 LET $lot = IF ($line.lot ?? NONE) = NONE THEN NONE
                            ELSE type::record('stock_lot', $line.lot) END;
                 LET $qty = type::decimal($line.qty);
                 -- What the goods cost when they left, read from the line
                 -- that was costed at the first shelf on the way out. The
                 -- arrival must not be revalued at today's average (spec 079):
                 -- a receipt that happened while they were in transit moved
                 -- that average, and the goods kept their own price.
                 LET $left = IF $into = 'to' THEN
                     (SELECT average, value, at, move FROM stock_move_cost
                      WHERE reference = $code AND reason = 'transit'
                            AND product = $product AND location = $from
                            AND qty = -$qty
                      ORDER BY at, move LIMIT 1)[0]
                 ELSE NONE END;
                 -- Goods that left at nothing, the product having no average,
                 -- arrive at nothing and not at the average it has by now.
                 -- Where it still has none they arrive with no price, as they
                 -- left: said, never counted as free.
                 LET $now = IF $left != NONE AND $left.value = 0dec AND $left.average = NONE THEN
                     (SELECT qty, unvalued FROM type::record('stock_cost',
                         IF record::id($move_company) = 'the' THEN $line.product
                         ELSE $line.product + ':' + record::id($move_company) END))[0]
                 ELSE NONE END;
                 LET $left_at = IF $now != NONE AND $now.qty >= 0dec AND $now.qty <= $now.unvalued
                                THEN NONE ELSE $left.value END;
                 -- Goods that left at a negative average left at a positive
                 -- cost. Where a late sale took the product below zero that is
                 -- the rest of the sale's cost, and it arrives with them: the
                 -- books were told of no transfer. Otherwise they arrive with
                 -- none of their own, at the average of that moment.
                 LET $short_once = IF $left_at > 0dec THEN
                     (SELECT VALUE id FROM stock_move_cost
                      WHERE product = $product AND on_hand_qty < 0dec
                            AND (company ?? type::record('company', 'the')) = $move_company
                      LIMIT 1)[0]
                 ELSE NONE END;
                 LET $carried = IF $left_at = NONE OR ($left_at > 0dec AND $short_once = NONE)
                                THEN NONE ELSE -$left_at END;
                 CREATE stock_move SET product = $product, lot = $lot, location = $out,
                     company = $move_company,
                     qty = -$qty, reason = 'transit', reference = $code,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $line.unit);
                 LET $came = (CREATE stock_move SET product = $product, lot = $lot, location = $in,
                     company = $move_company, guard_slot = $stock_slot,
                     qty = $qty, reason = 'transit', reference = $code,
                     value = $carried, carried = true,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $line.unit)
                     RETURN VALUE record::id(id))[0];
                 IF $into = 'to' {{
                     LET $on_day = $today;
                     LET $books_reference = $code;
                     {settle}
                 }};
             }};",
            settle = crate::actions::tell_what_was_settled("$came"),
        ))
        .bind("id", id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("code", found.code.clone())
        .bind("transit_id", transit)
        .bind("out_of", out_of.to_string())
        .bind("into", into.to_string())
        .bind("state", to_state.to_string())
        .bind("from_state", if to_state == "sent" { "draft" } else { "sent" })
        .bind("today", ctx.today().to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("lines", lines)
        .run()
        .await?;
    transfer(handle, &id).await
}

/// Cancel a draft. A sent transfer is not cancelled: its goods are on their
/// way, and only receiving them ends it.
pub async fn cancel(ctx: &Ctx, id: &str) -> Result<Transfer> {
    let handle = ctx.handle();
    let id = id.trim().to_string();
    let found = transfer(handle, &id).await?;
    if !found.draft {
        return Err(AppError::new("stock.transfer_cannot")
            .with("from", &found.state)
            .on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "UPDATE type::record('stock_transfer', $id) SET state = 'cancelled' WHERE {READ_IN};"
        ))
        .bind("id", id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    transfer(handle, &id).await
}

/// One transfer and its lines, when it is one of this request's companies'.
pub async fn transfer(handle: &Handle, id: &str) -> Result<Transfer> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        code: String,
        from_code: String,
        to_code: String,
        state: String,
        company: String,
        note: Option<String>,
        sent_on: Option<String>,
        received_on: Option<String>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, from_location.code AS from_code,
                    to_location.code AS to_code, state,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    note, sent_on, received_on
                 FROM type::record('stock_transfer', $id) WHERE {READ_IN};
             SELECT position, product.sku AS sku, product.name AS name,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot, qty,
                    product.unit.code AS unit
                 FROM stock_transfer_line
                 WHERE transfer = type::record('stock_transfer', $id) ORDER BY position"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_transfer").on_field("id"))?;
    let lines: Vec<TransferLine> = response.take(1).map_err(AppError::from)?;
    let draft = head.state == "draft";
    Ok(Transfer {
        draft,
        sendable: draft && has_lines(&lines).is_ok(),
        sent: head.state == "sent",
        id: head.id,
        code: head.code,
        from: head.from_code,
        to: head.to_code,
        state: head.state,
        company: head.company,
        note: head.note,
        sent_on: head.sent_on,
        received_on: head.received_on,
        lines,
    })
}

/// A page of this request's companies' transfers, newest first.
pub async fn transfers(handle: &Handle, page: Page) -> Result<Listing<TransferRef>> {
    let filter: &[&str] = if page.searched().is_some() {
        &[READ_IN, "fn::fold_key(code) CONTAINS fn::fold_key($query)"]
    } else {
        &[READ_IN]
    };
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "stock_transfer",
            fields: "record::id(id) AS id, code, from_location.code AS from_code, \
                     to_location.code AS to_code, state",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter,
        },
        &page,
        binds,
        |row: &TransferRef| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.transfers",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of transfers between shelves, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(&ctx, out(&transfers(ctx.handle(), page).await?)?)
                        .await
                })
            },
        },
        ActionDef {
            name: "stock.transfer_document",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One transfer between shelves and its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(&ctx, out(&transfer(ctx.handle(), &at.id).await?)?)
                        .await
                })
            },
        },
        ActionDef {
            name: "stock.new_transfer",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a transfer from one shelf to another, as a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTransfer = xlarge_platform::wire::read(input)?;
                    leading_to(&new_transfer(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.transfer_line",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a draft transfer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTransferLine = xlarge_platform::wire::read(input)?;
                    out(&add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.send_transfer",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send a draft transfer: its goods leave the shelf for in transit",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&send(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.receive_transfer",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Receive a sent transfer: its goods reach the second shelf",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&receive(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.cancel_transfer",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a draft transfer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&cancel(&ctx, &at.id).await?)
                })
            },
        },
    ]
}
