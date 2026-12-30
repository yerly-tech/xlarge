//! The fleet (spec 114): vehicles with their plate, make, model and year, in
//! service and back, retired; who drives each, one at a time, with the
//! history kept; and its logbook of fuel, maintenance and inspections.
//!
//! The vehicle's own row is the guard of two rules over several records: a
//! driver is changed at the version read, ending the one before in the same
//! transaction; and every entry of the logbook moves the vehicle's odometer
//! in its transaction, only forward, so two entries at once meet on that
//! record and none is written below a reading already kept (`just rehearse
//! fleet`).

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    Driving, DrivingShown, Listed, LogRow, NewLog, NewVehicle, Vehicle, VehicleChange,
    VehicleFilter, VehicleRow,
};

mod catalogue;
mod contracts;
mod costs;
mod lifecycle;

pub use catalogue::{
    add_model, add_service_type, archive_model, archive_service_type, models, service_types,
};
pub use contracts::{add_contract, change_contract, contract_rule, contracts, end_contract};
pub use costs::costs;
pub use lifecycle::{back, clear_driver, retire, set_driver, to_service};

pub const KINDS: [&str; 3] = ["fuel", "maintenance", "inspection"];
pub const CONTRACT_KINDS: [&str; 5] = ["lease", "traffic_insurance", "kasko", "mtv", "hgs"];
pub const FUELS: [&str; 9] = [
    "diesel",
    "gasoline",
    "full_hybrid",
    "plug_in_hybrid_diesel",
    "plug_in_hybrid_gasoline",
    "cng",
    "lpg",
    "hydrogen",
    "electric",
];
pub const GEARS: [&str; 2] = ["manual", "automatic"];

const FIELDS: &str = "record::id(id) AS id, plate, make, model, year, state, driver, asset, \
     fn::named(manager) AS manager, odometer, \
     capacity_kg ?? NONE AS capacity_kg, capacity_m3 ?? NONE AS capacity_m3, \
     next_inspection, note, chassis ?? NONE AS chassis, \
     fuel ?? NONE AS fuel, transmission ?? NONE AS transmission, \
     seats ?? NONE AS seats, doors ?? NONE AS doors, \
     colour ?? NONE AS colour, location ?? NONE AS location, \
     trailer_hitch ?? false AS trailer_hitch, \
     registered_on ?? NONE AS registered_on, next_driver ?? NONE AS next_driver, \
     created_at, version";

const STALE: &str = "{\"code\":\"vehicles.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

/// A week from a day.
fn week_after(day: &str) -> String {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|day| {
            (day + chrono::Duration::days(7))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| day.to_string())
}

fn stale(id: &str) -> AppError {
    AppError::new("vehicles.stale")
        .with("id", id)
        .on_field("version")
}

fn a_day(day: &str, field: &str) -> Result<String> {
    let day = day.trim();
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|_| day.to_string())
        .map_err(|_| AppError::new("vehicles.bad_day").on_field(field))
}

fn a_year(year: i64) -> Result<i64> {
    if (1900..=2100).contains(&year) {
        Ok(year)
    } else {
        Err(AppError::new("vehicles.bad_year").on_field("year"))
    }
}

/// A chassis number, trimmed, or none when it was blank. Longer than forty
/// characters is refused. It is free text, not checked against a VIN's form.
fn a_chassis(value: Option<String>) -> Result<Option<String>> {
    match tidy(value) {
        None => Ok(None),
        Some(text) if text.chars().count() > 40 => {
            Err(AppError::new("vehicles.bad_chassis").on_field("chassis"))
        }
        Some(text) => Ok(Some(text)),
    }
}

/// One of a closed list, or none when the box was emptied.
fn a_choice(value: String, allowed: &[&str], field: &str, code: &str) -> Result<Option<String>> {
    match tidy(Some(value)) {
        None => Ok(None),
        Some(text) if allowed.contains(&text.as_str()) => Ok(Some(text)),
        Some(_) => Err(AppError::new(code).on_field(field)),
    }
}

