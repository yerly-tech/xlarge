//! Subcontractors and the orders sent to them (spec 117).
//!
//! A subcontractor is a supplier registered once, with an internal place of
//! stock's it holds for each company that sends to it: what is sent there is
//! still the sender's, on hand and worth what it was. An order is so many of a bill's product at a fee a unit. Sending
//! and receiving each move the order first, at the version read, so two at
//! once leave one; then the components move, and a component short puts back
//! what moved and the order where it was. Receiving takes the components out
//! of the subcontractor's place into production at what they cost, makes the
//! goods onto the shelf carrying that cost and the fee, and tells the books
//! the fee in the order's last write (`subcontract.fee`: 153 against 320 for
//! the subcontractor). Received once.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::DEFAULT_COMPANY;
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    At, NewOrder, NewSubcontractor, Order, OrderFilter, OrderRow, SentPart, Subcontractor,
    SubcontractorChange,
};

/// The series an order is numbered from: URT-F-2026-0001.
pub const SERIES: &str = "subcontracting.order";

/// The service a subcontracting fee is bought as (spec 178, C27). One name
/// column, so the row keeps the Turkish name chosen for it. English and
/// German live in the help.
pub const FEE_SKU: &str = "FASON";
// turkish-on-purpose: the fee product keeps this one Turkish name, as said above.
const FEE_NAME: &str = "Fason işçilik";

/// The fee product, created when it is missing.
///
/// `seed::once` does not restore a product somebody deleted. Sending an
/// order writes it again, because an order cannot name it otherwise. A
/// product already using this SKU that is not a service is refused.
pub async fn ensure_fee_product(handle: &Handle) -> Result<String> {
    if let Some(found) = fee_product(handle).await? {
        return Ok(found);
    }
    match xlarge_module_products::published::bring(
        handle,
        xlarge_module_products::published::Brought {
            sku: FEE_SKU.into(),
            name: FEE_NAME.into(),
            barcode: None,
            customs_code: None,
            kind: "service".into(),
            unit: "PCS".into(),
        },
    )
    .await
    {
        Ok(id) => Ok(id),
        Err(err) if err.code == "products.sku_taken" => fee_product(handle).await?.ok_or(err),
        Err(err) => Err(err),
    }
}

async fn fee_product(handle: &Handle) -> Result<Option<String>> {
    let Some(found) = xlarge_module_products::published::by_sku(handle, FEE_SKU).await? else {
        return Ok(None);
    };
    let kind = xlarge_module_products::published::kind_of(handle, &found.id).await?;
    if kind.as_deref() != Some("service") {
        return Err(AppError::new("subcontracting.fee_product_not_a_service").on_field("product"));
    }
    Ok(Some(found.id))
}

/// The purchase order for this order's fee, of the order's own company. The
/// line is the service, at the fee a unit, for the quantity sent.
async fn raise_fee(ctx: &Ctx, was: &OrderRow, company: &str) -> Result<String> {
    ensure_fee_product(ctx.handle()).await?;
    xlarge_module_purchase::published::raise_service(
        ctx,
        &was.partner,
        FEE_SKU,
        was.qty,
        was.fee,
        &was.id,
        company,
    )
    .await
}

const SUB_FIELDS: &str = "record::id(id) AS id, record::id(partner) AS partner, \
     partner.name AS partner_name, specialty, place, note, archived, version, \
     string::concat(IF archived THEN '1' ELSE '0' END, ' ', partner.name) AS list_key";

/// An order's place is the one its components were sent to: the one the
/// subcontractor was registered with, for an order sent before it was kept.
/// Until it is sent that is the first company's, and nothing for another
/// company, whose place is made as it sends.
pub(crate) const FIELDS: &str = "record::id(id) AS id, code, record::id(subcontractor) AS subcontractor, \
     record::id(subcontractor.partner) AS partner, subcontractor.partner.name AS partner_name, \
     place ?? (IF sent_on != NONE \
         OR (company ?? type::record('company', 'the')) = type::record('company', 'the') \
         THEN subcontractor.place ELSE NONE END) AS place, bill, sku, qty, fee, shelf, note, state, parts, materials, \
     worth, posted_fee, lot, sent_on, received_on, purchase_order, created_at, version";

