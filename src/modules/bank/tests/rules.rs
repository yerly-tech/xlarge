//! Banks and cheques (spec 028): every rule with a test that tries to break
//! it.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_bank::model::{
    Account, AccountChange, At, BulkMatching, Cheque, ChequeMove, ChequeSettingsChange, LineFilter,
    Matching, NewAccount, NewCheque, NewLine, PrintPrenumbered, VoidLeaf,
};
use xlarge_module_bank::{banking, cheques};
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine as InvoiceLine};
use xlarge_module_invoice::{collections, invoices};
use xlarge_platform::clock::Clock;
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
    customer: String,
    account: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "bank", None, None).await?;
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
    xlarge_module_invoice::identity::set(
        &ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su Ltd", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a customer"),
    )
    .await?
    .id;
    let account = banking::add_account(
        &ctx,
        NewAccount {
            name: "Main".into(),
            bank: "Ziraat".into(),
            iban: "tr33 0006 1005 1978 6457 8413 26".into(),
            currency: None,
            ledger_account: "102".into(),
        },
    )
    .await?
    .id;
    Ok(World {
        handle,
        ctx,
        customer,
        account,
    })
}

async fn an_invoice(world: &World, currency: Option<&str>, price: &str) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: currency.map(str::to_string),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        InvoiceLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: currency.map(|_| d("41.5")),
        },
    )
    .await
}

fn a_line(world: &World, bank_id: Option<&str>, amount: &str, who: &str) -> NewLine {
    NewLine {
        account: world.account.clone(),
        bank_id: bank_id.map(str::to_string),
        day: "2026-09-30".into(),
        amount: d(amount),
        direction: None,
        description: Some("EFT".into()),
        counterparty: Some(who.into()),
        balance: None,
    }
}

fn cheque_settings(account: &Account) -> ChequeSettingsChange {
    ChequeSettingsChange {
        id: account.id.clone(),
        version: account.version,
        prenumbered_cheques: account.prenumbered_cheques,
        next_cheque_number: account.next_cheque_number,
        cheque_date_top: account.cheque_date_top,
        cheque_date_left: account.cheque_date_left,
        cheque_payee_top: account.cheque_payee_top,
        cheque_payee_left: account.cheque_payee_left,
        cheque_amount_top: account.cheque_amount_top,
        cheque_amount_left: account.cheque_amount_left,
        cheque_words_top: account.cheque_words_top,
        cheque_words_left: account.cheque_words_left,
        cheque_memo_top: account.cheque_memo_top,
        cheque_memo_left: account.cheque_memo_left,
        cheque_print_stub: account.cheque_print_stub,
    }
}

async fn issued(world: &World) -> Result<Cheque> {
    cheques::add(
        &world.ctx,
        NewCheque {
            kind: "issued".into(),
            partner: Some(world.customer.clone()),
            bank: "Ziraat".into(),
            account: Some(world.account.clone()),
            number: String::new(),
            amount: d("125.50"),
            currency: None,
            due_on: "2026-10-05".into(),
            note: Some("October analysis".into()),
        },
    )
    .await
}

// invariant 474
#[tokio::test]
async fn an_iban_is_checked_and_an_account_is_in_lira_unless_told() -> Result<()> {
    let world = ready().await?;
    let made = banking::account(&world.handle, &world.account).await?;
    assert_eq!(
        made.iban, "TR330006100519786457841326",
        "no spaces, in capitals"
    );
    assert_eq!(made.currency, "TRY");
    for wrong in [
        "TR330006100519786457841327",
        "TR33000610051978645784132",
        "XX",
        "TR33 0006 1005 1978 6457 8413 2!",
    ] {
        let err = banking::add_account(
            &world.ctx,
            NewAccount {
                name: "Other".into(),
                bank: "Other".into(),
                iban: wrong.into(),
                currency: None,
                ledger_account: "102".into(),
            },
        )
        .await
        .expect_err(wrong);
        assert_eq!(err.code, "bank.bad_iban", "{wrong}");
    }
    let err = banking::add_account(
        &world.ctx,
        NewAccount {
            name: "Other".into(),
            bank: "Other".into(),
            iban: "DE89370400440532013000".into(),
            currency: Some("EUR".into()),
            ledger_account: "109".into(),
        },
    )
    .await
    .expect_err("a ledger account the chart has not");
    assert_eq!(err.code, "bank.no_such_ledger_account");
    Ok(())
}

#[tokio::test]
async fn an_account_can_be_changed_and_archived_from_the_version_seen() -> Result<()> {
    let world = ready().await?;
    let changed = banking::change_account(
        &world.ctx,
        AccountChange {
            id: world.account.clone(),
            version: 1,
            name: "Main EUR".into(),
            bank: "Ziraat Istanbul".into(),
            ledger_account: "102".into(),
            archived: false,
        },
    )
    .await?;
    assert_eq!(changed.name, "Main EUR");
    assert_eq!(changed.bank, "Ziraat Istanbul");
    assert_eq!(changed.version, 2);
    let archived = banking::change_account(
        &world.ctx,
        AccountChange {
            id: world.account.clone(),
            version: changed.version,
            name: changed.name,
            bank: changed.bank,
            ledger_account: changed.ledger_account,
            archived: true,
        },
    )
    .await?;
    assert!(archived.archived);
    assert!(
        banking::accounts(&world.handle, Default::default())
            .await?
            .rows
            .is_empty()
    );
    let err = banking::change_account(
        &world.ctx,
        AccountChange {
            id: world.account.clone(),
            version: 1,
            name: "Stale".into(),
            bank: "Stale".into(),
            ledger_account: "102".into(),
            archived: false,
        },
    )
    .await
    .expect_err("a stale account version");
    assert_eq!(err.code, "bank.stale");
    Ok(())
}

/// A hand-typed line and a cheque take the same half-up a statement file uses.
#[tokio::test]
async fn a_typed_amount_is_rounded_to_the_currency_s_places() -> Result<()> {
    let world = ready().await?;
    let mut line = a_line(&world, Some("R-1"), "10.555", "Deniz");
    line.balance = Some(d("1.225"));
    let kept = banking::add_line(&world.ctx, line).await?;
    assert_eq!(kept.amount, d("10.56"));
    assert_eq!(kept.balance, Some(d("1.23")));
    let cheque = cheques::add(
        &world.ctx,
        NewCheque {
            kind: "received".into(),
            partner: Some(world.customer.clone()),
            bank: "Ziraat".into(),
            account: None,
            number: "1001".into(),
            amount: d("3.335"),
            currency: None,
            due_on: "2026-10-05".into(),
            note: None,
        },
    )
    .await?;
    assert_eq!(cheque.amount, d("3.34"));
    Ok(())
}

