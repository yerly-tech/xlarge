//! Period budgets: a line watches an account, maybe a cost centre, over the
//! header's days; the actuals are read from the journal beside the amount; a
//! `warn` budget flags its overrun on the list, a `block` budget is refused
//! by the journal's own event — tried through the functions and straight to
//! the tables.

use rust_decimal::Decimal;
use xlarge_module_accounting::budget::{self, At, Filter, Line, NewBudget, NewLine};
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::{NewAccount, SimpleEntry};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    ready_in(None).await
}

async fn ready_in(currency: Option<&str>) -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: currency.map(str::to_string),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    xlarge_module_accounting::analytic::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(World { handle, ctx })
}

async fn an_account(world: &World, code: &str, kind: &str) -> Result<String> {
    Ok(ledger::add_account(
        &world.ctx,
        NewAccount {
            code: code.into(),
            name: format!("Test {code}"),
            kind: kind.into(),
        },
    )
    .await?
    .id)
}

async fn a_budget(world: &World, name: &str, action: &str) -> Result<budget::Budget> {
    budget::add(
        &world.ctx,
        NewBudget {
            name: name.into(),
            first_day: "2026-01-01".into(),
            last_day: "2026-12-31".into(),
            action: action.into(),
        },
    )
    .await
}

async fn a_line(world: &World, budget: &str, account: &str, amount: &str) -> Result<Line> {
    budget::add_line(
        &world.ctx,
        NewLine {
            budget: budget.into(),
            account: account.into(),
            analytic: None,
            amount: d(amount),
        },
    )
    .await
}

async fn spend(world: &World, on: &str, amount: &str) -> Result<String> {
    Ok(ledger::add_simple_entry(
        &world.ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-09-15".into()),
            description: "Against the budget".into(),
            debit_account: on.into(),
            credit_account: "100".into(),
            amount: d(amount),
            partner: None,
        },
    )
    .await?
    .id)
}

async fn lines(world: &World) -> Result<Vec<Line>> {
    Ok(budget::list(&world.ctx, Page::default(), Filter::default())
        .await?
        .rows)
}

/// One row of a raw entry, written straight to the journal; `account` names
/// the bind that holds the account's id, `portion` the bind holding the
/// cost centre's id and the minor units on it, when the line carries one.
fn raw_line(account: &str, debit: &str, credit: &str, portion: Option<(&str, i64)>) -> String {
    let analytic = portion
        .map(|(bind, minor)| format!(", analytic: [{{ account: ${bind}, kurus: {minor} }}]"))
        .unwrap_or_default();
    format!(
        "{{ account: type::record('account', ${account}), debit: {debit}dec, credit: {credit}dec{analytic} }}"
    )
}

#[tokio::test]
async fn the_actuals_are_read_from_the_journal_beside_the_amount() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;
    let rows = lines(&world).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].actual, d("0"));
    assert_eq!(rows[0].remaining, d("100"));
    assert!(!rows[0].over);

    spend(&world, "770.01", "40").await?;
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("40"));
    assert_eq!(rows[0].remaining, d("60"));
    assert!(!rows[0].over);
    Ok(())
}

#[tokio::test]
async fn a_blocking_budget_refuses_the_entry_that_would_pass_it() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;

    spend(&world, "770.01", "60").await?;
    let err = spend(&world, "770.01", "41")
        .await
        .expect_err("110 is past 100");
    assert_eq!(err.code, "accounting.budget_exceeded");
    assert_eq!(err.params["amount"], "100");
    assert_eq!(err.params["usage"], "101");
    // The refused entry is not in the journal.
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("60"));
    Ok(())
}

