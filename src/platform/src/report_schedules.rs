//! Reports sent on a schedule (spec 133).
//!
//! A leader names a screen — a list or a report, with its period where it is
//! read for one — the addresses it goes to, and how often: every day, a day
//! of the week or a day of the month, at an hour in the workspace's own time.
//! At its time the job `reports.deliver` draws the screen **as that person is
//! then** (`Ctx::as_scheduled_by`: their role and narrowing read at that
//! moment, reads only), exactly as the screen's own export would: its PDF and,
//! where it has rows, its CSV. The files are kept, and a mail for each address
//! is queued in the outbox, so it goes within the server's and the workspace's
//! mail limits as every other mail does (spec 076). Past what a mail carries
//! (`MOST_ATTACHED`) each file goes as a link of the workspace's own instead,
//! opening that one file for seven days. The files go after seven days.
//!
//! The previous system's schedule mailed its title and a line saying it was
//! sent, and nothing of the report (the private legacy feature map).
//!
//! What the screen is drawn with is the door's, which knows the screens: it
//! says so once (`render_with`).

use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;

/// The leaders' (spec 038): the owner and the managers.
pub const ADMIN: &str = "reports.admin";
/// Who opens from Files a run's file drawn across several companies: the
/// owner alone, who sees every company. A workspace
/// permission, so no manager holds it and no account can be given it.
const EVERY_COMPANYS: &str = "platform.admin";
/// The kind of the mail a run queues.
pub const KIND: &str = "reports.scheduled";
/// The screen a link to one kept file names (`shared`): the door opens the
/// file itself rather than drawing a screen.
pub const FILE_SURFACE: &str = "reports.file";
/// The most a run's files may come to and still be attached: what a mail
/// server takes without complaint once it is written out in base64.
pub const MOST_ATTACHED: usize = 7 * 1024 * 1024;
/// How long a link opens, and a run's files are kept.
pub const KEPT_DAYS: i64 = 7;
/// How long a run is remembered on its schedule's screen.
pub const RUNS_KEPT_DAYS: i64 = 365;
/// Addresses a schedule goes to, at most.
pub const MOST_RECIPIENTS: usize = 10;
/// Schedules a pass runs at most, per workspace.
const PER_PASS: i64 = 10;
/// The periods a scheduled screen may be read for: each one a preset that
/// moves with the day it is drawn on.
pub const PERIODS: [&str; 6] = [
    "today",
    "this_week",
    "this_month",
    "last_month",
    "this_quarter",
    "this_year",
];
/// How often.
pub const EVERY: [&str; 3] = ["day", "week", "month"];
/// The days of the week, Monday first, as a form names them.
pub const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

const STALE: &str = "{\"code\":\"reports.schedule_stale\",\"field\":\"version\"}";

/// What a screen is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Pdf,
    Csv,
    /// Not drawn: whether this person may have this screen sent, and its
    /// title. Asked when a schedule is written.
    Check,
}

/// A screen to draw.
#[derive(Debug, Clone)]
pub struct Rendering {
    pub surface: String,
    pub period: Option<String>,
    pub language: String,
    pub shape: Shape,
}

/// A screen drawn: its title (a code), the file's name in the language it was
/// drawn in, and the file.
#[derive(Debug, Clone, Default)]
pub struct Rendered {
    pub title: String,
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// What draws a screen: the door, which knows the screens.
pub type Renderer = Arc<
    dyn Fn(Ctx, Rendering) -> futures::future::BoxFuture<'static, Result<Rendered>> + Send + Sync,
>;

static RENDERER: OnceLock<Renderer> = OnceLock::new();

/// Say, once, how a screen is drawn. A second call is ignored.
pub fn render_with(renderer: Renderer) {
    let _ = RENDERER.set(renderer);
}

async fn render(ctx: Ctx, rendering: Rendering) -> Result<Rendered> {
    let renderer = RENDERER
        .get()
        .ok_or_else(|| AppError::internal("reports.no_renderer"))?;
    renderer(ctx, rendering).await
}

/// One schedule, as its screens show it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub title: String,
    pub surface: String,
    /// The screen's title, a code.
    pub screen: String,
    pub period: Option<String>,
    pub language: String,
    /// The addresses it goes to, as the form shows them: comma and space.
    pub recipients: String,
    pub every: String,
    pub hour: i64,
    pub weekday: Option<i64>,
    /// The same, as a form's choice names it.
    pub weekday_name: Option<String>,
    pub day: Option<i64>,
    pub active: bool,
    pub next_at: DateTime<Utc>,
    pub last_at: Option<DateTime<Utc>>,
    pub last_state: Option<String>,
    pub made_by: String,
    pub made_by_email: Option<String>,
    pub version: i64,
}

