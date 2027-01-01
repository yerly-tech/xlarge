use std::collections::HashMap;

use rust_decimal::{Decimal, RoundingStrategy};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    Centre, CopiedStep, NewOrder, Numbered, Order, OrderFilter, OrderRow, PartToUse,
};

use super::boms::all_centres;
use super::{ORDER_FIELDS, SERIES, a_day, bill_row, not_now, pad_places, stale};

// ─────────────────────────────── orders ──────────────────────────────

pub async fn order_row(handle: &Handle, id: &str) -> Result<OrderRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ORDER_FIELDS} FROM type::record('mfg_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<OrderRow> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("manufacturing.no_such_order"))?;
    pad_costs(&mut row);
    Ok(row)
}

fn pad_costs(row: &mut OrderRow) {
    // Restore the scale the database drops, including on pre-version-12 orders.
    let places = row.places.unwrap_or(2);
    row.materials = row.materials.map(|value| pad_places(value, places));
    row.conversion = row.conversion.map(|value| pad_places(value, places));
}

/// What the operations add: Σ minutes × rate ÷ 60, in the workspace currency. An
/// operation done counts the minutes it really took, one skipped none, one
/// never recorded its planned ones (spec 093).
pub fn operations_cost(steps: &[CopiedStep], places: u32) -> Decimal {
    let total: Decimal = steps
        .iter()
        .map(|step| {
            let minutes = match step.state.as_str() {
                "done" => step.taken.unwrap_or(step.minutes),
                "skipped" => Decimal::ZERO,
                _ => step.minutes,
            };
            minutes * step.rate / Decimal::from(60)
        })
        .sum();
    pad_places(
        total.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero),
        places,
    )
}

fn can_move(order: &OrderRow, at: usize, to: &str) -> Result<()> {
    let open = match to {
        "started" => ["confirmed", "in_progress"].contains(&order.state.as_str()),
        _ => order.state == "in_progress",
    };
    if !open {
        return Err(not_now());
    }
    let from = order.copied_steps[at - 1].state.clone();
    let allowed = matches!(
        (from.as_str(), to),
        ("planned", "started") | ("started", "done") | ("planned", "skipped")
    );
    if !allowed {
        return Err(AppError::new("manufacturing.operation_not_now").on_field("position"));
    }
    if to == "started"
        && let Some(name) = order.copied_steps[at - 1]
            .depends_on
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    {
        let ready = order
            .copied_steps
            .iter()
            .any(|step| step.name == name && matches!(step.state.as_str(), "done" | "skipped"));
        if !ready {
            return Err(AppError::new("manufacturing.step_waits").on_field("position"));
        }
    }
    Ok(())
}

