//! Work that runs without anybody clicking, and the lock that keeps two
//! servers from doing it twice.
//!
//! A job is an action on a schedule. That is the whole idea: there is no second
//! execution path, so scheduled work is entitled, permission-checked and
//! audited exactly like a button press, with the machine named as the actor.
//! The previous system had nineteen blocks of SQL embedded in code, run by
//! whichever process happened to wake up, with no lock at all.
//!
//! The lock is a lease on a record. A server that dies holding a job does not
//! hold it for ever, and nobody has to clear a flag by hand at three in the
//! morning.

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::{Guarded, Handle, again_on_conflict};
use crate::error::{AppError, Result};
use crate::registry::Registry;

/// How long a runner may hold a job before another may take it. Long enough
/// for slow work, short enough that a crash is not an outage.
pub const LEASE_MINUTES: i64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Schedule {
    /// Every so many seconds, from the last run.
    Every,
    /// Once a day, at a time of day in the tenant's own timezone.
    Daily,
    /// Only when somebody asks.
    Manual,
}

impl Schedule {
    pub fn as_str(self) -> &'static str {
        match self {
            Schedule::Every => "every",
            Schedule::Daily => "daily",
            Schedule::Manual => "manual",
        }
    }
}

impl std::str::FromStr for Schedule {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "every" => Ok(Schedule::Every),
            "daily" => Ok(Schedule::Daily),
            "manual" => Ok(Schedule::Manual),
            other => Err(AppError::new("jobs.unknown_schedule").with("schedule", other)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub key: String,
    pub action: String,
    pub input: Option<serde_json::Value>,
    pub enabled: bool,
    pub schedule: String,
    pub every_seconds: Option<i64>,
    pub at_hour: Option<i64>,
    pub at_minute: Option<i64>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub runs: i64,
    pub failures: i64,
    pub locked_by: Option<String>,
    pub locked_until: Option<DateTime<Utc>>,
    #[serde(skip)]
    running_askers: Option<Vec<String>>,
}

impl Job {
    pub fn schedule(&self) -> Result<Schedule> {
        self.schedule.parse()
    }

    /// When this job should run after finishing at `from`.
    ///
    /// A daily job runs at its hour in the tenant's timezone, which is why the
    /// timezone is passed in rather than read from the server: eight in the
    /// morning is a promise to a person, not to a machine.
    pub fn after(&self, from: DateTime<Utc>, timezone: &str) -> Option<DateTime<Utc>> {
        match self.schedule().ok()? {
            Schedule::Manual => None,
            Schedule::Every => {
                let seconds = self.every_seconds.unwrap_or(60).max(1);
                Some(from + Duration::seconds(seconds))
            }
            Schedule::Daily => {
                let zone: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::UTC);
                let hour = self.at_hour.unwrap_or(0).clamp(0, 23) as u32;
                let minute = self.at_minute.unwrap_or(0).clamp(0, 59) as u32;
                let local = from.with_timezone(&zone);
                // One local calendar day at a time. Adding a Duration would
                // add twenty-four hours of elapsed time instead, so a daily
                // job would move by an hour across a daylight-saving night
                // and could land back on the same day. An hour the clocks
                // skip is the first one that exists after it.
                let mut date = local.date_naive();
                loop {
                    let at = (hour..24).find_map(|at_hour| {
                        let first_minute = if at_hour == hour { minute } else { 0 };
                        (first_minute..60).find_map(|at_minute| {
                            date.and_hms_opt(at_hour, at_minute, 0)
                                .and_then(|at| zone.from_local_datetime(&at).earliest())
                        })
                    });
                    if let Some(at) = at.map(|at| at.with_timezone(&Utc))
                        && at > from
                    {
                        return Some(at);
                    }
                    date = date.succ_opt()?;
                }
            }
        }
    }
}

/// What a module declares when it wants work done on a schedule.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewJob {
    pub key: String,
    pub action: String,
    #[serde(default)]
    pub input: Option<serde_json::Value>,
    pub schedule: Schedule,
    #[serde(default)]
    pub every_seconds: Option<i64>,
    #[serde(default)]
    pub at_hour: Option<i64>,
    #[serde(default)]
    pub at_minute: Option<i64>,
}

