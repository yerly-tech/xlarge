//! Spec 189. A workspace holds one company when nothing says otherwise, a
//! person belongs to one or several of them, and a session says which one it
//! is working in.

use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::report_run::View;
use xlarge_platform::reportable::{Field, Kind, Source};
use xlarge_platform::tenant::{self, NewTenant};

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

async fn add_company(handle: &Handle, id: &str, name: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE type::record('company', $id) SET
                 name = $name,
                 tax_number = '1234567890',
                 tax_office = 'Kadikoy',
                 address = 'Istanbul'",
        )
        .bind(("id", id.to_string()))
        .bind(("name", name.to_string()))
        .await?
        .check()?;
    Ok(())
}

#[test]
fn the_default_company_keeps_todays_series_key() {
    assert_eq!(
        company::series_key("accounting.journal", identity::DEFAULT_COMPANY),
        "accounting.journal"
    );
    assert_eq!(
        company::series_key("invoice.efatura", "subsidiary"),
        "invoice.efatura.subsidiary"
    );
}

fn person(email: &str) -> NewUser {
    NewUser {
        email: email.into(),
        name: "Someone".into(),
        role: Role::Owner,
        password: Some("a long enough password".into()),
    }
}

#[tokio::test]
async fn a_workspace_has_one_company_and_a_second_migration_adds_nothing() -> Result<()> {
    let handle = ready().await?;
    assert_eq!(identity::companies(&handle).await?, vec!["the".to_string()]);

    let company = identity::company_of(&handle, identity::DEFAULT_COMPANY).await?;
    // A migration knows the workspace's key, not its display name. The door
    // writes the display name when the workspace has one.
    assert_eq!(company.name, "acme");
    assert_eq!(company.tax_number, None);
    assert_eq!(company.tax_office, None);
    assert_eq!(company.address, None);

    identity::migrate(&handle).await?;
    assert_eq!(identity::companies(&handle).await?, vec!["the".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_company_carries_its_name_tax_number_tax_office_and_address() -> Result<()> {
    let handle = ready().await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    let company = identity::company_of(&handle, "subsidiary").await?;
    assert_eq!(company.name, "Subsidiary");
    assert_eq!(company.tax_number.as_deref(), Some("1234567890"));
    assert_eq!(company.tax_office.as_deref(), Some("Kadikoy"));
    assert_eq!(company.address.as_deref(), Some("Istanbul"));

    let missing = identity::company_of(&handle, "nobody")
        .await
        .expect_err("a company that was never made");
    assert_eq!(missing.code, "identity.no_such_company");
    Ok(())
}

/// Adding a company writes the caller into the companies they already see
/// and into the new one, leaves the session on the company it was in, and
/// refuses a second company with the same id.
#[tokio::test]
async fn adding_a_company_keeps_the_caller_in_the_ones_they_see() -> Result<()> {
    let handle = ready().await?;
    let user = identity::create_user(&handle, person("ada@example.com")).await?;
    let grant = identity::sign_in(&handle, "ada@example.com", "a long enough password").await?;
    let session = identity::authenticate(&handle, &grant.token)
        .await?
        .session
        .expect("a session");
    let seen = identity::companies_of(&handle, &user.id).await?;
    let company = identity::add_company(
        &handle,
        Some(&session),
        &user.id,
        &seen,
        Some(identity::DEFAULT_COMPANY),
        "north",
        "North",
    )
    .await?;
    assert_eq!(company.id, "north");
    assert_eq!(company.name, "North");
    assert_eq!(
        identity::companies_of(&handle, &user.id).await?,
        vec!["north".to_string(), "the".to_string()]
    );
    assert_eq!(
        identity::current_company_of(&handle, &session, &user.id)
            .await?
            .as_deref(),
        Some("the")
    );
    let err = identity::add_company(
        &handle,
        Some(&session),
        &user.id,
        &seen,
        Some(identity::DEFAULT_COMPANY),
        "north",
        "Again",
    )
    .await
    .expect_err("that id is already a company");
    assert_eq!(err.code, "identity.company_exists");
    assert_eq!(err.field.as_deref(), Some("id"));
    Ok(())
}

/// The company, its memberships and the session's current company are one
/// transaction. A membership the database refuses must not leave the company
/// behind with nobody in it.
#[tokio::test]
async fn a_company_whose_membership_is_refused_is_not_left_behind() -> Result<()> {
    let handle = ready().await?;
    let user = identity::create_user(&handle, person("ada@example.com")).await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE refuse_a_new_membership ON TABLE company_member
             WHEN $event = 'CREATE'
             THEN { THROW '{\"code\":\"test.membership_stays\"}' };",
        )
        .await?
        .check()?;
    let err = identity::add_company(&handle, None, &user.id, &[], None, "north", "North")
        .await
        .expect_err("the membership was refused");
    assert_eq!(err.code, "test.membership_stays");
    let missing = identity::company_of(&handle, "north")
        .await
        .expect_err("the company went with the membership");
    assert_eq!(missing.code, "identity.no_such_company");
    Ok(())
}

#[tokio::test]
async fn a_workspace_that_lost_its_company_gets_one_back_on_the_next_migration() -> Result<()> {
    let handle = ready().await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    handle.conn().query("DELETE company").await?.check()?;
    assert!(identity::companies(&handle).await?.is_empty());

    identity::migrate(&handle).await?;
    assert_eq!(identity::companies(&handle).await?, vec!["the".to_string()]);
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "acme"
    );
    Ok(())
}

#[tokio::test]
async fn the_door_carries_the_sessions_companies_and_the_workspace_names_its_own() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Northwind Lab".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "acme"
    );

    let owner = identity::create_user(&handle, person("owner@example.com")).await?;
    let files = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;

    // One company and no membership row: the session sees that one, and the
    // door names it after the workspace.
    let ctx = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(ctx.companies(), vec!["the".to_string()]);
    assert_eq!(ctx.current_company().as_deref(), Some("the"));
    assert!(!ctx.sees_every_company());
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "Northwind Lab"
    );

    let machine = Ctx::system(&db, &files, "acme").await?;
    assert!(machine.sees_every_company());
    assert!(machine.companies().is_empty());
    assert!(
        Ctx::stranger(&db, &files, "acme")
            .await?
            .sees_every_company()
    );

    // A script and an agent keep the person's companies. They do not open
    // the request to every company.
    assert_eq!(
        ctx.as_script("job", Vec::new()).companies(),
        vec!["the".to_string()]
    );
    assert!(!ctx.as_script("job", Vec::new()).sees_every_company());
    assert_eq!(ctx.as_an_agent().companies(), vec!["the".to_string()]);

    // A scheduled draw is that person. The machine's own context stays open.
    let scheduled = machine.as_scheduled_by(&owner.id).await?;
    assert_eq!(scheduled.companies(), vec!["the".to_string()]);
    assert_eq!(scheduled.current_company().as_deref(), Some("the"));
    assert!(!scheduled.sees_every_company());
    assert!(machine.sees_every_company());

    add_company(&handle, "subsidiary", "Subsidiary").await?;
    // Two companies and no membership: this person sees neither.
    let narrowed = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert!(narrowed.companies().is_empty());
    assert_eq!(narrowed.current_company(), None);
    assert!(!narrowed.sees_every_company());

    identity::add_company_member(&handle, "the", &owner.id).await?;
    let only_the = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);
    assert_eq!(only_the.current_company().as_deref(), Some("the"));

    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;
    // Membership is ordered by company, so the first is the subsidiary
    // until the session switches.
    let both = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(
        both.companies(),
        vec!["subsidiary".to_string(), "the".to_string()]
    );
    assert_eq!(both.current_company().as_deref(), Some("subsidiary"));

    let session = both.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    let switched = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(switched.current_company().as_deref(), Some("the"));
    assert_eq!(switched.companies().len(), 2);

    // A name somebody wrote is left alone. The old word and the key are not.
    handle
        .conn()
        .query("UPDATE type::record('company', 'the') SET name = 'Kept'")
        .await?
        .check()?;
    Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "Kept"
    );

    handle
        .conn()
        .query("UPDATE type::record('company', 'the') SET name = 'Company'")
        .await?
        .check()?;
    identity::use_workspace_name(&handle, "Northwind Lab").await?;
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "Northwind Lab"
    );

    handle
        .conn()
        .query("UPDATE type::record('company', 'the') SET name = 'acme'")
        .await?
        .check()?;
    identity::use_workspace_name(&handle, "  ").await?;
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "acme"
    );
    identity::use_workspace_name(&handle, "Northwind Lab").await?;
    assert_eq!(
        identity::company_of(&handle, identity::DEFAULT_COMPANY)
            .await?
            .name,
        "Northwind Lab"
    );
    assert_eq!(
        identity::company_of(&handle, "subsidiary").await?.name,
        "Subsidiary"
    );
    Ok(())
}

