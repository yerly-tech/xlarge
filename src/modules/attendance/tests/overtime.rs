//! Overtime (spec 178, C41) and leave on the timesheet (C56): a day and a week
//! past their thresholds at the workspace's multiplier, the hours payroll
//! takes as extra, and an approved leave written to the work rows as it is
//! decided.

use rust_decimal::Decimal;
use xlarge_module_attendance::model::{Asking, At, Shortening};
use xlarge_module_attendance::overtime::{self, Asked, ToLeave};
use xlarge_module_attendance::{actions, entries, hooks, leave};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

pub(crate) async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    workspace_in(db, key, "Europe/Istanbul").await
}

pub(crate) async fn workspace_in(db: &Db, key: &str, timezone: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some(timezone.into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_attendance::migrate(&handle).await?;
    xlarge_module_attendance::seed(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "attendance", None, None).await?;
    Ok(handle)
}

pub(crate) async fn signed_in(
    db: &Db,
    handle: &Handle,
    key: &str,
    email: &str,
    role: Role,
) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

/// A closed day of work: in at `from` and out at `to`, both on `day`.
pub(crate) async fn worked(
    handle: &Handle,
    person: &str,
    day: &str,
    from: &str,
    to: &str,
) -> Result<()> {
    for (kind, time) in [("in", from), ("out", to)] {
        let at = format!("{day}T{time}:00Z");
        handle
            .conn()
            .query(
                "CREATE clock_line SET person = type::record('app_user', $person),
                     kind = $kind, at = <datetime>$at, day = $day,
                     by = type::record('app_user', $person);",
            )
            .bind(("person", person.to_string()))
            .bind(("kind", kind))
            .bind(("at", at))
            .bind(("day", day.to_string()))
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
    }
    Ok(())
}

fn after() -> Clock {
    Clock::fixed("2026-10-12T00:00:00Z").expect("an instant")
}

pub(crate) async fn punch(
    handle: &Handle,
    person: &str,
    day: &str,
    time: &str,
    kind: &str,
) -> Result<()> {
    punch_at(handle, person, day, &format!("{day}T{time}:00Z"), kind).await
}

async fn punch_at(handle: &Handle, person: &str, day: &str, at: &str, kind: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE clock_line SET person = type::record('app_user', $person),
                 kind = $kind, at = <datetime>$at, day = $day,
                 by = type::record('app_user', $person);",
        )
        .bind(("person", person.to_string()))
        .bind(("kind", kind))
        .bind(("at", at.to_string()))
        .bind(("day", day.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn a_week_over_forty_five_hours_is_overtime_at_time_and_a_half() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(after());
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = manager.actor().to_string();
    // Six eight-hour days: forty-eight hours, three over the week.
    for day in [
        "2026-10-05",
        "2026-10-06",
        "2026-10-07",
        "2026-10-08",
        "2026-10-09",
        "2026-10-10",
    ] {
        worked(&handle, &person, day, "08:00", "16:00").await?;
    }
    let found = overtime::of_person(&manager, &person, "2026-10-05", "2026-10-10").await?;
    assert_eq!(found.daily_minutes, 0);
    assert_eq!(found.weekly_minutes, 180);
    assert_eq!(found.total_minutes, 180);
    assert_eq!(found.hours, Decimal::from(3));
    assert_eq!(found.multiplier, Decimal::new(15, 1));

    let rule = overtime::rule(&handle).await?;
    assert_eq!(rule.weekly_minutes, 45 * 60);
    assert_eq!(rule.daily_minutes, 8 * 60);
    Ok(())
}

#[tokio::test]
async fn a_long_day_is_counted_once_and_the_rule_is_the_workspace_s() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(after());
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = manager.actor().to_string();
    for day in ["2026-10-05", "2026-10-06", "2026-10-07", "2026-10-08"] {
        worked(&handle, &person, day, "08:00", "15:00").await?;
    }
    // A ten-hour Friday: two hours past the day, and the week stays under 45.
    worked(&handle, &person, "2026-10-09", "08:00", "18:00").await?;
    let found = overtime::of_person(&manager, &person, "2026-10-05", "2026-10-09").await?;
    assert_eq!(found.daily_minutes, 120);
    assert_eq!(found.weekly_minutes, 0);

    overtime::set_rule(
        &handle,
        overtime::SetRule {
            daily_minutes: Some(600),
            weekly_minutes: Some(45 * 60),
            multiplier: Some(Decimal::new(2, 0)),
        },
    )
    .await?;
    let again = overtime::of_person(&manager, &person, "2026-10-05", "2026-10-09").await?;
    assert_eq!(again.total_minutes, 0, "ten hours is this workspace's day");
    assert_eq!(again.multiplier, Decimal::from(2));
    Ok(())
}

#[tokio::test]
async fn overtime_becomes_hours_of_compensatory_leave_on_request() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = manager.actor().to_string();
    for day in [
        "2026-10-05",
        "2026-10-06",
        "2026-10-07",
        "2026-10-08",
        "2026-10-09",
        "2026-10-10",
    ] {
        worked(&handle, &person, day, "08:00", "16:00").await?;
    }
    let turned = overtime::turn_into_leave(
        &manager,
        ToLeave {
            person: None,
            from: "2026-10-05".into(),
            to: "2026-10-10".into(),
            year: Some(2026),
        },
    )
    .await?;
    assert_eq!(turned["hours"], "3");
    assert_eq!(turned["days"], "0.375");
    assert_eq!(turned["type"], "compensatory");

    let mut response = handle
        .conn()
        .query(
            "SELECT hours, days FROM type::record('leave_allocation', [$person, 'compensatory', 2026])",
        )
        .bind(("person", person))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let kept: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let kept = kept.expect("the allocation");
    assert_eq!(kept["hours"], "3");
    assert_eq!(kept["days"], "0.375");
    Ok(())
}