const STALE: &str = "{\"code\":\"subcontracting.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("subcontracting.stale")
        .with("id", id)
        .on_field("version")
}

// ───────────────────────────── subcontractors ─────────────────────────────

/// The subcontractors, archived last, then by the partner's name. A search
/// is in the query, so a match past the first page is still found.
pub async fn subcontractors(handle: &Handle, page: Page) -> Result<Listing<Subcontractor>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(partner.name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(specialty ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    if let Some(at) = page.cursor.as_deref().map(Cursor::decode).transpose()? {
        let Some(sort) = at.sort else {
            return Err(AppError::new("page.bad_cursor").on_field("cursor"));
        };
        if at.id.is_empty() {
            return Err(AppError::new("page.bad_cursor").on_field("cursor"));
        }
        conditions.push(
            "(string::concat(IF archived THEN '1' ELSE '0' END, ' ', partner.name) > $after \
              OR (string::concat(IF archived THEN '1' ELSE '0' END, ' ', partner.name) = $after \
                  AND id > type::record('subcontractor', $after_id)))",
        );
        binds.push(("after", serde_json::Value::String(sort)));
        binds.push(("after_id", serde_json::Value::String(at.id)));
    }
    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let timeout = xlarge_platform::db::read_timeout_clause();
    let _held = handle.list_rows(page.probe()).await?;
    let mut query = handle.conn().query(format!(
        "SELECT {SUB_FIELDS} FROM subcontractor {where_clause} \
         ORDER BY list_key, id LIMIT $limit {timeout}"
    ));
    query = query.bind(("limit", page.probe()));
    for (name, value) in binds {
        query = query.bind((name, value));
    }
    let mut found = query.await.map_err(AppError::from)?;
    let mut rows: Vec<Subcontractor> = found.take(0).map_err(AppError::from)?;
    with_their_places(handle, &mut rows).await?;
    Ok(Listing::from_probe(rows, &page, |row| {
        Cursor::at(row.list_key.clone(), row.id.clone())
    }))
}

/// The active bills a picker offers. Manufacturing publishes the whole list,
/// so the page is cut here, after the search, and the cursor is where it stopped.
pub async fn bills(
    handle: &Handle,
    page: Page,
) -> Result<Listing<xlarge_module_manufacturing::published::BillRef>> {
    let typed = page.searched().map(xlarge_platform::import::fold);
    let rows = xlarge_module_manufacturing::published::active_bills(handle)
        .await?
        .into_iter()
        .filter(|bill| {
            typed.as_ref().is_none_or(|typed| {
                xlarge_platform::import::fold(&bill.name).contains(typed)
                    || xlarge_platform::import::fold(&bill.sku).contains(typed)
            })
        })
        .collect();
    Ok(Listing::of_all(rows, &page))
}

pub async fn subcontractor(handle: &Handle, id: &str) -> Result<Subcontractor> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SUB_FIELDS} FROM type::record('subcontractor', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<Subcontractor> = found.take(0).map_err(AppError::from)?;
    let mut one = one.ok_or_else(|| {
        AppError::not_found("subcontracting.no_such_subcontractor").with("id", id)
    })?;
    with_their_places(handle, std::slice::from_mut(&mut one)).await?;
    Ok(one)
}

/// The place each holds for the company the reader works in. A row keeps the
/// first company's; another company has none until it sends to them.
async fn with_their_places(handle: &Handle, rows: &mut [Subcontractor]) -> Result<()> {
    let Some(company) = handle
        .company_scope()
        .current
        .filter(|company| company != DEFAULT_COMPANY)
    else {
        return Ok(());
    };
    let partners: Vec<String> = rows.iter().map(|row| row.partner.clone()).collect();
    let mut places =
        xlarge_module_stock::published::subcontractor_places(handle, &partners, &company).await?;
    for row in rows {
        row.place = places.remove(&row.partner);
    }
    Ok(())
}

