//! Check points and checks, nonconformities and incidents (spec 022).
//!
//! A check's verdict is the server's, from its point's tolerance, inclusive at
//! both ends (docs/invariants.md 753), and the tolerance is copied onto it
//! (731); a failing check opens a nonconformity in the same write, once
//! (726). A nonconformity (`UYG-`) and an incident (`OLY-`) are numbered per
//! year (732) and move one step at a time from the state the person saw
//! (734, 735); an incident is escalated to a nonconformity once (726, 754). A
//! laboratory result out of specification opens a nonconformity through the
//! event the laboratory writes, once.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{
    At, Check, Closing, Incident, IncidentRow, NewCheck, NewIncident, NewNonconformity, NewPoint,
    Nonconformity, NonconformityChange, NonconformityRow, Point, PointChange, PointRow,
    StateFilter,
};

const NONCONFORMITY_SERIES: &str = "quality.nonconformity";
const INCIDENT_SERIES: &str = "quality.incident";
const SEVERITIES: [&str; 3] = ["minor", "major", "critical"];

const POINT_FIELDS: &str =
    "record::id(id) AS id, name, unit, min_value, max_value, note, scope, active, version";

const CHECK_FIELDS: &str = "record::id(id) AS id, record::id(point) AS point, \
     point.name AS point_name, value, min_value, max_value, passed, made_on, note, \
     fn::named(checked_by) AS checked_by, <string> checked_at AS checked_at, \
     { LET $check = $this.id; \
         (SELECT VALUE number FROM nonconformity WHERE from_check = $check)[0] } AS nonconformity";

const NONCONFORMITY_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, number, title, description, source, \
     severity, state, IF owner = NONE THEN NONE ELSE owner.email END AS owner, \
     IF from_check = NONE THEN NONE ELSE record::id(from_check) END AS from_check, \
     from_result, \
     IF from_incident = NONE THEN NONE ELSE record::id(from_incident) END AS from_incident, \
     IF from_incident = NONE THEN NONE ELSE from_incident.number END AS from_incident_number, \
     capa_opened, closing_note, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, \
     <string> created_at AS created_at, version";

const INCIDENT_FIELDS: &str = "record::id(id) AS id, number, title, description, severity, \
     state, happened_on, closing_note, \
     { LET $incident = $this.id; \
         (SELECT VALUE record::id(id) FROM nonconformity WHERE from_incident = $incident)[0] } \
         AS nonconformity, \
     { LET $incident = $this.id; \
         (SELECT VALUE number FROM nonconformity WHERE from_incident = $incident)[0] } \
         AS nonconformity_number, \
     <string> created_at AS created_at, version";

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub(crate) fn a_day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("quality.not_a_day").on_field(field))
}

fn severity(given: Option<String>, fallback: &str) -> Result<String> {
    let value = tidy(given).unwrap_or_else(|| fallback.to_string());
    if SEVERITIES.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(AppError::new("quality.no_such_severity").on_field("severity"))
    }
}

/// The SurrealQL that takes the next number of a yearly series into `$number`.
pub(crate) async fn numbered(
    handle: &Handle,
    day: &str,
    key: &str,
    prefix: &str,
) -> Result<String> {
    series::ensure(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: prefix.into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    let period = day[..4].to_owned();
    series::taking(key, &period, "number")
}

fn stale(version: i64, read: i64) -> Result<()> {
    if version != read {
        return Err(AppError::conflict("quality.stale").on_field("version"));
    }
    Ok(())
}

// ─────────────────────────── check points and checks ───────────────────────────

async fn point_row(handle: &Handle, id: &str) -> Result<PointRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {POINT_FIELDS} FROM type::record('check_point', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<PointRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("quality.no_such_point").on_field("id"))
}

/// Every check point, by name, searched by name.
pub async fn points(handle: &Handle, page: &Page) -> Result<Listing<PointRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {POINT_FIELDS} FROM check_point ORDER BY name LIMIT 1000"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<PointRow> = response.take(0).map_err(AppError::from)?;
    let wanted = page.searched().map(xlarge_platform::import::fold);
    Ok(Listing {
        rows: rows
            .into_iter()
            .filter(|row| {
                wanted
                    .as_deref()
                    .is_none_or(|wanted| xlarge_platform::import::fold(&row.name).contains(wanted))
            })
            .collect(),
        next_cursor: None,
    })
}

