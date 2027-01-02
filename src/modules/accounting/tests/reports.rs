//! Spec 204 round 4: every journal-driven report reads and labels one ledger,
//! and statutory output stays VUK.

use rust_decimal::Decimal;
use xlarge_module_accounting::analytic::{self, ReportQuery};
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::{
    AdjustmentLine, LedgerKind, NewAdjustment, NewEntry, NewLine,
};
use xlarge_module_accounting::profit;
use xlarge_module_accounting::statements::{self, At, OfPartner, Range};
use xlarge_platform::clock::Period;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

pub(super) struct World {
    pub(super) handle: Handle,
    pub(super) ctx: Ctx,
}

pub(super) async fn ready() -> Result<World> {
    ready_in(None).await
}

async fn ready_in(base_currency: Option<String>) -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "accounting", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    ledger::seed(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok(World { handle, ctx })
}

fn d(amount: &str) -> Decimal {
    Decimal::from_str_exact(amount).expect("an amount")
}

fn line(account: &str, partner: Option<&str>, debit: &str, credit: &str) -> NewLine {
    NewLine {
        account: account.into(),
        partner: partner.map(str::to_string),
        debit: (!debit.is_empty()).then(|| d(debit)),
        credit: (!credit.is_empty()).then(|| d(credit)),
        note: None,
    }
}

fn adjustment_line(
    account: &str,
    partner: Option<&str>,
    debit_minor: Option<i64>,
    credit_minor: Option<i64>,
) -> AdjustmentLine {
    AdjustmentLine {
        account: account.into(),
        partner: partner.map(str::to_string),
        debit_minor,
        credit_minor,
        note: None,
    }
}

fn days() -> Range {
    Range {
        from: Some("2026-09-01".into()),
        to: Some("2026-09-30".into()),
        ..Range::default()
    }
}

fn json<T: serde::Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).expect("report JSON")
}

fn printed_ledger(printed: &serde_json::Value) -> &str {
    printed["heading"]
        .as_array()
        .and_then(|rows| rows.last())
        .and_then(|row| row.get("value"))
        .and_then(|value| value.as_str())
        .expect("the report's ledger label")
}

