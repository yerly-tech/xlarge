//! The restaurant's floor: tables, the order on each, the kitchen's tickets,
//! a split bill and a tip line (spec 178, A51), the guest orders a QR menu
//! sends to a table (spec 178, A52), and the counter kiosk, which is that
//! menu with no table (spec 178, pos_self_order).

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::counter::{self, THROUGH_SALE, THROUGH_TILL};
use crate::model::{
    Advancing, Floor, GuestDecide, GuestOrder, KioskCode, KitchenTicket, NewFloor, NewSale,
    NewTable, PosTable, Sale, Sending, SettingCourse, Split, Splitting, TableFilter, TicketFilter,
    TicketLine, Tipping,
};

const FLOOR_FIELDS: &str = "record::id(id) AS id, name, active, version";

const TABLE_FIELDS: &str = "record::id(id) AS id, record::id(floor) AS floor, \
     floor.name AS floor_name, record::id(till) AS till, till.name AS till_name, \
     name, seats, '' AS qr_token, active, version";

const TICKET_FIELDS: &str = "record::id(id) AS id, record::id(sale) AS sale, \
     sale.code AS sale_code, \
     IF table = NONE THEN NONE ELSE record::id(table) END AS table, \
     IF table = NONE THEN NONE ELSE table.name END AS table_name, \
     course, lines, '' AS dishes, state, created_at, updated_at, version";

/// The row a guest's order is. The public door prices the lines and asks this
/// to write them: a published door reads (spec 178, A52).
pub(crate) async fn insert_guest_order(
    handle: &Handle,
    id: &str,
    table: &str,
    till: &str,
    lines: Vec<serde_json::Value>,
    note: &str,
) -> Result<()> {
    handle
        .guarded(
            "CREATE type::record('pos_guest_order', $id) SET
                 table = type::record('pos_table', $table),
                 till = type::record('pos_till', $till),
                 lines = array::map($lines, |$l| {{
                     product: $l.product, sku: $l.sku, name: $l.name,
                     qty: type::decimal($l.qty), price: type::decimal($l.price),
                     vat: $l.vat, rate: type::decimal($l.rate),
                     course: $l.course ?? NONE
                 }}),
                 note = IF $note = '' THEN NONE ELSE $note END;",
        )
        .bind("id", id.to_string())
        .bind("table", table.to_string())
        .bind("till", till.to_string())
        .bind("lines", lines)
        .bind("note", note.to_string())
        .run()
        .await?;
    Ok(())
}

/// What a kiosk order keeps besides its lines.
pub(crate) struct KioskStored<'a> {
    pub service: &'a str,
    pub pay: &'a str,
    pub number: &'a str,
    pub link: &'a str,
    pub payment: &'a str,
    pub amount_kurus: i64,
}

/// A kiosk order: the till, no table, the service, how they pay, and the
/// order number. The link is filled when they pay by the pay link.
pub(crate) async fn insert_kiosk_order(
    handle: &Handle,
    id: &str,
    till: &str,
    lines: Vec<serde_json::Value>,
    note: &str,
    stored: KioskStored<'_>,
) -> Result<()> {
    handle
        .guarded(
            "CREATE type::record('pos_guest_order', $id) SET
                 till = type::record('pos_till', $till),
                 lines = array::map($lines, |$l| {{
                     product: $l.product, sku: $l.sku, name: $l.name,
                     qty: type::decimal($l.qty), price: type::decimal($l.price),
                     vat: $l.vat, rate: type::decimal($l.rate),
                     course: $l.course ?? NONE
                 }}),
                 note = IF $note = '' THEN NONE ELSE $note END,
                 service = $service, pay_how = $pay, order_number = $number,
                 link = IF $link = '' THEN NONE ELSE $link END,
                 payment = IF $payment = '' THEN NONE ELSE $payment END,
                 amount_kurus = IF $amount = 0 THEN NONE ELSE $amount END;",
        )
        .bind("id", id.to_string())
        .bind("till", till.to_string())
        .bind("lines", lines)
        .bind("note", note.to_string())
        .bind("service", stored.service.to_string())
        .bind("pay", stored.pay.to_string())
        .bind("number", stored.number.to_string())
        .bind("link", stored.link.to_string())
        .bind("payment", stored.payment.to_string())
        .bind("amount", stored.amount_kurus)
        .run()
        .await?;
    Ok(())
}

