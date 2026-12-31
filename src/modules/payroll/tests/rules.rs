//! Every rule this module promises (spec 130), with a test that tries to break
//! it: a month's run for three people to the cent on a test's own rates (not
//! the law's); the cumulative base crossing a bracket in the fourth month; a
//! run refused while its rates are not accepted or not there; a month cut by
//! a rate changing inside it; closed, the journal told once with its four
//! lines and the run never changed nor run again; a person's own payslip and
//! nobody else's; and the year's file of Turkey's rates, which works the
//! minimum wage out to the figures its sources print.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt as SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use xlarge_module_employees::model::{Linking, NewEmployee};
use xlarge_module_payroll::model::{
    Accepting, At, LineChange, Loading, NewCard, NewParameter, NewRun, Run, SettingsChange,
};
use xlarge_module_payroll::{cards, rates, runs};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(crate) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["payroll", "employees", "accounting", "partners"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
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
    xlarge_module_payroll::migrate(&handle).await?;
    Ok(handle)
}

async fn person(handle: &Handle, email: &str, role: Role) -> Result<()> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(())
}

async fn at(db: &Db, handle: &Handle, key: &str, instant: &str, email: &str) -> Result<Ctx> {
    let then = db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(&then, &Store::in_memory(), key, &grant.token).await
}

pub(crate) fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

pub(crate) struct World {
    db: Db,
    pub(crate) handle: Handle,
    pub(crate) owner: Ctx,
    pub(crate) ayse: String,
    pub(crate) ben: String,
    can: String,
}

async fn an_employee(handle: &Handle, name: &str) -> Result<String> {
    Ok(xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: Some("2020-01-01".into()),
        },
    )
    .await?
    .id)
}

pub(crate) async fn world() -> Result<World> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    person(&handle, "owner@acme.test", Role::Owner).await?;
    person(&handle, "manager@acme.test", Role::Manager).await?;
    person(&handle, "ben@acme.test", Role::Staff).await?;
    person(&handle, "can@acme.test", Role::Staff).await?;
    let owner = at(
        &db,
        &handle,
        "acme",
        "2026-10-14T09:00:00Z",
        "owner@acme.test",
    )
    .await?;
    let ayse = an_employee(&handle, "Ayse").await?;
    let ben = an_employee(&handle, "Ben").await?;
    let can = an_employee(&handle, "Can").await?;
    Ok(World {
        db,
        handle,
        owner,
        ayse,
        ben,
        can,
    })
}

impl World {
    pub(crate) async fn as_(&self, email: &str) -> Result<Ctx> {
        at(
            &self.db,
            &self.handle,
            "acme",
            "2026-10-14T09:00:00Z",
            email,
        )
        .await
    }
}

/// A rate of a test's own, round and not the law's.
pub(crate) async fn a_rate(
    ctx: &Ctx,
    key: &str,
    value: &str,
    first: &str,
    last: Option<&str>,
) -> Result<String> {
    let made = rates::create(
        ctx,
        NewParameter {
            key: key.into(),
            value: d(value),
            first_day: first.into(),
            last_day: last.map(str::to_string),
            kind: None,
            source: None,
            note: None,
        },
    )
    .await?;
    Ok(made.row.id)
}

/// The test's year of rates, every one from the first of January.
pub(crate) async fn the_year(ctx: &Ctx, skip: &[&str]) -> Result<()> {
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
        if !skip.contains(&key) {
            a_rate(ctx, key, value, "2026-01-01", Some("2026-12-31")).await?;
        }
    }
    Ok(())
}

pub(crate) async fn accept_the_year(ctx: &Ctx) -> Result<()> {
    rates::accept(
        ctx,
        Accepting {
            from: "2026-01-01".into(),
            until: "2026-12-31".into(),
        },
    )
    .await?;
    Ok(())
}

pub(crate) async fn a_card(ctx: &Ctx, employee: &str, from: &str, gross: &str) -> Result<()> {
    cards::create(
        ctx,
        NewCard {
            employee: employee.into(),
            from_on: from.into(),
            gross: d(gross),
            meal_daily: None,
            travel_daily: None,
            disability: None,
            note: None,
        },
    )
    .await?;
    Ok(())
}

pub(crate) async fn a_run(ctx: &Ctx, month: &str) -> Result<Run> {
    runs::create(
        ctx,
        NewRun {
            month: month.into(),
        },
    )
    .await
}

pub(crate) async fn worked(ctx: &Ctx, run: &Run) -> Result<Run> {
    runs::work_out(
        ctx,
        At {
            id: run.row.id.clone(),
            version: run.row.version,
        },
    )
    .await
}

pub(crate) fn at_version(run: &Run) -> At {
    At {
        id: run.row.id.clone(),
        version: run.row.version,
    }
}

/// A month worked out, reviewed and closed.
pub(crate) async fn closed(ctx: &Ctx, month: &str) -> Result<Run> {
    let run = a_run(ctx, month).await?;
    let run = worked(ctx, &run).await?;
    let run = runs::review(ctx, at_version(&run)).await?;
    runs::close(ctx, at_version(&run)).await
}

pub(crate) fn line<'a>(run: &'a Run, name: &str) -> &'a xlarge_module_payroll::model::LineRow {
    run.lines
        .iter()
        .find(|line| line.employee_name == name)
        .unwrap_or_else(|| panic!("a line for {name}"))
}

#[tokio::test]
async fn a_month_for_three_people_works_out_every_line_to_the_cent() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    a_card(&world.owner, &world.ben, "2025-06-01", "20000").await?;
    a_card(&world.owner, &world.can, "2025-06-01", "50000").await?;
    let run = a_run(&world.owner, "2026-01").await?;
    let run = worked(&world.owner, &run).await?;
    assert_eq!(run.people, 3);

    let ayse = line(&run, "Ayse");
    assert_eq!((ayse.days, ayse.gross), (30, d("30000")));
    assert_eq!(ayse.employee_sgk, d("4200"));
    assert_eq!(ayse.employee_unemployment, d("300"));
    assert_eq!(ayse.tax_base, d("25500"));
    assert_eq!(ayse.income_tax_worked, d("2550"));
    assert_eq!(ayse.min_wage_tax_exemption, d("1700"));
    assert_eq!(ayse.income_tax, d("850"));
    assert_eq!(ayse.stamp_tax, d("100"));
    assert_eq!(ayse.net, d("24550"));
    assert_eq!(ayse.employer_cost, d("36600"));

    // The minimum wage pays neither tax.
    let ben = line(&run, "Ben");
    assert_eq!(
        (ben.income_tax, ben.stamp_tax, ben.net),
        (d("0"), d("0"), d("17000"))
    );
    assert_eq!(ben.employer_cost, d("24400"));

    let can = line(&run, "Can");
    assert_eq!(can.income_tax, d("2550"));
    assert_eq!(can.stamp_tax, d("300"));
    assert_eq!(can.net, d("39650"));
    assert_eq!(can.employer_cost, d("61000"));

    // Every line: the net and every deduction make the pay.
    for one in &run.lines {
        assert_eq!(
            one.net + one.employee_sgk + one.employee_unemployment + one.income_tax + one.stamp_tax,
            one.total_pay
        );
    }
    assert_eq!(
        (run.total_pay, run.net, run.employer_cost),
        (d("100000"), d("81200"), d("122000"))
    );
    assert_eq!(run.social_security, d("37000"));
    Ok(())
}