#[tokio::test]
async fn an_approved_leave_is_on_the_timesheet_without_a_second_act() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.add_hooks(hooks::definitions())?;

    let asked = leave::ask(
        &person,
        Asking {
            kind: "unpaid".into(),
            from: "2027-05-03".into(),
            to: "2027-05-07".into(),
            unit: None,
            from_time: None,
            to_time: None,
            half_first: None,
            half_last: None,
            note: None,
            delegate: None,
        },
    )
    .await?;
    registry
        .call(
            &manager,
            "attendance.approve",
            serde_json::json!({ "id": asked.row.id, "version": asked.row.version }),
        )
        .await?;

    let rows = entries::list(
        &manager,
        entries::Span {
            person: person.actor().to_string(),
            from: "2027-05-03".into(),
            to: "2027-05-07".into(),
        },
    )
    .await?;
    let leave_rows: Vec<_> = rows
        .items
        .iter()
        .filter(|row| row.kind == "leave")
        .collect();
    assert_eq!(leave_rows.len(), 5, "Monday to Friday");
    assert!(leave_rows.iter().all(|row| row.hours == Decimal::from(8)));
    Ok(())
}

#[tokio::test]
async fn withdrawing_or_shortening_a_leave_drops_the_days_given_back() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.add_hooks(hooks::definitions())?;

    let asked = leave::ask(
        &person,
        Asking {
            kind: "unpaid".into(),
            from: "2027-05-03".into(),
            to: "2027-05-07".into(),
            unit: None,
            from_time: None,
            to_time: None,
            half_first: None,
            half_last: None,
            note: None,
            delegate: None,
        },
    )
    .await?;
    registry
        .call(
            &manager,
            "attendance.approve",
            serde_json::json!({ "id": asked.row.id, "version": asked.row.version }),
        )
        .await?;
    let approved = leave::leave(&manager, &asked.row.id).await?;
    leave::withdraw(
        &person,
        At {
            id: approved.row.id,
            version: approved.row.version,
        },
    )
    .await?;
    let gone = entries::list(
        &manager,
        entries::Span {
            person: person.actor().to_string(),
            from: "2027-05-03".into(),
            to: "2027-05-07".into(),
        },
    )
    .await?;
    assert!(
        gone.items.iter().all(|row| row.kind != "leave"),
        "a withdrawn leave leaves no day: {gone:?}"
    );

    let longer = leave::ask(
        &person,
        Asking {
            kind: "unpaid".into(),
            from: "2027-05-10".into(),
            to: "2027-05-14".into(),
            unit: None,
            from_time: None,
            to_time: None,
            half_first: None,
            half_last: None,
            note: None,
            delegate: None,
        },
    )
    .await?;
    registry
        .call(
            &manager,
            "attendance.approve",
            serde_json::json!({ "id": longer.row.id, "version": longer.row.version }),
        )
        .await?;
    let approved = leave::leave(&manager, &longer.row.id).await?;
    leave::shorten(
        &person,
        Shortening {
            id: approved.row.id,
            version: approved.row.version,
            to: "2027-05-12".into(),
        },
    )
    .await?;
    let kept = entries::list(
        &manager,
        entries::Span {
            person: person.actor().to_string(),
            from: "2027-05-10".into(),
            to: "2027-05-14".into(),
        },
    )
    .await?;
    let days: Vec<_> = kept
        .items
        .iter()
        .filter(|row| row.kind == "leave")
        .map(|row| row.day.as_str())
        .collect();
    assert_eq!(days, ["2027-05-10", "2027-05-11", "2027-05-12"]);
    Ok(())
}