/// The next order number for this till. Two guests at once cannot take the
/// same one: the second create meets the unique till and reads the row the
/// first wrote.
pub(crate) async fn next_order_number(handle: &Handle, till: &str) -> Result<String> {
    let taken = bump_order_number(handle, till).await?;
    if let Some(n) = taken {
        return Ok(n.to_string());
    }
    let created = handle
        .guarded(
            "CREATE pos_kiosk_number SET
                 till = type::record('pos_till', $till), last = 1;",
        )
        .bind("till", till.to_string())
        .run()
        .await;
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            let n = bump_order_number(handle, till)
                .await?
                .ok_or_else(|| AppError::new("pos.not_created"))?;
            return Ok(n.to_string());
        }
        return Err(err);
    }
    Ok("1".into())
}

async fn bump_order_number(handle: &Handle, till: &str) -> Result<Option<i64>> {
    let mut response = handle
        .conn()
        .query(
            "UPDATE pos_kiosk_number SET last = last + 1
             WHERE till = type::record('pos_till', $till) RETURN VALUE last",
        )
        .bind(("till", till.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The secret code for a till's kiosk, made once and returned again after that.
pub async fn open_kiosk(handle: &Handle, till_id: &str) -> Result<KioskCode> {
    let till_id = till_id.rsplit(':').next().unwrap_or(till_id);
    let till = counter::till(handle, till_id).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    if let Some(code) = kiosk_code(handle, &till.id).await? {
        return Ok(KioskCode { id: till.id, code });
    }
    let code = ids::new_id();
    let created = handle
        .guarded(
            "CREATE type::record('pos_kiosk_code', $id) SET
                 till = type::record('pos_till', $till), code = $code;",
        )
        .bind("id", ids::new_id())
        .bind("till", till.id.clone())
        .bind("code", code.clone())
        .run()
        .await;
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            let code = kiosk_code(handle, &till.id)
                .await?
                .ok_or_else(|| AppError::new("pos.not_created"))?;
            return Ok(KioskCode { id: till.id, code });
        }
        return Err(err);
    }
    Ok(KioskCode { id: till.id, code })
}

async fn kiosk_code(handle: &Handle, till: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM pos_kiosk_code
             WHERE till = type::record('pos_till', $till) LIMIT 1",
        )
        .bind(("till", till.to_string()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(codes.into_iter().next())
}

fn stale(id: &str) -> AppError {
    AppError::new("pos.stale")
        .with("id", id)
        .on_field("version")
}

fn course_of(value: Option<&str>) -> &'static str {
    match value {
        Some("starter") => "starter",
        Some("dessert") => "dessert",
        Some("drink") => "drink",
        _ => "main",
    }
}

/// A workspace's first floor, so a table can be put on something: the picker
/// a new table's form shows has a row the moment the module is granted.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM pos_floor ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    if !found.is_empty() {
        return Ok(0);
    }
    add_floor(
        handle,
        NewFloor {
            name: "Ground floor".into(),
        },
    )
    .await?;
    Ok(1)
}

// ───────────────────────────── floors and tables ─────────────────────────────

pub async fn floors(handle: &Handle, page: Page) -> Result<Listing<Floor>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "pos_floor",
            fields: FLOOR_FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        page.query_binds(),
        |row: &Floor| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn add_floor(handle: &Handle, input: NewFloor) -> Result<Floor> {
    let id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM pos_floor WHERE name_key = fn::fold_key($name)) > 0 {
                 THROW '{\"code\":\"pos.floor_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('pos_floor', $id) SET name = $name;",
        )
        .bind("id", id.clone())
        .bind("name", input.name.trim().to_string())
        .run()
        .await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FLOOR_FIELDS} FROM type::record('pos_floor', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let row: Option<Floor> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("pos.not_created"))
}