#[tokio::test]
async fn the_fourth_month_s_tax_crosses_a_bracket_on_the_cumulative_base() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    for month in ["2026-01", "2026-02", "2026-03"] {
        let run = closed(&world.owner, month).await?;
        assert_eq!(line(&run, "Ayse").income_tax, d("850"), "{month}");
    }
    let april = worked(&world.owner, &a_run(&world.owner, "2026-04").await?).await?;
    let ayse = line(&april, "Ayse");
    assert_eq!(ayse.cumulative_before, d("76500"));
    // 23500 at 10% and 2000 at 20%; the minimum wage's own still under it.
    assert_eq!(ayse.income_tax_worked, d("2750"));
    assert_eq!(ayse.min_wage_tax_exemption, d("1700"));
    assert_eq!(ayse.income_tax, d("1050"));
    Ok(())
}

#[tokio::test]
async fn a_month_whose_rates_are_not_accepted_or_not_there_does_not_work_out() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &["stamp_tax_rate"]).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let run = a_run(&world.owner, "2026-01").await?;
    refused_with(worked(&world.owner, &run).await, "payroll.not_accepted");
    // Only the owner accepts.
    let manager = world.as_("manager@acme.test").await?;
    refused_with(
        rates::accept(
            &manager,
            Accepting {
                from: "2026-01-01".into(),
                until: "2026-12-31".into(),
            },
        )
        .await,
        "payroll.owner_accepts",
    );
    accept_the_year(&world.owner).await?;
    refused_with(worked(&world.owner, &run).await, "payroll.rates_missing");
    a_rate(&world.owner, "stamp_tax_rate", "0.01", "2026-01-01", None).await?;
    // A row typed after the acceptance waits for its own.
    refused_with(worked(&world.owner, &run).await, "payroll.not_accepted");
    accept_the_year(&world.owner).await?;
    assert_eq!(worked(&world.owner, &run).await?.people, 1);
    // Two rows of one rate never overlap; an accepted row stays.
    refused_with(
        a_rate(&world.owner, "stamp_tax_rate", "0.02", "2026-06-01", None).await,
        "payroll.overlaps",
    );
    let tried = world
        .handle
        .guarded("UPDATE payroll_parameter SET note = 'changed' WHERE key = 'stamp_tax_rate';")
        .run()
        .await;
    assert!(tried.is_err(), "an accepted row stays as it was");
    Ok(())
}

#[tokio::test]
async fn a_rate_changing_inside_a_month_counts_each_day_by_its_own_row() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &["sgk_employee_rate"]).await?;
    a_rate(
        &world.owner,
        "sgk_employee_rate",
        "0.14",
        "2026-01-01",
        Some("2026-04-15"),
    )
    .await?;
    a_rate(
        &world.owner,
        "sgk_employee_rate",
        "0.15",
        "2026-04-16",
        None,
    )
    .await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let april = worked(&world.owner, &a_run(&world.owner, "2026-04").await?).await?;
    let ayse = line(&april, "Ayse");
    // Fifteen days at 14% and fifteen at 15% of a 30000 base.
    assert_eq!(ayse.sgk_base, d("30000"));
    assert_eq!(ayse.employee_sgk, d("4350"));
    let march = worked(&world.owner, &a_run(&world.owner, "2026-03").await?).await?;
    assert_eq!(line(&march, "Ayse").employee_sgk, d("4200"));
    Ok(())
}

#[tokio::test]
async fn a_card_begun_inside_the_month_pays_its_own_days() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2026-01-16", "30000").await?;
    let january = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    let ayse = line(&january, "Ayse");
    assert_eq!((ayse.days, ayse.gross), (16, d("16000")));
    // A card later than the month is not in it.
    a_card(&world.owner, &world.ben, "2026-02-01", "20000").await?;
    assert_eq!(january.people, 1);
    Ok(())
}

/// A second card begun inside the month is a raise, not
/// a hire. The days before it are paid at the earlier card's wage, and the
/// month keeps its thirty days of social security.
#[tokio::test]
async fn a_raise_begun_inside_the_month_splits_it_and_keeps_its_thirty_days() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    closed(&world.owner, "2026-01").await?;
    closed(&world.owner, "2026-02").await?;
    let march_before = closed(&world.owner, "2026-03").await?;
    a_card(&world.owner, &world.ayse, "2026-04-16", "40000").await?;
    let april = worked(&world.owner, &a_run(&world.owner, "2026-04").await?).await?;
    let ayse = line(&april, "Ayse");
    // Fifteen days at 30000 a month and fifteen at 40000.
    assert_eq!((ayse.days, ayse.gross), (30, d("35000")));
    assert_eq!(ayse.employee_sgk, d("4900"));
    assert_eq!(ayse.employee_unemployment, d("350"));
    assert_eq!(ayse.tax_base, d("29750"));
    assert_eq!(ayse.cumulative_before, d("76500"));
    // 23500 at 10% and 6250 at 20%: the base crosses the first bracket.
    assert_eq!(ayse.income_tax_worked, d("3600"));
    assert_eq!(ayse.min_wage_tax_exemption, d("1700"));
    assert_eq!(ayse.income_tax, d("1900"));
    assert_eq!(ayse.stamp_tax, d("150"));
    assert_eq!(ayse.net, d("27700"));
    // The closed month before the raise is what it was.
    let march_after = runs::get(&world.owner, &march_before.row.id).await?;
    let (was, is) = (line(&march_before, "Ayse"), line(&march_after, "Ayse"));
    assert_eq!((is.days, is.gross, is.net), (was.days, was.gross, was.net));
    assert_eq!((is.days, is.gross), (30, d("30000")));
    Ok(())
}

