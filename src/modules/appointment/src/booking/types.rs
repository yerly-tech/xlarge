use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Kind, NewType, TypeChange, TypeFilter, TypeRow};

use super::{STALE, a_time};

const TYPE_FIELDS: &str = "record::id(id) AS id, name, minutes, capacity, bookable, days, opens, closes, archived, version";

/// "1-5" or "1,3,5", Monday 1 to Sunday 7, each once and in order.
pub fn weekdays_of(text: &str) -> Result<Vec<i64>> {
    let mut days: Vec<i64> = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let bad = || AppError::new("appointment.bad_weekdays").on_field("weekdays");
        let (from, to) = match part.split_once('-') {
            Some((from, to)) => (from.trim(), to.trim()),
            None => (part, part),
        };
        let from: i64 = from.parse().map_err(|_| bad())?;
        let to: i64 = to.parse().map_err(|_| bad())?;
        if !(1..=7).contains(&from) || !(1..=7).contains(&to) || from > to {
            return Err(bad());
        }
        days.extend(from..=to);
    }
    days.sort_unstable();
    days.dedup();
    if days.is_empty() {
        return Err(AppError::new("appointment.bad_weekdays").on_field("weekdays"));
    }
    Ok(days)
}

/// The days as they are typed: runs written as "1-5".
pub fn weekdays_text(days: &[i64]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut at = 0;
    while at < days.len() {
        let mut end = at;
        while end + 1 < days.len() && days[end + 1] == days[end] + 1 {
            end += 1;
        }
        parts.push(if end > at {
            format!("{}-{}", days[at], days[end])
        } else {
            days[at].to_string()
        });
        at = end + 1;
    }
    parts.join(",")
}

/// The workspace's working days, where it keeps them (spec 112).
async fn working_days(ctx: &Ctx) -> Result<Vec<i64>> {
    if !ctx.workspace_has("attendance") {
        return Ok(vec![1, 2, 3, 4, 5]);
    }
    let (days, _) = xlarge_module_attendance::published::working_days(ctx.handle()).await?;
    let mut days: Vec<i64> = days.into_iter().map(i64::from).collect();
    days.sort_unstable();
    days.dedup();
    Ok(if days.is_empty() {
        vec![1, 2, 3, 4, 5]
    } else {
        days
    })
}

// ───────────────────────────── types ─────────────────────────────

pub async fn type_row(handle: &Handle, id: &str) -> Result<TypeRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TYPE_FIELDS} FROM type::record('appointment_type', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<TypeRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("appointment.no_such_type").with("id", id))
}

fn kind_of(row: TypeRow) -> Kind {
    Kind {
        weekdays: weekdays_text(&row.days),
        hours: format!("{} – {}", row.opens, row.closes),
        in_use: !row.archived,
        row,
    }
}

pub async fn kind(handle: &Handle, id: &str) -> Result<Kind> {
    Ok(kind_of(type_row(handle, id).await?))
}

/// The types, the latest first, searched by name; archived ones too.
pub async fn kinds(handle: &Handle, filter: TypeFilter) -> Result<Listing<Kind>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    let binds = page.query_binds();
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "appointment_type",
            fields: TYPE_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &TypeRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing.rows.into_iter().map(kind_of).collect(),
        next_cursor: listing.next_cursor,
    })
}

/// Every type, one page after another. The slot list and the portal need a
/// type that sits past the first page `kinds` would return on its own.
pub(super) async fn every_type(handle: &Handle) -> Result<Vec<Kind>> {
    let mut cursor = None;
    let mut rows = Vec::new();
    loop {
        let page = kinds(
            handle,
            TypeFilter {
                query: None,
                cursor,
                limit: Some(i64::from(xlarge_platform::page::MAX_LIMIT)),
            },
        )
        .await?;
        let finished = page.next_cursor.is_none();
        rows.extend(page.rows);
        if finished {
            break;
        }
        cursor = page.next_cursor;
    }
    Ok(rows)
}

