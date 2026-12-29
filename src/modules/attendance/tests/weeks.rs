//! A week is judged whole, Monday to Sunday, whichever range asks (#425): its
//! overtime belongs to the range its Sunday is in, so the months together have
//! exactly what the weeks do, over the end of a year too.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use xlarge_module_attendance::overtime::{self, Overtime};
use xlarge_platform::clock::{Clock, LocalDay};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

use crate::overtime::{signed_in, worked, workspace_in};

async fn in_february(zone: &str) -> Result<Ctx> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2027-02-10T09:00:00Z").expect("an instant"));
    let handle = workspace_in(&db, "acme", zone).await?;
    signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await
}

fn day(text: &str) -> NaiveDate {
    text.parse().expect("a day")
}

/// Eight hours on each of so many days from `first` on.
async fn eight_hours_from(ctx: &Ctx, first: &str, days: i64) -> Result<()> {
    for offset in 0..days {
        let on = (day(first) + Duration::days(offset)).to_string();
        worked(ctx.handle(), ctx.actor(), &on, "08:00", "16:00").await?;
    }
    Ok(())
}

async fn weekly(ctx: &Ctx, from: &str, to: &str) -> Result<(i64, i64)> {
    let found = overtime::of_person(ctx, ctx.actor(), from, to).await?;
    Ok((found.daily_minutes, found.weekly_minutes))
}

/// Forty-eight hours from Monday 28 September to Saturday 3 October: October
/// has the three beyond forty-five, September none, and so does every range
/// that has the Sunday or does not.
#[tokio::test]
async fn a_week_the_month_s_end_divides_is_the_later_month_s() -> Result<()> {
    let ctx = in_february("UTC").await?;
    eight_hours_from(&ctx, "2026-09-28", 6).await?;
    for (from, to, minutes) in [
        ("2026-09-28", "2026-10-04", 180),
        ("2026-09-01", "2026-09-30", 0),
        ("2026-10-01", "2026-10-31", 180),
        ("2026-09-01", "2026-10-31", 180),
        ("2026-09-28", "2026-10-03", 0),
        ("2026-10-04", "2026-10-04", 180),
    ] {
        assert_eq!(weekly(&ctx, from, to).await?, (0, minutes), "{from} {to}");
    }
    Ok(())
}

/// Monday 28 December to Saturday 2 January, with a ten-hour Wednesday: the
/// two hours stay the Wednesday's, the week's three are January's.
#[tokio::test]
async fn a_week_over_the_end_of_a_year_is_january_s() -> Result<()> {
    let ctx = in_february("UTC").await?;
    for (on, end) in [
        ("2026-12-28", "16:00"),
        ("2026-12-29", "16:00"),
        ("2026-12-30", "18:00"),
        ("2026-12-31", "16:00"),
        ("2027-01-01", "16:00"),
        ("2027-01-02", "16:00"),
    ] {
        worked(ctx.handle(), ctx.actor(), on, "08:00", end).await?;
    }
    assert_eq!(weekly(&ctx, "2026-12-28", "2027-01-03").await?, (120, 180));
    assert_eq!(weekly(&ctx, "2026-12-01", "2026-12-31").await?, (120, 0));
    assert_eq!(weekly(&ctx, "2027-01-01", "2027-01-31").await?, (0, 180));
    Ok(())
}

/// Somebody who began on the Tuesday, and somebody whose last day was the
/// Saturday: the days they worked are judged with the rest of that week.
#[tokio::test]
async fn a_week_somebody_joins_or_leaves_in_is_judged_by_the_days_they_worked() -> Result<()> {
    // From Tuesday 29 September to Sunday 4 October, and then as usual.
    let joined = in_february("UTC").await?;
    eight_hours_from(&joined, "2026-09-29", 6).await?;
    eight_hours_from(&joined, "2026-10-05", 5).await?;
    assert_eq!(weekly(&joined, "2026-09-01", "2026-09-30").await?, (0, 0));
    assert_eq!(weekly(&joined, "2026-10-01", "2026-10-31").await?, (0, 180));
    // Until Friday 2 October: forty hours, and nobody makes them up.
    let left = in_february("UTC").await?;
    eight_hours_from(&left, "2026-09-21", 5).await?;
    eight_hours_from(&left, "2026-09-28", 5).await?;
    assert_eq!(weekly(&left, "2026-09-01", "2026-09-30").await?, (0, 0));
    assert_eq!(weekly(&left, "2026-10-01", "2026-10-31").await?, (0, 0));
    Ok(())
}

/// The same numbers every run.
struct Dice(u64);

impl Dice {
    fn upto(&mut self, sides: u64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        i64::try_from((self.0 >> 33) % sides).expect("small")
    }
}

