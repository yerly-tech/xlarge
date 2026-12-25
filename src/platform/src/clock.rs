//! What time it is, and whose day it is.
//!
//! Two separate problems that a `Utc::now()` scattered through the code makes
//! into one muddle.
//!
//! **The first is testing.** A rule about "past its due date" cannot be tested
//! against the wall clock without either sleeping or waiting until tomorrow.
//! Time arrives as a `Clock`, so a test can hand over a fixed one and a
//! calibration that expires at midnight can be examined at one minute past.
//!
//! **The second is that a day is not the same everywhere.** "Today's samples",
//! "this month's document numbers", "expired on the 31st" — each is a question
//! about a day, and a day begins where the tenant is. A server in Frankfurt
//! counting a laboratory in Istanbul would close its month two hours early, and
//! nobody would notice until the numbers were compared. So a `LocalDay` is
//! never derived without a timezone; there is no method here that will guess
//! one.
//!
//! `series.rs` already does this for document numbers. This is that, made
//! available to everything else rather than copied.

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

/// Where time comes from.
///
/// The product asks this rather than the operating system, so that a test can
/// answer differently.
#[derive(Debug, Clone, Default)]
pub enum Clock {
    /// The machine's clock. What a running server uses.
    #[default]
    System,
    /// A fixed instant. What a test uses, so that "expired" and "not yet" are
    /// decisions rather than a race with the wall.
    Fixed(DateTime<Utc>),
    /// The machine's clock, a fixed distance ahead, and still moving. What a
    /// server a rehearsal drives uses, so that "thirty-one days later" is a
    /// server restarted rather than a month waited. A release build refuses to
    /// start on one (`xlarge --clock-days-ahead`).
    Ahead(chrono::TimeDelta),
}

impl Clock {
    pub fn now(&self) -> DateTime<Utc> {
        match self {
            Self::System => Utc::now(),
            Self::Fixed(at) => *at,
            Self::Ahead(by) => Utc::now() + *by,
        }
    }

    /// The machine's clock, this many days ahead.
    pub fn days_ahead(days: i64) -> Self {
        Self::Ahead(chrono::TimeDelta::days(days))
    }

    /// A clock stopped at a written instant: `"2026-09-16T21:30:00Z"`.
    pub fn fixed(at: &str) -> Option<Self> {
        at.parse::<DateTime<Utc>>().ok().map(Self::Fixed)
    }

    /// The day it is, where the tenant is.
    pub fn today(&self, timezone: &str) -> LocalDay {
        LocalDay::of(self.now(), timezone)
    }
}

/// A calendar day in one place.
///
/// Carries the timezone it was worked out in, so that two of them cannot be
/// compared without it being obvious whether they mean the same thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDay {
    pub date: NaiveDate,
    pub timezone: String,
}

impl LocalDay {
    /// The day `at` falls on, in `timezone`.
    ///
    /// A name nobody recognises falls back to UTC and says so in the log,
    /// rather than quietly counting a tenant's day in the wrong place. That is
    /// the same choice `series.rs` made, for the same reason: a workspace whose
    /// timezone is misspelled should still work, and somebody should be able to
    /// find out why its months end where they do.
    pub fn of(at: DateTime<Utc>, timezone: &str) -> Self {
        let zone = Self::zone(timezone);
        Self {
            date: at.with_timezone(&zone).date_naive(),
            timezone: zone.name().to_string(),
        }
    }

    fn zone(timezone: &str) -> Tz {
        timezone.parse().unwrap_or_else(|_| {
            tracing::warn!(timezone, "no such timezone; counting this day in UTC");
            chrono_tz::UTC
        })
    }

    /// The first instant of this day, as the rest of the world sees it. What a
    /// query needs when it asks for everything that happened today.
    pub fn starts_at(&self) -> DateTime<Utc> {
        let zone = Self::zone(&self.timezone);
        let midnight = self.date.and_hms_opt(0, 0, 0).expect("midnight exists");
        // Take the earlier midnight if it repeats. If it was skipped, the
        // transition itself is the first instant on the new side of the gap.
        zone.from_local_datetime(&midnight)
            .earliest()
            .or_else(|| chrono_tz::GapInfo::new(&midnight, &zone)?.end)
            .map(|local| local.with_timezone(&Utc))
            .unwrap_or_else(|| midnight.and_utc())
    }