/// One operation of an order started, done with the minutes it took, or
/// skipped, by its line and at the order's version; starting the first
/// starts the order (spec 093).
pub async fn on_step(ctx: &Ctx, input: crate::model::OnStep, to: &str) -> Result<Order> {
    let handle = ctx.handle();
    let order = order_row(handle, &input.id).await?;
    company::write_company(handle, Some(&order.company))?;
    if order.version != input.version {
        return Err(stale(&input.id));
    }
    let at = usize::try_from(input.position).unwrap_or(0);
    if at == 0 || at > order.copied_steps.len() {
        return Err(AppError::not_found("manufacturing.no_such_line").on_field("position"));
    }
    can_move(&order, at, to)?;
    let minutes = match to {
        "done" => Some(
            input
                .minutes
                .filter(|minutes| *minutes > Decimal::ZERO)
                .ok_or_else(|| AppError::new("manufacturing.minutes_needed").on_field("minutes"))?,
        ),
        _ => None,
    };
    handle
        .guarded(
            "LET $order = type::record('mfg_order', $id);
             LET $steps = array::map($order.copied_steps, |$s, $i| IF $i = $at THEN
                 object::extend($s, {
                     state: $to,
                     taken: IF $minutes THEN <decimal>$minutes ELSE $s.taken END,
                     by: IF $to = 'skipped' THEN $s.by ELSE $me END,
                     started_at: IF $to = 'started' THEN time::now() ELSE $s.started_at END,
                     done_at: IF $to = 'done' THEN time::now() ELSE $s.done_at END
                 }) ELSE $s END);
             LET $moved = (UPDATE $order SET copied_steps = $steps,
                 state = IF $to = 'started' AND state = 'confirmed' THEN 'in_progress' ELSE state END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("at", at - 1)
        .bind("to", to)
        .bind("minutes", minutes.map(|minutes| minutes.to_string()))
        .bind("me", ctx.principal().user.clone())
        .run()
        .await?;
    self::order(ctx, &input.id).await
}

/// Minutes the centre works on `day`. The calendar bound to the centre
/// wins; a weekday it does not work is nought. With no calendar, or where
/// attendance is not on this workspace, the centre's own minutes a day.
pub(super) async fn day_capacity(ctx: &Ctx, centre: &Centre, day: &str) -> Result<Option<i64>> {
    if ctx.workspace_has("attendance")
        && let Some(minutes) = xlarge_module_attendance::published::centre_minutes(
            ctx.handle(),
            &centre.id,
            &centre.code,
            day,
        )
        .await?
    {
        return Ok(Some(minutes));
    }
    Ok(centre.minutes_a_day)
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct BookedStep {
    centre: String,
    minutes: Decimal,
    #[serde(default)]
    state: String,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Booked {
    steps: Vec<BookedStep>,
}

/// Minutes already planned or started on this centre that day, on orders
/// that are confirmed or in progress.
pub(super) async fn booked_minutes(handle: &Handle, centre: &str, day: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT copied_steps.map(|$s| {{ centre: $s.centre, minutes: $s.minutes,
                    state: $s.state ?? 'planned' }}) AS steps
             FROM mfg_order
             WHERE planned_on = $day AND state IN ['confirmed', 'in_progress'] {READ_AND}"
        ))
        .bind(("day", day.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Booked> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .flat_map(|row| row.steps)
        .filter(|step| {
            step.centre == centre && matches!(step.state.as_str(), "planned" | "started")
        })
        .map(|step| step.minutes)
        .sum())
}

/// Each work centre's planned minutes for each of the next fourteen days,
/// from the operations not done of orders confirmed or in progress planned
/// for that day, beside the minutes it has; a day past them is over. Read
/// when asked (284).
pub async fn load(ctx: &Ctx) -> Result<Vec<crate::model::Load>> {
    let handle = ctx.handle();
    let from = ctx.today().date;
    let to = from + chrono::Duration::days(13);
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ORDER_FIELDS} FROM mfg_order
             WHERE state IN ['confirmed', 'in_progress'] AND planned_on >= $from AND planned_on <= $to {READ_AND}"
        ))
        .bind(("from", from.format("%Y-%m-%d").to_string()))
        .bind(("to", to.format("%Y-%m-%d").to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let orders: Vec<OrderRow> = response.take(0).map_err(AppError::from)?;
    let centres = all_centres(handle).await?;
    let by_code: HashMap<String, Centre> = centres
        .into_values()
        .map(|centre| (centre.code.clone(), centre))
        .collect();
    let mut rows: Vec<crate::model::Load> = Vec::new();
    for order in &orders {
        let Some(day) = order.planned_on.clone() else {
            continue;
        };
        for step in order
            .copied_steps
            .iter()
            .filter(|step| ["planned", "started"].contains(&step.state.as_str()))
        {
            match rows
                .iter_mut()
                .find(|row| row.centre == step.centre && row.day == day)
            {
                Some(row) => row.minutes += step.minutes,
                None => {
                    let capacity = match by_code.get(&step.centre) {
                        Some(centre) => day_capacity(ctx, centre, &day).await?,
                        None => None,
                    };
                    rows.push(crate::model::Load {
                        id: format!("{}:{day}", step.centre),
                        centre: step.centre.clone(),
                        centre_name: step.centre_name.clone(),
                        day: day.clone(),
                        minutes: step.minutes,
                        capacity,
                        over: false,
                    });
                }
            }
        }
    }
    for row in &mut rows {
        row.minutes = row.minutes.normalize();
        row.over = row
            .capacity
            .is_some_and(|capacity| row.minutes > Decimal::from(capacity));
    }
    rows.sort_by(|a, b| (&a.centre, &a.day).cmp(&(&b.centre, &b.day)));
    Ok(rows)
}

/// Eligibility is per record. List pages do not inspect each order's bill,
/// runs or reversal.
pub(crate) async fn order_screen(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let order = order(ctx, id).await?;
    let row = &order.row;
    let handle = ctx.handle();
    let mut value = crate::actions::out(&order)?;
    // An empty search replaces the picker's rows. Keep the form available
    // while the unsearched set has a match.
    value["mergeable"] = (order.draft && Scope::Merge(row).has_match(handle).await?).into();
    value["confirmable"] = super::confirming::confirmable(handle, row)
        .await
        .is_ok()
        .into();
    value["completable"] = super::completing::completable(handle, row)
        .await
        .is_ok()
        .into();
    value["unbuildable"] = super::unbuilding::unbuildable(handle, row)
        .await
        .is_ok()
        .into();
    for (key, to) in [
        ("startable", "started"),
        ("finishable", "done"),
        ("skippable", "skipped"),
    ] {
        let positions: Vec<_> = (1..=row.copied_steps.len())
            .filter(|at| can_move(row, *at, to).is_ok())
            .map(|at| serde_json::json!({"number":at,"label":format!("#{at} {}", row.copied_steps[at - 1].name)}))
            .collect();
        value[key] = serde_json::json!(positions);
    }
    Ok(value)
}

/// An order, its copy, and for each component kept by batch the batches on
/// its shelf, the earliest to expire first.
pub async fn order(ctx: &Ctx, id: &str) -> Result<Order> {
    let handle = ctx.handle();
    let day = super::today(ctx);
    let row = order_row(handle, id).await?;
    let mut parts = Vec::new();
    for (at, part) in row.copied_parts.iter().enumerate() {
        let on_shelf =
            xlarge_module_stock::published::batches_on(handle, &part.sku, &row.shelf, &day).await?;
        let by_batch = !on_shelf.is_empty();
        let batches = on_shelf
            .into_iter()
            .map(|batch| match batch.expires_on {
                Some(day) => format!("{} ({}, {day})", batch.code, batch.qty.normalize()),
                None => format!("{} ({})", batch.code, batch.qty.normalize()),
            })
            .collect::<Vec<_>>()
            .join("; ");
        parts.push(PartToUse {
            position: at + 1,
            part: part.clone(),
            by_batch,
            batches,
        });
    }
    Ok(Order {
        said: None,
        draft: row.state == "draft",
        confirmed: row.state == "confirmed",
        in_progress: row.state == "in_progress",
        open: ["draft", "confirmed", "in_progress"].contains(&row.state.as_str()),
        done: row.state == "done",
        operations_cost: match row.conversion {
            Some(cost) => cost,
            None => operations_cost(
                &row.copied_steps,
                xlarge_platform::money::base_places(ctx, xlarge_module_stock::published::places_of)
                    .await?,
            ),
        },
        steps: row
            .copied_steps
            .iter()
            .enumerate()
            .map(|(at, step)| Numbered {
                position: at + 1,
                line: step.clone(),
            })
            .collect(),
        parts,
        row,
    })
}

pub async fn orders(handle: &Handle, page: Page, filter: OrderFilter) -> Result<Listing<OrderRow>> {
    orders_for(handle, page, filter, None, None).await
}

/// The same selection, for the picker or restricted to one candidate by
/// the write. A draft cannot name itself, even when all other values match.
pub(crate) enum Scope<'a> {
    Merge(&'a OrderRow),
    Run(&'a Centre),
}

impl Scope<'_> {
    pub(crate) async fn has_match(self, handle: &Handle) -> Result<bool> {
        let page = Page {
            limit: Some(1),
            ..Default::default()
        };
        Ok(
            !orders_for(handle, page, OrderFilter::default(), Some(self), None)
                .await?
                .rows
                .is_empty(),
        )
    }
}

pub(crate) async fn orders_for(
    handle: &Handle,
    page: Page,
    filter: OrderFilter,
    scope: Option<Scope<'_>>,
    candidate: Option<&str>,
) -> Result<Listing<OrderRow>> {
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(id) = candidate {
        conditions.push("id = type::record('mfg_order',$candidate)");
        binds.push(("candidate", serde_json::json!(id)));
    }
    match scope {
        Some(Scope::Merge(order)) => {
            conditions.push("$draft AND state = 'draft' AND id != type::record('mfg_order',$source_id) AND bill = type::record('mfg_bill',$source_bill) AND shelf = $source_shelf");
            binds.extend([
                ("draft", serde_json::json!(order.state == "draft")),
                ("source_id", serde_json::json!(order.id)),
                ("source_bill", serde_json::json!(order.bill)),
                ("source_shelf", serde_json::json!(order.shelf)),
            ]);
        }
        Some(Scope::Run(centre)) => {
            conditions.push("state = $running AND record::id(company ?? company:the) = $centre_company AND $centre_code IN copied_steps.centre");
            binds.push(("running", serde_json::json!(crate::floor::RUNNING_ORDER)));
            binds.extend([
                ("centre_company", serde_json::json!(centre.company)),
                ("centre_code", serde_json::json!(centre.code)),
            ]);
        }
        None => {}
    }
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push("(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(sku) CONTAINS fn::fold_key($query))");
    }
    let mut orders = xlarge_platform::page::read_editor(
        handle,
        xlarge_platform::page::Source {
            table: "mfg_order",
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
    for row in &mut orders.rows {
        pad_costs(row);
    }
    Ok(orders)
}

async fn the_series(handle: &Handle, key: &str) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: "URT-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

fn active_bill(bill: &crate::model::BillRow) -> Result<()> {
    if !bill.active {
        return Err(AppError::new("manufacturing.bill_inactive").on_field("bill"));
    }
    Ok(())
}

pub(crate) async fn can_make(handle: &Handle, bill: &crate::model::BillRow) -> Result<bool> {
    Ok(active_bill(bill).is_ok()
        && xlarge_module_stock::published::first_shelf_in_company(handle, &bill.company)
            .await?
            .is_some())
}

/// An order to make so many by a bill, a draft (308), its product the
/// bill's (315), numbered.
pub async fn make(ctx: &Ctx, input: NewOrder) -> Result<OrderRow> {
    let handle = ctx.handle();
    let bill = bill_row(handle, &input.bill)
        .await
        .map_err(|err| err.on_field("bill"))?;
    let company_id = company::write_company(handle, Some(&bill.company))?;
    active_bill(&bill)?;
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("manufacturing.bad_qty").on_field("qty"));
    }
    let shelf = match tidy(input.shelf) {
        Some(code) => xlarge_module_stock::published::shelf_in_company(handle, &code, &company_id)
            .await?
            .ok_or_else(|| AppError::not_found("manufacturing.no_such_shelf").on_field("shelf"))?,
        None => xlarge_module_stock::published::first_shelf_in_company(handle, &company_id)
            .await?
            .ok_or_else(|| AppError::new("manufacturing.no_shelf").on_field("shelf"))?,
    };
    let series_key = company::series_key(SERIES, &company_id);
    the_series(handle, &series_key).await?;
    let planned_on = a_day(input.planned_on, "plannedOn")?;
    let period = planned_on.as_deref().unwrap_or(&ctx.today().to_string())[..4].to_owned();
    let take = series::taking(&series_key, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, &series_key, &period, async {
        handle
            .conn()
            .query(
                "SELECT VALUE code FROM mfg_order
             WHERE company = type::record('company', $company)",
            )
            .bind(("company", company_id.clone()))
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('mfg_order', $id) SET company = type::record('company', $company),
                 code = $code,
                 bill = type::record('mfg_bill', $bill), product = type::record('product', $product),
                 sku = $sku, qty = <decimal>$qty, planned_on = $planned_on ?? NONE,
                 shelf = $shelf, note = $note ?? NONE;"
        ))
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("bill", &bill.id)
        .bind("product", &bill.product)
        .bind("sku", &bill.sku)
        .bind("qty", input.qty.to_string())
        .bind("planned_on", planned_on)
        .bind("shelf", shelf)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    drop(_one_at_a_time);
    order_row(handle, &id).await
}
