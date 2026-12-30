//! Fleet depth (spec 178): the brand and model catalogue, service types, the
//! five kinds of contract with their end-date standing, and each vehicle's
//! total cost.

use rust_decimal::Decimal;
use xlarge_module_vehicles::fleet;
use xlarge_module_vehicles::model::{
    At, ContractChange, NewContract, NewLog, NewServiceType, NewVehicle, NewVehicleModel,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["vehicles", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_vehicles::migrate(&handle).await?;
    xlarge_module_vehicles::seed(&handle).await?;
    Ok(handle)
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

async fn on(day: &str) -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    Ok((db, handle, manager))
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

#[tokio::test]
async fn a_catalogue_a_contract_and_a_vehicle_s_total_cost() -> Result<()> {
    let (_db, handle, mia) = on("2026-10-01").await?;

    let model = fleet::add_model(
        &mia,
        NewVehicleModel {
            brand: "Fiat".into(),
            model: "Doblo".into(),
            category: Some("Van".into()),
        },
    )
    .await?;
    assert_eq!((model.brand.as_str(), model.archived), ("Fiat", false));
    let models = fleet::models(&mia, false, &Page::default()).await?;
    assert_eq!(models.len(), 1);
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_vehicles::actions::definitions())?;
    for (query, wanted) in [(" fiat ", 1), ("OBL", 1), ("van", 1), ("absent", 0)] {
        let answer = registry
            .call(&mia, "vehicles.models", serde_json::json!({"query": query}))
            .await?;
        assert_eq!(
            answer["rows"].as_array().map(Vec::len),
            Some(wanted),
            "{query}"
        );
    }

    fleet::archive_model(
        &mia,
        At {
            id: model.id,
            version: model.version,
        },
    )
    .await?;
    for (all, query, wanted) in [(false, "Fiat", 0), (true, "Fiat", 1), (true, "absent", 0)] {
        let answer = registry
            .call(
                &mia,
                "vehicles.models",
                serde_json::json!({"query": query, "includeArchived": all}),
            )
            .await?;
        assert_eq!(
            answer["rows"].as_array().map(Vec::len),
            Some(wanted),
            "{query}"
        );
    }

    let service = fleet::add_service_type(
        &mia,
        NewServiceType {
            code: "tyre".into(),
            name: "Tyre change".into(),
            interval_km: Some(20_000),
        },
    )
    .await?;
    assert_eq!(
        (service.code.as_str(), service.interval_km),
        ("TYRE", Some(20_000))
    );

    let van = fleet::create(
        &mia,
        NewVehicle {
            plate: "34 ABC 123".into(),
            make: "Fiat".into(),
            model: "Doblo".into(),
            year: 2022,
            odometer: Some(48_000),
            asset: None,
            note: None,
            capacity_kg: None,
            capacity_m3: None,
            chassis: None,
        },
    )
    .await?;
    let van = fleet::add_log(
        &mia,
        NewLog {
            id: van.listed.row.id.clone(),
            version: van.listed.row.version,
            kind: "fuel".into(),
            day: Some("2026-09-30".into()),
            odometer: 48_100,
            litres: Some(d("42.5")),
            amount: Some(d("1000")),
            note: None,
            next_due: None,
            service_type: None,
            service_type_code: None,
        },
    )
    .await?;
    fleet::add_log(
        &mia,
        NewLog {
            id: van.listed.row.id.clone(),
            version: van.listed.row.version,
            kind: "maintenance".into(),
            day: Some("2026-09-30".into()),
            odometer: 48_200,
            litres: None,
            amount: Some(d("500")),
            note: None,
            next_due: None,
            service_type: Some("TYRE".into()),
            service_type_code: None,
        },
    )
    .await?;

    // A lease ending in twenty days, and a kasko already past its day.
    let lease = fleet::add_contract(
        &mia,
        NewContract {
            id: van.listed.row.id.clone(),
            version: None,
            kind: "lease".into(),
            provider: "Ankara Leasing".into(),
            reference: Some("L-1".into()),
            start_day: "2026-01-01".into(),
            end_day: "2026-10-21".into(),
            amount: Some(d("4000")),
            note: None,
        },
    )
    .await?;
    assert_eq!(lease.standing, "due");
    let kasko = fleet::add_contract(
        &mia,
        NewContract {
            id: van.listed.row.id.clone(),
            version: None,
            kind: "kasko".into(),
            provider: "Ankara Sigorta".into(),
            reference: None,
            start_day: "2025-10-01".into(),
            end_day: "2026-09-30".into(),
            amount: Some(d("1500")),
            note: None,
        },
    )
    .await?;
    assert_eq!(kasko.standing, "overdue");
    let contracts = fleet::contracts(&mia, Some(van.listed.row.id.clone())).await?;
    assert_eq!(contracts.len(), 2);

    // The cost: the logbook by kind, plus every contract.
    let costs = fleet::costs(&mia, &Page::default()).await?;
    let row = costs.first().expect("one vehicle");
    assert_eq!(row.fuel, d("1000"));
    assert_eq!(row.maintenance, d("500"));
    assert_eq!(row.contracts, d("5500"));
    assert_eq!(row.total, d("7000"));
    // Its search box, and the search at the top of every page.
    for (typed, wanted) in [("34abc", 1), ("no such car", 0)] {
        let page = Page {
            query: Some(typed.into()),
            ..Page::default()
        };
        assert_eq!(fleet::costs(&mia, &page).await?.len(), wanted, "{typed}");
    }

    let changed = fleet::change_contract(
        &mia,
        ContractChange {
            id: kasko.row.id.clone(),
            version: kasko.row.version,
            provider: None,
            reference: None,
            start_day: None,
            end_day: Some("2026-10-30".into()),
            amount: Some(d("1600")),
            note: Some("Renewed".into()),
        },
    )
    .await?;
    assert_eq!(changed.row.start_day, "2025-10-01");
    assert_eq!(changed.row.end_day, "2026-10-30");
    assert_eq!(changed.row.amount, d("1600"));
    let moving_start = fleet::change_contract(
        &mia,
        ContractChange {
            id: changed.row.id.clone(),
            version: changed.row.version,
            provider: None,
            reference: None,
            start_day: Some("2025-09-01".into()),
            end_day: None,
            amount: None,
            note: None,
        },
    )
    .await;
    assert_eq!(
        moving_start.expect_err("the start day is read-only").code,
        "db.readonly"
    );

    let ended = fleet::end_contract(
        &mia,
        xlarge_module_vehicles::model::At {
            id: lease.row.id.clone(),
            version: lease.row.version,
        },
    )
    .await?;
    assert_eq!(ended.standing, "ended");
    assert_eq!(ended.row.version, lease.row.version + 1);

    // Wrong kinds and dates are refused before anything is written.
    let bad = fleet::add_contract(
        &mia,
        NewContract {
            id: van.listed.row.id.clone(),
            version: None,
            kind: "parking".into(),
            provider: "Nobody".into(),
            reference: None,
            start_day: "2026-01-01".into(),
            end_day: "2026-12-31".into(),
            amount: None,
            note: None,
        },
    )
    .await;
    assert_eq!(
        bad.expect_err("a kind nobody has").code,
        "vehicles.bad_contract_kind"
    );
    let _ = handle;
    Ok(())
}
