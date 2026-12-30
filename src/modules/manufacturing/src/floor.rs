//! The shop floor (spec 116): runs of an order on a work centre, the
//! centre's state from moment to moment, OEE read from both, and what down
//! time and scrap cost by reason.
//!
//! A centre has one open run at most: starting writes the centre's own row
//! (its `open_run`), in the same transaction as the run, only where none is
//! open, so two starts at once meet on that record and one is left (`just
//! rehearse runs`). The state log is append-only: each change a row of the
//! server's instant, the centre's state now its last row; a run's start writes
//! running and its stop idle.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc, Weekday};
use rust_decimal::{Decimal, RoundingStrategy};
use surrealdb::types::SurrealValue;
use xlarge_platform::clock::LocalDay;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{
    Floor, FloorRow, Keeping, KeptHere, NewReason, Oee, OeeRow, Pareto, ParetoRow, Reason, Run,
    Scrapped, Starting, StateChange, StateRow, Stopping,
};

pub const STATES: [&str; 3] = ["running", "idle", "down"];
pub const REASON_KINDS: [&str; 2] = ["downtime", "scrap"];

/// The reasons every workspace starts with, by kind and key.
pub const SOWN: [(&str, &str); 5] = [
    ("downtime", "setup"),
    ("downtime", "breakdown"),
    ("downtime", "no_material"),
    ("scrap", "damaged"),
    ("scrap", "out_of_spec"),
];

const REASON_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, kind, name, archived, position";

const RUN_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(of_order) AS order, of_order.code AS order_code, \
     of_order.sku AS sku, record::id(centre) AS centre, centre.code AS centre_code, started_at, \
     stopped_at, good, scrap.map(|$s| { reason: record::id($s.reason), reason_name: '', \
     qty: $s.qty }) AS scrap, by.email AS by, version";

const STATE_FIELDS: &str = "record::id(id) AS id, record::id(centre) AS centre, state, \
     IF reason = NONE THEN NONE ELSE record::id(reason) END AS reason, \
     IF reason = NONE THEN NONE ELSE reason.name END AS reason_name, at, by.email AS by";

/// The five, each only where it is not there yet.
pub async fn sow(handle: &Handle) -> Result<usize> {
    let company_id = company::write_company(handle, None)?;
    let sown: Vec<serde_json::Value> = SOWN
        .iter()
        .enumerate()
        .map(|(at, (kind, key))| {
            let id = if company_id == xlarge_platform::identity::DEFAULT_COMPANY {
                (*key).to_string()
            } else {
                format!("{company_id}_{key}")
            };
            serde_json::json!({
                "key": id,
                "kind": kind,
                "name": format!("manufacturing.reason.{key}"),
                "position": at + 1,
            })
        })
        .collect();
    handle
        .guarded(
            "FOR $one IN $sown {
                 IF !record::exists(type::record('mfg_reason', $one.key)) {
                     CREATE type::record('mfg_reason', $one.key) SET company = type::record('company', $company),
                         kind = $one.kind, name = $one.name, position = $one.position;
                 };
             };",
        )
        .bind("sown", sown)
        .bind("company", &company_id)
        .run()
        .await?;
    Ok(SOWN.len())
}

// ─────────────────────────────── reasons ───────────────────────────────