    /// The instant this day ends, which is when the next one begins.
    pub fn ends_at(&self) -> DateTime<Utc> {
        self.next().starts_at()
    }

    /// Noon on this day, as the rest of the world sees it: a half leave day
    /// starts or ends here (spec 167). Use the earlier noon if it repeats,
    /// or UTC noon if the local time does not exist.
    pub fn noon_at(&self) -> DateTime<Utc> {
        let zone = Self::zone(&self.timezone);
        let noon = self.date.and_hms_opt(12, 0, 0).expect("noon exists");
        zone.from_local_datetime(&noon)
            .earliest()
            .map(|local| local.with_timezone(&Utc))
            .unwrap_or_else(|| Utc.from_utc_datetime(&noon))
    }

    pub fn next(&self) -> Self {
        Self {
            date: self.date.succ_opt().unwrap_or(self.date),
            timezone: self.timezone.clone(),
        }
    }

    /// Whether this day has already gone by, where the tenant is.
    pub fn is_before(&self, other: &Self) -> bool {
        self.date < other.date
    }

    pub fn year(&self) -> i32 {
        self.date.year()
    }

    pub fn month(&self) -> u32 {
        self.date.month()
    }
}

/// A moment as a person reads it where the workspace is, with the zone named:
/// `2026-09-28 01:30 Europe/Istanbul`. What a printed page says it was made
/// at — in UTC with no zone, a report printed at half past one in the morning
/// said the day before (the phase-3 audit).
pub fn stamp(at: DateTime<Utc>, timezone: &str) -> String {
    let zone = LocalDay::zone(timezone);
    format!(
        "{} {}",
        at.with_timezone(&zone).format("%Y-%m-%d %H:%M"),
        zone.name()
    )
}

/// The instant a person meant by a time they typed where the workspace is:
/// `2026-10-09T14:30` from a phone's date-and-time box, read in the
/// workspace's timezone and never in the browser's. A time written with its
/// own offset (`2026-10-09T11:30:00Z`, from the API) is taken as written.
///
/// `None` for anything else, and for a time the clocks skipped: 02:30 on the
/// night they go forward never happens, and guessing the hour after would book
/// an instrument for a time nobody typed. A time that happens twice, on the
/// night they go back, is the earlier of the two.
pub fn instant(typed: &str, timezone: &str) -> Option<DateTime<Utc>> {
    let typed = typed.trim();
    if let Ok(at) = DateTime::parse_from_rfc3339(typed) {
        return Some(at.with_timezone(&Utc));
    }
    let local = ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|shape| chrono::NaiveDateTime::parse_from_str(typed, shape).ok())?;
    LocalDay::zone(timezone)
        .from_local_datetime(&local)
        .earliest()
        .map(|at| at.with_timezone(&Utc))
}

impl std::fmt::Display for LocalDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.date)
    }
}

/// The periods a screen may be read for (spec 038): today, this week (from
/// Monday), this month so far, last month, this quarter so far, this year so
/// far, the last seven and thirty days counting today, or two days chosen.
pub const PERIODS: [&str; 9] = [
    "today",
    "this_week",
    "this_month",
    "last_month",
    "this_quarter",
    "this_year",
    "last_7_days",
    "last_30_days",
    "between",
];

/// The longest a period of two chosen days may be: five years and a day,
/// which is more than any laboratory's figures are read over, and a bound on
/// what one read counts.
pub const LONGEST_PERIOD_DAYS: i64 = 5 * 366;

/// A run of whole days where the workspace is, both ends counted, and the
/// run of the same length just before it — what a figure's change is
/// measured against (spec 038).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Period {
    /// One of [`PERIODS`].
    pub preset: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
}