#[tokio::test]
async fn every_report_reads_and_labels_one_ledger() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE partner:customer SET code = 'C1', name = 'Ledger Customer', kind = 'customer';",
        )
        .await?
        .check()?;

    let base = ledger::add_entry(
        &world.ctx,
        NewEntry {
            year_end: None,
            day: Some("2026-09-10".into()),
            description: "Invoice base".into(),
            lines: vec![
                line("120", Some("customer"), "10.00", ""),
                line("600", None, "", "10.00"),
            ],
        },
    )
    .await?;

    // A TFRS-only reclassification and a VUK-only reversal of the same base.
    ledger::adjust(
        &world.ctx,
        NewAdjustment {
            id: base.id.clone(),
            ledger: LedgerKind::TfrsIfrs,
            key: "tfrs-one".into(),
            day: Some("2026-09-11".into()),
            reason: "TFRS reclassification".into(),
            lines: vec![
                adjustment_line("600", None, Some(200), None),
                adjustment_line("120", Some("customer"), None, Some(200)),
            ],
        },
    )
    .await?;
    ledger::adjust(
        &world.ctx,
        NewAdjustment {
            id: base.id.clone(),
            ledger: LedgerKind::VUK,
            key: "vuk-one".into(),
            day: Some("2026-09-11".into()),
            reason: "VUK correction".into(),
            lines: vec![
                adjustment_line("600", None, Some(100), None),
                adjustment_line("120", Some("customer"), None, Some(100)),
            ],
        },
    )
    .await?;

    let vuk = statements::trial_balance(
        &world.ctx,
        Range {
            ledger: LedgerKind::VUK,
            ..days()
        },
    )
    .await?;
    let tfrs = statements::trial_balance(
        &world.ctx,
        Range {
            ledger: LedgerKind::TfrsIfrs,
            ..days()
        },
    )
    .await?;
    assert_eq!(vuk.ledger, LedgerKind::VUK);
    assert_eq!(tfrs.ledger, LedgerKind::TfrsIfrs);
    let default_trial = statements::trial_balance(&world.ctx, days()).await?;
    assert_eq!(json(&default_trial), json(&vuk));
    let side = |report: &statements::TrialBalance, code: &str| {
        report
            .rows
            .iter()
            .find(|row| row.code == code && row.kind != "total")
            .map(|row| (row.debit, row.credit))
            .expect(code)
    };
    assert_eq!(side(&vuk, "600"), (d("1.00"), d("10.00")));
    assert_eq!(side(&tfrs, "600"), (d("2.00"), d("10.00")));
    assert_eq!(side(&vuk, "120"), (d("10.00"), d("1.00")));
    assert_eq!(side(&tfrs, "120"), (d("10.00"), d("2.00")));
    assert_eq!(printed_ledger(&vuk.printed), "VUK");
    assert_eq!(printed_ledger(&tfrs.printed), "TFRS/IFRS");

    let vuk_income = statements::income_statement(
        &world.ctx,
        Range {
            ledger: LedgerKind::VUK,
            ..days()
        },
    )
    .await?;
    let tfrs_income = statements::income_statement(
        &world.ctx,
        Range {
            ledger: LedgerKind::TfrsIfrs,
            ..days()
        },
    )
    .await?;
    assert_eq!((vuk_income.net, tfrs_income.net), (d("9.00"), d("8.00")));
    assert_eq!(vuk_income.ledger, LedgerKind::VUK);
    assert_eq!(tfrs_income.ledger, LedgerKind::TfrsIfrs);
    assert_eq!(printed_ledger(&vuk_income.printed), "VUK");
    assert_eq!(printed_ledger(&tfrs_income.printed), "TFRS/IFRS");
    let default_income = statements::income_statement(&world.ctx, days()).await?;
    assert_eq!(json(&default_income), json(&vuk_income));

    let vuk_sheet = statements::balance_sheet(
        &world.ctx,
        At {
            company: None,
            first_month: None,
            at: Some("2026-09-30".into()),
            ledger: LedgerKind::VUK,
        },
    )
    .await?;
    let tfrs_sheet = statements::balance_sheet(
        &world.ctx,
        At {
            company: None,
            first_month: None,
            at: Some("2026-09-30".into()),
            ledger: LedgerKind::TfrsIfrs,
        },
    )
    .await?;
    assert_eq!(
        (vuk_sheet.assets, tfrs_sheet.assets),
        (d("9.00"), d("8.00"))
    );
    assert_eq!(vuk_sheet.ledger, LedgerKind::VUK);
    assert_eq!(tfrs_sheet.ledger, LedgerKind::TfrsIfrs);
    assert_eq!(printed_ledger(&vuk_sheet.printed), "VUK");
    assert_eq!(printed_ledger(&tfrs_sheet.printed), "TFRS/IFRS");
    let default_sheet = statements::balance_sheet(
        &world.ctx,
        At {
            at: Some("2026-09-30".into()),
            ..At::default()
        },
    )
    .await?;
    assert_eq!(json(&default_sheet), json(&vuk_sheet));

    let vuk_partner = statements::partner_statement(
        &world.ctx,
        OfPartner {
            id: Some("customer".into()),
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ledger: LedgerKind::VUK,
        },
    )
    .await?;
    let tfrs_partner = statements::partner_statement(
        &world.ctx,
        OfPartner {
            id: Some("customer".into()),
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ledger: LedgerKind::TfrsIfrs,
        },
    )
    .await?;
    assert_eq!(
        (vuk_partner.closing, tfrs_partner.closing),
        (d("9.00"), d("8.00"))
    );
    assert_eq!(vuk_partner.ledger, LedgerKind::VUK);
    assert_eq!(tfrs_partner.ledger, LedgerKind::TfrsIfrs);
    assert_eq!(printed_ledger(&vuk_partner.printed), "VUK");
    assert_eq!(printed_ledger(&tfrs_partner.printed), "TFRS/IFRS");
    let default_partner = statements::partner_statement(
        &world.ctx,
        OfPartner {
            id: Some("customer".into()),
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ..OfPartner::default()
        },
    )
    .await?;
    assert_eq!(json(&default_partner), json(&vuk_partner));

    let period = Period::asked(
        "between",
        Some("2026-09-01"),
        Some("2026-09-30"),
        world.ctx.today().date,
    )?;
    let vuk_profit = profit::profitability_in(&world.ctx, period.clone(), LedgerKind::VUK).await?;
    let tfrs_profit =
        profit::profitability_in(&world.ctx, period.clone(), LedgerKind::TfrsIfrs).await?;
    assert_eq!(
        (vuk_profit.revenue, tfrs_profit.revenue),
        (d("9.00"), d("8.00"))
    );
    assert_eq!(vuk_profit.ledger, LedgerKind::VUK);
    assert_eq!(tfrs_profit.ledger, LedgerKind::TfrsIfrs);
    let default_profit = profit::profitability(&world.ctx, period.clone()).await?;
    assert_eq!(json(&default_profit), json(&vuk_profit));

    // The journal lists one ledger, and its rows open in that same ledger.
    let vuk_page =
        ledger::entries_page_in_ledger(&world.handle, Page::default(), LedgerKind::VUK).await?;
    let default_page = ledger::entries(&world.handle, Page::default()).await?;
    assert_eq!(json(&default_page), json(&vuk_page));
    let tfrs_page =
        ledger::entries_page_in_ledger(&world.handle, Page::default(), LedgerKind::TfrsIfrs)
            .await?;
    assert_eq!(vuk_page.rows.len(), 2);
    assert_eq!(tfrs_page.rows.len(), 2);
    assert!(
        vuk_page
            .rows
            .iter()
            .all(|row| row.ledger == LedgerKind::VUK)
    );
    assert!(
        tfrs_page
            .rows
            .iter()
            .all(|row| row.ledger == LedgerKind::TfrsIfrs)
    );
    for row in &tfrs_page.rows {
        assert_eq!(
            ledger::entry(&world.handle, &row.id).await?.ledger,
            LedgerKind::TfrsIfrs
        );
    }

    // Statutory output is VUK even when a shared report query asks for TFRS.
    let statutory = statements::statutory_trial_balance(
        &world.ctx,
        Range {
            ledger: LedgerKind::TfrsIfrs,
            ..days()
        },
    )
    .await?;
    assert_eq!(statutory.ledger, LedgerKind::VUK);
    assert_eq!(statutory.debit, vuk.debit);
    assert_eq!(statutory.credit, vuk.credit);
    assert_eq!(printed_ledger(&statutory.printed), "VUK");
    assert_eq!(json(&statutory), json(&vuk));
    Ok(())
}