/// A check point and its last two hundred checks, newest first.
pub async fn point(handle: &Handle, id: &str) -> Result<Point> {
    let row = point_row(handle, id).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CHECK_FIELDS} FROM quality_check
             WHERE point = type::record('check_point', $id) AND {READ_IN}
             ORDER BY checked_at DESC LIMIT 200"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let checks: Vec<Check> = response.take(0).map_err(AppError::from)?;
    Ok(Point { row, checks })
}

pub async fn add_point(ctx: &Ctx, input: NewPoint) -> Result<PointRow> {
    let handle = ctx.handle();
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    if input.min_value.is_none() && input.max_value.is_none() {
        return Err(AppError::new("quality.no_tolerance").on_field("minValue"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('check_point', $id) SET name = $name, unit = $unit ?? NONE,
                 min_value = IF ($min ?? NONE) = NONE THEN NONE ELSE type::decimal($min) END,
                 max_value = IF ($max ?? NONE) = NONE THEN NONE ELSE type::decimal($max) END,
                 note = $note ?? NONE, scope = $scope ?? NONE;",
        )
        .bind("id", id.clone())
        .bind("name", name)
        .bind("unit", tidy(input.unit))
        .bind("min", input.min_value.map(|v| v.normalize().to_string()))
        .bind("max", input.max_value.map(|v| v.normalize().to_string()))
        .bind("note", tidy(input.note))
        .bind("scope", tidy(input.scope))
        .run()
        .await?;
    point_row(handle, &id).await
}

pub async fn update_point(ctx: &Ctx, change: PointChange) -> Result<PointRow> {
    let handle = ctx.handle();
    let found = point_row(handle, &change.id).await?;
    stale(found.version, change.version)?;
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('check_point', $id) SET
                 name = $name ?? name,
                 unit = IF $set_unit THEN $unit ?? NONE ELSE unit END,
                 min_value = IF $set_min = false THEN min_value
                             ELSE IF ($min ?? NONE) = NONE THEN NONE ELSE type::decimal($min) END,
                 max_value = IF $set_max = false THEN max_value
                             ELSE IF ($max ?? NONE) = NONE THEN NONE ELSE type::decimal($max) END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 scope = IF $set_scope THEN $scope ?? NONE ELSE scope END,
                 active = $active ?? active,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"quality.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("name", tidy(change.name))
        .bind("set_unit", change.unit.is_some())
        .bind("unit", tidy(change.unit.flatten()))
        .bind("set_min", change.min_value.is_some())
        .bind(
            "min",
            change
                .min_value
                .flatten()
                .map(|v| v.normalize().to_string()),
        )
        .bind("set_max", change.max_value.is_some())
        .bind(
            "max",
            change
                .max_value
                .flatten()
                .map(|v| v.normalize().to_string()),
        )
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_scope", change.scope.is_some())
        .bind("scope", tidy(change.scope.flatten()))
        .bind("active", change.active)
        .run()
        .await?;
    point_row(handle, &found.id).await
}

/// Whether a value lies within a tolerance, inclusive at both ends (753).
pub fn passes(value: Decimal, min: Option<Decimal>, max: Option<Decimal>) -> bool {
    min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
}

async fn check(handle: &Handle, id: &str) -> Result<Check> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CHECK_FIELDS} FROM type::record('quality_check', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Check> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("quality.check_not_written"))
}

/// A value recorded against a point; failing, it opens a nonconformity in the
/// same write.
pub async fn record_check(ctx: &Ctx, input: NewCheck) -> Result<Check> {
    let handle = ctx.handle();
    let point = point_row(handle, &input.id).await?;
    if !point.active {
        return Err(AppError::new("quality.point_put_away").on_field("id"));
    }
    let passed = passes(input.value, point.min_value, point.max_value);
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    let made_on = tidy(input.made_on);
    let body = "CREATE type::record('quality_check', $id) SET
                    company = type::record('company', $company),
                    point = type::record('check_point', $point), value = type::decimal($value),
                    min_value = IF ($min ?? NONE) = NONE THEN NONE ELSE type::decimal($min) END,
                    max_value = IF ($max ?? NONE) = NONE THEN NONE ELSE type::decimal($max) END,
                    passed = $passed, made_on = $made_on ?? NONE, note = $note ?? NONE,
                    checked_by = type::record('app_user', $by);";
    let _one_at_a_time = series::hold(handle).await;
    let statement = if passed {
        handle.guarded(body)
    } else {
        let take = numbered(
            handle,
            &ctx.today().to_string(),
            NONCONFORMITY_SERIES,
            "UYG-",
        )
        .await?;
        // Facts, not words: the point, the value and where it was made.
        handle
            .guarded(format!(
                "{body}
                 {take}
                 CREATE nonconformity SET number = $number, title = $title, source = 'check',
                     company = type::record('company', $company),
                     severity = 'minor', from_check = type::record('quality_check', $id),
                     created_by = type::record('app_user', $by);"
            ))
            .bind(
                "title",
                match &made_on {
                    Some(on) => format!("{} · {} · {}", point.name, input.value.normalize(), on),
                    None => format!("{} · {}", point.name, input.value.normalize()),
                },
            )
    };
    statement
        .bind("id", id.clone())
        .bind("company", company)
        .bind("point", point.id.clone())
        .bind("value", input.value.normalize().to_string())
        .bind("min", point.min_value.map(|v| v.normalize().to_string()))
        .bind("max", point.max_value.map(|v| v.normalize().to_string()))
        .bind("passed", passed)
        .bind("made_on", made_on)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    check(handle, &id).await
}

