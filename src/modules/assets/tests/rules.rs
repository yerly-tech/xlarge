//! Every rule this module promises (spec 114), with a test that tries to break
//! it: an asset's plan adding up to the cent, a month told to the books once
//! however often the run is asked, none once retired; custody one person at a
//! time with the history kept; moves only from the state they name; the plan's
//! figures kept once a month is posted; and another workspace seeing nothing.

use rust_decimal::Decimal;
use xlarge_module_assets::model::{
    Asset, AssetChange, AssetFilter, At, Depreciating, HandingOver, NewAsset, Retiring,
};
use xlarge_module_assets::{plan, register};
use xlarge_platform::books::{self, Due};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

/// The readme names the schema version the manifest applies, and a code
/// unique inside one company.
#[test]
fn the_readme_names_the_manifest_schema_version() {
    let manifest = xlarge_module_assets::manifest().expect("a manifest");
    let readme = include_str!("../README.md");
    assert!(
        readme.contains(&format!("Schema version | {}", manifest.schema_version)),
        "readme against {}",
        manifest.schema_version
    );
    assert!(
        readme.contains("inside one company"),
        "a code is unique inside one company"
    );
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    workspace_in(db, key, "TRY").await
}

/// A workspace without the currency module, as one may be: its amounts are in
/// a currency all the same.
async fn workspace_in(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    for module in ["assets", "employees", "departments", "partners"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_assets::migrate(&handle).await?;
    xlarge_module_assets::seed(&handle).await?;
    Ok(handle)
}

struct Ready {
    db: Db,
    handle: Handle,
    manager: Ctx,
    ada: String,
    ben: String,
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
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
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn a_card(handle: &Handle, name: &str) -> Result<String> {
    let card = xlarge_module_employees::actions::create(
        handle,
        "test",
        xlarge_module_employees::model::NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: None,
        },
    )
    .await?;
    Ok(card.id)
}

async fn ready() -> Result<Ready> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<Ready> {
    // The middle of October 2026: the month just ended is September.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace_in(&db, "acme", currency).await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = a_card(&handle, "Ada Lovelace").await?;
    let ben = a_card(&handle, "Ben Okri").await?;
    Ok(Ready {
        db,
        handle,
        manager,
        ada,
        ben,
    })
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

fn at(asset: &Asset) -> At {
    At {
        id: asset.listed.row.id.clone(),
        version: asset.listed.row.version,
    }
}

async fn a_laptop(ready: &Ready, code: &str) -> Result<Asset> {
    register::create(
        &ready.manager,
        NewAsset {
            code: code.into(),
            name: "Laptop".into(),
            category: "computers".into(),
            acquired_on: "2026-08-20".into(),
            first_month: None,
            cost: d("12000.00"),
            salvage: None,
            life_months: 36,
            note: None,
        },
    )
    .await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn books_due(handle: &Handle) -> Result<Vec<Due>> {
    xlarge_platform::event::pending(handle)
        .await?
        .into_iter()
        .filter(|event| event.name == books::DUE)
        .map(|event| books::read(&event.payload))
        .collect()
}

/// The night job is open, so the company on the books payload is the asset's,
/// not the company the runner happens to be working in.
#[tokio::test]
async fn a_months_depreciation_names_the_assets_company() -> Result<()> {
    let ready = ready().await?;
    ready
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let south_user = identity::create_user(
        &ready.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&ready.handle, "south", &south_user.id).await?;
    let grant =
        identity::sign_in(&ready.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await?;
    register::create(
        &south,
        NewAsset {
            code: "DB-009".into(),
            name: "South laptop".into(),
            category: "computers".into(),
            acquired_on: "2026-08-20".into(),
            first_month: None,
            cost: d("12000.00"),
            salvage: None,
            life_months: 36,
            note: None,
        },
    )
    .await?;
    let night = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    let posted = plan::depreciate(&night, Depreciating::default()).await?;
    assert_eq!((posted.month.as_str(), posted.posted), ("2026-09", 1));
    let due = books_due(&ready.handle).await?;
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].company.as_deref(), Some("south"));
    Ok(())
}

#[tokio::test]
async fn an_asset_is_registered_once_by_its_code_and_its_amounts_make_sense() -> Result<()> {
    let ready = ready().await?;
    let laptop = a_laptop(&ready, "DB-001").await?;
    assert_eq!(laptop.listed.row.state, "active");
    assert_eq!(laptop.listed.row.category_name, "assets.category.computers");
    assert_eq!(laptop.listed.row.expense_account, "770");
    assert_eq!(laptop.listed.row.depreciation_account, "257");
    assert!(laptop.unposted && !laptop.held);
    refused_with(a_laptop(&ready, "db-001").await, "assets.code_taken");
    let mut bad = NewAsset {
        code: "DB-002".into(),
        name: "Desk".into(),
        category: "furniture".into(),
        acquired_on: "2026-08-20".into(),
        first_month: None,
        cost: d("100"),
        salvage: Some(d("100")),
        life_months: 12,
        note: None,
    };
    refused_with(
        register::create(&ready.manager, bad.clone()).await,
        "assets.salvage_below_cost",
    );
    bad.salvage = None;
    bad.cost = d("0");
    refused_with(
        register::create(&ready.manager, bad.clone()).await,
        "assets.cost_positive",
    );
    bad.cost = d("100");
    bad.life_months = 0;
    refused_with(
        register::create(&ready.manager, bad.clone()).await,
        "assets.bad_life",
    );
    bad.life_months = 12;
    bad.category = "spaceships".into();
    refused_with(
        register::create(&ready.manager, bad).await,
        "assets.no_such_category",
    );
    Ok(())
}

#[tokio::test]
async fn a_month_is_posted_once_by_the_plan_and_none_once_retired() -> Result<()> {
    let ready = ready().await?;
    let laptop = a_laptop(&ready, "DB-001").await?;
    // The plan: 333.33 a month from September, 333.45 in the last.
    assert_eq!(laptop.plan.len(), 36);
    assert_eq!(laptop.plan[0].month, "2026-09");
    assert_eq!(laptop.plan[0].amount, d("333.33"));
    assert_eq!(laptop.plan[35].amount, d("333.45"));
    let sum: Decimal = laptop.plan.iter().map(|month| month.amount).sum();
    assert_eq!(sum, d("12000.00"));
    // Today, September is ended: worth its cost less one month.
    assert_eq!(laptop.listed.book_value, d("11666.67"));

    // The month just ended, asked twice: posted once.
    let first = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!(
        (first.month.as_str(), first.posted, first.already),
        ("2026-09", 1, 0)
    );
    let second = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!((second.posted, second.already), (0, 1));
    let due = books_due(&ready.handle).await?;
    assert_eq!(due.len(), 1, "{due:?}");
    let id = &laptop.listed.row.id;
    assert_eq!(due[0].document, format!("fixed_asset:{id}:2026-09"));
    assert_eq!(due[0].kind, books::kind::ASSET_DEPRECIATION);
    assert_eq!(due[0].day, "2026-09-30");
    assert_eq!(due[0].amount, d("333.33"));
    assert_eq!(due[0].account.as_deref(), Some("770"));
    assert_eq!(due[0].contra.as_deref(), Some("257"));
    // A month not ended is not posted, and one before the plan posts nothing.
    refused_with(
        plan::depreciate(
            &ready.manager,
            Depreciating {
                month: Some("2026-10".into()),
            },
        )
        .await,
        "assets.month_not_ended",
    );
    let before = plan::depreciate(
        &ready.manager,
        Depreciating {
            month: Some("2026-08".into()),
        },
    )
    .await?;
    assert_eq!((before.posted, before.already), (0, 0));

    // Once a month is in the books, what the plan is read from stays.
    let laptop = register::asset(&ready.manager, id).await?;
    assert!(!laptop.unposted);
    assert!(laptop.plan[0].posted);
    refused_with(
        register::update(
            &ready.manager,
            AssetChange {
                id: id.clone(),
                version: None,
                name: None,
                note: None,
                category: None,
                acquired_on: None,
                first_month: None,
                cost: Some(d("13000")),
                salvage: None,
                life_months: None,
            },
        )
        .await,
        "assets.posted_already",
    );
    // Its name still changes.
    let renamed = register::update(
        &ready.manager,
        AssetChange {
            id: id.clone(),
            version: None,
            name: Some("Laptop, 14 inch".into()),
            note: None,
            category: None,
            acquired_on: None,
            first_month: None,
            cost: None,
            salvage: None,
            life_months: None,
        },
    )
    .await?;
    assert_eq!(renamed.listed.row.name, "Laptop, 14 inch");

    // Retired in October: September stays, nothing more is planned.
    let retired = register::retire(
        &ready.manager,
        Retiring {
            id: id.clone(),
            version: renamed.listed.row.version,
            day: Some("2026-10-05".into()),
        },
    )
    .await?;
    assert_eq!(retired.listed.row.state, "retired");
    assert_eq!(retired.plan.len(), 1);
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/asset.toml"))
        .expect("valid screen");
    let fresh = a_laptop(&ready, "UNPOSTED").await?;
    let early = register::retire(
        &ready.manager,
        Retiring {
            id: fresh.listed.row.id.clone(),
            version: fresh.listed.row.version,
            day: Some("2026-10-05".into()),
        },
    )
    .await?;
    for (asset, editable) in [
        (&fresh, true),
        (&renamed, true),
        (&retired, false),
        (&early, false),
    ] {
        let data = serde_json::json!({"asset": asset});
        let visible: Vec<_> = screen
            .components
            .iter()
            .filter(|c| {
                let flag = |key: &str| {
                    c.properties
                        .get(key)
                        .and_then(|p| data.pointer(p.as_str().expect("detail condition")))
                        .and_then(|v| v.as_bool())
                };
                c.properties.get("record").and_then(|p| p.as_str()) == Some("/asset")
                    && flag("when") != Some(false)
                    && flag("unless") != Some(true)
            })
            .collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].properties.contains_key("update"), editable);
        if !editable {
            assert!(
                visible[0].properties["rows"]
                    .as_array()
                    .expect("screen rows")
                    .iter()
                    .all(|r| r.get("edit").is_none())
            );
        }
    }
    refused_with(
        register::to_repair(&ready.manager, at(&retired)).await,
        "assets.final",
    );
    Ok(())
}

