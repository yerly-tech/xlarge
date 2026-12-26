//! Batch and wave picking (gap list C, task 16).
//!
//! A batch is several transfers handed to one person, listed as one pick
//! list. A wave is the same list with one row per product and shelf, so the
//! picker walks a shelf once. Scanning a barcode picks that product, one
//! unit unless the code itself names a quantity.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, series};

use crate::routes::{self, PickingLine};

/// The series a batch is numbered from: TOP-2026-0001.
pub const SERIES: &str = "stock.pick_batch";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Opening {
    /// `batch` keeps each transfer's lines. `wave` folds the same product on
    /// the same shelf into one row.
    pub kind: String,
    pub pickings: Vec<String>,
    /// The person who picks it, by id.
    pub responsible: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scan {
    pub id: String,
    pub barcode: String,
}

/// A dispatch on an open pick list: the vehicle, who drives it, the dock,
/// and the load against that vehicle's capacity. The capacity is the
/// vehicle's, copied here so a later change to the fleet does not rewrite
/// this trip. Stock does not read the fleet.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plan {
    pub id: String,
    pub vehicle: String,
    pub driver: String,
    pub dock: String,
    pub capacity_kg: Decimal,
    pub capacity_m3: Decimal,
    pub load_kg: Decimal,
    pub load_m3: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchLine {
    pub id: String,
    pub position: i64,
    pub product: String,
    pub sku: String,
    pub source: String,
    pub qty: Decimal,
    pub picked: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub id: String,
    pub code: String,
    /// The company of the transfers this list groups.
    pub company: String,
    pub kind: String,
    pub responsible: String,
    pub responsible_name: String,
    pub state: String,
    /// True while the list can still be scanned.
    pub open: bool,
    pub vehicle: Option<String>,
    pub driver: Option<String>,
    pub dock: Option<String>,
    pub capacity_kg: Option<Decimal>,
    pub capacity_m3: Option<Decimal>,
    pub load_kg: Option<Decimal>,
    pub load_m3: Option<Decimal>,
    /// The load as a percent of the vehicle's weight capacity.
    pub fill_weight: Option<Decimal>,
    /// The load as a percent of the vehicle's volume capacity.
    pub fill_volume: Option<Decimal>,
    /// True when either fill is past a full vehicle.
    pub over: bool,
    pub lines: Vec<BatchLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchRef {
    pub id: String,
    pub code: String,
    /// The company of the transfers this list groups.
    pub company: String,
    pub kind: String,
    pub responsible_name: String,
    pub state: String,
}

struct Draft {
    product: String,
    sku: String,
    source: String,
    qty: Decimal,
    pickings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Head {
    state: String,
    source: String,
    company: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    id: String,
    code: String,
    company: String,
    kind: String,
    responsible: String,
    responsible_name: String,
    state: String,
    version: i64,
    vehicle: Option<String>,
    driver: Option<String>,
    dock: Option<String>,
    capacity_kg: Option<Decimal>,
    capacity_m3: Option<Decimal>,
    load_kg: Option<Decimal>,
    load_m3: Option<Decimal>,
}

/// The load as a percent of the capacity, half up at two places.
/// Nothing when the capacity is not above nothing, or the load is below it.
pub fn fill_pct(load: Decimal, capacity: Decimal) -> Option<Decimal> {
    if capacity <= Decimal::ZERO || load < Decimal::ZERO {
        return None;
    }
    Some(
        (load * Decimal::from(100) / capacity)
            .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero),
    )
}

fn named(value: &str, field: &'static str, limit: usize) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > limit {
        return Err(AppError::new("stock.dispatch_needed").on_field(field));
    }
    Ok(value.to_string())
}

fn above_nothing(value: Decimal, field: &'static str) -> Result<Decimal> {
    if value <= Decimal::ZERO {
        return Err(AppError::new("stock.no_capacity").on_field(field));
    }
    Ok(value)
}

fn not_below_nothing(value: Decimal, field: &'static str) -> Result<Decimal> {
    if value < Decimal::ZERO {
        return Err(AppError::new("stock.bad_load").on_field(field));
    }
    Ok(value)
}

/// Put a vehicle, a driver and a dock on an open pick list, with the load
/// against the vehicle's capacity. A list that is already finished takes none.
pub async fn plan(ctx: &Ctx, input: Plan) -> Result<Batch> {
    let handle = ctx.handle();
    let kept = head(handle, input.id.trim()).await?;
    if kept.state != "open" {
        return Err(AppError::new("stock.pick_batch_closed").on_field("id"));
    }
    let vehicle = named(&input.vehicle, "vehicle", 40)?;
    let driver = named(&input.driver, "driver", 80)?;
    let dock = named(&input.dock, "dock", 40)?;
    crate::actions::location_by_code(handle, &dock, "dock").await?;
    let capacity_kg = above_nothing(input.capacity_kg, "capacityKg")?;
    let capacity_m3 = above_nothing(input.capacity_m3, "capacityM3")?;
    let load_kg = not_below_nothing(input.load_kg, "loadKg")?;
    let load_m3 = not_below_nothing(input.load_m3, "loadM3")?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $kept = (UPDATE type::record('stock_pick_batch', $id) SET
                 vehicle = $vehicle, driver = $driver, dock = $dock,
                 capacity_kg = <decimal>$capacity_kg,
                 capacity_m3 = <decimal>$capacity_m3,
                 load_kg = <decimal>$load_kg,
                 load_m3 = <decimal>$load_m3,
                 version = version + 1
             WHERE version = $version AND state = 'open' AND {READ_IN}
             RETURN VALUE id);
             IF array::len($kept) = 0 {{
                 THROW '{{\"code\":\"stock.stale\",\"field\":\"version\"}}'
             }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &kept.id)
        .bind("version", kept.version)
        .bind("vehicle", vehicle)
        .bind("driver", driver)
        .bind("dock", dock)
        .bind("capacity_kg", capacity_kg.to_string())
        .bind("capacity_m3", capacity_m3.to_string())
        .bind("load_kg", load_kg.to_string())
        .bind("load_m3", load_m3.to_string())
        .run()
        .await?;
    get(handle, &kept.id).await
}

/// How many a scan picks: the quantity the code carries, else one.
pub fn scan_qty(code: &str) -> Decimal {
    let read = xlarge_module_products::published::read_barcode(code);
    let qty = read.qty.or(read.weight).unwrap_or(Decimal::ONE);
    if qty > Decimal::ZERO {
        qty
    } else {
        Decimal::ONE
    }
}

/// Group these transfers for one person. A transfer already on an open list,
/// or one that is not still to do, is refused.
pub async fn open(ctx: &Ctx, input: Opening) -> Result<Batch> {
    let kind = input.kind.trim();
    if !matches!(kind, "batch" | "wave") {
        return Err(AppError::new("stock.pick_kind").on_field("kind"));
    }
    let pickings: Vec<String> = input
        .pickings
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if pickings.is_empty() {
        return Err(AppError::new("stock.pick_empty").on_field("pickings"));
    }
    let handle = ctx.handle();
    let responsible = person(handle, input.responsible.trim()).await?;
    let mut drafts: Vec<Draft> = Vec::new();
    let mut company: Option<String> = None;
    for picking in &pickings {
        if grouped(handle, picking).await? {
            return Err(AppError::new("stock.pick_grouped").on_field("pickings"));
        }
        let head = picking_head(handle, picking).await?;
        if head.state != "draft" {
            return Err(AppError::new("stock.pick_closed").on_field("pickings"));
        }
        match &company {
            Some(held) if held != &head.company => {
                return Err(AppError::new("stock.batch_other_company").on_field("pickings"));
            }
            None => company = Some(head.company.clone()),
            Some(_) => {}
        }
        let lines = routes::lines_of(handle, picking).await?;
        if lines.is_empty() {
            return Err(AppError::new("stock.pick_empty").on_field("pickings"));
        }
        for line in lines {
            add_line(handle, &mut drafts, picking, &head.source, line, kind).await?;
        }
    }
    let company = company.ok_or_else(|| AppError::new("stock.pick_empty").on_field("pickings"))?;
    let id = write_batch(ctx, kind, &responsible, &pickings, &drafts, &company).await?;
    get(handle, &id).await
}

async fn add_line(
    handle: &Handle,
    drafts: &mut Vec<Draft>,
    picking: &str,
    source: &str,
    line: PickingLine,
    kind: &str,
) -> Result<()> {
    let product = xlarge_module_products::published::by_id(handle, &line.product)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("pickings"))?;
    if kind == "wave"
        && let Some(found) = drafts
            .iter_mut()
            .find(|row| row.product == product.id && row.source == source)
    {
        found.qty += line.qty;
        if !found.pickings.iter().any(|id| id == picking) {
            found.pickings.push(picking.to_string());
        }
        return Ok(());
    }
    drafts.push(Draft {
        product: product.id,
        sku: product.sku,
        source: source.to_string(),
        qty: line.qty,
        pickings: vec![picking.to_string()],
    });
    Ok(())
}