#[tokio::test]
async fn the_signed_in_person_asks_for_their_own_overtime() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = manager.actor().to_string();
    for day in ["2026-10-05", "2026-10-06"] {
        worked(&handle, &person, day, "08:00", "18:00").await?;
    }
    let found = overtime::overtime(
        &manager,
        Asked {
            person: None,
            from: "2026-10-05".into(),
            to: "2026-10-06".into(),
        },
    )
    .await?;
    assert_eq!(found.daily_minutes, 240);
    Ok(())
}

#[tokio::test]
async fn a_night_shift_is_one_span_and_an_open_line_stops_at_the_end_of_its_day() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(after());
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let person = manager.actor().to_string();
    // Monday 20:00 to Tuesday 08:00 is twelve hours, four past the day.
    punch(&handle, &person, "2026-10-05", "20:00", "in").await?;
    punch(&handle, &person, "2026-10-06", "08:00", "out").await?;
    let night = overtime::of_person(&manager, &person, "2026-10-05", "2026-10-11").await?;
    assert_eq!(night.daily_minutes, 240);
    assert_eq!(night.weekly_minutes, 0);

    let open = manager.actor().to_string();
    // A second person is not available; the same person clocks in later in the
    // week and never out. The payroll instant is the Monday after.
    punch(&handle, &open, "2026-10-07", "08:00", "in").await?;
    let forgotten = overtime::of_person(&manager, &open, "2026-10-05", "2026-10-11").await?;
    // The night's four hours, plus the open Wednesday counted to midnight
    // (08:00 UTC to 21:00 UTC, thirteen hours, five of them overtime).
    assert_eq!(forgotten.daily_minutes, 240 + 300);
    assert_eq!(forgotten.weekly_minutes, 0);
    Ok(())
}

#[tokio::test]
async fn an_open_shift_stops_at_workspace_midnight() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-12-27T21:05:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    // 13:00 UTC is 16:00 in Istanbul. The eight hours to midnight have
    // finished, and the five minutes of Monday do not belong to Sunday.
    punch(&handle, manager.actor(), "2026-12-27", "13:00", "in").await?;
    let found = overtime::overtime(
        &manager,
        Asked {
            person: None,
            from: "2026-12-27".into(),
            to: "2026-12-27".into(),
        },
    )
    .await?;
    assert_eq!(found.daily_minutes, 0);
    Ok(())
}

pub(crate) async fn range_workspace(zone: &str) -> Result<Ctx> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-02T09:00:00Z").expect("an instant"));
    let handle = workspace_in(&db, "acme", zone).await?;
    signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await
}

#[tokio::test]
async fn range_end_saturday_night_counts_toward_the_week_once() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    for day in [
        "2026-10-26",
        "2026-10-27",
        "2026-10-28",
        "2026-10-29",
        "2026-10-30",
    ] {
        worked(handle, person, day, "08:00", "16:00").await?;
    }
    // Saturday 18:00 to Sunday 06:00 local gives 52 hours in total.
    punch(handle, person, "2026-10-31", "15:00", "in").await?;
    punch(handle, person, "2026-11-01", "03:00", "out").await?;
    let week = overtime::of_person(&ctx, person, "2026-10-26", "2026-10-31").await?;
    assert_eq!((week.daily_minutes, week.weekly_minutes), (240, 180));
    assert_eq!(week.hours, Decimal::from(7));
    Ok(())
}