/// A supplier registered as a subcontractor, once, with the place of stock's
/// it holds for the first company. Another company's is made as it sends.
pub async fn register(ctx: &Ctx, input: NewSubcontractor) -> Result<Subcontractor> {
    let handle = ctx.handle();
    let named = input.partner.trim().to_string();
    let partner = match xlarge_module_partners::published::by_code(handle, &named).await? {
        Some(found) => found,
        None => xlarge_module_partners::published::by_id(handle, &named)
            .await?
            .ok_or_else(|| {
                AppError::not_found("subcontracting.no_such_partner")
                    .with("partner", &named)
                    .on_field("partner")
            })?,
    };
    match xlarge_module_partners::published::kind_of(handle, &partner.id)
        .await?
        .as_deref()
    {
        Some("supplier" | "both") => {}
        _ => return Err(AppError::new("subcontracting.not_a_supplier").on_field("partner")),
    }
    let place = xlarge_module_stock::published::subcontractor_place(
        handle,
        &partner.id,
        &partner.name,
        DEFAULT_COMPANY,
    )
    .await?;
    handle
        .guarded(
            "IF record::exists(type::record('subcontractor', $partner)) {
                 THROW '{\"code\":\"subcontracting.registered_already\",\"field\":\"partner\"}'
             };
             CREATE type::record('subcontractor', $partner) SET
                 partner = type::record('partner', $partner), specialty = $specialty ?? NONE,
                 place = $place, note = $note ?? NONE, created_by = type::record('app_user', $me);",
        )
        .bind("partner", &partner.id)
        .bind("specialty", tidy(input.specialty))
        .bind("place", place)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    subcontractor(handle, &partner.id).await
}

/// Specialty, note and whether the subcontractor is in use, written at the
/// version read. A field left out stays as it was. An emptied specialty or
/// note is cleared.
pub async fn revise(ctx: &Ctx, change: SubcontractorChange) -> Result<Subcontractor> {
    let id = change.id.trim().to_string();
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('subcontractor', $id) SET
                 specialty = IF $set_specialty THEN $specialty ?? NONE ELSE specialty END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 archived = $archived ?? archived, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &id)
        .bind("version", change.version)
        .bind("set_specialty", change.specialty.is_some())
        .bind("specialty", change.specialty.and_then(tidy))
        .bind("set_note", change.note.is_some())
        .bind("note", change.note.and_then(tidy))
        .bind("archived", change.archived)
        .run()
        .await?;
    subcontractor(ctx.handle(), &id).await
}

// ──────────────────────────────── orders ────────────────────────────────

/// An order of the reader's companies: its shelf's company is its own.
pub async fn row(handle: &Handle, id: &str) -> Result<OrderRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('subcontract_order', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<OrderRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("subcontracting.no_such_order").with("id", id))
}

/// The company of an order [`row`] has read. What a step on it moves, orders
/// and owes is that company's, whichever the person has open.
async fn company_of(handle: &Handle, id: &str) -> Result<String> {
    let kept = company::reads_record(handle, "subcontract_order", id)
        .await?
        .flatten();
    company::write_company(handle, kept.as_deref())
}

/// The place an order's components stand at: where they were sent, or the one
/// its company sends to, made the first time.
async fn their_place(handle: &Handle, order: &OrderRow, company: &str) -> Result<String> {
    match &order.place {
        Some(place) => Ok(place.clone()),
        None => {
            xlarge_module_stock::published::subcontractor_place(
                handle,
                &order.partner,
                &order.partner_name,
                company,
            )
            .await
        }
    }
}

/// What a bill takes for so many: each component's quantity times the
/// quantity over what one run yields.
async fn components(handle: &Handle, bill: &str, qty: Decimal) -> Result<Vec<SentPart>> {
    let bill = xlarge_module_manufacturing::published::bill(handle, bill)
        .await?
        .ok_or_else(|| AppError::not_found("subcontracting.no_such_bill").on_field("bill"))?;
    Ok(bill
        .parts
        .into_iter()
        .map(|part| SentPart {
            sku: part.sku,
            lot: None,
            qty: (part.qty * qty / bill.yields)
                .round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero),
        })
        .collect())
}