#[tokio::test]
async fn the_schema_itself_refuses_the_raw_write() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;

    let body = format!(
        "[{}, {}]",
        raw_line("office", "150", "0", None),
        raw_line("cash", "0", "150", None)
    );
    let err = world
        .handle
        .conn()
        .query(format!(
            "CREATE journal_entry SET number = 'YEV-2026-000777', day = '2026-09-15',
                 period = '2026-09', description = 'Straight past the budget', source = 'manual',
                 journal = 'general', company = type::record('company', 'the'),
                 lines = {body}, created_by = $by"
        ))
        .bind(("by", world.ctx.principal().user.clone()))
        .bind(("office", office.clone()))
        .bind(("cash", cash.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("a raw write cannot pass the budget either");
    assert_eq!(err.code, "accounting.budget_exceeded");
    Ok(())
}

#[tokio::test]
async fn a_warn_budget_lets_the_entry_in_and_flags_it() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "warn").await?;
    a_line(&world, &made.id, &office, "100").await?;

    spend(&world, "770.01", "150").await?;
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("150"));
    assert_eq!(rows[0].remaining, d("-50"));
    assert!(rows[0].over);
    Ok(())
}

#[tokio::test]
async fn an_income_budget_reads_what_came_in_over_what_went_back() -> Result<()> {
    let world = ready().await?;
    let sales = an_account(&world, "600.01", "income").await?;
    let made = a_budget(&world, "Sales 2026", "block").await?;
    a_line(&world, &made.id, &sales, "100").await?;

    ledger::add_simple_entry(
        &world.ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-09-15".into()),
            description: "Revenue inside the budget".into(),
            debit_account: "100".into(),
            credit_account: "600.01".into(),
            amount: d("90"),
            partner: None,
        },
    )
    .await?;
    let err = ledger::add_simple_entry(
        &world.ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-09-16".into()),
            description: "Revenue past the budget".into(),
            debit_account: "100".into(),
            credit_account: "600.01".into(),
            amount: d("20"),
            partner: None,
        },
    )
    .await
    .expect_err("110 of income is past 100");
    assert_eq!(err.code, "accounting.budget_exceeded");
    Ok(())
}

#[tokio::test]
async fn an_analytic_line_watches_only_its_cost_centre() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    let centre = {
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM analytic_account WHERE code = 'GEN' ORDER BY id LIMIT 1")
            .await?;
        let found: Option<String> = response.take(0)?;
        found.expect("the seeded cost centre")
    };
    budget::add_line(
        &world.ctx,
        NewLine {
            budget: made.id.clone(),
            account: office.clone(),
            analytic: Some(centre.clone()),
            amount: d("100"),
        },
    )
    .await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;

    // A line of 60 with half its portion on GEN: 30 counts.
    let body = format!(
        "[{}, {}]",
        raw_line("office", "60", "0", Some(("centre", 3000))),
        raw_line("cash", "0", "60", None)
    );
    world
        .handle
        .conn()
        .query(format!(
            "CREATE journal_entry SET number = 'YEV-2026-000778', day = '2026-09-15',
                 period = '2026-09', description = 'Half on GEN', source = 'manual',
                 journal = 'general', company = type::record('company', 'the'),
                 lines = {body}, created_by = $by"
        ))
        .bind(("by", world.ctx.principal().user.clone()))
        .bind(("office", office.clone()))
        .bind(("cash", cash.clone()))
        .bind(("centre", centre.clone()))
        .await?
        .check()?;

    // 30 more would make 80; 90 more would make 120 and is refused.
    let past = format!(
        "[{}, {}]",
        raw_line("office", "90", "0", Some(("centre", 9000))),
        raw_line("cash", "0", "90", None)
    );
    let err = world
        .handle
        .conn()
        .query(format!(
            "CREATE journal_entry SET number = 'YEV-2026-000779', day = '2026-09-16',
                 period = '2026-09', description = 'Too much on GEN', source = 'manual',
                 journal = 'general', company = type::record('company', 'the'),
                 lines = {past}, created_by = $by"
        ))
        .bind(("by", world.ctx.principal().user.clone()))
        .bind(("office", office.clone()))
        .bind(("cash", cash.clone()))
        .bind(("centre", centre.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("120 of the cost centre is past 100");
    assert_eq!(err.code, "accounting.budget_exceeded");

    // A line with no portion does not touch the cost centre's budget.
    let plain = format!(
        "[{}, {}]",
        raw_line("office", "200", "0", None),
        raw_line("cash", "0", "200", None)
    );
    world
        .handle
        .conn()
        .query(format!(
            "CREATE journal_entry SET number = 'YEV-2026-000780', day = '2026-09-17',
                 period = '2026-09', description = 'No cost centre', source = 'manual',
                 journal = 'general', company = type::record('company', 'the'),
                 lines = {plain}, created_by = $by"
        ))
        .bind(("by", world.ctx.principal().user.clone()))
        .bind(("office", office.clone()))
        .bind(("cash", cash.clone()))
        .await?
        .check()?;
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("30"));
    Ok(())
}