#[tokio::test]
async fn range_end_sunday_night_belongs_to_the_week_it_started() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    // Both instants are on Sunday in UTC. The clock-out is Monday 02:00 local.
    punch(handle, person, "2026-10-25", "13:00", "in").await?;
    punch_at(handle, person, "2026-10-26", "2026-10-25T23:00:00Z", "out").await?;
    let week = overtime::of_person(&ctx, person, "2026-10-19", "2026-10-25").await?;
    assert_eq!(week.hours, Decimal::from(2));
    let next = overtime::of_person(&ctx, person, "2026-10-26", "2026-11-01").await?;
    assert_eq!(next.total_minutes, 0);
    Ok(())
}

#[tokio::test]
async fn range_end_berlin_counts_elapsed_time_across_both_clock_changes() -> Result<()> {
    let ctx = range_workspace("Europe/Berlin").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    // Local midnight to the following midnight on the 23- and 25-hour days.
    for (day, next, start, end, elapsed) in [
        (
            "2026-03-29",
            "2026-03-30",
            "2026-03-28T23:00:00Z",
            "2026-03-29T22:00:00Z",
            23,
        ),
        (
            "2026-10-25",
            "2026-10-26",
            "2026-10-24T22:00:00Z",
            "2026-10-25T23:00:00Z",
            25,
        ),
    ] {
        punch_at(handle, person, day, start, "in").await?;
        punch_at(handle, person, next, end, "out").await?;
        let found = overtime::of_person(&ctx, person, day, day).await?;
        assert_eq!(found.hours, Decimal::from(elapsed - 8));
    }
    Ok(())
}

#[tokio::test]
async fn range_end_without_a_clock_out_stops_at_midnight_even_after_a_break() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    punch(handle, person, "2026-10-31", "13:00", "in").await?;
    punch_at(
        handle,
        person,
        "2026-11-01",
        "2026-10-31T22:00:00Z",
        "break",
    )
    .await?;
    punch_at(handle, person, "2026-11-01", "2026-10-31T22:30:00Z", "back").await?;
    let both = overtime::of_person(&ctx, person, "2026-10-31", "2026-11-01").await?;
    assert_eq!(both.total_minutes, 0);
    let next = overtime::of_person(&ctx, person, "2026-11-01", "2026-11-01").await?;
    assert_eq!(next.total_minutes, 0);
    Ok(())
}

#[tokio::test]
async fn range_end_berlin_nights_include_the_clock_change_after_midnight() -> Result<()> {
    let ctx = range_workspace("Europe/Berlin").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    // Both shifts run from 22:00 to 08:00 local. One loses an hour and one gains one.
    for (day, next, start, end, hours) in [
        ("2026-03-28", "2026-03-29", "21:00", "06:00", 9),
        ("2026-10-24", "2026-10-25", "20:00", "07:00", 11),
    ] {
        punch(handle, person, day, start, "in").await?;
        punch(handle, person, next, end, "out").await?;
        let found = overtime::of_person(&ctx, person, day, day).await?;
        assert_eq!(found.hours, Decimal::from(hours - 8));
    }
    Ok(())
}

#[tokio::test]
async fn range_end_a_break_after_midnight_does_not_start_a_second_shift() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let (handle, person) = (ctx.handle(), ctx.actor());
    // 20:00 to 11:00 local with a break from 00:30 to 01:00.
    punch(handle, person, "2026-10-31", "17:00", "in").await?;
    punch_at(
        handle,
        person,
        "2026-11-01",
        "2026-10-31T21:30:00Z",
        "break",
    )
    .await?;
    punch_at(handle, person, "2026-11-01", "2026-10-31T22:00:00Z", "back").await?;
    punch(handle, person, "2026-11-01", "08:00", "out").await?;
    let first = overtime::of_person(&ctx, person, "2026-10-31", "2026-10-31").await?;
    let second = overtime::of_person(&ctx, person, "2026-11-01", "2026-11-01").await?;
    assert_eq!((first.total_minutes, second.total_minutes), (390, 0));
    Ok(())
}

async fn correction(
    ctx: &Ctx,
    day: &str,
    time: &str,
    kind: &str,
    corrects: Option<String>,
) -> Result<String> {
    let at = format!("{day}T{time}");
    let lines = xlarge_module_attendance::clock::correct(
        ctx,
        xlarge_module_attendance::model::Correcting {
            person: ctx.actor().to_string(),
            kind: kind.into(),
            at: at.clone(),
            reason: at.clone(),
            corrects,
        },
    )
    .await?;
    Ok(lines
        .into_iter()
        .find(|line| line.reason.as_deref() == Some(&at))
        .expect("new line")
        .id)
}

