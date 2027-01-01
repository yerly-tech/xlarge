//! An entry written before it named a company still reads as it did, under
//! `company:the` (spec 189). The field arrives by migration and an entry is
//! never rewritten.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_accounting::model::{
    AdjustmentLine, LedgerKind, NewAdjustment, NewEntry, NewLine, Reversing,
};
use xlarge_module_accounting::posting;
use xlarge_module_accounting::statements::{self, ConsolidatedRow, Range};
use xlarge_module_accounting::{check, intake, ledger};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{At, InvoiceFilter};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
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

fn hand(description: &str) -> NewEntry {
    NewEntry {
        year_end: None,
        day: Some("2026-09-30".into()),
        description: description.into(),
        lines: vec![
            NewLine {
                account: "100".into(),
                partner: None,
                debit: Some(Decimal::from(10)),
                credit: None,
                note: None,
            },
            NewLine {
                account: "102".into(),
                partner: None,
                debit: None,
                credit: Some(Decimal::from(10)),
                note: None,
            },
        ],
    }
}

fn shows(rows: &[xlarge_module_accounting::model::Entry], number: &str) -> bool {
    rows.iter().any(|row| row.number == number)
}

#[tokio::test]
async fn an_entry_from_before_the_field_still_reads() -> Result<()> {
    let world = ready().await?;
    let written = ledger::add_entry(&world.ctx, hand("cash to the bank")).await?;
    assert_eq!(written.debit, Decimal::from(10));
    assert_eq!(written.credit, Decimal::from(10));

    // A row the field never touched: drop the definition, write it the way
    // the table used to, then put the definition back. That is the migration.
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON journal_entry;
             CREATE journal_entry SET number = 'OLD-1', day = '2026-09-30', period = '2026-09',
                 description = 'before companies', source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 10dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 10dec }
                 ],
                 created_by = $by;
             DEFINE FIELD OVERWRITE company ON journal_entry TYPE record<company>
                 DEFAULT type::record('company', 'the') READONLY;",
        )
        .bind(("cash", cash))
        .bind(("bank", bank))
        .bind(("by", world.ctx.actor().to_string()))
        .await?
        .check()?;

    let listed = ledger::entries(world.ctx.handle(), Page::default()).await?;
    assert!(shows(&listed.rows, &written.number));
    assert!(shows(&listed.rows, "OLD-1"));
    let again = ledger::entry(world.ctx.handle(), &written.id).await?;
    assert_eq!(again.number, written.number);
    assert_eq!(again.description, "cash to the bank");
    assert_eq!(again.debit, written.debit);
    assert_eq!(again.credit, written.credit);
    let old = listed
        .rows
        .iter()
        .find(|row| row.number == "OLD-1")
        .expect("the old entry");
    assert_eq!(old.description, "before companies");
    assert_eq!(old.debit, Decimal::from(10));
    assert_eq!(old.credit, Decimal::from(10));

    let trial = statements::trial_balance(
        &world.ctx,
        Range {
            from: Some("2026-09-30".into()),
            to: Some("2026-09-30".into()),
            ..Range::default()
        },
    )
    .await?;
    assert_eq!(trial.debit, trial.credit);
    assert_eq!(trial.debit, Decimal::from(20));

    // Applying the migration again leaves both entries where they were.
    xlarge_module_accounting::migrate(&world.handle).await?;
    let listed = ledger::entries(world.ctx.handle(), Page::default()).await?;
    assert!(shows(&listed.rows, &written.number));
    assert!(shows(&listed.rows, "OLD-1"));
    let again = ledger::entry(world.ctx.handle(), &written.id).await?;
    assert_eq!(again.debit, Decimal::from(10));
    let old = listed
        .rows
        .iter()
        .find(|row| row.number == "OLD-1")
        .expect("the old entry, after the migration ran again");
    assert_eq!(old.debit, Decimal::from(10));
    assert_eq!(old.description, "before companies");
    Ok(())
}

