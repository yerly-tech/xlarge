//! Stocktakes (spec 017).
//!
//! A stocktake is opened for a shelf and the places inside it, and lists what
//! the books held there at that moment (docs/invariants.md 213). People count
//! line by line, and a line the books did not have can be added (212). Each
//! counted line keeps the moment it was counted and what the books held for
//! its place, product and batch then, written in the same transaction: the
//! difference is the count against that, so a receipt or an issue on the
//! shelf after the line was counted changes nothing (the company's
//! correction, 2026-10-02). Closing raises one stocktake difference for each
//! line that differs (257, 258), through the same request a single difference
//! goes through, and a second person decides each.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::approval;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, series};

use crate::actions::{
    Difference, difference, location_by_code, lot_by_code, own_by_code, product_named,
    return_variant,
};
use crate::model::Moving;
use crate::transfers::shelf_company;

/// The stocktake series: SAY-2026-0001, counted again each year.
pub const SERIES: &str = "stock.count";

/// A stocktake, as a row of the list.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CountRef {
    pub id: String,
    pub code: String,
    pub place: String,
    pub state: String,
    pub opened_on: String,
}

/// One stocktake and its lines.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    pub id: String,
    pub code: String,
    pub place: String,
    pub state: String,
    /// The company of the shelf it counts, whose people read and count it.
    pub company: String,
    pub opened_on: String,
    pub closed_on: Option<String>,
    pub approval_day: bool,
    /// Still being counted: lines can be counted and added, and it can be
    /// closed or cancelled.
    pub open: bool,
    pub lines: Vec<CountLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CountLine {
    pub id: String,
    pub position: i64,
    pub sku: String,
    pub name: String,
    /// The variant this line counts, by id, when it is a size; none is the
    /// product's own default. Each variant on a shelf is a line of its own.
    pub variant: Option<String>,
    /// That variant's code, for whoever reads the line.
    pub variant_code: Option<String>,
    pub lot: Option<String>,
    pub place: String,
    /// What the books held when the line was written.
    pub expected: Decimal,
    pub counted: Option<Decimal>,
    /// What the books held when it was counted.
    pub book: Option<Decimal>,
    /// `counted - book`, once counted.
    pub difference: Option<Decimal>,
    pub unit: Option<String>,
    /// The stocktake difference this line raised when the count was closed.
    pub request: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Opening {
    /// The shelf's code.
    pub place: String,
}

/// One line counted: found by its product, batch and place, or added.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Counting {
    pub id: String,
    pub sku: String,
    /// The variant counted, by id. None, or the product's own default, is
    /// the default's shelf; a size is its own line.
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub lot: Option<String>,
    pub place: String,
    pub counted: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that leads the client to the stocktake's own screen next.
fn leading_to(count: &Count) -> Result<serde_json::Value> {
    let mut answer = out(count)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:stock.count",
        "about": { "id": count.id },
    });
    Ok(answer)
}

/// The series, made the first time a stocktake is opened.
async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "SAY-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// Used by both the opening snapshot and the picker. Include the root
/// and all nine parent links checked by stock_count_line_belongs.
pub(crate) const ON_SHELF: &str = "type::record('stock_location',$place) IN [
    id, parent, parent.parent, parent.parent.parent,
    parent.parent.parent.parent, parent.parent.parent.parent.parent,
    parent.parent.parent.parent.parent.parent,
    parent.parent.parent.parent.parent.parent.parent,
    parent.parent.parent.parent.parent.parent.parent.parent,
    parent.parent.parent.parent.parent.parent.parent.parent.parent]";

