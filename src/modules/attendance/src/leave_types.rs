//! Configurable leave types and allocations (spec 178). The Turkish Labour
//! Law's paid leaves are sown; the owner adds to them. An allocation is what a
//! person is granted of one type in a year, with the document that says why.

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::leave::is_admin;
use crate::model::{Allocation, LeaveType, NewAllocation, NewLeaveType};

/// The paid leaves the Turkish Labour Law names, and what one request of each
/// must cover where the law does. Annual has two approvals; a birth, a
/// marriage or a death is documented.
pub const SOWN: [(&str, i64, i64, i64, bool, i64); 9] = [
    // key, annual days, approvals, least days per request, needs a paper, position
    ("annual", 14, 2, 1, false, 1),
    ("sick", 0, 1, 0, true, 2),
    ("marriage", 3, 1, 3, true, 3),
    ("bereavement", 3, 1, 3, true, 4),
    ("maternity", 112, 1, 0, true, 5),
    ("paternity", 5, 1, 0, true, 6),
    ("breastfeeding", 0, 1, 0, true, 7),
    ("unpaid", 0, 1, 0, false, 8),
    // Overtime turned into hours (gap list C, task 41): granted in hours.
    ("compensatory", 0, 1, 0, false, 9),
];

const TYPE_FIELDS: &str = "key, name, paid, requires_document, steps, mandatory_days, \
     annual_days, active, position, version";

const ALLOCATION_FIELDS: &str = "string::concat(record::id(person), '-', leave_type, '-', <string> year) AS id, \
     record::id(person) AS person, \
     person.email AS email, person.name AS name, leave_type, \
     (SELECT VALUE name FROM type::record('leave_type', $this.leave_type))[0] AS type_name, \
     year, days, hours, document, document_name, note, version";

/// The sown types, each only where it is not there yet.
pub async fn sow(handle: &Handle) -> Result<usize> {
    let sown: Vec<serde_json::Value> = SOWN
        .iter()
        .map(|(key, days, steps, mandatory, document, position)| {
            serde_json::json!({
                "key": key,
                "name": key,
                "paid": *key != "unpaid",
                "requires_document": document,
                "steps": steps,
                "mandatory_days": mandatory,
                "annual_days": days.to_string(),
                "position": position,
            })
        })
        .collect();
    handle
        .guarded(
            "FOR $one IN $sown {
                 IF array::len(SELECT VALUE key FROM type::record('leave_type', $one.key)) = 0 {
                     CREATE type::record('leave_type', $one.key) SET key = $one.key,
                         name = $one.name, paid = $one.paid,
                         requires_document = $one.requires_document, steps = $one.steps,
                         mandatory_days = $one.mandatory_days,
                         annual_days = <decimal>$one.annual_days, position = $one.position;
                 };
             };",
        )
        .bind("sown", sown)
        .run()
        .await?;
    Ok(SOWN.len())
}

pub async fn types(handle: &Handle, include_inactive: bool) -> Result<Vec<LeaveType>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TYPE_FIELDS} FROM leave_type
             WHERE ($all OR active = true) ORDER BY position, key"
        ))
        .bind(("all", include_inactive))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn a_type(handle: &Handle, key: &str) -> Result<LeaveType> {
    types(handle, true)
        .await?
        .into_iter()
        .find(|kept| kept.key == key.trim())
        .ok_or_else(|| {
            AppError::not_found("attendance.no_such_type")
                .with("type", key)
                .on_field("kind")
        })
}

/// A type the owner adds or changes. The key never moves; writing again
/// changes what that key means.
pub async fn save(ctx: &Ctx, input: NewLeaveType) -> Result<LeaveType> {
    let handle = ctx.handle();
    if !is_admin(ctx) {
        return Err(AppError::forbidden("attendance.not_yours"));
    }
    let key = input.key.trim().to_string();
    if key.is_empty()
        || key.chars().count() > 60
        || !key
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return Err(AppError::new("attendance.bad_type_key").on_field("key"));
    }
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("attendance.type_name_needed").on_field("name"))?;
    let steps = input.steps.unwrap_or(1);
    if !(1..=2).contains(&steps) {
        return Err(AppError::new("attendance.bad_steps").on_field("steps"));
    }
    let mandatory = input.mandatory_days.unwrap_or(0);
    if !(0..=366).contains(&mandatory) {
        return Err(AppError::new("attendance.bad_mandatory").on_field("mandatoryDays"));
    }
    let days = input.annual_days.unwrap_or_default();
    if days < Decimal::ZERO || days > Decimal::from(366) {
        return Err(AppError::new("attendance.bad_annual_days").on_field("annualDays"));
    }
    let position = input.position.unwrap_or(100);
    handle
        .guarded(
            "UPSERT type::record('leave_type', $key) SET key = $key, name = $name,
                 paid = $paid ?? true, requires_document = $document ?? false,
                 steps = $steps, mandatory_days = $mandatory,
                 annual_days = <decimal>$days, active = $active ?? true,
                 position = $position, version = (version ?? 0) + 1;",
        )
        .bind("key", key)
        .bind("name", name)
        .bind("paid", input.paid)
        .bind("document", input.requires_document)
        .bind("steps", steps)
        .bind("mandatory", mandatory)
        .bind("days", days.to_string())
        .bind("active", input.active)
        .bind("position", position)
        .run()
        .await?;
    a_type(handle, &input.key).await
}

