//! The month a week's overtime is paid in (#425), through the payslip: the
//! line says it, somebody who joins or leaves in a divided week is paid it
//! once, the months together pay what the weeks have, and the first payroll
//! after the update pays no week again and leaves none out.

use chrono::{Duration, NaiveDate};
use rust_decimal::Decimal;
use xlarge_module_attendance::overtime as hours;
use xlarge_module_employees::contracts::{self, NewContract};
use xlarge_module_payroll::model::{LineRow, Run};
use xlarge_module_payroll::runs;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};

use crate::overtime::{employee, employee_since, setup, shift, the_year};
use crate::rules::{a_run, at_version, closed, d, line, refused_with, worked};

fn day(text: &str) -> NaiveDate {
    text.parse().expect("a day")
}

/// So many hours from eight o'clock on.
async fn a_day(handle: &Handle, person: &str, on: NaiveDate, hours: u32) -> Result<()> {
    let on = on.to_string();
    shift(
        handle,
        person,
        (&on, &format!("{on}T08:00:00Z")),
        (&on, &format!("{on}T{:02}:00:00Z", 8 + hours)),
    )
    .await
}

async fn eight_hours_from(handle: &Handle, person: &str, first: &str, days: i64) -> Result<()> {
    for offset in 0..days {
        a_day(handle, person, day(first) + Duration::days(offset), 8).await?;
    }
    Ok(())
}

/// The hours, their pay and the weekly minutes paid ahead of Sunday.
fn paid(run: &Run) -> (Decimal, Decimal, Option<i64>) {
    let line = line(run, "Ben");
    (
        line.overtime_hours,
        line.overtime_pay,
        line.overtime_week.as_ref().map(|w| w.paid_minutes),
    )
}

#[tokio::test]
async fn the_payslip_says_which_weeks_it_pays_and_the_books_close_on_it() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-11-02T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    eight_hours_from(&handle, &person, "2026-09-28", 6).await?;
    let september = closed(&owner, "2026-09").await?;
    assert!(!line(&september, "Ben").has_split_week);
    assert_eq!(paid(&september), (d("0"), d("0"), Some(0)));
    // Worked out twice, it is paid once.
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    let october = worked(&owner, &october).await?;
    assert_eq!(paid(&october), (d("3"), d("450.00"), Some(0)));
    assert!(line(&october, "Ben").has_split_week);
    assert_eq!(line(&october, "Ben").extra, d("450.00"));
    Ok(())
}

#[tokio::test]
async fn a_week_over_the_end_of_a_year_is_paid_in_january() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2027-02-02T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    the_year(&owner, "2027").await?;
    eight_hours_from(&handle, &person, "2026-12-28", 6).await?;
    // January first, with December still open, and again once it closed.
    let january = worked(&owner, &a_run(&owner, "2027-01").await?).await?;
    assert_eq!(paid(&january).0, d("3"));
    assert_eq!(paid(&closed(&owner, "2026-12").await?).0, d("0"));
    let january = worked(&owner, &january).await?;
    assert_eq!(paid(&january), (d("3"), d("450.00"), Some(0)));
    Ok(())
}

/// Hired on Tuesday 29 September, at work every day until the Sunday.
#[tokio::test]
async fn somebody_who_joins_in_a_divided_week_has_it_in_the_month_it_ends() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-11-02T09:00:00Z").await?;
    let (person, _) = employee_since(&owner, "2026-09-29", "2026-09-29").await?;
    eight_hours_from(&handle, &person, "2026-09-29", 6).await?;
    assert_eq!(paid(&closed(&owner, "2026-09").await?).0, d("0"));
    assert_eq!(paid(&closed(&owner, "2026-10").await?).0, d("3"));
    Ok(())
}

async fn contract(owner: &Ctx, employee: &str, from: &str, until: Option<&str>) -> Result<()> {
    contracts::add_contract(
        owner,
        NewContract {
            employee: employee.into(),
            starts_on: from.into(),
            ends_on: until.map(str::to_string),
            kind: "fixed".into(),
            wage_kurus: 3_000_000,
            calendar: None,
        },
    )
    .await?;
    Ok(())
}