#[tokio::test]
async fn lines_and_cheques_page_in_their_business_order() -> Result<()> {
    let world = ready().await?;
    for (bank_id, day) in [("old-import", "2026-10-02"), ("new-import", "2026-09-01")] {
        let mut line = a_line(&world, Some(bank_id), "100", "Deniz");
        line.day = day.into();
        banking::add_line(&world.ctx, line).await?;
    }
    let first = banking::lines(
        &world.handle,
        Page {
            limit: Some(1),
            ..Default::default()
        },
        LineFilter::default(),
    )
    .await?;
    assert_eq!(first.rows[0].day, "2026-10-02");
    let second = banking::lines(
        &world.handle,
        Page {
            cursor: first.next_cursor,
            limit: Some(1),
            ..Default::default()
        },
        LineFilter::default(),
    )
    .await?;
    assert_eq!(second.rows[0].day, "2026-09-01");

    for (number, due_on) in [("later", "2026-10-20"), ("sooner", "2026-10-05")] {
        cheques::add(
            &world.ctx,
            NewCheque {
                kind: "received".into(),
                partner: None,
                bank: "Ziraat".into(),
                account: None,
                number: number.into(),
                amount: d("10"),
                currency: None,
                due_on: due_on.into(),
                note: None,
            },
        )
        .await?;
    }
    let listed = cheques::list(&world.handle, Page::default(), LineFilter::default()).await?;
    assert_eq!(listed.rows[0].due_on, "2026-10-05");
    assert_eq!(listed.rows[1].due_on, "2026-10-20");
    Ok(())
}

#[tokio::test]
async fn the_morning_notice_excludes_overdue_cheques() -> Result<()> {
    let world = ready().await?;
    for (number, due_on) in [("overdue", "2026-09-29"), ("this-week", "2026-10-03")] {
        cheques::add(
            &world.ctx,
            NewCheque {
                kind: "received".into(),
                partner: None,
                bank: "Ziraat".into(),
                account: None,
                number: number.into(),
                amount: d("10"),
                currency: None,
                due_on: due_on.into(),
                note: None,
            },
        )
        .await?;
    }
    assert_eq!(cheques::due_notice(&world.ctx).await?, 1);
    let owner = world.ctx.principal().user.clone();
    let told = xlarge_platform::notify::unread(&world.handle, &owner, Role::Owner).await?;
    assert!(!told.is_empty());
    assert!(told.iter().all(|notice| {
        notice
            .params
            .as_ref()
            .and_then(|p| p.get("number"))
            .and_then(|n| n.as_str())
            == Some("this-week")
    }));
    Ok(())
}

/// The morning notice writes its notifications, so its own answer is not
/// `unchanged` and the chain keeps the call; a morning with none is.
#[tokio::test]
async fn the_morning_notice_is_in_the_chain_when_it_tells_somebody() -> Result<()> {
    let world = ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_bank::actions::definitions())?;
    let before = xlarge_platform::audit::all(&world.handle).await?.len();
    let nothing = registry
        .call(&world.ctx, "bank.cheques_due", json!({}))
        .await?;
    assert_eq!(nothing["unchanged"], true, "{nothing}");
    assert_eq!(
        xlarge_platform::audit::all(&world.handle).await?.len(),
        before,
        "a morning with no cheque due writes nothing"
    );

    cheques::add(
        &world.ctx,
        NewCheque {
            kind: "received".into(),
            partner: None,
            bank: "Ziraat".into(),
            account: None,
            number: "this-week".into(),
            amount: d("10"),
            currency: None,
            due_on: "2026-10-03".into(),
            note: None,
        },
    )
    .await?;
    let answer = registry
        .call(&world.ctx, "bank.cheques_due", json!({}))
        .await?;
    assert!(answer.get("unchanged").is_none(), "{answer}");
    let chain = xlarge_platform::audit::all(&world.handle).await?;
    assert_eq!(chain.len(), before + 1, "{chain:?}");
    assert_eq!(
        chain.last().expect("an entry").action,
        "bank.cheques_due",
        "the chain says the morning told somebody"
    );
    Ok(())
}

// invariant 472
#[tokio::test]
async fn a_line_is_kept_once_and_two_real_equal_lines_both_stay() -> Result<()> {
    let world = ready().await?;
    banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "100", "Ali")).await?;
    let err = banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "100", "Ali"))
        .await
        .expect_err("the bank's id twice");
    assert_eq!(err.code, "bank.line_recorded");
    // No id, no balance: two real payments of one amount on one day.
    banking::add_line(&world.ctx, a_line(&world, None, "100", "Ali")).await?;
    banking::add_line(&world.ctx, a_line(&world, None, "100", "Ali")).await?;
    // No id, with the bank's running balance: that tells them apart.
    let mut with_balance = a_line(&world, None, "100", "Ali");
    with_balance.balance = Some(d("5100"));
    banking::add_line(&world.ctx, with_balance.clone()).await?;
    let err = banking::add_line(&world.ctx, with_balance)
        .await
        .expect_err("the same line, balance and all");
    assert_eq!(err.code, "bank.line_recorded");
    let summary = banking::summary(&world.handle).await?;
    assert_eq!(summary.open, 4);
    Ok(())
}

// invariant 463
#[tokio::test]
async fn suggestions_are_the_open_invoices_of_the_amount_and_currency() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, None, "1000").await?;
    // The same amount in dollars is never suggested for a lira account.
    an_invoice(&world, Some("USD"), "1000").await?;
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "DENIZ SU")).await?;
    let found = banking::suggestions(&world.ctx, &line.id).await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].invoice, invoice.row.id);
    assert_eq!(found[0].score, 100);
    let other =
        banking::add_line(&world.ctx, a_line(&world, Some("B-2"), "1199", "DENIZ SU")).await?;
    assert!(
        banking::suggestions(&world.ctx, &other.id)
            .await?
            .is_empty()
    );
    Ok(())
}

/// A loyalty-discounted invoice is open for what it billed: a transfer of
/// that amount is suggested for it and settles it.
#[tokio::test]
async fn a_loyalty_discounted_invoice_is_matched_at_what_it_billed() -> Result<()> {
    let world = ready().await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        InvoiceLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    // The share of an order's loyalty discount its invoice line carries
    // (spec 200): 12.00 off 120.00.
    world
        .handle
        .conn()
        .query(
            "UPDATE invoice_line SET loyalty_discount = 1200
             WHERE invoice = type::record('invoice', $id)",
        )
        .bind(("id", draft.row.id.clone()))
        .await?
        .check()?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(invoice.open, d("108.00"));
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "108", "DENIZ SU")).await?;
    let found = banking::suggestions(&world.ctx, &line.id).await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].invoice.as_str(), found[0].open),
        (invoice.row.id.as_str(), d("108.00"))
    );
    let matched = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(matched.state, "matched");
    let paid = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!((paid.open, paid.paid), (d("0.00"), d("108.00")));
    let open = collections::receivables(&world.ctx, Default::default(), None).await?;
    assert!(open.rows.is_empty(), "{:?}", open.rows);
    Ok(())
}