#[tokio::test]
async fn a_person_belongs_to_one_or_several_companies() -> Result<()> {
    let handle = ready().await?;
    let owner = identity::create_user(&handle, person("owner@example.com")).await?;
    let colleague = identity::create_user(&handle, person("second@example.com")).await?;

    // One company, no membership row: a workspace from before companies.
    assert_eq!(
        identity::companies_of(&handle, &owner.id).await?,
        vec!["the".to_string()]
    );

    add_company(&handle, "subsidiary", "Subsidiary").await?;
    // Two companies and no row for this person: neither is theirs.
    assert!(
        identity::companies_of(&handle, &colleague.id)
            .await?
            .is_empty()
    );

    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    assert_eq!(
        identity::companies_of(&handle, &owner.id).await?,
        vec!["the".to_string()]
    );

    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;
    let mine = identity::companies_of(&handle, &owner.id).await?;
    assert_eq!(mine.len(), 2);
    assert!(mine.contains(&"the".to_string()));
    assert!(mine.contains(&"subsidiary".to_string()));
    Ok(())
}

#[tokio::test]
async fn a_session_works_in_its_first_company_and_may_switch_to_another_it_belongs_to() -> Result<()>
{
    let handle = ready().await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    add_company(&handle, "third", "Third").await?;
    let owner = identity::create_user(&handle, person("owner@example.com")).await?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "subsidiary", &owner.id).await?;

    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let session = identity::authenticate(&handle, &grant.token)
        .await?
        .session
        .expect("a session");

    assert_eq!(
        identity::current_company_of(&handle, &session, &owner.id).await?,
        Some("subsidiary".to_string())
    );

    identity::set_current_company(&handle, &session, &owner.id, "the").await?;
    assert_eq!(
        identity::current_company_of(&handle, &session, &owner.id).await?,
        Some("the".to_string())
    );

    let refused = identity::set_current_company(&handle, &session, &owner.id, "third")
        .await
        .expect_err("the owner is not a member of the third company");
    assert_eq!(refused.code, "identity.not_in_company");
    Ok(())
}