async fn the_journal(world: &World, document: &str) -> Result<Vec<(String, Decimal, Decimal)>> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.owner, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.owner).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE document = $document AND (ledger ?? 'VUK') = 'VUK'")
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert!(ids.len() <= 1, "one entry, once: {ids:?}");
    let Some(id) = ids.first() else {
        return Ok(Vec::new());
    };
    let entry = xlarge_module_accounting::ledger::entry(&world.handle, id).await?;
    Ok(entry
        .lines
        .into_iter()
        .map(|line| (line.account, line.debit, line.credit))
        .collect())
}

#[tokio::test]
async fn closed_the_books_hold_its_four_lines_once_and_the_run_stays() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    a_card(&world.owner, &world.ben, "2025-06-01", "20000").await?;
    a_card(&world.owner, &world.can, "2025-06-01", "50000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    // Not closed before it is reviewed.
    refused_with(
        runs::close(&world.owner, at_version(&run)).await,
        "payroll.not_now",
    );
    let reviewed = runs::review(&world.owner, at_version(&run)).await?;
    // Frozen once reviewed.
    refused_with(worked(&world.owner, &reviewed).await, "payroll.not_draft");
    // Two closes at once: one goes through.
    let mut tries = Vec::new();
    for _ in 0..4 {
        let ctx = world.as_("owner@acme.test").await?;
        let at = at_version(&reviewed);
        tries.push(tokio::spawn(async move { runs::close(&ctx, at).await }));
    }
    let mut through = 0;
    for tried in tries {
        match tried.await.expect("a task") {
            Ok(_) => through += 1,
            Err(err) => assert!(
                matches!(err.code.as_str(), "payroll.stale" | "payroll.not_now"),
                "{err:?}"
            ),
        }
    }
    assert_eq!(through, 1);

    let document = format!("payroll_run:{}", run.row.id);
    let mut lines = the_journal(&world, &document).await?;
    lines.sort();
    assert_eq!(
        lines,
        vec![
            ("335".to_string(), d("0"), d("81200")),
            ("360".to_string(), d("0"), d("3800")),
            ("361".to_string(), d("0"), d("37000")),
            ("770".to_string(), d("122000"), d("0")),
        ]
    );
    // Told again, it is kept once.
    assert_eq!(the_journal(&world, &document).await?.len(), 4);

    // A closed run is not changed, cancelled or run again.
    let now = runs::get(&world.owner, &run.row.id).await?;
    assert_eq!(now.row.state, "closed");
    refused_with(
        runs::cancel(&world.owner, at_version(&now)).await,
        "payroll.not_now",
    );
    refused_with(a_run(&world.owner, "2026-01").await, "payroll.month_run");
    let tried = world
        .handle
        .guarded("UPDATE payroll_line SET employee_name = 'Changed';")
        .run()
        .await;
    assert!(tried.is_err(), "a closed run's lines stay");
    // Its rates stay too.
    let used = rates::list(&world.owner, Default::default()).await?;
    let stamp = used
        .iter()
        .find(|one| one.row.key == "stamp_tax_rate")
        .expect("a rate");
    refused_with(
        rates::delete(&world.owner, &stamp.row.id).await,
        "payroll.rate_used",
    );
    Ok(())
}

/// A company session reads a run and never writes one: closed there, a run
/// would be closed for good with nothing told to the books. It stays as the
/// actions left it, and closing it through them posts its four lines once.
#[tokio::test]
async fn a_company_session_reads_a_run_and_never_writes_one() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    let reviewed = runs::review(&world.owner, at_version(&run)).await?;

    let session = world.owner.handle().company_read();
    // The session is the person's own, not the editor connection, and the run
    // is one it may read.
    let mut seen = session
        .conn()
        .query("RETURN $auth.id != NONE; SELECT VALUE state FROM type::record('payroll_run', $id);")
        .bind(("id", run.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let signed_in: Option<bool> = seen.take(0).map_err(AppError::from)?;
    assert_eq!(signed_in, Some(true), "a person's company session");
    let state: Option<String> = seen.take(1).map_err(AppError::from)?;
    assert_eq!(state.as_deref(), Some("reviewed"));

    // Whether a refused write answers an error or no row is the database's to
    // say; what is stored is what this test is about.
    for write in [
        "UPDATE type::record('payroll_run', $id) SET state = 'closed',
             closed_on = '2026-01-31', version = version + 1",
        "CREATE payroll_run:typed SET month = '2026-02',
             company = type::record('company', 'the'),
             created_by = type::record('app_user', $me)",
        "DELETE type::record('payroll_run', $id)",
    ] {
        session
            .conn()
            .query(write)
            .bind(("id", run.row.id.clone()))
            .bind(("me", world.owner.actor().to_string()))
            .await
            .ok();
    }
    let kept = runs::list(&world.owner).await?;
    assert_eq!(kept.len(), 1, "no run made or deleted: {kept:?}");
    assert_eq!(kept[0].row.id, run.row.id);
    assert_eq!(kept[0].row.state, "reviewed");
    assert_eq!(kept[0].row.version, reviewed.row.version);

    let closed = runs::close(&world.owner, at_version(&reviewed)).await?;
    assert_eq!(closed.row.state, "closed");
    let document = format!("payroll_run:{}", run.row.id);
    assert_eq!(the_journal(&world, &document).await?.len(), 4);
    // Told again, it is kept once.
    assert_eq!(the_journal(&world, &document).await?.len(), 4);
    Ok(())
}

#[tokio::test]
async fn a_cancelled_run_gives_its_month_back_and_counts_for_nothing() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let january = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    runs::cancel(&world.owner, at_version(&january)).await?;
    // The month again, and February does not count the cancelled January.
    closed(&world.owner, "2026-01").await?;
    let february = worked(&world.owner, &a_run(&world.owner, "2026-02").await?).await?;
    assert_eq!(line(&february, "Ayse").cumulative_before, d("25500"));
    // A month with nobody in it is not reviewed, so it never closes.
    let empty = a_run(&world.owner, "2025-12").await?;
    refused_with(
        runs::review(&world.owner, at_version(&empty)).await,
        "payroll.nothing_worked",
    );
    Ok(())
}

