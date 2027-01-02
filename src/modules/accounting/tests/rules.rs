//! Every rule the ledger promises (spec 027), with a test that tries to break
//! it — through its functions and straight to the table.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::{
    Closing, ExceptionGrant, LedgerKind, NewEntry, NewLine, Reopening, Reversing, SealAsk,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    accountant: Ctx,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    ready_in("Europe/Istanbul").await
}

async fn ready_in(timezone: &str) -> Result<World> {
    let db = Db::in_memory().await?;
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("books@example.com", Role::Accountant),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Ayse Kaya", "kind": "customer" }))
            .expect("a customer"),
    )
    .await?
    .id;
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    let accountant = acting_as(&db, &handle, "books@example.com").await?;
    Ok(World {
        db,
        handle,
        owner,
        accountant,
        customer,
    })
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn line(account: &str, debit: Option<&str>, credit: Option<&str>) -> NewLine {
    NewLine {
        account: account.into(),
        partner: None,
        debit: debit.map(d),
        credit: credit.map(d),
        note: None,
    }
}

fn an_entry(day: &str, lines: Vec<NewLine>) -> NewEntry {
    NewEntry {
        year_end: None,
        day: Some(day.into()),
        description: "Opening cash".into(),
        lines,
    }
}

/// Sown again, the chart is the same: nothing added, nothing changed.
// invariant 443
// invariant 447
#[tokio::test]
async fn the_chart_is_sown_once_and_has_what_postings_need() -> Result<()> {
    let world = ready().await?;
    let before = ledger::accounts(
        &world.handle,
        xlarge_platform::page::Page {
            limit: Some(200),
            ..Default::default()
        },
        Default::default(),
    )
    .await?
    .rows
    .len();
    assert_eq!(
        ledger::seed(&world.handle).await?,
        0,
        "nothing added the second time"
    );
    let after = ledger::accounts(
        &world.handle,
        xlarge_platform::page::Page {
            limit: Some(200),
            ..Default::default()
        },
        Default::default(),
    )
    .await?
    .rows
    .len();
    assert_eq!(before, after);
    for code in [
        "100", "102", "103", "120", "153", "191", "197", "320", "373", "391", "397", "600", "601",
        "610", "689",
    ] {
        assert!(
            ledger::by_code(&world.handle, code).await?.is_some(),
            "{code}"
        );
    }
    Ok(())
}

/// A tax rate names its ledger account, from its side, once the ledger is
/// granted (209, 210).
// invariant 209
// invariant 210
#[tokio::test]
async fn a_tax_rate_names_its_vat_account() -> Result<()> {
    let world = ready().await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT code, accounting_account AS account FROM tax ORDER BY code")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert!(!rows.is_empty());
    for row in rows {
        let code = row["code"].as_str().expect("a code");
        let expected = if code.ends_with('A') { "191" } else { "391" };
        assert_eq!(row["account"], expected, "{code}");
    }
    // Without the ledger, there is no such field to read.
    let bare = Db::in_memory().await?;
    let handle = bare.tenant(&TenantId::parse("bare")?).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE accounting_account FROM tax")
        .await
        .map_err(AppError::from)?;
    let none: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    assert!(none.iter().all(Option::is_none), "{none:?}");
    Ok(())
}