async fn write_batch(
    ctx: &Ctx,
    kind: &str,
    responsible: &str,
    pickings: &[String],
    drafts: &[Draft],
    company: &str,
) -> Result<String> {
    let handle = ctx.handle();
    let company = company::write_company(handle, Some(company))?;
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let lines: Vec<serde_json::Value> = drafts
        .iter()
        .enumerate()
        .map(|(at, row)| {
            serde_json::json!({
                "position": at + 1,
                "product": row.product,
                "sku": row.sku,
                "source": row.source,
                "qty": row.qty.to_string(),
                "pickings": row.pickings,
            })
        })
        .collect();
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "-- The transfers as they were read, still open and on no other list.
             LET $open = SELECT VALUE id FROM stock_pick_batch WHERE state = 'open';
             FOR $picking IN $pickings {{
                 LET $transfer = type::record('stock_picking', $picking);
                 IF $transfer.state != 'draft' {{
                     THROW '{{\"code\":\"stock.pick_closed\",\"field\":\"pickings\"}}'
                 }};
                 IF array::len(SELECT VALUE id FROM stock_pick_batch_line
                         WHERE batch IN $open AND pickings CONTAINS $picking) > 0 {{
                     THROW '{{\"code\":\"stock.pick_grouped\",\"field\":\"pickings\"}}'
                 }};
             }};
             {take}
             CREATE type::record('stock_pick_batch', $id) SET
                 company = type::record('company', $company),
                 code = $code, kind = $kind,
                 responsible = type::record('app_user', $who), state = 'open';
             FOR $line IN $lines {{
                 CREATE stock_pick_batch_line SET
                     batch = type::record('stock_pick_batch', $id),
                     position = <int>$line.position,
                     product = type::record('product', $line.product),
                     sku = $line.sku, source = $line.source,
                     qty = <decimal>$line.qty, picked = 0dec,
                     pickings = $line.pickings;
             }};"
        ))
        .bind("id", &id)
        .bind("company", company)
        .bind("kind", kind.to_string())
        .bind("who", responsible.to_string())
        .bind("lines", lines)
        .bind("pickings", pickings.to_vec())
        .run()
        .await?;
    drop(_one_at_a_time);
    Ok(id)
}