/// A short label, or none when the box was emptied.
fn a_label(value: String, field: &str, code: &str, most: usize) -> Result<Option<String>> {
    match tidy(Some(value)) {
        None => Ok(None),
        Some(text) if text.chars().count() > most => Err(AppError::new(code).on_field(field)),
        Some(text) => Ok(Some(text)),
    }
}

/// Seats or doors, from 1 to 99.
fn a_count(value: i64, field: &str, code: &str) -> Result<i64> {
    if (1..=99).contains(&value) {
        Ok(value)
    } else {
        Err(AppError::new(code).on_field(field))
    }
}

/// A capacity above nothing, or none when it was not given.
fn a_capacity(value: Option<Decimal>, field: &'static str) -> Result<Option<String>> {
    match value {
        Some(n) if n <= Decimal::ZERO => {
            Err(AppError::new("vehicles.bad_capacity").on_field(field))
        }
        Some(n) => Ok(Some(n.normalize().to_string())),
        None => Ok(None),
    }
}

pub async fn row(handle: &Handle, id: &str) -> Result<VehicleRow> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('vehicle', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<VehicleRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("vehicles.no_such_vehicle").with("id", id))
}

async fn name_of(handle: &Handle, card: Option<&str>) -> Result<Option<String>> {
    match card {
        Some(card) => Ok(xlarge_module_employees::published::card(handle, card)
            .await?
            .map(|found| found.name)),
        None => Ok(None),
    }
}

async fn listed(ctx: &Ctx, row: VehicleRow) -> Result<Listed> {
    let handle = ctx.handle();
    let driver_name = name_of(handle, row.driver.as_deref()).await?;
    let next_driver_name = name_of(handle, row.next_driver.as_deref()).await?;
    let asset_code = match &row.asset {
        Some(asset) if ctx.workspace_has("assets") => {
            xlarge_module_assets::published::by_id(handle, asset)
                .await?
                .map(|found| found.code)
        }
        _ => None,
    };
    let now = today(ctx);
    let standing = match row.next_inspection.as_deref() {
        _ if row.state == "retired" => row.state.clone(),
        Some(due) if due < now.as_str() => "overdue".into(),
        Some(due) if due <= week_after(&now).as_str() => "due".into(),
        _ => row.state.clone(),
    };
    Ok(Listed {
        row,
        driver_name,
        next_driver_name,
        asset_code,
        standing,
    })
}

/// One vehicle, with its logbook, who drove it, and what may be done now.
pub async fn vehicle(ctx: &Ctx, id: &str) -> Result<Vehicle> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, day, kind, odometer, litres, amount, note, next_due,
                    IF service_type = NONE THEN NONE ELSE service_type.code END AS service_type_code,
                    service_type.name AS service_type_name,
                    by.email AS by, created_at
                 FROM vehicle_log WHERE vehicle = type::record('vehicle', $id)
                 ORDER BY day DESC, created_at DESC;
             SELECT record::id(id) AS id, employee, from_day, until_day, by.email AS by
                 FROM vehicle_driver WHERE vehicle = type::record('vehicle', $id)
                 ORDER BY from_day DESC, at DESC;",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let logs: Vec<LogRow> = found.take(0).map_err(AppError::from)?;
    let rows: Vec<Driving> = found.take(1).map_err(AppError::from)?;
    let mut drivers = Vec::new();
    for one in rows {
        let employee_name = name_of(handle, Some(&one.employee))
            .await?
            .unwrap_or_else(|| one.employee.clone());
        drivers.push(DrivingShown {
            row: one,
            employee_name,
        });
    }
    let litres = logs.iter().filter_map(|log| log.litres).sum();
    let spent = logs.iter().filter_map(|log| log.amount).sum();
    let state = row.state.clone();
    Ok(Vehicle {
        driven: row.driver.is_some(),
        logs,
        drivers,
        litres,
        spent,
        active: state == "active",
        in_service: state == "in_service",
        live: state != "retired",
        listed: listed(ctx, row).await?,
    })
}

/// What a person types into a list of vehicles.
const MATCHES: &str = "(plate_key CONTAINS fn::fold_key(string::replace($query, ' ', '')) OR fn::fold_key(make) CONTAINS fn::fold_key($query) OR fn::fold_key(model) CONTAINS fn::fold_key($query) OR fn::fold_key(chassis ?? '') CONTAINS fn::fold_key($query))";