/// An entry is balanced, each line one side, never negative; it is written
/// whole and never changed or deleted afterwards — by its function or straight
/// to the table.
// invariant 422
// invariant 426
// invariant 444
// invariant 459
#[tokio::test]
async fn an_entry_is_balanced_whole_and_never_changed() -> Result<()> {
    let world = ready().await?;
    for (lines, code) in [
        (
            vec![
                line("100", Some("100"), None),
                line("500", None, Some("90")),
            ],
            "accounting.unbalanced",
        ),
        (
            vec![
                line("100", Some("100"), Some("100")),
                line("500", None, Some("100")),
            ],
            "accounting.one_side_a_line",
        ),
        (
            vec![line("100", Some("-5"), None), line("500", None, Some("-5"))],
            "accounting.amount_below_zero",
        ),
        (
            vec![line("100", Some("100"), None)],
            "accounting.entry_needs_two_lines",
        ),
        (
            vec![line("999", Some("1"), None), line("500", None, Some("1"))],
            "accounting.no_such_account",
        ),
    ] {
        let err = ledger::add_entry(&world.accountant, an_entry("2026-10-01", lines))
            .await
            .expect_err(code);
        assert_eq!(err.code, code);
    }
    let mut response = world
        .handle
        .conn()
        .query("SELECT count() AS n FROM journal_entry GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert!(
        counted.as_ref().is_none_or(|row| row["n"] == 0),
        "nothing was written: {counted:?}"
    );

    // Straight to the table: unbalanced, both sides, negative.
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("100")
        .id;
    let capital = ledger::by_code(&world.handle, "500")
        .await?
        .expect("500")
        .id;
    for (lines, code) in [
        (
            serde_json::json!([{ "account": cash, "debit": "10", "credit": "0" },
                               { "account": capital, "debit": "0", "credit": "9" }]),
            "accounting.unbalanced",
        ),
        (
            serde_json::json!([{ "account": cash, "debit": "10", "credit": "10" },
                               { "account": capital, "debit": "0", "credit": "0" }]),
            "accounting.one_side_a_line",
        ),
        (
            serde_json::json!([{ "account": cash, "debit": "-10", "credit": "0" },
                               { "account": capital, "debit": "0", "credit": "-10" }]),
            "accounting.amount_below_zero",
        ),
    ] {
        let err = world
            .handle
            .conn()
            .query(
                "CREATE journal_entry SET number = 'X-1', day = '2026-10-01', period = '2026-10',
                     description = 'straight', source = 'manual',
                     lines = array::map($lines, |$l| {
                         account: type::record('account', $l.account),
                         debit: <decimal> $l.debit, credit: <decimal> $l.credit
                     }), created_by = 'nobody'",
            )
            .bind(("lines", lines))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)
            .expect_err(code);
        assert_eq!(err.code, code);
    }

    let written = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-10-01",
            vec![
                line("100", Some("1000"), None),
                line("500", None, Some("1000")),
            ],
        ),
    )
    .await?;
    assert!(
        written.number.starts_with("YEV-2026-"),
        "{}",
        written.number
    );
    assert_eq!((written.debit, written.credit), (d("1000"), d("1000")));
    assert_eq!(written.lines.len(), 2);
    // Every field is written once: a change is refused before anything moves.
    let changed = world
        .handle
        .conn()
        .query("UPDATE type::record('journal_entry', $id) SET description = 'changed'")
        .bind(("id", written.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from);
    assert!(changed.is_err(), "an entry changed");
    assert_eq!(
        ledger::entry(&world.handle, &written.id).await?.description,
        "Opening cash"
    );
    let err = world
        .handle
        .conn()
        .query("DELETE type::record('journal_entry', $id)")
        .bind(("id", written.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("an entry deleted");
    assert_eq!(err.code, "accounting.entry_is_kept");
    Ok(())
}

/// The only correction is a reversal: every line mirrored, once.
#[tokio::test]
async fn a_reversal_mirrors_its_entry_once() -> Result<()> {
    let world = ready().await?;
    let mut sold = line("120", Some("1200"), None);
    sold.partner = Some(world.customer.clone());
    let written = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-10-02",
            vec![
                sold,
                line("600", None, Some("1000")),
                line("391", None, Some("200")),
            ],
        ),
    )
    .await?;
    let reversed = ledger::reverse(
        &world.accountant,
        Reversing {
            id: written.id.clone(),
            day: Some("2026-10-03".into()),
            reason: Some("Entered twice".into()),
        },
    )
    .await?;
    assert_eq!(reversed.source, "reversal");
    assert_eq!(reversed.reverses.as_deref(), Some(written.number.as_str()));
    assert_eq!(reversed.lines[0].account, "120");
    assert_eq!(
        (reversed.lines[0].debit, reversed.lines[0].credit),
        (d("0"), d("1200"))
    );
    assert_eq!(
        reversed.lines[0].partner.as_deref(),
        Some(world.customer.as_str())
    );
    assert_eq!(
        ledger::entry(&world.handle, &written.id)
            .await?
            .reversed_by
            .as_deref(),
        Some(reversed.number.as_str())
    );
    let err = ledger::reverse(
        &world.accountant,
        Reversing {
            id: written.id.clone(),
            day: None,
            reason: None,
        },
    )
    .await
    .expect_err("reversed twice");
    assert_eq!(err.code, "accounting.already_reversed");
    Ok(())
}