/// A last contract that ends on Saturday 31 October, after six days of that
/// week: October pays the week, because November may not know the person any
/// more, and says so; November does not pay it again. A contract that another
/// follows is nobody leaving, and one that ends inside a month changes nothing.
#[tokio::test]
async fn somebody_who_leaves_in_a_divided_week_is_paid_it_in_their_last_month() -> Result<()> {
    for (contracts, october_hours, paid_minutes, november_hours) in [
        (&[("2026-01-01", Some("2026-10-31"))][..], "3", 180, "0"),
        (
            &[("2026-01-01", Some("2026-10-31")), ("2026-11-01", None)],
            "0",
            0,
            "3",
        ),
        (&[("2026-01-01", None)], "0", 0, "3"),
        (&[], "0", 0, "3"),
        (&[("2026-01-01", Some("2026-10-01"))], "0", 0, "3"),
    ] {
        let (_db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
        let (person, card) = employee(&owner).await?;
        for (from, end) in contracts {
            contract(&owner, &card, from, *end).await?;
        }
        eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
        // Only a closed line counts as paid.
        let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
        let november = worked(&owner, &a_run(&owner, "2026-11").await?).await?;
        assert_eq!(paid(&october).0, d(october_hours), "{contracts:?}");
        assert_eq!(line(&october, "Ben").has_split_week, paid_minutes > 0);
        assert_eq!(paid(&october).2, Some(paid_minutes), "{contracts:?}");
        assert_eq!(paid(&november).0, d("3"), "{contracts:?}");
        let october = runs::review(&owner, at_version(&october)).await?;
        runs::close(&owner, at_version(&october)).await?;
        let november = worked(&owner, &november).await?;
        assert_eq!(paid(&november).0, d(november_hours), "{contracts:?}");
    }
    Ok(())
}

/// Every month from June to January closed in its turn, on days nobody chose:
/// the payslips together have the hours the thirty-five weeks have.
#[tokio::test]
async fn the_payslips_together_pay_exactly_what_the_weeks_have() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2027-02-02T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    the_year(&owner, "2027").await?;
    let first = day("2026-06-01");
    let mut dice: u64 = 425;
    for offset in 0..245 {
        dice = dice
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let roll = (dice >> 33) % 16;
        if roll > 1 {
            let long = u32::try_from(roll / 4).expect("small");
            a_day(&handle, &person, first + Duration::days(offset), 7 + long).await?;
        }
    }
    let mut weeks = Decimal::ZERO;
    for n in 0..35 {
        let monday = first + Duration::days(7 * n);
        let sunday = monday + Duration::days(6);
        weeks += hours::of_person(&owner, &person, &monday.to_string(), &sunday.to_string())
            .await?
            .hours;
    }
    let mut months = (Decimal::ZERO, Decimal::ZERO);
    for month in [
        "2026-06", "2026-07", "2026-08", "2026-09", "2026-10", "2026-11", "2026-12", "2027-01",
    ] {
        let run = closed(&owner, month).await?;
        months = (months.0 + paid(&run).0, months.1 + paid(&run).1);
    }
    assert!(weeks > d("50"), "{weeks}");
    assert_eq!(months, (weeks, weeks * d("150")));
    Ok(())
}