async fn company_named(handle: &Handle, description: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM journal_entry
             WHERE description = $description AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("description", description.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

async fn invoice_names(ctx: &Ctx) -> Result<Vec<String>> {
    let page = invoices::list(
        ctx.handle(),
        Page::default(),
        InvoiceFilter::default(),
        None,
    )
    .await?;
    let mut names: Vec<String> = page
        .rows
        .iter()
        .map(|row| row.customer_name.clone())
        .collect();
    names.sort();
    Ok(names)
}

async fn posted_company(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM journal_entry
             WHERE document = 'invoice:b' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

/// Two companies, through the door (spec 189). A person in A does not list,
/// read, change or post B. A person in both sees both.
#[tokio::test]
async fn a_person_sees_only_the_companies_they_are_in() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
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
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    posting::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &handle,
        NewUser {
            email: "ada@example.com".into(),
            name: "Ada".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let bey = identity::create_user(
        &handle,
        NewUser {
            email: "bey@example.com".into(),
            name: "Bey".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &ada.id).await?;
    identity::add_company_member(&handle, "the", &bey.id).await?;
    identity::add_company_member(&handle, "subsidiary", &bey.id).await?;
    let files = Store::in_memory();
    let ada_grant = identity::sign_in(&handle, "ada@example.com", "a long enough password").await?;
    let bey_grant = identity::sign_in(&handle, "bey@example.com", "a long enough password").await?;
    let ada_ctx = Ctx::open(&db, &files, "acme", &ada_grant.token).await?;
    let bey_ctx = Ctx::open(&db, &files, "acme", &bey_grant.token).await?;
    assert_eq!(ada_ctx.companies(), vec!["the".to_string()]);
    assert_eq!(bey_ctx.companies().len(), 2);

    let in_a = ledger::add_entry(&ada_ctx, hand("cash in a")).await?;
    // Bey's session starts in the alphabetically first company, the subsidiary.
    let in_b = ledger::add_entry(&bey_ctx, hand("cash in b")).await?;
    assert_eq!(
        company_named(&handle, "cash in a").await?,
        vec!["the".to_string()]
    );
    assert_eq!(
        company_named(&handle, "cash in b").await?,
        vec!["subsidiary".to_string()]
    );

    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user WHERE email = 'ada@example.com')[0];
             CREATE partner:a SET code = 'A', name = 'Ada Co', kind = 'customer';
             CREATE partner:b SET code = 'B', name = 'Bey Co', kind = 'customer';
             CREATE invoice:a SET number = 'EAR2026000000001', profile = 'earsiv',
                 state = 'draft', kind = 'sale', partner = partner:a,
                 company = type::record('company', 'the'),
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-09-30', due_on = '2026-10-30',
                 customer_name = 'Ada Co', customer_country = 'TR',
                 created_by = $owner, version = 1;
             CREATE invoice:b SET state = 'draft', kind = 'sale', partner = partner:b,
                 company = type::record('company', 'subsidiary'),
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-09-30', due_on = '2026-10-30',
                 customer_name = 'Bey Co', customer_country = 'TR',
                 created_by = $owner, version = 1;
             CREATE invoice_line:b SET invoice = invoice:b, position = 1,
                 description = 'Work', qty = 1dec, unit_price = 100dec,
                 discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
             UPDATE invoice:a SET state = 'issued', issued_on = '2026-09-30', version = 2;
             UPDATE invoice:b SET state = 'issued', number = 'EAR2026000000002',
                 profile = 'earsiv', issued_on = '2026-09-30', version = 2;",
        )
        .await?
        .check()?;

    assert_eq!(invoice_names(&ada_ctx).await?, vec!["Ada Co".to_string()]);
    assert_eq!(
        invoice_names(&bey_ctx).await?,
        vec!["Ada Co".to_string(), "Bey Co".to_string()]
    );
    let hidden = invoices::get(ada_ctx.handle(), "b")
        .await
        .expect_err("B's invoice");
    assert_eq!(hidden.code, "invoice.no_such_invoice");
    let refused = invoices::cancel(
        &ada_ctx,
        At {
            id: "b".into(),
            version: 2,
        },
    )
    .await
    .expect_err("changing B's invoice");
    assert_eq!(refused.code, "invoice.no_such_invoice");
    assert_eq!(
        invoices::get(bey_ctx.handle(), "b")
            .await?
            .row
            .customer_name,
        "Bey Co"
    );

    let listed = ledger::entries(ada_ctx.handle(), Page::default()).await?;
    // The number is per company, so the same text can sit on both books.
    // The id is what tells the two entries apart.
    assert!(listed.rows.iter().any(|row| row.id == in_a.id));
    assert!(!listed.rows.iter().any(|row| row.id == in_b.id));
    let both = ledger::entries(bey_ctx.handle(), Page::default()).await?;
    assert!(both.rows.iter().any(|row| row.id == in_a.id));
    assert!(both.rows.iter().any(|row| row.id == in_b.id));
    let missing = ledger::entry(ada_ctx.handle(), &in_b.id)
        .await
        .expect_err("B's entry");
    assert_eq!(missing.code, "accounting.no_such_entry");
    let unchanged = ledger::reverse(
        &ada_ctx,
        Reversing {
            id: in_b.id.clone(),
            day: None,
            reason: Some("no".into()),
        },
    )
    .await
    .expect_err("changing B's entry");
    assert_eq!(unchanged.code, "accounting.no_such_entry");

    posting::run(&ada_ctx).await?;
    assert!(posted_company(&handle).await?.is_empty());
    posting::run(&bey_ctx).await?;
    assert_eq!(
        posted_company(&handle).await?,
        vec!["subsidiary".to_string()]
    );

    // A draft Bey owns, so a later update is not refused by the issued-invoice
    // freeze. The session below does not use the helper's filter.
    handle
        .conn()
        .query(
            "CREATE invoice:draft SET state = 'draft', kind = 'sale', partner = partner:b,
                 company = type::record('company', 'subsidiary'),
                 currency = 'TRY', base_currency = 'TRY', places = 2,
                 written_on = '2026-09-30', due_on = '2026-10-30',
                 customer_name = 'Bey Draft', customer_country = 'TR',
                 created_by = type::record('app_user', $owner), version = 1;",
        )
        .bind(("owner", ada.id.clone()))
        .await?
        .check()?;
    let reading = ada_ctx.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT customer_name FROM invoice")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let seen: Vec<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        seen.contains("Ada Co"),
        "the company session still reads Ada's invoice; saw {seen}"
    );
    assert!(
        !seen.contains("Bey"),
        "a query on the company session with no helper filter still hides the other company; saw {seen}"
    );
    reading
        .conn()
        .query("UPDATE invoice:draft SET customer_name = 'Stolen', version = version + 1")
        .await
        .ok();
    let mut response = handle
        .conn()
        .query("SELECT VALUE customer_name FROM invoice:draft")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let draft: Option<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(draft.as_deref(), Some("Bey Draft"));

    // What another module told the books keeps to its company too: the check
    // names it, and the run posts it, for the people of that company.
    intake::keep(
        &bey_ctx,
        &json!({
            "document": "stock_scrap:b", "kind": "stock.scrap", "day": "2026-09-30",
            "reference": "SCRAP-B", "amount": "25", "company": "subsidiary",
        }),
    )
    .await?;
    intake::keep(
        &bey_ctx,
        &json!({
            "document": "supplier_payment:b", "kind": "supplier.payment.refused",
            "day": "2026-08-31", "reference": "REFUSED-B", "amount": "40",
            "company": "subsidiary",
        }),
    )
    .await?;
    ledger::close(
        &bey_ctx,
        serde_json::from_value(json!({ "id": "2026-08" })).expect("a month"),
    )
    .await?;
    let named = |findings: Vec<check::Finding>| -> Vec<String> {
        findings
            .into_iter()
            .map(|finding| finding.document)
            .filter(|document| document == "stock_scrap:b" || document == "supplier_payment:b")
            .collect()
    };
    assert!(named(check::findings(&ada_ctx).await?).is_empty());
    let mut told = named(check::findings(&bey_ctx).await?);
    told.sort();
    assert_eq!(told, ["stock_scrap:b", "supplier_payment:b"]);
    Ok(())
}

#[tokio::test]
async fn each_company_keeps_its_own_journal_sequence() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(&world.ctx, hand("first")).await?;
    let second = ledger::add_entry(&world.ctx, hand("second")).await?;
    assert_eq!(first.number, "YEV-2026-000001");
    assert_eq!(second.number, "YEV-2026-000002");

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    let owner = identity::get_user(&world.handle, "owner@example.com").await?;
    identity::add_company_member(&world.handle, "the", &owner.id).await?;
    identity::add_company_member(&world.handle, "subsidiary", &owner.id).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let there = Ctx::open(world.ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    let theirs = ledger::add_entry(&there, hand("theirs")).await?;
    assert_eq!(theirs.number, "YEV-2026-000001");

    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(&world.handle, &session, &owner.id, "the").await?;
    let back = Ctx::open(world.ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    let third = ledger::add_entry(&back, hand("third")).await?;
    assert_eq!(third.number, "YEV-2026-000003");
    Ok(())
}

async fn reversal_company(handle: &Handle, entry: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM journal_entry
             WHERE reverses = type::record('journal_entry', $id)",
        )
        .bind(("id", entry.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

/// A reversal is written into the company of the entry it mirrors.
/// The person may be working in another company they belong to, and the
/// night job is the machine, which is open and has no current company.
#[tokio::test]
async fn a_reversal_stays_in_the_entry_s_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    let owner = identity::get_user(&world.handle, "owner@example.com").await?;
    identity::add_company_member(&world.handle, "the", &owner.id).await?;
    identity::add_company_member(&world.handle, "subsidiary", &owner.id).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let there = Ctx::open(world.ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(there.current_company().as_deref(), Some("subsidiary"));
    let by_hand = ledger::add_entry(&there, hand("cash in the subsidiary")).await?;
    let by_night = ledger::add_entry(&there, hand("another in the subsidiary")).await?;
    assert_eq!(
        company_named(&world.handle, "cash in the subsidiary").await?,
        vec!["subsidiary".to_string()]
    );

    let session = there.principal().session.clone().expect("a session");
    identity::set_current_company(&world.handle, &session, &owner.id, "the").await?;
    let working = Ctx::open(world.ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(working.current_company().as_deref(), Some("the"));
    ledger::reverse(
        &working,
        Reversing {
            id: by_hand.id.clone(),
            day: None,
            reason: Some("wrong company".into()),
        },
    )
    .await?;
    assert_eq!(
        reversal_company(&world.handle, &by_hand.id).await?,
        vec!["subsidiary".to_string()]
    );

    let machine = Ctx::system(world.ctx.db(), &Store::in_memory(), "acme").await?;
    ledger::reverse(
        &machine,
        Reversing {
            id: by_night.id.clone(),
            day: Some("2026-11-17".into()),
            reason: None,
        },
    )
    .await?;
    assert_eq!(
        reversal_company(&world.handle, &by_night.id).await?,
        vec!["subsidiary".to_string()]
    );
    Ok(())
}

fn sized(description: &str, amount: i64) -> NewEntry {
    NewEntry {
        year_end: None,
        day: Some("2026-09-30".into()),
        description: description.into(),
        lines: vec![
            NewLine {
                account: "100".into(),
                partner: None,
                debit: Some(Decimal::from(amount)),
                credit: None,
                note: None,
            },
            NewLine {
                account: "102".into(),
                partner: None,
                debit: None,
                credit: Some(Decimal::from(amount)),
                note: None,
            },
        ],
    }
}

fn days() -> Range {
    Range {
        from: Some("2026-09-30".into()),
        to: Some("2026-09-30".into()),
        ..Range::default()
    }
}

fn side(row: &ConsolidatedRow, company: &str) -> (Decimal, Decimal, Decimal) {
    let column = row
        .columns
        .iter()
        .find(|column| column.company == company)
        .unwrap_or_else(|| panic!("{company}"));
    (column.debit, column.credit, column.balance)
}

/// The group trial balance adds every company's books, one column each.
/// A manager who belongs only to `the` still sees the subsidiary and the
/// quiet company. An accountant who belongs only to `the` is refused at
/// the door, and a direct call is refused in the handler's own words.
#[tokio::test]
async fn the_group_trial_balance_adds_every_company() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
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
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary';
             CREATE type::record('company', 'quiet') SET name = 'Quiet'",
        )
        .await?
        .check()?;
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let manager = identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let books = identity::create_user(
        &handle,
        NewUser {
            email: "books@example.com".into(),
            name: "Books".into(),
            role: Role::Accountant,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for company in ["the", "subsidiary", "quiet"] {
        identity::add_company_member(&handle, company, &owner.id).await?;
    }
    identity::add_company_member(&handle, "the", &manager.id).await?;
    identity::add_company_member(&handle, "the", &books.id).await?;

    let owner_grant =
        identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner_ctx = Ctx::open(&db, &Store::in_memory(), "acme", &owner_grant.token).await?;
    let session = owner_ctx.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    let in_the = Ctx::open(&db, &Store::in_memory(), "acme", &owner_grant.token).await?;
    let base = ledger::add_entry(&in_the, sized("cash in the", 10)).await?;
    ledger::adjust(
        &in_the,
        NewAdjustment {
            id: base.id,
            ledger: LedgerKind::TfrsIfrs,
            key: "the-tfrs".into(),
            day: Some("2026-09-30".into()),
            reason: "TFRS in the".into(),
            lines: vec![
                AdjustmentLine {
                    account: "100".into(),
                    partner: None,
                    debit_minor: Some(200),
                    credit_minor: None,
                    note: None,
                },
                AdjustmentLine {
                    account: "102".into(),
                    partner: None,
                    debit_minor: None,
                    credit_minor: Some(200),
                    note: None,
                },
            ],
        },
    )
    .await?;
    identity::set_current_company(&handle, &session, &owner.id, "subsidiary").await?;
    let in_sub = Ctx::open(&db, &Store::in_memory(), "acme", &owner_grant.token).await?;
    let base = ledger::add_entry(&in_sub, sized("cash in the subsidiary", 30)).await?;
    ledger::adjust(
        &in_sub,
        NewAdjustment {
            id: base.id,
            ledger: LedgerKind::TfrsIfrs,
            key: "subsidiary-tfrs".into(),
            day: Some("2026-09-30".into()),
            reason: "TFRS in the subsidiary".into(),
            lines: vec![
                AdjustmentLine {
                    account: "100".into(),
                    partner: None,
                    debit_minor: Some(500),
                    credit_minor: None,
                    note: None,
                },
                AdjustmentLine {
                    account: "102".into(),
                    partner: None,
                    debit_minor: None,
                    credit_minor: Some(500),
                    note: None,
                },
            ],
        },
    )
    .await?;

    let manager_grant =
        identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let manager_ctx = Ctx::open(&db, &Store::in_memory(), "acme", &manager_grant.token).await?;
    assert_eq!(manager_ctx.companies(), vec!["the".to_string()]);
    let own = statements::trial_balance(&manager_ctx, days()).await?;
    assert_eq!(own.debit, Decimal::from(10));
    assert_eq!(own.ledger, LedgerKind::VUK);
    let own_tfrs = statements::trial_balance(
        &manager_ctx,
        Range {
            ledger: LedgerKind::TfrsIfrs,
            ..days()
        },
    )
    .await?;
    assert_eq!(own_tfrs.debit, Decimal::from(12));
    assert_eq!(own_tfrs.credit, Decimal::from(12));

    let report = statements::consolidated_trial_balance(&manager_ctx, days()).await?;
    assert_eq!(
        report
            .companies
            .iter()
            .map(|company| (company.id.as_str(), company.name.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("quiet", "Quiet"),
            ("subsidiary", "Subsidiary"),
            ("the", "Acme"),
        ]
    );
    let cash = report
        .rows
        .iter()
        .find(|row| row.code == "100")
        .expect("cash");
    assert_eq!(
        side(cash, "quiet"),
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO)
    );
    assert_eq!(
        side(cash, "subsidiary"),
        (Decimal::from(30), Decimal::ZERO, Decimal::from(30))
    );
    assert_eq!(
        side(cash, "the"),
        (Decimal::from(10), Decimal::ZERO, Decimal::from(10))
    );
    assert_eq!(cash.debit, Decimal::from(40));
    let bank = report
        .rows
        .iter()
        .find(|row| row.code == "102")
        .expect("bank");
    assert_eq!(
        side(bank, "subsidiary"),
        (Decimal::ZERO, Decimal::from(30), Decimal::from(-30))
    );
    assert_eq!(bank.credit, Decimal::from(40));
    let total = report.rows.last().expect("the total");
    assert_eq!(total.kind, "total");
    assert_eq!(total.debit, Decimal::from(40));
    assert_eq!(total.credit, Decimal::from(40));
    assert_eq!(total.balance, Decimal::ZERO);
    assert_eq!(report.debit, Decimal::from(40));
    assert_eq!(report.credit, Decimal::from(40));
    assert_eq!(
        side(total, "quiet"),
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO)
    );
    let tfrs = statements::consolidated_trial_balance(
        &manager_ctx,
        Range {
            ledger: LedgerKind::TfrsIfrs,
            ..days()
        },
    )
    .await?;
    assert_eq!(tfrs.ledger, LedgerKind::TfrsIfrs);
    assert_eq!(tfrs.debit, Decimal::from(47));
    assert_eq!(tfrs.credit, Decimal::from(47));
    let tfrs_cash = tfrs
        .rows
        .iter()
        .find(|row| row.code == "100")
        .expect("TFRS cash");
    assert_eq!(
        side(tfrs_cash, "the"),
        (Decimal::from(12), Decimal::ZERO, Decimal::from(12))
    );
    assert_eq!(
        side(tfrs_cash, "subsidiary"),
        (Decimal::from(35), Decimal::ZERO, Decimal::from(35))
    );
    let owner_again = Ctx::open(&db, &Store::in_memory(), "acme", &owner_grant.token).await?;
    let owners = statements::consolidated_trial_balance(&owner_again, days()).await?;
    assert_eq!(owners.debit, report.debit);
    assert_eq!(owners.credit, report.credit);

    let mut registry = Registry::new();
    registry.add(xlarge_module_accounting::actions::definitions())?;
    let through = registry
        .call(
            &manager_ctx,
            "accounting.consolidated_trial_balance",
            json!({"from": "2026-09-30", "to": "2026-09-30"}),
        )
        .await?;
    assert_eq!(through["debit"], "40");
    assert_eq!(through["credit"], "40");
    assert_eq!(through["companies"].as_array().map(Vec::len), Some(3));

    let books_grant =
        identity::sign_in(&handle, "books@example.com", "a long enough password").await?;
    let books_ctx = Ctx::open(&db, &Store::in_memory(), "acme", &books_grant.token).await?;
    assert_eq!(books_ctx.companies(), vec!["the".to_string()]);
    let refused = registry
        .call(
            &books_ctx,
            "accounting.consolidated_trial_balance",
            json!({"from": "2026-09-30", "to": "2026-09-30"}),
        )
        .await
        .expect_err("an accountant in one company");
    assert_eq!(refused.code, "action.not_allowed");
    let direct = statements::consolidated_trial_balance(&books_ctx, days())
        .await
        .expect_err("the handler refuses the same person");
    assert_eq!(direct.code, "accounting.not_the_group");

    // Only the first company closes and carries 10. Its TFRS books
    // actually moved 12, and the subsidiary moved 30 (35 in TFRS).
    for (day, mark) in [("2026-12-31", "closing"), ("2027-01-01", "opening")] {
        let mut entry = sized("Year end", 10);
        entry.day = Some(day.into());
        entry.year_end = Some(mark.into());
        if mark == "closing" {
            entry.lines[0].account = "102".into();
            entry.lines[1].account = "100".into();
        }
        ledger::add_entry(&in_the, entry).await?;
    }
    for (ledger, own, group) in [(LedgerKind::VUK, 10, 40), (LedgerKind::TfrsIfrs, 12, 47)] {
        for (ctx, cash) in [(&manager_ctx, own), (&owner_ctx, group)] {
            let sheet = statements::balance_sheet(
                ctx,
                statements::At {
                    at: Some("2027-01-01".into()),
                    ledger,
                    ..Default::default()
                },
            )
            .await?;
            assert_eq!(
                (sheet.assets, sheet.sources),
                (Decimal::ZERO, Decimal::ZERO)
            );
            assert_eq!(
                sheet
                    .rows
                    .iter()
                    .find(|r| r.code == "100")
                    .expect("cash")
                    .amount,
                Decimal::from(cash)
            );
            assert_eq!(
                sheet.differences.len(),
                usize::from(ledger == LedgerKind::TfrsIfrs)
            );
        }
    }
    // September belongs to different financial years on the March sheet.
    handle
        .conn()
        .query("CREATE statement_year:the SET company=company:the, first_month='07'")
        .await?
        .check()?;
    for (ctx, amount) in [(&in_the, 11), (&in_sub, 17)] {
        let mut sale = sized("September sale", amount);
        sale.lines[1].account = "600".into();
        ledger::add_entry(ctx, sale).await?;
    }
    for ctx in [&in_the, &in_sub] {
        let sheet = statements::balance_sheet(
            ctx,
            statements::At {
                at: Some("2027-03-31".into()),
                ..Default::default()
            },
        )
        .await?;
        assert_eq!(
            (sheet.result, sheet.prior_result),
            (Decimal::from(11), Decimal::from(17))
        );
    }
    handle
        .conn()
        .query("DELETE statement_year:the WHERE company=company:the")
        .await?
        .check()?;
    // One tab is still showing the first company after the session switched.
    let for_first = json!({"at":"2027-03-31","company":"the","firstMonth":"07"});
    let saved = registry
        .call(&in_sub, "accounting.balance_sheet", for_first)
        .await?;
    assert_eq!(saved["company"], "the");
    for (ctx, month) in [(&in_the, "07"), (&in_sub, "01")] {
        let read = registry
            .call(ctx, "accounting.balance_sheet", json!({"at":"2027-03-31"}))
            .await?;
        assert_eq!(read["firstMonth"], month);
    }
    assert!(
        registry
            .call(
                &books_ctx,
                "accounting.balance_sheet",
                json!({"company":"subsidiary","firstMonth":"06"})
            )
            .await
            .is_err()
    );
    Ok(())
}

/// What waits for the books and what they refused, named by the check and
/// posted by the run, for a person of one company, somebody of both and the
/// night run. An entry that names no company is the first one's.
#[tokio::test]
async fn what_waits_for_the_books_is_its_own_company_s_to_see_and_post() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "accounting", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    posting::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let files = Store::in_memory();
    let mut people = Vec::new();
    for companies in [&["the"][..], &["south"][..], &["the", "south"][..]] {
        let email = format!("{}@example.com", companies.join("-"));
        let person = identity::create_user(
            &handle,
            NewUser {
                email: email.clone(),
                name: "Somebody".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        for company in companies {
            identity::add_company_member(&handle, company, &person.id).await?;
        }
        let grant = identity::sign_in(&handle, &email, "a long enough password").await?;
        people.push(Ctx::open(&db, &files, "acme", &grant.token).await?);
    }
    let [first, south, both] = &people[..] else {
        panic!("three people");
    };
    let mut registry = Registry::new();
    registry.add(xlarge_module_accounting::actions::definitions())?;

    let due = |document: &str, kind: &str, day: &str, company: Option<&str>| {
        json!({ "document": document, "kind": kind, "day": day, "reference": document,
                "amount": "25", "company": company })
    };
    for (document, company) in [
        ("scrap:first", Some("the")),
        ("scrap:unnamed", None),
        ("scrap:south", Some("south")),
    ] {
        intake::keep(both, &due(document, "stock.scrap", "2026-09-30", company)).await?;
    }
    for (document, company) in [("refused:first", "the"), ("refused:south", "south")] {
        let refused = due(
            document,
            "supplier.payment.refused",
            "2026-08-31",
            Some(company),
        );
        intake::keep(both, &refused).await?;
    }
    // One the drain has not reached: whoever runs the books collects it.
    xlarge_platform::event::publish(
        &handle,
        xlarge_platform::books::DUE,
        due("scrap:late", "stock.scrap", "2026-09-30", Some("the")),
    )
    .await?;
    registry
        .call(both, "accounting.close_period", json!({ "id": "2026-08" }))
        .await?;

    let named = async |who: &Ctx| -> Result<Vec<String>> {
        let told = registry.call(who, "accounting.findings", json!({})).await?;
        let mut named: Vec<String> = told["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["document"].as_str().expect("a document").to_string())
            .collect();
        named.sort();
        Ok(named)
    };
    let journal = async || -> Result<Vec<String>> {
        handle
            .conn()
            .query(
                "SELECT VALUE string::concat(document, ' ', record::id(company)) FROM journal_entry
                 WHERE document != NONE AND (ledger ?? 'VUK') = 'VUK' ORDER BY document",
            )
            .await?
            .take(0)
            .map_err(Into::into)
    };
    let of_first = ["refused:first", "scrap:first", "scrap:unnamed"];
    assert_eq!(named(first).await?, of_first);
    assert_eq!(named(south).await?, ["refused:south", "scrap:south"]);
    assert_eq!(named(both).await?.len(), 5);
    for (who, notes) in [(first, 2), (south, 1)] {
        let checked = registry.call(who, "accounting.check", json!({})).await?;
        assert_eq!(
            (&checked["errors"], &checked["notes"]),
            (&json!(1), &json!(notes))
        );
    }

    // The night run tells each company's people how many are in its own books.
    let server = Ctx::system(&db, &files, "acme").await?;
    let checked = registry
        .call(&server, "accounting.check", json!({}))
        .await?;
    assert_eq!(checked["errors"], json!(2));
    let mut found = handle
        .conn()
        .query(
            "SELECT company, role, params.count AS errors FROM notification
                 WHERE code = 'accounting.alert.findings' ORDER BY company, role",
        )
        .await?;
    let told: Vec<serde_json::Value> = found.take(0)?;
    let one = |company: &str, role: &str| json!({ "company": company, "role": role, "errors": 1 });
    assert_eq!(
        told,
        [
            one("south", "accountant"),
            one("south", "owner"),
            one("the", "accountant"),
            one("the", "owner"),
        ]
    );

    // South's person posts south's entry and says nothing of the rest.
    let ran = registry.call(south, "accounting.post", json!({})).await?;
    assert_eq!(
        (&ran["posted"], &ran["waiting"], &ran["refused"]),
        (&json!(1), &json!(0), &json!([])),
        "{ran}"
    );
    assert_eq!(journal().await?, ["scrap:south south"]);
    assert_eq!(named(south).await?, ["refused:south"]);
    let waiting = [
        "refused:first",
        "scrap:first",
        "scrap:late",
        "scrap:unnamed",
    ];
    assert_eq!(named(first).await?, waiting);

    // The first company's person posts theirs, the unnamed one with it.
    let ran = registry.call(first, "accounting.post", json!({})).await?;
    assert_eq!(ran["posted"], json!(3), "{ran}");
    let mut posted = journal().await?;
    posted.sort();
    assert_eq!(
        posted,
        [
            "scrap:first the",
            "scrap:late the",
            "scrap:south south",
            "scrap:unnamed the"
        ]
    );

    // The night run, and somebody of both, post both companies'.
    for (round, who) in [
        ("night", &Ctx::system(&db, &files, "acme").await?),
        ("both", both),
    ] {
        for company in ["the", "south"] {
            let document = format!("scrap:{round}:{company}");
            let entry = due(&document, "stock.scrap", "2026-09-30", Some(company));
            intake::keep(both, &entry).await?;
        }
        assert_eq!(posting::run(who).await?.posted, 2, "{round}");
        for company in ["the", "south"] {
            let written = format!("scrap:{round}:{company} {company}");
            assert!(journal().await?.contains(&written), "{written}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn year_turn_partial_wait_release() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_currency::actions::seed(handle).await?;
    xlarge_module_invoice::migrate(handle).await?;
    posting::seed(handle).await?;
    handle.conn().query("CREATE type::record('fiscal_period','2026-12') SET state='closed';
        FOR $code IN ['Desk','Van'] {
            CREATE type::record('posting_wait',$code) SET reference=$code, day='2026-12-31', amount=10dec,
            company=company:the, document=string::concat('fixed_asset:', $code, ':2026-12');
        }").await?.check()?;
    assert_eq!(check::check(&world.ctx).await?.errors, 2);
    handle
        .conn()
        .query("DELETE posting_wait:Desk WHERE company=company:the")
        .await?
        .check()?;
    // Replay the snapshot the job took before Desk was settled.
    let stale = [
        ("fixed_asset:Desk:2026-12", "Desk (2026-12)".into()),
        ("fixed_asset:Van:2026-12", "Van (2026-12)".into()),
    ];
    xlarge_platform::books::WAITS
        .tell_roles(handle, "the", &[Role::Owner], &stale)
        .await?;
    assert_eq!(check::check(&world.ctx).await?.errors, 1);
    let items:Vec<String>=handle.conn().query("SELECT VALUE params.items FROM notification WHERE company='the' AND code='accounting.alert.waits' AND read_at=NONE").await?.take(0)?;
    assert_eq!(items, ["Van (2026-12)"]);
    handle
        .conn()
        .query(
            "CREATE posting_wait:Car SET reference='Car', day='2026-12-31', amount=10dec,
        company=company:the, document='fixed_asset:Car:2026-12'",
        )
        .await?
        .check()?;
    for _ in 0..2 {
        assert_eq!(check::check(&world.ctx).await?.errors, 2);
    }
    let items:Vec<String>=handle.conn().query("SELECT VALUE params.items FROM notification WHERE company='the' AND code='accounting.alert.waits' AND read_at=NONE").await?.take(0)?;
    assert_eq!(items, ["Car (2026-12), Van (2026-12)"]);
    handle
        .conn()
        .query("DELETE posting_wait WHERE company=company:the")
        .await?
        .check()?;
    xlarge_platform::books::WAITS
        .tell_roles(handle, "the", &[Role::Owner], &stale)
        .await?;
    let live: Vec<String> = handle
        .conn()
        .query("SELECT VALUE user FROM notification WHERE company='the' AND read_at=NONE")
        .await?
        .take(0)?;
    assert!(live.is_empty());
    Ok(())
}

#[tokio::test]
async fn year_turn_wait_readers_follow_membership() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_currency::actions::seed(handle).await?;
    xlarge_module_invoice::migrate(handle).await?;
    posting::seed(handle).await?;
    let owner = &world.ctx.principal().user;
    handle
        .conn()
        .query(
            "CREATE company:south SET name='South';
        CREATE type::record('fiscal_period','2026-12') SET state='closed';
        CREATE posting_wait:Desk SET reference='Desk', day='2026-12-31', amount=10dec,
        company=company:the, document='fixed_asset:Desk:2026-12'",
        )
        .await?
        .check()?;
    identity::add_company_member(handle, "south", owner).await?;
    let notices = || async {
        let rows:Vec<String>=handle.conn().query("SELECT VALUE params.items FROM notification WHERE company='the' AND user=$user AND read_at=NONE")
            .bind(("user",owner.clone())).await?.take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(rows)
    };
    check::check(&world.ctx).await?;
    assert_eq!(notices().await?.len(), 1);
    identity::add_company_member(handle, "the", owner).await?;
    check::check(&world.ctx).await?;
    assert!(notices().await?[0].contains(&identity::company_of(handle, "the").await?.name));
    let books = identity::create_user(
        handle,
        NewUser {
            email: "books@example.com".into(),
            name: "Books".into(),
            role: Role::Accountant,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(handle, "the", &books.id).await?;
    handle.conn().query("DELETE company_member WHERE company=company:the AND user=type::record('app_user',$user)").bind(("user",owner.clone())).await?.check()?;
    assert!(notices().await?.is_empty());
    check::check(&world.ctx).await?;
    assert!(notices().await?.is_empty());
    Ok(())
}