/// A closed month takes nothing, whoever writes it; only the owner closes and
/// reopens one, and reopening takes a reason.
#[tokio::test]
async fn nothing_is_posted_into_a_closed_month() -> Result<()> {
    let world = ready().await?;
    let err = ledger::close(
        &world.accountant,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await
    .expect_err("the accountant does not close a month");
    assert_eq!(err.code, "accounting.the_owner_closes");
    let closed = ledger::close(
        &world.owner,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    assert_eq!(closed.state, "closed");
    let err = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-09-30",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await
    .expect_err("a closed month");
    assert_eq!(err.code, "accounting.period_closed");
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("100")
        .id;
    let capital = ledger::by_code(&world.handle, "500")
        .await?
        .expect("500")
        .id;
    let err = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry SET number = 'X-2', day = '2026-09-30', period = '2026-09',
                 description = 'straight', source = 'manual',
                 lines = [{ account: type::record('account', $cash), debit: 5dec, credit: 0dec },
                          { account: type::record('account', $capital), debit: 0dec, credit: 5dec }],
                 created_by = 'nobody'",
        )
        .bind(("cash", cash))
        .bind(("capital", capital))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("straight into a closed month");
    assert_eq!(err.code, "accounting.period_closed");

    let err = ledger::reopen(
        &world.owner,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "  ".into(),
        },
    )
    .await
    .expect_err("no reason");
    assert_eq!(err.code, "accounting.reopen_needs_a_reason");
    let reopened = ledger::reopen(
        &world.owner,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "A missed invoice".into(),
        },
    )
    .await?;
    assert_eq!(reopened.state, "open");
    ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-09-30",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await?;
    let _ = &world.db;
    Ok(())
}