#[tokio::test]
async fn custody_is_one_person_at_a_time_and_its_history_is_kept() -> Result<()> {
    let ready = ready().await?;
    let laptop = a_laptop(&ready, "DB-001").await?;
    let with_ada = register::hand_over(
        &ready.manager,
        HandingOver {
            id: laptop.listed.row.id.clone(),
            version: laptop.listed.row.version,
            employee: ready.ada.clone(),
            day: Some("2026-09-01".into()),
            note: Some("With its charger".into()),
        },
    )
    .await?;
    assert_eq!(with_ada.listed.holder_name.as_deref(), Some("Ada Lovelace"));
    // The version read before is not the asset's now: a second hand-over at
    // it is refused, so two at once leave one holder.
    refused_with(
        register::hand_over(
            &ready.manager,
            HandingOver {
                id: laptop.listed.row.id.clone(),
                version: laptop.listed.row.version,
                employee: ready.ben.clone(),
                day: None,
                note: None,
            },
        )
        .await,
        "assets.stale",
    );
    refused_with(
        register::hand_over(
            &ready.manager,
            HandingOver {
                id: laptop.listed.row.id.clone(),
                version: with_ada.listed.row.version,
                employee: ready.ada.clone(),
                day: None,
                note: None,
            },
        )
        .await,
        "assets.held_already",
    );
    let with_ben = register::hand_over(
        &ready.manager,
        HandingOver {
            id: laptop.listed.row.id.clone(),
            version: with_ada.listed.row.version,
            employee: ready.ben.clone(),
            day: Some("2026-10-01".into()),
            note: None,
        },
    )
    .await?;
    assert_eq!(with_ben.listed.holder_name.as_deref(), Some("Ben Okri"));
    assert_eq!(with_ben.custody.len(), 2);
    let ben_row = &with_ben.custody[0];
    let ada_row = &with_ben.custody[1];
    assert_eq!(
        (
            ben_row.employee_name.as_str(),
            ben_row.row.until_day.as_deref()
        ),
        ("Ben Okri", None)
    );
    assert_eq!(ada_row.row.until_day.as_deref(), Some("2026-10-01"));
    let open: Vec<String> = ready
        .handle
        .conn()
        .query("SELECT VALUE employee FROM asset_custody WHERE until_day = NONE")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(open, vec![ready.ben.clone()]);
    // Taken back, nobody holds it, and the history keeps both.
    let back = register::take_back(
        &ready.manager,
        Retiring {
            id: laptop.listed.row.id.clone(),
            version: with_ben.listed.row.version,
            day: Some("2026-10-10".into()),
        },
    )
    .await?;
    assert!(!back.held);
    assert!(back.custody.iter().all(|one| one.row.until_day.is_some()));
    refused_with(
        register::take_back(
            &ready.manager,
            Retiring {
                id: laptop.listed.row.id.clone(),
                version: back.listed.row.version,
                day: None,
            },
        )
        .await,
        "assets.held_by_nobody",
    );
    // Nobody who is not on the staff.
    refused_with(
        register::hand_over(
            &ready.manager,
            HandingOver {
                id: laptop.listed.row.id.clone(),
                version: back.listed.row.version,
                employee: "nobody".into(),
                day: None,
                note: None,
            },
        )
        .await,
        "assets.no_such_employee",
    );
    Ok(())
}