#[tokio::test]
async fn correction_without_a_target_keeps_the_first_clock_in() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let mut extra = Vec::new();
    for (day, start, end, added) in [
        ("2026-10-27", "09:00", "17:00", "08:45"),
        ("2026-10-28", "08:00", "16:00", "09:00"),
        ("2026-10-29", "08:00", "16:00", "08:00"),
    ] {
        correction(&ctx, day, start, "in", None).await?;
        correction(&ctx, day, end, "out", None).await?;
        correction(&ctx, day, added, "in", None).await?;
        extra.push(
            overtime::of_person(&ctx, ctx.actor(), day, day)
                .await?
                .total_minutes,
        );
    }
    assert_eq!(extra, [15, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn correction_moving_lunch_past_the_return_keeps_one_shift() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let day = "2026-10-30";
    correction(&ctx, day, "08:00", "in", None).await?;
    let lunch = correction(&ctx, day, "12:00", "out", None).await?;
    correction(&ctx, day, "13:00", "in", None).await?;
    correction(&ctx, day, "17:00", "out", None).await?;
    correction(&ctx, day, "13:10", "out", Some(lunch)).await?;
    let found = overtime::of_person(&ctx, ctx.actor(), day, day).await?;
    assert_eq!(found.total_minutes, 0);
    Ok(())
}

#[tokio::test]
async fn correction_with_a_target_replaces_the_clock_in_and_a_new_day_starts_fresh() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    let day = "2026-10-31";
    // The forgotten Friday ends at midnight. Saturday's first in is explicitly replaced.
    correction(&ctx, "2026-10-30", "15:00", "in", None).await?;
    let original = correction(&ctx, day, "08:00", "in", None).await?;
    correction(&ctx, day, "17:00", "out", None).await?;
    correction(&ctx, day, "09:00", "in", Some(original)).await?;
    let found = overtime::of_person(&ctx, ctx.actor(), "2026-10-30", day).await?;
    assert_eq!(found.total_minutes, 60);
    Ok(())
}

#[tokio::test]
async fn corrected_breaks_keep_the_afternoon_and_the_overnight_return() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    // Count every worked minute so that a missing half-day cannot hide below the threshold.
    overtime::set_rule(
        ctx.handle(),
        overtime::SetRule {
            daily_minutes: Some(0),
            weekly_minutes: None,
            multiplier: None,
        },
    )
    .await?;
    let mut minutes = Vec::new();
    // Each pair gives the punch entered first and its optional replacement.
    for (day, noon, afternoon) in [
        ("2026-10-27", ("break", None), ("in", None)),
        ("2026-10-28", ("out", Some("break")), ("in", None)),
        ("2026-10-29", ("break", None), ("back", Some("in"))),
        ("2026-10-30", ("break", Some("out")), ("back", None)),
        ("2026-10-31", ("out", None), ("back", None)),
    ] {
        correction(&ctx, day, "08:00", "in", None).await?;
        for (at, (kind, replacement)) in [("12:00", noon), ("13:00", afternoon)] {
            let id = correction(&ctx, day, at, kind, None).await?;
            if let Some(new_kind) = replacement {
                correction(&ctx, day, at, new_kind, Some(id)).await?;
            }
        }
        correction(&ctx, day, "17:00", "out", None).await?;
        minutes.push(
            overtime::of_person(&ctx, ctx.actor(), day, day)
                .await?
                .total_minutes,
        );
    }

    let day = "2026-11-01";
    let next = "2026-11-02";
    correction(&ctx, day, "22:00", "in", None).await?;
    correction(&ctx, next, "00:30", "break", None).await?;
    correction(&ctx, next, "01:00", "in", None).await?;
    correction(&ctx, next, "06:00", "out", None).await?;
    minutes.push(
        overtime::of_person(&ctx, ctx.actor(), day, next)
            .await?
            .total_minutes,
    );
    assert_eq!(minutes, [480, 480, 480, 480, 480, 450]);
    assert_eq!(
        overtime::of_person(&ctx, ctx.actor(), day, day)
            .await?
            .total_minutes,
        450
    );
    assert_eq!(
        overtime::of_person(&ctx, ctx.actor(), next, next)
            .await?
            .total_minutes,
        0
    );
    Ok(())
}