pub async fn tables(handle: &Handle, page: Page, filter: TableFilter) -> Result<Listing<PosTable>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(floor) = filter.floor.filter(|id| !id.trim().is_empty()) {
        conditions.push("floor = type::record('pos_floor', $floor)");
        binds.push((
            "floor",
            serde_json::Value::String(floor.rsplit(':').next().unwrap_or(&floor).to_string()),
        ));
    }
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    conditions.push(counter::THROUGH_TILL);
    company::extend_binds(handle, &mut binds);
    let mut listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "pos_table",
            fields: TABLE_FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &PosTable| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await?;
    fill_menu_codes(handle, &mut listing.rows).await?;
    Ok(listing)
}

pub async fn add_table(handle: &Handle, input: NewTable) -> Result<PosTable> {
    let floor = input.floor.rsplit(':').next().unwrap_or(&input.floor);
    let till = counter::till(handle, &input.till).await?.id;
    if input.name.trim().is_empty() {
        return Err(AppError::new("field.required").on_field("name"));
    }
    let seats = input.seats.unwrap_or(2);
    if seats < 0 {
        return Err(AppError::new("pos.bad_seats").on_field("seats"));
    }
    let id = ids::new_id();
    // A random code, never a table id: the QR carries no way to guess another
    // table and no way to reach the signed-in app with it. It is kept on its
    // own secret table, not on the table an alert rule can read.
    let token = ids::new_id();
    let code_id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM pos_table
                 WHERE floor = type::record('pos_floor', $floor)
                     AND name = $name) > 0 {
                 THROW '{\"code\":\"pos.table_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('pos_table', $id) SET
                 floor = type::record('pos_floor', $floor),
                 till = type::record('pos_till', $till),
                 name = $name, seats = $seats;
             CREATE type::record('pos_menu_code', $code) SET
                 table = type::record('pos_table', $id), code = $qr;",
        )
        .bind("id", id.clone())
        .bind("code", code_id)
        .bind("floor", floor.to_string())
        .bind("till", till)
        .bind("name", input.name.trim().to_string())
        .bind("seats", seats)
        .bind("qr", token)
        .run()
        .await?;
    table(handle, &id).await
}

pub async fn table(handle: &Handle, id: &str) -> Result<PosTable> {
    let id = id.rsplit(':').next().unwrap_or(id).to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TABLE_FIELDS} FROM type::record('pos_table', $id) WHERE {THROUGH_TILL}"
        ))
        .bind(("id", id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<PosTable> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("pos.no_such_table").on_field("table"))?;
    fill_menu_codes(handle, std::slice::from_mut(&mut row)).await?;
    Ok(row)
}

