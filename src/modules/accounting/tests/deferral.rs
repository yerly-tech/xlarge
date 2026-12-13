//! A line spread over months: equal shares, the last month takes the rest,
//! and a month that has not arrived is not posted (spec 196).

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::deferral::{self, NewDeferral, RecognizeAsk};
use xlarge_module_accounting::ledger;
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

/// The same workspace, its books in `currency`.
async fn ready_in(currency: &str) -> Result<Ctx> {
    let db = Db::in_memory().await?;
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

fn spread(kind: &str, account: &str, amount: &str, start: &str, months: i64) -> NewDeferral {
    NewDeferral {
        kind: kind.into(),
        account: account.into(),
        amount: d(amount),
        start: start.into(),
        months,
        description: "Service spread over the year".into(),
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Slice {
    period: String,
    amount: Decimal,
    entry: String,
}

/// Three hundred over three months is one hundred each. One hundred over
/// three months leaves the last minor unit on the last month. A future month
/// waits, a second run posts nothing, and the slice is kept.
#[tokio::test]
async fn a_line_is_spread_over_months_and_posted_as_each_arrives() -> Result<()> {
    let ctx = ready().await?;
    let handle = ctx.handle();

    let wrong = deferral::add(&ctx, spread("revenue", "770", "300", "2026-01", 3)).await;
    assert_eq!(
        wrong.expect_err("an expense account").code,
        "accounting.deferral_account"
    );
    let tiny = deferral::add(&ctx, spread("expense", "770", "0.02", "2026-01", 3)).await;
    assert_eq!(
        tiny.expect_err("too small").code,
        "accounting.deferral_too_small"
    );
    let odd = deferral::add(&ctx, spread("asset", "600", "300", "2026-01", 3)).await;
    assert_eq!(
        odd.expect_err("a kind").code,
        "accounting.bad_deferral_kind"
    );

    let revenue = deferral::add(&ctx, spread("revenue", "600", "300", "2026-01", 3)).await?;
    let first = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-01-15".into(),
        },
    )
    .await?;
    assert_eq!(first.posted, 1);
    assert_eq!(first.day, "2026-01-15");
    let again = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-01-31".into(),
        },
    )
    .await?;
    assert_eq!(again.posted, 0);

    let expense = deferral::add(&ctx, spread("expense", "770", "100", "2026-02", 3)).await?;
    let rest = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-04-01".into(),
        },
    )
    .await?;
    // January's revenue was already posted. February and March of it, and
    // February through April of the expense, are five.
    assert_eq!(rest.posted, 5);

    let later = deferral::add(&ctx, spread("revenue", "600", "90", "2099-01", 3)).await?;
    let waiting = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-04-01".into(),
        },
    )
    .await?;
    assert_eq!(waiting.posted, 0);
    assert_eq!(later.months, 3);

    let mut response = handle
        .conn()
        .query(
            "SELECT period, amount, record::id(entry) AS entry FROM deferral_slice
             WHERE deferral = type::record('deferral', $id) ORDER BY period",
        )
        .bind(("id", revenue.id.clone()))
        .await
        .map_err(AppError::from)?;
    let slices: Vec<Slice> = response.take(0).map_err(AppError::from)?;
    assert_eq!(slices.len(), 3);
    assert_eq!(slices[0].period, "2026-01");
    assert_eq!(slices[0].amount, d("100"));
    assert_eq!(slices[2].amount, d("100"));
    let entry = ledger::entry(handle, &slices[0].entry).await?;
    assert_eq!(entry.day, "2026-01-01");
    assert_eq!(entry.source, "manual");
    let deferred = entry
        .lines
        .iter()
        .find(|line| line.account == "380")
        .expect("380");
    let income = entry
        .lines
        .iter()
        .find(|line| line.account == "600")
        .expect("600");
    assert_eq!(deferred.debit, d("100"));
    assert_eq!(income.credit, d("100"));
    for slice in &slices {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM journal_entry
                 WHERE ledger = 'TFRS_IFRS' AND base = type::record('journal_entry', $entry)",
            )
            .bind(("entry", slice.entry.clone()))
            .await
            .map_err(AppError::from)?;
        let mirrors: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(
            mirrors.len(),
            1,
            "{} has one TFRS/IFRS mirror",
            slice.period
        );
    }

    let mut response = handle
        .conn()
        .query(
            "SELECT period, amount, record::id(entry) AS entry FROM deferral_slice
             WHERE deferral = type::record('deferral', $id) ORDER BY period",
        )
        .bind(("id", expense.id.clone()))
        .await
        .map_err(AppError::from)?;
    let slices: Vec<Slice> = response.take(0).map_err(AppError::from)?;
    assert_eq!(
        slices.iter().map(|slice| slice.amount).sum::<Decimal>(),
        d("100")
    );
    assert_eq!(slices[0].amount, d("33.33"));
    assert_eq!(slices[1].amount, d("33.33"));
    assert_eq!(slices[2].amount, d("33.34"));
    let last = ledger::entry(handle, &slices[2].entry).await?;
    let cost = last
        .lines
        .iter()
        .find(|line| line.account == "770")
        .expect("770");
    let held = last
        .lines
        .iter()
        .find(|line| line.account == "180")
        .expect("180");
    assert_eq!(cost.debit, d("33.34"));
    assert_eq!(held.credit, d("33.34"));

    let err = handle
        .conn()
        .query("DELETE deferral_slice")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a slice deleted");
    assert_eq!(err.code, "accounting.deferral_is_kept");
    Ok(())
}