/// A later month is neither reviewed nor closed while an earlier month of the
/// same company and year is still open: the earlier month would never enter
/// the cumulative base. A month with nothing before it in its year
/// still works. A month worked out before an earlier month closed does not
/// close on the base it was worked out against: it is worked out again first.
#[tokio::test]
async fn a_later_month_waits_for_the_earlier_months_of_its_year() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;

    // May is the first run of the year: no earlier run blocks it, though it is
    // not January.
    let may = worked(&world.owner, &a_run(&world.owner, "2026-05").await?).await?;
    assert_eq!(line(&may, "Ayse").cumulative_before, d("0"));
    let may = runs::review(&world.owner, at_version(&may)).await?;

    // April is opened after May. April has nothing before it, so it is
    // reviewed; May is not closed while April is open, and the refusal names
    // April.
    let april = worked(&world.owner, &a_run(&world.owner, "2026-04").await?).await?;
    let april = runs::review(&world.owner, at_version(&april)).await?;
    let refused = runs::close(&world.owner, at_version(&may))
        .await
        .expect_err("May cannot close while April is open");
    assert_eq!(refused.code, "payroll.earlier_open", "{refused:?}");
    assert_eq!(
        refused.params.get("month").map(String::as_str),
        Some("2026-04")
    );
    let april = runs::close(&world.owner, at_version(&april)).await?;

    // May was worked out while April was open, on a year base without April.
    // It does not close on that base; back to a draft and worked out again,
    // it carries April's.
    refused_with(
        runs::close(&world.owner, at_version(&may)).await,
        "payroll.prior_changed",
    );
    let may = runs::reopen(&world.owner, at_version(&may)).await?;
    let may = worked(&world.owner, &may).await?;
    let may = runs::review(&world.owner, at_version(&may)).await?;
    let may = runs::close(&world.owner, at_version(&may)).await?;
    assert_eq!(line(&april, "Ayse").tax_base, d("25500"));
    assert_eq!(line(&may, "Ayse").cumulative_before, d("25500"));

    // A later draft is not reviewed while an earlier draft is open; the
    // refusal names it. A cancelled earlier month is not open.
    let july = worked(&world.owner, &a_run(&world.owner, "2026-07").await?).await?;
    let august = worked(&world.owner, &a_run(&world.owner, "2026-08").await?).await?;
    let refused = runs::review(&world.owner, at_version(&august))
        .await
        .expect_err("August cannot be reviewed while July is open");
    assert_eq!(refused.code, "payroll.earlier_open", "{refused:?}");
    assert_eq!(
        refused.params.get("month").map(String::as_str),
        Some("2026-07")
    );
    runs::cancel(&world.owner, at_version(&july)).await?;
    let august = runs::review(&world.owner, at_version(&august)).await?;
    assert_eq!(august.row.state, "reviewed");
    Ok(())
}

/// Once a later month of a company's year is closed, an earlier month of that
/// year is not run: it would close after the later month, which never carried
/// its base. The refusal names the closed month. A month
/// of another year, and a later month, still run.
#[tokio::test]
async fn an_earlier_month_is_not_run_after_a_later_one_closed() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    closed(&world.owner, "2026-05").await?;

    let refused = a_run(&world.owner, "2026-04")
        .await
        .expect_err("April cannot be run after May closed");
    assert_eq!(refused.code, "payroll.later_closed", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("month"));
    assert_eq!(
        refused.params.get("month").map(String::as_str),
        Some("2026-05")
    );
    a_run(&world.owner, "2025-12").await?;
    a_run(&world.owner, "2026-06").await?;
    Ok(())
}

/// The month order holds when two writes land together: the checks run in
/// the transaction that moves the run, and every create, review and close of
/// a company's year meets on one row, so the second sees what the first did.
/// April and May closed at once: April closes and May,
/// worked out without April, does not. July closed while June is created:
/// one of the two, never both.
#[tokio::test]
async fn months_closed_or_run_at_once_keep_their_order() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let may = worked(&world.owner, &a_run(&world.owner, "2026-05").await?).await?;
    let may = runs::review(&world.owner, at_version(&may)).await?;
    let april = worked(&world.owner, &a_run(&world.owner, "2026-04").await?).await?;
    let april = runs::review(&world.owner, at_version(&april)).await?;

    let (closed_april, closed_may) = tokio::join!(
        runs::close(&world.owner, at_version(&april)),
        runs::close(&world.owner, at_version(&may)),
    );
    closed_april?;
    match closed_may {
        Err(err) => assert!(
            matches!(
                err.code.as_str(),
                "payroll.earlier_open" | "payroll.prior_changed"
            ),
            "{err:?}"
        ),
        Ok(may) => panic!("May closed on a base without April: {may:?}"),
    }
    let may = runs::get(&world.owner, &may.row.id).await?;
    let may = runs::reopen(&world.owner, at_version(&may)).await?;
    let may = worked(&world.owner, &may).await?;
    let may = runs::review(&world.owner, at_version(&may)).await?;
    runs::close(&world.owner, at_version(&may)).await?;

    let july = worked(&world.owner, &a_run(&world.owner, "2026-07").await?).await?;
    let july = runs::review(&world.owner, at_version(&july)).await?;
    let (closed_july, june) = tokio::join!(
        runs::close(&world.owner, at_version(&july)),
        a_run(&world.owner, "2026-06"),
    );
    match (closed_july, june) {
        (Ok(_), Err(err)) => assert_eq!(err.code, "payroll.later_closed", "{err:?}"),
        (Err(err), Ok(_)) => assert_eq!(err.code, "payroll.earlier_open", "{err:?}"),
        (july, june) => panic!("one of the two, never both: {july:?} {june:?}"),
    }
    Ok(())
}

#[tokio::test]
async fn a_person_sees_their_own_payslip_and_nobody_else_s() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    a_card(&world.owner, &world.ben, "2025-06-01", "20000").await?;
    let ben = world.as_("ben@acme.test").await?;
    let card = xlarge_module_employees::actions::get(&world.handle, &world.ben).await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        Linking {
            id: world.ben.clone(),
            version: card.version,
            user: Some(Some(ben.actor().to_string())),
        },
    )
    .await?;
    let draft = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    // A draft's is nobody's yet.
    assert!(runs::mine(&ben).await?.is_empty());
    refused_with(
        runs::payslip(&ben, &line(&draft, "Ben").id).await,
        "payroll.no_such_payslip",
    );
    let run = runs::review(&world.owner, at_version(&draft)).await?;
    let run = runs::close(&world.owner, at_version(&run)).await?;
    let mine = runs::mine(&ben).await?;
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].net, d("17000"));
    assert_eq!(
        runs::payslip(&ben, &line(&run, "Ben").id)
            .await?
            .employee_name,
        "Ben"
    );
    refused_with(
        runs::payslip(&ben, &line(&run, "Ayse").id).await,
        "payroll.no_such_payslip",
    );
    // Somebody who is nobody's card sees none.
    let can = world.as_("can@acme.test").await?;
    assert!(runs::mine(&can).await?.is_empty());
    refused_with(
        runs::payslip(&can, &line(&run, "Ben").id).await,
        "payroll.no_such_payslip",
    );
    Ok(())
}