// invariant 460
// invariant 462
// invariant 465
// invariant 466
// invariant 467
// invariant 468
#[tokio::test]
async fn a_match_records_the_payment_once_and_undoing_it_voids_it() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, None, "1000").await?;
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "Deniz Su")).await?;
    let matched = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(matched.state, "matched");
    let paid = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(paid.open, d("0"));
    assert_eq!(paid.payments.len(), 1);
    assert_eq!(paid.payments[0].method, "transfer");
    assert_eq!(paid.payments[0].reference.as_deref(), Some("B-1"));
    let err = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id.clone(),
            version: matched.version,
            invoice: invoice.row.id.clone(),
        },
    )
    .await
    .expect_err("confirmed twice");
    assert_eq!(err.code, "bank.line_not_open");

    let undone = banking::undo(
        &world.ctx,
        At {
            id: line.id.clone(),
            version: matched.version,
        },
    )
    .await?;
    assert_eq!(
        (undone.state.as_str(), undone.payment.clone()),
        ("open", None)
    );
    let after = invoices::get(&world.handle, &invoice.row.id).await?;
    assert!(!after.payments[0].live, "the payment voided, not deleted");
    assert_eq!(after.open, d("1200"));
    let payment = collections::payment(&world.handle, &paid.payments[0].id).await?;
    assert!(payment.voided_at.is_some());

    // Set aside: nothing recorded anywhere.
    let ignored = banking::ignore(
        &world.ctx,
        At {
            id: line.id.clone(),
            version: undone.version,
        },
        true,
    )
    .await?;
    assert_eq!(ignored.state, "ignored");
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id)
            .await?
            .payments
            .len(),
        1
    );
    let summary = banking::summary(&world.handle).await?;
    assert_eq!((summary.open, summary.matched, summary.ignored), (0, 0, 1));
    Ok(())
}

/// A payment money was given back of stays recorded: undoing its bank line
/// would void it from under its refund, so the undo is refused by name and
/// the line stays matched.
#[tokio::test]
async fn a_line_whose_payment_has_a_refund_stays_matched() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, None, "1000").await?;
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "Deniz Su")).await?;
    let matched = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.row.id.clone(),
        },
    )
    .await?;
    let payment = matched.payment.clone().expect("the line's payment");
    let refund =
        xlarge_module_invoice::published::payment_refunded(&world.ctx, &payment, d("200")).await?;
    let (open, companies) = xlarge_platform::company::bound(&world.handle);
    world
        .handle
        .guarded(refund.statement)
        .bind(refund.bind, refund.values)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;

    let err = banking::undo(
        &world.ctx,
        At {
            id: line.id.clone(),
            version: matched.version,
        },
    )
    .await
    .expect_err("undone from under a refund");
    assert_eq!(err.code, "invoice.payment_has_refunds");
    let summary = banking::summary(&world.handle).await?;
    assert_eq!((summary.open, summary.matched), (0, 1));
    let after = invoices::get(&world.handle, &invoice.row.id).await?;
    assert!(after.payments[0].live, "the payment still stands");
    assert_eq!(after.open, d("200"));
    Ok(())
}

// invariant 473
#[tokio::test]
async fn bulk_matching_confirms_only_what_scores_enough() -> Result<()> {
    let world = ready().await?;
    an_invoice(&world, None, "1000").await?;
    an_invoice(&world, None, "500").await?;
    banking::add_line(
        &world.ctx,
        a_line(&world, Some("B-1"), "1200", "Deniz Su Ltd Sti"),
    )
    .await?;
    banking::add_line(
        &world.ctx,
        a_line(&world, Some("B-2"), "600", "Somebody Else"),
    )
    .await?;
    let done = banking::match_all(&world.ctx, BulkMatching { min_score: 90 }).await?;
    assert_eq!((done.confirmed, done.left), (1, 1));
    let summary = banking::summary(&world.handle).await?;
    assert_eq!((summary.open, summary.matched), (1, 1));
    Ok(())
}

/// One confirm that fails does not stop the lines after it.
#[tokio::test]
async fn bulk_matching_keeps_going_when_one_line_fails() -> Result<()> {
    let world = ready().await?;
    an_invoice(&world, None, "1000").await?;
    an_invoice(&world, None, "500").await?;
    banking::add_line(
        &world.ctx,
        a_line(&world, Some("B-1"), "1200", "Deniz Su Ltd Sti"),
    )
    .await?;
    banking::add_line(
        &world.ctx,
        a_line(&world, Some("B-2"), "600", "Somebody Else"),
    )
    .await?;
    let done = banking::with_fail_next_confirm(banking::match_all(
        &world.ctx,
        BulkMatching { min_score: 50 },
    ))
    .await?;
    assert_eq!(done.confirmed, 1);
    assert_eq!(done.left, 0);
    assert_eq!(done.failed.len(), 1);
    assert_eq!(done.failed[0].code, "bank.stale");
    let summary = banking::summary(&world.handle).await?;
    assert_eq!((summary.open, summary.matched), (1, 1));
    Ok(())
}