/// The QR code lives on `pos_menu_code`, not on the table. A list reads the
/// codes of the tables it already has, and only where that table's till is
/// this company's. The code table is `PERMISSIONS NONE`, so this read stays
/// on the editor connection; the `WHERE` is the wall.
async fn fill_menu_codes(handle: &Handle, rows: &mut [PosTable]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let tables: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(table) AS table, code FROM pos_menu_code
             WHERE table IN (SELECT VALUE id FROM pos_table
                 WHERE record::id(id) IN $tables AND {THROUGH_TILL})"
        ))
        .bind(("tables", tables))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<MenuCode> = response.take(0).map_err(AppError::from)?;
    let by_table: BTreeMap<String, String> =
        found.into_iter().map(|row| (row.table, row.code)).collect();
    for row in rows {
        if let Some(code) = by_table.get(&row.id) {
            row.qr_token.clone_from(code);
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct MenuCode {
    table: String,
    code: String,
}

/// The open order on a table, or a new draft on it. One open order per table:
/// the second caller at the same moment meets the unique key and is shown the
/// order that won.
pub async fn open_table(ctx: &Ctx, id: &str) -> Result<Sale> {
    let table = table(ctx.handle(), id).await?;
    if !table.active {
        return Err(AppError::new("pos.table_closed").on_field("table"));
    }
    let existing = open_order_of(ctx.handle(), &table.id).await?;
    if let Some(order) = existing {
        return counter::sale(ctx, &order).await;
    }
    let sale = counter::open(
        ctx,
        NewSale {
            till: table.till.clone(),
            partner: None,
        },
    )
    .await?;
    let (open, companies) = company::bound(ctx.handle());
    let linked = ctx
        .handle()
        .guarded(format!(
            "LET $linked = (UPDATE type::record('pos_sale', $id) SET
                 table = type::record('pos_table', $table), version = version + 1
             WHERE state = 'draft' AND version = $version{READ_AND} RETURN VALUE id);
             IF array::len($linked) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};",
        ))
        .bind("id", sale.row.id.clone())
        .bind("table", table.id.clone())
        .bind("version", sale.row.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await;
    if let Err(err) = linked {
        if err.code == "db.duplicate" {
            let order = open_order_of(ctx.handle(), &table.id)
                .await?
                .ok_or_else(|| AppError::conflict("pos.stale"))?;
            return counter::sale(ctx, &order).await;
        }
        // A draft that can no longer be linked is left as it was; nothing was
        // sold on it.
        let _ = counter::remove_sale(ctx, &sale.row.id).await;
        return Err(err);
    }
    counter::sale(ctx, &sale.row.id).await
}

async fn open_order_of(handle: &Handle, table: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM pos_sale
             WHERE table = type::record('pos_table', $table) AND state = 'draft'{READ_AND} ORDER BY id LIMIT 1",
        ))
        .bind(("table", table.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Put a line on a course, counted from one.
pub async fn set_course(ctx: &Ctx, input: SettingCourse) -> Result<Sale> {
    if !["starter", "main", "dessert", "drink"].contains(&input.course.as_str()) {
        return Err(AppError::new("pos.bad_course").on_field("course"));
    }
    let at = usize::try_from(input.position).unwrap_or(0);
    if at == 0 {
        return Err(AppError::not_found("pos.no_such_line").on_field("position"));
    }
    let (open, companies) = company::bound(ctx.handle());
    let reading = ctx.handle().company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "UPDATE type::record('pos_sale', $id) SET
                 sold[$at].course = $course, version = version + 1
             WHERE version = $version AND state = 'draft'
                 AND array::len(sold) >= $position{READ_AND}
             RETURN VALUE record::id(id)",
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("at", at - 1))
        .bind(("position", input.position))
        .bind(("course", input.course))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        return Err(stale(&input.id));
    }
    counter::sale(ctx, &input.id).await
}

/// The tip line, at the places the till's currency has. It is added to what
/// is paid and not to the VAT.
pub async fn tip(ctx: &Ctx, input: Tipping) -> Result<Sale> {
    let (_, places) = counter::currency(ctx).await?;
    let tip = counter::at_places(input.tip, places);
    if tip < Decimal::ZERO {
        return Err(AppError::new("pos.bad_tip").on_field("tip"));
    }
    let (open, companies) = company::bound(ctx.handle());
    let reading = ctx.handle().company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "UPDATE type::record('pos_sale', $id) SET tip = <decimal>$tip, version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id)",
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("tip", tip.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        return Err(stale(&input.id));
    }
    counter::sale(ctx, &input.id).await
}

// ───────────────────────────── the kitchen ─────────────────────────────