/// A posting and the close of its month, written at once, do not both pass:
/// a close that commits while the posting's transaction is still open makes
/// the posting run again, see the month closed, and be refused. Without the
/// month's key row both land, and the closed month holds an entry nobody saw
/// it take (ADR 0014, the write-skew rule; spec 071).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_posting_does_not_slip_into_the_month_closed_beside_it() -> Result<()> {
    for round in 0..20 {
        let world = ready().await?;
        let cash = ledger::by_code(&world.handle, "100")
            .await?
            .expect("100")
            .id;
        let capital = ledger::by_code(&world.handle, "500")
            .await?
            .expect("500")
            .id;
        // The posting reads first and commits last; the close is written and
        // committed while the posting's transaction is still open.
        let posting = format!(
            "CREATE journal_entry SET number = 'R-{round}', day = '2026-09-30', period = '2026-09',
                 description = 'race', source = 'manual',
                 lines = [{{ account: type::record('account', '{cash}'), debit: 5dec, credit: 0dec }},
                          {{ account: type::record('account', '{capital}'), debit: 0dec, credit: 5dec }}],
                 created_by = 'nobody';
             SLEEP 150ms;"
        );
        let close = "SLEEP 20ms;
             UPSERT type::record('fiscal_period', '2026-09') SET state = 'closed',
                 closed_at = time::now(), closed_by = 'owner', version = (version ?? 0) + 1;"
            .to_string();
        let mut tasks = Vec::new();
        for body in [posting, close] {
            let own = world.handle.own_session().await?;
            tasks.push(tokio::spawn(async move {
                own.guarded(body).run().await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        assert_eq!(
            outcomes,
            vec![Err("accounting.period_closed".to_string()), Ok(())],
            "round {round}"
        );
    }
    Ok(())
}

fn sided(
    account: &str,
    partner: Option<&str>,
    debit: Option<&str>,
    credit: Option<&str>,
) -> NewLine {
    NewLine {
        account: account.into(),
        partner: partner.map(str::to_string),
        debit: debit.map(d),
        credit: credit.map(d),
        note: None,
    }
}

/// What suppliers are owed is the credit balances on 32, read from the journal.
/// A receipt's credit is in the total. A payment's debit brings it down. A
/// supplier the workspace does not owe is not counted (spec 142).
#[tokio::test]
async fn the_dashboard_payables_are_what_the_journal_owes_suppliers() -> Result<()> {
    use xlarge_module_accounting::statements;
    let world = ready().await?;
    let day = world.accountant.today().to_string();
    let supplier = |name: &str| {
        let handle = world.handle.clone();
        let name = name.to_string();
        async move {
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(serde_json::json!({ "name": name, "kind": "supplier" }))
                    .expect("a supplier"),
            )
            .await
            .map(|made| made.id)
        }
    };
    let reagent = supplier("Reagent Co").await?;
    let mills = supplier("Other Mills").await?;
    let overpaid = supplier("Overpaid Co").await?;
    // A receipt: goods to 153, the supplier credited on 320.
    ledger::add_entry(
        &world.accountant,
        an_entry(
            &day,
            vec![
                sided("153", None, Some("1000"), None),
                sided("320", Some(&reagent), None, Some("1000")),
            ],
        ),
    )
    .await?;
    ledger::add_entry(
        &world.accountant,
        an_entry(
            &day,
            vec![
                sided("153", None, Some("200"), None),
                sided("320", Some(&mills), None, Some("200")),
            ],
        ),
    )
    .await?;
    let owed = statements::payables(&world.accountant).await?;
    assert_eq!((owed.total, owed.partners), (d("1200"), 2));
    // Paid them more than is owed: not in the total.
    ledger::add_entry(
        &world.accountant,
        an_entry(
            &day,
            vec![
                sided("320", Some(&overpaid), Some("50"), None),
                sided("100", None, None, Some("50")),
            ],
        ),
    )
    .await?;
    let owed = statements::payables(&world.accountant).await?;
    assert_eq!((owed.total, owed.partners), (d("1200"), 2));
    // A payment debits 320 and brings the total down.
    ledger::add_entry(
        &world.accountant,
        an_entry(
            &day,
            vec![
                sided("320", Some(&reagent), Some("400"), None),
                sided("100", None, None, Some("400")),
            ],
        ),
    )
    .await?;
    let owed = statements::payables(&world.accountant).await?;
    assert_eq!((owed.total, owed.partners), (d("800"), 2));
    Ok(())
}

#[derive(Deserialize, SurrealValue)]
struct SealBits {
    number: String,
    day: String,
    description: String,
    seal: String,
    seal_previous: String,
}

/// Each posted entry is chained to the previous seal. An unsealed entry after
/// the first seal breaks the report. A posted row still cannot be changed.
#[tokio::test]
async fn a_posted_entry_is_sealed_to_the_one_before_it() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-11-02",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await?;
    let second = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-11-03",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT number, day, description, seal, seal_previous
             FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK' ORDER BY number",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SealBits> = response.take(0).map_err(AppError::from)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].number, first.number);
    assert_eq!(rows[0].seal_previous, "");
    assert_eq!(
        rows[0].seal,
        ledger::seal_digest(
            "",
            &rows[0].number,
            &rows[0].day,
            "general",
            "5",
            &rows[0].description
        )
    );
    assert_eq!(rows[1].number, second.number);
    assert_eq!(rows[1].seal_previous, rows[0].seal);
    assert_eq!(
        rows[1].seal,
        ledger::seal_digest(
            &rows[0].seal,
            &rows[1].number,
            &rows[1].day,
            "general",
            "5",
            &rows[1].description
        )
    );
    let report = ledger::check_seal(
        &world.accountant,
        SealAsk {
            journal: "general".into(),
        },
    )
    .await?;
    assert!(report.ok);
    assert_eq!(report.checked, 2);

    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("100")
        .id;
    let capital = ledger::by_code(&world.handle, "500")
        .await?
        .expect("500")
        .id;
    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry SET number = 'YEV-2026-999999', day = '2026-11-04',
                 period = '2026-11', description = 'unsealed', source = 'manual',
                 journal = 'general',
                 lines = [{ account: type::record('account', $cash), debit: 5dec, credit: 0dec },
                          { account: type::record('account', $capital), debit: 0dec, credit: 5dec }],
                 created_by = 'nobody'",
        )
        .bind(("cash", cash))
        .bind(("capital", capital))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let report = ledger::check_seal(
        &world.accountant,
        SealAsk {
            journal: "general".into(),
        },
    )
    .await?;
    assert!(!report.ok);
    assert_eq!(report.broken.as_deref(), Some("YEV-2026-999999"));
    assert_eq!(report.checked, 2);

    let err = world
        .handle
        .conn()
        .query("DELETE journal_entry WHERE number = $number")
        .bind(("number", first.number))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a posted entry stays");
    assert_eq!(err.code, "accounting.entry_is_kept");
    Ok(())
}