const FIELDS: &str = "key, action, input, enabled, schedule, every_seconds, at_hour, at_minute, \
                      next_run_at, last_run_at, last_error, runs, failures, locked_by, locked_until, running_askers";

/// Declare a job. Safe to run twice: a job that is already here keeps when it
/// is next due, so a server restarting does not make every job run at once.
///
/// **A declaration, not starting data.** A job that is already here is brought
/// up to what this build declares — its action, its input and its timing — the
/// way `schema::apply` brings a table up to what this build defines. It used to
/// return the row it found without looking at it, so a workspace kept whatever
/// the build that first declared the job happened to say: a job could never be
/// corrected or retimed on a workspace that already existed, no log line said
/// so, and the only repair was editing the row by hand. That was invisible in
/// development, where every database is new and the row is written fresh.
///
/// What the workspace owns is left alone: when it is next due, how often it has
/// run, what went wrong last time, whether somebody switched it off, and any
/// lease a runner is holding. A person who disabled a job disabled it on
/// purpose, and a restart must not make every job run at once.
pub async fn ensure(handle: &Handle, input: NewJob, timezone: &str) -> Result<Job> {
    if let Some(existing) = again_on_conflict(|| get(handle, &input.key)).await? {
        return reconcile(handle, existing, input, timezone).await;
    }
    let draft = Job {
        key: input.key.clone(),
        action: input.action.clone(),
        input: input.input.clone(),
        enabled: true,
        schedule: input.schedule.as_str().to_string(),
        every_seconds: input.every_seconds,
        at_hour: input.at_hour,
        at_minute: input.at_minute,
        next_run_at: None,
        last_run_at: None,
        last_error: None,
        runs: 0,
        failures: 0,
        locked_by: None,
        locked_until: None,
        running_askers: None,
    };
    let next_run_at = draft.after(Utc::now(), timezone);

    let create = handle.guarded(format!(
        "CREATE type::record('job', $key) SET key = $key, enabled = true,
             next_run_at = {NEXT}, {DECLARATION}
         RETURN {FIELDS}"
    ));
    match write_declaration(create, &input, next_run_at).await {
        Ok(row) => Ok(row),
        // Two grants at once can both run the seed. Accept the job the
        // other writer made, but keep the cause if nobody made it.
        Err(error) => again_on_conflict(|| get(handle, &input.key))
            .await?
            .ok_or(error),
    }
}

// Guarded binds JSON, so restore the optional fields and the timestamp.
const NEXT: &str = "IF $next THEN <datetime>$next ELSE NONE END";
const DECLARATION: &str = "action = $action, input = $input ?? NONE, schedule = $schedule,
                           every_seconds = $every ?? NONE, at_hour = $hour ?? NONE,
                           at_minute = $minute ?? NONE";

async fn write_declaration(
    write: Guarded<'_>,
    input: &NewJob,
    next_run_at: Option<DateTime<Utc>>,
) -> Result<Job> {
    let row: Option<Job> = write
        .bind("key", &input.key)
        .bind("action", &input.action)
        .bind("input", &input.input)
        .bind("schedule", input.schedule.as_str())
        .bind("every", input.every_seconds)
        .bind("hour", input.at_hour)
        .bind("minute", input.at_minute)
        .bind("next", next_run_at)
        .run()
        .await?
        .answer()?;
    row.ok_or_else(|| AppError::internal("jobs.not_created"))
}

/// Whether the row already says exactly what this build declares.
fn declares_the_same(existing: &Job, input: &NewJob) -> bool {
    existing.action == input.action
        && existing.input == input.input
        && existing.schedule == input.schedule.as_str()
        && existing.every_seconds == input.every_seconds
        && existing.at_hour == input.at_hour
        && existing.at_minute == input.at_minute
}

