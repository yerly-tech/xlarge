//! What another module, or a guest with no account, may ask of pos without
//! reading its tables (contract rule 10): what a sale comes to for a loyalty
//! code (spec 178, A54), the QR menu a table opens (spec 178, A52), and the
//! counter kiosk, which is that menu with no table (spec 178, pos_self_order).

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::counter::{self, THROUGH_TILL};
use crate::model::{
    GuestLine, GuestLineRow, GuestOrder, GuestOrderInput, KioskAsk, KioskMenu, KioskTicket, Line,
    Menu, MenuItem, PosTable,
};

/// How long a kiosk screen waits with nobody touching it before it returns
/// to the idle page (spec 178, pos_self_order).
pub const KIOSK_IDLE_SECONDS: u64 = 90;

/// What a till sale comes to, for a loyalty code presented on it.
pub async fn document_gross(ctx: &Ctx, id: &str) -> Result<Option<Decimal>> {
    match counter::sale(ctx, id).await {
        Ok(sale) => Ok(Some(sale.gross)),
        Err(err) if err.code == "pos.no_such_sale" => Ok(None),
        Err(err) => Err(err),
    }
}

/// When an offline sale earned its points, including a fallback date.
pub async fn offline_moment(ctx: &Ctx, id: &str) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    let sale = counter::sale(ctx, id).await?;
    Ok(sale.row.booked_at.and(sale.row.completed_at))
}

/// The till's own currency places: a sale is always in the workspace's own
/// currency, so a loyalty amount is converted at these places (spec 200).
pub async fn document_places(ctx: &Ctx, _id: &str) -> Result<u32> {
    Ok(counter::currency(ctx).await?.1)
}