// invariant 461
// invariant 464
// invariant 469
#[tokio::test]
async fn a_cheque_starts_by_its_kind_and_moves_only_along_its_ways() -> Result<()> {
    let world = ready().await?;
    let cheque = |kind: &str, number: &str| NewCheque {
        kind: kind.into(),
        partner: Some(world.customer.clone()),
        bank: "Ziraat".into(),
        account: None,
        number: number.into(),
        amount: d("5000"),
        currency: None,
        due_on: "2026-10-05".into(),
        note: None,
    };
    let received = cheques::add(&world.ctx, cheque("received", "001")).await?;
    let issued = cheques::add(&world.ctx, cheque("issued", "002")).await?;
    assert_eq!(
        (received.state.as_str(), issued.state.as_str()),
        ("portfolio", "issued")
    );
    let err = world
        .handle
        .conn()
        .query(
            "CREATE cheque SET kind = 'received', bank = 'X', number = '003',
                 amount = 1dec, due_on = '2026-10-05', state = 'cleared', created_by = 'nobody'",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a first state the kind does not give");
    assert_eq!(err.code, "bank.cheque_starts_by_its_kind");

    let moved = |id: &str, version: i64, from: &str, to: &str| ChequeMove {
        id: id.into(),
        version,
        from: Some(from.into()),
        to: to.into(),
    };
    let err = cheques::move_to(
        &world.ctx,
        moved(&received.id, received.version, "portfolio", "cleared"),
    )
    .await
    .expect_err("a received cheque is not cleared from the portfolio");
    assert_eq!(err.code, "bank.cheque_cannot_move");
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/cheque.toml"))
        .expect("valid screen");
    let choices = screen
        .components
        .iter()
        .find(|c| c.id == "to")
        .expect("screen control");
    let form = screen
        .components
        .iter()
        .find(|c| c.id == "move")
        .expect("screen control");
    let read = xlarge_module_bank::actions::definitions()
        .into_iter()
        .find(|a| a.name == "bank.cheque")
        .expect("registered action");
    let view = (read.handler)(world.ctx.clone(), json!({"id": received.id})).await?;
    assert_eq!(
        json!({"cheque": view}).pointer(
            choices.properties["options_at"]
                .as_str()
                .expect("choice path")
        ),
        Some(&json!(["deposited", "endorsed", "returned"]))
    );
    let deposited = cheques::move_to(
        &world.ctx,
        moved(&received.id, received.version, "portfolio", "deposited"),
    )
    .await?;
    assert_eq!(deposited.state, "deposited");
    for (id, expected) in [
        (&issued.id, json!(["cleared", "bounced"])),
        (&deposited.id, json!(["cleared", "bounced"])),
    ] {
        let view = (read.handler)(world.ctx.clone(), json!({"id": id})).await?;
        let data = json!({"cheque": view});
        assert_eq!(
            data.pointer(
                choices.properties["options_at"]
                    .as_str()
                    .expect("choice path")
            ),
            Some(&expected)
        );
        assert!(
            data.pointer(form.properties["when"].as_str().expect("visibility path"))
                .is_some()
        );
    }
    let err = cheques::move_to(
        &world.ctx,
        moved(&received.id, deposited.version, "portfolio", "returned"),
    )
    .await
    .expect_err("from a state it is no longer in");
    assert_eq!(err.code, "bank.stale");
    cheques::move_to(
        &world.ctx,
        moved(&received.id, deposited.version, "deposited", "cleared"),
    )
    .await?;

    let closed = (read.handler)(world.ctx.clone(), json!({"id": received.id})).await?;
    let data = json!({"cheque": closed});
    assert_eq!(
        data.pointer(
            choices.properties["options_at"]
                .as_str()
                .expect("choice path")
        ),
        Some(&json!([]))
    );
    assert!(
        data.pointer(form.properties["when"].as_str().expect("visibility path"))
            .is_none()
    );

    let totals = cheques::totals(&world.handle).await?;
    let of = |kind: &str, state: &str| {
        totals
            .iter()
            .find(|row| row.kind == kind && row.state == state)
            .map(|row| (row.count, row.total))
    };
    assert_eq!(of("received", "cleared"), Some((1, d("5000"))));
    assert_eq!(of("issued", "issued"), Some((1, d("5000"))));
    // Due within the week: told to the owner and the accountant, naming the company.
    assert_eq!(cheques::due_notice(&world.ctx).await?, 1);
    let owner = world.ctx.principal().user.clone();
    let told = xlarge_platform::notify::unread(&world.handle, &owner, Role::Owner).await?;
    let notice = told
        .iter()
        .find(|notice| notice.code == "bank.alert.cheque_due")
        .expect("the owner is told");
    let company = identity::company_of(&world.handle, &issued.company).await?;
    assert_eq!(
        notice
            .params
            .as_ref()
            .and_then(|params| params.get("company"))
            .and_then(|value| value.as_str()),
        Some(company.name.as_str())
    );
    Ok(())
}

/// An issued cheque without a number takes the workspace series; a received
/// cheque still needs the number on the paper. The leaf names that number.
#[tokio::test]
async fn an_issued_cheque_takes_the_series_and_prints_as_a_leaf() -> Result<()> {
    let world = ready().await?;
    let err = cheques::add(
        &world.ctx,
        NewCheque {
            kind: "received".into(),
            partner: Some(world.customer.clone()),
            bank: "Ziraat".into(),
            account: None,
            number: String::new(),
            amount: d("5000"),
            currency: None,
            due_on: "2026-10-05".into(),
            note: None,
        },
    )
    .await
    .expect_err("a received cheque names its paper");
    assert_eq!(err.code, "bank.received_needs_a_number");

    let first = cheques::add(
        &world.ctx,
        NewCheque {
            kind: "issued".into(),
            partner: Some(world.customer.clone()),
            bank: "Ziraat".into(),
            account: None,
            number: String::new(),
            amount: d("5000"),
            currency: None,
            due_on: "2026-10-05".into(),
            note: None,
        },
    )
    .await?;
    let second = cheques::add(
        &world.ctx,
        NewCheque {
            kind: "issued".into(),
            partner: Some(world.customer.clone()),
            bank: "Ziraat".into(),
            account: None,
            number: String::new(),
            amount: d("2500"),
            currency: None,
            due_on: "2026-10-05".into(),
            note: None,
        },
    )
    .await?;
    assert_eq!(first.number, "CHK2026-0001");
    assert_eq!(second.number, "CHK2026-0002");
    assert_ne!(first.number, second.number);

    let leaf = cheques::sheet(&world.handle, &first.id, Some("en")).await?;
    let printed = leaf["printed"]["heading"].as_array().expect("a heading");
    let numbers: Vec<&str> = printed
        .iter()
        .filter_map(|row| row["value"].as_str())
        .collect();
    assert!(numbers.iter().any(|value| *value == first.number), "{leaf}");
    let closing = leaf["printed"]["closing"].as_array().expect("a closing");
    let words: Vec<&str> = closing
        .iter()
        .filter_map(|row| row["value"].as_str())
        .collect();
    // turkish-on-purpose: the TRY subunit keeps its own name in every
    // language (words.rs), so the English leaf prints it as-is — the amount in
    // words is what this test measures.
    assert!(
        words.contains(&"five thousand lira and zero kuruş"),
        "{leaf}"
    );
    Ok(())
}

/// What `banking::confirm`, `banking::ignore` and `cheques::move_to` answered,
/// side by side: Ok, or the refusal's code.
type Outcome = std::result::Result<(), String>;

async fn together(tasks: Vec<tokio::task::JoinHandle<Result<()>>>) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(
            task.await
                .expect("a writer panicked")
                .map_err(|err| err.code),
        );
    }
    outcomes
}