#[tokio::test]
async fn turkey_s_file_works_the_minimum_wage_out_to_its_sources_figures() -> Result<()> {
    let world = world().await?;
    let loaded = rates::load(
        &world.owner,
        Loading {
            file: "tr-2026".into(),
        },
    )
    .await?;
    assert_eq!((loaded.written, loaded.left.len()), (27, 0));
    // Loaded twice, every row is left: one of its rate is there.
    let again = rates::load(
        &world.owner,
        Loading {
            file: "tr-2026".into(),
        },
    )
    .await?;
    assert_eq!((again.written, again.left.len()), (0, 27));
    let listed = rates::list(&world.owner, Default::default()).await?;
    assert!(
        listed
            .iter()
            .all(|one| !one.accepted && one.row.source.is_some())
    );
    assert_eq!(listed.iter().filter(|one| one.row.secondary).count(), 2);
    a_card(&world.owner, &world.ben, "2025-06-01", "33030").await?;
    let run = a_run(&world.owner, "2026-01").await?;
    refused_with(worked(&world.owner, &run).await, "payroll.not_accepted");
    accept_the_year(&world.owner).await?;
    let january = worked(&world.owner, &run).await?;
    let ben = line(&january, "Ben");
    // The Ministry's table: 4624.20 and 330.30 withheld, no tax, 28075.50 net,
    // 40874.63 to the employer without the treasury's discount.
    assert_eq!(
        (ben.employee_sgk, ben.employee_unemployment),
        (d("4624.20"), d("330.30"))
    );
    assert_eq!((ben.income_tax, ben.stamp_tax), (d("0"), d("0")));
    assert_eq!(ben.min_wage_tax_exemption, d("4211.33"));
    assert_eq!(ben.net, d("28075.50"));
    assert_eq!(ben.employer_cost, d("40874.63"));
    // With the discount the owner says the workspace takes: 40214.03.
    rates::set_settings(
        &world.owner,
        SettingsChange {
            treasury_discount: Some(true),
            manufacturing: None,
            version: 0,
        },
    )
    .await?;
    let again = worked(&world.owner, &january).await?;
    assert_eq!(line(&again, "Ben").employer_cost, d("40214.03"));
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_payroll_is_another_s_never() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    let other = workspace(&world.db, "other").await?;
    person(&other, "owner@other.test", Role::Owner).await?;
    let theirs = at(
        &world.db,
        &other,
        "other",
        "2026-10-14T09:00:00Z",
        "owner@other.test",
    )
    .await?;
    assert!(runs::list(&theirs).await?.is_empty());
    refused_with(runs::get(&theirs, &run.row.id).await, "payroll.no_such_run");
    refused_with(
        runs::payslip(&theirs, &line(&run, "Ayse").id).await,
        "payroll.no_such_payslip",
    );
    assert!(rates::list(&theirs, Default::default()).await?.is_empty());
    Ok(())
}

/// A run written in company B posts into B's books while the runner is working
/// in company A (spec 189). The run keeps the company it was opened in.
#[tokio::test]
async fn a_run_of_company_b_posts_into_bs_books_while_working_in_a() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;

    let grant =
        identity::sign_in(&world.handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let run = a_run(&south, "2026-01").await?;
    assert_eq!(run.row.company, "south");
    let run = worked(&south, &run).await?;
    let run = runs::review(&south, at_version(&run)).await?;

    identity::set_current_company(&world.handle, &session, &user, "the").await?;
    let back = Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?;
    assert_eq!(back.current_company().as_deref(), Some("the"));
    let closed = runs::close(&back, at_version(&run)).await?;
    assert_eq!(closed.row.company, "south");

    let document = format!("payroll_run:{}", run.row.id);
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mine = payloads
        .iter()
        .find(|payload| payload["document"].as_str() == Some(document.as_str()))
        .expect("the run's entry");
    assert_eq!(mine["company"].as_str(), Some("south"));
    for payload in &payloads {
        xlarge_module_accounting::intake::keep(&back, payload).await?;
    }
    xlarge_module_accounting::posting::run(&back).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
                 FROM journal_entry WHERE document = $document AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document))
        .await
        .map_err(AppError::from)?;
    let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(companies, vec!["south".to_string()]);
    Ok(())
}