/// A cost centre's budget reads the portions at the places of the workspace's
/// currency, on the list and in the schema's own block: 60 yen is stored as
/// 60, 60 lira as 6000 and 60 dinars as 60000.
async fn a_portion_counts_at_its_places(currency: &str, one: i64) -> Result<()> {
    let world = ready_in(Some(currency)).await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    let centre: Option<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM analytic_account WHERE code = 'GEN' ORDER BY id LIMIT 1")
        .await?
        .take(0)?;
    let centre = centre.expect("the seeded cost centre");
    let line = budget::add_line(
        &world.ctx,
        NewLine {
            budget: made.id.clone(),
            account: office.clone(),
            analytic: Some(centre.clone()),
            amount: d("100"),
        },
    )
    .await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let post = async |number: &str, amount: i64| -> Result<()> {
        let sum = amount.to_string();
        let body = format!(
            "[{}, {}]",
            raw_line("office", &sum, "0", Some(("centre", amount * one))),
            raw_line("cash", "0", &sum, None)
        );
        world
            .handle
            .conn()
            .query(format!(
                "CREATE journal_entry SET number = '{number}', day = '2026-09-15',
                     period = '2026-09', description = 'All on GEN', source = 'manual',
                     journal = 'general', company = type::record('company', 'the'),
                     lines = {body}, created_by = $by"
            ))
            .bind(("by", world.ctx.principal().user.clone()))
            .bind(("office", office.clone()))
            .bind(("cash", cash.clone()))
            .bind(("centre", centre.clone()))
            .await?
            .check()
            .map(|_| ())
            .map_err(AppError::from)
    };
    post("YEV-2026-000781", 60).await?;
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("60"), "{currency}");
    assert_eq!(rows[0].remaining, d("40"), "{currency}");

    let err = post("YEV-2026-000782", 41)
        .await
        .expect_err("101 is past 100");
    assert_eq!(err.code, "accounting.budget_exceeded", "{currency}");
    assert_eq!(d(&err.params["usage"]), d("101"), "{currency}");
    post("YEV-2026-000783", 40).await?;

    // A line written before it kept its places reads as two, and the posting
    // run, which alone writes portions, corrects it before it writes any.
    world
        .handle
        .conn()
        .query("UPDATE type::record('budget_line', $id) SET places = NONE, version = version + 1")
        .bind(("id", line.id.clone()))
        .await?
        .check()?;
    let before = lines(&world).await?[0].version;
    budget::keep_places(&world.ctx).await?;
    let after = lines(&world).await?[0].version;
    assert_eq!(after - before, i64::from(one != 100), "{currency}");
    let err = post("YEV-2026-000784", 1).await.expect_err("still full");
    assert_eq!(err.code, "accounting.budget_exceeded", "{currency}");
    assert_eq!(d(&err.params["usage"]), d("101"), "{currency}");
    Ok(())
}

