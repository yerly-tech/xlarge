//! A break nobody came back from (#428): longer than the rest between two
//! shifts, it ended the shift where it began, and what follows is a new shift
//! on its own day. The hours are the same for a day, a week and a month, in a
//! zone whose day has 23, 24 or 25 hours, and the clock, the kiosk and the
//! presence list say the same.

use rust_decimal::Decimal;
use xlarge_module_attendance::model::{Correcting, KioskStamp, NewBadge, NewWorkLocation};
use xlarge_module_attendance::{clock, kiosk, overtime, whereabouts};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::error::Result;
use xlarge_platform::identity::Role;

use crate::overtime::{punch, range_workspace, signed_in, workspace};

/// The lines of one person, as a manager types them: a day, a time where the
/// workspace is, and what happened.
async fn typed(ctx: &Ctx, lines: &[(&str, &str, &str)]) -> Result<()> {
    for (day, time, kind) in lines {
        clock::correct(
            ctx,
            Correcting {
                person: ctx.actor().to_string(),
                kind: (*kind).into(),
                at: format!("{day}T{time}"),
                reason: "As it was".into(),
                corrects: None,
            },
        )
        .await?;
    }
    Ok(())
}

/// Every minute counts as overtime, so an answer is the minutes worked.
async fn count_every_minute(ctx: &Ctx) -> Result<()> {
    overtime::set_rule(
        ctx.handle(),
        overtime::SetRule {
            daily_minutes: Some(0),
            weekly_minutes: None,
            multiplier: None,
        },
    )
    .await?;
    Ok(())
}

async fn minutes(ctx: &Ctx, from: &str, to: &str) -> Result<i64> {
    Ok(overtime::of_person(ctx, ctx.actor(), from, to)
        .await?
        .total_minutes)
}

/// In 08:00, break 12:00, the next day back 08:00, out 17:00: four hours and
/// nine, whichever of the two starts opens the second day, across an ordinary
/// night and both nights the clocks change.
#[tokio::test]
async fn a_break_left_open_ends_its_shift_where_it_began() -> Result<()> {
    for (zone, first, second, week, month) in [
        (
            "Europe/Istanbul",
            "2026-10-27",
            "2026-10-28",
            ("2026-10-26", "2026-11-01"),
            ("2026-10-01", "2026-10-31"),
        ),
        // Sunday has 25 hours, then 23.
        (
            "Europe/Berlin",
            "2026-10-24",
            "2026-10-25",
            ("2026-10-19", "2026-10-25"),
            ("2026-10-01", "2026-10-31"),
        ),
        (
            "Europe/Berlin",
            "2026-03-28",
            "2026-03-29",
            ("2026-03-23", "2026-03-29"),
            ("2026-03-01", "2026-03-31"),
        ),
    ] {
        for start in ["back", "in"] {
            let ctx = range_workspace(zone).await?;
            typed(
                &ctx,
                &[
                    (first, "08:00", "in"),
                    (first, "12:00", "break"),
                    (second, "08:00", start),
                    (second, "17:00", "out"),
                ],
            )
            .await?;
            // The rule as it comes: one hour past eight on the second day.
            let extra = [
                minutes(&ctx, first, first).await?,
                minutes(&ctx, second, second).await?,
                minutes(&ctx, week.0, week.1).await?,
                minutes(&ctx, month.0, month.1).await?,
            ];
            assert_eq!(extra, [0, 60, 60, 60], "{zone} {second} {start}");
            count_every_minute(&ctx).await?;
            let all = [
                minutes(&ctx, first, first).await?,
                minutes(&ctx, second, second).await?,
                minutes(&ctx, week.0, week.1).await?,
                minutes(&ctx, month.0, month.1).await?,
            ];
            assert_eq!(all, [240, 540, 780, 780], "{zone} {second} {start}");
        }
    }
    Ok(())
}