const FIELDS: &str = "record::id(id) AS id, title, surface, screen, period, language,
     array::join(recipients, ', ') AS recipients, every, hour, weekday,
     IF weekday = NONE THEN NONE ELSE ['monday', 'tuesday', 'wednesday', 'thursday', 'friday',
         'saturday', 'sunday'][weekday - 1] END AS weekday_name,
     day, active, next_at, last_at,
     { LET $schedule = $this.id;
         (SELECT VALUE state FROM report_run WHERE schedule = $schedule ORDER BY at DESC LIMIT 1)[0] }
         AS last_state,
     record::id(made_by) AS made_by, made_by.email AS made_by_email, version";

/// One time a schedule ran.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub at: DateTime<Utc>,
    pub state: String,
    pub why: Option<String>,
    pub bytes: i64,
    pub files: Vec<String>,
    pub until: Option<DateTime<Utc>>,
}

const RUN_FIELDS: &str = "record::id(id) AS id, at, state, why, bytes, files, until";

/// A schedule written: new with `version` 0, or changed at the version read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Writing {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    /// The screen; a schedule keeps the one it was written for.
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// The addresses as a person types them.
    pub recipients: String,
    pub every: String,
    #[serde(deserialize_with = "crate::wire::whole")]
    pub hour: i64,
    /// A week's day, `monday` to `sunday`.
    #[serde(default)]
    pub weekday: Option<String>,
    /// A month's day, 1 to 28.
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    pub day: Option<i64>,
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    pub version: Option<i64>,
}

/// A schedule paused, started again or removed, at the version read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    #[serde(deserialize_with = "crate::wire::whole")]
    pub version: i64,
}

/// Addresses as a person types them: separated by commas, semicolons, spaces
/// or lines, each an address, each once, at most `MOST_RECIPIENTS`.
pub fn addresses_of(text: &str) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for one in text.split([',', ';', ' ', '\n']).map(str::trim) {
        if one.is_empty() {
            continue;
        }
        let one = one.to_lowercase();
        if one.parse::<lettre::Address>().is_err() {
            return Err(AppError::new("field.not_an_email")
                .with("address", one)
                .on_field("recipients"));
        }
        if !found.contains(&one) {
            found.push(one);
        }
    }
    if found.is_empty() {
        return Err(AppError::new("field.required").on_field("recipients"));
    }
    if found.len() > MOST_RECIPIENTS {
        return Err(AppError::new("reports.too_many_addresses")
            .with("most", MOST_RECIPIENTS)
            .on_field("recipients"));
    }
    Ok(found)
}

/// When a schedule runs next after a moment: at its hour, in the
/// workspace's own time, on every day, on its day of the week or on its day
/// of the month. An hour a clock change skips is the first that exists
/// after it.
pub fn next_after(
    every: &str,
    hour: i64,
    weekday: Option<i64>,
    day: Option<i64>,
    after: DateTime<Utc>,
    timezone: &str,
) -> Result<DateTime<Utc>> {
    let zone: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::UTC);
    let hour = u32::try_from(hour).map_err(|_| AppError::new("reports.bad_hour"))?;
    let mut date = after.with_timezone(&zone).date_naive();
    // A month's 28th is never more than a month and a few days away.
    for _ in 0..40 {
        let fits = match every {
            "day" => true,
            "week" => weekday == Some(i64::from(date.weekday().number_from_monday())),
            "month" => day == Some(i64::from(date.day())),
            _ => return Err(AppError::new("reports.unknown_every").on_field("every")),
        };
        if fits {
            let at = (hour..24).find_map(|hour| {
                date.and_hms_opt(hour, 0, 0)
                    .and_then(|local| zone.from_local_datetime(&local).earliest())
            });
            if let Some(at) = at.map(|at| at.with_timezone(&Utc))
                && at > after
            {
                return Ok(at);
            }
        }
        date = date
            .succ_opt()
            .ok_or_else(|| AppError::internal("reports.no_next_time"))?;
    }
    Err(AppError::internal("reports.no_next_time"))
}

