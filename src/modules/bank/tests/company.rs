//! A bank account belongs to one company (spec 189). Statement lines, cheques,
//! reconcile rules and matches follow that company. A person in one company
//! does not read or change another's. A line does not pay another company's
//! invoice. A row written before the field still reads as `company:the`. An
//! invoice is issued with its own company's account.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_bank::model::{
    Account, At, ChequeSettingsChange, LineFilter, Matching, NewAccount, NewCheque, NewLine,
    NewRule, PrintPrenumbered, RuleChange,
};
use xlarge_module_bank::{banking, cheques, reconcile};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine as InvoiceLine};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn page() -> Page {
    Page {
        cursor: None,
        limit: None,
        query: None,
    }
}

fn account(name: &str, iban: &str) -> NewAccount {
    NewAccount {
        name: name.into(),
        bank: "Ziraat".into(),
        iban: iban.into(),
        currency: None,
        ledger_account: "102".into(),
    }
}

fn cheque_settings(account: &Account) -> ChequeSettingsChange {
    ChequeSettingsChange {
        id: account.id.clone(),
        version: account.version,
        prenumbered_cheques: true,
        next_cheque_number: 100,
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
        cheque_print_stub: false,
    }
}

async fn books() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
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
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_bank::migrate(&handle).await?;
    Ok((db, handle))
}

async fn person(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn company_of(handle: &Handle, table: &str, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company) FROM type::record('{table}', $id)"
        ))
        .bind(("id", id.to_string()))
        .await?;
    response.take(0).map_err(Into::into)
}