/// Live payments a line brought, over every invoice: the bank's own id for the
/// line is each one's reference.
async fn live_payments_of(world: &World, bank_id: &str) -> Result<i64> {
    let n: Option<i64> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE count() FROM invoice_payment
             WHERE reference = $reference AND voided_at = NONE GROUP ALL",
        )
        .bind(("reference", bank_id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

/// One line confirmed at once by two people, each to another invoice of its
/// amount: one is recorded, the other is told the line moved, and the money
/// came in once. Before spec 071 both payments were recorded and the second
/// line write found nothing to change and said nothing (invariant 465).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn one_line_confirmed_twice_at_once_pays_once() -> Result<()> {
    // Each round races fresh invoices and a distinct bank reference.
    let world = ready().await?;
    for round in 0..20 {
        let first = an_invoice(&world, None, "1000").await?;
        let second = an_invoice(&world, None, "1000").await?;
        let bank_id = format!("R-{round}");
        let line = banking::add_line(
            &world.ctx,
            a_line(&world, Some(&bank_id), "1200", "Deniz Su"),
        )
        .await?;
        let mut tasks = Vec::new();
        for invoice in [&first, &second] {
            let ctx = world.ctx.clone();
            let matching = Matching {
                id: line.id.clone(),
                version: line.version,
                invoice: invoice.row.id.clone(),
            };
            tasks.push(tokio::spawn(async move {
                banking::confirm(&ctx, matching).await.map(|_| ())
            }));
        }
        let mut outcomes = together(tasks).await;
        outcomes.sort();
        assert_eq!(
            outcomes.iter().filter(|o| o.is_ok()).count(),
            1,
            "round {round}: {outcomes:?}"
        );
        let refused = outcomes
            .iter()
            .find_map(|o| o.clone().err())
            .expect("one refused");
        assert!(
            [
                "bank.stale",
                "bank.line_not_open",
                "bank.invoice_does_not_fit"
            ]
            .contains(&refused.as_str()),
            "round {round}: {refused}"
        );
        assert_eq!(
            live_payments_of(&world, &bank_id).await?,
            1,
            "round {round}"
        );
        let after = banking::line(&world.handle, &line.id).await?;
        assert_eq!(after.state, "matched");
        let paid = collections::payment(
            &world.handle,
            after.payment.as_deref().expect("its payment"),
        )
        .await?;
        assert!(
            paid.voided_at.is_none(),
            "round {round}: the line names the live payment"
        );
    }
    Ok(())
}

/// A line confirmed and set aside at once ends one way or the other, never
/// set aside with a payment recorded from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_line_confirmed_and_ignored_at_once_ends_one_way() -> Result<()> {
    // Each round races fresh invoices and a distinct bank reference.
    let world = ready().await?;
    for round in 0..20 {
        let invoice = an_invoice(&world, None, "1000").await?;
        let bank_id = format!("R-{round}");
        let line = banking::add_line(
            &world.ctx,
            a_line(&world, Some(&bank_id), "1200", "Deniz Su"),
        )
        .await?;
        let confirming = {
            let ctx = world.ctx.clone();
            let matching = Matching {
                id: line.id.clone(),
                version: line.version,
                invoice: invoice.row.id.clone(),
            };
            tokio::spawn(async move { banking::confirm(&ctx, matching).await.map(|_| ()) })
        };
        let ignoring = {
            let ctx = world.ctx.clone();
            let at = At {
                id: line.id.clone(),
                version: line.version,
            };
            tokio::spawn(async move { banking::ignore(&ctx, at, true).await.map(|_| ()) })
        };
        let outcomes = together(vec![confirming, ignoring]).await;
        assert_eq!(
            outcomes.iter().filter(|o| o.is_ok()).count(),
            1,
            "round {round}: {outcomes:?}"
        );
        let after = banking::line(&world.handle, &line.id).await?;
        let live = live_payments_of(&world, &bank_id).await?;
        match after.state.as_str() {
            "matched" => assert_eq!(live, 1, "round {round}"),
            "ignored" => assert_eq!(live, 0, "round {round}: set aside with a payment from it"),
            other => panic!("round {round}: the line is {other}"),
        }
    }
    Ok(())
}

/// One cheque moved two ways at once: one move lands, the other is told the
/// cheque moved, rather than told it went through when it did not.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_cheque_moved_two_ways_at_once_lands_one() -> Result<()> {
    for round in 0..20 {
        let world = ready().await?;
        let cheque = cheques::add(
            &world.ctx,
            NewCheque {
                kind: "received".into(),
                partner: Some(world.customer.clone()),
                bank: "Ziraat".into(),
                account: None,
                number: format!("R-{round}"),
                amount: d("5000"),
                currency: None,
                due_on: "2026-10-05".into(),
                note: None,
            },
        )
        .await?;
        let mut tasks = Vec::new();
        for to in ["deposited", "endorsed"] {
            let ctx = world.ctx.clone();
            let moving = ChequeMove {
                id: cheque.id.clone(),
                version: cheque.version,
                from: Some("portfolio".into()),
                to: to.into(),
            };
            tasks.push(tokio::spawn(async move {
                cheques::move_to(&ctx, moving).await.map(|_| ())
            }));
        }
        let mut outcomes = together(tasks).await;
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("bank.stale".to_string())],
            "round {round}"
        );
    }
    Ok(())
}

/// An outgoing line with no purchase in the workspace suggests nothing and
/// confirms nothing (spec 142). Money in is unchanged.
#[tokio::test]
async fn an_outgoing_line_suggests_nothing_without_purchase() -> Result<()> {
    let world = ready().await?;
    let mut input = a_line(&world, Some("OUT-0"), "100", "Reagent");
    input.direction = Some("out".into());
    let line = banking::add_line(&world.ctx, input).await?;
    assert!(banking::suggestions(&world.ctx, &line.id).await?.is_empty());
    let err = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id,
            version: line.version,
            invoice: "none".into(),
        },
    )
    .await
    .expect_err("nothing to pay");
    assert_eq!(err.code, "bank.invoice_does_not_fit");
    Ok(())
}

struct Buying {
    handle: Handle,
    buyer: Ctx,
    manager: Ctx,
    owner: Ctx,
    supplier: String,
    other: String,
    account: String,
}

async fn buying() -> Result<Buying> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["stock", "purchase"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_purchase::migrate(&handle).await?;
    xlarge_module_purchase::seed(&handle).await?;
    xlarge_module_bank::migrate(&handle).await?;
    for (email, role) in [
        ("buyer@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
        ("owner@example.com", Role::Owner),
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
    let open = |email: &'static str| {
        let db = db.clone();
        let handle = handle.clone();
        async move {
            let grant = identity::sign_in(&handle, email, "a long enough password").await?;
            Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await
        }
    };
    let buyer = open("buyer@example.com").await?;
    let manager = open("manager@example.com").await?;
    let owner = open("owner@example.com").await?;
    let supplier = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Reagent Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    let other = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Other Mills", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let account = banking::add_account(
        &owner,
        NewAccount {
            name: "Main".into(),
            bank: "Ziraat".into(),
            iban: "tr33 0006 1005 1978 6457 8413 26".into(),
            currency: None,
            ledger_account: "102".into(),
        },
    )
    .await?
    .id;
    Ok(Buying {
        handle,
        buyer,
        manager,
        owner,
        supplier,
        other,
        account,
    })
}

async fn purchase_step(handle: &Handle, order: &str) -> Result<String> {
    let steps: Vec<String> = handle
        .conn()
        .query(
            "LET $request = (SELECT VALUE request FROM type::record('purchase_order', $id))[0];
             SELECT VALUE record::id(id) FROM approval_step
                 WHERE request = type::record('approval_request', $request) AND decision = NONE
                 ORDER BY position LIMIT 1;",
        )
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    steps
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("no step waiting"))
}