/// Send the lines of one course, or of every course not yet sent, to the
/// kitchen. A guest's unconfirmed line waits for staff.
pub async fn send_to_kitchen(ctx: &Ctx, input: Sending) -> Result<Vec<KitchenTicket>> {
    let sale = counter::sale(ctx, &input.id).await?;
    if sale.row.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    let sent = sent_positions(ctx.handle(), &sale.row.id).await?;
    let wanted = input
        .course
        .as_deref()
        .map(|course| course_of(Some(course)));
    let mut by_course: BTreeMap<&'static str, Vec<TicketLine>> = BTreeMap::new();
    for view in &sale.views {
        if sent.contains(&view.position) || !view.line.confirmed {
            continue;
        }
        let course = course_of(view.line.course.as_deref());
        if let Some(wanted) = wanted
            && wanted != course
        {
            continue;
        }
        by_course.entry(course).or_default().push(TicketLine {
            position: i64::try_from(view.position).unwrap_or(0),
            name: view.line.name.clone(),
            qty: view.line.qty,
        });
    }
    let mut tickets = Vec::new();
    for (course, lines) in by_course {
        let id = ids::new_id();
        let rows =
            serde_json::to_value(&lines).map_err(|_| AppError::internal("action.bad_output"))?;
        ctx.handle()
            .guarded(
                "CREATE type::record('pos_kitchen_ticket', $id) SET
                     sale = type::record('pos_sale', $sale),
                     table = IF $table = NONE THEN NONE
                         ELSE type::record('pos_table', $table) END,
                     course = $course,
                     lines = array::map($lines, |$l| {{
                         position: $l.position, name: $l.name,
                         qty: type::decimal($l.qty)
                     }});",
            )
            .bind("id", id.clone())
            .bind("sale", sale.row.id.clone())
            .bind("table", sale.row.table.clone())
            .bind("course", course)
            .bind("lines", rows)
            .run()
            .await?;
        if let Some(ticket) = ticket(ctx.handle(), &id).await? {
            tickets.push(ticket);
        }
    }
    if tickets.is_empty() {
        return Err(AppError::new("pos.nothing_to_send"));
    }
    Ok(tickets)
}

async fn sent_positions(handle: &Handle, sale: &str) -> Result<Vec<usize>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT lines FROM pos_kitchen_ticket
             WHERE sale = type::record('pos_sale', $sale) AND state != 'cancelled'",
        )
        .bind(("sale", sale.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut positions = Vec::new();
    for row in rows {
        if let Some(lines) = row.get("lines").and_then(serde_json::Value::as_array) {
            for line in lines {
                if let Some(at) = line.get("position").and_then(serde_json::Value::as_u64) {
                    positions.push(at as usize);
                }
            }
        }
    }
    Ok(positions)
}

async fn ticket(handle: &Handle, id: &str) -> Result<Option<KitchenTicket>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TICKET_FIELDS} FROM type::record('pos_kitchen_ticket', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn tickets(
    handle: &Handle,
    page: Page,
    filter: TicketFilter,
) -> Result<Listing<KitchenTicket>> {
    let mut conditions: Vec<&'static str> = vec!["state != 'cancelled'"];
    let mut binds = page.query_binds();
    if let Some(state) = filter.state.filter(|state| !state.trim().is_empty()) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::Value::String(state)));
    }
    if let Some(table) = filter.table.filter(|id| !id.trim().is_empty()) {
        conditions.push("table = type::record('pos_table', $table)");
        binds.push((
            "table",
            serde_json::Value::String(table.rsplit(':').next().unwrap_or(&table).to_string()),
        ));
    }
    conditions.push(counter::THROUGH_SALE);
    company::extend_binds(handle, &mut binds);
    let mut listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "pos_kitchen_ticket",
            fields: TICKET_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &KitchenTicket| Cursor::by_id(row.id.clone()),
    )
    .await?;
    for ticket in &mut listing.rows {
        ticket.dishes = ticket
            .lines
            .iter()
            .map(|line| line.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
    }
    Ok(listing)
}

pub async fn advance(ctx: &Ctx, input: Advancing) -> Result<KitchenTicket> {
    let state = input.state.trim().to_lowercase();
    if !["preparing", "ready", "served", "cancelled"].contains(&state.as_str()) {
        return Err(AppError::new("pos.bad_ticket_state").on_field("state"));
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('pos_kitchen_ticket', $id) SET state = $state,
                 version = version + 1
             WHERE version = $version AND state != 'served' AND state != 'cancelled'
               AND {THROUGH_SALE}
             RETURN {TICKET_FIELDS}",
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("state", state))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<KitchenTicket> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale(&input.id))
}