pub async fn reasons(handle: &Handle, kind: Option<&str>) -> Result<Vec<Reason>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REASON_FIELDS} FROM mfg_reason
                 WHERE (($kind ?? NONE) = NONE OR kind = $kind) {READ_AND}
                 ORDER BY kind, archived, position, name"
        ))
        .bind(("kind", kind.map(str::to_string)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn a_reason(handle: &Handle, named: &str, kind: &str, field: &str) -> Result<String> {
    let named = named.trim().trim_start_matches("mfg_reason:");
    let found = reasons(handle, Some(kind))
        .await?
        .into_iter()
        .find(|reason| reason.id == named || reason.name.eq_ignore_ascii_case(named));
    match found {
        Some(reason) if !reason.archived => Ok(reason.id),
        Some(_) => Err(AppError::new("manufacturing.reason_archived").on_field(field)),
        None => Err(AppError::not_found("manufacturing.no_such_reason")
            .with("reason", named)
            .on_field(field)),
    }
}

pub async fn add_reason(handle: &Handle, input: NewReason) -> Result<Vec<Reason>> {
    let company_id = company::write_company(handle, None)?;
    if !REASON_KINDS.contains(&input.kind.as_str()) {
        return Err(AppError::new("manufacturing.bad_reason_kind").on_field("kind"));
    }
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("manufacturing.name_needed").on_field("name"))?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM mfg_reason WHERE kind = $kind AND name = $name
                 AND company = type::record('company', $company)) > 0 {
                 THROW '{\"code\":\"manufacturing.reason_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('mfg_reason', $id) SET company = type::record('company', $company),
                 kind = $kind, name = $name,
                 position = 100 + array::len(SELECT VALUE id FROM mfg_reason
                     WHERE company = type::record('company', $company));",
        )
        .bind("id", ids::new_id())
        .bind("company", &company_id)
        .bind("kind", &input.kind)
        .bind("name", name)
        .run()
        .await?;
    reasons(handle, None).await
}

pub async fn archive_reason(handle: &Handle, id: &str) -> Result<Vec<Reason>> {
    let id = id.trim().trim_start_matches("mfg_reason:");
    let reason = reasons(handle, None)
        .await?
        .into_iter()
        .find(|reason| reason.id == id)
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_reason"))?;
    company::write_company(handle, Some(&reason.company))?;
    handle
        .guarded(
            "UPDATE type::record('mfg_reason', $id) SET archived = true WHERE archived = false;",
        )
        .bind("id", id.trim().trim_start_matches("mfg_reason:"))
        .run()
        .await?;
    reasons(handle, None).await
}

// ───────────────────────────── the state log ─────────────────────────────

