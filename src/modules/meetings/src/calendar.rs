//! A person's own calendar events (spec 178, B43): a start, an end, an
//! optional repeat, an invitation that is accepted or declined, and the
//! reminders that go before it (spec 178, task 1). The repeat is a small
//! RRULE, and the event is read and written as iCalendar. There is no outside
//! calendar.

mod ics;
mod read;
mod reminders;
mod write;

pub use ics::{export_ics, import_ics};
pub use read::events;
pub use reminders::send_due;
pub use write::{add, answer, update};

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::clock::{LocalDay, instant, stamp};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

const EVENT_FIELDS: &str = "record::id(id) AS id, title, starts_at, ends_at, day, rrule, version, \
     record::id(organiser) AS organiser";

/// The most reminders one event may carry.
pub const MOST_REMINDERS: usize = 5;
/// How far before an event a reminder may be: one week.
pub const MOST_REMINDER_MINUTES: i64 = 7 * 24 * 60;

/// A reminder before an event, and how it is delivered: by the bell, by mail,
/// or both. The same reminders go before every repeat.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, SurrealValue)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reminder {
    /// Minutes before it starts. `0` is when it starts.
    pub minutes: i64,
    /// Ring the person's bell.
    #[serde(default)]
    pub notification: bool,
    /// Mail the person.
    #[serde(default)]
    pub mail: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewEvent {
    pub title: String,
    pub starts_at: String,
    pub ends_at: String,
    #[serde(default)]
    pub rrule: Option<String>,
    #[serde(default)]
    pub people: Vec<String>,
    #[serde(default)]
    pub reminders: Vec<Reminder>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventChange {
    pub id: String,
    /// The version the caller read. A write at another version is stale.
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub starts_at: Option<String>,
    #[serde(default)]
    pub ends_at: Option<String>,
    /// An empty text takes the repeat away.
    #[serde(default)]
    pub rrule: Option<String>,
    #[serde(default)]
    pub reminders: Option<Vec<Reminder>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Window {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfEvent {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answering {
    pub event: String,
    pub answer: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IcsFile {
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub id: String,
    pub title: String,
    pub day: String,
    pub starts_at: String,
    pub ends_at: String,
    pub rrule: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMade {
    pub id: String,
    pub title: String,
    pub rrule: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    pub id: String,
    pub event: String,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IcsText {
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub items: Vec<EventMade>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct KeptEvent {
    id: String,
    title: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    day: String,
    rrule: Option<String>,
    version: i64,
    organiser: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct KeptInvite {
    id: String,
    email: String,
    answer: String,
}

#[derive(Clone, Copy)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
}

struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<i64>,
    until: Option<NaiveDate>,
}

fn title_of(text: &str) -> Result<String> {
    let title = text.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("meetings.bad_title").on_field("title"));
    }
    Ok(title.to_string())
}

fn moment(ctx: &Ctx, typed: &str, field: &str) -> Result<DateTime<Utc>> {
    instant(typed, ctx.timezone())
        .ok_or_else(|| AppError::new("meetings.bad_moment").on_field(field))
}

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("meetings.bad_day").on_field(field))
}

fn window_of(from: &str, to: &str) -> Result<(NaiveDate, NaiveDate)> {
    let from = a_day(from, "from")?;
    let to = a_day(to, "to")?;
    if to < from || (to - from).num_days() > 366 {
        return Err(AppError::new("meetings.bad_range").on_field("to"));
    }
    Ok((from, to))
}

fn parse_rule(text: &str) -> Result<Rule> {
    let mut freq = None;
    let mut interval = 1i64;
    let mut count = None;
    let mut until = None;
    let mut seen = BTreeMap::<String, ()>::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((key, value)) = part.split_once('=') else {
            return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
        };
        let key = key.trim().to_ascii_uppercase();
        if seen.insert(key.clone(), ()).is_some() {
            return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
        }
        match key.as_str() {
            "FREQ" => {
                freq = Some(match value.trim().to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    _ => return Err(AppError::new("meetings.bad_rrule").on_field("rrule")),
                });
            }
            "INTERVAL" => {
                interval = value
                    .trim()
                    .parse()
                    .map_err(|_| AppError::new("meetings.bad_rrule").on_field("rrule"))?;
                if !(1..=366).contains(&interval) {
                    return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
                }
            }
            "COUNT" => {
                let parsed: i64 = value
                    .trim()
                    .parse()
                    .map_err(|_| AppError::new("meetings.bad_rrule").on_field("rrule"))?;
                if !(1..=366).contains(&parsed) {
                    return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
                }
                count = Some(parsed);
            }
            "UNTIL" => {
                let day = value.trim().trim_end_matches('Z');
                let day = day.split('T').next().unwrap_or(day);
                until = Some(
                    NaiveDate::parse_from_str(day, "%Y%m%d")
                        .or_else(|_| NaiveDate::parse_from_str(day, "%Y-%m-%d"))
                        .map_err(|_| AppError::new("meetings.bad_rrule").on_field("rrule"))?,
                );
            }
            _ => return Err(AppError::new("meetings.bad_rrule").on_field("rrule")),
        }
    }
    let Some(freq) = freq else {
        return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
    };
    if count.is_some() && until.is_some() {
        return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
    }
    Ok(Rule {
        freq,
        interval,
        count,
        until,
    })
}

fn rule_text(rule: &Rule) -> String {
    let freq = match rule.freq {
        Freq::Daily => "DAILY",
        Freq::Weekly => "WEEKLY",
        Freq::Monthly => "MONTHLY",
    };
    let mut text = format!("FREQ={freq};INTERVAL={}", rule.interval);
    if let Some(count) = rule.count {
        text.push_str(&format!(";COUNT={count}"));
    }
    if let Some(until) = rule.until {
        text.push_str(&format!(";UNTIL={}", until.format("%Y%m%d")));
    }
    text
}

fn stored_rule(text: Option<&str>) -> Result<Option<String>> {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if text.len() > 200 {
        return Err(AppError::new("meetings.bad_rrule").on_field("rrule"));
    }
    Ok(Some(rule_text(&parse_rule(text)?)))
}

fn occurrence_date(anchor: NaiveDate, rule: &Rule, index: i64) -> Option<NaiveDate> {
    let step = index * rule.interval;
    match rule.freq {
        Freq::Daily => anchor.checked_add_signed(Duration::days(step)),
        Freq::Weekly => anchor.checked_add_signed(Duration::days(step * 7)),
        Freq::Monthly => {
            let months = u32::try_from(step).ok()?;
            anchor.checked_add_months(Months::new(months))
        }
    }
}

/// Dates the rule produces inside the window. At most 366 steps are walked,
/// so a window far from the start can come back empty.
fn dates_in(anchor: NaiveDate, rule: &Rule, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    let gap = (from - anchor).num_days().max(0);
    let mut index = match rule.freq {
        Freq::Daily => gap / rule.interval,
        Freq::Weekly => gap / (7 * rule.interval),
        // A month is not four weeks: counting it as 28 days put the first
        // step a month too far once a year had gone by, and the event vanished
        // from its own month. Count calendar months from the anchor instead.
        Freq::Monthly => {
            let months = (i64::from(from.year()) - i64::from(anchor.year())) * 12
                + i64::from(from.month())
                - i64::from(anchor.month());
            months.max(0) / rule.interval
        }
    };
    if let Some(count) = rule.count {
        index = index.min(count);
    }
    let mut dates = Vec::new();
    for _ in 0..366 {
        if rule.count.is_some_and(|count| index >= count) {
            break;
        }
        let Some(day) = occurrence_date(anchor, rule, index) else {
            break;
        };
        if rule.until.is_some_and(|until| day > until) {
            break;
        }
        if day > to {
            break;
        }
        if day >= from {
            dates.push(day);
        }
        index += 1;
    }
    dates
}

fn clock_of(at: DateTime<Utc>, timezone: &str) -> String {
    stamp(at, timezone)
        .split_whitespace()
        .nth(1)
        .unwrap_or("00:00")
        .to_string()
}

fn at_clock(day: NaiveDate, clock: &str, timezone: &str) -> Option<DateTime<Utc>> {
    instant(&format!("{day}T{clock}"), timezone)
}

async fn person(ctx: &Ctx, email: &str) -> Result<String> {
    let user = xlarge_platform::identity::get_user(ctx.handle(), email.trim())
        .await
        .map_err(|_| AppError::not_found("meetings.no_such_person").on_field("person"))?;
    if matches!(user.state.as_str(), "disabled" | "deleted") {
        return Err(AppError::new("meetings.no_such_person").on_field("person"));
    }
    Ok(user.id)
}

/// Reminders as they are kept: a week at most before, at most five, each one
/// delivered somewhere, and never two the same minute.
fn reminded(reminders: Vec<Reminder>) -> Result<Vec<Reminder>> {
    if reminders.len() > MOST_REMINDERS {
        return Err(AppError::new("meetings.bad_reminder")
            .on_field("reminders")
            .with("most", MOST_REMINDERS));
    }
    let mut kept = Vec::with_capacity(reminders.len());
    for reminder in reminders {
        if !(0..=MOST_REMINDER_MINUTES).contains(&reminder.minutes)
            || (!reminder.notification && !reminder.mail)
        {
            return Err(AppError::new("meetings.bad_reminder").on_field("reminders"));
        }
        if kept
            .iter()
            .any(|kept: &Reminder| kept.minutes == reminder.minutes)
        {
            return Err(AppError::new("meetings.bad_reminder").on_field("reminders"));
        }
        kept.push(Reminder {
            minutes: reminder.minutes,
            notification: reminder.notification,
            mail: reminder.mail,
        });
    }
    kept.sort_by_key(|reminder| reminder.minutes);
    Ok(kept)
}

async fn write_event(
    ctx: &Ctx,
    title: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    rrule: Option<&str>,
    reminders: Vec<Reminder>,
    people: &[String],
) -> Result<EventMade> {
    if end < start {
        return Err(AppError::new("meetings.ends_before_it_starts").on_field("endsAt"));
    }
    let rrule = stored_rule(rrule)?;
    let reminders = reminded(reminders)?;
    let mut invited = Vec::new();
    for email in people {
        let email = email.trim();
        if email.is_empty() {
            continue;
        }
        let id = person(ctx, email).await?;
        if id != ctx.actor() && !invited.contains(&id) {
            invited.push(id);
        }
    }
    let id = ids::new_id();
    let day = LocalDay::of(start, ctx.timezone()).to_string();
    ctx.handle()
        .guarded(
            "CREATE type::record('calendar_event', $id) SET title = $title,
                 starts_at = <datetime> $start, ends_at = <datetime> $end, day = $day,
                 rrule = $rrule ?? NONE, reminders = $reminders,
                 organiser = type::record('app_user', $me);
             FOR $person IN $people {
                 CREATE calendar_invite SET event = type::record('calendar_event', $id),
                     person = type::record('app_user', $person), answer = 'asked';
             };",
        )
        .bind("id", &id)
        .bind("title", title)
        .bind("start", start)
        .bind("end", end)
        .bind("day", day)
        .bind("rrule", rrule.clone())
        .bind(
            "reminders",
            serde_json::to_value(&reminders)
                .map_err(|_| AppError::internal("meetings.bad_reminder"))?,
        )
        .bind("me", ctx.actor())
        .bind("people", invited)
        .run()
        .await?;
    Ok(EventMade {
        id,
        title: title.to_string(),
        rrule,
    })
}