impl Period {
    /// A period, as a person asked for it, on the workspace's `today`.
    ///
    /// `from` and `to` are read only for `between`, and both are needed
    /// there; a period that ends before it begins, or runs past
    /// [`LONGEST_PERIOD_DAYS`], is refused by name.
    pub fn asked(
        preset: &str,
        from: Option<&str>,
        to: Option<&str>,
        today: NaiveDate,
    ) -> crate::error::Result<Self> {
        use crate::error::AppError;

        let first_of = |year: i32, month: u32| {
            NaiveDate::from_ymd_opt(year, month, 1).expect("the first of a month exists")
        };
        let (start, end) = match preset {
            "today" => (today, today),
            "this_week" => (
                today - chrono::Duration::days(i64::from(today.weekday().num_days_from_monday())),
                today,
            ),
            "this_month" => (first_of(today.year(), today.month()), today),
            "last_month" => {
                let first = first_of(today.year(), today.month());
                let last = first.pred_opt().expect("a day before the first");
                (first_of(last.year(), last.month()), last)
            }
            "this_quarter" => (first_of(today.year(), (today.month0() / 3) * 3 + 1), today),
            "this_year" => (first_of(today.year(), 1), today),
            "last_7_days" => (today - chrono::Duration::days(6), today),
            "last_30_days" => (today - chrono::Duration::days(29), today),
            "between" => {
                let day = |given: Option<&str>, field: &str| {
                    given
                        .map(str::trim)
                        .filter(|given| !given.is_empty())
                        .ok_or_else(|| AppError::new("clock.period_needs_days").on_field(field))?
                        .parse::<NaiveDate>()
                        .map_err(|_| AppError::new("clock.not_a_day").on_field(field))
                };
                let (start, end) = (day(from, "from")?, day(to, "to")?);
                if end < start {
                    return Err(AppError::new("clock.period_backwards").on_field("to"));
                }
                if (end - start).num_days() >= LONGEST_PERIOD_DAYS {
                    return Err(AppError::new("clock.period_too_long")
                        .with("days", LONGEST_PERIOD_DAYS)
                        .on_field("to"));
                }
                (start, end)
            }
            other => {
                return Err(AppError::new("clock.unknown_period")
                    .with("period", other)
                    .on_field("period"));
            }
        };
        let days = (end - start).num_days() + 1;
        let before_to = start.pred_opt().expect("a day before");
        Ok(Self {
            preset: preset.to_string(),
            from: start,
            to: end,
            before_from: before_to - chrono::Duration::days(days - 1),
            before_to,
        })
    }