/// Bring an existing job up to what this build declares.
async fn reconcile(handle: &Handle, existing: Job, input: NewJob, timezone: &str) -> Result<Job> {
    if declares_the_same(&existing, &input) {
        return Ok(existing);
    }
    let draft = Job {
        schedule: input.schedule.as_str().to_string(),
        every_seconds: input.every_seconds,
        at_hour: input.at_hour,
        at_minute: input.at_minute,
        ..existing.clone()
    };
    // When it is next due is the workspace's, not the declaration's, with one
    // exception: a schedule that changed *kind* leaves a time that is not an
    // answer to the new one. A job that is manual now waits to be asked, and
    // one that is on a clock now takes its first time from that clock —
    // otherwise a job that used to be manual would have no next time at all
    // and would never run again. A longer or shorter interval is not that: the
    // new one takes over from the next run, so a deploy does not make every job
    // on every workspace run at once.
    // Compare the schedule inside the write so a retry keeps any time
    // a runner has just set. Read the old kind before setting the new one.
    let update = handle.guarded(format!(
        "UPDATE type::record('job', $key) SET
             next_run_at = IF schedule = $schedule THEN next_run_at ELSE ({NEXT}) END,
             {DECLARATION}
         RETURN {FIELDS}"
    ));
    let row = write_declaration(update, &input, draft.after(Utc::now(), timezone)).await?;

    tracing::info!(
        job = existing.key,
        was = existing.action,
        now = input.action,
        schedule = draft.schedule,
        every_seconds = input.every_seconds,
        "a job this build declares differently was brought up to date"
    );

    Ok(row)
}

pub async fn get(handle: &Handle, key: &str) -> Result<Option<Job>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('job', $key)"))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A page of the work that runs by itself, by key.
pub async fn list_page(
    handle: &Handle,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Job>> {
    crate::page::read(
        handle,
        crate::page::Source {
            table: "job",
            fields: FIELDS,
            order_by: "key",
            sort_key: crate::page::SortKey::Key,
            newest_first: false,
            filter: &[],
        },
        page,
        vec![],
        |job: &Job| crate::page::Cursor::by_id(job.key.clone()),
    )
    .await
}

pub async fn list(handle: &Handle) -> Result<Vec<Job>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM job ORDER BY key ASC"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Ask for a job to run at the next tick, whatever its schedule says.
pub async fn run_now(handle: &Handle, key: &str) -> Result<Job> {
    request_run(handle, key, Vec::new()).await
}

pub(crate) async fn request_run(handle: &Handle, key: &str, people: Vec<String>) -> Result<Job> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('job', $key) SET next_run_at = time::now(),
                 asked_by = array::distinct(array::concat(asked_by ?? [], $people))
             RETURN {FIELDS}"
        ))
        .bind(("people", people))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Job> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("jobs.unknown").with("job", key))
}

/// Take a job, if it is due and nobody else has it.
///
/// The claim is one conditional statement, so two runners asking at the same
/// moment cannot both win: the second one finds the lease already taken and is
/// told nothing was claimed.
pub async fn claim(handle: &Handle, key: &str, runner: &str) -> Result<Option<Job>> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('job', $key) SET
                 running_askers = array::distinct(array::concat(running_askers ?? [], asked_by ?? [])),
                 asked_by = NONE, locked_by = $runner, locked_until = time::now() + {LEASE_MINUTES}m
             WHERE enabled = true
               AND next_run_ns IS NOT NONE AND next_run_ns <= time::nano()
               AND (locked_until IS NONE OR locked_until < time::now())
             RETURN {FIELDS}"
        ))
        .bind(("key", key.to_string()))
        .bind(("runner", runner.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Push a live lease forward by another `LEASE_MINUTES`.
///
/// A pass that outlasts the lease calls this so a second server does not
/// start the same job. A lease that has already run out is left alone, which
/// is `claim`'s to take.
pub async fn extend(handle: &Handle, key: &str) -> Result<()> {
    handle
        .conn()
        .query(format!(
            "UPDATE type::record('job', $key) SET locked_until = time::now() + {LEASE_MINUTES}m
             WHERE locked_until > time::now()"
        ))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The jobs that are due now and nobody is holding.
pub async fn due(handle: &Handle) -> Result<Vec<Job>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM job
             WHERE enabled = true
               AND next_run_ns IS NOT NONE AND next_run_ns <= time::nano()
               AND (locked_until IS NONE OR locked_until < time::now())
             ORDER BY next_run_at ASC"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Put a job down again, recording what happened and when it is next due.
pub async fn release(
    handle: &Handle,
    key: &str,
    timezone: &str,
    outcome: std::result::Result<(), String>,
) -> Result<Job> {
    let job = get(handle, key)
        .await?
        .ok_or_else(|| AppError::not_found("jobs.unknown").with("job", key))?;
    let next_run_at = job.after(Utc::now(), timezone);
    let failed = outcome.is_err();
    let error = outcome.err();

    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('job', $key) SET
                 locked_by = NONE, locked_until = NONE,
                 last_run_at = time::now(), last_error = $error,
                 running_askers = NONE,
                 next_run_at = IF asked_by = NONE THEN $next ELSE next_run_at END, runs += 1,
                 failures = IF $failed THEN failures + 1 ELSE failures END
             RETURN {FIELDS}"
        ))
        .bind(("key", key.to_string()))
        .bind(("error", error))
        .bind(("next", next_run_at))
        .bind(("failed", failed))
        .await
        .map_err(AppError::from)?;
    let row: Option<Job> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("jobs.not_released"))
}