async fn fee_total(ctx: &Ctx, row: &OrderRow) -> Result<Decimal> {
    if let Some(fee) = row.posted_fee {
        return Ok(fee);
    }
    // Before version 4, adding the fee to a repeating average could lose
    // a digit. Four places cover every supported currency.
    if let (Some(worth), Some(materials)) = (row.worth, row.materials) {
        return Ok((worth - materials)
            .round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero)
            .normalize());
    }
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_stock::published::places_of).await?;
    Ok((row.fee * row.qty).round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero))
}

pub async fn order(ctx: &Ctx, id: &str) -> Result<Order> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let components = if row.parts.is_empty() {
        components(handle, &row.bill, row.qty).await?
    } else {
        row.parts.clone()
    };
    let state = row.state.clone();
    Ok(Order {
        fee_total: fee_total(ctx, &row).await?,
        draft: state == "draft",
        sent: state == "sent",
        received: state == "received",
        components,
        row,
    })
}

/// The orders, newest first: by state, searched by number and product.
pub async fn list(ctx: &Ctx, filter: OrderFilter) -> Result<Listing<OrderRow>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(sku) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "subcontract_order",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &OrderRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// The company of the orders from before they kept one, given once: their
/// shelf's, or the first where the shelf is gone.
pub(crate) async fn give_old_orders_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::distinct(
                     (SELECT VALUE shelf FROM subcontract_order WHERE company = NONE))",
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
            "UPDATE subcontract_order SET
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
            prefix: "URT-F-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// A new order, a draft, numbered, to a subcontractor in use. It belongs to