#[tokio::test]
async fn a_portion_in_yen_counts_whole() -> Result<()> {
    a_portion_counts_at_its_places("JPY", 1).await
}

#[tokio::test]
async fn a_portion_in_dinars_counts_in_thousandths() -> Result<()> {
    a_portion_counts_at_its_places("KWD", 1000).await
}

#[tokio::test]
async fn a_portion_in_lira_counts_as_it_did() -> Result<()> {
    a_portion_counts_at_its_places("TRY", 100).await
}

#[tokio::test]
async fn a_budget_and_its_lines_are_kept_and_held_once() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    let line = a_line(&world, &made.id, &office, "100").await?;

    let err = a_line(&world, &made.id, &office, "90")
        .await
        .expect_err("once");
    assert_eq!(err.code, "accounting.budget_line_exists");

    let err = world
        .handle
        .conn()
        .query("DELETE type::record('budget_line', $id)")
        .bind(("id", line.id.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("no delete");
    assert_eq!(err.code, "accounting.budget_line_is_kept");

    let err = world
        .handle
        .conn()
        .query("DELETE type::record('budget', $id)")
        .bind(("id", made.id.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("no delete");
    assert_eq!(err.code, "accounting.budget_is_kept");
    Ok(())
}

#[tokio::test]
async fn the_days_run_in_order_whatever_writes_them() -> Result<()> {
    let world = ready().await?;
    let err = budget::add(
        &world.ctx,
        NewBudget {
            name: "Backwards".into(),
            first_day: "2026-12-31".into(),
            last_day: "2026-01-01".into(),
            action: "block".into(),
        },
    )
    .await
    .expect_err("checked before it is written");
    assert_eq!(err.code, "accounting.days_backwards");

    let err = world
        .handle
        .conn()
        .query(
            "CREATE budget:test SET name = 'Raw', name_key = 'raw', first_day = '2026-12-31',
                 last_day = '2026-01-01', action = 'warn'",
        )
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("the schema refuses it too");
    assert_eq!(err.code, "accounting.days_backwards");
    Ok(())
}

#[tokio::test]
async fn bad_words_are_refused_on_the_field() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    let err = budget::add(
        &world.ctx,
        NewBudget {
            name: "Other".into(),
            first_day: "2026-01-01".into(),
            last_day: "2026-12-31".into(),
            action: "stop".into(),
        },
    )
    .await
    .expect_err("not an answer this build has");
    assert_eq!(err.code, "accounting.bad_action");

    let err = budget::add_line(
        &world.ctx,
        NewLine {
            budget: made.id.clone(),
            account: office.clone(),
            analytic: None,
            amount: d("0"),
        },
    )
    .await
    .expect_err("an amount above nought");
    assert_eq!(err.code, "accounting.amount_below_zero");

    let err = budget::add_line(
        &world.ctx,
        NewLine {
            budget: made.id.clone(),
            account: "no-such-account".into(),
            analytic: None,
            amount: d("10"),
        },
    )
    .await
    .expect_err("no such account");
    assert_eq!(err.code, "accounting.no_such_account");
    Ok(())
}

#[tokio::test]
async fn an_update_writes_only_what_was_named_and_moves_the_version() -> Result<()> {
    let world = ready().await?;
    let made = a_budget(&world, "Office 2026", "warn").await?;
    let changed = budget::update(
        &world.ctx,
        budget::BudgetChange {
            id: made.id.clone(),
            version: made.version,
            name: Some("Office costs".into()),
            first_day: None,
            last_day: None,
            action: Some("block".into()),
        },
    )
    .await?;
    assert_eq!(changed.name, "Office costs");
    assert_eq!(changed.version, made.version + 1);
    assert_eq!(changed.first_day, "2026-01-01");
    assert_eq!(changed.action, "block");

    let err = budget::update(
        &world.ctx,
        budget::BudgetChange {
            id: made.id.clone(),
            version: made.version,
            name: None,
            first_day: None,
            last_day: None,
            action: None,
        },
    )
    .await
    .expect_err("read it again first");
    assert_eq!(err.code, "accounting.stale");
    Ok(())
}

#[tokio::test]
async fn a_line_amount_changes_within_the_version_read() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    let line = a_line(&world, &made.id, &office, "100").await?;

    let changed = budget::update_line(
        &world.ctx,
        budget::LineChange {
            id: line.id.clone(),
            version: line.version,
            amount: d("120"),
        },
    )
    .await?;
    assert_eq!(changed.amount, d("120"));
    assert_eq!(changed.actual, d("0"));

    let err = budget::update_line(
        &world.ctx,
        budget::LineChange {
            id: line.id.clone(),
            version: line.version,
            amount: d("90"),
        },
    )
    .await
    .expect_err("the version moved");
    assert_eq!(err.code, "accounting.stale");

    // The wider amount lets a bigger entry in.
    spend(&world, "770.01", "110").await?;
    let rows = lines(&world).await?;
    assert_eq!(rows[0].actual, d("110"));
    assert!(!rows[0].over);
    Ok(())
}

#[tokio::test]
async fn the_list_searches_by_the_budget_s_name() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;
    let travel = a_budget(&world, "Travel 2026", "warn").await?;
    a_line(&world, &travel.id, &office, "50").await?;

    // The renderer's box asks by a piece of the name, in whatever case.
    let found = budget::list(
        &world.ctx,
        Page {
            query: Some("OFFI".into()),
            ..Page::default()
        },
        Filter::default(),
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].budget_name, "Office 2026");

    // What no row holds answers empty, not the first page again.
    let none = budget::list(
        &world.ctx,
        Page {
            query: Some("no budget holds this".into()),
            ..Page::default()
        },
        Filter::default(),
    )
    .await?;
    assert!(none.rows.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_list_reads_in_the_order_of_the_budget_names() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    // Written out of order, so neither the write order nor the ids line up
    // with the names by chance.
    for name in ["D", "C", "B"] {
        let made = a_budget(&world, name, "warn").await?;
        a_line(&world, &made.id, &office, "100").await?;
    }

    let names: Vec<String> = lines(&world)
        .await?
        .into_iter()
        .map(|line| line.budget_name)
        .collect();
    assert_eq!(names, ["B", "C", "D"]);
    Ok(())
}

