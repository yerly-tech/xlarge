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

use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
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

/// What one pass did.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Delivered {
    pub attached: usize,
    pub linked: usize,
    pub not_allowed: usize,
    pub not_made: usize,
    /// Claimed by another worker first.
    pub taken_by_another: usize,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Due {
    id: String,
    version: i64,
}

/// Run the schedules that are due (the job `reports.deliver`), as the
/// machine: each claimed at the version read and moved on to its next time
/// in the same statement, so two workers never run one twice, and a
/// schedule whose run fails is not run again until its next time.
pub async fn deliver(ctx: &Ctx) -> Result<Delivered> {
    deliver_carrying(
        ctx,
        Carrying {
            most: MOST_ATTACHED,
            address: crate::mail::address_of(ctx.tenant()),
        },
    )
    .await
}

/// What a run's mail carries: its files up to `most` bytes, a link past
/// them to the workspace's `address`.
#[derive(Debug, Clone)]
pub struct Carrying {
    pub most: usize,
    pub address: Option<String>,
}

/// `deliver`, told what a mail carries.
pub async fn deliver_carrying(ctx: &Ctx, carrying: Carrying) -> Result<Delivered> {
    let handle = ctx.handle();
    let mut done = Delivered::default();
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, version FROM report_schedule
             WHERE active = true AND next_ns <= time::nano()
             ORDER BY next_at LIMIT $limit",
        )
        .bind(("limit", PER_PASS))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Due> = found.take(0).map_err(AppError::from)?;
    for one in due {
        let schedule = get(handle, &one.id).await?;
        if schedule.version != one.version {
            done.taken_by_another += 1;
            continue;
        }
        let next_at = next_after(
            &schedule.every,
            schedule.hour,
            schedule.weekday,
            schedule.day,
            ctx.now(),
            ctx.timezone(),
        )?;
        let mut claimed = handle
            .guarded(
                "LET $claimed = (UPDATE type::record('report_schedule', $id) SET
                     next_at = <datetime> $next_at, last_at = time::now(), version += 1
                     WHERE version = $version AND active = true AND next_ns <= time::nano()
                     RETURN VALUE record::id(id));
                 RETURN $claimed;",
            )
            .bind("id", one.id.as_str())
            .bind("next_at", next_at.to_rfc3339())
            .bind("version", one.version)
            .run()
            .await?;
        let claimed: Vec<String> = claimed.answer()?;
        if claimed.is_empty() {
            done.taken_by_another += 1;
            continue;
        }
        match run_one(ctx, &schedule, &carrying).await? {
            State::Attached => done.attached += 1,
            State::Linked => done.linked += 1,
            State::NotAllowed => done.not_allowed += 1,
            State::NotMade => done.not_made += 1,
        }
    }
    Ok(done)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Attached,
    Linked,
    NotAllowed,
    NotMade,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Attached => "attached",
            State::Linked => "linked",
            State::NotAllowed => "not_allowed",
            State::NotMade => "not_made",
        }
    }
}