// ─────────────────────────── nonconformities ───────────────────────────

fn nonconformity_of(row: NonconformityRow) -> Nonconformity {
    Nonconformity {
        open: row.state == "open",
        investigating: row.state == "investigating",
        done: row.state == "closed" || row.state == "cancelled",
        row,
    }
}

pub async fn nonconformity(handle: &Handle, id: &str) -> Result<Nonconformity> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {NONCONFORMITY_FIELDS} FROM type::record('nonconformity', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<NonconformityRow> = response.take(0).map_err(AppError::from)?;
    found
        .map(nonconformity_of)
        .ok_or_else(|| AppError::not_found("quality.no_such_nonconformity").on_field("id"))
}

/// A page of nonconformities, newest first, by number or title and state —
/// the ones still open unless asked.
pub async fn nonconformities(
    handle: &Handle,
    page: Page,
    filter: StateFilter,
) -> Result<Listing<NonconformityRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state IN ['open', 'investigating']"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "nonconformity",
            fields: NONCONFORMITY_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &NonconformityRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn open_nonconformity(ctx: &Ctx, input: NewNonconformity) -> Result<Nonconformity> {
    let handle = ctx.handle();
    let title =
        tidy(Some(input.title)).ok_or_else(|| AppError::new("field.required").on_field("title"))?;
    let severity = severity(input.severity, "minor")?;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    let _one_at_a_time = series::hold(handle).await;
    let take = numbered(
        handle,
        &ctx.today().to_string(),
        NONCONFORMITY_SERIES,
        "UYG-",
    )
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('nonconformity', $id) SET number = $number, title = $title,
                 company = type::record('company', $company),
                 description = $description ?? NONE, source = 'manual', severity = $severity,
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("title", title)
        .bind("description", tidy(input.description))
        .bind("severity", severity)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    nonconformity(handle, &id).await
}

pub async fn update_nonconformity(ctx: &Ctx, change: NonconformityChange) -> Result<Nonconformity> {
    let handle = ctx.handle();
    let found = nonconformity(handle, &change.id).await?;
    stale(found.row.version, change.version)?;
    if found.done {
        return Err(AppError::new("quality.closed").on_field("state"));
    }
    let severity = match change.severity {
        Some(given) => Some(severity(Some(given), "")?),
        None => None,
    };
    let owner = match change.owner.clone().map(tidy) {
        Some(Some(email)) => Some(Some(
            xlarge_platform::identity::person_for_work(handle, &email, &found.row.company)
                .await
                .map_err(|_| {
                    AppError::not_found("quality.no_such_person")
                        .with("email", &email)
                        .on_field("owner")
                })?
                .id,
        )),
        Some(None) => Some(None),
        None => None,
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('nonconformity', $id) SET
                 title = $title ?? title,
                 description = IF $set_description THEN $description ?? NONE ELSE description END,
                 severity = $severity ?? severity,
                 owner = IF $set_owner = false THEN owner
                         ELSE IF ($owner ?? NONE) = NONE THEN NONE
                         ELSE type::record('app_user', $owner) END,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.row.id.clone())
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("set_description", change.description.is_some())
        .bind("description", tidy(change.description.flatten()))
        .bind("severity", severity)
        .bind("set_owner", owner.is_some())
        .bind("owner", owner.flatten())
        .run()
        .await?;
    nonconformity(handle, &found.row.id).await
}