fn late_grant(day: &str, ledger: LedgerKind) -> ExceptionGrant {
    ExceptionGrant {
        period: "2026-02".into(),
        ledger,
        person: "books@example.com".into(),
        until: day.into(),
        reason: "The books were late".into(),
    }
}

async fn with_both_grants(zone: &str, day: &str, before: &str) -> Result<World> {
    let world = ready_in(zone).await?;
    world
        .db
        .set_clock(Clock::fixed(before).expect("before midnight"));
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-02".into(),
        },
    )
    .await?;
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        let granted = ledger::grant_exception(&world.owner, late_grant(day, ledger)).await?;
        assert_eq!(granted.until_on, day);
    }
    Ok(world)
}

fn late_entry() -> NewEntry {
    an_entry(
        "2026-02-15",
        vec![line("100", Some("5"), None), line("500", None, Some("5"))],
    )
}

#[tokio::test]
async fn a_journal_retry_after_midnight_cannot_use_yesterdays_grants() -> Result<()> {
    let world = with_both_grants("Europe/Istanbul", "2026-12-10", "2026-12-10T20:59:59Z").await?;
    let after = Clock::fixed("2026-12-10T21:00:01Z").expect("after midnight");
    let err = xlarge_platform::db::conflict_once(
        &world.db,
        "CREATE type::record('journal_entry'",
        after.clone(),
        ledger::add_entry(&world.accountant, late_entry()),
    )
    .await
    .expect_err("the retry must see the expired grants");
    assert_eq!(world.handle.now(), after.now());
    assert_eq!(err.code, "accounting.period_closed");
    let ledgers: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE ledger FROM journal_entry")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(ledgers.is_empty(), "unexpected journal rows in {ledgers:?}");
    Ok(())
}

async fn check_exception_end(zone: &str, day: &str, before: &str, after: &str) -> Result<()> {
    let world = with_both_grants(zone, day, before).await?;
    ledger::add_entry(&world.accountant, late_entry()).await?;

    world
        .db
        .set_clock(Clock::fixed(after).expect("exception expired"));
    let err = ledger::add_entry(&world.accountant, late_entry())
        .await
        .expect_err("closed again");
    assert_eq!(err.code, "accounting.period_closed");
    let err = ledger::grant_exception(&world.owner, late_grant(day, LedgerKind::VUK))
        .await
        .expect_err("the chosen day has ended");
    assert_eq!(err.code, "accounting.exception_until_passed");
    Ok(())
}

#[tokio::test]
async fn lock_exception_ends_at_istanbul_midnight() -> Result<()> {
    check_exception_end(
        "Europe/Istanbul",
        "2026-12-10",
        "2026-12-10T20:30:00Z",
        "2026-12-10T21:30:00Z",
    )
    .await
}

#[tokio::test]
async fn lock_exception_ends_at_berlin_midnight_after_the_spring_clock_change() -> Result<()> {
    // This 23-hour day starts in CET and ends in CEST.
    check_exception_end(
        "Europe/Berlin",
        "2026-03-29",
        "2026-03-29T21:59:59Z",
        "2026-03-29T22:00:00Z",
    )
    .await
}

#[tokio::test]
async fn lock_exception_ends_at_berlin_midnight_after_the_autumn_clock_change() -> Result<()> {
    // This 25-hour day starts in CEST and ends in CET.
    check_exception_end(
        "Europe/Berlin",
        "2026-10-25",
        "2026-10-25T22:59:59Z",
        "2026-10-25T23:00:00Z",
    )
    .await
}

#[tokio::test]
async fn lock_exception_ends_at_berlin_midnight_before_the_autumn_clock_change() -> Result<()> {
    // The day before the change still ends in CEST, at 00:00 CEST.
    check_exception_end(
        "Europe/Berlin",
        "2026-10-24",
        "2026-10-24T21:59:59Z",
        "2026-10-24T22:00:00Z",
    )
    .await
}