/// The fleet, newest first: by state, searched by plate, make, model and chassis.
pub async fn list(ctx: &Ctx, filter: VehicleFilter) -> Result<Listing<Listed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(MATCHES);
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "vehicle",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &VehicleRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut rows = Vec::new();
    for row in listing.rows {
        rows.push(listed(ctx, row).await?);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// The fixed asset a vehicle is, by its code or its id, where the workspace
/// keeps assets.
async fn an_asset(ctx: &Ctx, named: Option<String>) -> Result<Option<String>> {
    let Some(named) = tidy(named) else {
        return Ok(None);
    };
    if !ctx.workspace_has("assets") {
        return Err(AppError::new("vehicles.no_assets").on_field("asset"));
    }
    let handle = ctx.handle();
    let found = match xlarge_module_assets::published::by_code(handle, &named).await? {
        Some(found) => Some(found),
        None => xlarge_module_assets::published::by_id(handle, &named).await?,
    };
    found.map(|found| Some(found.id)).ok_or_else(|| {
        AppError::not_found("vehicles.no_such_asset")
            .with("code", named)
            .on_field("asset")
    })
}

/// A new vehicle, active, its odometer where it stands, its manager whoever
/// registered it.
pub async fn create(ctx: &Ctx, input: NewVehicle) -> Result<Vehicle> {
    let handle = ctx.handle();
    let plate = tidy(Some(input.plate))
        .ok_or_else(|| AppError::new("vehicles.plate_needed").on_field("plate"))?;
    let make = tidy(Some(input.make))
        .ok_or_else(|| AppError::new("vehicles.make_needed").on_field("make"))?;
    let model = tidy(Some(input.model))
        .ok_or_else(|| AppError::new("vehicles.model_needed").on_field("model"))?;
    let year = a_year(input.year)?;
    let odometer = input.odometer.unwrap_or(0);
    if odometer < 0 {
        return Err(AppError::new("vehicles.bad_odometer").on_field("odometer"));
    }
    let asset = an_asset(ctx, input.asset).await?;
    let capacity_kg = a_capacity(input.capacity_kg, "capacityKg")?;
    let capacity_m3 = a_capacity(input.capacity_m3, "capacityM3")?;
    let chassis = a_chassis(input.chassis)?;
    let id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM vehicle
                     WHERE plate_key = fn::fold_key(string::replace(string::uppercase($plate), ' ', ''))) > 0 {
                 THROW '{\"code\":\"vehicles.plate_taken\",\"field\":\"plate\"}'
             };
             CREATE type::record('vehicle', $id) SET plate = $plate, make = $make, model = $model,
                 year = $year, odometer = $odometer, asset = $asset ?? NONE, note = $note ?? NONE,
                 capacity_kg = IF ($capacity_kg ?? NONE) = NONE THEN NONE ELSE <decimal>$capacity_kg END,
                 capacity_m3 = IF ($capacity_m3 ?? NONE) = NONE THEN NONE ELSE <decimal>$capacity_m3 END,
                 chassis = $chassis ?? NONE,
                 manager = type::record('app_user', $me), created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("plate", plate)
        .bind("make", make)
        .bind("model", model)
        .bind("year", year)
        .bind("odometer", odometer)
        .bind("asset", asset)
        .bind("note", tidy(input.note))
        .bind("capacity_kg", capacity_kg)
        .bind("capacity_m3", capacity_m3)
        .bind("chassis", chassis)
        .bind("me", ctx.actor())
        .run()
        .await?;
    vehicle(ctx, &id).await
}