/// One run of a month per company (spec 189). A lock written when its id was
/// the month stays `company:the` and still blocks that company's month.
/// Another company runs the same month. Cancelling one frees only that one.
#[tokio::test]
async fn each_company_runs_a_month_once_and_an_old_lock_stays_with_the() -> Result<()> {
    let world = world().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE INDEX IF EXISTS payroll_month_once ON payroll_month;
             REMOVE FIELD IF EXISTS company ON payroll_month;
             REMOVE FIELD IF EXISTS month ON payroll_month;
             CREATE payroll_run:kept SET month = '2026-04',
                 created_by = type::record('app_user', $me);
             CREATE type::record('payroll_month', '2026-04') SET run = payroll_run:kept;
             UPDATE _schema_version:payroll SET fingerprint = NONE;",
        )
        .bind(("me", world.owner.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_payroll::migrate(&world.handle).await?;

    let mut kept = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(company) AS company, month
             FROM type::record('payroll_month', '2026-04')",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = kept.take(0).map_err(AppError::from)?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["id"].as_str(), Some("2026-04"));
    assert_eq!(rows[0]["company"].as_str(), Some("the"));
    assert_eq!(rows[0]["month"].as_str(), Some("2026-04"));
    refused_with(a_run(&world.owner, "2026-04").await, "payroll.month_run");

    let grant =
        identity::sign_in(&world.handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?;
    let april = a_run(&south, "2026-04").await?;
    assert_eq!(april.row.company, "south");
    refused_with(a_run(&south, "2026-04").await, "payroll.month_run");
    runs::cancel(&south, at_version(&april)).await?;
    let again = a_run(&south, "2026-04").await?;
    assert_eq!(again.row.company, "south");
    refused_with(a_run(&world.owner, "2026-04").await, "payroll.month_run");
    Ok(())
}

/// The old read kept 20,000 cards and dropped the rest without saying so.
const OLD_CARD_CAP: i64 = 20_000;

fn days_from(start: NaiveDate, count: i64) -> Vec<String> {
    (0..count)
        .map(|i| {
            start
                .checked_add_signed(chrono::Duration::days(i))
                .expect("a day")
                .format("%Y-%m-%d")
                .to_string()
        })
        .collect()
}

/// More cards than the old cap. Ordered newest first, those 20,000 are Can's
/// history and Ayse; Ben's only card is the oldest and would be left out, and
/// the run would pay two people. Every person is paid, on the card in force.
#[tokio::test]
async fn every_person_is_paid_past_the_old_cap_of_cards() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    let history = days_from(
        NaiveDate::from_ymd_opt(1970, 1, 2).expect("a day"),
        OLD_CARD_CAP,
    );
    assert!(
        history
            .last()
            .is_some_and(|day| day.as_str() < "2025-06-01"),
        "the filler cards stay older than the cards in force"
    );
    world
        .handle
        .conn()
        .query(
            "FOR $day IN $days {
                 CREATE payroll_card SET
                     employee = type::record('employees', $employee),
                     from_on = $day, gross = 1111dec,
                     created_by = type::record('app_user', $by);
             };",
        )
        .bind(("days", history))
        .bind(("employee", world.can.clone()))
        .bind(("by", world.owner.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    a_card(&world.owner, &world.ben, "1969-06-01", "20000").await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    a_card(&world.owner, &world.can, "2026-01-01", "30000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    assert_eq!(run.people, 3, "every person with a card is paid");
    assert_eq!(line(&run, "Ben").gross, d("20000"));
    assert_eq!(line(&run, "Ayse").gross, d("30000"));
    // Can's newest card, not one of the 1,111 ones the cap would have kept.
    assert_eq!(line(&run, "Can").gross, d("30000"));
    assert_eq!(
        (run.total_pay, run.net, run.employer_cost),
        (d("80000"), d("66100"), d("97600"))
    );
    Ok(())
}

/// Counts `Datastore::execute` spans on this thread. One client query is one
/// span, including a guarded write sent as a single statement.
struct QuerySpans(Arc<AtomicUsize>);

impl<S> Layer<S> for QuerySpans
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
        let meta = attrs.metadata();
        if meta.name() == "execute" && meta.target() == "surrealdb::core::kvs::ds" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }
}

async fn queries_during<T>(work: impl std::future::Future<Output = T>) -> (T, usize) {
    let count = Arc::new(AtomicUsize::new(0));
    let subscriber = tracing_subscriber::registry().with(QuerySpans(Arc::clone(&count)));
    let _listening = xlarge_platform::test_support::log::listen(subscriber);
    let value = work.await;
    (value, count.load(Ordering::Relaxed))
}

/// A workspace whose attendance names 1 January 2026 a holiday, opened after
/// the grant so the run can see that calendar.
async fn holiday_workspace(key: &str) -> Result<Ctx> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in [
        "payroll",
        "employees",
        "accounting",
        "partners",
        "attendance",
    ] {
        xlarge_platform::entitlement::grant(&db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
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
    xlarge_module_attendance::leave::set_settings(
        &handle,
        xlarge_module_attendance::model::SettingsChange {
            working_days: None,
            holidays: Some("2026-01-01".into()),
        },
    )
    .await?;
    xlarge_module_payroll::migrate(&handle).await?;
    person(&handle, &format!("owner@{key}.test"), Role::Owner).await?;
    at(
        &db,
        &handle,
        key,
        "2026-10-14T09:00:00Z",
        &format!("owner@{key}.test"),
    )
    .await
}

async fn meal_card(ctx: &Ctx, employee: &str, gross: &str) -> Result<()> {
    cards::create(
        ctx,
        NewCard {
            employee: employee.into(),
            from_on: "2025-06-01".into(),
            gross: d(gross),
            meal_daily: Some(d("100")),
            travel_daily: None,
            disability: None,
            note: None,
        },
    )
    .await?;
    Ok(())
}

/// Two people and six, same cards. Each run used to ask for the card, the
/// working days and the cumulative base once a person. The lines stay the
/// ones that path produced, and the query count does not grow with the roster.
#[tokio::test(flavor = "current_thread")]
async fn a_run_reads_each_fact_once_however_many_people() -> Result<()> {
    async fn february(people: usize) -> Result<(Run, Run, usize)> {
        let owner = holiday_workspace(&format!("meal{people}")).await?;
        the_year(&owner, &[]).await?;
        accept_the_year(&owner).await?;
        for index in 0..people {
            let name = format!("N{index:02}");
            let id = an_employee(owner.handle(), &name).await?;
            // Include the clock read for the week crossing into February.
            let user = identity::create_user(
                owner.handle(),
                NewUser {
                    email: format!("{name}@acme.test"),
                    name,
                    role: Role::Staff,
                    password: None,
                },
            )
            .await?;
            xlarge_module_employees::actions::link_user(
                owner.handle(),
                Linking {
                    id: id.clone(),
                    version: xlarge_module_employees::actions::get(owner.handle(), &id)
                        .await?
                        .version,
                    user: Some(Some(user.id.clone())),
                },
            )
            .await?;
            crate::overtime::shift(
                owner.handle(),
                &user.id,
                ("2026-01-31", "2026-01-31T08:00:00Z"),
                ("2026-01-31", "2026-01-31T16:00:00Z"),
            )
            .await?;
            let gross = if index % 2 == 0 { "30000" } else { "50000" };
            meal_card(&owner, &id, gross).await?;
        }
        let january = closed(&owner, "2026-01").await?;
        let draft = a_run(&owner, "2026-02").await?;
        let (february, queries) = queries_during(worked(&owner, &draft)).await;
        Ok((january, february?, queries))
    }

    let (january_two, two, queries_two) = february(2).await?;
    let (january_six, six, queries_six) = february(6).await?;

    assert_eq!(two.people, 2);
    assert_eq!(six.people, 6);
    // 1 January 2026 is a Thursday and a holiday: 21 working days, not 22.
    assert_eq!(
        line(&january_two, "N00").tax_base,
        line(&january_six, "N00").tax_base
    );
    assert_eq!(line(&january_two, "N00").meal_days, 21);
    // February 2026 has twenty weekdays and no holiday in this calendar.
    assert_eq!(line(&two, "N00").meal_days, 20);
    assert_eq!(line(&six, "N00").meal_days, 20);
    let january = line(&january_two, "N00");
    assert_eq!(
        (
            january.meal_cash,
            january.net,
            january.employer_cost,
            january.tax_base
        ),
        (d("2100"), d("26135.50"), d("39162"), d("27285"))
    );
    let even = line(&two, "N00");
    assert_eq!(
        (
            even.meal_cash,
            even.total_pay,
            even.tax_base,
            even.cumulative_before,
            even.income_tax,
            even.net,
            even.employer_cost,
        ),
        (
            d("2000"),
            d("32000"),
            d("27200"),
            d("27285"),
            d("1020"),
            d("26060"),
            d("39040"),
        )
    );
    let odd = line(&two, "N01");
    assert_eq!(
        (
            odd.meal_cash,
            odd.cumulative_before,
            odd.net,
            odd.employer_cost,
        ),
        (d("2000"), d("44285"), d("41160"), d("63440"))
    );
    assert_eq!(
        (two.total_pay, two.net, two.employer_cost),
        (d("84000"), d("67220"), d("102480"))
    );
    // The closed month's own base is what February carries forward, per person.
    assert_eq!(
        line(&two, "N00").cumulative_before,
        line(&january_two, "N00").tax_base
    );
    assert_eq!(
        line(&two, "N01").cumulative_before,
        line(&january_two, "N01").tax_base
    );
    assert_ne!(
        line(&two, "N00").cumulative_before,
        line(&two, "N01").cumulative_before
    );
    for name in ["N00", "N01"] {
        let small = line(&two, name);
        let large = line(&six, name);
        assert_eq!(
            (
                small.gross,
                small.meal_cash,
                small.total_pay,
                small.tax_base,
                small.cumulative_before,
                small.income_tax,
                small.net,
                small.employer_cost,
            ),
            (
                large.gross,
                large.meal_cash,
                large.total_pay,
                large.tax_base,
                large.cumulative_before,
                large.income_tax,
                large.net,
                large.employer_cost,
            )
        );
    }
    assert_eq!(six.total_pay, two.total_pay * Decimal::from(3));
    assert_eq!(six.net, two.net * Decimal::from(3));
    assert_eq!(six.employer_cost, two.employer_cost * Decimal::from(3));
    assert!(queries_two > 0, "the subscriber saw no query");
    assert_eq!(
        queries_two,
        queries_six,
        "queries grew with the roster ({queries_two} for two people, {queries_six} for six); \
         N00 net {} cumulative {} meal_cash {}",
        line(&two, "N00").net,
        line(&two, "N00").cumulative_before,
        line(&two, "N00").meal_cash
    );
    Ok(())
}

/// The pay card shows the contract that covers its own first day. The month
/// pays the contract that covers the month's last day. Whole minor units, read as
/// lira. With no contract, the gross stored on the card is what is paid.
#[tokio::test]
async fn a_pay_card_reads_the_contract_in_force_not_the_figure_typed_on_it() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2026-01-01", "1").await?;
    let january = xlarge_module_employees::contracts::add_contract(
        &world.owner,
        xlarge_module_employees::contracts::NewContract {
            employee: world.ayse.clone(),
            starts_on: "2026-01-01".into(),
            ends_on: None,
            kind: "open".into(),
            wage_kurus: 3_000_000,
            calendar: None,
        },
    )
    .await?;
    let shown = cards::list(&world.handle, Some(&world.ayse)).await?;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].gross, d("30000"));
    let january_run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    assert_eq!(line(&january_run, "Ayse").gross, d("30000"));

    xlarge_module_employees::contracts::end_contract(
        &world.handle,
        xlarge_module_employees::contracts::EndContract {
            id: january.id,
            version: january.version,
            ends_on: "2026-01-31".into(),
        },
    )
    .await?;
    xlarge_module_employees::contracts::add_contract(
        &world.owner,
        xlarge_module_employees::contracts::NewContract {
            employee: world.ayse.clone(),
            starts_on: "2026-02-01".into(),
            ends_on: None,
            kind: "open".into(),
            wage_kurus: 5_000_000,
            calendar: None,
        },
    )
    .await?;
    // The card's first day is still January, so it still shows January's wage.
    let still = cards::get(&world.handle, &shown[0].id).await?;
    assert_eq!(still.gross, d("30000"));
    let february = worked(&world.owner, &a_run(&world.owner, "2026-02").await?).await?;
    assert_eq!(line(&february, "Ayse").gross, d("50000"));
    Ok(())
}

