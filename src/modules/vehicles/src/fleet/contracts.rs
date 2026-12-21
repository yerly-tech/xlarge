//! A vehicle's contracts: lease, insurance, taxes and tolls, and the bell
//! that rings before one ends.

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{At, Contract, ContractChange, ContractShown, NewContract};

use super::{CONTRACT_KINDS, a_day, row, stale, today};

// ───────────────────────────── contracts ─────────────────────────────

const CONTRACT_FIELDS: &str = "record::id(id) AS id, record::id(vehicle) AS vehicle_id, \
     vehicle.plate AS plate, kind, provider, reference, start_day, end_day, amount, note, \
     ended, version";

fn standing(row: &Contract, today: &str) -> String {
    let soon = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
        .map(|day| {
            (day + chrono::Duration::days(30))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| today.to_string());
    if row.ended {
        "ended".into()
    } else if row.end_day.as_str() < today {
        "overdue".into()
    } else if row.end_day.as_str() <= soon.as_str() {
        "due".into()
    } else {
        "running".into()
    }
}

fn shown(row: Contract, today: &str) -> ContractShown {
    ContractShown {
        standing: standing(&row, today),
        row,
    }
}

pub async fn contracts(ctx: &Ctx, vehicle: Option<String>) -> Result<Vec<ContractShown>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {CONTRACT_FIELDS} FROM vehicle_contract
             WHERE ($vehicle = NONE OR vehicle = type::record('vehicle', $vehicle))
             ORDER BY end_day"
        ))
        .bind(("vehicle", tidy(vehicle)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Contract> = found.take(0).map_err(AppError::from)?;
    let now = today(ctx);
    Ok(rows.into_iter().map(|row| shown(row, &now)).collect())
}

pub async fn add_contract(ctx: &Ctx, input: NewContract) -> Result<ContractShown> {
    let was = row(ctx.handle(), &input.id).await?;
    let kind = input.kind.trim().to_ascii_lowercase();
    if !CONTRACT_KINDS.contains(&kind.as_str()) {
        return Err(AppError::new("vehicles.bad_contract_kind")
            .with("given", &kind)
            .on_field("kind"));
    }
    let provider = tidy(Some(input.provider))
        .ok_or_else(|| AppError::new("vehicles.provider_needed").on_field("provider"))?;
    let start = a_day(&input.start_day, "startDay")?;
    let end = a_day(&input.end_day, "endDay")?;
    if end < start {
        return Err(AppError::new("vehicles.ends_before_start").on_field("end_day"));
    }
    if input.amount.is_some_and(|amount| amount < Decimal::ZERO) {
        return Err(AppError::new("vehicles.bad_amount").on_field("amount"));
    }
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('vehicle_contract', $id) SET
                 vehicle = type::record('vehicle', $vehicle), kind = $kind,
                 provider = $provider, reference = $reference ?? NONE,
                 start_day = $start, end_day = $end,
                 amount = IF ($amount ?? NONE) = NONE THEN 0dec ELSE <decimal> $amount END,
                 note = $note ?? NONE, created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("vehicle", &was.id)
        .bind("kind", kind)
        .bind("provider", provider)
        .bind("reference", tidy(input.reference))
        .bind("start", start)
        .bind("end", end)
        .bind("amount", input.amount.map(|amount| amount.to_string()))
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    one_contract(ctx, &id).await
}

pub async fn change_contract(ctx: &Ctx, change: ContractChange) -> Result<ContractShown> {
    let before = one_contract(ctx, &change.id).await?;
    if before.row.version != change.version {
        return Err(stale(&change.id));
    }
    let start = match tidy(change.start_day) {
        Some(day) => Some(a_day(&day, "startDay")?),
        None => None,
    };
    let end = match tidy(change.end_day) {
        Some(day) => Some(a_day(&day, "endDay")?),
        None => None,
    };
    if let (Some(start), Some(end)) = (start.as_deref(), end.as_deref())
        && end < start
    {
        return Err(AppError::new("vehicles.ends_before_start").on_field("end_day"));
    }
    if change.amount.is_some_and(|amount| amount < Decimal::ZERO) {
        return Err(AppError::new("vehicles.bad_amount").on_field("amount"));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('vehicle_contract', $id) SET
                 provider = $provider ?? provider, reference = $reference ?? reference,
                 start_day = $start ?? start_day, end_day = $end ?? end_day,
                 amount = IF ($amount ?? NONE) = NONE THEN amount ELSE <decimal> $amount END,
                 note = $note ?? note, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"vehicles.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", change.id.clone())
        .bind("version", change.version)
        .bind("provider", tidy(change.provider))
        .bind("reference", tidy(change.reference))
        .bind("start", start)
        .bind("end", end)
        .bind("amount", change.amount.map(|amount| amount.to_string()))
        .bind("note", tidy(change.note))
        .run()
        .await?;
    one_contract(ctx, &change.id).await
}

pub async fn end_contract(ctx: &Ctx, at: At) -> Result<ContractShown> {
    let before = one_contract(ctx, &at.id).await?;
    if before.row.version != at.version {
        return Err(stale(&at.id));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('vehicle_contract', $id) SET ended = true,
                 version = version + 1 WHERE version = $version AND ended = false
                 RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"vehicles.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .run()
        .await?;
    one_contract(ctx, &at.id).await
}

async fn one_contract(ctx: &Ctx, id: &str) -> Result<ContractShown> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {CONTRACT_FIELDS} FROM type::record('vehicle_contract', $id)"
        ))
        .bind((
            "id",
            id.trim()
                .trim_start_matches("vehicle_contract:")
                .to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let row: Option<Contract> = found.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("vehicles.no_such_contract").with("id", id))?;
    let now = today(ctx);
    Ok(shown(row, &now))
}

/// A contract ending within thirty days rings the managers' bell, once a day.
/// Declared, not sown, like the inspection's rule.
pub async fn contract_rule(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "vehicles.contract_due".into(),
            name: "Vehicle contract due".into(),
            query: "SELECT string::concat(record::id(id), '@', end_day) AS id, \
                    vehicle.plate AS plate, kind, end_day AS due \
                    FROM vehicle_contract WHERE ended = false \
                    AND end_day <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d')"
                .into(),
            code: "vehicles.alert.contract_due".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:vehicles.vehicle".into()),
        },
    )
    .await
    .map(|_| ())
}