/// Every schedule, the next first.
pub async fn list(handle: &Handle) -> Result<Vec<Schedule>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM report_schedule ORDER BY active DESC, next_at ASC LIMIT 500"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn get(handle: &Handle, id: &str) -> Result<Schedule> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('report_schedule', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Schedule> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("reports.no_such_schedule").with("id", id))
}

/// A schedule's runs, the newest first.
pub async fn runs(handle: &Handle, id: &str) -> Result<Vec<Run>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM report_run
             WHERE schedule = type::record('report_schedule', $id)
             ORDER BY at DESC LIMIT 50"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Whether this person may change a schedule: its maker, or an owner of the
/// workspace. Another leader, a manager of another company
/// among them, may not: the schedule runs as its maker, so a change of
/// theirs would send what the maker reads to addresses the maker never
/// named. Who made it never changes with an edit.
fn may_change(ctx: &Ctx, schedule: &Schedule) -> Result<()> {
    if schedule.made_by == ctx.actor() || ctx.role() == Role::Owner {
        return Ok(());
    }
    Err(AppError::forbidden("reports.schedule_not_yours").with("id", schedule.id.clone()))
}

/// A schedule written by a leader: the screen must be one they may have
/// sent, asked of the door as the delivery will ask it. A schedule changed is
/// its maker's or an owner's to change (`may_change`).
pub async fn write(ctx: &Ctx, writing: Writing) -> Result<Schedule> {
    let title = writing.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(AppError::new("reports.say_the_title").on_field("title"));
    }
    let recipients = addresses_of(&writing.recipients)?;
    let every = writing.every.trim().to_string();
    if !EVERY.contains(&every.as_str()) {
        return Err(AppError::new("reports.unknown_every").on_field("every"));
    }
    if !(0..=23).contains(&writing.hour) {
        return Err(AppError::new("reports.bad_hour").on_field("hour"));
    }
    let weekday = match every.as_str() {
        "week" => {
            let named = crate::wire::tidy(writing.weekday.clone()).unwrap_or_default();
            let at = WEEKDAYS
                .iter()
                .position(|day| *day == named)
                .ok_or_else(|| AppError::new("reports.say_the_weekday").on_field("weekday"))?;
            Some(i64::try_from(at).unwrap_or(0) + 1)
        }
        _ => None,
    };
    let day = match every.as_str() {
        "month" => match writing.day {
            Some(day) if (1..=28).contains(&day) => Some(day),
            _ => return Err(AppError::new("reports.say_the_day").on_field("day")),
        },
        _ => None,
    };
    // `own`: the period the screen opens on, whatever it is that day.
    let period = crate::wire::tidy(writing.period.clone()).filter(|period| period != "own");
    if let Some(period) = &period
        && !PERIODS.contains(&period.as_str())
    {
        return Err(AppError::new("reports.unknown_period").on_field("period"));
    }
    let language = crate::wire::tidy(writing.language.clone()).unwrap_or_else(|| "tr".into());
    if !crate::i18n::LANGUAGES.contains(&language.as_str()) {
        return Err(AppError::new("reports.unknown_language").on_field("language"));
    }
    let next_at = next_after(
        &every,
        writing.hour,
        weekday,
        day,
        ctx.now(),
        ctx.timezone(),
    )?;
    let version = writing.version.unwrap_or(0);

    if version == 0 {
        let surface = crate::wire::tidy(writing.surface.clone())
            .ok_or_else(|| AppError::new("field.required").on_field("surface"))?;
        // The door says whether this person may have this screen sent, as
        // the delivery will, and what the screen is called.
        let checked = render(
            ctx.clone(),
            Rendering {
                surface: surface.clone(),
                period: period.clone(),
                language: language.clone(),
                shape: Shape::Check,
            },
        )
        .await
        .map_err(|err| err.on_field("surface"))?;
        let id = crate::ids::new_id();
        ctx.handle()
            .guarded(
                "CREATE type::record('report_schedule', $id) SET title = $title,
                     surface = $surface, screen = $screen, period = $period ?? NONE,
                     language = $language, recipients = $recipients, every = $every,
                     hour = $hour, weekday = $weekday ?? NONE, day = $day ?? NONE,
                     next_at = <datetime> $next_at,
                     made_by = type::record('app_user', $me);",
            )
            .bind("id", &id)
            .bind("title", title)
            .bind("surface", surface)
            .bind("screen", checked.title)
            .bind("period", period)
            .bind("language", language)
            .bind("recipients", recipients)
            .bind("every", every)
            .bind("hour", writing.hour)
            .bind("weekday", weekday)
            .bind("day", day)
            .bind("next_at", next_at.to_rfc3339())
            .bind("me", ctx.actor())
            .run()
            .await?;
        return get(ctx.handle(), &id).await;
    }

    let id = crate::wire::tidy(writing.id.clone())
        .ok_or_else(|| AppError::new("field.required").on_field("id"))?;
    let before = get(ctx.handle(), &id).await?;
    may_change(ctx, &before)?;
    // The screen stays the one it was written for; its period, its language
    // and who may have it are asked again, as at first.
    let checked = render(
        ctx.clone(),
        Rendering {
            surface: before.surface.clone(),
            period: period.clone(),
            language: language.clone(),
            shape: Shape::Check,
        },
    )
    .await
    .map_err(|err| err.on_field("surface"))?;
    ctx.remember(&before);
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('report_schedule', $id) SET title = $title,
                 screen = $screen, period = $period ?? NONE, language = $language,
                 recipients = $recipients, every = $every, hour = $hour,
                 weekday = $weekday ?? NONE, day = $day ?? NONE,
                 next_at = <datetime> $next_at, version += 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &id)
        .bind("title", title)
        .bind("screen", checked.title)
        .bind("period", period)
        .bind("language", language)
        .bind("recipients", recipients)
        .bind("every", every)
        .bind("hour", writing.hour)
        .bind("weekday", weekday)
        .bind("day", day)
        .bind("next_at", next_at.to_rfc3339())
        .bind("version", version)
        .run()
        .await?;
    get(ctx.handle(), &id).await
}