fn a_year(year: i64) -> Result<i64> {
    if (2000..=2100).contains(&year) {
        Ok(year)
    } else {
        Err(AppError::new("attendance.bad_year").on_field("year"))
    }
}

pub async fn allocations(
    ctx: &Ctx,
    person: Option<&str>,
    year: Option<i64>,
) -> Result<Vec<Allocation>> {
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());
    let person = match tidy(person.map(str::to_string)) {
        Some(person) => Some(crate::people::person(ctx.handle(), &person).await?),
        None => None,
    };
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {ALLOCATION_FIELDS} FROM leave_allocation
             WHERE ($person = NONE OR person = type::record('app_user', $person))
               AND ($mine = NONE OR person = type::record('app_user', $mine))
               AND ($year = NONE OR year = $year)
             ORDER BY year DESC, leave_type",
        ))
        .bind(("person", person))
        .bind(("mine", mine))
        .bind(("year", year))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Allocation> = found.take(0)?;
    for row in rows.iter_mut().filter(|row| row.leave_type == "annual") {
        let balance = crate::leave::balance(ctx.handle(), &row.person, row.year as i32).await?;
        row.carried = Some(balance.carried);
    }
    Ok(rows)
}

/// A person's days or hours of one type in a year, with the paper that says
/// why. Writing the same person, type and year again replaces the grant.
pub async fn allocate(ctx: &Ctx, input: NewAllocation) -> Result<Allocation> {
    let handle = ctx.handle();
    if !is_admin(ctx) {
        return Err(AppError::forbidden("attendance.not_yours"));
    }
    let person = crate::people::person(handle, &input.person).await?;
    a_type(handle, &input.leave_type).await?;
    let year = a_year(input.year)?;
    let days = input.days.unwrap_or_default();
    let hours = input.hours.unwrap_or_default();
    if days < Decimal::ZERO || days > Decimal::from(366) {
        return Err(AppError::new("attendance.bad_annual_days").on_field("days"));
    }
    if hours < Decimal::ZERO {
        return Err(AppError::new("attendance.bad_leave_hours").on_field("hours"));
    }
    let document = match tidy(input.document) {
        Some(file) => {
            let found = xlarge_platform::files::get(handle, &file)
                .await
                .map_err(|_| AppError::not_found("attendance.no_such_file").on_field("document"))?;
            if found.retention == "scratch" || found.removed_at.is_some() {
                return Err(AppError::new("attendance.no_such_file").on_field("document"));
            }
            Some((found.id, found.name))
        }
        None => None,
    };
    handle
        .guarded(
            "UPSERT type::record('leave_allocation', [$person, $type, $year]) SET
                 person = type::record('app_user', $person), leave_type = $type,
                 year = $year, days = <decimal>$days, hours = <decimal>$hours,
                 document = $document ?? document, document_name = $document_name ?? document_name,
                 note = $note ?? NONE, version = (version ?? 0) + 1;",
        )
        .bind("person", &person)
        .bind("type", &input.leave_type)
        .bind("year", year)
        .bind("days", days.to_string())
        .bind("hours", hours.to_string())
        .bind("document", document.as_ref().map(|(id, _)| id.clone()))
        .bind(
            "document_name",
            document.as_ref().map(|(_, name)| name.clone()),
        )
        .bind("note", tidy(input.note))
        .run()
        .await?;
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {ALLOCATION_FIELDS} FROM type::record('leave_allocation', [$person, $type, $year])"
        ))
        .bind(("person", person.to_string()))
        .bind(("type", input.leave_type.clone()))
        .bind(("year", year))
        .await
        .map_err(AppError::from)?;
    let one: Option<Allocation> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("attendance.no_such_allocation"))
}