#[tokio::test]
async fn analytic_report_reads_one_ledger() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let income = ledger::by_code(&world.handle, "600")
        .await?
        .expect("income")
        .id;
    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:vuk_analytic SET ledger = 'VUK', number = 'AN-VUK-1',
                 day = '2026-09-20', period = '2026-09', description = 'VUK analytic',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 5dec, credit: 0dec,
                       analytic: [{ account: 'project', kurus: 500 }] },
                     { account: type::record('account', $income), debit: 0dec, credit: 5dec }
                 ], created_by = 'owner@example.com';
             CREATE journal_entry:tfrs_analytic SET ledger = 'TFRS_IFRS', number = 'AN-TFRS-1',
                 day = '2026-09-20', period = '2026-09', description = 'TFRS analytic',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 7dec, credit: 0dec,
                       analytic: [{ account: 'project', kurus: 700 }] },
                     { account: type::record('account', $income), debit: 0dec, credit: 7dec }
                 ], created_by = 'owner@example.com';",
        )
        .bind(("cash", cash))
        .bind(("income", income))
        .await?
        .check()?;

    let vuk = analytic::report(
        &world.ctx,
        ReportQuery {
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ledger: LedgerKind::VUK,
        },
    )
    .await?;
    let tfrs = analytic::report(
        &world.ctx,
        ReportQuery {
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ledger: LedgerKind::TfrsIfrs,
        },
    )
    .await?;
    assert_eq!(
        vuk.iter().map(|row| row.kurus).collect::<Vec<_>>(),
        vec![500]
    );
    assert_eq!(
        tfrs.iter().map(|row| row.kurus).collect::<Vec<_>>(),
        vec![700]
    );
    let default = analytic::report(
        &world.ctx,
        ReportQuery {
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ..ReportQuery::default()
        },
    )
    .await?;
    assert_eq!(
        default.iter().map(|row| row.kurus).collect::<Vec<_>>(),
        vuk.iter().map(|row| row.kurus).collect::<Vec<_>>()
    );

    let mut registry = Registry::new();
    registry.add(xlarge_module_accounting::actions::definitions())?;
    let through = registry
        .call(
            &world.ctx,
            "accounting.analytic_report",
            serde_json::json!({
                "from": "2026-09-01",
                "to": "2026-09-30",
                "ledger": "TFRS_IFRS"
            }),
        )
        .await?;
    assert_eq!(through["ledger"], "TFRS_IFRS");
    assert_eq!(through["rows"][0]["kurus"], 700);
    Ok(())
}