pub(crate) async fn root_shelf(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let place: Option<String> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(location) FROM type::record('stock_count',$id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    place.ok_or_else(|| AppError::not_found("stock.no_such_count").on_field("id"))
}

/// What the books hold on a shelf and every place inside it, ordered by place,
/// product, variant and batch. A size is a row of its own, beside the
/// product's own default.
async fn on_the_shelf(handle: &Handle, place: &str) -> Result<Vec<serde_json::Value>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        product: String,
        sku: String,
        variant: Option<String>,
        variant_code: Option<String>,
        lot: Option<String>,
        lot_code: Option<String>,
        location: String,
        place: String,
        qty: Decimal,
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(product) AS product, product.sku AS sku,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    IF variant = NONE THEN NONE ELSE variant.code END AS variant_code,
                    IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot_code,
                    record::id(location) AS location, location.code AS place, qty
                 FROM stock_on_hand
                 WHERE qty != 0dec AND location.kind = 'internal'
                   AND location IN (SELECT VALUE id FROM stock_location WHERE {ON_SHELF})"
        ))
        .bind(("place", place.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    rows.sort_by(|a, b| {
        (&a.place, &a.sku, &a.variant_code, &a.lot_code).cmp(&(
            &b.place,
            &b.sku,
            &b.variant_code,
            &b.lot_code,
        ))
    });
    Ok(rows
        .into_iter()
        .enumerate()
        .map(|(at, row)| {
            serde_json::json!({
                "position": at + 1, "product": row.product, "variant": row.variant,
                "lot": row.lot,
                "location": row.location, "qty": row.qty.to_string(),
            })
        })
        .collect())
}

/// Open a stocktake for a shelf: its lines are what the books hold there and
/// inside it now. It belongs to the company of the shelf, which must be one
/// of the person's.
pub async fn open_count(ctx: &Ctx, input: Opening) -> Result<Count> {
    let handle = ctx.handle();
    let place = own_by_code(handle, &input.place, "place").await?;
    let shelf_company = shelf_company(handle, &place, "place").await?;
    let company = company::write_company(handle, Some(&shelf_company))?;
    let lines = on_the_shelf(handle, &place).await?;
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('stock_count', $id) SET
                 code = $code, location = type::record('stock_location', $place),
                 state = 'open', opened_on = $today, company = type::record('company', $company),
                 by = type::record('app_user', $by);
             FOR $line IN $lines {{
                 CREATE stock_count_line SET
                     count = type::record('stock_count', $id), position = $line.position,
                     product = type::record('product', $line.product),
                     variant = IF ($line.variant ?? NONE) = NONE THEN NONE
                               ELSE type::record('product_variant', $line.variant) END,
                     lot = IF ($line.lot ?? NONE) = NONE THEN NONE
                           ELSE type::record('stock_lot', $line.lot) END,
                     location = type::record('stock_location', $line.location),
                     expected = type::decimal($line.qty);
             }};"
        ))
        .bind("id", id.clone())
        .bind("place", place)
        .bind("company", company)
        .bind("today", ctx.today().to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("lines", lines)
        .run()
        .await?;
    count(handle, &id).await
}

/// Count one line. The books for its place, product, variant and batch are read in the
/// same transaction and kept beside the count; a line the stocktake does not
/// have is added, expecting what the books hold. Answers the line.
pub async fn count_line(ctx: &Ctx, input: Counting) -> Result<CountLine> {
    let handle = ctx.handle();
    if input.counted < Decimal::ZERO {
        return Err(AppError::new("stock.count_below_zero").on_field("counted"));
    }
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
    // Stored as a receipt stores it: the default is no variant. A size
    // archived since still has goods on the shelf, so it stays countable.
    let variant = return_variant(handle, &product, input.variant.as_deref()).await?;
    let place = location_by_code(handle, &input.place, "place").await?;
    let id = input.id.trim().to_string();
    // Named and not there is a not-found, not a refusal of the line.
    count(handle, &id).await?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $count = (SELECT VALUE id FROM type::record('stock_count', $id)
                           WHERE {READ_IN})[0];
             IF $count = NONE {{
                 THROW '{{\"code\":\"stock.no_such_count\",\"field\":\"id\"}}'
             }};
             -- A first difference can escape the closing scan unless both
             -- transactions write the same row and one retries (ADR 0014).
             UPDATE type::record('stock_count', $id) SET version = (version ?? 1) + 1;
             LET $product = type::record('product', $product_id);
             LET $lot = IF ($lot_id ?? NONE) = NONE THEN NONE
                        ELSE type::record('stock_lot', $lot_id) END;
             LET $variant = IF ($variant_id ?? NONE) = NONE THEN NONE
                            ELSE type::record('product_variant', $variant_id) END;
             LET $at = type::record('stock_location', $place);
             LET $book = (SELECT VALUE qty FROM stock_on_hand
                          WHERE product = $product AND variant = $variant
                            AND lot = $lot AND location = $at)[0] ?? 0dec;
             LET $line = (SELECT VALUE id FROM stock_count_line
                          WHERE count = $count AND product = $product AND variant = $variant
                            AND lot = $lot AND location = $at)[0];
             IF $line = NONE {{
                 LET $next = array::len(SELECT VALUE id FROM stock_count_line
                                        WHERE count = $count) + 1;
                 CREATE stock_count_line SET count = $count, position = $next,
                     product = $product, variant = $variant, lot = $lot, location = $at,
                     expected = $book,
                     counted = type::decimal($counted), counted_at = time::now(),
                     book = $book;
             }} ELSE {{
                 UPDATE stock_count_line SET counted = type::decimal($counted),
                     counted_at = time::now(), book = $book WHERE id = $line;
             }};"
        ))
        .bind("id", id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("product_id", product)
        .bind("variant_id", variant.clone())
        .bind("lot_id", lot)
        .bind("place", place)
        .bind("counted", input.counted.to_string())
        .run()
        .await?;
    let place = location_code(handle, &input.place).await?;
    count(handle, &id)
        .await?
        .lines
        .into_iter()
        .find(|line| {
            line.sku.eq_ignore_ascii_case(input.sku.trim())
                && line.place == place
                && line.variant == variant
                && line.lot.as_deref().map(str::to_lowercase)
                    == input
                        .lot
                        .as_deref()
                        .map(str::trim)
                        .filter(|lot| !lot.is_empty())
                        .map(str::to_lowercase)
        })
        .ok_or_else(|| AppError::internal("stock.count_line_not_written"))
}