/// The combined list, in shelf order.
pub async fn get(handle: &Handle, id: &str) -> Result<Batch> {
    let kept = head(handle, id).await?;
    let lines = lines_of(handle, &kept.id).await?;
    let fill_weight = match (kept.load_kg, kept.capacity_kg) {
        (Some(load), Some(capacity)) => fill_pct(load, capacity),
        _ => None,
    };
    let fill_volume = match (kept.load_m3, kept.capacity_m3) {
        (Some(load), Some(capacity)) => fill_pct(load, capacity),
        _ => None,
    };
    let over = [&fill_weight, &fill_volume]
        .into_iter()
        .flatten()
        .any(|fill| *fill > Decimal::from(100));
    Ok(Batch {
        id: kept.id,
        code: kept.code,
        company: kept.company,
        kind: kept.kind,
        responsible: kept.responsible,
        responsible_name: kept.responsible_name,
        state: kept.state.clone(),
        open: kept.state == "open",
        vehicle: kept.vehicle,
        driver: kept.driver,
        dock: kept.dock,
        capacity_kg: kept.capacity_kg,
        capacity_m3: kept.capacity_m3,
        load_kg: kept.load_kg,
        load_m3: kept.load_m3,
        fill_weight,
        fill_volume,
        over,
        lines,
    })
}