/// A supplier invoice for `qty` kg at `price`, and what it still has open.
async fn billed(
    world: &Buying,
    supplier: &str,
    qty: &str,
    price: &str,
    currency: Option<&str>,
    number: &str,
) -> Result<(String, Decimal)> {
    use xlarge_module_purchase::model::{NewLine, NewOrder, NewSupplierInvoice, Receiving};
    use xlarge_module_purchase::{orders, payments, supplier_invoices};
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: supplier.to_string(),
            currency: currency.map(str::to_string),
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d(qty),
            unit: Some("KG".into()),
            unit_price: d(price),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(
        &world.buyer,
        xlarge_module_purchase::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    let step = purchase_step(&world.handle, &order.row.id).await?;
    xlarge_platform::approval::decide(
        &world.manager,
        &xlarge_module_purchase::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d(qty),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let invoice = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id,
            number: number.into(),
            day: world.owner.today().to_string(),
            net: None,
            vat: None,
        },
    )
    .await?;
    let open = payments::settled(&world.handle, &invoice.id).await?;
    Ok((invoice.id, open.open))
}

fn money_out(world: &Buying, bank_id: &str, amount: Decimal, who: &str) -> NewLine {
    NewLine {
        account: world.account.clone(),
        bank_id: Some(bank_id.into()),
        day: "2026-09-30".into(),
        amount,
        direction: Some("out".into()),
        description: Some("EFT".into()),
        counterparty: Some(who.into()),
        balance: None,
    }
}

async fn book_kinds(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE payload.kind FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// An open outgoing line suggests the supplier invoice of the same amount and
/// currency, scored by the supplier's name. Confirming records one transfer
/// payment, with the books, in the same transaction. Again is refused.
/// Undoing voids it and opens the line. Ignoring posts nothing (spec 142).
#[tokio::test]
async fn an_outgoing_line_settles_one_supplier_invoice() -> Result<()> {
    use xlarge_module_currency::model::SettingRate;
    use xlarge_module_purchase::payments;
    let world = buying().await?;
    let day = world.owner.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        SettingRate {
            id: None,
            currency: Some("USD".into()),
            day: Some(day.clone()),
            rate: d("40"),
        },
        "TRY",
        &day,
        &world.owner.principal().user,
    )
    .await?;
    let (invoice, open) = billed(&world, &world.supplier, "10", "100", None, "SUP-1").await?;
    // The same amount in dollars is never suggested for a lira line.
    let (_dollars, dollar_open) =
        billed(&world, &world.supplier, "10", "100", Some("USD"), "SUP-USD").await?;
    assert_eq!(dollar_open, open);

    let short = banking::add_line(
        &world.owner,
        money_out(&world, "OUT-SHORT", open - d("1"), "Reagent Co"),
    )
    .await?;
    assert!(
        banking::suggestions(&world.owner, &short.id)
            .await?
            .is_empty(),
        "a line for less than the invoice is not a match"
    );

    let line =
        banking::add_line(&world.owner, money_out(&world, "OUT-1", open, "Reagent Co")).await?;
    let found = banking::suggestions(&world.owner, &line.id).await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].invoice, invoice);
    assert_eq!(found[0].score, 100);
    assert_eq!(found[0].customer_name, "Reagent Co");

    let matched = banking::confirm(
        &world.owner,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.clone(),
        },
    )
    .await?;
    assert_eq!(matched.state, "matched");
    let paid = payments::settled(&world.handle, &invoice).await?;
    assert!(paid.open.is_zero());
    assert_eq!(paid.payments.len(), 1);
    assert_eq!(paid.payments[0].method, "transfer");
    assert_eq!(paid.payments[0].reference.as_deref(), Some("OUT-1"));
    let kinds = book_kinds(&world.handle).await?;
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| kind.as_str() == "supplier.payment.transfer")
            .count(),
        1,
        "{kinds:?}"
    );
    let err = banking::confirm(
        &world.owner,
        Matching {
            id: line.id.clone(),
            version: matched.version,
            invoice: invoice.clone(),
        },
    )
    .await
    .expect_err("confirmed twice");
    assert_eq!(err.code, "bank.line_not_open");

    let undone = banking::undo(
        &world.owner,
        At {
            id: line.id.clone(),
            version: matched.version,
        },
    )
    .await?;
    assert_eq!(
        (undone.state.as_str(), undone.payment.clone()),
        ("open", None)
    );
    let after = payments::settled(&world.handle, &invoice).await?;
    assert!(!after.payments[0].live, "voided, not deleted");
    assert_eq!(
        after.payments[0].void_reason.as_deref(),
        Some("bank.match_undone")
    );
    assert_eq!(after.open, open);
    let kinds = book_kinds(&world.handle).await?;
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| kind.as_str() == "supplier.payment.transfer_back")
            .count(),
        1,
        "{kinds:?}"
    );

    let ignored = banking::ignore(
        &world.owner,
        At {
            id: line.id.clone(),
            version: undone.version,
        },
        true,
    )
    .await?;
    assert_eq!(ignored.state, "ignored");
    let still = payments::settled(&world.handle, &invoice).await?;
    assert_eq!(still.payments.len(), 1, "ignoring posts nothing");
    assert_eq!(
        book_kinds(&world.handle)
            .await?
            .iter()
            .filter(|kind| kind.as_str() == "supplier.payment.transfer")
            .count(),
        1
    );
    Ok(())
}

/// Bulk matching confirms an outgoing line only when its suggestion scores
/// enough, and leaves the rest open (spec 142).
#[tokio::test]
async fn bulk_matching_confirms_an_outgoing_line_only_when_it_scores_enough() -> Result<()> {
    let world = buying().await?;
    let (close, open) = billed(&world, &world.supplier, "10", "100", None, "SUP-A").await?;
    let (_far, other) = billed(&world, &world.other, "5", "100", None, "SUP-B").await?;
    banking::add_line(&world.owner, money_out(&world, "OUT-A", open, "Reagent Co")).await?;
    banking::add_line(
        &world.owner,
        money_out(&world, "OUT-B", other, "Nobody Special"),
    )
    .await?;
    let done = banking::match_all(&world.owner, BulkMatching { min_score: 90 }).await?;
    assert_eq!((done.confirmed, done.left), (1, 1));
    let paid = xlarge_module_purchase::payments::settled(&world.handle, &close).await?;
    assert!(paid.open.is_zero());
    assert_eq!(paid.payments.len(), 1);
    let summary = banking::summary(&world.handle).await?;
    assert_eq!((summary.open, summary.matched), (1, 1));
    Ok(())
}