#[tokio::test]
async fn an_asset_moves_into_repair_and_back_and_never_out_of_turn() -> Result<()> {
    let ready = ready().await?;
    let laptop = a_laptop(&ready, "DB-001").await?;
    refused_with(
        register::back(&ready.manager, at(&laptop)).await,
        "assets.not_now",
    );
    let repaired = register::to_repair(&ready.manager, at(&laptop)).await?;
    assert!(repaired.in_repair);
    refused_with(
        register::to_repair(&ready.manager, at(&laptop)).await,
        "assets.stale",
    );
    let back = register::back(&ready.manager, at(&repaired)).await?;
    assert!(back.active);
    // The table holds the ways too.
    refused_with(
        ready
            .handle
            .guarded("UPDATE type::record('fixed_asset', $id) SET state = 'bogus', version = version + 1;")
            .bind("id", &laptop.listed.row.id)
            .run()
            .await
            .map(|_| ()),
        "db.invalid_value",
    );
    let found = register::list(
        &ready.manager,
        AssetFilter {
            query: Some("db-0".into()),
            ..AssetFilter::default()
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    Ok(())
}

// invariant 453
// invariant 998
#[tokio::test]
async fn one_workspaces_assets_and_their_depreciation_are_another_workspaces_never() -> Result<()> {
    let ready = ready().await?;
    let laptop = a_laptop(&ready, "DB-001").await?;
    plan::depreciate(&ready.manager, Depreciating::default()).await?;
    let other = workspace(&ready.db, "globex").await?;
    let stranger = signed_in(&ready.db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        register::asset(&stranger, &laptop.listed.row.id).await,
        "assets.no_such_asset",
    );
    assert!(
        register::list(&stranger, AssetFilter::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        plan::posted_months(&other, &laptop.listed.row.id)
            .await?
            .is_empty()
    );
    let theirs = plan::depreciate(&stranger, Depreciating::default()).await?;
    assert_eq!((theirs.posted, theirs.already), (0, 0));
    assert!(books_due(&other).await?.is_empty());
    refused_with(
        register::hand_over(
            &stranger,
            HandingOver {
                id: laptop.listed.row.id.clone(),
                version: laptop.listed.row.version,
                employee: ready.ada.clone(),
                day: None,
                note: None,
            },
        )
        .await,
        "assets.no_such_asset",
    );
    Ok(())
}

/// Cost 1000 over three months, acquired in August: September is the month
/// just ended.
async fn a_desk(ready: &Ready) -> Result<Asset> {
    register::create(
        &ready.manager,
        NewAsset {
            code: "DESK-1".into(),
            name: "Desk".into(),
            category: "computers".into(),
            acquired_on: "2026-08-20".into(),
            first_month: None,
            cost: d("1000"),
            salvage: None,
            life_months: 3,
            note: None,
        },
    )
    .await
}

/// The plan, the worth on the list and what the books are told, all at the
/// places the workspace's currency has.
async fn depreciation_places(currency: &str, month: &str, last: &str, worth: &str) -> Result<()> {
    let ready = ready_in(currency).await?;
    let desk = a_desk(&ready).await?;
    let amounts: Vec<Decimal> = desk.plan.iter().map(|one| one.amount).collect();
    assert_eq!(amounts, [d(month), d(month), d(last)], "{currency}");
    assert_eq!(amounts.iter().sum::<Decimal>(), d("1000"), "{currency}");
    assert_eq!(desk.listed.book_value, d(worth), "{currency}");
    let listed = register::list(&ready.manager, AssetFilter::default()).await?;
    assert_eq!(listed.rows[0].book_value, d(worth), "{currency}");
    let posted = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!(posted.amount, d(month), "{currency}");
    let due = books_due(&ready.handle).await?;
    assert_eq!(due.len(), 1, "{currency}: {due:?}");
    assert_eq!(due[0].amount, d(month), "{currency}");
    Ok(())
}

#[tokio::test]
async fn depreciation_places_jpy() -> Result<()> {
    depreciation_places("JPY", "333", "334", "667").await
}

#[tokio::test]
async fn depreciation_places_kwd() -> Result<()> {
    depreciation_places("KWD", "333.333", "333.334", "666.667").await
}

#[tokio::test]
async fn depreciation_places_try() -> Result<()> {
    depreciation_places("TRY", "333.33", "333.34", "666.67").await
}

/// A month told to the books in hundredths of a yen stays as it was told.
/// The months after it are whole, and the last takes what is left.
#[tokio::test]
async fn a_month_already_in_the_books_keeps_its_amount_and_the_plan_adds_up() -> Result<()> {
    let ready = ready_in("JPY").await?;
    let id = a_desk(&ready).await?.listed.row.id;
    ready
        .handle
        .guarded(
            "CREATE type::record('asset_depreciation', string::concat($asset, '_2026-09')) SET
                 asset = type::record('fixed_asset', $asset), month = '2026-09',
                 amount = 333.33dec;",
        )
        .bind("asset", &id)
        .run()
        .await?;
    let desk = register::asset(&ready.manager, &id).await?;
    let amounts: Vec<Decimal> = desk.plan.iter().map(|one| one.amount).collect();
    assert_eq!(amounts, [d("333.33"), d("333"), d("333.67")]);
    assert_eq!(desk.plan[2].accumulated, d("1000"));
    assert_eq!(desk.plan[2].book_value, d("0"));
    assert_eq!(desk.listed.book_value, d("666.67"));
    // Asked again, the month is found there and nothing more is told.
    let again = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!((again.posted, again.already), (0, 1));
    Ok(())
}

#[tokio::test]
async fn year_turn_night_catches_up_and_names_the_closed_month() -> Result<()> {
    let ready = ready().await?;
    ready
        .db
        .set_clock(Clock::fixed("2027-01-05T09:00:00Z").expect("test input"));
    register::create(
        &ready.manager,
        NewAsset {
            code: "LATE".into(),
            name: "Laptop".into(),
            category: "computers".into(),
            acquired_on: "2026-09-20".into(),
            first_month: None,
            cost: d("100"),
            salvage: None,
            life_months: 3,
            note: None,
        },
    )
    .await?;
    ready
        .handle
        .conn()
        .query("CREATE type::record('fiscal_period','2026-10') SET state='closed'")
        .await?
        .check()?;
    let run = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!(run.posted, 2);
    let waiting = &serde_json::to_value(run).expect("test input")["waiting"][0];
    assert_eq!(waiting["code"], "LATE");
    assert_eq!(waiting["month"], "2026-10");
    assert_eq!(
        plan::depreciate(&ready.manager, Depreciating::default())
            .await?
            .posted,
        0
    );
    let mut days: Vec<_> = books_due(&ready.handle)
        .await?
        .into_iter()
        .map(|one| one.day)
        .collect();
    days.sort();
    assert_eq!(days, ["2026-11-30", "2026-12-31"]);
    ready
        .handle
        .conn()
        .query("UPDATE type::record('fiscal_period','2026-10') SET state='open'")
        .await?
        .check()?;
    assert_eq!(
        plan::depreciate(&ready.manager, Depreciating::default())
            .await?
            .posted,
        1
    );
    let due = books_due(&ready.handle).await?;
    assert_eq!(due.len(), 3);
    assert!(due.iter().any(|one| one.day == "2026-10-31"));
    assert_eq!(due.iter().map(|one| one.amount).sum::<Decimal>(), d("100"));
    Ok(())
}

#[tokio::test]
async fn year_turn_old_register_waits_for_review() -> Result<()> {
    let ready = ready().await?;
    ready.handle.conn().query("CREATE fixed_asset:legacy SET code='OLD', name='Desk', category=asset_category:computers, acquired_on='2026-06-01', cost=300dec, life_months=6, created_by=app_user:manager").await?.check()?;
    let run = plan::depreciate(&ready.manager, Depreciating::default()).await?;
    assert_eq!(run.posted, 1);
    assert_eq!(books_due(&ready.handle).await?[0].day, "2026-09-30");
    let old = register::asset(&ready.manager, "legacy").await?;
    assert_eq!(old.listed.pending, 2);
    assert!(old.plan[0].review);
    assert_eq!(
        plan::decide(&ready.manager, at(&old), true).await?.posted,
        2
    );
    assert!(plan::decide(&ready.manager, at(&old), false).await.is_err());
    assert_eq!(
        plan::depreciate(&ready.manager, Depreciating::default())
            .await?
            .posted,
        0
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_a_transfer_does_not_repeat_the_opening() -> Result<()> {
    let ready = ready().await?;
    let input=serde_json::from_value(serde_json::json!({"code":"TRANSFER","name":"Desk","category":"computers","acquiredOn":"2026-06-01","firstMonth":"2026-09","cost":"300","lifeMonths":6})).expect("transfer");
    register::create(&ready.manager, input).await?;
    assert_eq!(
        plan::depreciate(&ready.manager, Depreciating::default())
            .await?
            .posted,
        1
    );
    assert_eq!(
        plan::depreciate(
            &ready.manager,
            Depreciating {
                month: Some("2026-07".into())
            }
        )
        .await?
        .posted,
        0
    );
    let due = books_due(&ready.handle).await?;
    assert_eq!(
        (due[0].day.as_str(), due[0].amount),
        ("2026-09-30", d("50"))
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_accepting_opening_survives_a_second_upgrade() -> Result<()> {
    let ready = ready().await?;
    ready.handle.conn().query("CREATE fixed_asset:legacy SET code='OLD', name='Desk', category=asset_category:computers, acquired_on='2026-06-01', cost=300dec, life_months=6, created_by=app_user:manager").await?.check()?;
    let old = register::asset(&ready.manager, "legacy").await?;
    plan::decide(&ready.manager, at(&old), false).await?;
    for _ in 0..2 {
        xlarge_module_assets::migrate(&ready.handle).await?;
        plan::depreciate(&ready.manager, Depreciating::default()).await?;
    }
    let old = register::asset(&ready.manager, "legacy").await?;
    assert_eq!(old.listed.pending, 0);
    assert!(old.plan[0].carried && old.plan[1].carried && old.plan[2].posted);
    assert_eq!(books_due(&ready.handle).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn year_turn_correct_purchase_and_transfer() -> Result<()> {
    let ready = ready().await?;
    ready
        .db
        .set_clock(Clock::fixed("2027-01-05T09:00:00Z").expect("fixed"));
    let ctx = &ready.manager;
    let input=serde_json::from_value(serde_json::json!({"code":"CORRECT","name":"Desk","category":"computers","acquiredOn":"2026-12-05","cost":"120","lifeMonths":12})).expect("purchase");
    let id = register::create(ctx, input).await?.listed.row.id;
    let change = |fields: serde_json::Value| {
        let mut value = fields;
        value["id"] = serde_json::json!(id);
        serde_json::from_value(value).expect("edit")
    };
    let moved =
        register::update(ctx, change(serde_json::json!({"acquiredOn":"2026-03-05"}))).await?;
    assert_eq!(moved.listed.row.first_month.as_deref(), Some("2026-03"));
    assert!(moved.plan.iter().all(|m| !m.carried && !m.review));
    for first in ["2026-09", "2026-07"] {
        let edited = register::update(ctx, change(serde_json::json!({"firstMonth":first}))).await?;
        assert_eq!(edited.listed.row.first_month.as_deref(), Some(first));
    }
    assert_eq!(
        plan::depreciate(ctx, Depreciating::default()).await?.posted,
        6
    );
    let posted = register::asset(ctx, &id).await?;
    assert_eq!(posted.listed.pending, 3);
    assert_eq!(plan::decide(ctx, at(&posted), true).await?.posted, 3);
    refused_with(
        register::update(ctx, change(serde_json::json!({"firstMonth":"2026-04"}))).await,
        "assets.posted_already",
    );
    Ok(())
}

#[tokio::test]
async fn year_turn_retirement_removes_the_wait() -> Result<()> {
    let ready = ready().await?;
    let ctx = &ready.manager;
    let asset = a_laptop(&ready, "STOP").await?;
    ready.handle.conn().query("DEFINE TABLE posting_wait SCHEMALESS; CREATE type::record('fiscal_period','2026-09') SET state='closed'").await?.check()?;
    let run = plan::depreciate(ctx, Depreciating::default()).await?;
    assert_eq!(run.waiting.len(), 1);
    register::retire(
        ctx,
        Retiring {
            id: asset.listed.row.id,
            version: asset.listed.row.version,
            day: Some("2026-09-01".into()),
        },
    )
    .await?;
    let ids: Vec<String> = ready
        .handle
        .conn()
        .query("SELECT VALUE document FROM posting_wait")
        .await?
        .take(0)?;
    assert!(ids.is_empty(), "{ids:?}");
    Ok(())
}

#[tokio::test]
async fn year_turn_a_typed_month_survives_a_purchase_correction() -> Result<()> {
    let ready = ready().await?;
    let ctx = &ready.manager;
    let input=serde_json::from_value(serde_json::json!({"code":"EXPLICIT","name":"Desk","category":"computers","acquiredOn":"2026-12-05","firstMonth":"2026-12","cost":"120","lifeMonths":12})).expect("purchase");
    let id = register::create(ctx, input).await?.listed.row.id;
    let moved = register::update(
        ctx,
        serde_json::from_value(serde_json::json!({"id":id,"acquiredOn":"2026-03-05"}))
            .expect("edit"),
    )
    .await?;
    assert_eq!(moved.listed.row.first_month.as_deref(), Some("2026-12"));
    Ok(())
}

#[tokio::test]
async fn year_turn_edit_removes_only_obsolete_waits() -> Result<()> {
    let ready = ready().await?;
    ready
        .db
        .set_clock(Clock::fixed("2027-01-05T09:00:00Z").expect("fixed"));
    let ctx = &ready.manager;
    ready.handle.conn().query("DEFINE TABLE posting_wait SCHEMALESS; CREATE type::record('fiscal_period','2026-12') SET state='closed'").await?.check()?;
    for (code, edit) in [
        ("FIRST", serde_json::json!({"firstMonth":"2027-01"})),
        ("DATE", serde_json::json!({"acquiredOn":"2026-12-01"})),
    ] {
        let input=serde_json::from_value(serde_json::json!({"code":code,"name":"Desk","category":"computers","acquiredOn":"2026-11-01","cost":"120","lifeMonths":12})).expect("asset");
        let id = register::create(ctx, input).await?.listed.row.id;
        let run = plan::depreciate(ctx, Depreciating::default()).await?;
        assert_eq!(run.waiting.len(), 1);
        let mut change = edit;
        change["id"] = serde_json::json!(id);
        register::update(ctx, serde_json::from_value(change).expect("edit")).await?;
        let waits: Vec<String> = ready
            .handle
            .conn()
            .query("SELECT VALUE document FROM posting_wait")
            .await?
            .take(0)?;
        assert!(waits.is_empty(), "{waits:?}");
    }
    Ok(())
}