/// Writes one entry into the closed 2026-02 straight to the table, stamped
/// with `created_at`, the way a writer that copies the instant would.
async fn write_backdated(conn: &Handle, by: &str, created_at: &str) -> Result<()> {
    conn.conn()
        .query(
            "LET $cash = (SELECT VALUE id FROM account WHERE code = '100')[0];
             LET $equity = (SELECT VALUE id FROM account WHERE code = '500')[0];
             CREATE journal_entry SET number = 'BACKDATED-' + $created_at, day = '2026-02-15',
                 period = '2026-02', description = 'Copied entry', source = 'manual',
                 journal = 'general', company = type::record('company', 'the'),
                 lines = [
                     { account: $cash, debit: 5dec, credit: 0dec },
                     { account: $equity, debit: 0dec, credit: 5dec }
                 ],
                 created_by = $by, created_at = <datetime> $created_at;",
        )
        .bind(("by", by.to_owned()))
        .bind(("created_at", created_at.to_owned()))
        .await
        .and_then(|response| response.check())
        .map(|_| ())
        .map_err(AppError::from)
}

#[tokio::test]
async fn a_clock_step_back_during_a_live_grant_still_posts() -> Result<()> {
    let world = with_both_grants("Europe/Istanbul", "2026-12-10", "2026-12-10T10:00:05Z").await?;
    ledger::add_entry(&world.accountant, late_entry()).await?;
    world
        .db
        .set_clock(Clock::fixed("2026-12-10T10:00:04Z").expect("one second earlier"));
    ledger::add_entry(&world.accountant, late_entry()).await?;
    Ok(())
}

#[tokio::test]
async fn two_writers_can_commit_in_reverse_stamp_order_during_a_grant() -> Result<()> {
    let world = with_both_grants("Europe/Istanbul", "2026-12-10", "2026-12-10T10:00:04Z").await?;
    let first = world.handle.own_session().await?;
    let second = world.handle.own_session().await?;
    let by = &world.accountant.principal().user;
    // Hold the first writer after stamping, without relying on a sleep.
    let earlier = first.now().to_rfc3339();
    let pending = write_backdated(&first, by, &earlier);
    world
        .db
        .set_clock(Clock::fixed("2026-12-10T10:00:05Z").expect("a second later"));
    write_backdated(&second, by, &second.now().to_rfc3339()).await?;
    pending.await?;
    let rows: Vec<String> = first
        .conn()
        .query("SELECT VALUE <string> created_at FROM journal_entry ORDER BY created_at")
        .await?
        .take(0)?;
    assert_eq!(rows, ["2026-12-10T10:00:04Z", "2026-12-10T10:00:05Z"]);
    Ok(())
}

#[tokio::test]
async fn the_newest_journal_instant_is_a_point_read() -> Result<()> {
    let world = ready().await?;
    // Explain the actual lookup in the event, including its bound key.
    let lookup = xlarge_module_accounting::SCHEMA
        .split_once("LET $newest = (")
        .expect("journal lookup")
        .1
        .split_once(")[0];")
        .expect("one instant")
        .0;
    let plan: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(format!("{lookup} EXPLAIN"))
        .bind(("scope", vec!["the", "VUK", "general"]))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let plan = serde_json::json!(plan).to_string();
    assert!(
        !plan.contains("TableScan")
            && plan.contains("type::record('journal_watermark', ['the', 'VUK', 'general'])"),
        "{plan}"
    );
    Ok(())
}

/// A month closed, a grant for one person that ended at Istanbul midnight
/// (2026-12-10T21:00Z), and the clock moved past it. Returns who the
/// accountant's entries are written by.
async fn an_expired_grant(world: &World) -> Result<String> {
    world
        .db
        .set_clock(Clock::fixed("2026-12-10T10:00:00Z").expect("a morning"));
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-02".into(),
        },
    )
    .await?;
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        ledger::grant_exception(
            &world.owner,
            ExceptionGrant {
                period: "2026-02".into(),
                ledger,
                person: "books@example.com".into(),
                until: "2026-12-10".into(),
                reason: "The books were late".into(),
            },
        )
        .await?;
    }
    let posted = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-02-15",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await?;
    world
        .db
        .set_clock(Clock::fixed("2026-12-11T09:00:00Z").expect("the next morning"));
    // The general journal moves on in an open month after the grant ran out.
    ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-12-11",
            vec![line("100", Some("7"), None), line("500", None, Some("7"))],
        ),
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE created_by FROM type::record('journal_entry', $id)")
        .bind(("id", posted.id.clone()))
        .await
        .map_err(AppError::from)?;
    let by: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(by.into_iter().next().expect("the entry's writer"))
}