async fn journal_count(ctx: &Ctx) -> Result<usize> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT count() AS n FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK' GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(counted.and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}

/// The entry for a month was written and the slice was not. Recognizing
/// again must not write a second entry, and must keep the slice so the
/// next run posts nothing.
#[tokio::test]
async fn a_month_already_written_is_not_posted_twice() -> Result<()> {
    let ctx = ready().await?;
    let revenue = deferral::add(&ctx, spread("revenue", "600", "300", "2026-01", 3)).await?;
    let posting = format!("deferral:{}:2026-01", revenue.id);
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
            "CREATE journal_entry SET number = 'YEV-2026-000099', day = '2026-01-01',
                 period = '2026-01', description = 'already written', source = 'manual',
                 journal = 'general', posting = $posting,
                 company = type::record('company', 'the'),
                 lines = [
                     { account: type::record('account', $cash), debit: 100dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 100dec }
                 ],
                 created_by = $by",
        )
        .bind(("posting", posting))
        .bind(("cash", cash))
        .bind(("bank", bank))
        .bind(("by", ctx.actor().to_string()))
        .await?
        .check()?;
    let recognized = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-01-15".into(),
        },
    )
    .await?;
    assert_eq!(recognized.posted, 1);
    assert_eq!(journal_count(&ctx).await?, 1);
    let again = deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-01-31".into(),
        },
    )
    .await?;
    assert_eq!(again.posted, 0);
    assert_eq!(journal_count(&ctx).await?, 1);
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

/// The schedule belongs to the company it was recorded in. Recognizing it
/// while working in another company still posts that company's entry.
#[tokio::test]
async fn a_deferral_posts_into_the_company_it_was_recorded_in() -> Result<()> {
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
    deferral::add(&there, spread("revenue", "600", "300", "2026-01", 1)).await?;
    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(ctx.handle(), &session, &books.id, "the").await?;
    let back = Ctx::open(ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(back.current_company().as_deref(), Some("the"));
    let recognized = deferral::recognize(
        &back,
        RecognizeAsk {
            day: "2026-01-15".into(),
        },
    )
    .await?;
    assert_eq!(recognized.posted, 1);
    assert_eq!(entry_companies(&ctx).await?, vec!["subsidiary".to_string()]);
    Ok(())
}

/// A schedule written before the company field still posts into `company:the`,
/// even when the person recognizing it is working in another company.
#[tokio::test]
async fn a_deferral_from_before_the_field_posts_into_company_the() -> Result<()> {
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
    // A row the field never touched: drop the definition, write it the way
    // the table used to, then put the definition back. The schedule is kept,
    // so the migration does not rewrite one.
    ctx.handle()
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON deferral;
             CREATE deferral SET kind = 'expense', account = '770', amount = 100dec,
                 start = '2026-02', months = 1, description = 'before companies',
                 created_by = $by;
             DEFINE FIELD OVERWRITE company ON deferral TYPE record<company>
                 DEFAULT type::record('company', 'the') READONLY;",
        )
        .bind(("by", there.actor().to_string()))
        .await?
        .check()?;
    let recognized = deferral::recognize(
        &there,
        RecognizeAsk {
            day: "2026-02-15".into(),
        },
    )
    .await?;
    assert_eq!(recognized.posted, 1);
    assert_eq!(entry_companies(&ctx).await?, vec!["the".to_string()]);
    Ok(())
}