/// When what was pressed.
type Presses = Vec<(DateTime<Utc>, &'static str)>;

/// One person's lines from `first` to `last`, and the minutes each day has.
fn roster(
    dice: &mut Dice,
    zone: &str,
    first: NaiveDate,
    last: NaiveDate,
) -> (Presses, BTreeMap<NaiveDate, i64>) {
    let mut lines = Vec::new();
    let mut truth = BTreeMap::new();
    let mut free_from = first;
    // After a forgotten clock-out the day has to begin with an in.
    let mut may_come_back = false;
    for on in first.iter_days().take_while(|on| *on <= last) {
        let roll = dice.upto(20);
        if on < free_from || roll < 2 {
            continue;
        }
        let here = LocalDay {
            date: on,
            timezone: zone.to_string(),
        };
        let start = here.starts_at() + Duration::minutes(8 * 60 + 15 * dice.upto(5));
        let opens = if may_come_back && dice.upto(2) == 0 {
            "back"
        } else {
            "in"
        };
        let again = if dice.upto(2) == 0 { "back" } else { "in" };
        may_come_back = false;
        let minutes = match roll {
            // A night: twenty o'clock, a break after midnight, home by seven.
            2..=4 => {
                let start = start + Duration::hours(12);
                let pause = here.ends_at() + Duration::minutes(30);
                let end = pause + Duration::minutes(240 + 15 * dice.upto(8));
                lines.push((start, "in"));
                lines.push((pause, "break"));
                lines.push((pause + Duration::minutes(30), again));
                lines.push((end, "out"));
                free_from = on + Duration::days(2);
                (end - start).num_minutes() - 30
            }
            // A break nobody came back from.
            5 | 6 => {
                let morning = 180 + 15 * dice.upto(8);
                lines.push((start, opens));
                lines.push((start + Duration::minutes(morning), "break"));
                may_come_back = true;
                morning
            }
            // A clock-out nobody pressed: until midnight.
            7 => {
                lines.push((start, opens));
                (here.ends_at() - start).num_minutes()
            }
            _ => {
                let end = start + Duration::minutes(480 + 15 * dice.upto(12));
                lines.push((start, opens));
                lines.push((start + Duration::minutes(240), "break"));
                lines.push((start + Duration::minutes(285), again));
                lines.push((end, "out"));
                (end - start).num_minutes() - 45
            }
        };
        truth.insert(on, minutes);
    }
    (lines, truth)
}

/// What the days between two others come to, worked out from the roster and
/// not from the product: past eight hours a day, and past forty-five of the
/// first eight a week.
fn by_hand(truth: &BTreeMap<NaiveDate, i64>, from: NaiveDate, to: NaiveDate) -> (i64, i64) {
    let daily = truth
        .range(from..=to)
        .map(|(_, minutes)| (minutes - 480).max(0))
        .sum();
    let weekly = from
        .iter_days()
        .take_while(|on| *on <= to)
        .filter(|on| on.weekday() == chrono::Weekday::Sun)
        .map(|sunday| {
            let plain: i64 = truth
                .range(sunday - Duration::days(6)..=sunday)
                .map(|(_, minutes)| (*minutes).min(480))
                .sum();
            (plain - 2700).max(0)
        })
        .sum();
    (daily, weekly)
}

/// Rosters nobody chose, from Monday 1 June 2026 to Sunday 31 January 2027:
/// every week and every month has what the roster says by hand, and the eight
/// months together exactly what the thirty-five weeks do.
#[tokio::test]
async fn the_months_together_have_exactly_what_the_weeks_do() -> Result<()> {
    let (first, last) = (day("2026-06-01"), day("2027-01-31"));
    let weeks: Vec<_> = (0..35)
        .map(|n| {
            let monday = first + Duration::days(7 * n);
            (monday, monday + Duration::days(6))
        })
        .collect();
    let months: Vec<_> = first
        .iter_days()
        .take_while(|on| *on <= last)
        .filter(|on| on.day() == 1)
        .map(|on| {
            let next = (on + Duration::days(32)).with_day(1).expect("a month");
            (on, next - Duration::days(1))
        })
        .collect();
    assert_eq!((weeks.len(), months.len()), (35, 8));
    let mut dice = Dice(20_261_229);
    for zone in ["Europe/Istanbul", "Europe/Berlin"] {
        let ctx = in_february(zone).await?;
        let mut people = Vec::new();
        for n in 0..4 {
            let user = identity::create_user(
                ctx.handle(),
                NewUser {
                    email: format!("p{n}@example.com"),
                    name: format!("P{n}"),
                    role: Role::Staff,
                    password: None,
                },
            )
            .await?;
            let (lines, truth) = roster(&mut dice, zone, first, last);
            let rows: Vec<_> = lines
                .iter()
                .map(|(at, kind)| {
                    serde_json::json!({
                        "at": at.to_rfc3339(), "kind": kind,
                        "day": LocalDay::of(*at, zone).to_string(),
                    })
                })
                .collect();
            ctx.handle()
                .conn()
                .query(
                    "FOR $row IN $rows {
                         CREATE clock_line SET person = type::record('app_user', $person),
                             kind = $row.kind, at = <datetime> $row.at, day = $row.day,
                             by = type::record('app_user', $person);
                     };",
                )
                .bind(("rows", rows))
                .bind(("person", user.id.clone()))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
            people.push((user.id, truth));
        }
        let ids: Vec<String> = people.iter().map(|(id, _)| id.clone()).collect();
        let mut sums = Vec::new();
        for ranges in [&weeks, &months] {
            let mut sum = BTreeMap::<String, (i64, i64)>::new();
            for (from, to) in ranges {
                let found: BTreeMap<String, Overtime> =
                    overtime::of_people(&ctx, &ids, &from.to_string(), &to.to_string()).await?;
                for (id, truth) in &people {
                    let got = (found[id].daily_minutes, found[id].weekly_minutes);
                    assert_eq!(got, by_hand(truth, *from, *to), "{zone} {id} {from} {to}");
                    let so_far = sum.entry(id.clone()).or_default();
                    *so_far = (so_far.0 + got.0, so_far.1 + got.1);
                }
            }
            sums.push(sum);
        }
        assert_eq!(sums[0], sums[1], "{zone}");
        assert!(
            sums[0]
                .values()
                .all(|(daily, weekly)| *daily > 0 && *weekly > 0),
            "a roster with no overtime proves nothing: {sums:?}"
        );
    }
    Ok(())
}