/// In 22:00, break 00:30, back 01:00, out 06:00 is one shift of the evening
/// it began, also in the night that loses an hour and the one that gains one.
#[tokio::test]
async fn a_night_shift_with_a_break_after_midnight_stays_one_shift() -> Result<()> {
    for (zone, evening, morning, worked) in [
        ("Europe/Istanbul", "2026-10-27", "2026-10-28", 450),
        ("Europe/Berlin", "2026-10-24", "2026-10-25", 510),
        ("Europe/Berlin", "2026-03-28", "2026-03-29", 390),
    ] {
        for start in ["back", "in"] {
            let ctx = range_workspace(zone).await?;
            count_every_minute(&ctx).await?;
            typed(
                &ctx,
                &[
                    (evening, "22:00", "in"),
                    (morning, "00:30", "break"),
                    (morning, "01:00", start),
                    (morning, "06:00", "out"),
                ],
            )
            .await?;
            assert_eq!(
                [
                    minutes(&ctx, evening, evening).await?,
                    minutes(&ctx, morning, morning).await?,
                    minutes(&ctx, evening, morning).await?,
                ],
                [worked, 0, worked],
                "{zone} {morning} {start}"
            );
        }
    }
    Ok(())
}

/// Eleven hours is still a break and a minute more is not, counted in hours
/// that passed and not in what the clock on the wall says.
#[tokio::test]
async fn eleven_hours_are_the_longest_break() -> Result<()> {
    for (zone, evening, morning, broke, first, second) in [
        // 21:00 to 08:00.
        (
            "Europe/Istanbul",
            "2026-10-27",
            "2026-10-28",
            "21:00",
            240,
            0,
        ),
        (
            "Europe/Istanbul",
            "2026-10-27",
            "2026-10-28",
            "20:59",
            119,
            120,
        ),
        // Eleven hours on the wall, twelve that passed; then twelve and eleven.
        (
            "Europe/Berlin",
            "2026-10-24",
            "2026-10-25",
            "21:00",
            120,
            120,
        ),
        ("Europe/Berlin", "2026-03-28", "2026-03-29", "20:00", 180, 0),
    ] {
        let ctx = range_workspace(zone).await?;
        count_every_minute(&ctx).await?;
        typed(
            &ctx,
            &[
                (evening, "19:00", "in"),
                (evening, broke, "break"),
                (morning, "08:00", "back"),
                (morning, "10:00", "out"),
            ],
        )
        .await?;
        assert_eq!(
            [
                minutes(&ctx, evening, evening).await?,
                minutes(&ctx, morning, morning).await?,
            ],
            [first, second],
            "{zone} {morning} {broke}"
        );
    }
    Ok(())
}

/// A break nobody came back from, and one closed with a late "out", both end
/// at the break; one after midnight keeps the half hour before it.
#[tokio::test]
async fn a_break_with_nothing_after_it_keeps_what_was_worked() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    count_every_minute(&ctx).await?;
    typed(
        &ctx,
        &[
            ("2026-10-26", "08:00", "in"),
            ("2026-10-26", "12:00", "break"),
            ("2026-10-27", "08:00", "out"),
            ("2026-10-29", "22:00", "in"),
            ("2026-10-30", "00:30", "break"),
        ],
    )
    .await?;
    for (day, worked) in [
        ("2026-10-26", 240),
        ("2026-10-27", 0),
        ("2026-10-29", 150),
        ("2026-10-30", 0),
    ] {
        assert_eq!(minutes(&ctx, day, day).await?, worked, "{day}");
    }
    assert_eq!(minutes(&ctx, "2026-10-01", "2026-10-31").await?, 390);
    Ok(())
}

/// A shift nobody closed stops at midnight, and an "out" two days later is no
/// end of it: the answer is the same whether or not the range reaches it.
#[tokio::test]
async fn an_out_days_later_does_not_stretch_the_shift() -> Result<()> {
    let ctx = range_workspace("Europe/Istanbul").await?;
    count_every_minute(&ctx).await?;
    typed(
        &ctx,
        &[
            ("2026-10-29", "16:00", "in"),
            ("2026-10-31", "08:00", "out"),
        ],
    )
    .await?;
    for (from, to) in [
        ("2026-10-29", "2026-10-29"),
        ("2026-10-29", "2026-10-31"),
        ("2026-10-26", "2026-11-01"),
        ("2026-10-01", "2026-10-31"),
    ] {
        assert_eq!(minutes(&ctx, from, to).await?, 480, "{from} {to}");
    }
    Ok(())
}