async fn states_between(
    handle: &Handle,
    centre: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<StateRow>> {
    // The row in force at `from` is the last one before it, so it is read too.
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {STATE_FIELDS} FROM mfg_state
                 WHERE centre = type::record('mfg_centre', $centre) AND at_ns < time::nano(<datetime> $from) {READ_AND}
                 ORDER BY at DESC LIMIT 1;
             SELECT {STATE_FIELDS} FROM mfg_state
                 WHERE centre = type::record('mfg_centre', $centre)
                   AND at_ns >= time::nano(<datetime> $from) AND at_ns < time::nano(<datetime> $to) {READ_AND}
                 ORDER BY at;"
        ))
        .bind(("centre", centre.to_string()))
        .bind(("from", from))
        .bind(("to", to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let before: Vec<StateRow> = found.take(0).map_err(AppError::from)?;
    let within: Vec<StateRow> = found.take(1).map_err(AppError::from)?;
    Ok(before.into_iter().chain(within).collect())
}

/// Minutes in each state, and down minutes by reason, between two instants.
fn minutes_in(
    rows: &[StateRow],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> (BTreeMap<String, i64>, BTreeMap<String, (String, i64)>) {
    let mut by_state: BTreeMap<String, i64> = BTreeMap::new();
    let mut by_reason: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for (at, row) in rows.iter().enumerate() {
        let start = row.at.max(from);
        let end = rows.get(at + 1).map_or(to, |next| next.at).min(to);
        if end <= start {
            continue;
        }
        let minutes = (end - start).num_seconds() / 60;
        *by_state.entry(row.state.clone()).or_default() += minutes;
        if row.state == "down"
            && let Some(reason) = &row.reason
        {
            let entry = by_reason
                .entry(reason.clone())
                .or_insert_with(|| (row.reason_name.clone().unwrap_or_default(), 0));
            entry.1 += minutes;
        }
    }
    (by_state, by_reason)
}

pub async fn state_now(handle: &Handle, centre: &str) -> Result<Option<StateRow>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {STATE_FIELDS} FROM mfg_state WHERE centre = type::record('mfg_centre', $centre) {READ_AND}
                 ORDER BY at DESC LIMIT 1"
        ))
        .bind(("centre", centre.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StateRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The statement that writes one state row, for a body of this module's.
const STATE_ROW: &str = "CREATE mfg_state SET company = type::record('company', $company),
     centre = type::record('mfg_centre', $centre),
     state = $state, reason = IF ($reason ?? NONE) = NONE THEN NONE
         ELSE type::record('mfg_reason', $reason) END,
     at = time::now(), by = type::record('app_user', $me)";

/// A centre's state changed by hand: down with a reason, idle, running.
pub async fn set_state(ctx: &Ctx, change: StateChange) -> Result<Floor> {
    let handle = ctx.handle();
    let centre = crate::making::centre(handle, change.centre.trim()).await?;
    company::write_company(handle, Some(&centre.company))?;
    if !STATES.contains(&change.state.as_str()) {
        return Err(AppError::new("manufacturing.bad_state").on_field("state"));
    }
    let reason = match (change.state.as_str(), tidy(change.reason)) {
        ("down", Some(reason)) => Some(a_reason(handle, &reason, "downtime", "reason").await?),
        ("down", None) => {
            return Err(AppError::new("manufacturing.reason_needed").on_field("reason"));
        }
        _ => None,
    };
    handle
        .guarded(format!("{STATE_ROW};"))
        .bind("centre", &centre.id)
        .bind("company", &centre.company)
        .bind("state", &change.state)
        .bind("reason", reason)
        .bind("me", ctx.actor())
        .run()
        .await?;
    floor(ctx, &centre.id).await
}

// ──────────────────────────────── runs ────────────────────────────────

/// The reasons' names, by id: read once, rather than through each run's
/// scrap.
async fn reason_names(handle: &Handle) -> Result<BTreeMap<String, String>> {
    Ok(reasons(handle, None)
        .await?
        .into_iter()
        .map(|reason| (reason.id, reason.name))
        .collect())
}

async fn named(handle: &Handle, mut runs: Vec<Run>) -> Result<Vec<Run>> {
    let names = reason_names(handle).await?;
    for run in &mut runs {
        for line in &mut run.scrap {
            line.reason_name = names.get(&line.reason).cloned().unwrap_or_default();
        }
    }
    Ok(runs)
}

pub async fn run_row(handle: &Handle, id: &str) -> Result<Run> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM type::record('mfg_run', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<Run> = found.take(0).map_err(AppError::from)?;
    let one = one.ok_or_else(|| AppError::not_found("manufacturing.no_such_run").with("id", id))?;
    Ok(named(handle, vec![one]).await?.remove(0))
}

async fn open_run_of(handle: &Handle, centre: &str) -> Result<Option<Run>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM mfg_run
                 WHERE centre = type::record('mfg_centre', $centre) AND stopped_at = NONE {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("centre", centre.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Run> = found.take(0).map_err(AppError::from)?;
    Ok(named(handle, rows).await?.into_iter().next())
}

pub(crate) const RUNNING_ORDER: &str = "in_progress";

/// A run of an order in progress on one of its operations' centres: the
/// centre's one open run, written on its own row, and running from now.
pub async fn start(ctx: &Ctx, input: Starting) -> Result<Floor> {
    let handle = ctx.handle();
    let centre = crate::making::centre(handle, input.centre.trim()).await?;
    let order = crate::making::order_row(handle, input.order.trim()).await?;
    company::write_company(handle, Some(&order.company))?;
    if centre.company != order.company {
        return Err(AppError::forbidden("manufacturing.company_mismatch").on_field("centre"));
    }
    if order.state != RUNNING_ORDER {
        return Err(AppError::new("manufacturing.order_not_in_progress").on_field("order"));
    }
    if crate::making::orders_for(
        handle,
        Default::default(),
        Default::default(),
        Some(crate::making::Scope::Run(&centre)),
        Some(&order.id),
    )
    .await?
    .rows
    .is_empty()
    {
        return Err(AppError::new("manufacturing.not_its_centre").on_field("centre"));
    }
    let id = ids::new_id();
    handle
        .guarded(format!(
            "LET $taken = (UPDATE type::record('mfg_centre', $centre) SET open_run = type::record('mfg_run', $id),
                 version = version + 1 WHERE open_run = NONE RETURN VALUE id);
             IF array::len($taken) = 0 {{
                 THROW '{{\"code\":\"manufacturing.run_open\",\"field\":\"centre\"}}'
             }};
             CREATE type::record('mfg_run', $id) SET company = type::record('company', $company),
                 of_order = type::record('mfg_order', $order),
                 centre = type::record('mfg_centre', $centre), started_at = time::now(),
                 by = type::record('app_user', $me);
             {STATE_ROW};"
        ))
        .bind("id", &id)
        .bind("centre", &centre.id)
        .bind("company", &centre.company)
        .bind("order", &order.id)
        .bind("me", ctx.actor())
        .bind("state", "running")
        .bind("reason", None::<String>)
        .run()
        .await?;
    floor(ctx, &centre.id).await
}

/// The centre's open run stopped with what it made and what it scrapped by
/// reason; its counts added to its order's, the centre idle and free.
pub async fn stop(ctx: &Ctx, input: Stopping) -> Result<Floor> {
    let handle = ctx.handle();
    let centre = crate::making::centre(handle, input.centre.trim()).await?;
    let run = open_run_of(handle, &centre.id)
        .await?
        .ok_or_else(|| AppError::new("manufacturing.no_open_run").on_field("centre"))?;
    company::write_company(handle, Some(&run.company))?;
    if run.company != centre.company {
        return Err(AppError::forbidden("manufacturing.company_mismatch").on_field("centre"));
    }
    if input.good < Decimal::ZERO {
        return Err(AppError::new("manufacturing.bad_count").on_field("good"));
    }
    let mut scrap: Vec<serde_json::Value> = Vec::new();
    let mut scrapped = Decimal::ZERO;
    let mut lines: Vec<Scrapped> = input.scrap.clone();
    if let (Some(qty), Some(reason)) = (input.scrap_qty, tidy(input.scrap_reason.clone())) {
        lines.push(Scrapped { reason, qty });
    }
    for line in lines {
        if line.qty <= Decimal::ZERO {
            return Err(AppError::new("manufacturing.bad_count").on_field("scrapQty"));
        }
        let reason = a_reason(handle, &line.reason, "scrap", "scrapReason").await?;
        scrapped += line.qty;
        scrap.push(serde_json::json!({ "reason": reason, "qty": line.qty.to_string() }));
    }
    handle
        .guarded(format!(
            "LET $freed = (UPDATE type::record('mfg_centre', $centre) SET open_run = NONE,
                 version = version + 1 WHERE open_run = type::record('mfg_run', $run) RETURN VALUE id);
             IF array::len($freed) = 0 {{
                 THROW '{{\"code\":\"manufacturing.no_open_run\",\"field\":\"centre\"}}'
             }};
             UPDATE type::record('mfg_run', $run) SET stopped_at = time::now(),
                 good = <decimal> $good,
                 scrap = $scrap.map(|$s| {{ reason: type::record('mfg_reason', $s.reason), qty: <decimal> $s.qty }}),
                 version = version + 1;
             UPDATE type::record('mfg_order', $order) SET
                 runs_good = (runs_good ?? 0dec) + <decimal> $good,
                 runs_scrap = (runs_scrap ?? 0dec) + <decimal> $scrapped,
                 version = version + 1;
             {STATE_ROW};"
        ))
        .bind("centre", &centre.id)
        .bind("company", &centre.company)
        .bind("run", &run.id)
        .bind("order", &run.order)
        .bind("good", input.good.to_string())
        .bind("scrap", scrap)
        .bind("scrapped", scrapped.to_string())
        .bind("me", ctx.actor())
        .bind("state", "idle")
        .bind("reason", None::<String>)
        .run()
        .await?;
    floor(ctx, &centre.id).await
}

/// A centre's floor: its state now, its open run, today's states and its
/// last runs.
pub async fn floor(ctx: &Ctx, centre: &str) -> Result<Floor> {
    let handle = ctx.handle();
    let centre = crate::making::centre(handle, centre.trim()).await?;
    let now = state_now(handle, &centre.id).await?;
    let open = open_run_of(handle, &centre.id).await?;
    let today = ctx.today();
    let states = states_between(
        handle,
        &centre.id,
        today.starts_at(),
        ctx.now() + Duration::seconds(1),
    )
    .await?
    .into_iter()
    .rev()
    .collect();
    let (xl_open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM mfg_run WHERE centre = type::record('mfg_centre', $centre) {READ_AND}
                 ORDER BY started_at DESC LIMIT 20"
        ))
        .bind(("centre", centre.id.clone()))
        .bind(("xl_open", xl_open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let runs: Vec<Run> = named(handle, found.take(0).map_err(AppError::from)?).await?;
    let state = now
        .as_ref()
        .map_or_else(|| "idle".to_string(), |now| now.state.clone());
    let mut equipment = Vec::new();
    if ctx.workspace_has("equipment") {
        for id in kept_ids(handle, &centre.id).await? {
            if let Some(found) = xlarge_module_equipment::published::by_id(handle, &id).await? {
                equipment.push(KeptHere {
                    id: found.id,
                    code: found.code,
                    name: xlarge_module_equipment::published::centre_label(
                        ctx,
                        found.name,
                        found.archived,
                    ),
                });
            }
        }
    }
    Ok(Floor {
        equipment,
        reason_now: now.and_then(|now| now.reason_name),
        running: state == "running",
        open: open.is_some(),
        open_run: open,
        state,
        id: centre.id,
        code: centre.code,
        name: centre.name,
        states,
        runs,
    })
}

pub(crate) async fn screen(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let current = floor(ctx, id).await?;
    let mut data = crate::actions::out(&current)?;
    data["canStart"] = if current.open {
        false
    } else {
        let centre = crate::making::centre(ctx.handle(), &current.id).await?;
        crate::making::Scope::Run(&centre)
            .has_match(ctx.handle())
            .await?
    }
    .into();
    data["canKeep"] = ctx.workspace_has("equipment").into();
    Ok(data)
}

/// Mount the equipment picker in a host that offers both modules.
pub fn wire_equipment() {
    xlarge_module_equipment::published::wire_kept_at(|ctx, id| {
        Box::pin(async move {
            if !ctx.workspace_has("manufacturing")
                || !xlarge_platform::permission::allows_for(ctx.principal(), "manufacturing.read")
            {
                return Ok(None);
            }
            let centre = crate::making::centre(ctx.handle(), id).await?;
            Ok(Some(kept_ids(ctx.handle(), &centre.id).await?))
        })
    });
}

async fn kept_ids(handle: &Handle, centre: &str) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE equipment FROM type::record('mfg_centre', $centre) WHERE {READ_IN}"
        ))
        .bind(("centre", centre.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<String>> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().unwrap_or_default())
}