/// A later entry in an open month already carried this journal past expiry.
#[tokio::test]
async fn a_closed_month_refuses_a_backdated_editor_write() -> Result<()> {
    let world = ready().await?;
    let by = an_expired_grant(&world).await?;
    let err = write_backdated(&world.handle, &by, "2026-12-10T12:00:00Z")
        .await
        .expect_err("backdated before the journal's newest entry");
    assert_eq!(err.code, "accounting.period_closed");
    Ok(())
}

/// A company record session that writes its own backdated `created_at` is
/// judged at the database's own time, and refused.
#[tokio::test]
async fn a_closed_month_refuses_a_backdated_record_session_write() -> Result<()> {
    let world = ready().await?;
    let by = an_expired_grant(&world).await?;
    let session = world.accountant.handle().company_read();
    let mut response = session
        .conn()
        .query("RETURN $auth != NONE")
        .await
        .map_err(AppError::from)?;
    let signed_in: Option<bool> = response.take(0).map_err(AppError::from)?;
    assert_eq!(signed_in, Some(true), "the write runs on a record session");
    let err = write_backdated(&session, &by, "2026-12-10T12:00:00Z")
        .await
        .expect_err("a record session cannot backdate");
    assert_eq!(err.code, "accounting.period_closed");
    Ok(())
}

/// A closed month takes an entry only for the person the owner named, until
/// the date, and the grant itself is kept.
#[tokio::test]
async fn a_lock_exception_lets_one_person_post_into_a_closed_month() -> Result<()> {
    let world = ready().await?;
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-08".into(),
        },
    )
    .await?;
    let err = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-08-15",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await
    .expect_err("closed");
    assert_eq!(err.code, "accounting.period_closed");

    let err = ledger::grant_exception(
        &world.accountant,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::VUK,
            person: "books@example.com".into(),
            until: "2099-01-01".into(),
            reason: "The books were late".into(),
        },
    )
    .await
    .expect_err("not the owner");
    assert_eq!(err.code, "accounting.the_owner_grants");

    let err = ledger::grant_exception(
        &world.owner,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::VUK,
            person: "books@example.com".into(),
            until: "2020-01-01".into(),
            reason: "Too late".into(),
        },
    )
    .await
    .expect_err("a past date");
    assert_eq!(err.code, "accounting.exception_until_passed");

    let granted = ledger::grant_exception(
        &world.owner,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::VUK,
            person: "books@example.com".into(),
            until: "2099-01-01".into(),
            reason: "The books were late".into(),
        },
    )
    .await?;
    assert_eq!(granted.period, "2026-08");
    assert_eq!(granted.until_on, "2099-01-01");
    assert_eq!(granted.person, "books@example.com");

    let err = ledger::grant_exception(
        &world.owner,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::VUK,
            person: "books@example.com".into(),
            until: "2099-06-01".into(),
            reason: "Again".into(),
        },
    )
    .await
    .expect_err("once");
    assert_eq!(err.code, "accounting.exception_already_granted");

    ledger::grant_exception(
        &world.owner,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::TfrsIfrs,
            person: "books@example.com".into(),
            until: "2099-01-01".into(),
            reason: "Both books were late".into(),
        },
    )
    .await?;

    let written = ledger::add_entry(
        &world.accountant,
        an_entry(
            "2026-08-15",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await?;
    assert_eq!(written.period, "2026-08");

    let err = ledger::add_entry(
        &world.owner,
        an_entry(
            "2026-08-16",
            vec![line("100", Some("5"), None), line("500", None, Some("5"))],
        ),
    )
    .await
    .expect_err("another person");
    assert_eq!(err.code, "accounting.period_closed");

    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("100")
        .id;
    let capital = ledger::by_code(&world.handle, "500")
        .await?
        .expect("500")
        .id;
    let err = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry SET number = 'X-8', day = '2026-08-20', period = '2026-08',
                 description = 'straight', source = 'manual',
                 lines = [{ account: type::record('account', $cash), debit: 5dec, credit: 0dec },
                          { account: type::record('account', $capital), debit: 0dec, credit: 5dec }],
                 created_by = 'nobody'",
        )
        .bind(("cash", cash))
        .bind(("capital", capital))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("nobody was not granted");
    assert_eq!(err.code, "accounting.period_closed");

    let err = world
        .handle
        .conn()
        .query("DELETE period_exception")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("the grant is kept");
    assert_eq!(err.code, "accounting.exception_is_kept");
    Ok(())
}
