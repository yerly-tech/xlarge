//! A future journal draft is numbered only when its day arrives (spec 196).

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::autopost;
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::SimpleEntry;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<Ctx> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<Ctx> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-01T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "books@example.com".into(),
            name: "Books".into(),
            role: Role::Accountant,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "books@example.com", "a long enough password").await?;
    Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PostedEntry {
    number: String,
    debit: Decimal,
    credit: Decimal,
    day: String,
}

async fn entries(ctx: &Ctx) -> Result<Vec<PostedEntry>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT number, day, lines[0].debit AS debit, lines[1].credit AS credit
                FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn rent(amount: &str) -> SimpleEntry {
    SimpleEntry {
        year_end: None,
        day: Some("2026-12-01".into()),
        description: "Rent for December".into(),
        debit_account: "100".into(),
        credit_account: "102".into(),
        amount: d(amount),
        partner: None,
    }
}

#[tokio::test]
async fn a_held_entry_keeps_the_currency_places_on_its_day() -> Result<()> {
    for (currency, amount) in [("TRY", "1.23"), ("KWD", "1.234")] {
        let ctx = ready_in(currency).await?;
        autopost::hold_simple(&ctx, rent(amount)).await?;
        assert_eq!(autopost::post_drafts(&ctx).await?, 0);
        ctx.db()
            .set_clock(Clock::fixed("2026-12-01T09:00:00Z").expect("due day"));
        assert_eq!(autopost::post_drafts(&ctx).await?, 1);
        let posted = entries(&ctx).await?;
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].day, "2026-12-01");
        assert_eq!(posted[0].debit, d(amount));
        assert_eq!(posted[0].credit, d(amount));
        // The printed total keeps the places the entry has.
        let trial = xlarge_module_accounting::statements::trial_balance(
            &ctx,
            xlarge_module_accounting::statements::Range {
                from: Some("2026-12-01".into()),
                to: Some("2026-12-31".into()),
                ..Default::default()
            },
        )
        .await?;
        let printed = trial.printed["closing"].to_string();
        assert!(printed.contains(&format!("\"{amount}\"")), "{printed}");
    }
    Ok(())
}

#[tokio::test]
async fn a_held_entry_refuses_fractional_yen() -> Result<()> {
    let ctx = ready_in("JPY").await?;
    let err = autopost::hold_simple(&ctx, rent("1000.5"))
        .await
        .expect_err("fractional yen");
    assert_eq!(err.code, "accounting.amount_places");
    assert_eq!(err.params["places"], "0");
    assert_eq!(err.field.as_deref(), Some("amount"));
    autopost::hold_simple(&ctx, rent("1000.00")).await?;
    Ok(())
}

#[tokio::test]
async fn a_future_draft_is_numbered_only_on_its_day() -> Result<()> {
    let ctx = ready().await?;
    let held = autopost::hold_simple(&ctx, rent("10")).await?;
    assert_eq!(held.state, "draft");
    assert!(entries(&ctx).await?.is_empty());
    assert_eq!(autopost::post_drafts(&ctx).await?, 0);
    assert!(!autopost::is_wired());

    ctx.db()
        .set_clock(Clock::fixed("2026-12-02T09:00:00Z").expect("the day after"));
    assert_eq!(autopost::post_drafts(&ctx).await?, 1);
    let posted = entries(&ctx).await?;
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].day, "2026-12-01");
    assert!(!posted[0].number.is_empty());
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, ledger,
                 IF base = NONE THEN NONE ELSE record::id(base) END AS base
             FROM journal_entry WHERE posting = $posting",
        )
        .bind(("posting", format!("draft:{}", held.id)))
        .await
        .map_err(AppError::from)?;
    let pair: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(pair.len(), 2);
    let vuk = pair.iter().find(|row| row["ledger"] == "VUK").expect("VUK");
    let mirror = pair
        .iter()
        .find(|row| row["ledger"] == "TFRS_IFRS")
        .expect("TFRS/IFRS");
    assert_eq!(mirror["base"], vuk["id"]);
    assert_eq!(autopost::post_drafts(&ctx).await?, 0);
    Ok(())
}

