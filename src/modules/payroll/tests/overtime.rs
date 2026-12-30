//! Overtime reaches the payslip as an extra (spec 178, gap list C, task 41):
//! attendance's hours beyond the week, at the person's hourly cost and the
//! rule's multiplier, added to the month's extra once.

use rust_decimal::Decimal;
use xlarge_module_employees::model::{Linking, NewEmployee};
use xlarge_module_payroll::model::{Accepting, At, NewCard, NewParameter, NewRun};
use xlarge_module_payroll::{cards, rates, runs};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

pub(crate) async fn setup(timezone: &str, now: &str) -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(now).expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some(timezone.into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in [
        "payroll",
        "employees",
        "attendance",
        "accounting",
        "partners",
    ] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_attendance::migrate(&handle).await?;
    xlarge_module_attendance::seed(&handle).await?;
    xlarge_module_payroll::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((db, handle, ctx))
}

pub(crate) async fn the_year(ctx: &Ctx, year: &str) -> Result<()> {
    for (key, value) in [
        ("min_wage_monthly", "20000"),
        ("sgk_employee_rate", "0.14"),
        ("unemployment_employee_rate", "0.01"),
        ("sgk_employer_rate", "0.20"),
        ("unemployment_employer_rate", "0.02"),
        ("treasury_discount_rate", "0.02"),
        ("base_ceiling_multiple", "5"),
        ("tax_bracket_1_upto", "100000"),
        ("tax_bracket_1_rate", "0.10"),
        ("tax_bracket_2_upto", "200000"),
        ("tax_bracket_2_rate", "0.20"),
        ("tax_bracket_3_upto", "500000"),
        ("tax_bracket_3_rate", "0.30"),
        ("tax_bracket_4_upto", "1000000"),
        ("tax_bracket_4_rate", "0.35"),
        ("tax_bracket_5_rate", "0.40"),
        ("stamp_tax_rate", "0.01"),
    ] {
        rates::create(
            ctx,
            NewParameter {
                key: key.into(),
                value: d(value),
                first_day: format!("{year}-01-01"),
                last_day: Some(format!("{year}-12-31")),
                kind: None,
                source: None,
                note: None,
            },
        )
        .await?;
    }
    rates::accept(
        ctx,
        Accepting {
            from: format!("{year}-01-01"),
            until: format!("{year}-12-31"),
        },
    )
    .await?;
    Ok(())
}

pub(crate) async fn shift(
    handle: &Handle,
    person: &str,
    start: (&str, &str),
    end: (&str, &str),
) -> Result<()> {
    for (kind, (day, at)) in [("in", start), ("out", end)] {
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
    }
    Ok(())
}

pub(crate) async fn employee(owner: &Ctx) -> Result<(String, String)> {
    employee_since(owner, "2020-01-01", "2026-01-01").await
}

/// Ben, hired on one day and paid by a card from another.
pub(crate) async fn employee_since(
    owner: &Ctx,
    hired: &str,
    paid_from: &str,
) -> Result<(String, String)> {
    let handle = owner.handle();
    let user = identity::create_user(
        handle,
        NewUser {
            email: "ben@acme.test".into(),
            name: "Ben".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let card = xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: "Ben".into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: Some(hired.into()),
        },
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        handle,
        Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(user.id.clone())),
        },
    )
    .await?;
    xlarge_module_employees::actions::set_hour_cost(
        handle,
        xlarge_module_employees::model::SetHourCost {
            employee: card.id.clone(),
            kurus: 10_000,
            valid_from: "2026-01-01".into(),
        },
    )
    .await?;
    the_year(owner, "2026").await?;
    cards::create(
        owner,
        NewCard {
            employee: card.id.clone(),
            from_on: paid_from.into(),
            gross: d("30000"),
            meal_daily: None,
            travel_daily: None,
            disability: None,
            note: None,
        },
    )
    .await?;
    Ok((user.id, card.id))
}

pub(crate) async fn payslip(
    owner: &Ctx,
    employee: &str,
    month: &str,
) -> Result<xlarge_module_payroll::model::LineRow> {
    let run = runs::create(
        owner,
        NewRun {
            month: month.into(),
        },
    )
    .await?;
    let worked = runs::work_out(
        owner,
        At {
            id: run.row.id.clone(),
            version: run.row.version,
        },
    )
    .await?;
    let line = worked
        .lines
        .into_iter()
        .find(|line| line.employee == employee)
        .expect("the payslip");
    Ok(line)
}

#[tokio::test]
async fn the_week_s_overtime_is_the_month_s_extra_at_the_hourly_cost() -> Result<()> {
    october_overtime(false).await
}

#[tokio::test]
async fn recorded_overtime_still_counts_with_attendance_off() -> Result<()> {
    october_overtime(true).await
}