#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_bank() -> Result<()> {
    let (db, handle) = books().await?;
    let north = person(&db, &handle, "mia@north.example", Role::Owner).await?;
    let kept = banking::add_account(&north, account("Main", "TR330006100519786457841326")).await?;
    assert_eq!(kept.company, "the");
    let line = banking::add_line(
        &north,
        NewLine {
            account: kept.id.clone(),
            bank_id: Some("B-1".into()),
            day: "2026-09-30".into(),
            amount: d("100"),
            direction: Some("in".into()),
            description: Some("EFT".into()),
            counterparty: None,
            balance: None,
        },
    )
    .await?;
    assert_eq!(line.company, "the");
    let cheque = cheques::add(
        &north,
        NewCheque {
            kind: "received".into(),
            partner: None,
            bank: "Ziraat".into(),
            account: None,
            number: "001".into(),
            amount: d("100"),
            currency: None,
            due_on: "2026-12-01".into(),
            note: None,
        },
    )
    .await?;
    assert_eq!(cheque.company, "the");
    let rule = reconcile::add(
        &north,
        NewRule {
            name: "Rent".into(),
            text: Some("EFT".into()),
            amount: None,
            direction: Some("in".into()),
            account: "102".into(),
            partner: None,
        },
    )
    .await?;
    assert_eq!(rule.company, "the");
    let proposal = reconcile::proposals(&north, &line.id)
        .await?
        .into_iter()
        .next()
        .expect("the rule fits its own company's line");
    let matched = reconcile::confirm(&north, &proposal.id, line.version).await?;
    assert_eq!(matched.company, "the");

    handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let south_user = identity::create_user(
        &handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &south_user.id).await?;
    let grant = identity::sign_in(&handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    assert_eq!(
        banking::account(south.handle(), &kept.id)
            .await
            .expect_err("south does not open the account")
            .code,
        "bank.no_such_account"
    );
    assert_eq!(
        banking::line(south.handle(), &line.id)
            .await
            .expect_err("south does not open the line")
            .code,
        "bank.no_such_line"
    );
    assert_eq!(
        cheques::get(south.handle(), &cheque.id)
            .await
            .expect_err("south does not open the cheque")
            .code,
        "bank.no_such_cheque"
    );
    assert_eq!(
        reconcile::update(
            &south,
            RuleChange {
                id: rule.id.clone(),
                version: rule.version,
                name: "Stolen".into(),
                text: Some("EFT".into()),
                amount: None,
                direction: Some("in".into()),
                account: "102".into(),
                partner: None,
                archived: false,
            },
        )
        .await
        .expect_err("south does not change the rule")
        .code,
        "bank.no_such_rule"
    );
    assert!(
        banking::accounts(south.handle(), page())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        banking::lines(
            south.handle(),
            page(),
            LineFilter {
                state: Some("all".into()),
            },
        )
        .await?
        .rows
        .is_empty()
    );
    assert!(
        cheques::list(south.handle(), page(), LineFilter::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(reconcile::list(south.handle()).await?.is_empty());
    assert_eq!(
        banking::ignore(
            &south,
            At {
                id: line.id.clone(),
                version: line.version,
            },
            true,
        )
        .await
        .expect_err("south does not set the line aside")
        .code,
        "bank.no_such_line"
    );

    let reading = south.handle().company_read();
    for table in [
        "bank_account",
        "bank_line",
        "cheque",
        "cheque_leaf",
        "bank_reconcile_rule",
        "bank_reconciliation",
    ] {
        let mut response = reading
            .conn()
            .query(format!("SELECT id FROM {table}"))
            .await?;
        let rows: Vec<serde_json::Value> = response.take(0)?;
        assert!(
            rows.is_empty(),
            "{table} is visible from the other company: {rows:?}"
        );
    }
    reading
        .conn()
        .query(
            "UPDATE type::record('bank_account', $id) SET name = 'stolen', version = version + 1",
        )
        .bind(("id", kept.id.clone()))
        .await
        .ok();
    let still = banking::account(north.handle(), &kept.id).await?;
    assert_eq!(still.name, "Main");

    let theirs = banking::add_account(&south, account("South", "DE89370400440532013000")).await?;
    assert_eq!(theirs.company, "south");
    assert_eq!(
        company_of(&handle, "bank_account", &theirs.id).await?,
        Some("south".to_string())
    );
    let north_again = banking::accounts(north.handle(), page()).await?;
    assert_eq!(north_again.rows.len(), 1);
    assert_eq!(north_again.rows[0].id, kept.id);
    Ok(())
}

#[tokio::test]
async fn a_row_from_before_the_field_reads_as_the_company() -> Result<()> {
    let (db, handle) = books().await?;
    let north = person(&db, &handle, "mia@north.example", Role::Owner).await?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON bank_account")
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "CREATE bank_account:old SET name = 'Old', bank = 'Ziraat',
                 iban = 'DE89370400440532013000', ledger_account = '102';",
        )
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON bank_account TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let found = banking::account(north.handle(), "old").await?;
    assert_eq!(found.name, "Old");
    assert_eq!(found.company, "the");
    xlarge_module_bank::migrate(&handle).await?;
    let again = banking::account(north.handle(), "old").await?;
    assert_eq!(again.name, "Old");
    assert_eq!(again.company, "the");
    Ok(())
}

async fn selling() -> Result<(Db, Handle, Ctx, String, String)> {
    let db = Db::in_memory().await?;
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
    Ok((db, handle, ctx, grant.token, customer))
}

async fn issue(ctx: &Ctx, customer: &str) -> Result<Invoice> {
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: customer.to_string(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        ctx,
        InvoiceLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("1000"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// A line pays an invoice of its own company only. The amount would fit, and
/// the person belongs to both companies. A rule of the other company does not
/// propose itself for the line. A line written while working in one company,
/// onto the other company's account, takes the account's company.
#[tokio::test]
async fn a_line_does_not_pay_another_companys_invoice() -> Result<()> {
    let (db, handle, ctx, token, customer) = selling().await?;
    let kept = banking::add_account(&ctx, account("Main", "TR330006100519786457841326")).await?;
    let user = ctx.principal().user.clone();
    let session = ctx.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let home = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    let session = home.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let invoice = issue(&south, &customer).await?;
    let south_account = banking::add_account(
        &south,
        NewAccount {
            name: "South".into(),
            bank: "Ziraat".into(),
            iban: "DE89370400440532013000".into(),
            currency: Some("EUR".into()),
            ledger_account: "102".into(),
        },
    )
    .await?;
    assert_eq!(south_account.company, "south");
    let rule = reconcile::add(
        &south,
        NewRule {
            name: "Incoming".into(),
            text: Some("EFT".into()),
            amount: None,
            direction: Some("in".into()),
            account: "102".into(),
            partner: None,
        },
    )
    .await?;
    assert_eq!(rule.company, "south");

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    assert_eq!(back.current_company().as_deref(), Some("the"));
    let followed = banking::add_line(
        &back,
        NewLine {
            account: south_account.id.clone(),
            bank_id: Some("S-1".into()),
            day: "2026-09-30".into(),
            amount: d("10"),
            direction: Some("in".into()),
            description: Some("EFT".into()),
            counterparty: None,
            balance: None,
        },
    )
    .await?;
    assert_eq!(
        followed.company, "south",
        "a line takes the account's company, not the company the session is working in"
    );

    let line = banking::add_line(
        &back,
        NewLine {
            account: kept.id.clone(),
            bank_id: Some("B-1".into()),
            day: "2026-09-30".into(),
            amount: invoice.open,
            direction: Some("in".into()),
            description: Some("EFT".into()),
            counterparty: Some("Deniz Su".into()),
            balance: None,
        },
    )
    .await?;
    assert_eq!(line.company, "the");
    let suggested = banking::suggestions(&back, &line.id).await?;
    assert!(
        suggested.iter().all(|row| row.invoice != invoice.row.id),
        "the other company's invoice is not offered"
    );
    let err = banking::confirm(
        &back,
        Matching {
            id: line.id.clone(),
            version: line.version,
            invoice: invoice.row.id.clone(),
        },
    )
    .await
    .expect_err("another company's invoice");
    assert_eq!(err.code, "bank.other_company");
    let still = banking::line(back.handle(), &line.id).await?;
    assert_eq!(still.state, "open");
    assert!(
        reconcile::proposals(&back, &line.id).await?.is_empty(),
        "a rule of the other company does not match this line"
    );
    let err = reconcile::confirm(&back, &format!("{}#{}", line.id, rule.id), line.version)
        .await
        .expect_err("the other company's rule");
    assert_eq!(err.code, "bank.rule_does_not_fit");
    Ok(())
}

#[tokio::test]
async fn prenumbered_leaf_numbers_are_separate_in_each_company() -> Result<()> {
    let (db, handle) = books().await?;
    let north = person(&db, &handle, "owner@north.example", Role::Owner).await?;
    let north_account =
        banking::add_account(&north, account("North", "TR330006100519786457841326")).await?;
    banking::change_cheque_settings(&north, cheque_settings(&north_account)).await?;
    let north_cheque = cheques::add(
        &north,
        NewCheque {
            kind: "issued".into(),
            partner: None,
            bank: "Ziraat".into(),
            account: Some(north_account.id.clone()),
            number: String::new(),
            amount: d("100"),
            currency: None,
            due_on: "2026-12-01".into(),
            note: None,
        },
    )
    .await?;

    handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let south_user = identity::create_user(
        &handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &south_user.id).await?;
    let grant = identity::sign_in(&handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let south_account =
        banking::add_account(&south, account("South", "DE89370400440532013000")).await?;
    banking::change_cheque_settings(&south, cheque_settings(&south_account)).await?;
    let south_cheque = cheques::add(
        &south,
        NewCheque {
            kind: "issued".into(),
            partner: None,
            bank: "Ziraat".into(),
            account: Some(south_account.id.clone()),
            number: String::new(),
            amount: d("100"),
            currency: Some("EUR".into()),
            due_on: "2026-12-01".into(),
            note: None,
        },
    )
    .await?;

    for (ctx, account, cheque) in [
        (&north, &north_account, &north_cheque),
        (&south, &south_account, &south_cheque),
    ] {
        let printed = cheques::print_prenumbered(
            ctx,
            PrintPrenumbered {
                id: account.id.clone(),
                cheques: vec![cheque.id.clone()],
                first_number: Some("100".into()),
                language: None,
            },
        )
        .await?;
        assert_eq!(printed["rows"][0]["number"], "100");
        assert_eq!(printed["rows"][0]["layout"]["printStub"], false);
    }
    let north_leaves = cheques::leaves(north.handle(), &north_account.id, None).await?;
    let south_leaves = cheques::leaves(south.handle(), &south_account.id, None).await?;
    assert_eq!(north_leaves.len(), 1);
    assert_eq!(south_leaves.len(), 1);
    assert_eq!(north_leaves[0]["number"], "100");
    assert_eq!(south_leaves[0]["number"], "100");
    assert_eq!(
        banking::account(north.handle(), &north_account.id)
            .await?
            .next_cheque_number,
        101
    );
    assert_eq!(
        banking::account(south.handle(), &south_account.id)
            .await?
            .next_cheque_number,
        101
    );
    let err = cheques::print_prenumbered(
        &south,
        PrintPrenumbered {
            id: north_account.id.clone(),
            cheques: vec![north_cheque.id.clone()],
            first_number: Some("100".into()),
            language: None,
        },
    )
    .await
    .expect_err("the other company's book stays behind the company wall");
    assert_eq!(err.code, "bank.no_such_account");
    let reading = south.handle().company_read();
    let mut response = reading.conn().query("SELECT id FROM cheque_leaf").await?;
    let visible: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(visible.len(), 1, "only south's leaf crosses its own rule");
    Ok(())
}

/// Two companies with an owner each, and a cheque of each due in two days.
async fn a_cheque_each(db: &Db, handle: &Handle) -> Result<Vec<(Ctx, &'static str)>> {
    let north = person(db, handle, "owner@north.example", Role::Owner).await?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let south = person(db, handle, "owner@south.example", Role::Owner).await?;
    identity::add_company_member(handle, "the", north.actor()).await?;
    identity::add_company_member(handle, "south", south.actor()).await?;
    let mut people = Vec::new();
    for (email, number) in [
        ("owner@north.example", "N-1"),
        ("owner@south.example", "S-1"),
    ] {
        let grant = identity::sign_in(handle, email, "a long enough password").await?;
        let ctx = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
        let soon = ctx.today().date + chrono::Days::new(2);
        cheques::add(
            &ctx,
            NewCheque {
                kind: "received".into(),
                partner: None,
                bank: "Ziraat".into(),
                account: None,
                number: number.into(),
                amount: d("10"),
                currency: None,
                due_on: soon.format("%Y-%m-%d").to_string(),
                note: None,
            },
        )
        .await?;
        people.push((ctx, number));
    }
    Ok(people)
}

/// A cheque falling due is told to the owner and the accountant of its own
/// company: another's do not read its number or its amount.
#[tokio::test]
async fn a_cheque_due_is_told_to_its_own_company() -> Result<()> {
    let (db, handle) = books().await?;
    let people = a_cheque_each(&db, &handle).await?;
    let server = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    assert_eq!(cheques::due_notice(&server).await?, 2);
    for (ctx, own) in people {
        let told = xlarge_platform::notify::unread(ctx.handle(), ctx.actor(), Role::Owner).await?;
        let numbers: Vec<_> = told
            .iter()
            .filter_map(|notice| notice.params.as_ref()?["number"].as_str())
            .collect();
        // As the owner, and as whoever keeps the books.
        assert_eq!(numbers, [own, own]);
    }
    Ok(())
}

/// A company with no owner, no accountant and nobody above one leaves its
/// cheques to the workspace's owner, who is told of each once, on whichever
/// day the notice is run again.
#[tokio::test]
async fn a_cheque_nobody_of_its_company_hears_of_is_told_to_the_owner_once() -> Result<()> {
    let (db, handle) = books().await?;
    let people = a_cheque_each(&db, &handle).await?;
    handle
        .conn()
        .query("UPDATE app_user SET state = 'disabled' WHERE email = 'owner@south.example'")
        .await?
        .check()?;
    let server = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let (north, _) = &people[0];
    for _ in 0..2 {
        cheques::due_notice(&server).await?;
        let told =
            xlarge_platform::notify::unread(north.handle(), north.actor(), Role::Owner).await?;
        let of_south = told
            .iter()
            .filter(|notice| {
                notice
                    .params
                    .as_ref()
                    .is_some_and(|said| said["number"] == "S-1")
            })
            .count();
        assert_eq!(of_south, 1, "{told:?}");
    }
    Ok(())
}

/// The account an invoice is issued with is its own company's.
/// A person in both companies issues for the second, which has
/// no lira account: the first company's account is not named. Once the second
/// has its own, its next invoice names that one, its earlier invoice keeps
/// naming none, and the first company's invoice keeps its own.
#[tokio::test]
async fn an_invoice_is_issued_with_its_own_companys_account() -> Result<()> {
    xlarge_module_invoice::payee::wire(&xlarge_module_bank::payee::COMPANY_ACCOUNT);
    let (db, handle, unbanked, token, customer) = selling().await?;
    // A workspace without bank names no account, and is not asked.
    let without = issue(&unbanked, &customer).await?;
    assert_eq!(without.row.seller_iban, None);
    xlarge_platform::entitlement::grant(&db, "acme", "bank", None, None).await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    banking::add_account(&ctx, account("Main", "TR330006100519786457841326")).await?;
    let home_invoice = issue(&ctx, &customer).await?;
    assert_eq!(
        home_invoice.row.seller_iban.as_deref(),
        Some("TR330006100519786457841326")
    );
    let user = ctx.principal().user.clone();
    let session = ctx.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let home = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    let session = home.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    let before = issue(&south, &customer).await?;
    assert_eq!(
        before.row.seller_iban, None,
        "the other company's account was named"
    );

    banking::add_account(&south, account("South", "TR320010009999901234567890")).await?;
    let after = issue(&south, &customer).await?;
    assert_eq!(
        after.row.seller_iban.as_deref(),
        Some("TR320010009999901234567890")
    );
    let before = invoices::get(&handle, &before.row.id).await?;
    assert_eq!(
        before.row.seller_iban, None,
        "an issued invoice took an account"
    );
    let home_invoice = invoices::get(&handle, &home_invoice.row.id).await?;
    assert_eq!(
        home_invoice.row.seller_iban.as_deref(),
        Some("TR330006100519786457841326")
    );
    Ok(())
}