/// Rows of a stand-in table, through the company predicate. The real tables
/// gain the field in the modules; this proves the predicate itself.
async fn scoped_names(handle: &Handle) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE name FROM scoped WHERE {READ_IN} ORDER BY name ASC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

#[tokio::test]
async fn a_read_keeps_to_the_companies_and_a_write_refuses_the_rest() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Northwind Lab".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE scoped SCHEMALESS;
             CREATE scoped SET name = 'alpha', company = type::record('company', 'the');
             CREATE scoped SET name = 'beta', company = type::record('company', 'subsidiary');
             CREATE scoped SET name = 'blank', company = NONE",
        )
        .await?
        .check()?;

    let files = Store::in_memory();
    let owner = identity::create_user(&handle, person("owner@example.com")).await?;
    let side = identity::create_user(&handle, person("side@example.com")).await?;
    identity::add_company_member(&handle, "the", &owner.id).await?;
    identity::add_company_member(&handle, "subsidiary", &side.id).await?;
    let owner_grant =
        identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let side_grant =
        identity::sign_in(&handle, "side@example.com", "a long enough password").await?;
    let owner_ctx = Ctx::open(&db, &files, "acme", &owner_grant.token).await?;
    let side_ctx = Ctx::open(&db, &files, "acme", &side_grant.token).await?;
    let machine = Ctx::system(&db, &files, "acme").await?;

    // A blank company is the first one. The machine sees every row.
    assert_eq!(
        scoped_names(owner_ctx.handle()).await?,
        vec!["alpha".to_string(), "blank".to_string()]
    );
    assert_eq!(
        scoped_names(side_ctx.handle()).await?,
        vec!["beta".to_string()]
    );
    assert_eq!(
        scoped_names(machine.handle()).await?,
        vec!["alpha".to_string(), "beta".to_string(), "blank".to_string()]
    );

    // Nobody's request matches nothing, including a blank row.
    identity::create_user(&handle, person("none@example.com")).await?;
    let neither_grant =
        identity::sign_in(&handle, "none@example.com", "a long enough password").await?;
    let neither_ctx = Ctx::open(&db, &files, "acme", &neither_grant.token).await?;
    assert!(scoped_names(neither_ctx.handle()).await?.is_empty());

    assert_eq!(company::write_company(owner_ctx.handle(), None)?, "the");
    assert_eq!(
        company::write_company(owner_ctx.handle(), Some("the"))?,
        "the"
    );
    let refused = company::write_company(owner_ctx.handle(), Some("subsidiary"))
        .expect_err("the owner is not in the subsidiary");
    assert_eq!(refused.code, "identity.not_in_company");
    let refused = company::write_company(neither_ctx.handle(), None)
        .expect_err("a person in no company has nothing to write");
    assert_eq!(refused.code, "identity.not_in_company");
    // The machine may name any company, and stores the first when it names none.
    assert_eq!(company::write_company(machine.handle(), None)?, "the");
    assert_eq!(
        company::write_company(machine.handle(), Some("subsidiary"))?,
        "subsidiary"
    );

    let company = company::write_company(owner_ctx.handle(), None)?;
    owner_ctx
        .handle()
        .conn()
        .query("CREATE scoped SET name = 'written', company = type::record('company', $xl_company)")
        .bind(("xl_company", company))
        .await?
        .check()?;
    assert!(
        scoped_names(owner_ctx.handle())
            .await?
            .contains(&"written".to_string())
    );
    assert!(
        !scoped_names(side_ctx.handle())
            .await?
            .contains(&"written".to_string())
    );

    let mut binds = Vec::new();
    company::extend_binds(owner_ctx.handle(), &mut binds);
    assert_eq!(binds.len(), 2);
    assert_eq!(binds[0].0, "xl_open");
    assert_eq!(binds[0].1, serde_json::Value::Bool(false));
    Ok(())
}