/// A vehicle's make, model, year, asset, manager and note; never its state,
/// its driver or its odometer.
pub async fn update(ctx: &Ctx, change: VehicleChange) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    ctx.remember(&was);
    if was.state == "retired" {
        return Err(AppError::new("vehicles.final").on_field("state"));
    }
    let year = change.year.map(a_year).transpose()?;
    let asset = match change.asset {
        Some(asset) => Some(an_asset(ctx, Some(asset)).await?),
        None => None,
    };
    let (set_kg, capacity_kg) = match change.capacity_kg {
        None => (false, None),
        Some(value) => (true, a_capacity(value, "capacityKg")?),
    };
    let (set_m3, capacity_m3) = match change.capacity_m3 {
        None => (false, None),
        Some(value) => (true, a_capacity(value, "capacityM3")?),
    };
    let (set_chassis, chassis) = match change.chassis {
        None => (false, None),
        Some(value) => (true, a_chassis(Some(value))?),
    };
    let (set_fuel, fuel) = match change.fuel {
        None => (false, None),
        Some(value) => (true, a_choice(value, &FUELS, "fuel", "vehicles.bad_fuel")?),
    };
    let (set_gear, transmission) = match change.transmission {
        None => (false, None),
        Some(value) => (
            true,
            a_choice(value, &GEARS, "transmission", "vehicles.bad_transmission")?,
        ),
    };
    let (set_seats, seats) = match change.seats {
        None => (false, None),
        Some(value) => (true, Some(a_count(value, "seats", "vehicles.bad_seats")?)),
    };
    let (set_doors, doors) = match change.doors {
        None => (false, None),
        Some(value) => (true, Some(a_count(value, "doors", "vehicles.bad_doors")?)),
    };
    let (set_colour, colour) = match change.colour {
        None => (false, None),
        Some(value) => (true, a_label(value, "colour", "vehicles.bad_colour", 40)?),
    };
    let (set_location, location) = match change.location {
        None => (false, None),
        Some(value) => (
            true,
            a_label(value, "location", "vehicles.bad_location", 80)?,
        ),
    };
    let set_hitch = change.trailer_hitch.is_some();
    let (set_registered, registered_on) = match change.registered_on {
        None => (false, None),
        Some(value) => match tidy(Some(value)) {
            None => (true, None),
            Some(day) => (true, Some(a_day(&day, "registeredOn")?)),
        },
    };
    let (set_next, next_driver) = match change.next_driver {
        None => (false, None),
        Some(value) => match tidy(Some(value)) {
            None => (true, None),
            Some(named) => {
                let employee = named.trim_start_matches("employees:").to_string();
                match xlarge_module_employees::published::card(handle, &employee).await? {
                    Some(card) if !card.archived => (true, Some(card.id)),
                    Some(_) => {
                        return Err(AppError::new("vehicles.employee_left").on_field("nextDriver"));
                    }
                    None => {
                        return Err(AppError::not_found("vehicles.no_such_employee")
                            .with("employee", &employee)
                            .on_field("nextDriver"));
                    }
                }
            }
        },
    };
    let manager = match tidy(change.manager) {
        Some(named) => {
            let user = xlarge_platform::identity::get_user(handle, &named)
                .await
                .map_err(|_| {
                    AppError::not_found("vehicles.no_such_person")
                        .with("person", &named)
                        .on_field("manager")
                })?;
            Some(user.id)
        }
        None => None,
    };
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('vehicle', $id) SET
                 make = $make ?? make, model = $model ?? model, year = $year ?? year,
                 asset = IF $set_asset THEN $asset ?? NONE ELSE asset END,
                 manager = IF ($manager ?? NONE) = NONE THEN manager ELSE type::record('app_user', $manager) END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 capacity_kg = IF $set_kg THEN (IF ($capacity_kg ?? NONE) = NONE THEN NONE ELSE <decimal>$capacity_kg END) ELSE capacity_kg END,
                 capacity_m3 = IF $set_m3 THEN (IF ($capacity_m3 ?? NONE) = NONE THEN NONE ELSE <decimal>$capacity_m3 END) ELSE capacity_m3 END,
                 chassis = IF $set_chassis THEN $chassis ?? NONE ELSE chassis END,
                 fuel = IF $set_fuel THEN $fuel ?? NONE ELSE fuel END,
                 transmission = IF $set_gear THEN $transmission ?? NONE ELSE transmission END,
                 seats = IF $set_seats THEN $seats ?? NONE ELSE seats END,
                 doors = IF $set_doors THEN $doors ?? NONE ELSE doors END,
                 colour = IF $set_colour THEN $colour ?? NONE ELSE colour END,
                 location = IF $set_location THEN $location ?? NONE ELSE location END,
                 trailer_hitch = IF $set_hitch THEN $hitch ELSE trailer_hitch END,
                 registered_on = IF $set_registered THEN $registered_on ?? NONE ELSE registered_on END,
                 next_driver = IF $set_next THEN $next_driver ?? NONE ELSE next_driver END,
                 version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version.unwrap_or(was.version))
        .bind("make", tidy(change.make))
        .bind("model", tidy(change.model))
        .bind("year", year)
        .bind("set_asset", asset.is_some())
        .bind("asset", asset.flatten())
        .bind("manager", manager)
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note))
        .bind("set_kg", set_kg)
        .bind("capacity_kg", capacity_kg)
        .bind("set_m3", set_m3)
        .bind("capacity_m3", capacity_m3)
        .bind("set_chassis", set_chassis)
        .bind("chassis", chassis)
        .bind("set_fuel", set_fuel)
        .bind("fuel", fuel)
        .bind("set_gear", set_gear)
        .bind("transmission", transmission)
        .bind("set_seats", set_seats)
        .bind("seats", seats)
        .bind("set_doors", set_doors)
        .bind("doors", doors)
        .bind("set_colour", set_colour)
        .bind("colour", colour)
        .bind("set_location", set_location)
        .bind("location", location)
        .bind("set_hitch", set_hitch)
        .bind("hitch", change.trailer_hitch.unwrap_or(false))
        .bind("set_registered", set_registered)
        .bind("registered_on", registered_on)
        .bind("set_next", set_next)
        .bind("next_driver", next_driver)
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}