/// Open batches, newest first, for the phone's list.
pub async fn list(handle: &Handle) -> Result<Vec<BatchRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    kind, record::id(responsible) AS responsible, state
             FROM stock_pick_batch
             WHERE state = 'open' AND {READ_IN}
             ORDER BY id DESC",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Listed> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(BatchRef {
            responsible_name: name_of(handle, &row.responsible).await?,
            id: row.id,
            code: row.code,
            company: row.company,
            kind: row.kind,
            state: row.state,
        });
    }
    Ok(out)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Listed {
    id: String,
    code: String,
    company: String,
    kind: String,
    responsible: String,
    state: String,
}

/// Pick by a scanned code. The quantity in the code is taken, otherwise one,
/// spread over the open rows of that product. A finished list takes no more.
pub async fn scan(ctx: &Ctx, input: Scan) -> Result<Batch> {
    let handle = ctx.handle();
    let kept = head(handle, input.id.trim()).await?;
    if kept.state != "open" {
        return Err(AppError::new("stock.pick_batch_closed").on_field("id"));
    }
    let code = input.barcode.trim();
    if code.is_empty() {
        return Err(AppError::new("stock.unknown_barcode").on_field("barcode"));
    }
    let found = xlarge_module_products::published::by_sku_or_barcode(handle, code).await?;
    if found.is_empty() {
        return Err(AppError::new("stock.unknown_barcode").on_field("barcode"));
    }
    if found.len() > 1 {
        return Err(AppError::new("stock.barcode_ambiguous").on_field("barcode"));
    }
    let product = &found[0].id;
    let mut left = scan_qty(code);
    let lines = lines_of(handle, &kept.id).await?;
    let mut updates: Vec<serde_json::Value> = Vec::new();
    let mut touched = false;
    for line in lines.iter().filter(|line| &line.product == product) {
        if left <= Decimal::ZERO {
            break;
        }
        let room = line.qty - line.picked;
        if room <= Decimal::ZERO {
            continue;
        }
        let take = left.min(room);
        updates.push(serde_json::json!({
            "id": line.id,
            "picked": (line.picked + take).to_string(),
        }));
        left -= take;
        touched = true;
    }
    if !touched {
        return Err(AppError::new("stock.nothing_to_pick").on_field("barcode"));
    }
    let done = lines.iter().all(|line| {
        updates
            .iter()
            .find(|row| row["id"] == line.id)
            .and_then(|row| row["picked"].as_str())
            .and_then(|picked| Decimal::from_str_exact(picked).ok())
            .unwrap_or(line.picked)
            >= line.qty
    });
    // The version and the picked quantities move together. A list somebody
    // else finished between the read and this write changes nothing.
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $kept = (UPDATE type::record('stock_pick_batch', $id) SET
                 state = IF $done THEN 'done' ELSE state END,
                 version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE id);
             IF array::len($kept) = 0 {{
                 THROW '{{\"code\":\"stock.stale\",\"field\":\"version\"}}'
             }};
             FOR $line IN $updates {{
                 UPDATE type::record('stock_pick_batch_line', $line.id)
                 SET picked = <decimal>$line.picked;
             }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &kept.id)
        .bind("done", done)
        .bind("version", kept.version)
        .bind("updates", updates)
        .run()
        .await?;
    get(handle, &kept.id).await
}

/// Fold a wave's rows. Same product, same shelf, one row. A batch never folds.
pub fn fold(kind: &str, rows: Vec<(String, String, Decimal)>) -> Vec<(String, String, Decimal)> {
    if kind != "wave" {
        return rows;
    }
    let mut folded: BTreeMap<(String, String), Decimal> = BTreeMap::new();
    for (product, source, qty) in rows {
        *folded.entry((product, source)).or_default() += qty;
    }
    folded
        .into_iter()
        .map(|((product, source), qty)| (product, source, qty))
        .collect()
}

async fn person(handle: &Handle, id: &str) -> Result<String> {
    if id.is_empty() {
        return Err(AppError::new("stock.no_such_person").on_field("responsible"));
    }
    let user = match xlarge_platform::identity::get_by_id(handle, id).await {
        Ok(user) => user,
        Err(error) if error.code == "identity.user_not_found" => {
            return Err(AppError::not_found("stock.no_such_person").on_field("responsible"));
        }
        Err(error) => return Err(error),
    };
    if user.state == "deleted" {
        return Err(AppError::not_found("stock.no_such_person").on_field("responsible"));
    }
    Ok(user.id)
}