/// The company whose loyalty balance may be used on this sale (spec 199).
pub async fn document_company(ctx: &Ctx, id: &str) -> Result<Option<String>> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM type::record('pos_sale', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

const TABLE_BY_ID: &str = "record::id(id) AS id, record::id(floor) AS floor, \
     floor.name AS floor_name, record::id(till) AS till, till.name AS till_name, \
     name, seats, '' AS qr_token, active, version";

/// The table a QR code names, where it is still in use. The code is read from
/// the secret table, never from the table row an alert rule can see.
pub async fn table_by_token(handle: &Handle, token: &str) -> Result<Option<PosTable>> {
    let token = token.trim().to_string();
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(table) FROM pos_menu_code WHERE code = $code LIMIT 1")
        .bind(("code", token.clone()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(id) = ids.into_iter().next() else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TABLE_BY_ID} FROM type::record('pos_table', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let row: Option<PosTable> = response.take(0).map_err(AppError::from)?;
    Ok(row.filter(|table| table.active).map(|mut table| {
        table.qr_token = token;
        table
    }))
}

/// The write that adds a loyalty discount to a draft sale, for loyalty to run
/// in the same transaction that spends the code (spec 178, A54). `$document`
/// is the sale id and `$amount` the minor currency units.
pub fn loyalty_discount_statement() -> &'static str {
    crate::counter::loyalty_discount_statement()
}

/// The public menu a table's QR opens: every product with a price, at the
/// price sales keeps for it.
pub async fn menu(handle: &Handle, token: &str) -> Result<Option<Menu>> {
    let Some(table) = table_by_token(handle, token).await? else {
        return Ok(None);
    };
    Ok(Some(Menu {
        table: table.id,
        table_name: table.name,
        items: catalogue(handle).await?,
    }))
}

/// The till a kiosk code names, where the till is still in use. The code is
/// read from the secret table, never from the till row.
pub async fn till_by_kiosk(handle: &Handle, token: &str) -> Result<Option<(String, String)>> {
    let token = token.trim().to_string();
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(till) FROM pos_kiosk_code WHERE code = $code LIMIT 1")
        .bind(("code", token))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(id) = ids.into_iter().next() else {
        return Ok(None);
    };
    let till = counter::till(handle, &id).await?;
    if !till.active {
        return Ok(None);
    }
    Ok(Some((till.id, till.name)))
}

/// The public menu a counter kiosk shows. The same products as a table's QR,
/// and no table.
pub async fn kiosk_menu(handle: &Handle, token: &str) -> Result<Option<KioskMenu>> {
    let Some((till, till_name)) = till_by_kiosk(handle, token).await? else {
        return Ok(None);
    };
    Ok(Some(KioskMenu {
        till,
        till_name,
        items: catalogue(handle).await?,
    }))
}

async fn catalogue(handle: &Handle) -> Result<Vec<MenuItem>> {
    let products = xlarge_module_products::published::catalogue(handle).await?;
    let mut items = Vec::new();
    for product in products {
        let (price, vat) = xlarge_module_sales::published::list_price(handle, &product.id).await?;
        if let (Some(price), Some(vat)) = (price, vat) {
            items.push(MenuItem {
                sku: product.sku,
                name: product.name,
                price,
                vat,
            });
        }
    }
    Ok(items)
}

pub(crate) const GUEST_FIELDS: &str = "record::id(id) AS id, \
     IF table = NONE THEN '' ELSE record::id(table) END AS table, \
     IF table = NONE THEN '' ELSE table.name END AS table_name, \
     IF table = NONE THEN \
         (IF order_number = NONE OR order_number = '' THEN record::id(id) ELSE order_number END) \
     ELSE table.name END AS title, \
     record::id(till) AS till, lines, note, state, created_at, version, \
     order_number, service, pay_how, link, payment, amount_kurus, \
     IF state = 'pending' THEN true ELSE false END AS pending";

/// A guest's order from the QR menu. It lands on the table, waiting for staff
/// to confirm it; no account is made and no price is read from the request.
pub async fn guest_order(
    handle: &Handle,
    token: &str,
    input: GuestOrderInput,
) -> Result<GuestOrder> {
    let Some(table) = table_by_token(handle, token).await? else {
        return Err(AppError::not_found("pos.no_such_table").on_field("table"));
    };
    if input.lines.is_empty() {
        return Err(AppError::new("pos.no_lines").on_field("lines"));
    }
    let lines = priced_lines(handle, &input.lines).await?;
    let id = ids::new_id();
    let note = trimmed_note(input.note);
    crate::restaurant::insert_guest_order(
        handle,
        &id,
        &table.id,
        &table.till,
        lines.iter().map(line_json).collect(),
        &note,
    )
    .await?;
    guest_order_row(handle, &id).await
}

/// A guest's order from the counter kiosk. No table: they choose eat-in or
/// take-away, pay by the pay link or at the counter, and get an order number.
/// The order waits for staff the way a QR-menu order does.
pub async fn kiosk_order(ctx: &Ctx, token: &str, input: KioskAsk) -> Result<KioskTicket> {
    let Some((till, _)) = till_by_kiosk(ctx.handle(), token).await? else {
        return Err(AppError::not_found("pos.no_such_kiosk").on_field("kiosk"));
    };
    let service = input.service.trim();
    if service != "eat_in" && service != "take_away" {
        return Err(AppError::new("pos.bad_service").on_field("service"));
    }
    let pay = input.pay.trim();
    if pay != "link" && pay != "counter" {
        return Err(AppError::new("pos.bad_kiosk_pay").on_field("pay"));
    }
    if input.lines.is_empty() {
        return Err(AppError::new("pos.no_lines").on_field("lines"));
    }
    let lines = priced_lines(ctx.handle(), &input.lines).await?;
    let id = ids::new_id();
    let (payment, link, amount) = if pay == "link" {
        let (_, places) = counter::currency(ctx).await?;
        let sold: Vec<Line> = lines.iter().map(as_sold).collect();
        let (_, net, vat) = counter::totals_of(&sold, Decimal::ZERO, places);
        let amount = crate::pay::minor_units(net + vat, places)?;
        let opened = crate::pay::open_amount(ctx, &till, &id, amount).await?;
        (opened.payment, opened.link, amount)
    } else {
        (String::new(), String::new(), 0)
    };
    let number = crate::restaurant::next_order_number(ctx.handle(), &till).await?;
    let note = trimmed_note(input.note);
    crate::restaurant::insert_kiosk_order(
        ctx.handle(),
        &id,
        &till,
        lines.iter().map(line_json).collect(),
        &note,
        crate::restaurant::KioskStored {
            service,
            pay,
            number: &number,
            link: &link,
            payment: &payment,
            amount_kurus: amount,
        },
    )
    .await?;
    let order = guest_order_row(ctx.handle(), &id).await?;
    let qr = if link.is_empty() {
        String::new()
    } else {
        xlarge_platform::report::qr_svg(&link)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|svg| {
                // The drawer writes an XML declaration before the picture.
                // Keep the picture only, so the page can place it as markup.
                let at = svg.find("<svg")?;
                let picture = svg[at..].to_string();
                if picture.contains("<script") {
                    None
                } else {
                    Some(picture)
                }
            })
            .unwrap_or_default()
    };
    Ok(KioskTicket { order, qr })
}

fn trimmed_note(note: Option<String>) -> String {
    note.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_default()
}

fn as_sold(line: &GuestLineRow) -> Line {
    Line {
        product: line.product.clone(),
        sku: line.sku.clone(),
        name: line.name.clone(),
        qty: line.qty,
        list_price: line.price,
        price: line.price,
        vat: line.vat.clone(),
        rate: line.rate,
        discount: None,
        course: line.course.clone(),
        guest: true,
        confirmed: true,
        variant: None,
    }
}

fn line_json(line: &GuestLineRow) -> serde_json::Value {
    serde_json::json!({
        "product": line.product, "sku": line.sku, "name": line.name,
        "qty": line.qty.to_string(), "price": line.price.to_string(),
        "vat": line.vat, "rate": line.rate.to_string(),
        "course": line.course,
    })
}

/// The list price and VAT of each line, taken from the catalogue. The request's
/// own price is never kept.
async fn priced_lines(handle: &Handle, asked: &[GuestLine]) -> Result<Vec<GuestLineRow>> {
    let mut lines = Vec::new();
    for asked in asked {
        if asked.qty <= Decimal::ZERO {
            return Err(AppError::new("pos.bad_quantity").on_field("qty"));
        }
        let found =
            xlarge_module_products::published::by_sku_or_barcode(handle, &asked.sku).await?;
        let product = match found.as_slice() {
            [one] => one.clone(),
            [] => return Err(AppError::not_found("pos.no_such_product").on_field("product")),
            _ => return Err(AppError::new("pos.which_product").on_field("product")),
        };
        let (listed, vat) = xlarge_module_sales::published::list_price(handle, &product.id).await?;
        let price = listed.ok_or_else(|| {
            AppError::new("pos.no_price")
                .with("sku", product.sku.clone())
                .on_field("product")
        })?;
        let vat = vat.ok_or_else(|| {
            AppError::new("pos.no_vat")
                .with("sku", product.sku.clone())
                .on_field("product")
        })?;
        let rate = xlarge_module_tax::published::by_code(handle, &vat)
            .await?
            .ok_or_else(|| {
                AppError::new("pos.no_vat")
                    .with("sku", product.sku.clone())
                    .on_field("product")
            })?;
        lines.push(GuestLineRow {
            product: product.id,
            sku: product.sku,
            name: product.name,
            qty: asked.qty,
            price,
            vat: rate.code,
            rate: rate.rate,
            course: asked.course.clone(),
        });
    }
    Ok(lines)
}

pub async fn guest_order_row(handle: &Handle, id: &str) -> Result<GuestOrder> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {GUEST_FIELDS} FROM type::record('pos_guest_order', $id)
             WHERE {THROUGH_TILL}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<GuestOrder> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("pos.no_such_guest_order").on_field("guest_order"))
}

/// The lines a guest's order holds, as they will be sold.
pub fn guest_lines(order: &GuestOrder) -> Vec<GuestLineRow> {
    order.lines.clone()
}