fn invoice_report() -> xlarge_platform::report_run::Plan {
    let number = Field {
        name: "number".into(),
        kind: Kind::Text,
        path: None,
        filter: true,
        group: false,
        sum: false,
        count: false,
        sort: true,
        show: true,
        personal: false,
        hidden_from: Vec::new(),
    };
    xlarge_platform::report_run::Plan {
        source: Source {
            name: "invoice".into(),
            module: "invoice".into(),
            table: "invoice".into(),
            action: "invoice.read".into(),
            date: None,
            date_kind: None,
            fields: vec![number.clone()],
        },
        filters: Vec::new(),
        group: Vec::new(),
        measures: Vec::new(),
        period: None,
        sort: None,
        limit: 50,
        columns: vec![number],
        view: View::Table,
        visible: true,
        input: serde_json::json!({}),
    }
}

fn numbers_of(rows: &[serde_json::Value]) -> Vec<String> {
    let mut numbers: Vec<String> = rows
        .iter()
        .filter_map(|row| row.get("number").and_then(|value| value.as_str()))
        .map(str::to_string)
        .collect();
    numbers.sort();
    numbers
}

/// `report.run` on a company-tagged table keeps the other company's rows out.
#[tokio::test]
async fn a_report_of_invoices_keeps_to_the_companies_the_person_is_in() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Northwind Lab".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    handle
        .conn()
        .query(format!(
            "DEFINE TABLE invoice SCHEMALESS {rule};
             CREATE invoice SET number = 'N-1', company = type::record('company', 'the');
             CREATE invoice SET number = 'S-1', company = type::record('company', 'subsidiary')",
            rule = company::RULE
        ))
        .await?
        .check()?;
    let files = Store::in_memory();
    identity::create_user(&handle, person("side@example.com")).await?;
    identity::add_company_member(
        &handle,
        "subsidiary",
        &identity::get_user(&handle, "side@example.com").await?.id,
    )
    .await?;
    let side_grant =
        identity::sign_in(&handle, "side@example.com", "a long enough password").await?;
    let side = Ctx::open(&db, &files, "acme", &side_grant.token).await?;
    let machine = Ctx::system(&db, &files, "acme").await?;
    let plan = invoice_report();
    assert_eq!(numbers_of(&plan.run(&side).await?), vec!["S-1".to_string()]);
    assert_eq!(
        numbers_of(&plan.run(&machine).await?),
        vec!["N-1".to_string(), "S-1".to_string()]
    );
    Ok(())
}

