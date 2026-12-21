//! A vehicle's state, in service and back, retired, and who drives it.

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Assigning, At, OnDay, Vehicle};

use super::{STALE, a_day, row, stale, today, vehicle};

async fn step(ctx: &Ctx, at: At, from: &[&str], to: &str) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.state == "retired" {
        return Err(AppError::new("vehicles.final").on_field("state"));
    }
    if !from.contains(&was.state.as_str()) {
        return Err(AppError::new("vehicles.not_now").on_field("state"));
    }
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('vehicle', $id) SET state = $to, version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("from", &was.state)
        .bind("to", to)
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}

/// Taken out for service.
pub async fn to_service(ctx: &Ctx, at: At) -> Result<Vehicle> {
    step(ctx, at, &["active"], "in_service").await
}

/// Back from service, on the road.
pub async fn back(ctx: &Ctx, at: At) -> Result<Vehicle> {
    step(ctx, at, &["in_service"], "active").await
}

/// Retired on a day: its driver stops driving it that day.
pub async fn retire(ctx: &Ctx, on: OnDay) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &on.id).await?;
    if was.version != on.version {
        return Err(stale(&on.id));
    }
    if was.state == "retired" {
        return Err(AppError::new("vehicles.final").on_field("state"));
    }
    let day = match tidy(on.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    handle
        .guarded(format!(
            "LET $vehicle = type::record('vehicle', $id);
             LET $moved = (UPDATE $vehicle SET state = 'retired', driver = NONE, version = version + 1
                 WHERE version = $version AND state IN ['active', 'in_service'] RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE vehicle_driver SET until_day = IF from_day > $day THEN from_day ELSE $day END
                 WHERE vehicle = $vehicle AND until_day = NONE;"
        ))
        .bind("id", &was.id)
        .bind("version", on.version)
        .bind("day", day)
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}

/// A driver from a day, at the version read: whoever drove it before stops
/// that day.
pub async fn set_driver(ctx: &Ctx, input: Assigning) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    if was.state == "retired" {
        return Err(AppError::new("vehicles.final").on_field("state"));
    }
    if was.version != input.version {
        return Err(stale(&input.id));
    }
    let employee = input
        .employee
        .trim()
        .trim_start_matches("employees:")
        .to_string();
    match xlarge_module_employees::published::card(handle, &employee).await? {
        Some(card) if !card.archived => {}
        Some(_) => return Err(AppError::new("vehicles.employee_left").on_field("employee")),
        None => {
            return Err(AppError::not_found("vehicles.no_such_employee")
                .with("employee", &employee)
                .on_field("employee"));
        }
    }
    if was.driver.as_deref() == Some(employee.as_str()) {
        return Err(AppError::new("vehicles.drives_already").on_field("employee"));
    }
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    handle
        .guarded(format!(
            "LET $vehicle = type::record('vehicle', $id);
             LET $moved = (UPDATE $vehicle SET driver = $employee, version = version + 1
                 WHERE version = $version AND state != 'retired' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE vehicle_driver SET until_day = $day WHERE vehicle = $vehicle AND until_day = NONE;
             CREATE vehicle_driver SET vehicle = $vehicle, employee = $employee, from_day = $day,
                 by = type::record('app_user', $me);"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("employee", employee)
        .bind("day", day)
        .bind("me", ctx.actor())
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}

/// Nobody drives it from a day.
pub async fn clear_driver(ctx: &Ctx, on: OnDay) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &on.id).await?;
    if was.version != on.version {
        return Err(stale(&on.id));
    }
    if was.driver.is_none() {
        return Err(AppError::new("vehicles.driven_by_nobody").on_field("employee"));
    }
    let day = match tidy(on.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    handle
        .guarded(format!(
            "LET $vehicle = type::record('vehicle', $id);
             LET $moved = (UPDATE $vehicle SET driver = NONE, version = version + 1
                 WHERE version = $version AND driver != NONE RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE vehicle_driver SET until_day = $day WHERE vehicle = $vehicle AND until_day = NONE;"
        ))
        .bind("id", &was.id)
        .bind("version", on.version)
        .bind("day", day)
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}
