//! The time clock (spec 112): a person's in, break, back and out at the
//! server's instant, each a line never changed; a manager's correction a new
//! line naming the one it corrects, with the reason, both kept. What a day
//! and a week come to is read from the lines, never kept.
//!
//! One clock-in is open at most a person (549): the guard is the person's
//! own row (`attendance_turn`), moved in the transaction that writes a line
//! after reading where the person is, so two at once meet on it and the
//! second reads the first. Clocking out with nothing open writes nothing
//! (529).

use chrono::{DateTime, Datelike, Duration, Utc};
use xlarge_platform::clock::{LocalDay, instant};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{Clock, Correcting, Line, LineFilter};

const FIELDS: &str = "record::id(id) AS id, record::id(person) AS person, person.email AS email, \
     kind, at, day, fn::named(by) AS by, \
     IF corrects = NONE THEN NONE ELSE record::id(corrects) END AS corrects, reason, \
     { LET $line = $this.id; \
         count(SELECT VALUE id FROM clock_line WHERE corrects = $line) > 0 } AS corrected";

/// A person's lines between two instants, oldest first.
async fn lines_between(
    handle: &Handle,
    person: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<Line>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM clock_line
                 WHERE person = type::record('app_user', $person)
                   AND at_ns >= time::nano(<datetime>$from) AND at_ns < time::nano(<datetime>$to)
                 ORDER BY at"
        ))
        .bind(("person", person.to_string()))
        .bind(("from", from))
        .bind(("to", to))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The rest between two shifts. A break longer than this ended its shift at
/// the moment it began, and what follows is a new shift on its own day.
///
/// Eleven hours is what the law has a person rest before the next shift: the
/// Turkish Labour Law (4857, article 69) and the European Union's working time
/// directive (2003/88/EC, article 3) both say it. Nobody is on a break for
/// longer than they are off work, so such a break is a clock-out somebody
/// forgot. The same everywhere, so it is not a setting.
pub(crate) const REST_BETWEEN_SHIFTS: Duration = Duration::hours(11);

/// Where a person is after a line of this kind: `out`, `in` or `on_break`.
pub(crate) fn standing_after(kind: &str, at: DateTime<Utc>, now: DateTime<Utc>) -> &'static str {
    match kind {
        "in" | "back" => "in",
        "break" if now - at <= REST_BETWEEN_SHIFTS => "on_break",
        _ => "out",
    }
}

/// Where a person is, from their lines oldest first. A corrected line counts
/// for nothing.
fn standing(lines: &[Line], now: DateTime<Utc>) -> &'static str {
    lines
        .iter()
        .rfind(|line| !line.corrected)
        .map_or("out", |line| standing_after(&line.kind, line.at, now))
}

/// Whether the latest line is a break, however long ago it began: its person
/// may still come back from it.
fn broke_off(lines: &[Line]) -> bool {
    lines
        .iter()
        .rfind(|line| !line.corrected)
        .is_some_and(|line| line.kind == "break")
}

/// The clock and overtime both read corrected lines in time order. Either
/// start resumes a stopped clock and neither can restart one already running.
#[derive(Default)]
pub(crate) struct Worked {
    minutes: i64,
    since: Option<DateTime<Utc>>,
    on_break: Option<DateTime<Utc>>,
}

impl Worked {
    pub(crate) fn running(&self) -> bool {
        self.since.is_some()
    }

    /// Whether the break these lines stopped at was, by `now`, too long to be
    /// one, so the shift ended where it began.
    pub(crate) fn ended_by_break(&self, now: DateTime<Utc>) -> bool {
        self.on_break
            .is_some_and(|began| now - began > REST_BETWEEN_SHIFTS)
    }

    pub(crate) fn record(&mut self, kind: &str, at: DateTime<Utc>) {
        match kind {
            "in" | "back" => {
                self.since = self.since.or(Some(at));
                self.on_break = None;
            }
            "break" | "out" => {
                self.minutes = self.minutes_at(at);
                self.since = None;
                self.on_break = (kind == "break").then_some(at);
            }
            _ => {}
        }
    }

    pub(crate) fn minutes_at(&self, until: DateTime<Utc>) -> i64 {
        self.minutes
            + self
                .since
                .map_or(0, |start| (until - start).num_minutes().max(0))
    }
}

/// The minutes worked in these lines: from in to out, less breaks; an open
/// one counted to `until`.
pub fn worked(lines: &[Line], until: DateTime<Utc>) -> i64 {
    let mut work = Worked::default();
    for line in lines.iter().filter(|line| !line.corrected) {
        work.record(&line.kind, line.at);
    }
    work.minutes_at(until)
}

/// The person's latest line, however old, so one left open past 36 hours is
/// still open. Two lines at one instant keep creation order: a fixed clock
/// stamps out and in on the same tick.
async fn recent(handle: &Handle, person: &str, now: DateTime<Utc>) -> Result<Vec<Line>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM clock_line
                 WHERE person = type::record('app_user', $person)
                   AND at_ns < time::nano(<datetime>$to)
                   AND {{ LET $line = $this.id;
                       count(SELECT VALUE id FROM clock_line WHERE corrects = $line) = 0 }}
                 ORDER BY at DESC, id DESC LIMIT 1"
        ))
        .bind(("person", person.to_string()))
        .bind(("to", now + Duration::minutes(1)))
        .await
        .map_err(AppError::from)?;
    let last: Option<Line> = found.take(0).map_err(AppError::from)?;
    Ok(last.into_iter().collect())
}