/// What one pass of the runner did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pass {
    pub ran: usize,
    /// Asked for an approval instead of being done: nothing is stored until
    /// somebody decides.
    pub waiting: usize,
    pub failed: usize,
    pub skipped: usize,
}

/// Run every job that is due, once.
///
/// Called on a timer by a server, and directly by a test. Each job runs through
/// the registry as the machine, so a job that names an action the tenant may
/// not use is refused by the same rule that refuses a person.
pub async fn tick(ctx: &Ctx, registry: &Registry, timezone: &str, runner: &str) -> Result<Pass> {
    let mut pass = Pass::default();
    for job in due(ctx.handle()).await? {
        let Some(claimed) = claim(ctx.handle(), &job.key, runner).await? else {
            // Somebody else took it between the list and the claim, which is
            // exactly what the lock is for.
            pass.skipped += 1;
            continue;
        };
        let input = claimed.input.clone().unwrap_or(serde_json::json!({}));
        let run = ctx.for_delivery(claimed.running_askers.unwrap_or_default(), None);
        let outcome = registry.dispatch(&run, &claimed.action, input).await;
        match &outcome {
            Ok(did) if did.approval.is_some() => {
                pass.waiting += 1;
                tracing::info!(
                    job = claimed.key,
                    action = claimed.action,
                    requests = did.approval,
                    "job waits for an approval"
                );
            }
            Ok(_) => {
                pass.ran += 1;
                tracing::info!(job = claimed.key, action = claimed.action, "job ran");
            }
            Err(err) => {
                pass.failed += 1;
                tracing::error!(job = claimed.key, action = claimed.action, error = %err, "job failed");
            }
        }
        release(
            ctx.handle(),
            &claimed.key,
            timezone,
            outcome.map(|_| ()).map_err(|err| err.to_string()),
        )
        .await?;
    }
    Ok(pass)
}

/// A name for this process, so a held lease says who is holding it.
pub fn runner_name() -> String {
    format!(
        "{}:{}",
        std::env::var("HOSTNAME").unwrap_or_else(|_| "server".into()),
        std::process::id()
    )
}