/// One schedule's run: drawn as its person, kept, queued; or why not, said
/// on the run and on its person's bell.
async fn run_one(ctx: &Ctx, schedule: &Schedule, carrying: &Carrying) -> Result<State> {
    let run = crate::ids::new_id();
    let refused = |err: &AppError| {
        if err.status == 401 || err.status == 403 {
            State::NotAllowed
        } else {
            State::NotMade
        }
    };
    // As that person is now: one disabled, gone, or no longer a leader has
    // nothing sent in their name.
    let person = match ctx.as_scheduled_by(&schedule.made_by).await {
        Ok(person) if crate::permission::allows_for(person.principal(), ADMIN) => person,
        Ok(_) => {
            return failed(
                ctx,
                schedule,
                &run,
                State::NotAllowed,
                "reports.no_longer_a_leader",
            )
            .await;
        }
        Err(err) => return failed(ctx, schedule, &run, State::NotAllowed, &err.code).await,
    };
    let drawn = |shape| {
        render(
            person.clone(),
            Rendering {
                surface: schedule.surface.clone(),
                period: schedule.period.clone(),
                language: schedule.language.clone(),
                shape,
            },
        )
    };
    let pdf = match drawn(Shape::Pdf).await {
        Ok(pdf) => pdf,
        Err(err) => return failed(ctx, schedule, &run, refused(&err), &err.code).await,
    };
    let csv = match drawn(Shape::Csv).await {
        Ok(csv) => csv,
        Err(err) => return failed(ctx, schedule, &run, refused(&err), &err.code).await,
    };
    // A CSV that is only its heading has no rows to carry.
    let has_rows = String::from_utf8_lossy(&csv.bytes)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
        > 1;
    let mut files: Vec<Rendered> = vec![pdf];
    if has_rows {
        files.push(csv);
    }
    let bytes: usize = files.iter().map(|file| file.bytes.len()).sum();
    // Past what a mail carries, a link needs the workspace's address: said
    // before anything is kept.
    let linked_at = match (bytes <= carrying.most, carrying.address.clone()) {
        (true, _) => None,
        (false, Some(address)) => Some(address),
        (false, None) => {
            return failed(
                ctx,
                schedule,
                &run,
                State::NotMade,
                "reports.too_large_no_address",
            )
            .await;
        }
    };
    // Kept in the company of the person it was drawn for, and opened from
    // Files only by those who may read it: that company's leaders, or, for a
    // report drawn across several companies, the owner, who sees them all.
    // The mail and the link read it as the machine.
    let scope = person.handle().company_scope();
    let company = scope
        .current
        .clone()
        .unwrap_or_else(|| crate::identity::DEFAULT_COMPANY.to_string());
    let readers = if scope.restricted && scope.companies.len() == 1 {
        ADMIN
    } else {
        EVERY_COMPANYS
    };
    let mut kept: Vec<(String, String)> = Vec::new();
    for file in files {
        let attached = crate::files::attach_walled(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            &schedule.made_by,
            crate::files::NewAttachment {
                name: &file.name,
                content_type: &file.content_type,
                bytes: file.bytes,
                about: Some(format!("report_run:{run}")),
                retention: crate::files::Retention::Scratch,
            },
            Some(crate::files::Wall {
                company: &company,
                read_permission: readers,
            }),
        )
        .await?;
        kept.push((attached.id, file.name));
    }
    let ids: Vec<String> = kept.iter().map(|(id, _)| id.clone()).collect();
    let day = ctx.today().date.to_string();
    let say =
        |code: &str, params: &[(&str, &str)]| crate::i18n::say(&schedule.language, code, params);
    let subject = say(
        "reports.scheduled_mail.subject",
        &[("title", &schedule.title), ("day", &day)],
    );
    let (state, body, files, until) = match linked_at {
        None => {
            let body = say(
                "reports.scheduled_mail.attached",
                &[("title", &schedule.title), ("day", &day)],
            );
            (State::Attached, body, ids.clone(), None)
        }
        Some(address) => {
            let until = ctx.now() + Duration::days(KEPT_DAYS);
            let mut links = Vec::new();
            for (id, name) in &kept {
                let shared = crate::shared::Shared::new(
                    ctx.tenant(),
                    FILE_SURFACE,
                    id,
                    &schedule.language,
                    until,
                );
                let token = crate::shared::sign(ctx.handle(), &shared, None).await?;
                links.push(format!(
                    "{name}: {}/api/v1/shared/{token}",
                    address.trim_end_matches('/')
                ));
            }
            let body = say(
                "reports.scheduled_mail.linked",
                &[
                    ("title", &schedule.title),
                    ("day", &day),
                    ("until", &until.date_naive().to_string()),
                    ("links", &links.join("\n")),
                ],
            );
            (State::Linked, body, Vec::new(), Some(until))
        }
    };
    ctx.handle()
        .guarded(
            "CREATE type::record('report_run', $run) SET
                 schedule = type::record('report_schedule', $schedule), state = $state,
                 bytes = $bytes, files = $files, until = IF $until THEN <datetime> $until ELSE NONE END;",
        )
        .bind("run", &run)
        .bind("schedule", &schedule.id)
        .bind("state", state.as_str())
        .bind("bytes", i64::try_from(bytes).unwrap_or(i64::MAX))
        .bind("files", ids)
        .bind("until", until.map(|at: DateTime<Utc>| at.to_rfc3339()))
        .run()
        .await?;
    for address in schedule
        .recipients
        .split(", ")
        .filter(|address| !address.is_empty())
    {
        crate::outgoing::queue(
            ctx,
            crate::outgoing::Outgoing {
                kind: KIND.into(),
                about: format!("report_run:{run}"),
                address: address.to_string(),
                subject: subject.clone(),
                body: body.clone(),
                files: files.clone(),
                draft: false,
                for_whom: None,
            },
        )
        .await?;
    }
    Ok(state)
}