/// Where a person stands now, from their latest line.
pub(crate) async fn state_now(
    handle: &Handle,
    person: &str,
    now: DateTime<Utc>,
) -> Result<&'static str> {
    Ok(standing(&recent(handle, person, now).await?, now))
}

/// One person's clock now.
pub async fn clock(ctx: &Ctx) -> Result<Clock> {
    let handle = ctx.handle();
    let me = ctx.actor();
    let now = ctx.now();
    let timezone = ctx.timezone();
    let today = ctx.today();
    let recent = recent(handle, me, now).await?;
    let state = standing(&recent, now);
    let todays = lines_between(handle, me, today.starts_at(), today.ends_at()).await?;
    let monday =
        today.date - Duration::days(i64::from(today.date.weekday().num_days_from_monday()));
    let week_start = LocalDay {
        date: monday,
        timezone: timezone.to_string(),
    };
    let week = lines_between(handle, me, week_start.starts_at(), today.ends_at()).await?;
    Ok(Clock {
        now: state.to_string(),
        may_clock_in: state == "out",
        may_break: state == "in",
        may_come_back: broke_off(&recent),
        may_clock_out: state != "out",
        today_minutes: worked(&todays, now),
        week_minutes: worked(&week, now),
        week_planned: {
            let planned = crate::roster::planned_minutes(handle, me, monday).await?;
            if planned > 0 {
                planned
            } else {
                crate::calendar::planned_for(handle, me, monday).await?
            }
        },
        lines: todays,
    })
}

/// One line of a person's own, at the server's instant, when it follows
/// where they are: in only when out (549), a break only when in, back only
/// from a break, out from either; out with nothing open writes nothing (529).
/// After a break longer than the rest between two shifts the person is out,
/// and may press in or back: either one opens a new shift.
pub async fn stamp(ctx: &Ctx, kind: &str) -> Result<Clock> {
    stamp_at(ctx, kind, None).await
}