// ───────────────────────────── splitting a bill ─────────────────────────────

/// Move some lines onto a second draft bill. The two bills together are what
/// the one was; the new one is a draft on the same till and session, with no
/// table of its own so the table keeps one open order. The receipt's discount
/// is a percent of every line, so both bills carry it.
///
/// The new draft and the lines leaving the first are one guarded transaction:
/// if the original cannot be rewritten, the second bill is not left behind.
pub async fn split(ctx: &Ctx, input: Splitting) -> Result<Split> {
    split_with(ctx, input, false).await
}

/// The same write as [`split`], then a THROW, so a test can prove the first
/// half rolled back and nothing was written.
pub async fn split_then_fail(ctx: &Ctx, input: Splitting) -> Result<Split> {
    split_with(ctx, input, true).await
}

async fn split_with(ctx: &Ctx, input: Splitting, fail: bool) -> Result<Split> {
    let sale = counter::sale(ctx, &input.id).await?;
    if sale.row.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    let asked = input
        .positions
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut picked: Vec<i64> = input.positions.into_iter().filter(|at| *at >= 1).collect();
    picked.sort_unstable();
    picked.dedup();
    let len = i64::try_from(sale.row.lines.len()).unwrap_or(0);
    // A bill with nothing on it has nothing to move; a second empty draft is
    // the honest answer. Positions on an empty bill are ignored rather than
    // indexed into nothing.
    if sale.row.lines.is_empty() {
        picked.clear();
    } else if picked.is_empty() || picked.iter().any(|at| *at > len) {
        return Err(AppError::new("pos.no_such_line").on_field("positions"));
    }
    let remaining: Vec<i64> = (1..=len).filter(|at| !picked.contains(at)).collect();
    // A bill with nothing on it has nothing to move; a second empty draft is
    // the honest answer. With lines, they are copied by index from the row
    // itself so the decimals stay the row's, then the original is rewritten
    // once. One body: the CREATE is not committed without the UPDATE.
    let new = ids::new_id();
    let (open, companies) = company::bound(ctx.handle());
    ctx.handle()
        .guarded(format!(
            "LET $src = (SELECT * FROM type::record('pos_sale', $id) WHERE {READ_IN})[0];
             IF $src = NONE OR $src.state != 'draft' {{
                 THROW '{{\"code\":\"pos.not_a_draft\"}}'
             }};
             LET $moving = array::map($positions, |$at| $src.sold[$at - 1]);
             LET $kept = array::map($remaining, |$at| $src.sold[$at - 1]);
             CREATE type::record('pos_sale', $new) SET
                 till = $src.till,
                 company = $src.company ?? type::record('company', 'the'),
                 till_session = $src.till_session,
                 cashier = $src.cashier,
                 partner = $src.partner,
                 discount = $src.discount,
                 discount_product = $src.discount_product,
                 discount_product_name = $src.discount_product_name,
                 by = type::record('app_user', $by),
                 sold = $moving;
             IF $fail {{
                 THROW '{{\"code\":\"pos.split_failed\"}}'
             }};
             LET $done = (UPDATE type::record('pos_sale', $id) SET
                 sold = $kept, version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id));
             IF array::len($done) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             RETURN $new;",
        ))
        .bind("id", sale.row.id.clone())
        .bind("new", new.clone())
        .bind("positions", picked)
        .bind("remaining", remaining)
        .bind("version", input.version)
        .bind("by", ctx.principal().user.clone())
        .bind("fail", fail)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    crate::display::show(ctx.handle(), &sale.row.till, Some(&sale.row.id)).await?;
    Ok(Split {
        original: counter::sale(ctx, &sale.row.id).await?,
        split: counter::sale(ctx, &new).await?,
        positions: asked,
    })
}

// ───────────────────────────── guest orders ─────────────────────────────

pub async fn guest_orders(
    handle: &Handle,
    page: Page,
    state: Option<String>,
) -> Result<Listing<GuestOrder>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = state.filter(|state| !state.trim().is_empty()) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::Value::String(state)));
    }
    conditions.push(counter::THROUGH_TILL);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "pos_guest_order",
            fields: crate::published::GUEST_FIELDS,
            order_by: "created_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &GuestOrder| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