/// One entry of the logbook: fuel with its litres, maintenance or an
/// inspection with when the next is due; its odometer never below the last
/// one kept, moved forward on the vehicle's row in the same transaction.
pub async fn add_log(ctx: &Ctx, input: NewLog) -> Result<Vehicle> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    if was.state == "retired" {
        return Err(AppError::new("vehicles.final").on_field("state"));
    }
    let kind = input.kind.trim().to_string();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::new("vehicles.bad_kind")
            .with("given", &kind)
            .on_field("kind"));
    }
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    if input.odometer < 0 {
        return Err(AppError::new("vehicles.bad_odometer").on_field("odometer"));
    }
    if input.odometer < was.odometer {
        return Err(AppError::new("vehicles.odometer_back")
            .with("last", was.odometer)
            .on_field("odometer"));
    }
    if was.version != input.version {
        return Err(stale(&was.id));
    }
    let litres = match (kind.as_str(), input.litres) {
        ("fuel", Some(litres)) if litres > Decimal::ZERO => Some(litres),
        ("fuel", _) => return Err(AppError::new("vehicles.litres_needed").on_field("litres")),
        (_, _) => None,
    };
    if input.amount.is_some_and(|amount| amount < Decimal::ZERO) {
        return Err(AppError::new("vehicles.bad_amount").on_field("amount"));
    }
    let next_due = match (kind.as_str(), tidy(input.next_due)) {
        ("inspection", Some(next)) => {
            let next = a_day(&next, "nextDue")?;
            if next <= day {
                return Err(AppError::new("vehicles.next_after").on_field("nextDue"));
            }
            Some(next)
        }
        ("inspection", None) => {
            return Err(AppError::new("vehicles.next_needed").on_field("nextDue"));
        }
        (_, _) => None,
    };
    let service_type = match tidy(input.service_type).or_else(|| tidy(input.service_type_code)) {
        Some(code) => Some(a_service_type(handle, &code).await?),
        None => None,
    };
    handle
        .guarded(
            "LET $vehicle = type::record('vehicle', $id);
             LET $moved = (UPDATE $vehicle SET odometer = $odometer,
                 next_inspection = $next_due ?? next_inspection, version = version + 1
                 WHERE version = $version AND odometer <= $odometer AND state != 'retired'
                 RETURN VALUE id);
             IF array::len($moved) = 0 {
                 IF $vehicle.version != $version {
                     THROW '{\"code\":\"vehicles.stale\",\"field\":\"version\"}'
                 };
                 THROW '{\"code\":\"vehicles.odometer_back\",\"field\":\"odometer\",\"params\":{\"last\":\"'
                     + <string> $vehicle.odometer + '\"}}'
             };
             CREATE vehicle_log SET vehicle = $vehicle, day = $day, kind = $kind,
                 odometer = $odometer, litres = IF ($litres ?? NONE) = NONE THEN NONE ELSE <decimal> $litres END,
                 amount = IF ($amount ?? NONE) = NONE THEN NONE ELSE <decimal> $amount END,
                 note = $note ?? NONE, next_due = $next_due ?? NONE,
                 service_type = IF ($service_type ?? NONE) = NONE THEN NONE
                     ELSE type::record('vehicle_service_type', $service_type) END,
                 by = type::record('app_user', $me);",
        )
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("day", day)
        .bind("kind", kind)
        .bind("odometer", input.odometer)
        .bind("litres", litres.map(|litres| litres.to_string()))
        .bind("amount", input.amount.map(|amount| amount.to_string()))
        .bind("note", tidy(input.note))
        .bind("next_due", next_due)
        .bind("service_type", service_type)
        .bind("me", ctx.actor())
        .run()
        .await?;
    vehicle(ctx, &was.id).await
}