/// A run that sent nothing: said on the run, and once a day on its person's
/// bell.
async fn failed(
    ctx: &Ctx,
    schedule: &Schedule,
    run: &str,
    state: State,
    why: &str,
) -> Result<State> {
    ctx.handle()
        .guarded(
            "CREATE type::record('report_run', $run) SET
                 schedule = type::record('report_schedule', $schedule), state = $state,
                 why = $why;",
        )
        .bind("run", run)
        .bind("schedule", &schedule.id)
        .bind("state", state.as_str())
        .bind("why", why)
        .run()
        .await?;
    crate::notify::raise(
        ctx.handle(),
        crate::notify::Message::to(
            crate::notify::To::Person(schedule.made_by.clone()),
            "reports.alert.schedule_failed",
        )
        .at(crate::notify::Level::Warning)
        .with(serde_json::json!({ "title": schedule.title }))
        .pointing_at("screen:reports.schedule")
        .once_about(
            format!("reports.schedule_failed@{}", ctx.today().date),
            schedule.id.clone(),
        ),
    )
    .await?;
    Ok(state)
}

/// The files of runs past their seven days removed, and runs past their year
/// (the job `reports.forget`). A file still waiting in the outbox stays until
/// its mail has gone or been given up. Says how many files went.
pub async fn forget(ctx: &Ctx) -> Result<usize> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Old {
        id: String,
        files: Vec<String>,
    }
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, files FROM report_run
             WHERE array::len(files) > 0 AND at < time::now() - {KEPT_DAYS}d
               AND {{ LET $run = $this.id;
                   LET $about = 'report_run:' + record::id($run);
                   count(SELECT id FROM mail WHERE about = $about
                       AND state IN ['waiting', 'sending', 'draft']) = 0 }}
             ORDER BY id LIMIT 200"
        ))
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = found.take(0).map_err(AppError::from)?;
    let mut removed = 0;
    for run in old {
        for file in &run.files {
            match crate::files::remove(ctx.handle(), ctx.files(), file).await {
                Ok(()) => removed += 1,
                Err(err) if err.status == 404 => {}
                Err(err) => return Err(err),
            }
        }
        ctx.handle()
            .guarded("UPDATE type::record('report_run', $id) SET files = [];")
            .bind("id", run.id.as_str())
            .run()
            .await?;
    }
    ctx.handle()
        .guarded(format!(
            "DELETE report_run WHERE at < time::now() - {RUNS_KEPT_DAYS}d
                 OR record::exists(schedule) = false;"
        ))
        .run()
        .await?;
    Ok(removed)
}