    /// A period as an action is handed it: worked out by the door for a
    /// screen (`period` an object), or a caller's own — `period` a preset,
    /// `from` and `to` for two days — or `opens_on` when nothing is said.
    /// Worked out again either way, on the workspace's `today`, so a period
    /// is never longer than one a person could have chosen.
    pub fn handed(
        input: &serde_json::Value,
        opens_on: &str,
        today: NaiveDate,
    ) -> crate::error::Result<Self> {
        let said = |value: Option<&serde_json::Value>| {
            value
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let (preset, from, to) = match input.get("period") {
            Some(period) if period.is_object() => (
                said(period.get("preset")),
                said(period.get("from")),
                said(period.get("to")),
            ),
            period => (said(period), said(input.get("from")), said(input.get("to"))),
        };
        Self::asked(
            preset.as_deref().unwrap_or(opens_on),
            from.as_deref(),
            to.as_deref(),
            today,
        )
    }

    /// What a count in this period is, against the same count in the period
    /// before, as a change in percent to one place, half up: `None` when
    /// there was nothing before to compare with, which is drawn as no change
    /// at all rather than as an infinite one (spec 038).
    pub fn change(now: u64, before: u64) -> Option<rust_decimal::Decimal> {
        use rust_decimal::Decimal;
        (before > 0).then(|| {
            crate::money::Rounding::HalfUp.apply(
                (Decimal::from(now) - Decimal::from(before)) * Decimal::from(100)
                    / Decimal::from(before),
                1,
            )
        })
    }

    /// The same for an amount of money, which may be below nought: the change
    /// against the size of what was before, so a loss that halves reads as
    /// better, not worse; `None` when there was nothing before (spec 079).
    pub fn change_of(
        now: rust_decimal::Decimal,
        before: rust_decimal::Decimal,
    ) -> Option<rust_decimal::Decimal> {
        use rust_decimal::Decimal;
        (!before.is_zero()).then(|| {
            crate::money::Rounding::HalfUp
                .apply((now - before) * Decimal::from(100) / before.abs(), 1)
        })
    }

    /// How many days it holds, both ends counted.
    pub fn days(&self) -> i64 {
        (self.to - self.from).num_days() + 1
    }

    /// The instants it runs between, where the workspace is: from the first
    /// moment of its first day to the first moment after its last.
    pub fn instants(&self, timezone: &str) -> (DateTime<Utc>, DateTime<Utc>) {
        Self::span(self.from, self.to, timezone)
    }

    /// The same, for the period just before.
    pub fn instants_before(&self, timezone: &str) -> (DateTime<Utc>, DateTime<Utc>) {
        Self::span(self.before_from, self.before_to, timezone)
    }

    fn span(from: NaiveDate, to: NaiveDate, timezone: &str) -> (DateTime<Utc>, DateTime<Utc>) {
        let day = |date: NaiveDate| LocalDay {
            date,
            timezone: LocalDay::zone(timezone).name().to_string(),
        };
        (day(from).starts_at(), day(to).ends_at())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_printed_moment_is_the_workspaces_with_its_zone_named() {
        let at: chrono::DateTime<chrono::Utc> = "2026-09-27T22:30:00Z".parse().expect("a moment");
        assert_eq!(
            super::stamp(at, "Europe/Istanbul"),
            "2026-09-28 01:30 Europe/Istanbul"
        );
        assert_eq!(super::stamp(at, "UTC"), "2026-09-27 22:30 UTC");
    }

    use super::*;

    const LATE_IN_ISTANBUL: &str = "2026-09-16T21:30:00Z";

    #[test]
    fn a_typed_time_is_read_where_the_workspace_is() {
        // Half past two in the afternoon is 11:30 UTC in Istanbul and 18:30
        // UTC in New York: one box, two instants, and the workspace decides.
        let at = |typed: &str, zone: &str| instant(typed, zone).map(|t| t.to_rfc3339());
        assert_eq!(
            at("2026-10-09T14:30", "Europe/Istanbul").as_deref(),
            Some("2026-10-09T11:30:00+00:00")
        );
        assert_eq!(
            at("2026-10-09T14:30", "America/New_York").as_deref(),
            Some("2026-10-09T18:30:00+00:00")
        );
        // A time with its own offset is taken as written, wherever.
        assert_eq!(
            at("2026-10-09T11:30:00Z", "America/New_York").as_deref(),
            Some("2026-10-09T11:30:00+00:00")
        );
        // The clocks go forward at 02:00 in New York on 2026-03-08: half past
        // two never happens there, and is not guessed at.
        assert_eq!(at("2026-03-08T02:30", "America/New_York"), None);
        // And go back at 02:00 on 2026-11-01: half past one happens twice,
        // and the first is meant.
        assert_eq!(
            at("2026-11-01T01:30", "America/New_York").as_deref(),
            Some("2026-11-01T05:30:00+00:00")
        );
        assert_eq!(at("tomorrow", "UTC"), None);
    }

    #[test]
    fn a_day_belongs_to_the_place_the_tenant_is() {
        // 21:30 UTC is already the 17th in Istanbul and still the 16th in
        // Frankfurt. A server that guessed would close a month two hours early
        // and nobody would notice until two figures were compared.
        let clock = Clock::fixed(LATE_IN_ISTANBUL).expect("a written instant");
        assert_eq!(clock.today("Europe/Istanbul").to_string(), "2026-09-17");
        assert_eq!(clock.today("Europe/Berlin").to_string(), "2026-09-16");
        assert_eq!(clock.today("UTC").to_string(), "2026-09-16");
    }

    #[test]
    fn a_timezone_nobody_recognises_falls_back_and_says_which_it_used() {
        let clock = Clock::fixed(LATE_IN_ISTANBUL).expect("a written instant");
        let day = clock.today("Mars/Olympus_Mons");
        assert_eq!(day.timezone, "UTC");
        assert_eq!(day.to_string(), "2026-09-16");
    }

    #[test]
    fn a_days_edges_are_midnight_where_the_tenant_is() {
        let day = LocalDay::of(
            Clock::fixed(LATE_IN_ISTANBUL).expect("an instant").now(),
            "Europe/Istanbul",
        );
        // Istanbul is UTC+3 all year, so its 17th begins at 21:00 UTC on the
        // 16th and ends at 21:00 UTC on the 17th.
        assert_eq!(day.starts_at().to_rfc3339(), "2026-09-16T21:00:00+00:00");
        assert_eq!(day.ends_at().to_rfc3339(), "2026-09-17T21:00:00+00:00");
        assert_eq!(day.noon_at().to_rfc3339(), "2026-09-17T09:00:00+00:00");
        // And the instant we started from is inside its own day, which is the
        // property every "what happened today" query rests on.
        let at = Clock::fixed(LATE_IN_ISTANBUL).expect("an instant").now();
        assert!(day.starts_at() <= at && at < day.ends_at());
    }

    #[test]
    fn a_day_whose_midnight_never_happened_still_has_a_beginning() {
        // Clocks go forward in Chile at midnight: 2026-09-06 00:00 does not
        // exist in Santiago. A naive conversion returns nothing and a query
        // asking for that day would find none of it.
        let day = LocalDay {
            date: NaiveDate::from_ymd_opt(2026, 9, 6).expect("a date"),
            timezone: "America/Santiago".to_string(),
        };
        let begins = day.starts_at();
        assert_eq!(begins.to_rfc3339(), "2026-09-06T04:00:00+00:00");
        let previous = LocalDay {
            date: NaiveDate::from_ymd_opt(2026, 9, 5).expect("a date"),
            timezone: day.timezone.clone(),
        };
        assert_eq!(previous.ends_at(), begins);
        assert!(
            begins < day.ends_at(),
            "a day must begin before it ends, even one an hour short"
        );
    }

    #[test]
    fn a_fixed_clock_does_not_move_and_the_system_one_does() {
        // Deliberately long ago, not `LATE_IN_ISTANBUL`: that instant is today,
        // and a test that assumes today is already over fails every morning.
        let fixed = Clock::fixed("2020-01-01T00:00:00Z").expect("an instant");
        assert_eq!(fixed.now(), fixed.now());
        assert!(
            Clock::System.now() > fixed.now(),
            "a stopped clock does not follow the wall"
        );
        assert!(Clock::fixed("not an instant").is_none());
    }

    #[test]
    fn days_compare_by_date_within_one_place() {
        let clock = Clock::fixed(LATE_IN_ISTANBUL).expect("an instant");
        let today = clock.today("Europe/Istanbul");
        assert!(today.is_before(&today.next()));
        assert!(!today.next().is_before(&today));
    }

    /// The periods at their edges (spec 038): Monday starts a week, a
    /// quarter starts on its month, last month is whole, and the period
    /// before is as long as the period itself.
    #[test]
    fn a_period_is_whole_days_and_the_one_before_is_as_long() {
        let day = |text: &str| text.parse::<NaiveDate>().expect("a day");
        // Friday, the ninth of October 2026.
        let today = day("2026-10-09");
        let asked = |preset: &str| Period::asked(preset, None, None, today).expect(preset);
        let week = asked("this_week");
        assert_eq!((week.from, week.to), (day("2026-10-05"), today));
        assert_eq!(
            (week.before_from, week.before_to),
            (day("2026-09-30"), day("2026-10-04"))
        );
        let month = asked("this_month");
        assert_eq!((month.from, month.days()), (day("2026-10-01"), 9));
        assert_eq!(month.before_to, day("2026-09-30"));
        assert_eq!(month.before_from, day("2026-09-22"));
        let last = asked("last_month");
        assert_eq!((last.from, last.to), (day("2026-09-01"), day("2026-09-30")));
        assert_eq!(
            (last.before_from, last.before_to),
            (day("2026-08-02"), day("2026-08-31"))
        );
        assert_eq!(asked("this_quarter").from, day("2026-10-01"));
        assert_eq!(
            Period::asked("this_quarter", None, None, day("2026-09-30"))
                .expect("q3")
                .from,
            day("2026-07-01")
        );
        assert_eq!(asked("this_year").from, day("2026-01-01"));
        assert_eq!(asked("last_7_days").from, day("2026-10-03"));
        assert_eq!(asked("last_30_days").days(), 30);
        let today_only = asked("today");
        assert_eq!(
            (today_only.before_from, today_only.before_to),
            (day("2026-10-08"), day("2026-10-08"))
        );
        // January's last month is December of the year before.
        let january = Period::asked("last_month", None, None, day("2026-01-15")).expect("december");
        assert_eq!(
            (january.from, january.to),
            (day("2025-12-01"), day("2025-12-31"))
        );
        // A Monday's week is that Monday alone.
        let monday = Period::asked("this_week", None, None, day("2026-10-05")).expect("a monday");
        assert_eq!(monday.from, day("2026-10-05"));

        let between = Period::asked("between", Some("2026-09-10"), Some("2026-09-19"), today)
            .expect("ten days");
        assert_eq!(between.days(), 10);
        assert_eq!(
            (between.before_from, between.before_to),
            (day("2026-08-31"), day("2026-09-09"))
        );
        for (from, to, code) in [
            (None, Some("2026-09-19"), "clock.period_needs_days"),
            (
                Some("2026-09-20"),
                Some("2026-09-19"),
                "clock.period_backwards",
            ),
            (Some("yesterday"), Some("2026-09-19"), "clock.not_a_day"),
            (
                Some("2010-01-01"),
                Some("2026-09-19"),
                "clock.period_too_long",
            ),
        ] {
            let refused = Period::asked("between", from, to, today).expect_err(code);
            assert_eq!(refused.code, code);
        }
        assert_eq!(
            Period::asked("fortnight", None, None, today)
                .expect_err("unknown")
                .code,
            "clock.unknown_period"
        );
    }

    /// A period handed to an action is worked out again, whoever worked it
    /// out first: a door's object, a caller's preset, or nothing at all.
    #[test]
    fn a_period_handed_to_an_action_is_worked_out_again() {
        let today = "2026-10-09".parse::<NaiveDate>().expect("a day");
        let door = serde_json::json!({ "period": {
            "preset": "between", "from": "2026-09-01", "to": "2026-09-30",
            "beforeFrom": "1900-01-01", "beforeTo": "1900-01-02",
        } });
        let handed = Period::handed(&door, "this_month", today).expect("september");
        assert_eq!(handed.days(), 30);
        assert_eq!(handed.before_to.to_string(), "2026-08-31");
        let caller = serde_json::json!({ "period": "last_month" });
        assert_eq!(
            Period::handed(&caller, "this_month", today)
                .expect("last month")
                .from
                .to_string(),
            "2026-09-01"
        );
        assert_eq!(
            Period::handed(&serde_json::json!({}), "this_month", today)
                .expect("the default")
                .preset,
            "this_month"
        );
        let long = serde_json::json!({ "period": { "preset": "between", "from": "1990-01-01", "to": "2026-09-30" } });
        assert_eq!(
            Period::handed(&long, "this_month", today)
                .expect_err("too long")
                .code,
            "clock.period_too_long"
        );
    }

    /// A period's instants are the workspace's midnights: the first of
    /// October in Istanbul begins at 21:00 UTC on the thirtieth.
    #[test]
    fn a_period_runs_from_midnight_to_midnight_where_the_workspace_is() {
        let today = "2026-10-09".parse::<NaiveDate>().expect("a day");
        let month = Period::asked("this_month", None, None, today).expect("a month");
        let (start, end) = month.instants("Europe/Istanbul");
        assert_eq!(start.to_rfc3339(), "2026-09-30T21:00:00+00:00");
        assert_eq!(end.to_rfc3339(), "2026-10-09T21:00:00+00:00");
        // Twelve against eight is half again; three against nothing has no
        // change to draw; one against three is two thirds less.
        assert_eq!(Period::change(12, 8), Some(rust_decimal::Decimal::from(50)));
        assert_eq!(Period::change(3, 0), None);
        assert_eq!(Period::change(1, 3), "-66.7".parse().ok());
    }
}