/// The places outside the stock (suppliers, goods on their way) are every
/// company's and stand on the first one's warehouse. What is in them is added
/// up over all companies, so a stock report shows it to somebody of all.
#[tokio::test]
async fn a_report_of_stock_keeps_what_every_company_put_in_one_place() -> Result<()> {
    let db = Db::in_memory().await?;
    let named = NewTenant {
        key: "acme".into(),
        name: "Northwind Lab".into(),
        timezone: None,
        base_currency: None,
        state: None,
    };
    tenant::create(&db, named).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE stock_warehouse SCHEMALESS PERMISSIONS FULL;
             DEFINE TABLE stock_location SCHEMALESS PERMISSIONS FULL;
             DEFINE TABLE stock_on_hand SCHEMALESS PERMISSIONS FULL;
             CREATE stock_warehouse:main SET company = company:the;
             CREATE stock_warehouse:side SET company = company:subsidiary;
             CREATE stock_location:a SET warehouse = stock_warehouse:main, kind = 'internal', code = 'STOCK';
             CREATE stock_location:b SET warehouse = stock_warehouse:side, kind = 'internal', code = 'SIDE';
             CREATE stock_location:c SET warehouse = stock_warehouse:main, kind = 'transit', code = 'TRANSIT';
             CREATE stock_location:d SET kind = 'supplier', code = 'SUPPLIER';
             CREATE stock_location:e SET warehouse = stock_warehouse:side, kind = 'production', code = 'BENCH';
             CREATE stock_location:f SET warehouse = stock_warehouse:main, kind = 'customer', code = 'FAIR';
             FOR $place IN ['a', 'b', 'c', 'd', 'e', 'f'] {
                 CREATE stock_on_hand SET number = $place, product = product:acid,
                     location = type::record('stock_location', $place);
             };",
        )
        .await?
        .check()?;
    let files = Store::in_memory();
    let mut plan = invoice_report();
    plan.source.name = "stock".into();
    plan.source.module = "stock".into();
    plan.source.table = "stock_on_hand".into();
    let seen = async |email: &str, companies: &[&str]| -> Result<String> {
        let who = identity::create_user(&handle, person(email)).await?;
        for company in companies {
            identity::add_company_member(&handle, company, &who.id).await?;
        }
        let grant = identity::sign_in(&handle, email, "a long enough password").await?;
        let ctx = Ctx::open(&db, &files, "acme", &grant.token).await?;
        Ok(numbers_of(&plan.run(&ctx).await?).concat())
    };
    // One company: all of it is its own.
    assert_eq!(seen("alone@example.com", &["the"]).await?, "acdf");
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    assert_eq!(seen("first@example.com", &["the"]).await?, "a");
    assert_eq!(seen("side@example.com", &["subsidiary"]).await?, "be");
    let both = seen("both@example.com", &["the", "subsidiary"]).await?;
    assert_eq!(both, "abcdef");
    let machine = Ctx::system(&db, &files, "acme").await?;
    assert_eq!(numbers_of(&plan.run(&machine).await?).concat(), "abcdef");
    Ok(())
}