/// The inspections due between two days, for the month (spec 111): each
/// opening its vehicle, red when past.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, next_inspection AS day,
                    string::concat(plate, ' ', make, ' ', model) AS title FROM vehicle
                 WHERE next_inspection != NONE AND next_inspection >= $from
                   AND next_inspection <= $to AND state != 'retired'
                 ORDER BY next_inspection, plate",
        )
        .bind(("from", range.from))
        .bind(("to", range.to))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let now = today(ctx);
    let rows: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|mut row| {
            let day = row["day"].as_str().unwrap_or_default().to_string();
            row["tone"] = serde_json::json!(if day.as_str() < now.as_str() {
                "danger"
            } else {
                "warning"
            });
            row["screen"] = serde_json::json!("screen:vehicles.vehicle");
            row
        })
        .collect();
    Ok(serde_json::json!({ "rows": rows }))
}

/// Whose bell an inspection rings a week before, once: the vehicle's
/// manager's (spec 114, decision 6). Declared, not sown, so a workspace made
/// before it is given it and one that turned it off keeps its choice.
pub async fn inspection_rule(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "vehicles.inspection_due".into(),
            name: "Vehicle inspection due".into(),
            query: "SELECT string::concat(record::id(id), '@', next_inspection) AS id, plate, \
                    next_inspection AS due, \
                    IF manager = NONE THEN NONE ELSE record::id(manager) END AS to FROM vehicle \
                    WHERE state != 'retired' AND next_inspection != NONE \
                    AND next_inspection <= time::format(<datetime> ($today + 'T00:00:00Z') + 7d, '%Y-%m-%d')"
                .into(),
            code: "vehicles.alert.inspection_due".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:vehicles.list".into()),
        },
    )
    .await
    .map(|_| ())
}

/// The starting catalogue: one kind of service, so a log entry's picker has
/// a first row. Sown once, when the module is granted (spec 178).
pub async fn seed_catalogue(handle: &Handle) -> Result<usize> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM vehicle_service_type WHERE code = 'OIL' LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let existing: Option<String> = found.take(0).map_err(AppError::from)?;
    if existing.is_some() {
        return Ok(0);
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('vehicle_service_type', $id) SET
                 code = 'OIL', name = 'Oil change', interval_km = 15000;",
        )
        .bind("id", &id)
        .run()
        .await?;
    Ok(1)
}

async fn a_service_type(handle: &Handle, code: &str) -> Result<String> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM vehicle_service_type
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<String> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| {
        AppError::new("vehicles.no_such_service_type")
            .with("code", code)
            .on_field("serviceType")
    })
}

/// Everybody who may sign in, for a vehicle's manager.
pub async fn people(handle: &Handle, page: &Page) -> Result<Listing<crate::model::Pickable>> {
    let listing = xlarge_platform::identity::people_for_work(handle, page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| crate::model::Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