async fn grouped(handle: &Handle, picking: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_pick_batch_line
             WHERE pickings CONTAINS $picking AND batch.state = 'open'
             ORDER BY id LIMIT 1",
        )
        .bind(("picking", picking.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

async fn name_of(handle: &Handle, id: &str) -> Result<String> {
    // The company session cannot read `app_user`. The name is resolved on the
    // editor connection.
    match xlarge_platform::identity::get_by_id(handle, id).await {
        Ok(user) => Ok(user.name),
        Err(error) if error.code == "identity.user_not_found" => Ok(id.to_string()),
        Err(error) => Err(error),
    }
}

async fn picking_head(handle: &Handle, id: &str) -> Result<Head> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT state, source,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM type::record('stock_picking', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Head> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("stock.no_such_picking").on_field("pickings"))
}

async fn head(handle: &Handle, id: &str) -> Result<Kept> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    kind, record::id(responsible) AS responsible,
                    '' AS responsible_name, state, version,
                    vehicle ?? NONE AS vehicle, driver ?? NONE AS driver,
                    dock ?? NONE AS dock,
                    capacity_kg ?? NONE AS capacity_kg,
                    capacity_m3 ?? NONE AS capacity_m3,
                    load_kg ?? NONE AS load_kg, load_m3 ?? NONE AS load_m3
             FROM type::record('stock_pick_batch', $id) WHERE {READ_IN}",
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Kept> = response.take(0).map_err(AppError::from)?;
    let mut row =
        row.ok_or_else(|| AppError::not_found("stock.no_such_pick_batch").on_field("id"))?;
    row.responsible_name = name_of(handle, &row.responsible).await?;
    Ok(row)
}

async fn lines_of(handle: &Handle, batch: &str) -> Result<Vec<BatchLine>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position, record::id(product) AS product,
                    sku, source, qty, picked
             FROM stock_pick_batch_line
             WHERE batch = type::record('stock_pick_batch', $id)
             ORDER BY position",
        )
        .bind(("id", batch.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TOP-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.open_pick_batch",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Group transfers into one pick list for one person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Opening = xlarge_platform::wire::read(input)?;
                    out(&open(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.pick_batches",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Open pick lists, newest first",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&list(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "stock.pick_list",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One combined pick list",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    out(&get(ctx.handle(), &id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.plan_dispatch",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name the vehicle, driver and dock of a pick list, and how full the vehicle is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Plan = xlarge_platform::wire::read(input)?;
                    out(&plan(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.scan_pick",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Pick a line by scanning its barcode",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Scan = xlarge_platform::wire::read(input)?;
                    out(&scan(&ctx, input).await?)
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_code_picks_one_and_a_quantity_code_picks_that_many() {
        assert_eq!(scan_qty("8690001"), Decimal::ONE);
        assert_eq!(scan_qty("(01)08690001000018(30)4"), Decimal::from(4));
    }

    #[test]
    fn fill_is_the_load_as_a_percent_of_the_capacity() {
        assert_eq!(
            fill_pct(Decimal::from(800), Decimal::from(1000)),
            Some(Decimal::from(80))
        );
        assert_eq!(
            fill_pct(Decimal::from(1), Decimal::from(3)),
            Some(Decimal::new(3333, 2))
        );
        assert_eq!(
            fill_pct(Decimal::from(1200), Decimal::from(1000)),
            Some(Decimal::from(120))
        );
        assert!(fill_pct(Decimal::from(1), Decimal::ZERO).is_none());
        assert!(fill_pct(Decimal::from(-1), Decimal::from(10)).is_none());
    }

    #[test]
    fn a_wave_folds_one_product_on_one_shelf() {
        let folded = fold(
            "wave",
            vec![
                ("a".into(), "STOCK".into(), Decimal::from(2)),
                ("a".into(), "STOCK".into(), Decimal::ONE),
                ("b".into(), "STOCK".into(), Decimal::from(3)),
            ],
        );
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0], ("a".into(), "STOCK".into(), Decimal::from(3)));
    }
}