#[tokio::test]
async fn an_archived_budget_stops_watching_until_it_is_back() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;

    let away = budget::archive(
        &world.ctx,
        &At {
            id: made.id.clone(),
            version: 1,
        },
    )
    .await?;
    assert!(away.archived);
    assert!(lines(&world).await?.is_empty());

    // Put away, its block no longer applies.
    spend(&world, "770.01", "500").await?;

    let err = a_line(&world, &made.id, &office, "90")
        .await
        .expect_err("put away");
    assert_eq!(err.code, "accounting.budget_archived");

    let back = budget::restore(
        &world.ctx,
        &At {
            id: made.id.clone(),
            version: away.version,
        },
    )
    .await?;
    assert!(!back.archived);
    let rows = lines(&world).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].actual, d("500"));
    assert!(rows[0].over);

    // The block applies again: another entry is refused.
    let err = spend(&world, "770.01", "1").await.expect_err("still over");
    assert_eq!(err.code, "accounting.budget_exceeded");

    // With the archived row asked for, both budgets' lines are listed.
    let all = budget::list(
        &world.ctx,
        Page::default(),
        Filter {
            show: Some("all".into()),
        },
    )
    .await?;
    assert_eq!(all.rows.len(), 1);
    Ok(())
}

#[tokio::test]
async fn year_turn_closing_does_not_restore_the_budget() -> Result<()> {
    let world = ready().await?;
    let sales = an_account(&world, "600.01", "income").await?;
    let made = a_budget(&world, "Sales 2026", "block").await?;
    a_line(&world, &made.id, &sales, "100").await?;
    let sale = SimpleEntry {
        year_end: None,
        day: Some("2026-12-31".into()),
        description: "Revenue".into(),
        debit_account: "100".into(),
        credit_account: "600.01".into(),
        amount: d("90"),
        partner: None,
    };
    ledger::add_simple_entry(&world.ctx, sale.clone()).await?;
    ledger::add_simple_entry(
        &world.ctx,
        SimpleEntry {
            year_end: Some("closing".into()),
            debit_account: "600.01".into(),
            credit_account: "500".into(),
            ..sale.clone()
        },
    )
    .await?;
    assert_eq!(lines(&world).await?[0].actual, d("90"));
    assert_eq!(
        ledger::add_simple_entry(&world.ctx, sale)
            .await
            .expect_err("over budget")
            .code,
        "accounting.budget_exceeded"
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_workspace_block() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;

    spend(&world, "770.01", "90").await?;
    let body = format!(
        "[{}, {}]",
        raw_line("office", "90", "0", None),
        raw_line("cash", "0", "90", None)
    );
    let err = world
        .handle
        .conn()
        .query(format!(
            "CREATE journal_entry SET number = 'YEV-2026-000777', day = '2026-09-15',
                 period = '2026-09', description = 'Straight past the budget', source = 'manual',
                 journal = 'general', company = type::record('company', 'second'),
                 lines = {body}, created_by = $by"
        ))
        .bind(("by", world.ctx.principal().user.clone()))
        .bind(("office", office.clone()))
        .bind(("cash", cash.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("a raw write cannot pass the budget either");
    assert_eq!(err.code, "accounting.budget_exceeded");
    Ok(())
}

#[tokio::test]
async fn year_turn_marked_spending_still_counts() -> Result<()> {
    let world = ready().await?;
    let office = an_account(&world, "770.01", "expense").await?;
    let made = a_budget(&world, "Office 2026", "block").await?;
    a_line(&world, &made.id, &office, "100").await?;
    for mark in ["closing", "opening", "initial"] {
        let input=serde_json::from_value(serde_json::json!({"day":"2026-12-31","description":"Expense","yearEnd":mark,"debitAccount":"770.01","creditAccount":"100","amount":"110"})).expect("entry");
        assert_eq!(
            ledger::add_simple_entry(&world.ctx, input)
                .await
                .expect_err("marked spending")
                .code,
            "accounting.budget_exceeded"
        );
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_budget_balance_ignores_repeated_cash() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let made = a_budget(&world, "Cash 2026", "warn").await?;
    a_line(&world, &made.id, &cash, "100").await?;
    for (day, mark) in [("2025-12-31", "ordinary"), ("2026-01-01", "opening")] {
        let input=serde_json::from_value(serde_json::json!({"day":day,"description":"Cash","yearEnd":mark,"debitAccount":"100","creditAccount":"500","amount":"50"})).expect("entry");
        ledger::add_simple_entry(&world.ctx, input).await?;
    }
    assert_eq!(lines(&world).await?[0].actual, d("0"));
    Ok(())
}

#[tokio::test]
async fn year_turn_block_ignores_carried_cash() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let made = a_budget(&world, "Cash 2026", "block").await?;
    a_line(&world, &made.id, &cash, "100").await?;
    for (day, mark, amount) in [
        ("2025-12-31", "ordinary", "110"),
        ("2026-01-01", "opening", "110"),
        ("2026-01-02", "ordinary", "90"),
    ] {
        let input=serde_json::from_value(serde_json::json!({"day":day,"description":"Cash","yearEnd":mark,"debitAccount":"100","creditAccount":"500","amount":amount})).expect("entry");
        ledger::add_simple_entry(&world.ctx, input).await?;
    }
    assert_eq!(lines(&world).await?[0].actual, d("90"));
    Ok(())
}