/// A piece of equipment kept at a centre, or taken from it (767): its link
/// kept on the centre until it is taken off, whatever else of the centre
/// changes.
pub async fn keep_equipment(ctx: &Ctx, input: Keeping, keep: bool) -> Result<Floor> {
    let handle = ctx.handle();
    if !ctx.workspace_has("equipment") {
        return Err(AppError::new("manufacturing.no_equipment").on_field("equipment"));
    }
    let centre = crate::making::centre(handle, input.id.trim()).await?;
    company::write_company(handle, Some(&centre.company))?;
    let named = input.equipment.trim().to_string();
    let found = match xlarge_module_equipment::published::by_code(handle, &named).await? {
        Some(found) => Some(found),
        None => xlarge_module_equipment::published::by_id(handle, &named).await?,
    };
    let found = found.ok_or_else(|| {
        AppError::not_found("manufacturing.no_such_equipment")
            .with("code", &named)
            .on_field("equipment")
    })?;
    let kept = kept_ids(handle, &centre.id).await?;
    if keep && kept.contains(&found.id) {
        return Err(AppError::new("manufacturing.kept_already").on_field("equipment"));
    }
    if !keep && !kept.contains(&found.id) {
        return Err(AppError::new("manufacturing.not_kept_here").on_field("equipment"));
    }
    handle
        .guarded(
            "UPDATE type::record('mfg_centre', $centre) SET
                 equipment = IF $keep THEN array::union(equipment ?? [], [$equipment])
                     ELSE array::complement(equipment ?? [], [$equipment]) END,
                 version = version + 1;",
        )
        .bind("centre", &centre.id)
        .bind("keep", keep)
        .bind("equipment", &found.id)
        .run()
        .await?;
    floor(ctx, &centre.id).await
}