/// A treasury discount larger than the employer share is not a rate that
/// can be stored. The other way round is the same refusal.
#[tokio::test]
async fn a_discount_larger_than_the_employer_share_is_refused() -> Result<()> {
    let world = world().await?;
    a_rate(
        &world.owner,
        "sgk_employer_rate",
        "0.20",
        "2026-01-01",
        Some("2026-06-30"),
    )
    .await?;
    refused_with(
        a_rate(
            &world.owner,
            "treasury_discount_rate",
            "0.25",
            "2026-01-01",
            Some("2026-06-30"),
        )
        .await,
        "payroll.bad_value",
    );
    a_rate(
        &world.owner,
        "treasury_discount_rate",
        "0.20",
        "2026-01-01",
        Some("2026-06-30"),
    )
    .await?;
    a_rate(
        &world.owner,
        "treasury_discount_manufacturing_rate",
        "0.30",
        "2026-07-01",
        Some("2026-12-31"),
    )
    .await?;
    refused_with(
        a_rate(
            &world.owner,
            "sgk_employer_rate",
            "0.25",
            "2026-07-01",
            Some("2026-12-31"),
        )
        .await,
        "payroll.bad_value",
    );
    a_rate(
        &world.owner,
        "sgk_employer_rate",
        "0.30",
        "2026-07-01",
        Some("2026-12-31"),
    )
    .await?;
    Ok(())
}