/// Accounts stay workspace identities, while both people lists share only an
/// allowed company and react to membership on the next request (spec 199).
#[tokio::test]
async fn people_lists_share_an_allowed_company_without_exposing_credentials() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Northwind Lab".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    add_company(&handle, "subsidiary", "Subsidiary").await?;
    let owner = identity::create_user(&handle, person("owner@example.com")).await?;
    let a = identity::create_user(&handle, person("a@example.com")).await?;
    let b = identity::create_user(&handle, person("b@example.com")).await?;
    let shared = identity::create_user(&handle, person("shared@example.com")).await?;
    for company in ["the", "subsidiary"] {
        identity::add_company_member(&handle, company, &owner.id).await?;
        identity::add_company_member(&handle, company, &shared.id).await?;
    }
    identity::add_company_member(&handle, "the", &a.id).await?;
    identity::add_company_member(&handle, "subsidiary", &b.id).await?;

    let files = Store::in_memory();
    let open = async |email: &str| {
        let grant = identity::sign_in(&handle, email, "a long enough password").await?;
        Ctx::open(&db, &files, "acme", &grant.token).await
    };
    let a_ctx = open("a@example.com").await?;
    let b_ctx = open("b@example.com").await?;
    let multi = open("owner@example.com").await?;
    let a_people = identity::list_users(a_ctx.handle()).await?;
    let b_people = identity::list_users(b_ctx.handle()).await?;
    let all = identity::list_users(multi.handle()).await?;
    let emails = |rows: &[identity::User]| {
        let mut found = rows.iter().map(|row| row.email.clone()).collect::<Vec<_>>();
        found.sort();
        found
    };
    assert_eq!(
        emails(&a_people),
        ["a@example.com", "owner@example.com", "shared@example.com"]
    );
    assert_eq!(
        emails(&b_people),
        ["b@example.com", "owner@example.com", "shared@example.com"]
    );
    assert_eq!(all.len(), 4);
    let page = identity::list_users_page(a_ctx.handle(), &Page::default()).await?;
    assert_eq!(emails(&page.rows), emails(&a_people));
    for row in &a_people {
        let shown = serde_json::to_value(row).expect("a person serializes");
        assert!(shown.get("password_hash").is_none());
        assert!(shown.get("passwordHash").is_none());
    }
    assert_eq!(
        identity::get_by_id(a_ctx.handle(), &b.id).await?.email,
        "b@example.com"
    );

    let mut raw = a_ctx
        .handle()
        .company_read()
        .conn()
        .query("SELECT * FROM app_user")
        .await?;
    let visible: Vec<serde_json::Value> = raw.take(0)?;
    assert!(visible.is_empty());
    a_ctx
        .handle()
        .company_read()
        .conn()
        .query("UPDATE type::record('app_user', $id) SET name = 'Stolen'")
        .bind(("id", b.id.clone()))
        .await?
        .check()?;
    assert_eq!(identity::get_by_id(&handle, &b.id).await?.name, "Someone");

    handle
        .conn()
        .query(
            "DELETE company_member WHERE company = company:subsidiary
                 AND user = type::record('app_user', $user)",
        )
        .bind(("user", shared.id.clone()))
        .await?
        .check()?;
    let b_next = open("b@example.com").await?;
    assert_eq!(
        emails(&identity::list_users(b_next.handle()).await?),
        ["b@example.com", "owner@example.com"]
    );
    assert!(
        emails(&identity::list_users(a_ctx.handle()).await?).contains(&"shared@example.com".into())
    );
    Ok(())
}
