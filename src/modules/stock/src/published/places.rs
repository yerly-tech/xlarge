use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Selling;
use crate::{PLACE_AND, WAREHOUSE_AND};

/// The shelf a job draws from when nobody names one (spec 090).
///
/// That is STOCK when the workspace has it: the place it was sown with. A
/// route's dock sorts earlier by code, and it is not this shelf.
pub async fn first_shelf(handle: &Handle) -> Result<Option<String>> {
    // The company this request is working in. An open handle with no current
    // company keeps the old answer: STOCK, then the first internal code.
    shelf_named(handle, handle.company_scope().current.as_deref()).await
}

/// The first internal shelf of one named company, for work that keeps its source company.
pub async fn first_shelf_in_company(handle: &Handle, company: &str) -> Result<Option<String>> {
    shelf_named(handle, Some(company)).await
}

/// STOCK when it belongs to `company`, otherwise that company's own stock
/// shelf (`SOUTH-STOCK`), otherwise its first internal place.
async fn shelf_named(handle: &Handle, company: Option<&str>) -> Result<Option<String>> {
    // `$open` is the old answer: no current company, so STOCK, then the first
    // internal code. A named company never interpolates its id into the text.
    let open = company.is_none();
    let company = company.unwrap_or("").to_string();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code = 'STOCK' AND kind = 'internal' AND archived = false
               AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
             ORDER BY id LIMIT 1",
        )
        .bind(("open", open))
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?;
    let stock: Vec<String> = response.take(0).map_err(AppError::from)?;
    if let Some(code) = stock.into_iter().next() {
        return Ok(Some(code));
    }
    if !open {
        let mut named = handle
            .conn()
            .query(
                "SELECT VALUE code FROM stock_location
                 WHERE kind = 'internal' AND archived = false
                   AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
                   AND string::ends_with(code, '-STOCK')
                 ORDER BY code LIMIT 1",
            )
            .bind(("open", open))
            .bind(("company", company.clone()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = named.take(0).map_err(AppError::from)?;
        if let Some(code) = found.into_iter().next() {
            return Ok(Some(code));
        }
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'internal' AND archived = false
               AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
             ORDER BY code LIMIT 1",
        )
        .bind(("open", open))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// An internal place by its code, as it is kept, where it is one, in use and
/// of a company this request sees: a till sells from a shelf (spec 088).
pub async fn shelf(handle: &Handle, code: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE code FROM stock_location
             WHERE code_key = fn::fold_key($code) AND kind = 'internal' AND archived = false
               {WAREHOUSE_AND}
             LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// An internal place by code, only when its warehouse belongs to the named company.
pub async fn shelf_in_company(
    handle: &Handle,
    code: &str,
    company: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code_key = fn::fold_key($code) AND kind = 'internal' AND archived = false
               AND record::id(warehouse.company ?? type::record('company', 'the')) = $company
             LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The company a shelf stands in: its warehouse's. A record that moves goods
/// off a shelf belongs to it.
pub async fn company_of_shelf(handle: &Handle, code: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(warehouse.company ?? type::record('company', 'the'))
             FROM stock_location WHERE code_key = fn::fold_key($code) LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The first production place, which components are used up into and
/// finished goods come out of (spec 092). A company's own comes first; the one
/// a workspace is sown with is every company's (see [`crate::PLACE_AND`]).
/// With no company named it is the one [`first_outside`](crate::actions::first_outside)
/// takes.
async fn production_place(handle: &Handle, company: Option<&str>) -> Result<String> {
    let none = || AppError::new("stock.no_production_place");
    let Some(company) = company else {
        let place = crate::actions::first_outside(handle, "production").await?;
        return place.ok_or_else(none);
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT code,
                 record::id(warehouse.company ?? type::record('company', 'the')) != $company
                     AS lent
             FROM stock_location
             WHERE kind = 'production' AND archived = false
               AND (code = 'PRODUCTION'
                    OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
               {PLACE_AND}
             ORDER BY lent, code LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take((0, "code")).map_err(AppError::from)?;
    found.into_iter().next().ok_or_else(none)
}

/// What the shelf line of a move just made cost, at the moving average of
/// its moment: above nought, unless the shelf carried less than nothing.
async fn cost_of_the_shelf_line(
    handle: &Handle,
    moves: &[crate::model::Move],
    shelf: &str,
) -> Result<Decimal> {
    let line = moves
        .iter()
        .find(|line| line.location == shelf)
        .ok_or_else(|| AppError::internal("stock.no_shelf_line"))?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN 0dec - ((SELECT VALUE value FROM stock_move_cost
                 WHERE move = type::record('stock_move', $id){READ_AND})[0] ?? 0dec)",
        ))
        .bind(("id", line.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let cost: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(cost.unwrap_or_default())
}

/// One maintenance part taken into production with its request.
pub async fn consumption_move(
    handle: &Handle,
    by: &str,
    part: Selling,
    on_day: &str,
    company: &str,
) -> Result<super::SaleMoves> {
    let to = production_place(handle, Some(company)).await?;
    super::receiving::outward_moves(handle, by, "issue", vec![part], &to, on_day).await
}

fn add_issue_costs(take: &mut super::SaleMoves) {
    take.statement.push_str(&format!(
            "LET $issued = $moves.map(|$m| type::record('stock_move', $m.out_id));
             LET $costs = SELECT move, 0dec - value AS amount FROM stock_move_cost
                 WHERE move IN $issued AND company = type::record('company', $only_company) {READ_AND};
             IF array::len($costs) != array::len($issued) {{ THROW '{{\"code\":\"stock.no_shelf_line\"}}' }};
             LET $materials = <decimal>math::sum($costs.amount);"
        ));
}

/// Take repair parts in line order and split their actual issue cost in
/// the same transaction, even when a part occurs on both sides.
pub async fn repair_parts(
    handle: &Handle,
    by: &str,
    day: &str,
    company: &str,
    lines: Vec<(Selling, bool)>,
) -> Result<super::SaleMoves> {
    let handle = &handle.only_in(company)?;
    let place = production_place(handle, Some(company)).await?;
    let (parts, charged): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
    let mut take = super::receiving::outward_moves(handle, by, "issue", parts, &place, day).await?;
    take.binds.push(("only_company", company.into()));
    take.binds.push(("chargeable", charged.into()));
    add_issue_costs(&mut take);
    take.statement.push_str(
        "LET $charged = array::map($issued, |$line, $i| IF $chargeable[$i] THEN $line ELSE NONE END);
         LET $charged_amount = <decimal>math::sum($costs.filter(|$c| $c.move IN $charged).map(|$c| $c.amount));
         LET $free_amount = $materials - $charged_amount;"
    );
    Ok(take)
}

/// The two groups of moves in a build or an unbuild, ready for the order's
/// transaction. The first sets $materials from the actual shelf lines. For
/// a build, the caller splits that cost into $output_values before the second.
pub struct ProductionMoves {
    pub take: super::SaleMoves,
    pub lay: super::SaleMoves,
    pub lot: Option<String>,
}

pub enum Production {
    Build { expires_on: Option<String> },
    Unbuild,
}

/// The batch facts that applied when these outputs reached stock. A later
/// production event does not release a hold or cancel a recall.
#[derive(SurrealValue)]
pub struct OutputBatch {
    pub sku: String,
    pub code: String,
    pub expiry: Option<String>,
    pub restriction: Option<String>,
}

pub fn output_batches() -> String {
    format!(
        "RETURN $outputs.map(|$row| (SELECT product.sku AS sku, lot.code AS code,
             lot.expires_on AS expiry,
             {{ LET $batch = $this.lot;
                (SELECT what, at, id FROM stock_lot_event WHERE lot = $batch
                 AND what IN ['quarantined','released','recalled']
                 ORDER BY at DESC, id DESC LIMIT 1)[0].what }} AS restriction
             FROM type::record('stock_move', $row.in_id) WHERE lot != NONE
               AND company = type::record('company', $only_company) {READ_AND})[0])
             .filter(|$batch| $batch != NONE);"
    )
}

/// A serial needs an explicit number even where batches default to
/// the manufacturing order number.
pub async fn needs_batch(handle: &Handle, sku: &str) -> Result<bool> {
    let product = crate::actions::product_named(handle, sku).await?;
    Ok(
        xlarge_module_products::published::tracking_of(handle, &product.id)
            .await?
            .is_some_and(|flags| flags.batches && !flags.serials),
    )
}

/// The finished product comes first, followed by any by-products. A new
/// batch and its history must commit with the moves and the order.
pub async fn production_moves(
    handle: &Handle,
    by: &str,
    day: &str,
    company: &str,
    inputs: Vec<Selling>,
    outputs: Vec<Selling>,
    kind: Production,
) -> Result<ProductionMoves> {
    let handle = &handle.only_in(company)?;
    let place = production_place(handle, Some(company)).await?;
    let mut take =
        super::receiving::outward_moves(handle, by, "issue", inputs, &place, day).await?;
    take.binds.push(("only_company", company.into()));
    let mut rows = Vec::with_capacity(outputs.len());
    let mut lot = None;
    for (index, mut line) in outputs.into_iter().enumerate() {
        let mut batch = None;
        let reason = match &kind {
            Production::Build { expires_on } => {
                if line.lot.is_none() && needs_batch(handle, &line.sku).await? {
                    line.lot = Some(line.reference.clone());
                }
                if let Some(code) = line.lot.take() {
                    batch = Some((code, if index == 0 { expires_on.clone() } else { None }));
                }
                "receipt"
            }
            Production::Unbuild => "return",
        };
        if index == 0 {
            lot = batch.as_ref().map(|(code, _)| code.clone());
        }
        let moving = crate::model::Moving {
            sku: line.sku,
            lot: line.lot,
            from: place.clone(),
            to: line.shelf,
            qty: line.qty,
            unit: None,
            value: None,
            reference: Some(line.reference),
        };
        rows.push(crate::actions::batch_output(handle, reason, moving, batch, day).await?);
    }
    let mut statement = crate::actions::production_shelves();
    if matches!(kind, Production::Build { .. }) {
        add_issue_costs(&mut take);
        statement.push_str(
            "LET $outputs = array::map($outputs, |$row, $i|
                object::extend($row, {paid_value: $output_values[$i], carried: true}));",
        );
    }
    statement.push_str(&crate::actions::batch_outputs_statement());
    let lay = super::SaleMoves {
        statement,
        binds: vec![("outputs", rows.into())],
    };
    Ok(ProductionMoves { take, lay, lot })
}

/// Components used on a manufacturing order (spec 092): one move off the
/// shelf into production, refused as any move is when the shelf has not got
/// them, answering what they cost at the moving average of that moment. No
/// entry is due: the goods made from them come back onto a shelf carrying
/// that cost.
pub async fn consume(handle: &Handle, by: &str, using: Selling, on_day: &str) -> Result<Decimal> {
    consume_with(handle, by, using, on_day, None).await
}

/// Components used by work that must keep one named company's shelves.
pub async fn consume_in_company(
    handle: &Handle,
    by: &str,
    using: Selling,
    on_day: &str,
    company: &str,
) -> Result<Decimal> {
    consume_with(handle, by, using, on_day, Some(company)).await
}

async fn consume_with(
    handle: &Handle,
    by: &str,
    using: Selling,
    on_day: &str,
    company: Option<&str>,
) -> Result<Decimal> {
    let to = production_place(handle, company).await?;
    let shelf = using.shelf.clone();
    let moves = crate::actions::move_stock(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: using.sku,
            lot: using.lot,
            from: using.shelf,
            to,
            qty: using.qty,
            unit: None,
            value: None,
            reference: Some(using.reference),
        },
        on_day,
    )
    .await?;
    cost_of_the_shelf_line(handle, &moves, &shelf).await
}

/// Components of an order that could not be completed put back on their
/// shelf at what they left it at (spec 092), which undoes them in the
/// average.
pub async fn put_back_from_production(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
) -> Result<()> {
    put_back_from_production_in(handle, by, using, cost, on_day, None).await
}

pub async fn put_back_from_production_in_company(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
    company: &str,
) -> Result<()> {
    put_back_from_production_in(handle, by, using, cost, on_day, Some(company)).await
}

async fn put_back_from_production_in(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let from = production_place(handle, company).await?;
    crate::actions::move_stock(
        handle,
        by,
        "return",
        crate::model::Moving {
            sku: using.sku,
            lot: using.lot,
            from,
            to: using.shelf,
            qty: using.qty,
            unit: None,
            value: Some(cost),
            reference: Some(using.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// Goods made (spec 092): out of production onto a shelf, in a batch of
/// their own where the product is kept by batch, carrying what they cost,
/// which moves the product's average.
#[derive(Debug, Clone)]
pub struct Producing {
    pub sku: String,
    /// A batch's code, made with its days where it is new.
    pub lot: Option<String>,
    pub produced_on: Option<String>,
    pub expires_on: Option<String>,
    pub shelf: String,
    pub qty: Decimal,
    pub value: Decimal,
    pub reference: String,
}

pub async fn produce(handle: &Handle, by: &str, made: Producing, on_day: &str) -> Result<()> {
    produce_in(handle, by, made, on_day, None).await
}

pub async fn produce_in_company(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: &str,
) -> Result<()> {
    produce_in(handle, by, made, on_day, Some(company)).await
}

async fn produce_in(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let lot = match made
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty())
    {
        Some(code) => Some(
            crate::actions::find_or_create_lot_on(
                handle,
                crate::model::NewLot {
                    sku: made.sku.clone(),
                    code: code.to_string(),
                    produced_on: made.produced_on.clone(),
                    expires_on: made.expires_on.clone(),
                },
                Some(on_day),
            )
            .await?
            .code,
        ),
        None => None,
    };
    let from = production_place(handle, company).await?;
    let reference = made.reference.clone();
    let moves = crate::actions::move_stock(
        handle,
        by,
        "receipt",
        crate::model::Moving {
            sku: made.sku,
            lot: lot.clone(),
            from,
            to: made.shelf.clone(),
            qty: made.qty,
            unit: None,
            value: Some(made.value),
            reference: Some(made.reference),
        },
        on_day,
    )
    .await?;
    // A batch made here says so in its own history, by the order's number
    // (spec 093; docs/invariants.md 276).
    if let Some(batch) = moves
        .iter()
        .find(|line| line.location == made.shelf)
        .and_then(|line| line.lot.clone())
    {
        crate::actions::record_lot_event(
            handle,
            by,
            crate::model::NewLotEvent {
                lot: batch,
                what: "produced".into(),
                note: Some(reference),
            },
        )
        .await?;
    }
    Ok(())
}

/// Finished goods put back into production at the value they were made at,
/// which undoes `produce` in the average: the shelf line carries the
/// quantity and the value, both negative (ADR 0019).
pub async fn put_back_what_was_made(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
) -> Result<()> {
    put_back_what_was_made_in(handle, by, made, on_day, None).await
}

pub async fn put_back_what_was_made_in_company(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: &str,
) -> Result<()> {
    put_back_what_was_made_in(handle, by, made, on_day, Some(company)).await
}

async fn put_back_what_was_made_in(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let to = production_place(handle, company).await?;
    crate::actions::move_stock(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: made.sku,
            lot: made.lot,
            from: made.shelf,
            to,
            qty: made.qty,
            unit: None,
            value: Some(-made.value),
            reference: Some(made.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// How much of a product is in one place, of one batch where a batch is named,
/// and of the unbatched balance where it is not.
pub async fn qty_of(handle: &Handle, sku: &str, place: &str, lot: Option<&str>) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product.sku = $sku AND location.code = $place AND owner = NONE
                    AND (
                        (($lot ?? NONE) = NONE AND lot = NONE)
                        OR (($lot ?? NONE) != NONE AND lot.code = $lot)
                    )
                GROUP ALL
            )[0].q ?? 0dec);",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .bind(("lot", lot.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// How much of a product is in the production place, of one batch where named.
pub async fn held_in_production(handle: &Handle, sku: &str, lot: Option<&str>) -> Result<Decimal> {
    let place = production_place(handle, None).await?;
    qty_of(handle, sku, &place, lot).await
}

/// The same, of what one company put there: the shared place holds every
/// company's, so its moves are counted and not the place's balance.
pub async fn held_in_production_in_company(
    handle: &Handle,
    sku: &str,
    lot: Option<&str>,
    of: &str,
) -> Result<Decimal> {
    let place = production_place(handle, Some(of)).await?;
    let product = crate::actions::product_named(handle, sku).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_move
                WHERE product = type::record('product', $product) AND location.code = $place AND owner = NONE
                    AND record::id(company ?? type::record('company', 'the')) = $company
                    AND (
                        (($lot ?? NONE) = NONE AND lot = NONE)
                        OR (($lot ?? NONE) != NONE AND lot.code = $lot)
                    )
                    {READ_AND}
                GROUP ALL
            )[0].q ?? 0dec);"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("product", product.id))
        .bind(("place", place))
        .bind(("company", of.to_string()))
        .bind(("lot", lot.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// A quantity between a shelf and production, carrying no value of its own.
///
/// The shelf line is costed by the average already on the product, which
/// invents none. Production is not a customer and not a scrap place, so no
/// journal is posted. This is not a reversal of a manufactured cost: the
/// caller cannot hand a value.
pub async fn across_production(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
) -> Result<()> {
    across_production_in(handle, by, moving, on_day, into_production, None).await
}

pub async fn across_production_in_company(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
    company: &str,
) -> Result<()> {
    across_production_in(handle, by, moving, on_day, into_production, Some(company)).await
}

async fn across_production_in(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
    company: Option<&str>,
) -> Result<()> {
    let production = production_place(handle, company).await?;
    let (from, to, reason) = if into_production {
        (moving.shelf, production, "issue")
    } else {
        (production, moving.shelf, "return")
    };
    crate::actions::move_stock(
        handle,
        by,
        reason,
        crate::model::Moving {
            sku: moving.sku,
            lot: moving.lot,
            from,
            to,
            qty: moving.qty,
            unit: None,
            value: None,
            reference: Some(moving.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// A product's batches on one shelf, the earliest to expire first (spec 092):
/// what a person picks from.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchOnShelf {
    pub code: String,
    pub expires_on: Option<String>,
    pub qty: Decimal,
}

/// Check a batch picked earlier against the product's current removal days.
/// The move still owns expiry, missing lots and insufficient stock.
pub async fn check_batch_removal(handle: &Handle, sku: &str, lot: &str, today: &str) -> Result<()> {
    #[derive(SurrealValue)]
    struct Row {
        code: String,
        expires_on: Option<String>,
        removal_days: Option<i64>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT code, expires_on,
                    type::record('stock_item', record::id(product)).removal_days AS removal_days
             FROM stock_lot WHERE product.sku = $sku AND code_key = fn::fold_key($lot) LIMIT 1",
        )
        .bind(("sku", sku.to_string()))
        .bind(("lot", lot.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    if let Some(row) = rows.first()
        && let Some(expiry) = row.expires_on.as_deref()
        && expiry >= today
        && let Some(day) = crate::removal::past_removal(Some(expiry), row.removal_days, today)
    {
        return Err(crate::removal::removed(&row.code, day).on_field("lot"));
    }
    Ok(())
}

/// Only batches still offered on the workspace's day count towards availability.
pub async fn batches_on(
    handle: &Handle,
    sku: &str,
    shelf: &str,
    today: &str,
) -> Result<Vec<BatchOnShelf>> {
    #[derive(SurrealValue)]
    struct Row {
        code: String,
        expires_on: Option<String>,
        qty: Decimal,
        removal_days: Option<i64>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT lot.code AS code, lot.expires_on AS expires_on, qty,
                    type::record('stock_item', record::id(product)).removal_days AS removal_days
             FROM stock_on_hand
             WHERE product.sku = $sku AND location.code = $shelf AND lot != NONE AND qty > 0dec
               AND owner = NONE",
        )
        .bind(("sku", sku.to_string()))
        .bind(("shelf", shelf.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut batches: Vec<BatchOnShelf> = rows
        .into_iter()
        .filter(|row| {
            row.expires_on.as_deref().is_none_or(|on| on >= today)
                && crate::removal::past_removal(row.expires_on.as_deref(), row.removal_days, today)
                    .is_none()
        })
        .map(|row| BatchOnShelf {
            code: row.code,
            expires_on: row.expires_on,
            qty: row.qty,
        })
        .collect();
    // The earliest to expire first, one with no day last.
    batches.sort_by(|a, b| match (&a.expires_on, &b.expires_on) {
        (Some(x), Some(y)) => x.cmp(y).then_with(|| a.code.cmp(&b.code)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.code.cmp(&b.code),
    });
    Ok(batches)
}