/// A place's code as it is kept, whatever case it was typed in.
async fn location_code(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code_key = fn::fold_key($code) LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(codes.into_iter().next().unwrap_or_default())
}

/// Close a stocktake: one stocktake difference for each counted line that
/// differs from what the books held when it was counted, from the counting
/// place onto the shelf for a surplus and the other way for a shortfall. A
/// line that agrees, or was never counted, raises nothing.
///
/// The close, the requests and the lines that name them are one transaction:
/// of two people closing at once, or one closing and one cancelling, the
/// second is told the stocktake is closed and has asked for nothing. A line
/// counted again since the sheet was read here is `stock.stale`, because what
/// would be asked for is no longer what the line says. A line that already
/// names a request, from a close that stopped half way before this was one
/// transaction, is not asked for again.
pub async fn close_count(ctx: &Ctx, id: &str) -> Result<Count> {
    let handle = ctx.handle();
    let found = count(handle, id).await?;
    if !found.open {
        return Err(AppError::new("stock.count_is_closed"));
    }
    let counting_place = counting_place(handle).await?;
    let mut differing: Vec<(&CountLine, Difference)> = Vec::new();
    for line in &found.lines {
        let (Some(off), None) = (line.difference, &line.request) else {
            continue;
        };
        if off.is_zero() {
            continue;
        }
        let (from, to) = if off > Decimal::ZERO {
            (counting_place.clone(), line.place.clone())
        } else {
            (line.place.clone(), counting_place.clone())
        };
        let moving = Moving {
            sku: line.sku.clone(),
            lot: line.lot.clone(),
            from,
            to,
            qty: off.abs(),
            unit: None,
            value: None,
            reference: Some(found.code.clone()),
        };
        differing.push((line, difference(ctx, moving, line.variant.clone()).await?));
    }
    let requests = approval::requests_in(
        ctx,
        differing
            .iter()
            .map(|(_, difference)| (difference.asking(), Some(difference.company.as_str())))
            .collect(),
    )
    .await?;
    let raised: Vec<serde_json::Value> = differing
        .iter()
        .zip(&requests.ids)
        .map(|((line, _), request)| {
            serde_json::json!({
                "id": line.id, "request": request,
                "counted": line.counted, "book": line.book,
            })
        })
        .collect();
    let mut closing = stepping(handle, id, "closed", Some(ctx.today().to_string()))
        .and(requests.statement)
        .and(
            "LET $differing = (SELECT VALUE id FROM stock_count_line
                 WHERE count = type::record('stock_count', $id) AND request = NONE
                   AND counted != NONE AND counted != book);
             IF array::len($differing) != array::len($raised) {
                 THROW '{\"code\":\"stock.stale\"}'
             };
             FOR $line IN $raised {
                 LET $named = (UPDATE type::record('stock_count_line', $line.id)
                     SET request = $line.request
                     WHERE request = NONE AND counted = type::decimal($line.counted)
                       AND book = type::decimal($line.book)
                     RETURN VALUE id);
                 IF array::len($named) = 0 {
                     THROW '{\"code\":\"stock.stale\"}'
                 }
             };",
        )
        .bind("raised", raised);
    for (key, bound) in requests.binds {
        closing = closing.bind(key, bound);
    }
    closing.run().await?;
    count(handle, id).await
}

/// Cancel an open stocktake: nothing is raised.
pub async fn cancel_count(ctx: &Ctx, id: &str) -> Result<Count> {
    let handle = ctx.handle();
    if !count(handle, id).await?.open {
        return Err(AppError::new("stock.count_is_closed"));
    }
    stepping(handle, id, "cancelled", None).run().await?;
    count(handle, id).await
}