#[tokio::test]
async fn prenumbered_layout_prints_and_a_void_leaf_is_never_reused() -> Result<()> {
    let world = ready().await?;
    let first = issued(&world).await?;
    let original = cheques::sheet(&world.handle, &first.id, Some("en")).await?;
    assert_eq!(original["leaves"][0]["layout"]["date"]["top"], 10);
    assert_eq!(original["leaves"][0]["layout"]["payee"]["left"], 20);
    assert!(original["leaves"][0]["stub"].is_null());

    let account = banking::account(&world.handle, &world.account).await?;
    let mut settings = cheque_settings(&account);
    settings.prenumbered_cheques = true;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/cheque_book.toml"))
        .expect("valid screen");
    let print = screen
        .components
        .iter()
        .find(|c| c.id == "print")
        .expect("screen control");
    let offered = |account: &xlarge_module_bank::model::Account| {
        json!({"account": account})
            .pointer(print.properties["when"].as_str().expect("visibility path"))
            .expect("visibility path")
            .as_bool()
            .expect("prenumbering flag")
    };
    assert!(!offered(&account));
    settings.next_cheque_number = 100;
    settings.cheque_date_top = 11;
    settings.cheque_date_left = 141;
    settings.cheque_payee_top = 32;
    settings.cheque_payee_left = 22;
    settings.cheque_amount_top = 33;
    settings.cheque_amount_left = 143;
    settings.cheque_words_top = 54;
    settings.cheque_words_left = 24;
    settings.cheque_memo_top = 75;
    settings.cheque_memo_left = 25;
    settings.cheque_print_stub = true;
    banking::change_cheque_settings(&world.ctx, settings).await?;
    assert!(offered(
        &banking::account(&world.handle, &world.account).await?
    ));
    let second = issued(&world).await?;

    let printed = cheques::print_prenumbered(
        &world.ctx,
        PrintPrenumbered {
            id: world.account.clone(),
            cheques: vec![second.id.clone(), first.id.clone()],
            first_number: Some("00100".into()),
            language: Some("en".into()),
        },
    )
    .await?;
    let rows = printed["rows"].as_array().expect("two printed leaves");
    assert_eq!(rows[0]["number"], "00100");
    assert_eq!(rows[1]["number"], "00101");
    assert_eq!(rows[0]["layout"]["date"]["top"], 11);
    assert_eq!(rows[0]["layout"]["date"]["left"], 141);
    assert_eq!(rows[0]["layout"]["payee"]["top"], 32);
    assert_eq!(rows[0]["layout"]["payee"]["left"], 22);
    assert_eq!(rows[0]["layout"]["amount"]["top"], 33);
    assert_eq!(rows[0]["layout"]["amount"]["left"], 143);
    assert_eq!(rows[0]["layout"]["words"]["top"], 54);
    assert_eq!(rows[0]["layout"]["words"]["left"], 24);
    assert_eq!(rows[0]["layout"]["memo"]["top"], 75);
    assert_eq!(rows[0]["layout"]["memo"]["left"], 25);
    assert_eq!(rows[0]["stub"]["number"], "00100");
    assert_eq!(
        banking::account(&world.handle, &world.account)
            .await?
            .next_cheque_number,
        102
    );
    let leaf = cheques::sheet(&world.handle, &second.id, Some("en")).await?;
    assert_eq!(leaf["printed"]["heading"][0]["value"], "00100");
    assert_eq!(leaf["leaves"][0]["layout"]["memo"]["left"], 25);

    let err = cheques::print_prenumbered(
        &world.ctx,
        PrintPrenumbered {
            id: world.account.clone(),
            cheques: vec![second.id.clone()],
            first_number: None,
            language: None,
        },
    )
    .await
    .expect_err("a payment keeps its one printed leaf");
    assert_eq!(err.code, "bank.cheque_already_printed");

    let third = issued(&world).await?;
    let err = cheques::print_prenumbered(
        &world.ctx,
        PrintPrenumbered {
            id: world.account.clone(),
            cheques: vec![third.id.clone()],
            first_number: Some("00101".into()),
            language: None,
        },
    )
    .await
    .expect_err("a used number is refused");
    assert_eq!(err.code, "bank.cheque_number_used");

    let voided = cheques::void_leaf(
        &world.ctx,
        VoidLeaf {
            id: world.account.clone(),
            number: "00100".into(),
            language: Some("en".into()),
        },
    )
    .await?;
    assert_eq!(voided["state"], "void");
    assert_eq!(voided["number"], "00100");
    let err = cheques::print_prenumbered(
        &world.ctx,
        PrintPrenumbered {
            id: world.account.clone(),
            cheques: vec![third.id.clone()],
            first_number: Some("00100".into()),
            language: None,
        },
    )
    .await
    .expect_err("void never makes a number available");
    assert_eq!(err.code, "bank.cheque_number_used");
    let next = cheques::print_prenumbered(
        &world.ctx,
        PrintPrenumbered {
            id: world.account.clone(),
            cheques: vec![third.id.clone()],
            first_number: None,
            language: None,
        },
    )
    .await?;
    assert_eq!(next["rows"][0]["number"], "102");
    let leaves = cheques::leaves(&world.handle, &world.account, Some("en")).await?;
    assert_eq!(leaves.len(), 3);
    assert_eq!(leaves[0]["state"], "void");
    assert_eq!(leaves[0]["number"], "00100");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_prenumbered_batches_never_duplicate_a_leaf() -> Result<()> {
    let world = ready().await?;
    let account = banking::account(&world.handle, &world.account).await?;
    let mut settings = cheque_settings(&account);
    settings.prenumbered_cheques = true;
    banking::change_cheque_settings(&world.ctx, settings).await?;
    let mut payments = Vec::new();
    for _ in 0..8 {
        payments.push(issued(&world).await?);
    }
    let mut tasks = Vec::new();
    for pair in payments.chunks(2) {
        let ctx = world.ctx.clone();
        let account = world.account.clone();
        let ids = pair.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        tasks.push(tokio::spawn(async move {
            let printed = cheques::print_prenumbered(
                &ctx,
                PrintPrenumbered {
                    id: account,
                    cheques: ids,
                    first_number: None,
                    language: None,
                },
            )
            .await?;
            let rows = printed["rows"].as_array().expect("a printed pair");
            let first = rows[0]["number"]
                .as_str()
                .expect("a number")
                .parse::<i64>()
                .expect("digits");
            let second = rows[1]["number"]
                .as_str()
                .expect("a number")
                .parse::<i64>()
                .expect("digits");
            assert_eq!(second, first + 1, "each batch keeps its payment order");
            Ok::<_, AppError>(vec![first, second])
        }));
    }
    let mut numbers = Vec::new();
    for task in tasks {
        numbers.extend(task.await.expect("a concurrent print finishes")?);
    }
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=8).collect::<Vec<_>>());
    assert_eq!(
        banking::account(&world.handle, &world.account)
            .await?
            .next_cheque_number,
        9
    );
    assert_eq!(
        cheques::leaves(&world.handle, &world.account, None)
            .await?
            .len(),
        8
    );
    Ok(())
}