#[tokio::test]
async fn printed_totals_match_both_sides_of_the_journal_in_the_books_currency() -> Result<()> {
    for (currency, net, vat, total) in [
        ("TRY", "10.01", "2.09", "12.10"),
        ("JPY", "11", "2", "13"),
        ("KWD", "10.001", "2.002", "12.003"),
    ] {
        let world = ready_in(Some(currency.into())).await?;
        ledger::add_entry(
            &world.ctx,
            NewEntry {
                year_end: None,
                day: Some("2026-09-10".into()),
                description: "Cash sale".into(),
                lines: vec![
                    line("100", None, total, ""),
                    line("600", None, "", net),
                    line("391", None, "", vat),
                ],
            },
        )
        .await?;
        let report = statements::trial_balance(&world.ctx, days()).await?;
        assert_eq!(report.debit, d(net) + d(vat));
        assert_eq!(report.credit, report.debit);
        assert_eq!(report.printed["closing"][0]["value"], total);
        assert_eq!(report.printed["closing"][1]["value"], total);
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_keeps_the_sale_and_carries_its_result_once() -> Result<()> {
    let world = ready().await?;
    for (day, debit, credit, mark) in [
        ("2026-09-01", "100", "600", None),
        ("2026-12-31", "600", "500", Some("closing")),
        ("2026-12-31", "500", "100", Some("closing")),
        ("2027-01-01", "100", "500", Some("opening")),
    ] {
        let input = serde_json::from_value(serde_json::json!({
            "day":day,"description":"Year turn","yearEnd":mark,
            "debitAccount":debit,"creditAccount":credit,"amount":"10"
        }))
        .expect("test input");
        ledger::add_simple_entry(&world.ctx, input).await?;
    }
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        let range = Range {
            from: Some("2026-01-01".into()),
            to: Some("2026-12-31".into()),
            ledger,
        };
        assert_eq!(
            statements::trial_balance(&world.ctx, range.clone())
                .await?
                .debit,
            d("30")
        );
        let income = statements::income_statement(&world.ctx, range).await?;
        assert_eq!(income.net, d("10"));
        assert_eq!(income.excluded_count, 2);
        assert!(
            income
                .excluded
                .iter()
                .all(|e| e.year_end.as_deref() == Some("closing"))
        );
        for (day, current, prior) in [("2026-12-31", "10", "0"), ("2027-01-01", "0", "10")] {
            let sheet = statements::balance_sheet(
                &world.ctx,
                At {
                    company: None,
                    first_month: None,
                    at: Some(day.into()),
                    ledger,
                },
            )
            .await?;
            assert_eq!(
                (sheet.assets, sheet.sources, sheet.result),
                (d("10"), d("10"), d(current))
            );
            assert_eq!(sheet.prior_result, d(prior));
            // The sale stays in earnings. The carry adds no equity.
            assert_eq!(sheet.equity, d("0"));
            assert_eq!(
                sheet.excluded_count,
                if day == "2026-12-31" { 2 } else { 3 }
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_first_opening_is_cash() -> Result<()> {
    let world = ready().await?;
    let input=serde_json::from_value(serde_json::json!({"day":"2026-01-01","description":"Opening cash","yearEnd":"initial","debitAccount":"100","creditAccount":"500","amount":"50"})).expect("entry");
    ledger::add_simple_entry(&world.ctx, input).await?;
    let sheet = statements::balance_sheet(
        &world.ctx,
        At {
            company: None,
            first_month: None,
            at: Some("2026-12-31".into()),
            ledger: LedgerKind::VUK,
        },
    )
    .await?;
    assert_eq!((sheet.assets, sheet.sources), (d("50"), d("50")));
    Ok(())
}

#[tokio::test]
async fn year_turn_management_keeps_the_sale() -> Result<()> {
    let world = ready().await?;
    for (debit, credit, mark) in [("100", "600", None), ("600", "500", Some("closing"))] {
        let input=serde_json::from_value(serde_json::json!({"day":"2026-12-31","description":"Revenue","yearEnd":mark,"debitAccount":debit,"creditAccount":credit,"amount":"10"})).expect("entry");
        ledger::add_simple_entry(&world.ctx, input).await?;
    }
    let period = Period::asked(
        "between",
        Some("2026-01-01"),
        Some("2026-12-31"),
        "2027-01-05".parse().expect("day"),
    )?;
    let report = profit::profitability(&world.ctx, period.clone()).await?;
    let overview = profit::overview(&world.ctx, &period).await?;
    assert_eq!(report.revenue, d("10"));
    assert_eq!(overview["revenue"], serde_json::json!(d("10")));
    Ok(())
}

async fn turn(
    ctx: &Ctx,
    day: &str,
    debit: &str,
    credit: &str,
    amount: &str,
    mark: &str,
) -> Result<String> {
    let input=serde_json::from_value(serde_json::json!({"day":day,"description":"Year boundary","yearEnd":mark,"debitAccount":debit,"creditAccount":credit,"amount":amount})).expect("entry");
    Ok(ledger::add_simple_entry(ctx, input).await?.id)
}

async fn undo_turn(ctx: &Ctx, id: String, day: &str) -> Result<()> {
    ledger::reverse(
        ctx,
        xlarge_module_accounting::model::Reversing {
            id,
            day: Some(day.into()),
            reason: Some("Correction".into()),
        },
    )
    .await?;
    Ok(())
}

async fn check_turn(
    ctx: &Ctx,
    day: &str,
    cash: &str,
    current: &str,
    prior: &str,
    warn: bool,
) -> Result<()> {
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        let sheet = statements::balance_sheet(
            ctx,
            At {
                company: None,
                first_month: None,
                at: Some(day.into()),
                ledger,
            },
        )
        .await?;
        assert_eq!(
            (
                sheet.assets,
                sheet.sources,
                sheet.result,
                sheet.prior_result
            ),
            (d(cash), d(cash), d(current), d(prior)),
            "{day}"
        );
        assert_eq!(!sheet.differences.is_empty(), warn, "{day}");
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_june_and_same_day_closings() -> Result<()> {
    for close in ["2026-06-30", "2027-01-01"] {
        let world = ready().await?;
        let ctx = &world.ctx;
        let open = if close == "2026-06-30" {
            "2026-07-01"
        } else {
            "2027-01-01"
        };
        turn(ctx, "2026-02-01", "100", "500", "10", "initial").await?;
        turn(ctx, close, "500", "100", "10", "closing").await?;
        check_turn(ctx, close, "10", "0", "0", false).await?;
        turn(ctx, open, "100", "500", "10", "opening").await?;
        check_turn(ctx, open, "10", "0", "0", false).await?;
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_correct_first_opening() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    let first = turn(ctx, "2025-01-01", "100", "500", "50", "initial").await?;
    turn(ctx, "2025-12-31", "500", "100", "50", "closing").await?;
    turn(ctx, "2026-01-01", "100", "500", "50", "opening").await?;
    undo_turn(ctx, first, "2026-01-02").await?;
    turn(ctx, "2026-01-02", "100", "500", "60", "initial").await?;
    check_turn(ctx, "2025-12-31", "50", "0", "0", false).await?;
    check_turn(ctx, "2026-01-05", "60", "0", "0", false).await?;
    check_turn(ctx, "2026-01-02", "60", "0", "0", false).await
}

#[tokio::test]
async fn year_turn_three_years_of_carries_and_reclosings() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2025-01-01", "100", "500", "10", "initial").await?;
    for year in 2025..=2027 {
        let end = format!("{year}-12-31");
        let next = format!("{}-01-01", year + 1);
        turn(ctx, &next, "100", "500", "10", "opening").await?;
        check_turn(ctx, &next, "10", "0", "0", false).await?;
        let id = turn(ctx, &end, "500", "100", "10", "closing").await?;
        check_turn(ctx, &next, "10", "0", "0", false).await?;
        undo_turn(ctx, id, &next).await?;
        check_turn(ctx, &next, "10", "0", "0", false).await?;
        turn(ctx, &end, "500", "100", "10", "closing").await?;
        check_turn(ctx, &next, "10", "0", "0", false).await?;
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_overview_keeps_receivables() -> Result<()> {
    let world = ready().await?;
    turn(&world.ctx, "2026-01-01", "120", "500", "10", "initial").await?;
    turn(&world.ctx, "2026-12-31", "500", "120", "10", "closing").await?;
    let period = Period::asked(
        "between",
        Some("2026-01-01"),
        Some("2026-12-31"),
        "2027-01-05".parse().expect("day"),
    )?;
    assert_eq!(
        profit::overview(&world.ctx, &period).await?["owed"],
        serde_json::json!(d("10"))
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_new_year_close_transfers_last_years_profit() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-30", "100", "600", "10", "ordinary").await?;
    check_turn(ctx, "2026-12-31", "10", "10", "0", false).await?;
    turn(ctx, "2027-01-01", "600", "500", "10", "closing").await?;
    turn(ctx, "2027-01-01", "500", "100", "10", "closing").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await?;
    turn(ctx, "2027-01-01", "100", "500", "10", "opening").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await
}

#[tokio::test]
async fn year_turn_carry_before_split_close() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-30", "100", "600", "10", "ordinary").await?;
    turn(ctx, "2027-01-01", "100", "500", "10", "opening").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await?;
    turn(ctx, "2026-12-31", "600", "500", "10", "closing").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await?;
    turn(ctx, "2026-12-31", "500", "100", "10", "closing").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await
}

#[tokio::test]
async fn year_turn_june_year_includes_both_halves() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2025-11-01", "100", "600", "5", "ordinary").await?;
    turn(ctx, "2026-03-01", "100", "600", "10", "ordinary").await?;
    turn(ctx, "2026-06-30", "600", "590", "15", "closing").await?;
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        for (day, current, prior) in [("2026-06-30", "15", "0"), ("2026-07-01", "0", "15")] {
            let mut at: At =
                serde_json::from_value(serde_json::json!({"at":day,"firstMonth":"07"}))
                    .expect("filter");
            at.ledger = ledger;
            let sheet = statements::balance_sheet(ctx, at).await?;
            assert_eq!(
                (
                    sheet.assets,
                    sheet.sources,
                    sheet.result,
                    sheet.prior_result
                ),
                (d("15"), d("15"), d(current), d(prior))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_reversed_close_each_day() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-01", "100", "600", "10", "ordinary").await?;
    let close = turn(ctx, "2026-12-31", "600", "100", "10", "closing").await?;
    turn(ctx, "2027-01-01", "100", "570", "10", "opening").await?;
    undo_turn(ctx, close, "2027-01-02").await?;
    turn(ctx, "2027-01-04", "600", "100", "10", "closing").await?;
    for day in 1..=5 {
        check_turn(ctx, &format!("2027-01-{day:02}"), "10", "0", "10", false).await?;
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_late_sale_without_close_and_distribution() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-01", "100", "600", "10", "ordinary").await?;
    let id = turn(ctx, "2027-01-01", "100", "570", "10", "opening").await?;
    check_turn(ctx, "2027-01-01", "10", "0", "10", false).await?;
    turn(ctx, "2026-12-30", "100", "600", "5", "ordinary").await?;
    check_turn(ctx, "2027-01-01", "15", "0", "15", true).await?;
    turn(ctx, "2027-01-03", "570", "100", "4", "ordinary").await?;
    check_turn(ctx, "2027-01-05", "11", "0", "11", true).await?;
    let sheet = statements::balance_sheet(
        ctx,
        At {
            at: Some("2027-01-05".into()),
            ..At::default()
        },
    )
    .await?;
    assert!(sheet.rows.iter().all(|r| r.amount >= d("0")));
    let warning = &serde_json::to_value(&sheet).expect("sheet")["differences"][0];
    assert_eq!(
        warning["number"],
        ledger::entry(ctx.handle(), &id).await?.number
    );
    assert!(
        warning["difference"]
            .as_str()
            .expect("difference")
            .contains("100 -5")
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_mistaken_carry_warns_and_reversal_clears_it() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    let id = turn(ctx, "2026-01-01", "100", "500", "50", "opening").await?;
    check_turn(ctx, "2026-01-01", "0", "0", "0", true).await?;
    undo_turn(ctx, id, "2026-01-02").await?;
    check_turn(ctx, "2026-01-02", "0", "0", "0", false).await
}

#[tokio::test]
async fn year_turn_partner_opening_and_movements_ignore_carries() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("CREATE partner:customer SET code='P', name='Customer', kind='customer'")
        .await?
        .check()?;
    for (day, mark, amount) in [
        ("2025-01-01", "initial", "50"),
        ("2026-01-01", "opening", "50"),
        ("2026-01-02", "ordinary", "10"),
    ] {
        ledger::add_entry(
            &world.ctx,
            NewEntry {
                year_end: Some(mark.into()),
                day: Some(day.into()),
                description: "Customer".into(),
                lines: vec![
                    line("120", Some("customer"), amount, ""),
                    line("500", None, "", amount),
                ],
            },
        )
        .await?;
    }
    for ledger in [LedgerKind::VUK, LedgerKind::TfrsIfrs] {
        let report = statements::partner_statement(
            &world.ctx,
            OfPartner {
                id: Some("customer".into()),
                from: Some("2026-01-01".into()),
                to: Some("2026-01-05".into()),
                ledger,
            },
        )
        .await?;
        assert_eq!(
            (report.opening, report.closing, report.rows.len()),
            (d("50"), d("60"), 3)
        );
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_first_balances_on_the_form() -> Result<()> {
    let world = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_accounting::actions::definitions())?;
    let entries = registry
        .call(&world.ctx, "accounting.entries", serde_json::json!({}))
        .await?;
    assert_eq!(
        entries["yearEndChoices"],
        serde_json::json!(["ordinary", "closing", "initial"])
    );
    turn(&world.ctx, "2025-01-01", "100", "500", "50", "initial").await?;
    let entries = registry
        .call(&world.ctx, "accounting.entries", serde_json::json!({}))
        .await?;
    assert_eq!(
        entries["yearEndChoices"],
        serde_json::json!(["ordinary", "closing", "opening", "initial"])
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_equal_totals_still_find_a_missing_account() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-01", "100", "500", "10", "ordinary").await?;
    turn(ctx, "2026-12-01", "102", "500", "5", "ordinary").await?;
    turn(ctx, "2027-01-01", "100", "500", "15", "opening").await?;
    check_turn(ctx, "2027-01-01", "15", "0", "0", true).await?;
    let sheet = statements::balance_sheet(
        ctx,
        At {
            at: Some("2027-01-01".into()),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(
        json(&sheet)["differences"][0]["difference"],
        "100 +5, 102 -5"
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_legacy_close_is_counted_and_reported() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2026-12-01", "100", "500", "10", "ordinary").await?;
    turn(ctx, "2026-12-31", "500", "100", "10", "ordinary").await?;
    turn(ctx, "2027-01-01", "100", "500", "10", "opening").await?;
    check_turn(ctx, "2027-01-01", "0", "0", "0", true).await
}

#[tokio::test]
async fn year_turn_first_income() -> Result<()> {
    let world = ready().await?;
    turn(&world.ctx, "2026-06-01", "100", "600", "10", "initial").await?;
    let income = statements::income_statement(
        &world.ctx,
        Range {
            to: Some("2026-12-31".into()),
            ..Range::default()
        },
    )
    .await?;
    assert_eq!((income.net, income.excluded_count), (d("10"), 0));
    Ok(())
}

#[tokio::test]
async fn year_turn_first_revenue() -> Result<()> {
    let world = ready().await?;
    turn(&world.ctx, "2026-06-01", "100", "600", "10", "initial").await?;
    let period = Period::asked(
        "between",
        Some("2026-01-01"),
        Some("2026-12-31"),
        "2027-01-05".parse().expect("day"),
    )?;
    assert_eq!(
        profit::profitability(&world.ctx, period.clone())
            .await?
            .revenue,
        d("10")
    );
    assert_eq!(
        profit::overview(&world.ctx, &period).await?["revenue"],
        serde_json::json!(d("10"))
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_remembers_start() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2025-11-01", "100", "600", "10", "ordinary").await?;
    let mut at = At {
        at: Some("2026-03-31".into()),
        first_month: Some("07".into()),
        ..At::default()
    };
    statements::balance_sheet(ctx, at.clone()).await?;
    at.first_month = None;
    assert_eq!(statements::balance_sheet(ctx, at).await?.result, d("10"));
    let income = statements::income_statement(
        ctx,
        Range {
            to: Some("2026-03-31".into()),
            ..Range::default()
        },
    )
    .await?;
    assert_eq!(income.from, "2025-07-01");
    assert_eq!(income.net, d("10"));
    Ok(())
}

#[tokio::test]
async fn year_turn_warning_names_company_and_remedy() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("CREATE company:south SET name = 'South'")
        .await?
        .check()?;
    turn(&world.ctx, "2026-01-01", "100", "500", "50", "opening").await?;
    let sheet = statements::balance_sheet(
        &world.ctx,
        At {
            at: Some("2026-01-31".into()),
            ..At::default()
        },
    )
    .await?;
    let warning = &json(&sheet)["differences"][0];
    let name = identity::company_of(&world.handle, "the").await?.name;
    assert_eq!(warning["company"], name);
    assert!(!warning["advice"].as_str().unwrap_or_default().is_empty());
    Ok(())
}

#[tokio::test]
async fn year_turn_split_opening() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2025-12-31", "100", "500", "50", "ordinary").await?;
    turn(ctx, "2026-01-02", "100", "500", "20", "opening").await?;
    turn(ctx, "2026-01-03", "100", "600", "10", "ordinary").await?;
    turn(ctx, "2026-01-05", "100", "500", "30", "opening").await?;
    check_turn(ctx, "2026-01-03", "60", "10", "0", false).await?;
    check_turn(ctx, "2026-01-05", "60", "10", "0", false).await
}

#[test]
// turkish-on-purpose: Verify the Turkish term in the localized help.
fn year_turn_tax_provision_help() {
    for (help, phrase) in [
        (include_str!("../help/statements.en.md"), "tax provision"),
        (include_str!("../help/statements.tr.md"), "vergi karşılığı"),
        (
            include_str!("../help/statements.de.md"),
            "Steuerrückstellung",
        ),
    ] {
        assert!(help.contains(phrase), "{phrase}");
    }
}

#[tokio::test]
async fn year_turn_show_is_read_only_and_an_edit_belongs_to_the_requested_company() -> Result<()> {
    let world = ready().await?;
    let db = world.handle.conn();
    db.query("CREATE company:south SET name='South'")
        .await?
        .check()?;
    let ask = |input| {
        statements::balance_sheet(&world.ctx, serde_json::from_value(input).expect("sheet"))
    };
    ask(serde_json::json!({"at":"2027-01-01","company":"south","firstMonth":"01"})).await?;
    let saved: Vec<String> = db
        .query("SELECT VALUE first_month FROM statement_year")
        .await?
        .take(0)?;
    assert!(saved.is_empty(), "{saved:?}");
    ask(serde_json::json!({"at":"2027-01-01","company":"south","firstMonth":"07"})).await?;
    for (company, first) in [("the", "01"), ("south", "07")] {
        assert_eq!(
            ask(serde_json::json!({"at":"2027-01-01","company":company}))
                .await?
                .first_month,
            first
        );
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_a_reversed_later_part_cannot_complete_an_opening() -> Result<()> {
    let world = ready().await?;
    let ctx = &world.ctx;
    turn(ctx, "2025-12-31", "100", "500", "50", "ordinary").await?;
    turn(ctx, "2026-01-02", "100", "500", "20", "opening").await?;
    let later = turn(ctx, "2026-01-05", "100", "500", "30", "opening").await?;
    undo_turn(ctx, later, "2026-01-06").await?;
    check_turn(ctx, "2026-01-03", "50", "0", "0", true).await
}