/// The same, with where the person is when they check in (spec 178).
pub async fn stamp_at(ctx: &Ctx, kind: &str, location: Option<String>) -> Result<Clock> {
    let handle = ctx.handle();
    let me = ctx.actor();
    let now = ctx.now();
    let location =
        xlarge_platform::wire::tidy(location).filter(|place| place.chars().count() <= 160);
    let recent = recent(handle, me, now).await?;
    let state = standing(&recent, now);
    let fits = match kind {
        "in" => state == "out",
        "break" => state == "in",
        "back" => broke_off(&recent),
        "out" => state != "out",
        _ => false,
    };
    if kind == "out" && state == "out" {
        return clock(ctx).await;
    }
    if !fits {
        return Err(AppError::new(match kind {
            "in" => "attendance.clocked_in_already",
            _ => "attendance.not_now",
        }));
    }
    // The transaction asks again where the person is, after moving their row.
    handle
        .guarded(
            "UPSERT type::record('attendance_turn', $me) SET turns += 1;
             LET $latest = (SELECT kind, at FROM clock_line
                 WHERE person = type::record('app_user', $me)
                   AND { LET $line = $this.id;
                       count(SELECT VALUE id FROM clock_line WHERE corrects = $line) = 0 }
                 ORDER BY at DESC LIMIT 1)[0];
             LET $last = $latest.kind ?? 'out';
             LET $ended = $last = 'break' AND $latest.at < <datetime>$rested;
             IF $kind = 'in' AND $last != 'out' AND !$ended {
                 THROW '{\"code\":\"attendance.clocked_in_already\"}'
             };
             IF $kind = 'break' AND $last NOT IN ['in', 'back'] {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             IF $kind = 'back' AND $last != 'break' {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             IF $kind = 'out' AND $last = 'out' {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             CREATE type::record('clock_line', $id) SET person = type::record('app_user', $me),
                 written_at = time::now(), kind = $kind,
                 at = <datetime>$now, day = $day, location = $location ?? NONE,
                 by = type::record('app_user', $me);",
        )
        .bind("me", me)
        .bind("kind", kind)
        .bind("id", ids::new_id())
        .bind("now", now)
        .bind("rested", now - REST_BETWEEN_SHIFTS)
        .bind("day", LocalDay::of(now, ctx.timezone()).to_string())
        .bind("location", location)
        .run()
        .await?;
    clock(ctx).await
}

/// A line written for another person by whoever holds the shared device
/// (spec 178), with where they are. The same rule as one's own: in only when
/// out, out only when in.
pub async fn stamp_for(
    ctx: &Ctx,
    person: &str,
    kind: &str,
    location: Option<String>,
) -> Result<()> {
    let handle = ctx.handle();
    let now = ctx.now();
    let location =
        xlarge_platform::wire::tidy(location).filter(|place| place.chars().count() <= 160);
    let state = standing(&recent(handle, person, now).await?, now);
    let fits = match kind {
        "in" => state == "out",
        "out" => state != "out",
        _ => false,
    };
    if kind == "out" && state == "out" {
        return Ok(());
    }
    if !fits {
        return Err(AppError::new(match kind {
            "in" => "attendance.clocked_in_already",
            _ => "attendance.not_now",
        }));
    }
    handle
        .guarded(
            "UPSERT type::record('attendance_turn', $person) SET turns += 1;
             LET $latest = (SELECT kind, at FROM clock_line
                 WHERE person = type::record('app_user', $person)
                   AND { LET $line = $this.id;
                       count(SELECT VALUE id FROM clock_line WHERE corrects = $line) = 0 }
                 ORDER BY at DESC LIMIT 1)[0];
             LET $last = $latest.kind ?? 'out';
             LET $ended = $last = 'break' AND $latest.at < <datetime>$rested;
             IF $kind = 'in' AND $last != 'out' AND !$ended {
                 THROW '{\"code\":\"attendance.clocked_in_already\"}'
             };
             IF $kind = 'break' AND $last NOT IN ['in', 'back'] {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             IF $kind = 'back' AND $last != 'break' {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             IF $kind = 'out' AND $last = 'out' {
                 THROW '{\"code\":\"attendance.not_now\"}'
             };
             CREATE type::record('clock_line', $id) SET person = type::record('app_user', $person),
                 written_at = time::now(), kind = $kind,
                 at = <datetime>$now, day = $day, location = $location ?? NONE,
                 by = type::record('app_user', $me);",
        )
        .bind("person", person)
        .bind("kind", kind)
        .bind("id", ids::new_id())
        .bind("now", now)
        .bind("rested", now - REST_BETWEEN_SHIFTS)
        .bind("day", LocalDay::of(now, ctx.timezone()).to_string())
        .bind("location", location)
        .bind("me", ctx.actor())
        .run()
        .await?;
    Ok(())
}

/// A manager's correction: a new line for a person, at a moment typed where
/// the workspace is, with the reason, naming the line it puts right where it
/// replaces one. Both are kept; the one put right counts for nothing.
pub async fn correct(ctx: &Ctx, input: Correcting) -> Result<Vec<Line>> {
    let handle = ctx.handle();
    let person = crate::people::person(handle, &input.person).await?;
    if !["in", "break", "back", "out"].contains(&input.kind.as_str()) {
        return Err(AppError::new("attendance.bad_kind").on_field("kind"));
    }
    let at = instant(&input.at, ctx.timezone())
        .ok_or_else(|| AppError::new("attendance.bad_moment").on_field("at"))?;
    if at > ctx.now() {
        return Err(AppError::new("attendance.in_the_future").on_field("at"));
    }
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("attendance.reason_needed").on_field("reason"))?;
    let corrects = tidy(input.corrects);
    handle
        .guarded(
            "UPSERT type::record('attendance_turn', $person) SET turns += 1;
             IF $corrects AND (type::record('clock_line', $corrects).person ?? NONE)
                 != type::record('app_user', $person) {
                 THROW '{\"code\":\"attendance.no_such_line\",\"field\":\"corrects\"}'
             };
             IF $corrects AND count(SELECT VALUE id FROM clock_line
                 WHERE corrects = type::record('clock_line', $corrects)) > 0 {
                 THROW '{\"code\":\"attendance.corrected_already\",\"field\":\"corrects\"}'
             };
             CREATE type::record('clock_line', $id) SET person = type::record('app_user', $person),
                 written_at = time::now(), kind = $kind,
                 at = <datetime>$at, day = $day, by = type::record('app_user', $me),
                 corrects = IF $corrects THEN type::record('clock_line', $corrects) ELSE NONE END,
                 reason = $reason;",
        )
        .bind("person", &person)
        .bind("corrects", corrects)
        .bind("id", ids::new_id())
        .bind("kind", &input.kind)
        .bind("at", at)
        .bind("day", LocalDay::of(at, ctx.timezone()).to_string())
        .bind("me", ctx.actor())
        .bind("reason", reason)
        .run()
        .await?;
    lines(
        ctx,
        LineFilter {
            person: Some(person),
            query: None,
        },
    )
    .await
}

/// The last week's lines, newest first: a person's, or everybody's for a
/// manager, searched by address.
pub async fn lines(ctx: &Ctx, filter: LineFilter) -> Result<Vec<Line>> {
    let person = match tidy(filter.person) {
        Some(person) => Some(crate::people::person(ctx.handle(), &person).await?),
        None => None,
    };
    let now = ctx.now();
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM clock_line
                 WHERE at_ns >= time::nano(<datetime>$since)
                   AND ($person = NONE OR person = type::record('app_user', $person))
                   AND ($query = NONE OR string::contains(string::lowercase(person.email), $query))
                 ORDER BY at DESC LIMIT 300"
        ))
        .bind(("since", now - Duration::days(7)))
        .bind(("person", person))
        .bind((
            "query",
            tidy(filter.query).map(|query| query.to_lowercase()),
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}