/// A moment, for tests and for anybody reasoning about a schedule.
pub fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .unwrap_or_else(Utc::now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daily(hour: i64) -> Job {
        Job {
            key: "nightly".into(),
            action: "reports.nightly".into(),
            input: None,
            enabled: true,
            schedule: "daily".into(),
            every_seconds: None,
            at_hour: Some(hour),
            at_minute: Some(0),
            next_run_at: None,
            last_run_at: None,
            last_error: None,
            runs: 0,
            failures: 0,
            locked_by: None,
            locked_until: None,
            running_askers: None,
        }
    }

    #[test]
    fn eight_in_the_morning_means_eight_where_the_tenant_is() {
        // Istanbul is three hours ahead, so eight there is five here.
        let from = at(2026, 9, 15, 0, 0);
        let next = daily(8)
            .after(from, "Europe/Istanbul")
            .expect("a daily job has a next time");
        assert_eq!(next, at(2026, 9, 15, 5, 0));

        // And the same job for a tenant living in London runs three hours later.
        let next = daily(8).after(from, "Europe/London").expect("a next time");
        assert_eq!(next, at(2026, 9, 15, 7, 0));
    }

    /// A daily job moves by one local calendar day, not by twenty-four hours.
    ///
    /// Berlin clocks skip an hour on 2026-03-29 and repeat one on 2026-10-25.
    /// Adding `Duration::days(1)` adds twenty-four hours of elapsed time, so
    /// an eight in the morning job becomes nine after the spring change, and
    /// a midnight job lands at 23:00 on the same autumn day and runs again.
    #[test]
    fn a_daily_job_moves_by_one_local_calendar_day_across_a_daylight_saving_night() {
        // Istanbul clocks do not change: midnight is the next midnight.
        let from = at(2026, 3, 28, 21, 0); // 2026-03-29 00:00 in Istanbul
        let next = daily(0)
            .after(from, "Europe/Istanbul")
            .expect("a next time");
        assert_eq!(next, at(2026, 3, 29, 21, 0));

        // The morning after the spring change is still eight in the morning.
        let from = at(2026, 3, 28, 7, 0); // 2026-03-28 08:00 in Berlin
        let next = daily(8).after(from, "Europe/Berlin").expect("a next time");
        assert_eq!(next, at(2026, 3, 29, 6, 0)); // 2026-03-29 08:00 CEST

        // And a midnight job is at midnight on the day after the change.
        let from = at(2026, 3, 28, 23, 0); // 2026-03-29 00:00 in Berlin
        let next = daily(0).after(from, "Europe/Berlin").expect("a next time");
        assert_eq!(next, at(2026, 3, 29, 22, 0)); // 2026-03-30 00:00 CEST

        // An hour the clocks skip still runs, at the first time that exists.
        let from = at(2026, 3, 28, 23, 0); // 2026-03-29 00:00 in Berlin
        let next = daily(2).after(from, "Europe/Berlin").expect("a next time");
        assert_eq!(next, at(2026, 3, 29, 1, 0)); // 2026-03-29 03:00 CEST

        // When the clocks go back, midnight is the next midnight, not the
        // same day at 23:00.
        let from = at(2026, 10, 24, 22, 0); // 2026-10-25 00:00 CEST
        let next = daily(0).after(from, "Europe/Berlin").expect("a next time");
        assert_eq!(next, at(2026, 10, 25, 23, 0)); // 2026-10-26 00:00 CET
    }

    #[test]
    fn a_time_that_has_passed_today_is_tomorrows() {
        // Ten in the morning UTC is one in the afternoon in Istanbul, so the
        // eight o'clock run is already behind us.
        let from = at(2026, 9, 15, 10, 0);
        let next = daily(8)
            .after(from, "Europe/Istanbul")
            .expect("a next time");
        assert_eq!(next, at(2026, 9, 16, 5, 0));
    }

    #[test]
    fn a_job_that_runs_every_so_often_counts_from_when_it_finished() {
        let job = Job {
            schedule: "every".into(),
            every_seconds: Some(300),
            ..daily(8)
        };
        let from = at(2026, 9, 15, 10, 0);
        assert_eq!(job.after(from, "UTC"), Some(at(2026, 9, 15, 10, 5)));
    }

    #[test]
    fn a_job_nobody_schedules_is_never_due_by_itself() {
        let job = Job {
            schedule: "manual".into(),
            ..daily(8)
        };
        assert_eq!(job.after(Utc::now(), "UTC"), None);
    }

    #[test]
    fn a_schedule_nobody_defined_is_refused() {
        let err = "hourly".parse::<Schedule>().expect_err("not a schedule");
        assert_eq!(err.code, "jobs.unknown_schedule");
    }
}