fn can_step(found: &Nonconformity, from: &str, to: &str) -> bool {
    match to {
        "investigating" => found.open,
        "closed" => found.investigating,
        _ => from.contains(found.row.state.as_str()) && !found.done,
    }
}

fn closing_from(ctx: &Ctx, to: &str) -> Result<&'static str> {
    let from = match to {
        "closed" => "investigating",
        "cancelled" => {
            if !xlarge_platform::permission::allows_for(ctx.principal(), "quality.admin") {
                return Err(AppError::forbidden("quality.managers_cancel").on_field("state"));
            }
            "open investigating"
        }
        _ => return Err(AppError::new("quality.cannot_move").on_field("state")),
    };
    Ok(from)
}

pub(crate) fn outcomes(ctx: &Ctx, found: &Nonconformity) -> Vec<&'static str> {
    ["closed", "cancelled"]
        .into_iter()
        .filter(|to| closing_from(ctx, to).is_ok_and(|from| can_step(found, from, to)))
        .collect()
}

/// One step of a nonconformity, from the state the person saw (735).
pub async fn step_nonconformity(
    ctx: &Ctx,
    at: At,
    from: &str,
    to: &str,
    note: Option<String>,
) -> Result<Nonconformity> {
    let handle = ctx.handle();
    let found = nonconformity(handle, &at.id).await?;
    stale(found.row.version, at.version)?;
    if !can_step(&found, from, to) {
        return Err(AppError::new("quality.cannot_move").on_field("state"));
    }
    let note = tidy(note);
    if to != "investigating" && note.is_none() {
        return Err(AppError::new("quality.closing_needs_a_note").on_field("closingNote"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('nonconformity', $id) SET state = $to,
                 closing_note = $note ?? closing_note,
                 closed_at = IF $to IN ['closed', 'cancelled'] THEN time::now() ELSE NONE END,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.row.id.clone())
        .bind("to", to.to_string())
        .bind("note", note)
        .bind("version", at.version)
        .run()
        .await?;
    nonconformity(handle, &found.row.id).await
}

/// Closed with what was done, from investigating; or cancelled with why, by
/// somebody who may cancel, from open or investigating.
pub async fn close_nonconformity(ctx: &Ctx, input: Closing) -> Result<Nonconformity> {
    let to = tidy(input.state).unwrap_or_else(|| "closed".into());
    let from = closing_from(ctx, &to)?;
    step_nonconformity(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        from,
        &to,
        input.closing_note,
    )
    .await
}

/// Who may own a nonconformity, for a picker: the people of its company, or
/// with none named, of the one being worked in.
pub async fn people(
    handle: &Handle,
    page: &Page,
    work: xlarge_platform::identity::WorkOf,
) -> Result<Listing<crate::model::Person>> {
    let company = match work.id {
        Some(id) if company::several(handle) => Some(nonconformity(handle, &id).await?.row.company),
        _ => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(offered(listing))
}

/// Who may be given work on a record every company shares, for a picker:
/// everybody the person asking shares a company with.
pub async fn people_of_every_company(
    handle: &Handle,
    page: &Page,
) -> Result<Listing<crate::model::Person>> {
    Ok(offered(
        xlarge_platform::identity::people_for_work(handle, page).await?,
    ))
}

fn offered(listing: Listing<xlarge_platform::identity::User>) -> Listing<crate::model::Person> {
    Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| crate::model::Person {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    }
}

/// A laboratory result out of specification, from the laboratory's event:
/// a major nonconformity, once per sample test, in the company of what was
/// measured. The event names that company in `company`; one that names none
/// is the workspace's first company's.
pub async fn from_result(ctx: &Ctx, payload: &serde_json::Value) -> Result<()> {
    let handle = ctx.handle();
    let text = |field: &str| {
        payload
            .get(field)
            .map(|value| match value {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .filter(|text| !text.is_empty() && text != "null")
    };
    let Some(test) = text("sampleTest") else {
        return Ok(());
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE id FROM nonconformity WHERE from_result = $test AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("test", test.clone()))
        .await
        .map_err(AppError::from)?;
    let there: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if !there.is_empty() {
        return Ok(());
    }
    // Facts, not words: the sample, the parameter and the value.
    let title = [text("sampleCode"), text("parameter"), text("value")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let company = company::write_company(handle, text("company").as_deref())?;
    let _one_at_a_time = series::hold(handle).await;
    let take = numbered(
        handle,
        &ctx.today().to_string(),
        NONCONFORMITY_SERIES,
        "UYG-",
    )
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE nonconformity SET number = $number, title = $title, source = 'result',
                 company = type::record('company', $company),
                 severity = 'major', from_result = $test;"
        ))
        .bind(
            "title",
            if title.is_empty() {
                test.clone()
            } else {
                title
            },
        )
        .bind("company", company)
        .bind("test", test)
        .run()
        .await
        .map(|_| ())
        // The other delivery wrote this result's one nonconformity. That row
        // stands, so this delivery is done (`nonconformity_from_result`).
        .or_else(|err| {
            if err.code == "db.duplicate" {
                Ok(())
            } else {
                Err(err)
            }
        })
}

// ─────────────────────────── incidents ───────────────────────────

pub async fn incident(handle: &Handle, id: &str) -> Result<Incident> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {INCIDENT_FIELDS} FROM type::record('incident', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<IncidentRow> = response.take(0).map_err(AppError::from)?;
    found
        .map(|row| Incident {
            open: row.state == "open",
            row,
        })
        .ok_or_else(|| AppError::not_found("quality.no_such_incident").on_field("id"))
}

pub async fn incidents(
    handle: &Handle,
    page: Page,
    filter: StateFilter,
) -> Result<Listing<IncidentRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state = 'open'"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "incident",
            fields: INCIDENT_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &IncidentRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn report_incident(ctx: &Ctx, input: NewIncident) -> Result<Incident> {
    let handle = ctx.handle();
    let title =
        tidy(Some(input.title)).ok_or_else(|| AppError::new("field.required").on_field("title"))?;
    let severity = severity(input.severity, "minor")?;
    let happened_on = match tidy(input.happened_on) {
        Some(day) => a_day(&day, "happenedOn")?,
        None => ctx.today().to_string(),
    };
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    let _one_at_a_time = series::hold(handle).await;
    let take = numbered(handle, &happened_on, INCIDENT_SERIES, "OLY-").await?;
    series::resume(handle, INCIDENT_SERIES, &happened_on[..4], async {
        handle
            .conn()
            .query("SELECT VALUE number FROM incident")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('incident', $id) SET number = $number, title = $title,
                 company = type::record('company', $company),
                 description = $description ?? NONE, severity = $severity,
                 happened_on = $happened_on, created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("title", title)
        .bind("description", tidy(input.description))
        .bind("severity", severity)
        .bind("happened_on", happened_on)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    incident(handle, &id).await
}

pub async fn close_incident(ctx: &Ctx, input: Closing) -> Result<Incident> {
    let handle = ctx.handle();
    let found = incident(handle, &input.id).await?;
    stale(found.row.version, input.version)?;
    if !found.open {
        return Err(AppError::new("quality.cannot_move").on_field("state"));
    }
    let note = tidy(input.closing_note)
        .ok_or_else(|| AppError::new("quality.closing_needs_a_note").on_field("closingNote"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('incident', $id) SET state = 'closed', closing_note = $note,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.row.id.clone())
        .bind("note", note)
        .bind("version", input.version)
        .run()
        .await?;
    incident(handle, &found.row.id).await
}

/// An open incident escalated to a nonconformity, once (726, 754): the
/// nonconformity carries its words and its severity.
pub async fn escalate(ctx: &Ctx, at: At) -> Result<Nonconformity> {
    let handle = ctx.handle();
    let found = incident(handle, &at.id).await?;
    stale(found.row.version, at.version)?;
    if !found.open {
        return Err(AppError::new("quality.escalated_once").on_field("state"));
    }
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    let _one_at_a_time = series::hold(handle).await;
    let take = numbered(
        handle,
        &ctx.today().to_string(),
        NONCONFORMITY_SERIES,
        "UYG-",
    )
    .await?;
    handle
        .guarded(format!(
            "LET $incident = type::record('incident', $from);
             {take}
             CREATE type::record('nonconformity', $id) SET number = $number,
                 title = $incident.title, description = $incident.description,
                 company = $incident.company ?? type::record('company', 'the'),
                 source = 'incident', severity = $incident.severity,
                 from_incident = $incident, created_by = type::record('app_user', $by);
             LET $changed = (UPDATE type::record('incident', $from) SET state = 'escalated',
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id.clone())
        .bind("from", found.row.id.clone())
        .bind("version", at.version)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await
        // Escalated by somebody else at the same moment: the incident's one
        // nonconformity is theirs (`nonconformity_from_incident`).
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::new("quality.escalated_once").on_field("state")
            } else {
                err
            }
        })?;
    nonconformity(handle, &id).await
}