/// Whether a kept file is one a run of a schedule keeps and its link may
/// open: a link names the file, and opens only that.
pub async fn is_a_run_s_file(handle: &Handle, file: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM report_run WHERE $file IN files ORDER BY id LIMIT 1",
        )
        .bind(("file", file.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// The schedules' actions (spec 133).
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    use crate::wire::read;
    vec![
        ActionDef {
            name: "reports.deliver",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the reports whose time has come, each as its person would see it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let done = deliver(&ctx).await?;
                    serde_json::to_value(done).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.forget",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Remove the files of scheduled reports older than seven days",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let removed = forget(&ctx).await?;
                    Ok(serde_json::json!({ "removed": removed }))
                })
            },
        },
        ActionDef {
            name: "reports.schedules",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every report sent on a schedule: what, to whom, how often and when next",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: crate::page::Page = read(input)?;
                    let typed = page.searched().map(crate::import::fold);
                    let rows: Vec<Schedule> = list(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|row| {
                            typed.as_ref().is_none_or(|typed| {
                                crate::import::fold(&row.title).contains(typed.as_str())
                            })
                        })
                        .collect();
                    serde_json::to_value(crate::page::Listing::of_all(rows, &page))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.schedule",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One report sent on a schedule, and the times it ran",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(Deserialize)]
                    struct ById {
                        id: String,
                    }
                    let args: ById = read(input)?;
                    let schedule = get(ctx.handle(), &args.id).await?;
                    let runs = runs(ctx.handle(), &args.id).await?;
                    let mut out = serde_json::to_value(schedule)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    out["runs"] = serde_json::to_value(runs)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    Ok(out)
                })
            },
        },
        ActionDef {
            name: "reports.write_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a screen as a report on a schedule — its PDF and, with rows, its CSV — or change one",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Writing = read(input)?;
                    let written = write(&ctx, args).await?;
                    serde_json::to_value(written)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.pause_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop a scheduled report for now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    let paused = set_active(&ctx, args, false).await?;
                    serde_json::to_value(paused)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.resume_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a paused scheduled report again, from its next time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    let resumed = set_active(&ctx, args, true).await?;
                    serde_json::to_value(resumed)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.remove_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Remove a scheduled report",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    remove(&ctx, args).await
                })
            },
        },
    ]
}

/// The addresses a schedule goes to: masked, and kept out of the chain, as
/// the outbox's are (spec 076).
const ADDRESSED: &[&str] = &["recipients"];

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
            .single()
            .expect("a moment")
    }

    #[test]
    fn every_day_at_eight_in_istanbul_is_five_in_utc() {
        // 14 October 2026, a Wednesday, ten in the morning in Istanbul.
        let now = at(2026, 10, 14, 7);
        let next = next_after("day", 8, None, None, now, "Europe/Istanbul").expect("a time");
        assert_eq!(next, at(2026, 10, 15, 5));
        let next = next_after("day", 11, None, None, now, "Europe/Istanbul").expect("a time");
        assert_eq!(next, at(2026, 10, 14, 8));
    }

    #[test]
    fn a_week_s_day_and_a_month_s_day_are_found() {
        let now = at(2026, 10, 14, 7);
        // Monday the 19th, at eight there.
        let next = next_after("week", 8, Some(1), None, now, "Europe/Istanbul").expect("a time");
        assert_eq!(next, at(2026, 10, 19, 5));
        // The first of November.
        let next = next_after("month", 8, None, Some(1), now, "Europe/Istanbul").expect("a time");
        assert_eq!(next, at(2026, 11, 1, 5));
    }

    #[test]
    fn addresses_are_read_as_typed_and_held_to_ten() {
        let found = addresses_of("Ali@Example.com, veli@example.com;ali@example.com\nx@y.co")
            .expect("addresses");
        assert_eq!(found, ["ali@example.com", "veli@example.com", "x@y.co"]);
        assert_eq!(
            addresses_of("not an address").expect_err("refused").code,
            "field.not_an_email"
        );
        let many: Vec<String> = (0..11).map(|n| format!("p{n}@example.com")).collect();
        assert_eq!(
            addresses_of(&many.join(",")).expect_err("refused").code,
            "reports.too_many_addresses"
        );
    }
}