/// The draft as the version before left it: its own part of the divided week
/// judged by itself, and no word of which weeks it paid.
async fn as_version_8_worked_it_out(handle: &Handle, line: &LineRow, hours: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('payroll_line', $id) SET overtime_week = NONE,
                 overtime_hours = <decimal> $hours, overtime_pay = <decimal> $hours * 150dec,
                 extra = <decimal> $hours * 150dec;",
        )
        .bind(("id", line.id.clone()))
        .bind(("hours", hours.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A workspace of version 8 opened by this one. `month` was closed by the old
/// rule, its own days of the week its end divides judged by themselves; the
/// month after is the first payroll after the update.
#[tokio::test]
async fn the_first_payroll_after_the_update_pays_no_week_again_and_leaves_none_out() -> Result<()> {
    for (what, month, after, worked_days, was_paid, now_paid) in [
        // Three days in September came to nothing: all of the week is owed.
        (
            "left out",
            "2026-09",
            "2026-10",
            ("2026-09-28", 6),
            "0",
            "3",
        ),
        // Six days in October were already three hours: nothing is owed.
        ("paid", "2026-10", "2026-11", ("2026-10-26", 6), "3", "0"),
        // And a Sunday's eight hours more: those are owed.
        (
            "paid in part",
            "2026-10",
            "2026-11",
            ("2026-10-26", 7),
            "3",
            "8",
        ),
        // The clock was put right after October closed on nothing.
        (
            "corrected since",
            "2026-10",
            "2026-11",
            ("2026-10-26", 6),
            "0",
            "3",
        ),
    ] {
        let (_db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
        let (person, _) = employee(&owner).await?;
        eight_hours_from(&handle, &person, worked_days.0, worked_days.1).await?;
        let run = worked(&owner, &a_run(&owner, month).await?).await?;
        as_version_8_worked_it_out(&handle, line(&run, "Ben"), was_paid).await?;
        let run = runs::review(&owner, at_version(&run)).await?;
        handle
            .conn()
            .query(
                "UPDATE type::record('payroll_run', $id) SET state = 'closed',
                     closed_on = '2026-11-30', version = version + 1;
                 REMOVE FIELD overtime_week ON payroll_line;
                 UPDATE _schema_version:payroll SET version = 8, fingerprint = NONE;",
            )
            .bind(("id", run.row.id.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        let before = kept(&handle).await?;

        assert!(xlarge_module_payroll::migrate(&handle).await?, "{what}");
        assert_eq!(kept(&handle).await?, before, "{what}: no row is rewritten");
        let was = runs::get(&owner, &run.row.id).await?;
        assert_eq!(paid(&was).0, d(was_paid), "{what}");
        assert_eq!(paid(&was).2, None, "{what}: it does not claim the new rule");

        let next = closed(&owner, after).await?;
        assert_eq!(paid(&next).0, d(now_paid), "{what}");
        assert!(paid(&next).2.is_some(), "{what}");
        assert_eq!(kept(&handle).await?[0], before[0], "{what}: closed stays");
    }
    Ok(())
}

/// Every payslip as it is stored, the oldest month first.
async fn kept(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    let mut found = handle
        .conn()
        .query("SELECT * OMIT id, run, employee FROM payroll_line ORDER BY paid_on")
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A month worked out and reviewed before the update does not close on the old
/// rule: the month after could not tell. It is worked out again.
#[tokio::test]
async fn a_month_worked_out_before_the_update_is_worked_out_again_before_it_closes() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    as_version_8_worked_it_out(&handle, line(&october, "Ben"), "3").await?;
    let october = runs::review(&owner, at_version(&october)).await?;
    refused_with(
        runs::close(&owner, at_version(&october)).await,
        "payroll.weeks_changed",
    );
    let october = runs::reopen(&owner, at_version(&october)).await?;
    let october = worked(&owner, &october).await?;
    let october = runs::review(&owner, at_version(&october)).await?;
    let october = runs::close(&owner, at_version(&october)).await?;
    assert_eq!(paid(&october), (d("0"), d("0"), Some(0)));
    assert_eq!(paid(&closed(&owner, "2026-11").await?).0, d("3"));
    Ok(())
}

/// A payroll manager who can only see this company.
async fn company(db: &Db, owner: &Ctx, id: &str) -> Result<Ctx> {
    let handle = owner.handle();
    identity::add_company(
        handle,
        None,
        owner.actor(),
        &owner.companies(),
        Some("the"),
        id,
        id,
    )
    .await?;
    let email = format!("{id}@acme.test");
    let manager = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: id.into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(handle, id, &manager.id).await?;
    let grant = identity::sign_in(handle, &email, "a long enough password").await?;
    let ctx = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(ctx.companies(), [id]);
    Ok(ctx)
}

#[tokio::test]
async fn a_december_close_invalidates_a_january_working() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2027-02-01T12:00:00Z").await?;
    across_new_year(&handle, &owner, &owner).await?;
    let (db, handle, owner) = setup("UTC", "2027-02-01T12:00:00Z").await?;
    across_new_year(&handle, &owner, &company(&db, &owner, "south").await?).await
}

async fn across_new_year(handle: &Handle, owner: &Ctx, jan: &Ctx) -> Result<()> {
    let (person, employee) = employee(owner).await?;
    the_year(owner, "2027").await?;
    hours::set_rule(
        handle,
        hours::SetRule {
            weekly_minutes: Some(1800),
            daily_minutes: None,
            multiplier: None,
        },
    )
    .await?;
    eight_hours_from(handle, &person, "2026-12-28", 4).await?;
    let january = worked(jan, &a_run(jan, "2027-01").await?).await?;
    assert_eq!(paid(&january).1, d("300"));
    contract(owner, &employee, "2026-01-01", Some("2026-12-31")).await?;
    let december = closed(owner, "2026-12").await?;
    assert_eq!(paid(&december), (d("2"), d("300"), Some(120)));
    let january = runs::review(jan, at_version(&january)).await?;
    let err = runs::close(jan, at_version(&january))
        .await
        .expect_err("the closed payslips changed");
    assert_eq!(err.code, "payroll.prior_changed");
    assert!(err.params.is_empty());
    let draft = runs::reopen(jan, at_version(&january)).await?;
    let january = worked(jan, &draft).await?;
    let january = runs::review(jan, at_version(&january)).await?;
    let january = runs::close(jan, at_version(&january)).await?;
    assert_eq!(paid(&december).1 + paid(&january).1, d("300"));
    assert_eq!(line(&january, "Ben").cumulative_before, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn november_closed_first_leaves_only_the_balance_for_october() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    let november = closed(&south, "2026-11").await?;
    assert_eq!(paid(&november).1, d("450"));
    refused_with(a_run(&south, "2026-10").await, "payroll.later_closed");
    contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
    let october = closed(&owner, "2026-10").await?;
    assert_eq!(paid(&october), (d("0"), d("0"), Some(0)));
    assert_eq!(line(&october, "Ben").cumulative_before, d("0"));
    Ok(())
}

#[tokio::test]
async fn companies_closing_together_cannot_both_pay_the_week() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
    let mut reviewed = Vec::new();
    for (ctx, month) in [(&owner, "2026-10"), (&south, "2026-11")] {
        let run = worked(ctx, &a_run(ctx, month).await?).await?;
        assert_eq!(paid(&run).1, d("450"));
        reviewed.push(runs::review(ctx, at_version(&run)).await?);
    }
    let (oct, nov) = tokio::join!(
        runs::close(&owner, at_version(&reviewed[0])),
        runs::close(&south, at_version(&reviewed[1])),
    );
    let (ctx, stale, err) = match (oct, nov) {
        (Ok(_), Err(err)) => (&south, &reviewed[1], err),
        (Err(err), Ok(_)) => (&owner, &reviewed[0], err),
        _ => panic!("exactly one close should succeed"),
    };
    assert_eq!(err.code, "payroll.prior_changed");
    let draft = runs::reopen(ctx, at_version(stale)).await?;
    let run = worked(ctx, &draft).await?;
    let run = runs::review(ctx, at_version(&run)).await?;
    assert_eq!(paid(&runs::close(ctx, at_version(&run)).await?).1, d("0"));
    Ok(())
}

#[tokio::test]
async fn all_october_payslips_count_in_either_order() -> Result<()> {
    for paid_first in [true, false] {
        let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
        let (person, card) = employee(&owner).await?;
        let south = company(&db, &owner, "south").await?;
        let north = company(&db, &owner, "north").await?;
        eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
        if !paid_first {
            assert_eq!(paid(&closed(&south, "2026-10").await?).2, Some(0));
        }
        contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
        let october = closed(&owner, "2026-10").await?;
        assert_eq!(paid(&october).2, Some(180));
        contract(&owner, &card, "2026-11-01", None).await?;
        let draft = worked(&owner, &a_run(&owner, "2026-11").await?).await?;
        assert_eq!(paid(&draft).1, d("0"));
        if paid_first {
            assert_eq!(paid(&closed(&south, "2026-10").await?).2, Some(0));
        }
        let other = worked(&south, &a_run(&south, "2026-11").await?).await?;
        let other = runs::review(&south, at_version(&other)).await?;
        let third = closed(&north, "2026-11").await?;
        // The same month's close changed neither the tax base nor the
        // amount due, but the set of closed payslips changed.
        let error = runs::close(&south, at_version(&other))
            .await
            .expect_err("the closed payslips changed");
        assert_eq!(error.code, "payroll.prior_changed");
        assert!(error.params.is_empty());
        assert_eq!((paid(&other).1, paid(&third).1), (d("0"), d("0")));
        assert!(
            !serde_json::to_string(&third)
                .expect("the run serializes")
                .contains(&october.row.id)
        );
    }
    Ok(())
}

#[tokio::test]
async fn two_companies_can_each_pay_part_of_the_same_week() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    let north = company(&db, &owner, "north").await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
    assert_eq!(paid(&closed(&owner, "2026-10").await?).2, Some(180));
    a_day(&handle, &person, day("2026-11-01"), 8).await?;
    assert_eq!(paid(&closed(&south, "2026-10").await?).2, Some(480));
    assert_eq!(paid(&closed(&north, "2026-11").await?).1, d("0"));
    Ok(())
}

#[tokio::test]
async fn a_tied_old_payslip_is_replayed_and_checked() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    eight_hours_from(&handle, &person, "2026-10-26", 7).await?;
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    as_version_8_worked_it_out(&handle, line(&october, "Ben"), "3").await?;
    runs::review(&owner, at_version(&october)).await?;
    handle
        .conn()
        .query("UPDATE payroll_run SET state='closed', worked_at=NONE, version+=1;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(paid(&closed(&south, "2026-10").await?).2, Some(0));
    let november = closed(&south, "2026-11").await?;
    assert_eq!(paid(&november).0, d("8"));
    assert_eq!(november.weeks_to_check.as_deref(), Some("Ben (2026-10-26)"));
    Ok(())
}

#[tokio::test]
async fn a_later_payslip_offsets_only_what_it_paid_for_that_sunday() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    eight_hours_from(&handle, &person, "2026-09-28", 6).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    assert_eq!(paid(&closed(&south, "2026-09").await?).0, d("0"));
    assert_eq!(paid(&closed(&south, "2026-11").await?).0, d("6"));
    a_day(&handle, &person, day("2026-11-01"), 8).await?;
    contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
    assert_eq!(
        paid(&closed(&owner, "2026-10").await?),
        (d("8"), d("1200"), Some(480))
    );
    Ok(())
}

#[tokio::test]
async fn the_week_as_worked_out_survives_later_corrections() -> Result<()> {
    use xlarge_module_attendance::{clock, model::Correcting};
    let mut amounts = vec![];
    for shorten in [false, true] {
        let (_db, handle, owner) = setup("UTC", "2026-12-01T12:00:00Z").await?;
        let (person, _) = employee(&owner).await?;
        eight_hours_from(&handle, &person, "2026-10-26", 5).await?;
        if shorten {
            a_day(&handle, &person, day("2026-10-31"), 8).await?;
        } else {
            a_day(&handle, &person, day("2026-10-05"), 11).await?;
        }
        let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
        as_version_8_worked_it_out(&handle, line(&october, "Ben"), "3").await?;
        let october = runs::review(&owner, at_version(&october)).await?;
        handle
            .conn()
            .query(
                "UPDATE payroll_run SET state='closed',
                 closed_on='2026-11-01',version+=1;
             REMOVE FIELD overtime_week ON payroll_line;
             UPDATE _schema_version:payroll
                 SET version=8,fingerprint=NONE;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        xlarge_module_payroll::migrate(&handle).await?;
        let fixes = if shorten {
            let mut rows = handle
                .conn()
                .query(
                    "SELECT VALUE record::id(id) FROM clock_line
                 WHERE kind='out' AND day='2026-10-31'",
                )
                .await
                .unwrap();
            a_day(&handle, &person, day("2026-11-01"), 8).await?;
            vec![(
                "out",
                "14:00",
                Some(rows.take::<Vec<String>>(0).unwrap().remove(0)),
            )]
        } else {
            vec![("in", "08:00", None), ("out", "16:00", None)]
        };
        for (kind, time, corrects) in fixes {
            clock::correct(
                &owner,
                Correcting {
                    person: person.clone(),
                    kind: kind.into(),
                    at: format!("2026-10-31T{time}"),
                    reason: "Correction".into(),
                    corrects,
                },
            )
            .await?;
        }
        assert_eq!(paid(&runs::get(&owner, &october.row.id).await?).1, d("450"));
        let november = closed(&owner, "2026-11").await?;
        assert!(november.weeks_to_check.is_none());
        amounts.push(paid(&november).1);
    }
    assert_eq!(amounts, [d("450"), d("900")]);
    Ok(())
}

#[tokio::test]
async fn a_skipped_month_does_not_lose_the_last_closed_week() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2027-01-10T12:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    let october = closed(&owner, "2026-10").await?;
    let december = closed(&owner, "2026-12").await?;
    refused_with(a_run(&owner, "2026-11").await, "payroll.later_closed");
    assert_eq!(paid(&october).1 + paid(&december).1, d("450"));
    Ok(())
}

#[tokio::test]
async fn a_new_contract_after_closing_earns_the_rest_of_the_week() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-12-10T12:00:00Z").await?;
    let (person, employee) = employee(&owner).await?;
    contract(&owner, &employee, "2026-01-01", Some("2026-10-31")).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    assert_eq!(paid(&closed(&owner, "2026-10").await?).0, d("3"));
    contract(&owner, &employee, "2026-11-01", None).await?;
    a_day(&handle, &person, day("2026-11-01"), 8).await?;
    assert_eq!(paid(&closed(&owner, "2026-11").await?).0, d("8"));
    Ok(())
}

#[tokio::test]
async fn a_closed_week_keeps_the_minutes_of_its_last_calculation() -> Result<()> {
    use xlarge_module_attendance::{clock, model::Correcting};
    // The last out is shortened by two hours before closing. Only a new
    // calculation sees that edit. The next payroll sees a later correction too.
    for (next, recalculate, final_out, return_to_work, paid_first, owed) in [
        ("2027-01", false, 16, false, 2, 0),
        ("2027-01", true, 16, false, 0, 2),
        ("2027-01", false, 12, false, 2, 0),
        ("2027-01", false, 14, true, 2, 6),
        ("2027-02", true, 16, true, 0, 10),
        ("2027-03", false, 16, true, 2, 8),
    ] {
        let (_db, handle, owner) = setup("UTC", "2027-04-02T12:00:00Z").await?;
        let (person, employee) = employee(&owner).await?;
        the_year(&owner, "2027").await?;
        hours::set_rule(
            &handle,
            hours::SetRule {
                weekly_minutes: Some(1800),
                daily_minutes: None,
                multiplier: None,
            },
        )
        .await?;
        contract(&owner, &employee, "2026-01-01", Some("2026-12-31")).await?;
        eight_hours_from(&handle, &person, "2026-12-28", 4).await?;
        let mut draft = worked(&owner, &a_run(&owner, "2026-12").await?).await?;
        let mut rows = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM clock_line WHERE kind='out' AND day='2026-12-31'",
            )
            .await
            .unwrap();
        let out = rows.take::<Vec<String>>(0).unwrap().remove(0);
        let change = |id: String, hour| Correcting {
            person: person.clone(),
            kind: "out".into(),
            at: format!("2026-12-31T{hour}:00"),
            reason: "Corrected finish".into(),
            corrects: Some(id),
        };
        clock::correct(&owner, change(out.clone(), 14)).await?;
        if recalculate {
            draft = worked(&owner, &draft).await?;
        }
        let reviewed = runs::review(&owner, at_version(&draft)).await?;
        let december = runs::close(&owner, at_version(&reviewed)).await?;
        assert_eq!(paid(&december).2, Some(paid_first * 60));
        let mut rows = handle.conn().query(
            "SELECT VALUE record::id(id) FROM clock_line WHERE corrects=type::record('clock_line',$id)"
        ).bind(("id",out)).await.unwrap();
        let replacement = rows.take::<Vec<String>>(0).unwrap().remove(0);
        clock::correct(&owner, change(replacement, final_out)).await?;
        if return_to_work {
            contract(&owner, &employee, "2027-01-01", None).await?;
            a_day(&handle, &person, day("2027-01-01"), 8).await?;
        }
        // Neither daily overtime nor other weeks of a skipped month are due.
        if next != "2027-01" {
            eight_hours_from(&handle, &person, "2027-01-04", 6).await?;
            a_day(&handle, &person, day("2027-01-11"), 10).await?;
        }
        let later = closed(&owner, next).await?;
        assert_eq!(
            paid(&later).0,
            Decimal::from(owed),
            "{next}, {recalculate}, {final_out}"
        );
        assert_eq!(line(&later, "Ben").has_split_week, owed > 0);
        assert_eq!(
            paid(&runs::get(&owner, &december.row.id).await?),
            paid(&december)
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_unverifiable_week_is_named_before_closing() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-12-01T09:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 7).await?;
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    as_version_8_worked_it_out(&handle, line(&october, "Ben"), "3").await?;
    runs::review(&owner, at_version(&october)).await?;
    handle
        .conn()
        .query("UPDATE payroll_run SET state='closed', worked_at=NONE, version+=1;")
        .await
        .unwrap()
        .check()
        .unwrap();
    let november = worked(&owner, &a_run(&owner, "2026-11").await?).await?;
    let reviewed = runs::review(&owner, at_version(&november)).await?;
    assert_eq!(reviewed.weeks_to_check.as_deref(), Some("Ben (2026-10-26)"));
    assert_eq!(paid(&reviewed).0, d("8"));
    Ok(())
}

/// A leaver's last month can meet two of them, one on each side.
#[tokio::test]
async fn every_unverifiable_week_is_named() -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-12-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    let south = company(&db, &owner, "south").await?;
    eight_hours_from(&handle, &person, "2026-09-28", 6).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    for (at, month) in [(&owner, "2026-09"), (&south, "2026-11")] {
        let run = worked(at, &a_run(at, month).await?).await?;
        as_version_8_worked_it_out(&handle, line(&run, "Ben"), "3").await?;
        runs::review(at, at_version(&run)).await?;
        handle
            .conn()
            .query(
                "UPDATE payroll_run SET state='closed', worked_at=NONE, version+=1
                     WHERE state = 'reviewed';",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
    }
    contract(&owner, &card, "2026-01-01", Some("2026-10-31")).await?;
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    assert_eq!(paid(&october).0, d("0"));
    assert_eq!(
        october.weeks_to_check.as_deref(),
        Some("Ben (2026-09-28, 2026-10-26)")
    );
    Ok(())
}

#[tokio::test]
async fn month_order_includes_open_and_skipped_months_before_new_year() -> Result<()> {
    let (_db, _handle, owner) = setup("UTC", "2027-03-01T09:00:00Z").await?;
    employee(&owner).await?;
    the_year(&owner, "2027").await?;
    let january = worked(&owner, &a_run(&owner, "2027-01").await?).await?;
    let november = a_run(&owner, "2026-11").await?;
    refused_with(
        runs::review(&owner, at_version(&january)).await,
        "payroll.earlier_open",
    );
    runs::cancel(&owner, at_version(&november)).await?;
    let reviewed = runs::review(&owner, at_version(&january)).await?;
    let december = a_run(&owner, "2026-12").await?;
    refused_with(
        runs::close(&owner, at_version(&reviewed)).await,
        "payroll.earlier_open",
    );
    runs::cancel(&owner, at_version(&december)).await?;
    runs::close(&owner, at_version(&reviewed)).await?;
    refused_with(a_run(&owner, "2026-12").await, "payroll.later_closed");
    Ok(())
}

#[tokio::test]
async fn an_old_correction_counts_from_its_write_time() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-12-01T12:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    a_day(&handle, &person, day("2026-10-05"), 11).await?;
    eight_hours_from(&handle, &person, "2026-10-26", 7).await?;
    // The first correction was on file when October was calculated,
    // the second only when it was closed. Neither has a written_at field.
    handle
        .conn()
        .query(
            "LET $out = (SELECT VALUE id FROM clock_line WHERE day='2026-10-31' AND kind='out')[0];
         LET $early = type::record('clock_line', rand::ulid(d'2026-11-01T10:00:00Z'));
         CREATE $early SET person=$out.person, by=$out.person, kind='out', day='2026-10-31',
             at=d'2026-10-31T14:00:00Z', reason='Shorten', corrects=$out;
         CREATE type::record('clock_line', rand::ulid(d'2026-11-03T10:00:00Z'))
             SET person=$out.person, by=$out.person, kind='out', day='2026-10-31',
             at=d'2026-10-31T16:00:00Z', reason='Restore', corrects=$early;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    let october = worked(&owner, &a_run(&owner, "2026-10").await?).await?;
    as_version_8_worked_it_out(&handle, line(&october, "Ben"), "4").await?;
    runs::review(&owner, at_version(&october)).await?;
    handle
        .conn()
        .query(
            "UPDATE payroll_run SET state='closed', worked_at=d'2026-11-02T12:00:00Z',
             closed_on='2026-11-04', version+=1;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    let november = closed(&owner, "2026-11").await?;
    assert_eq!(november.weeks_to_check, None);
    assert_eq!(paid(&november).0, d("10"));
    Ok(())
}

#[tokio::test]
async fn the_last_week_can_predate_both_tax_years() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2028-03-01T12:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    the_year(&owner, "2028").await?;
    eight_hours_from(&handle, &person, "2026-10-26", 6).await?;
    let october = closed(&owner, "2026-10").await?;
    assert_eq!(paid(&october).0, d("0"));
    let january = closed(&owner, "2028-01").await?;
    assert_eq!(paid(&january).0, d("3"));
    assert_eq!(line(&january, "Ben").cumulative_before, Decimal::ZERO);
    let february = closed(&owner, "2028-02").await?;
    assert_eq!(paid(&february).0, d("0"));
    Ok(())
}

#[tokio::test]
async fn ordinary_overtime_has_no_split_week_note() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-12-01T12:00:00Z").await?;
    let (person, _) = employee(&owner).await?;
    eight_hours_from(&handle, &person, "2026-10-05", 6).await?;
    a_day(&handle, &person, day("2026-10-31"), 11).await?;
    let october = closed(&owner, "2026-10").await?;
    let slip = runs::payslip(&owner, &line(&october, "Ben").id).await?;
    assert_eq!(slip.overtime_hours, d("6"));
    assert!(!slip.has_split_week);
    Ok(())
}

#[tokio::test]
async fn an_older_draft_cannot_close_after_the_following_year() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2027-03-01T12:00:00Z").await?;
    employee(&owner).await?;
    the_year(&owner, "2027").await?;
    let december = worked(&owner, &a_run(&owner, "2026-12").await?).await?;
    let december = runs::review(&owner, at_version(&december)).await?;
    // Before runs were ordered across years, January could close first.
    let january = worked(&owner, &a_run(&owner, "2027-01").await?).await?;
    handle
        .conn()
        .query(
            "UPDATE type::record('payroll_run',$id) SET state='reviewed', version+=1;
         UPDATE type::record('payroll_run',$id) SET state='closed', version+=1;",
        )
        .bind(("id", january.row.id))
        .await
        .unwrap()
        .check()
        .unwrap();
    refused_with(
        runs::close(&owner, at_version(&december)).await,
        "payroll.later_closed",
    );
    Ok(())
}