/// The transaction that closes or cancels a stocktake of this request's
/// companies, not run yet; another company's is not there. Only an open one
/// moves on, so whoever comes second is refused before anything is written.
fn stepping<'a>(handle: &'a Handle, id: &str, state: &str, on: Option<String>) -> Guarded<'a> {
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $set = (UPDATE type::record('stock_count', $id)
                 SET state = $state, closed_on = $on ?? NONE,
                     version = (version ?? 1) + 1
                 WHERE state = 'open'{READ_AND} RETURN VALUE id);
             IF array::len($set) = 0 {{
                 IF (SELECT VALUE id FROM type::record('stock_count', $id) WHERE {READ_IN})[0] = NONE {{
                     THROW '{{\"code\":\"stock.no_such_count\",\"field\":\"id\"}}'
                 }};
                 THROW '{{\"code\":\"stock.count_is_closed\"}}'
             }};"
        ))
        .bind("id", id.trim().to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("state", state.to_string())
        .bind("on", on)
}

/// The counting place's code: the other side of every stocktake difference.
async fn counting_place(handle: &Handle) -> Result<String> {
    crate::actions::first_outside(handle, "inventory")
        .await?
        .ok_or_else(|| AppError::new("stock.no_counting_place"))
}

/// One stocktake and its lines, when it is one of this request's companies'.
pub async fn count(handle: &Handle, id: &str) -> Result<Count> {
    count_as_of(handle, id, None).await
}

async fn count_as_of(handle: &Handle, id: &str, today: Option<String>) -> Result<Count> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        code: String,
        place: String,
        state: String,
        company: String,
        opened_on: String,
        closed_on: Option<String>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, location.code AS place, state,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    opened_on, closed_on
                 FROM type::record('stock_count', $id) WHERE {READ_IN};
             SELECT record::id(id) AS id, position, product.sku AS sku, product.name AS name,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    IF variant = NONE THEN NONE ELSE variant.code END AS variant_code,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot,
                    location.code AS place, expected, counted, book,
                    IF counted = NONE OR book = NONE THEN NONE ELSE counted - book END
                        AS difference,
                    product.unit.code AS unit, request
                 FROM stock_count_line
                 WHERE count = type::record('stock_count', $id) ORDER BY position"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_count").on_field("id"))?;
    let lines: Vec<CountLine> = response.take(1).map_err(AppError::from)?;
    // The company session can read its counts, but cannot inspect which
    // tables the workspace has. Ask the calendar only after the scoped read.
    let approval_day = if let Some(day) = &head.closed_on
        && head.state == "closed"
    {
        let mut calendar = handle
            .conn()
            .query("RETURN fn::books_closed_between($day, $as_of ?? $day);")
            .bind(("day", day.clone()))
            .bind(("as_of", today))
            .await
            .map_err(AppError::from)?;
        let closed: Option<bool> = calendar.take(0).map_err(AppError::from)?;
        closed == Some(true)
    } else {
        false
    };
    Ok(Count {
        open: head.state == "open",
        id: head.id,
        code: head.code,
        place: head.place,
        state: head.state,
        company: head.company,
        opened_on: head.opened_on,
        closed_on: head.closed_on,
        approval_day,
        lines,
    })
}

/// A page of this request's companies' stocktakes, newest first.
pub async fn counts(handle: &Handle, page: Page) -> Result<Listing<CountRef>> {
    let filter: &[&str] = if page.searched().is_some() {
        &[
            READ_IN,
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
            OR location.code_key CONTAINS fn::fold_key($query))",
        ]
    } else {
        &[READ_IN]
    };
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "stock_count",
            fields: "record::id(id) AS id, code, location.code AS place, state, opened_on",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter,
        },
        &page,
        binds,
        |row: &CountRef| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.counts",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of stocktakes, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(&ctx, out(&counts(ctx.handle(), page).await?)?)
                        .await
                })
            },
        },
        ActionDef {
            name: "stock.count",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One stocktake and its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(
                        &ctx,
                        out(
                            &count_as_of(ctx.handle(), &at.id, Some(ctx.today().to_string()))
                                .await?,
                        )?,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "stock.open_count",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a stocktake for a shelf, listing what the books hold there",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Opening = xlarge_platform::wire::read(input)?;
                    leading_to(&open_count(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.count_line",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Count one line of a stocktake, or add one the books do not have",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Counting = xlarge_platform::wire::read(input)?;
                    out(&count_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.close_count",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a stocktake: each line that differs asks for its difference",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&close_count(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.cancel_count",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an open stocktake",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(&cancel_count(&ctx, &at.id).await?)
                })
            },
        },
    ]
}