/// Every centre in use with its state now and whether a run is open.
pub async fn floors(ctx: &Ctx) -> Result<Vec<FloorRow>> {
    let handle = ctx.handle();
    let centres = crate::making::centres(
        handle,
        xlarge_platform::page::Page {
            cursor: None,
            limit: Some(200),
            query: None,
        },
    )
    .await?;
    let mut rows = Vec::new();
    for centre in centres.rows.into_iter().filter(|centre| centre.active) {
        let now = state_now(handle, &centre.id).await?;
        let open = open_run_of(handle, &centre.id).await?;
        rows.push(FloorRow {
            state: now
                .as_ref()
                .map_or_else(|| "idle".to_string(), |now| now.state.clone()),
            reason_name: now.and_then(|now| now.reason_name),
            order_code: open.map(|run| run.order_code),
            id: centre.id,
            code: centre.code,
            name: centre.name,
        });
    }
    Ok(rows)
}

// ───────────────────────────── OEE and Pareto ─────────────────────────────

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("manufacturing.bad_day").on_field(field))
}

/// The period asked, today where none; at most 92 days.
fn period(ctx: &Ctx, from: Option<String>, to: Option<String>) -> Result<(NaiveDate, NaiveDate)> {
    let today = ctx.today().date;
    let from = match tidy(from) {
        Some(day) => a_day(&day, "from")?,
        None => today,
    };
    let to = match tidy(to) {
        Some(day) => a_day(&day, "to")?,
        None => from.max(today),
    };
    if to < from || (to - from).num_days() > 92 {
        return Err(AppError::new("manufacturing.bad_period").on_field("to"));
    }
    Ok((from, to))
}