/// the company of the shelf the components leave.
pub async fn create(ctx: &Ctx, input: NewOrder) -> Result<Order> {
    let handle = ctx.handle();
    let sub = subcontractor(handle, &input.subcontractor).await?;
    if sub.archived {
        return Err(AppError::new("subcontracting.archived").on_field("subcontractor"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("subcontracting.qty_positive").on_field("qty"));
    }
    if input.fee < Decimal::ZERO {
        return Err(AppError::new("subcontracting.bad_fee").on_field("fee"));
    }
    let bill = xlarge_module_manufacturing::published::bill(handle, &input.bill)
        .await?
        .ok_or_else(|| AppError::not_found("subcontracting.no_such_bill").on_field("bill"))?;
    if !bill.active {
        return Err(AppError::new("subcontracting.bill_inactive").on_field("bill"));
    }
    let shelf = match tidy(input.shelf) {
        Some(code) => xlarge_module_stock::published::shelf(handle, &code)
            .await?
            .ok_or_else(|| AppError::not_found("subcontracting.no_such_shelf").on_field("shelf"))?,
        None => xlarge_module_stock::published::first_shelf(handle)
            .await?
            .ok_or_else(|| AppError::new("subcontracting.no_shelf").on_field("shelf"))?,
    };
    let company = xlarge_module_stock::published::company_of_shelf(handle, &shelf).await?;
    let company = company::write_company(handle, company.as_deref())?;
    // The order's company opens it with the bill it is made by.
    let bill_of = company::reads_record(handle, "mfg_bill", &bill.id)
        .await?
        .flatten();
    if bill_of.is_some_and(|of| of != company) {
        return Err(AppError::new("subcontracting.bill_of_another_company").on_field("bill"));
    }
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('subcontract_order', $id) SET code = $code,
                 company = type::record('company', $company),
                 subcontractor = type::record('subcontractor', $sub), bill = $bill, sku = $sku,
                 qty = <decimal> $qty, fee = <decimal> $fee, shelf = $shelf, note = $note ?? NONE,
                 created_by = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("company", company)
        .bind("sub", &sub.id)
        .bind("bill", &bill.id)
        .bind("sku", &bill.sku)
        .bind("qty", input.qty.to_string())
        .bind("fee", input.fee.to_string())
        .bind("shelf", shelf)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    drop(_one_at_a_time);
    order(ctx, &id).await
}

/// The order moved from one state to another at the version read, setting
/// what it sets.
async fn mark(
    handle: &Handle,
    id: &str,
    version: i64,
    from: &str,
    to: &str,
    set: &str,
    with: Vec<(String, serde_json::Value)>,
) -> Result<()> {
    let mut query = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('subcontract_order', $id) SET state = $to, {set},
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", id)
        .bind("version", version)
        .bind("from", from)
        .bind("to", to);
    for (name, value) in with {
        query = query.bind(name, value);
    }
    query.run().await.map(|_| ())
}

/// What a send can take of a lot-tracked component.
enum BatchPick {
    /// The product is not kept in batches.
    Open,
    /// The batch that expires first and alone covers the quantity.
    One(String),
    /// Batches exist, and none of them alone covers the quantity.
    Split,
}

/// The batch of a component a send takes: the one that expires first on the
/// shelf with enough of it, where the product is kept by batch. A split is
/// not an error yet: the shelf may also be short, and that raises a resupply
/// before anyone is told no single batch covers it.
async fn a_batch(
    handle: &Handle,
    sku: &str,
    shelf: &str,
    qty: Decimal,
    today: &str,
) -> Result<BatchPick> {
    let batches = xlarge_module_stock::published::batches_on(handle, sku, shelf, today).await?;
    if batches.is_empty() {
        return Ok(BatchPick::Open);
    }
    Ok(batches
        .into_iter()
        .find(|batch| batch.qty >= qty)
        .map(|batch| BatchPick::One(batch.code))
        .unwrap_or(BatchPick::Split))
}

/// The components sent to the subcontractor's place: the order sending first
/// at the version read, then each component, put back if one is short.
pub async fn send(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.state != "draft" {
        return Err(AppError::new("subcontracting.not_now").on_field("state"));
    }
    // What is short is asked of purchase, the parts leave the shelf and the fee
    // is ordered, one after another: asked before the first of them.
    ctx.refuse_read_only("stock", "subcontracting.send")?;
    ctx.refuse_read_only("purchase", "subcontracting.send")?;
    let company = company_of(handle, &was.id).await?;
    let handle = &handle.working_in(&company)?;
    let place = their_place(handle, &was, &company).await?;
    let mut parts = components(handle, &was.bill, was.qty).await?;
    let day = today(ctx);
    let mut split: Option<String> = None;
    for part in &mut parts {
        match a_batch(handle, &part.sku, &was.shelf, part.qty, &day).await? {
            BatchPick::Open => {}
            BatchPick::One(code) => part.lot = Some(code),
            BatchPick::Split if split.is_none() => split = Some(part.sku.clone()),
            BatchPick::Split => {}
        }
    }
    // What the shelf has not got becomes a material request at once, so the
    // store can resupply it; the components still go to the subcontractor's
    // place when it arrives, because that is where this order sends them
    // (spec 178, C27). It names the order and the partner, so it is the order's
    // company's. Nothing moves and the order stays a draft.
    let mut short = Vec::new();
    for part in &parts {
        let unbatched =
            xlarge_module_stock::published::qty_of(handle, &part.sku, &was.shelf, None).await?;
        let batched: Decimal =
            xlarge_module_stock::published::batches_on(handle, &part.sku, &was.shelf, &day)
                .await?
                .iter()
                .map(|batch| batch.qty)
                .sum();
        let missing = part.qty - (unbatched + batched);
        if missing > Decimal::ZERO {
            short.push((part.sku.clone(), missing));
        }
    }
    if !short.is_empty() {
        for (sku, missing) in short {
            xlarge_module_purchase::published::raise_request(
                ctx,
                &sku,
                missing,
                Some(format!(
                    "{} · {} · for {} at {}",
                    was.code, sku, was.partner_name, place
                )),
                Some(&company),
            )
            .await?;
        }
        return Err(AppError::new("subcontracting.resupply_raised")
            .with("order", &was.code)
            .on_field("state"));
    }
    // Together the batches cover it, and none of them alone does. Sending
    // would have to split a component, which this path does not.
    if let Some(sku) = split {
        return Err(AppError::new("subcontracting.one_batch_short")
            .with("sku", sku)
            .on_field("state"));
    }
    mark(
        handle,
        &was.id,
        at.version,
        "draft",
        "sending",
        "note = note",
        Vec::new(),
    )
    .await?;
    let by = ctx.actor().to_string();
    let mut moved: Vec<&SentPart> = Vec::new();
    let mut refused = None;
    for part in &parts {
        let sent = xlarge_module_stock::published::send_to(
            handle,
            &by,
            xlarge_module_stock::published::Selling {
                sku: part.sku.clone(),
                lot: part.lot.clone(),
                shelf: was.shelf.clone(),
                qty: part.qty,
                reference: was.code.clone(),
            },
            &place,
            &day,
        )
        .await;
        match sent {
            Ok(()) => moved.push(part),
            Err(err) => {
                refused = Some(err);
                break;
            }
        }
    }
    if let Some(err) = refused {
        for part in moved {
            xlarge_module_stock::published::send_to(
                handle,
                &by,
                xlarge_module_stock::published::Selling {
                    sku: part.sku.clone(),
                    lot: part.lot.clone(),
                    shelf: place.clone(),
                    qty: part.qty,
                    reference: was.code.clone(),
                },
                &was.shelf,
                &day,
            )
            .await?;
        }
        mark(
            handle,
            &was.id,
            at.version + 1,
            "sending",
            "draft",
            "note = note",
            Vec::new(),
        )
        .await?;
        return Err(err);
    }
    // After the components have moved. A short send never writes a purchase
    // order. A fee that cannot be raised puts the components back and the
    // order to draft, the same way a short component does.
    let purchase_order = match raise_fee(ctx, &was, &company).await {
        Ok(id) => id,
        Err(err) => {
            for part in &parts {
                xlarge_module_stock::published::send_to(
                    handle,
                    &by,
                    xlarge_module_stock::published::Selling {
                        sku: part.sku.clone(),
                        lot: part.lot.clone(),
                        shelf: place.clone(),
                        qty: part.qty,
                        reference: was.code.clone(),
                    },
                    &was.shelf,
                    &day,
                )
                .await?;
            }
            mark(
                handle,
                &was.id,
                at.version + 1,
                "sending",
                "draft",
                "note = note",
                Vec::new(),
            )
            .await?;
            return Err(err);
        }
    };
    // Each part's values bound by its place in the list: what the body holds
    // of them is this code's own names.
    let listed: Vec<String> = (0..parts.len())
        .map(|n| format!("{{ sku: $sku{n}, lot: $lot{n} ?? NONE, qty: <decimal> $qty{n} }}"))
        .collect();
    let mut with = vec![
        ("day".to_string(), serde_json::json!(day)),
        ("place".to_string(), serde_json::json!(place)),
        (
            "purchase_order".to_string(),
            serde_json::json!(purchase_order),
        ),
    ];
    for (n, part) in parts.iter().enumerate() {
        with.push((format!("sku{n}"), serde_json::json!(part.sku)));
        with.push((format!("lot{n}"), serde_json::json!(part.lot)));
        with.push((format!("qty{n}"), serde_json::json!(part.qty.to_string())));
    }
    mark(
        handle,
        &was.id,
        at.version + 1,
        "sending",
        "sent",
        &format!(
            "parts = [{}], place = $place, sent_on = $day,
             purchase_order = $purchase_order ?? NONE",
            listed.join(", ")
        ),
        with,
    )
    .await?;
    order(ctx, &was.id).await
}

/// The goods received back: the order receiving first at the version read,
/// the components out of the subcontractor's place at what they cost, the
/// goods onto the shelf carrying that and the fee, and the fee told to the
/// books in the order's last write. Received once.
pub async fn receive(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.state != "sent" {
        return Err(AppError::new("subcontracting.not_now").on_field("state"));
    }
    ctx.refuse_read_only("stock", "subcontracting.receive")?;
    let company = company_of(handle, &was.id).await?;
    let handle = &handle.working_in(&company)?;
    let place = their_place(handle, &was, &company).await?;
    let fee = fee_total(ctx, &was).await?;
    mark(
        handle,
        &was.id,
        at.version,
        "sent",
        "receiving",
        "note = note",
        Vec::new(),
    )
    .await?;
    let by = ctx.actor().to_string();
    let day = today(ctx);
    let mut taken: Vec<(&SentPart, Decimal)> = Vec::new();
    let mut refused = None;
    for part in &was.parts {
        let used = xlarge_module_stock::published::consume(
            handle,
            &by,
            xlarge_module_stock::published::Selling {
                sku: part.sku.clone(),
                lot: part.lot.clone(),
                shelf: place.clone(),
                qty: part.qty,
                reference: was.code.clone(),
            },
            &day,
        )
        .await;
        match used {
            Ok(cost) => taken.push((part, cost)),
            Err(err) => {
                refused = Some(err);
                break;
            }
        }
    }
    let materials: Decimal = taken.iter().map(|(_, cost)| *cost).sum();
    let mut lot = None;
    if refused.is_none() {
        let goods = |lot: Option<String>| xlarge_module_stock::published::Producing {
            sku: was.sku.clone(),
            lot,
            produced_on: Some(day.clone()),
            expires_on: None,
            shelf: was.shelf.clone(),
            qty: was.qty,
            value: materials + fee,
            reference: was.code.clone(),
        };
        let mut made =
            xlarge_module_stock::published::produce(handle, &by, goods(None), &day).await;
        if made
            .as_ref()
            .is_err_and(|err| err.code == "stock.lot_required")
        {
            lot = Some(was.code.clone());
            made = xlarge_module_stock::published::produce(handle, &by, goods(lot.clone()), &day)
                .await;
        }
        if let Err(err) = made {
            refused = Some(err);
        }
    }
    if let Some(err) = refused {
        for (part, cost) in taken {
            xlarge_module_stock::published::put_back_from_production(
                handle,
                &by,
                xlarge_module_stock::published::Selling {
                    sku: part.sku.clone(),
                    lot: part.lot.clone(),
                    shelf: place.clone(),
                    qty: part.qty,
                    reference: was.code.clone(),
                },
                cost,
                &day,
            )
            .await?;
        }
        mark(
            handle,
            &was.id,
            at.version + 1,
            "receiving",
            "sent",
            "note = note",
            Vec::new(),
        )
        .await?;
        return Err(err);
    }
    let entry = books::statement();
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('subcontract_order', $id) SET state = 'received',
                 materials = <decimal> $materials, worth = <decimal> $worth, lot = $lot ?? NONE,
                 posted_fee = <decimal> $fee, received_on = $books_day, version = version + 1
                 WHERE version = $version AND state = 'receiving' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             LET $books_amount = <decimal> $fee;
             IF $books_amount > 0dec {{ {entry}; }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version + 1)
        .bind("materials", materials.to_string())
        .bind("worth", (materials + fee).to_string())
        .bind("lot", lot)
        .bind("fee", fee.to_string())
        .bind("books_document", format!("subcontract_order:{}", was.id))
        .bind("books_company", company)
        .bind("books_kind", books::kind::SUBCONTRACT_FEE)
        .bind("books_day", &day)
        .bind("books_reference", &was.code)
        .bind("books_partner", Some(was.partner.clone()))
        .run()
        .await?;
    order(ctx, &was.id).await
}

/// A draft cancelled: nothing has moved.
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.state != "draft" {
        return Err(AppError::new("subcontracting.not_now").on_field("state"));
    }
    mark(
        handle,
        &was.id,
        at.version,
        "draft",
        "cancelled",
        "note = note",
        Vec::new(),
    )
    .await?;
    order(ctx, &was.id).await
}