/// A person in one company does not read another company's schedule through
/// the record session, and recognizing posts none of it.
#[tokio::test]
async fn another_companys_deferral_stays_behind_the_company_session() -> Result<()> {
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
    assert_eq!(bey_ctx.current_company().as_deref(), Some("subsidiary"));
    deferral::add(&bey_ctx, spread("revenue", "600", "300", "2026-01", 1)).await?;
    let reading = ada_ctx.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT description, amount FROM deferral")
        .await
        .map_err(AppError::from)?;
    let seen: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert!(
        seen.is_empty(),
        "a query on the company session with no helper filter still hides the other company's schedule; saw {seen:?}"
    );
    let recognized = deferral::recognize(
        &ada_ctx,
        RecognizeAsk {
            day: "2026-01-15".into(),
        },
    )
    .await?;
    assert_eq!(recognized.posted, 0);
    assert!(entry_companies(&ctx).await?.is_empty());
    Ok(())
}

/// A share is whole minor units of the books' currency: a yen is not split,
/// and a dinar keeps its third place. The last month takes the rest.
#[tokio::test]
async fn a_share_is_at_the_places_of_the_books_currency() -> Result<()> {
    for (currency, share, last) in [
        ("JPY", "333", "334"),
        ("KWD", "333.333", "333.334"),
        ("TRY", "333.33", "333.34"),
    ] {
        let ctx = ready_in(currency).await?;
        deferral::add(&ctx, spread("expense", "770", "1000", "2026-01", 3)).await?;
        deferral::recognize(
            &ctx,
            RecognizeAsk {
                day: "2026-03-31".into(),
            },
        )
        .await?;
        let mut response = ctx
            .handle()
            .conn()
            .query("SELECT period, amount FROM deferral_slice ORDER BY period")
            .await?;
        let slices: Vec<serde_json::Value> = response.take(0)?;
        let amounts: Vec<Decimal> = slices
            .iter()
            .map(|row| d(row["amount"].as_str().expect("an amount")))
            .collect();
        assert_eq!(amounts, vec![d(share), d(share), d(last)], "{currency}");
    }
    Ok(())
}

/// A schedule whose first month went out at two places, before the books'
/// places were read, still adds up: the posted month stays as it is and the
/// last one takes what is left.
#[tokio::test]
async fn a_schedule_begun_at_two_places_still_adds_up() -> Result<()> {
    let ctx = ready_in("JPY").await?;
    let made = deferral::add(&ctx, spread("expense", "770", "1000", "2026-01", 3)).await?;
    let entry = ledger::add_simple_entry(
        &ctx,
        xlarge_module_accounting::model::SimpleEntry {
            day: Some("2026-01-01".into()),
            description: "January, as it was posted".into(),
            debit_account: "770".into(),
            credit_account: "180".into(),
            amount: d("333.33"),
            partner: None,
        },
    )
    .await?
    .id;
    ctx.handle()
        .conn()
        .query(
            "CREATE deferral_slice SET deferral = type::record('deferral', $deferral),
                 period = '2026-01', amount = 333.33dec,
                 entry = type::record('journal_entry', $entry)",
        )
        .bind(("deferral", made.id.clone()))
        .bind(("entry", entry))
        .await?
        .check()?;
    deferral::recognize(
        &ctx,
        RecognizeAsk {
            day: "2026-03-31".into(),
        },
    )
    .await?;
    let mut response = ctx
        .handle()
        .conn()
        .query("RETURN <string> math::sum((SELECT VALUE amount FROM deferral_slice))")
        .await?;
    let total: Option<String> = response.take(0)?;
    assert_eq!(d(&total.expect("a total").replace("dec", "")), d("1000"));
    Ok(())
}