/// Today is not a hold. The screen that writes an entry now is the other one.
#[tokio::test]
async fn today_is_not_held() -> Result<()> {
    let ctx = ready().await?;
    let err = autopost::hold_simple(
        &ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-11-01".into()),
            description: "Today".into(),
            debit_account: "100".into(),
            credit_account: "100".into(),
            amount: d("1"),
            partner: None,
        },
    )
    .await
    .expect_err("today is written, not held");
    assert_eq!(err.code, "accounting.hold_is_for_a_future_day");
    Ok(())
}

async fn entry_companies(ctx: &Ctx) -> Result<Vec<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'",
        )
        .await
        .map_err(AppError::from)?;
    let mut companies: Vec<String> = response.take(0).map_err(AppError::from)?;
    companies.sort();
    Ok(companies)
}

/// The night job is the machine. A draft held in the subsidiary still posts
/// into the subsidiary, not into `company:the`.
#[tokio::test]
async fn a_draft_posts_into_the_company_it_was_held_in() -> Result<()> {
    let ctx = ready().await?;
    ctx.handle()
        .conn()
        .query("CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary'")
        .await?
        .check()?;
    let books = identity::get_user(ctx.handle(), "books@example.com").await?;
    identity::add_company_member(ctx.handle(), "the", &books.id).await?;
    identity::add_company_member(ctx.handle(), "subsidiary", &books.id).await?;
    let grant =
        identity::sign_in(ctx.handle(), "books@example.com", "a long enough password").await?;
    let there = Ctx::open(ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    autopost::hold_simple(
        &there,
        SimpleEntry {
            year_end: None,
            day: Some("2026-12-01".into()),
            description: "Rent for the subsidiary".into(),
            debit_account: "100".into(),
            credit_account: "102".into(),
            amount: d("10"),
            partner: None,
        },
    )
    .await?;
    ctx.db()
        .set_clock(Clock::fixed("2026-12-02T09:00:00Z").expect("the day after"));
    let machine = Ctx::system(ctx.db(), &Store::in_memory(), "acme").await?;
    assert_eq!(autopost::post_drafts(&machine).await?, 1);
    assert_eq!(entry_companies(&ctx).await?, vec!["subsidiary".to_string()]);
    Ok(())
}

/// A draft is one company's books. The company session of a person in the
/// other company reads the table with no helper filter and still does not
/// see the lines, the amount, or the partner (spec 189). The editor
/// connection bypasses the clause, which is why this read uses the session.
#[tokio::test]
async fn another_companys_draft_stays_behind_the_company_session() -> Result<()> {
    let ctx = ready().await?;
    ctx.handle()
        .conn()
        .query("CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary'")
        .await?
        .check()?;
    let ada = identity::create_user(
        ctx.handle(),
        NewUser {
            email: "ada@example.com".into(),
            name: "Ada".into(),
            role: Role::Accountant,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let bey = identity::create_user(
        ctx.handle(),
        NewUser {
            email: "bey@example.com".into(),
            name: "Bey".into(),
            role: Role::Accountant,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(ctx.handle(), "the", &ada.id).await?;
    identity::add_company_member(ctx.handle(), "subsidiary", &bey.id).await?;
    let ada_grant =
        identity::sign_in(ctx.handle(), "ada@example.com", "a long enough password").await?;
    let bey_grant =
        identity::sign_in(ctx.handle(), "bey@example.com", "a long enough password").await?;
    let ada_ctx = Ctx::open(ctx.db(), &Store::in_memory(), "acme", &ada_grant.token).await?;
    let bey_ctx = Ctx::open(ctx.db(), &Store::in_memory(), "acme", &bey_grant.token).await?;
    assert_eq!(ada_ctx.companies(), vec!["the".to_string()]);
    assert_eq!(bey_ctx.current_company().as_deref(), Some("subsidiary"));
    autopost::hold_simple(
        &ada_ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-12-01".into()),
            description: "Rent for the workspace".into(),
            debit_account: "100".into(),
            credit_account: "102".into(),
            amount: d("10"),
            partner: None,
        },
    )
    .await?;
    autopost::hold_simple(
        &bey_ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-12-01".into()),
            description: "Rent for the subsidiary".into(),
            debit_account: "100".into(),
            credit_account: "102".into(),
            amount: d("40"),
            partner: None,
        },
    )
    .await?;
    let reading = ada_ctx.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT description, lines FROM journal_draft")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let seen = serde_json::to_string(&rows).unwrap_or_default();
    assert!(
        seen.contains("Rent for the workspace"),
        "the company session still reads the workspace draft; saw {seen}"
    );
    let amount = |line: &serde_json::Value, side: &str| {
        let value = &line[side];
        value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_f64().map(|amount| amount.to_string()))
            .and_then(|amount| Decimal::from_str_exact(&amount).ok())
    };
    let names_subsidiary = rows.iter().any(|row| {
        row["description"]
            .as_str()
            .is_some_and(|description| description.contains("subsidiary"))
    });
    let moves_forty = rows.iter().any(|row| {
        row["lines"].as_array().is_some_and(|lines| {
            lines.iter().any(|line| {
                amount(line, "debit") == Some(d("40")) || amount(line, "credit") == Some(d("40"))
            })
        })
    });
    assert!(
        !names_subsidiary && !moves_forty,
        "a query on the company session with no helper filter still hides the other company's draft; saw {seen}"
    );
    Ok(())
}

/// The entry was written and the draft was not marked. The next run must not
/// write a second entry for the same draft.
#[tokio::test]
async fn a_draft_already_written_is_not_posted_twice() -> Result<()> {
    let ctx = ready().await?;
    let held = autopost::hold_simple(
        &ctx,
        SimpleEntry {
            year_end: None,
            day: Some("2026-12-01".into()),
            description: "Rent for December".into(),
            debit_account: "100".into(),
            credit_account: "102".into(),
            amount: d("10"),
            partner: None,
        },
    )
    .await?;
    let cash = ledger::by_code(ctx.handle(), "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(ctx.handle(), "102")
        .await?
        .expect("bank")
        .id;
    ctx.handle()
        .conn()
        .query(
            "CREATE journal_entry SET number = 'YEV-2026-000099', day = '2026-12-01',
                 period = '2026-12', description = 'already written', source = 'manual',
                 journal = 'general', posting = $posting,
                 company = type::record('company', 'the'),
                 lines = [
                     { account: type::record('account', $cash), debit: 10dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 10dec }
                 ],
                 created_by = $by",
        )
        .bind(("posting", format!("draft:{}", held.id)))
        .bind(("cash", cash))
        .bind(("bank", bank))
        .bind(("by", ctx.actor().to_string()))
        .await?
        .check()?;
    ctx.db()
        .set_clock(Clock::fixed("2026-12-02T09:00:00Z").expect("the day after"));
    assert_eq!(autopost::post_drafts(&ctx).await?, 1);
    assert_eq!(entries(&ctx).await?.len(), 1);
    assert_eq!(autopost::post_drafts(&ctx).await?, 0);
    Ok(())
}

/// One draft whose account was archived meanwhile is left; the rest are
/// posted, and the refusal is still the run's answer.
#[tokio::test]
async fn a_refused_draft_does_not_hold_the_others() -> Result<()> {
    let ctx = ready().await?;
    let broken = autopost::hold_simple(&ctx, rent("10")).await?;
    autopost::hold_simple(&ctx, rent("20")).await?;
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('journal_draft', $id) SET
                 lines[0].debit = 11dec, version += 1",
        )
        .bind(("id", broken.id))
        .await?
        .check()?;
    ctx.db()
        .set_clock(Clock::fixed("2026-12-01T09:00:00Z").expect("due day"));
    let err = autopost::run(&ctx).await.expect_err("one is unbalanced");
    assert!(err.status < 500, "{err:?}");
    let posted = entries(&ctx).await?;
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].debit, d("20"));
    Ok(())
}