/// A schedule paused or started again, at the version read. Started again,
/// it runs next at its next time from now, not at every time it missed.
pub async fn set_active(ctx: &Ctx, at: At, active: bool) -> Result<Schedule> {
    let before = get(ctx.handle(), &at.id).await?;
    may_change(ctx, &before)?;
    let next_at = next_after(
        &before.every,
        before.hour,
        before.weekday,
        before.day,
        ctx.now(),
        ctx.timezone(),
    )?;
    ctx.remember(&before);
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('report_schedule', $id) SET active = $active,
                 next_at = <datetime> $next_at, version += 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", at.id.trim())
        .bind("active", active)
        .bind("next_at", next_at.to_rfc3339())
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx.handle(), &at.id).await
}

/// A schedule removed, at the version read, with its runs; their files go
/// in the night's sweep.
pub async fn remove(ctx: &Ctx, at: At) -> Result<serde_json::Value> {
    let before = get(ctx.handle(), &at.id).await?;
    may_change(ctx, &before)?;
    ctx.remember(&before);
    ctx.handle()
        .guarded(format!(
            "LET $gone = (DELETE type::record('report_schedule', $id)
                 WHERE version = $version RETURN BEFORE);
             IF array::len($gone) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", at.id.trim())
        .bind("version", at.version)
        .run()
        .await?;
    Ok(serde_json::json!({ "removed": at.id, "next": { "screen": "screen:reports.schedules" } }))
}

mod actions;
mod deliver;
mod forget;

pub use actions::*;
pub use deliver::*;
pub use forget::*;

#[cfg(test)]
mod tests;