async fn on_a_break_since_yesterday(db: &Db, now: &str) -> Result<[Ctx; 3]> {
    let handle = workspace(db, "acme").await?;
    let mut people = Vec::new();
    for (email, role) in [
        ("mia@example.com", Role::Manager),
        ("ada@example.com", Role::Operator),
        ("ben@example.com", Role::Operator),
    ] {
        let ctx = signed_in(db, &handle, "acme", email, role).await?;
        // 08:00 to 12:00 on Monday, where the workspace is.
        punch(&handle, ctx.actor(), "2026-10-05", "05:00", "in").await?;
        punch(&handle, ctx.actor(), "2026-10-05", "09:00", "break").await?;
        people.push(ctx);
    }
    db.set_clock(Clock::fixed(now).expect("an instant"));
    people.try_into().map_err(|_| unreachable!("three people"))
}

/// The morning after, the clock offers a clock-in beside "back"; either one
/// opens a new shift, and the kiosk checks the person in.
#[tokio::test]
async fn the_clock_offers_in_as_well_once_the_break_is_that_long() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-05T09:00:00Z").expect("an instant"));
    let [mia, ada, ben] = on_a_break_since_yesterday(&db, "2026-10-05T20:00:00Z").await?;
    // Eleven hours: still a break.
    let evening = clock::clock(&ada).await?;
    assert_eq!(evening.now, "on_break");
    assert!(!evening.may_clock_in && evening.may_come_back && evening.may_clock_out);
    let refused = clock::stamp(&ada, "in").await.expect_err("on a break");
    assert_eq!(refused.code, "attendance.clocked_in_already");

    db.set_clock(Clock::fixed("2026-10-06T05:00:00Z").expect("an instant"));
    let morning = clock::clock(&ada).await?;
    assert_eq!(morning.now, "out", "the shift ended where the break began");
    assert!(morning.may_clock_in && morning.may_come_back);
    assert!(!morning.may_break && !morning.may_clock_out);
    assert_eq!((morning.today_minutes, morning.week_minutes), (0, 240));

    // Who is where agrees: nobody is in, and a planned day is an absence.
    for person in ["ada@example.com", "ben@example.com"] {
        whereabouts::set_location(
            &mia,
            NewWorkLocation {
                person: person.into(),
                day: Some("2026-10-06".into()),
                location: "office".into(),
                note: None,
            },
        )
        .await?;
    }
    let presence = whereabouts::presence(&mia).await?;
    assert_eq!(
        (&presence["inNow"], &presence["absent"]),
        (&0.into(), &2.into())
    );

    assert_eq!(clock::stamp(&ada, "in").await?.now, "in");
    assert_eq!(clock::stamp(&mia, "back").await?.now, "in");
    kiosk::set_badge(
        &mia,
        NewBadge {
            person: "ben@example.com".into(),
            badge: Some("BEN-1".into()),
            pin: None,
            active: None,
        },
    )
    .await?;
    let stamped = kiosk::stamp(
        &mia,
        KioskStamp {
            badge: Some("BEN-1".into()),
            person: None,
            pin: None,
            location: None,
        },
    )
    .await?;
    assert_eq!(stamped["kind"], "in");

    // An hour later everybody has one hour today and five in the week, on
    // the clock and in the overtime both.
    db.set_clock(Clock::fixed("2026-10-06T06:00:00Z").expect("an instant"));
    count_every_minute(&mia).await?;
    for ctx in [&mia, &ada, &ben] {
        let now = clock::clock(ctx).await?;
        assert_eq!((now.today_minutes, now.week_minutes), (60, 300));
        assert_eq!(minutes(ctx, "2026-10-06", "2026-10-06").await?, 60);
        let week = overtime::of_person(ctx, ctx.actor(), "2026-10-05", "2026-10-11").await?;
        assert_eq!(week.hours, Decimal::from(5));
    }
    Ok(())
}