/// A note or a reason, or nothing. Longer than the field allows is refused
/// here, before the write, rather than as a database value error.
pub(super) fn limited(
    text: Option<String>,
    field: &'static str,
    most: usize,
) -> Result<Option<String>> {
    let Some(text) = tidy(text) else {
        return Ok(None);
    };
    if text.chars().count() > most {
        return Err(AppError::new("appointment.too_long").on_field(field));
    }
    Ok(Some(text))
}

fn checked_name(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 120 {
        return Err(AppError::new("appointment.say_it").on_field("name"));
    }
    Ok(text.to_string())
}

fn checked_hours(opens: &str, closes: &str) -> Result<(String, String)> {
    let from = a_time(opens, "opens")?;
    let to = a_time(closes, "closes")?;
    if to <= from {
        return Err(AppError::new("appointment.closes_before_it_opens").on_field("closes"));
    }
    Ok((
        from.format("%H:%M").to_string(),
        to.format("%H:%M").to_string(),
    ))
}

/// A new type: its length, how many at once (one unless given), whether a
/// customer may book it, its days (the workspace's working days unless
/// given) and its hours.
pub async fn create_type(ctx: &Ctx, input: NewType) -> Result<Kind> {
    let name = checked_name(&input.name)?;
    if !(5..=480).contains(&input.minutes) {
        return Err(AppError::new("appointment.bad_minutes").on_field("minutes"));
    }
    let capacity = input.capacity.unwrap_or(1);
    if !(1..=100).contains(&capacity) {
        return Err(AppError::new("appointment.bad_capacity").on_field("capacity"));
    }
    let days = match tidy(input.weekdays) {
        Some(typed) => weekdays_of(&typed)?,
        None => working_days(ctx).await?,
    };
    let (opens, closes) = checked_hours(&input.opens, &input.closes)?;
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('appointment_type', $id) SET name = $name, minutes = $minutes,
                 capacity = $capacity, bookable = $bookable, days = $days, opens = $opens,
                 closes = $closes;",
        )
        .bind("id", &id)
        .bind("name", name)
        .bind("minutes", input.minutes)
        .bind("capacity", capacity)
        .bind("bookable", input.bookable.unwrap_or(false))
        .bind("days", days)
        .bind("opens", opens)
        .bind("closes", closes)
        .run()
        .await?;
    kind(ctx.handle(), &id).await
}

/// A type's name, how many at once, whether a customer may book it, its
/// days or its hours, at the version read; or it put away and back. Its
/// length stays, since the appointments already on its grid have it.
pub async fn update_type(ctx: &Ctx, change: TypeChange) -> Result<Kind> {
    let was = type_row(ctx.handle(), &change.id).await?;
    let name = change.name.as_deref().map(checked_name).transpose()?;
    if change
        .capacity
        .is_some_and(|capacity| !(1..=100).contains(&capacity))
    {
        return Err(AppError::new("appointment.bad_capacity").on_field("capacity"));
    }
    let days = tidy(change.weekdays)
        .map(|typed| weekdays_of(&typed))
        .transpose()?;
    let (opens, closes) = match (change.opens, change.closes) {
        (None, None) => (None, None),
        (opens, closes) => {
            let (opens, closes) = checked_hours(
                opens.as_deref().unwrap_or(&was.opens),
                closes.as_deref().unwrap_or(&was.closes),
            )?;
            (Some(opens), Some(closes))
        }
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('appointment_type', $id) SET
                 name = $name ?? name, capacity = $capacity ?? capacity,
                 bookable = $bookable ?? bookable, days = $days ?? days,
                 opens = $opens ?? opens, closes = $closes ?? closes,
                 archived = $archived ?? archived, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("name", name)
        .bind("capacity", change.capacity)
        .bind("bookable", change.bookable)
        .bind("days", days)
        .bind("opens", opens)
        .bind("closes", closes)
        .bind("archived", change.archived)
        .run()
        .await?;
    kind(ctx.handle(), &was.id).await
}