/// Undone at the version the line stands at now.
async fn undone(ctx: &Ctx, line: &str) -> Result<xlarge_module_bank::model::Line> {
    let now = banking::line(ctx.handle(), line).await?;
    let at = At {
        id: now.id,
        version: now.version,
    };
    banking::undo(ctx, at).await
}

/// The payment was voided on its invoice after the match. Undoing the match
/// opens the line and touches nothing else, and the line pays the invoice
/// again.
#[tokio::test]
async fn a_line_whose_payment_was_voided_on_the_invoice_is_opened_and_matched_again() -> Result<()>
{
    let world = ready().await?;
    let invoice = an_invoice(&world, None, "1000").await?;
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "Deniz Su")).await?;
    let matching = |version| Matching {
        id: line.id.clone(),
        version,
        invoice: invoice.row.id.clone(),
    };
    let matched = banking::confirm(&world.ctx, matching(line.version)).await?;
    let id = matched.payment.clone().expect("the line's payment");
    let payment = collections::payment(&world.handle, &id).await?;
    let voided = collections::void_payment(
        &world.ctx,
        xlarge_module_invoice::model::Voiding {
            id: id.clone(),
            version: payment.version,
            void_reason: Some("Entered twice".into()),
        },
    )
    .await?;
    let before = invoices::get(&world.handle, &invoice.row.id).await?;
    let now = banking::line(&world.handle, &line.id).await?;
    assert!(banking::payment_voided(&world.ctx, &now).await?);
    assert!(
        !banking::payment_voided(&world.ctx, &line).await?,
        "never matched"
    );

    let opened = undone(&world.ctx, &line.id).await?;
    assert_eq!(
        (opened.state.as_str(), opened.payment.clone()),
        ("open", None)
    );
    let still = collections::payment(&world.handle, &id).await?;
    assert_eq!(still.void_reason.as_deref(), Some("Entered twice"));
    assert_eq!(
        (still.voided_at, still.version),
        (voided.voided_at, voided.version)
    );
    let after = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(
        after.row.version, before.row.version,
        "the invoice did not move"
    );

    let again = banking::confirm(&world.ctx, matching(opened.version)).await?;
    assert_ne!(again.payment, Some(id));
    let paid = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(paid.open, d("0"));
    assert_eq!(paid.payments.iter().filter(|one| one.live).count(), 1);
    Ok(())
}

/// The match undone twice and the payment voided on the invoice, all at once:
/// the line is opened once and the payment voided once.
#[tokio::test]
async fn a_match_undone_while_its_payment_is_voided_opens_the_line_once() -> Result<()> {
    for _ in 0..5 {
        let world = ready().await?;
        let invoice = an_invoice(&world, None, "1000").await?;
        let line =
            banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "Deniz Su")).await?;
        let matched = banking::confirm(
            &world.ctx,
            Matching {
                id: line.id.clone(),
                version: line.version,
                invoice: invoice.row.id.clone(),
            },
        )
        .await?;
        let id = matched.payment.clone().expect("the line's payment");
        let payment = collections::payment(&world.handle, &id).await?;
        let at = || At {
            id: line.id.clone(),
            version: matched.version,
        };
        let (one, other, _voided) = tokio::join!(
            banking::undo(&world.ctx, at()),
            banking::undo(&world.ctx, at()),
            collections::void_payment(
                &world.ctx,
                xlarge_module_invoice::model::Voiding {
                    id: id.clone(),
                    version: payment.version,
                    void_reason: Some("Entered twice".into()),
                },
            )
        );
        assert_eq!(
            usize::from(one.is_ok()) + usize::from(other.is_ok()),
            1,
            "{one:?} {other:?}"
        );
        let now = banking::line(&world.handle, &line.id).await?;
        assert_eq!(
            (now.state.as_str(), now.version),
            ("open", matched.version + 1)
        );
        let after = collections::payment(&world.handle, &id).await?;
        assert_eq!((after.live, after.version), (false, payment.version + 1));
        let after = invoices::get(&world.handle, &invoice.row.id).await?;
        assert_eq!(after.open, d("1200"));
    }
    Ok(())
}

/// The same for money out: the supplier's payment stays voided as it was, and
/// the books hear of it once.
#[tokio::test]
async fn a_line_whose_supplier_payment_was_voided_is_opened_and_matched_again() -> Result<()> {
    use xlarge_module_purchase::payments;

    let world = buying().await?;
    let (invoice, open) = billed(&world, &world.supplier, "10", "100", None, "SUP-1").await?;
    let line =
        banking::add_line(&world.owner, money_out(&world, "OUT-1", open, "Reagent Co")).await?;
    let matching = |version| Matching {
        id: line.id.clone(),
        version,
        invoice: invoice.clone(),
    };
    let matched = banking::confirm(&world.owner, matching(line.version)).await?;
    let id = matched.payment.clone().expect("the line's payment");
    let payment = payments::payment(&world.handle, &id).await?;
    let voided = payments::void(
        &world.owner,
        xlarge_module_purchase::model::VoidSupplierPayment {
            id: id.clone(),
            version: payment.version,
            void_reason: Some("Entered twice".into()),
        },
    )
    .await?;

    let opened = undone(&world.owner, &line.id).await?;
    assert_eq!(
        (opened.state.as_str(), opened.payment.clone()),
        ("open", None)
    );
    let still = payments::payment(&world.handle, &id).await?;
    assert_eq!(still.void_reason.as_deref(), Some("Entered twice"));
    assert_eq!(still.version, voided.version);
    let kinds = book_kinds(&world.handle).await?;
    let back = |kind: &&String| kind.as_str() == "supplier.payment.transfer_back";
    assert_eq!(kinds.iter().filter(back).count(), 1, "{kinds:?}");

    banking::confirm(&world.owner, matching(opened.version)).await?;
    let paid = payments::settled(&world.handle, &invoice).await?;
    assert!(paid.open.is_zero());
    assert_eq!(paid.payments.iter().filter(|one| one.live).count(), 1);
    Ok(())
}

#[tokio::test]
async fn an_undo_with_a_lost_reply_finds_the_open_line() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, None, "1000").await?;
    let line =
        banking::add_line(&world.ctx, a_line(&world, Some("B-1"), "1200", "Deniz Su")).await?;
    let matched = banking::confirm(
        &world.ctx,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.row.id,
        },
    )
    .await?;
    let opened = xlarge_platform::db::reply_lost(
        |body| body.contains("SET state = 'open'"),
        undone(&world.ctx, &line.id),
    )
    .await?;
    assert_eq!(opened.state, "open");
    assert_eq!(opened.version, matched.version + 1);
    assert!(opened.payment.is_none());
    assert!(
        !collections::payment(&world.handle, &matched.payment.expect("payment"))
            .await?
            .live
    );
    Ok(())
}