/// A typed extra is stored with the working that uses it. A working that
/// fails leaves the line as it was.
#[tokio::test]
async fn a_failed_working_does_not_keep_the_extra() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    let slip = line(&run, "Ayse");
    let stamp = rates::list(&world.owner, Default::default())
        .await?
        .into_iter()
        .find(|one| one.row.key == "stamp_tax_rate")
        .expect("the stamp tax");
    rates::delete(&world.owner, &stamp.row.id).await?;
    refused_with(
        runs::change_line(
            &world.owner,
            LineChange {
                id: slip.id.clone(),
                extra: Some(Some(d("100"))),
                meal_days: Some(4),
            },
        )
        .await,
        "payroll.rates_missing",
    );
    let still = runs::get(&world.owner, &run.row.id).await?;
    assert_eq!(line(&still, "Ayse").extra, d("0"));
    assert_eq!(line(&still, "Ayse").meal_days, slip.meal_days);

    a_rate(
        &world.owner,
        "stamp_tax_rate",
        "0.01",
        "2026-01-01",
        Some("2026-12-31"),
    )
    .await?;
    accept_the_year(&world.owner).await?;
    let changed = runs::change_line(
        &world.owner,
        LineChange {
            id: slip.id.clone(),
            extra: Some(Some(d("50"))),
            meal_days: Some(4),
        },
    )
    .await?;
    assert_eq!(changed.extra, d("50"));
    assert_eq!(changed.meal_days, 4);
    assert_eq!(changed.gross, d("30050.00"));
    Ok(())
}

/// A payroll manager who is not in the run's company neither reads the
/// payslip nor stores an extra. The company wall is asked before the line.
#[tokio::test]
async fn a_line_outside_the_caller_s_companies_is_left_alone() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "30000").await?;
    let run = worked(&world.owner, &a_run(&world.owner, "2026-01").await?).await?;
    let slip = line(&run, "Ayse");
    assert_eq!(slip.extra, d("0"));

    let grant =
        identity::sign_in(&world.handle, "owner@acme.test", "a long enough password").await?;
    let home = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let manager = identity::get_user(&world.handle, "manager@acme.test").await?;
    identity::add_company_member(&world.handle, "south", &manager.id).await?;
    let south = world.as_("manager@acme.test").await?;

    refused_with(
        runs::change_line(
            &south,
            LineChange {
                id: slip.id.clone(),
                extra: Some(Some(d("100"))),
                meal_days: Some(3),
            },
        )
        .await,
        "payroll.no_such_run",
    );
    let still = runs::get(&world.owner, &run.row.id).await?;
    assert_eq!(line(&still, "Ayse").extra, d("0"));
    assert_eq!(line(&still, "Ayse").meal_days, slip.meal_days);
    refused_with(
        runs::payslip(&south, &slip.id).await,
        "payroll.no_such_payslip",
    );
    Ok(())
}

#[tokio::test]
async fn year_end_keeps_departures_through_the_last_month() -> Result<()> {
    let world = world().await?;
    let owner = &world.owner;
    the_year(owner, &[]).await?;
    accept_the_year(owner).await?;
    for id in [&world.ayse, &world.ben, &world.can] {
        meal_card(owner, id, "30000").await?;
    }
    let dana = an_employee(&world.handle, "Dana").await?;
    let old = an_employee(&world.handle, "Erin").await?;
    meal_card(owner, &old, "30000").await?;
    let draft = worked(owner, &a_run(owner, "2026-12").await?).await?;
    for (id, day) in [
        (&world.ayse, "2026-12-01"),
        (&world.ben, "2027-01-03"),
        (&world.can, "2026-11-30"),
        (&old, "2026-10-31"),
        (&dana, "2026-12-07"),
    ] {
        xlarge_module_employees::actions::leave(
            &world.handle,
            xlarge_module_employees::model::Leaving {
                id: id.clone(),
                version: 1,
                left_at: day.into(),
                leaving_reason: None,
            },
        )
        .await?;
    }
    refused_with(
        runs::review(owner, at_version(&draft)).await,
        "payroll.departure_changed",
    );
    let run = worked(owner, &draft).await?;
    assert_eq!(run.people, 2);
    let paid = line(&run, "Ayse");
    assert_eq!((paid.days, paid.gross, paid.meal_days), (1, d("1000"), 1));
    assert!(paid.net < line(&draft, "Ayse").net);
    xlarge_module_employees::actions::rehire(
        &world.handle,
        xlarge_module_employees::model::Rehiring {
            id: world.ayse.clone(),
            version: 2,
            hired_at: "2026-12-30".into(),
        },
    )
    .await?;
    let again = worked(owner, &run).await?;
    let paid = line(&again, "Ayse");
    assert_eq!((paid.days, paid.gross, paid.meal_days), (3, d("3000"), 3));
    assert_eq!(line(&run, "Ben").net, line(&draft, "Ben").net);
    assert_eq!(serde_json::json!(run)["leftBeforeMonth"], "Can");
    assert_eq!(serde_json::json!(run)["noPayCard"], "Dana");
    meal_card(owner, &dana, "30000").await?;
    let corrected = worked(owner, &again).await?;
    assert_eq!(line(&corrected, "Dana").days, 7);
    assert!(corrected.row.no_pay_card.is_none());
    runs::review(owner, at_version(&corrected)).await?;
    Ok(())
}

#[tokio::test]
async fn year_end_meals_warn_about_an_empty_calendar() -> Result<()> {
    let owner = holiday_workspace("winter").await?;
    the_year(&owner, &[]).await?;
    accept_the_year(&owner).await?;
    let id = an_employee(owner.handle(), "Ben").await?;
    meal_card(&owner, &id, "30000").await?;
    xlarge_module_attendance::leave::set_settings(
        owner.handle(),
        xlarge_module_attendance::model::SettingsChange {
            working_days: None,
            holidays: Some("2025-01-01".into()),
        },
    )
    .await?;
    let run = worked(&owner, &a_run(&owner, "2026-01").await?).await?;
    assert_eq!(line(&run, "Ben").meal_days, 22);
    for result in [run.clone(), worked(&owner, &run).await?] {
        assert_eq!(serde_json::json!(result)["missingHolidayYear"], "2026");
    }
    Ok(())
}

#[tokio::test]
async fn explicit_term_typed_meals_are_kept() -> Result<()> {
    let world = world().await?;
    let owner = &world.owner;
    the_year(owner, &[]).await?;
    accept_the_year(owner).await?;
    cards::create(
        owner,
        NewCard {
            employee: world.ayse.clone(),
            from_on: "2026-12-15".into(),
            gross: d("30000"),
            meal_daily: Some(d("100")),
            travel_daily: Some(d("20")),
            disability: None,
            note: None,
        },
    )
    .await?;
    let run = worked(owner, &a_run(owner, "2026-12").await?).await?;
    for days in [15, 18] {
        let changed = runs::change_line(
            owner,
            LineChange {
                id: line(&run, "Ayse").id.clone(),
                extra: None,
                meal_days: Some(days),
            },
        )
        .await?;
        assert_eq!(changed.meal_days, days);
        assert_eq!(serde_json::json!(changed)["checkMealDays"], days > 17);
    }
    Ok(())
}