fn working_days(from: NaiveDate, to: NaiveDate) -> i64 {
    let mut day = from;
    let mut count = 0;
    while day <= to {
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            count += 1;
        }
        day += Duration::days(1);
    }
    count
}

fn four(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero)
}

/// A ratio unrounded: the product of three is taken before any of them is
/// rounded, so 400/480 × 1 × 0.95 is 79.17 %, not 79.16.
fn raw(top: Decimal, bottom: Decimal) -> Decimal {
    if bottom <= Decimal::ZERO {
        Decimal::ZERO
    } else {
        top / bottom
    }
}

fn instants(ctx: &Ctx, from: NaiveDate, to: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    let timezone = ctx.timezone().to_string();
    let start = LocalDay {
        date: from,
        timezone: timezone.clone(),
    }
    .starts_at();
    let end = LocalDay { date: to, timezone }.ends_at();
    (start, end.min(ctx.now()).max(start))
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Counted {
    centre: String,
    good: Decimal,
    scrap: Vec<CountedScrap>,
    qty: Decimal,
    steps: Vec<CountedStep>,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CountedScrap {
    reason: String,
    reason_name: String,
    qty: Decimal,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CountedStep {
    centre: String,
    minutes: Decimal,
}

async fn runs_stopped(
    handle: &Handle,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<Counted>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT centre.code AS centre, good ?? 0dec AS good,
                    (scrap ?? []).map(|$s| {{ reason: record::id($s.reason), reason_name: '', qty: $s.qty }}) AS scrap,
                    of_order.qty AS qty,
                    of_order.copied_steps.map(|$s| {{ centre: $s.centre, minutes: $s.minutes }}) AS steps
                 FROM mfg_run
                 WHERE stopped_ns != NONE AND stopped_ns >= time::nano(<datetime> $from) AND stopped_ns < time::nano(<datetime> $to) {READ_AND}"
        ))
        .bind(("from", from))
        .bind(("to", to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Counted> = found.take(0).map_err(AppError::from)?;
    let names = reason_names(handle).await?;
    for row in &mut rows {
        for line in &mut row.scrap {
            line.reason_name = names.get(&line.reason).cloned().unwrap_or_default();
        }
    }
    Ok(rows)
}

/// OEE by centre for a period: availability, performance and quality, each
/// to four places, and their product as a percentage.
pub async fn oee(ctx: &Ctx, from: Option<String>, to: Option<String>) -> Result<Oee> {
    let handle = ctx.handle();
    let (from_day, to_day) = period(ctx, from, to)?;
    let (start, end) = instants(ctx, from_day, to_day);
    let days = working_days(from_day, to_day);
    let runs = runs_stopped(handle, start, end).await?;
    let centres = crate::making::centres(
        handle,
        xlarge_platform::page::Page {
            cursor: None,
            limit: Some(200),
            query: None,
        },
    )
    .await?;
    let mut rows = Vec::new();
    for centre in centres.rows.into_iter().filter(|centre| centre.active) {
        let states = states_between(handle, &centre.id, start, end).await?;
        let (by_state, _) = minutes_in(&states, start, end);
        let running = *by_state.get("running").unwrap_or(&0);
        let planned = centre.minutes_a_day.unwrap_or(0) * days;
        let mut good = Decimal::ZERO;
        let mut scrap = Decimal::ZERO;
        let mut ideal = Decimal::ZERO;
        for run in runs.iter().filter(|run| run.centre == centre.code) {
            let scrapped: Decimal = run.scrap.iter().map(|line| line.qty).sum();
            good += run.good;
            scrap += scrapped;
            let minutes: Decimal = run
                .steps
                .iter()
                .filter(|step| step.centre == centre.code)
                .map(|step| step.minutes)
                .sum();
            if run.qty > Decimal::ZERO {
                ideal += (run.good + scrapped) * minutes / run.qty;
            }
        }
        if planned == 0 && running == 0 && good + scrap == Decimal::ZERO {
            continue;
        }
        let availability = raw(Decimal::from(running), Decimal::from(planned));
        let performance = raw(ideal, Decimal::from(running));
        let quality = raw(good, good + scrap);
        let oee = (availability * performance * quality * Decimal::ONE_HUNDRED)
            .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        let (availability, performance, quality) =
            (four(availability), four(performance), four(quality));
        rows.push(OeeRow {
            centre: centre.id,
            code: centre.code,
            name: centre.name,
            planned,
            running,
            good,
            scrap,
            availability,
            performance,
            quality,
            oee,
        });
    }
    Ok(Oee {
        from: from_day.format("%Y-%m-%d").to_string(),
        to: to_day.format("%Y-%m-%d").to_string(),
        rows,
    })
}

/// What down time and scrap cost by reason for a period, largest first, with
/// the running share.
pub async fn pareto(ctx: &Ctx, from: Option<String>, to: Option<String>) -> Result<Pareto> {
    let handle = ctx.handle();
    let (from_day, to_day) = period(ctx, from, to)?;
    let (start, end) = instants(ctx, from_day, to_day);
    let centres = crate::making::centres(
        handle,
        xlarge_platform::page::Page {
            cursor: None,
            limit: Some(200),
            query: None,
        },
    )
    .await?;
    let mut down: BTreeMap<String, (String, Decimal)> = BTreeMap::new();
    for centre in &centres.rows {
        let states = states_between(handle, &centre.id, start, end).await?;
        let (_, by_reason) = minutes_in(&states, start, end);
        for (reason, (name, minutes)) in by_reason {
            let entry = down.entry(reason).or_insert_with(|| (name, Decimal::ZERO));
            entry.1 += Decimal::from(minutes);
        }
    }
    let mut scrapped: BTreeMap<String, (String, Decimal)> = BTreeMap::new();
    for run in runs_stopped(handle, start, end).await? {
        for line in run.scrap {
            let entry = scrapped
                .entry(line.reason)
                .or_insert_with(|| (line.reason_name, Decimal::ZERO));
            entry.1 += line.qty;
        }
    }
    Ok(Pareto {
        from: from_day.format("%Y-%m-%d").to_string(),
        to: to_day.format("%Y-%m-%d").to_string(),
        downtime: ranked(down),
        scrap: ranked(scrapped),
    })
}

fn ranked(counts: BTreeMap<String, (String, Decimal)>) -> Vec<ParetoRow> {
    let mut rows: Vec<(String, String, Decimal)> = counts
        .into_iter()
        .map(|(reason, (name, amount))| (reason, name, amount))
        .collect();
    rows.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    let total: Decimal = rows.iter().map(|row| row.2).sum();
    let mut so_far = Decimal::ZERO;
    rows.into_iter()
        .map(|(reason, name, amount)| {
            so_far += amount;
            ParetoRow {
                reason,
                name,
                amount,
                share: if total > Decimal::ZERO {
                    (so_far * Decimal::ONE_HUNDRED / total)
                        .round_dp_with_strategy(1, RoundingStrategy::MidpointAwayFromZero)
                } else {
                    Decimal::ZERO
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .expect("an instant")
            .with_timezone(&Utc)
    }

    fn row(state: &str, reason: Option<&str>, when: &str) -> StateRow {
        StateRow {
            id: when.into(),
            centre: "c".into(),
            state: state.into(),
            reason: reason.map(str::to_string),
            reason_name: reason.map(str::to_string),
            at: at(when),
            by: "x".into(),
        }
    }

    #[test]
    fn minutes_are_clipped_to_the_period_and_down_time_counted_by_reason() {
        let rows = [
            row("idle", None, "2026-10-13T20:00:00Z"),
            row("running", None, "2026-10-14T06:00:00Z"),
            row("down", Some("breakdown"), "2026-10-14T08:00:00Z"),
            row("running", None, "2026-10-14T08:30:00Z"),
            row("idle", None, "2026-10-14T13:00:00Z"),
        ];
        let (by_state, by_reason) = minutes_in(
            &rows,
            at("2026-10-14T00:00:00Z"),
            at("2026-10-15T00:00:00Z"),
        );
        assert_eq!(by_state.get("running"), Some(&(120 + 270)));
        assert_eq!(by_state.get("down"), Some(&30));
        assert_eq!(by_reason.get("breakdown").map(|r| r.1), Some(30));
        assert_eq!(by_state.get("idle"), Some(&(360 + 660)));
        assert_eq!(
            working_days(
                a_day("2026-10-12", "f").expect("a day"),
                a_day("2026-10-18", "t").expect("a day")
            ),
            5
        );
        assert_eq!(
            four(raw(Decimal::from(400), Decimal::from(480))),
            Decimal::new(8333, 4)
        );
    }

    /// `mfg_state_centre` ranges `at_ns`. The row on the whole millisecond is
    /// the one in force at the bound; the row 500µs later is inside the
    /// window (ADR 0043).
    #[tokio::test]
    async fn a_state_on_a_whole_millisecond_is_inside_the_range() {
        use xlarge_platform::db::{Db, TenantId};
        use xlarge_platform::identity::{self, NewUser, Role};
        use xlarge_platform::tenant::{self, NewTenant};

        let db = Db::in_memory().await.expect("a database");
        tenant::create(
            &db,
            NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await
        .expect("a tenant");
        let handle = db
            .tenant(&TenantId::parse("acme").expect("a key"))
            .await
            .expect("a handle");
        identity::migrate(&handle).await.expect("identity");
        crate::migrate(&handle).await.expect("manufacturing");
        let owner = identity::create_user(
            &handle,
            NewUser {
                email: "owner@example.com".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: None,
            },
        )
        .await
        .expect("a person");
        handle
            .conn()
            .query("CREATE mfg_centre:press SET code = 'press', name = 'Press', rate = 0dec")
            .await
            .expect("the query")
            .check()
            .expect("a centre");
        let whole = at("2026-01-01T00:00:05.120Z");
        let bound = whole + Duration::microseconds(200);
        let later = whole + Duration::microseconds(500);
        let after = whole + Duration::microseconds(900);
        let stamp = |when: DateTime<Utc>| when.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        for (id, when, state) in [
            ("early", whole, "idle"),
            ("mid", later, "running"),
            ("late", after, "idle"),
        ] {
            handle
                .conn()
                .query(
                    "CREATE type::record('mfg_state', $id) SET
                         centre = mfg_centre:press, state = $state, at = <datetime> $at,
                         by = type::record('app_user', $by)",
                )
                .bind(("id", id))
                .bind(("state", state))
                .bind(("at", stamp(when)))
                .bind(("by", owner.id.clone()))
                .await
                .expect("the query")
                .check()
                .expect("a state");
        }
        let rows = states_between(&handle, "press", bound, after)
            .await
            .expect("the range");
        let states: Vec<&str> = rows.iter().map(|row| row.state.as_str()).collect();
        assert_eq!(states, vec!["idle", "running"]);
    }
}