async fn october_overtime(off: bool) -> Result<()> {
    let (db, handle, owner) = setup("UTC", "2026-10-14T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    // Six eight-hour days: three hours over forty-five, one and a half times
    // a hundred lira an hour is four hundred and fifty.
    for day in [
        "2026-10-05",
        "2026-10-06",
        "2026-10-07",
        "2026-10-08",
        "2026-10-09",
        "2026-10-10",
    ] {
        shift(
            &handle,
            &person,
            (day, &format!("{day}T08:00:00Z")),
            (day, &format!("{day}T16:00:00Z")),
        )
        .await?;
    }
    let owner = if off {
        xlarge_platform::entitlement::revoke(&db, "acme", "attendance").await?;
        let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
        Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?
    } else {
        owner
    };
    let line = payslip(&owner, &card, "2026-10").await?;
    assert_eq!(line.overtime_hours, d("3"));
    assert_eq!(line.overtime_pay, d("450.00"));
    assert_eq!(line.extra, d("450.00"));
    assert!(line.total_pay > d("30000"));
    Ok(())
}

#[tokio::test]
async fn a_shift_at_month_end_is_paid_once_in_the_month_it_started() -> Result<()> {
    let (_db, handle, owner) = setup("Europe/Istanbul", "2026-11-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    // Istanbul 16:00 on Saturday through 02:00 on Sunday.
    shift(
        &handle,
        &person,
        ("2026-10-31", "2026-10-31T13:00:00Z"),
        ("2026-11-01", "2026-10-31T23:00:00Z"),
    )
    .await?;
    let october = payslip(&owner, &card, "2026-10").await?;
    let november = payslip(&owner, &card, "2026-11").await?;
    assert_eq!(
        (october.overtime_hours, october.overtime_pay),
        (d("2"), d("300.00"))
    );
    assert_eq!(
        (november.overtime_hours, november.overtime_pay),
        (d("0"), d("0"))
    );
    Ok(())
}

#[tokio::test]
async fn correction_on_the_clock_pays_only_the_extra_quarter_hour_in_october() -> Result<()> {
    let (_db, handle, owner) = setup("Europe/Istanbul", "2026-11-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    shift(
        &handle,
        &person,
        ("2026-10-30", "2026-10-30T06:00:00Z"),
        ("2026-10-30", "2026-10-30T14:00:00Z"),
    )
    .await?;
    xlarge_module_attendance::clock::correct(
        &owner,
        xlarge_module_attendance::model::Correcting {
            person,
            kind: "in".into(),
            at: "2026-10-30T08:45".into(),
            reason: "Badge reader was down".into(),
            corrects: None,
        },
    )
    .await?;
    let october = payslip(&owner, &card, "2026-10").await?;
    assert_eq!(
        (october.overtime_hours, october.overtime_pay),
        (d("0.25"), d("37.50"))
    );
    Ok(())
}

/// In 08:00, break 12:00, the next day back (or, put right, in) 08:00 and out
/// 17:00: the second day's one hour past eight is paid, and not the five an
/// open break once made of the first. The same where the second day has
/// twenty-five hours, or twenty-three.
#[tokio::test]
async fn a_break_left_open_pays_no_overtime_nobody_worked() -> Result<()> {
    for (zone, month, first, second, start) in [
        ("UTC", "2026-10", "2026-10-14", "2026-10-15", "back"),
        ("UTC", "2026-10", "2026-10-14", "2026-10-15", "in"),
        (
            "Europe/Berlin",
            "2026-10",
            "2026-10-24",
            "2026-10-25",
            "back",
        ),
        (
            "Europe/Berlin",
            "2026-03",
            "2026-03-28",
            "2026-03-29",
            "back",
        ),
    ] {
        let (_db, _handle, owner) = setup(zone, "2026-11-02T09:00:00Z").await?;
        let (person, card) = employee(&owner).await?;
        for (day, time, kind) in [
            (first, "08:00", "in"),
            (first, "12:00", "break"),
            (second, "08:00", start),
            (second, "17:00", "out"),
        ] {
            xlarge_module_attendance::clock::correct(
                &owner,
                xlarge_module_attendance::model::Correcting {
                    person: person.clone(),
                    kind: kind.into(),
                    at: format!("{day}T{time}"),
                    reason: "As it was".into(),
                    corrects: None,
                },
            )
            .await?;
        }
        let line = payslip(&owner, &card, month).await?;
        assert_eq!(
            (line.overtime_hours, line.overtime_pay),
            (d("1"), d("150.00")),
            "{zone} {second} {start}"
        );
    }
    Ok(())
}

/// Forty-eight hours from Monday 28 September to Saturday 3 October: October
/// pays the three beyond forty-five and September none.
#[tokio::test]
async fn a_week_the_month_s_end_divides_is_paid_in_the_month_it_ends() -> Result<()> {
    let (_db, handle, owner) = setup("UTC", "2026-11-02T09:00:00Z").await?;
    let (person, card) = employee(&owner).await?;
    for day in [
        "2026-09-28",
        "2026-09-29",
        "2026-09-30",
        "2026-10-01",
        "2026-10-02",
        "2026-10-03",
    ] {
        shift(
            &handle,
            &person,
            (day, &format!("{day}T08:00:00Z")),
            (day, &format!("{day}T16:00:00Z")),
        )
        .await?;
    }
    let september = payslip(&owner, &card, "2026-09").await?;
    let october = payslip(&owner, &card, "2026-10").await?;
    assert_eq!(
        (september.overtime_hours, september.overtime_pay),
        (d("0"), d("0"))
    );
    assert_eq!(
        (october.overtime_hours, october.overtime_pay),
        (d("3"), d("450.00"))
    );
    Ok(())
}