/// Accept a guest's order onto its table's open order. Staff confirmation is
/// the act: the lines are written confirmed, and the guest's order says who
/// decided it and when.
pub async fn accept_guest_order(ctx: &Ctx, input: GuestDecide) -> Result<Sale> {
    let order = crate::published::guest_order_row(ctx.handle(), &input.id).await?;
    if order.state != "pending" {
        return Err(AppError::new("pos.guest_order_decided").on_field("state"));
    }
    let sale = if order.table.is_empty() {
        counter::open(
            ctx,
            NewSale {
                till: order.till.clone(),
                partner: None,
            },
        )
        .await?
    } else {
        open_table(ctx, &order.table).await?
    };
    let lines: Vec<_> = order
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "product": line.product, "sku": line.sku, "name": line.name,
                "qty": line.qty.to_string(), "list_price": line.price.to_string(),
                "price": line.price.to_string(), "vat": line.vat,
                "rate": line.rate.to_string(), "course": line.course,
                "guest": true, "confirmed": true,
            })
        })
        .collect();
    let lines =
        serde_json::to_value(&lines).map_err(|_| AppError::internal("action.bad_output"))?;
    let by = ctx.principal().user.clone();
    let (open, companies) = company::bound(ctx.handle());
    let mut write = ctx
        .handle()
        .guarded(format!(
            "LET $taken = (UPDATE type::record('pos_sale', $sale) SET
                 sold = array::concat(sold, array::map($lines, |$l| {{{{
                     product: $l.product, sku: $l.sku, name: $l.name,
                     qty: type::decimal($l.qty),
                     list_price: type::decimal($l.list_price),
                     price: type::decimal($l.price),
                     vat: $l.vat, rate: type::decimal($l.rate),
                     course: $l.course ?? NONE, guest: true, confirmed: true
                 }}}})),
                 service = IF $service = '' THEN NONE ELSE $service END,
                 kiosk_number = IF $number = '' THEN NONE ELSE $number END,
                 version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE id);
             IF array::len($taken) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             LET $decided = (UPDATE type::record('pos_guest_order', $id) SET
                 state = 'accepted', decided_at = time::now(),
                 decided_by = type::record('app_user', $by), version = version + 1
             WHERE version = $order_version AND state = 'pending' RETURN VALUE id);
             IF array::len($decided) = 0 {{
                 THROW '{{\"code\":\"pos.guest_order_decided\",\"field\":\"state\"}}'
             }};",
        ))
        .bind("sale", sale.row.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("version", sale.row.version)
        .bind("lines", lines)
        .bind("id", order.id.clone())
        .bind("order_version", input.version)
        .bind("by", by)
        .bind("service", order.service.clone().unwrap_or_default())
        .bind("number", order.order_number.unwrap_or_default());
    if let (Some(payment), Some(link), Some(amount)) = (
        order.payment.filter(|text| !text.is_empty()),
        order.link.filter(|text| !text.is_empty()),
        order.amount_kurus.filter(|amount| *amount > 0),
    ) {
        write = crate::pay::attach(write, ctx, &payment, &link, amount);
    } else if order.pay_how.as_deref() == Some("link") {
        return Err(AppError::new("pos.pay_none"));
    }
    write.run().await?;
    counter::sale(ctx, &sale.row.id).await
}

pub async fn refuse_guest_order(ctx: &Ctx, input: GuestDecide) -> Result<GuestOrder> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('pos_guest_order', $id) SET state = 'refused',
                 decided_at = time::now(), decided_by = type::record('app_user', $by),
                 version = version + 1
             WHERE version = $version AND state = 'pending' AND {THROUGH_TILL}
             RETURN VALUE record::id(id)",
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("by", ctx.principal().user.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        return Err(stale(&input.id));
    }
    crate::published::guest_order_row(ctx.handle(), &input.id).await
}
