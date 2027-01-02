//! A fixed asset and a vehicle walked through the server (spec 114): a
//! laptop of 12,000.00 over 36 months registered, handed over and its month
//! of depreciation run twice; once the outbox has been drained and the posting
//! run has run, 770 holds the month's 333.33 and 257 the same against it,
//! once. A vehicle given the laptop's sibling asset, a driver and two fuel
//! entries, and the lower odometer refused. The plan's cents, retirement,
//! custody's guard and the inspection's bell are the modules' own tests.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::entitlement;

use crate::walk_helpers::{Fixture, ready};

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = ask(fixture, token, action, context).await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

fn amount(value: &Value) -> String {
    let text = value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string());
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

fn balance_of(trial: &Value, code: &str) -> String {
    trial["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["code"] == code)
        .map(|row| amount(&row["balance"]))
        .unwrap_or_else(|| "0".into())
}

#[tokio::test]
async fn an_assets_month_of_depreciation_reaches_the_journal_once() {
    let server = ready().await;
    for module in ["assets", "vehicles", "employees", "accounting"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let owner = server.owner().await;
    let card = call(
        &server,
        &owner,
        "employees.create",
        json!({ "name": "Ada Lovelace" }),
    )
    .await;
    let card = card["id"].as_str().expect("a card").to_string();

    let laptop = call(
        &server,
        &owner,
        "assets.create",
        json!({ "code": "DB-001", "name": "Laptop", "category": "computers",
                "acquiredOn": "2025-01-10", "cost": "12000.00", "lifeMonths": 36 }),
    )
    .await;
    let id = laptop["id"].as_str().expect("an id").to_string();
    assert_eq!(laptop["next"]["screen"], "screen:assets.asset");
    assert_eq!(laptop["items"][0]["month"], "2025-02");
    assert_eq!(amount(&laptop["items"][0]["amount"]), "333.33");
    let held = call(
        &server,
        &owner,
        "assets.hand_over",
        json!({ "id": id, "version": laptop["version"], "employee": card, "day": "2025-01-10" }),
    )
    .await;
    assert_eq!(held["holderName"], "Ada Lovelace");

    // The same month asked twice: told to the books once.
    let first = call(
        &server,
        &owner,
        "assets.depreciate",
        json!({ "month": "2025-02" }),
    )
    .await;
    assert_eq!(first["posted"], 1, "{first}");
    let second = call(
        &server,
        &owner,
        "assets.depreciate",
        json!({ "month": "2025-02" }),
    )
    .await;
    assert_eq!(
        (second["posted"].clone(), second["already"].clone()),
        (json!(0), json!(1))
    );
    call(&server, &owner, "events.drain", json!({})).await;
    let ran = call(&server, &owner, "accounting.post", json!({})).await;
    assert!(
        ran["refused"].as_array().is_some_and(Vec::is_empty),
        "{ran}"
    );
    let trial = call(
        &server,
        &owner,
        "accounting.trial_balance",
        json!({ "from": "2025-01-01", "to": "2025-12-31" }),
    )
    .await;
    assert_eq!(balance_of(&trial, "770"), "333.33", "{trial}");
    assert_eq!(balance_of(&trial, "257"), "-333.33", "{trial}");

    // A vehicle that is the company's second asset, its driver, its logbook.
    call(
        &server,
        &owner,
        "assets.create",
        json!({ "code": "TS-001", "name": "Van", "category": "vehicles",
                "acquiredOn": "2025-01-10", "cost": "900000", "lifeMonths": 60 }),
    )
    .await;
    let van = call(
        &server,
        &owner,
        "vehicles.create",
        json!({ "plate": "34 ABC 123", "make": "Fiat", "model": "Doblo", "year": 2022,
                "odometer": 48200, "asset": "ts-001" }),
    )
    .await;
    assert_eq!(van["assetCode"], "TS-001");
    let van_id = van["id"].as_str().expect("a vehicle").to_string();
    let van = call(
        &server,
        &owner,
        "vehicles.set_driver",
        json!({ "id": van_id, "version": van["version"], "employee": card }),
    )
    .await;
    assert_eq!(van["driverName"], "Ada Lovelace");
    // add_log reads the version the form last saw (the vehicles card sends
    // /vehicle/version). Each entry moves that version on.
    let mut version = van["version"].clone();
    for (odometer, litres) in [(48_650, "42.5"), (49_100, "40")] {
        let logged = call(
            &server,
            &owner,
            "vehicles.add_log",
            json!({ "id": van_id, "version": version, "kind": "fuel", "odometer": odometer,
                    "litres": litres, "amount": "1900" }),
        )
        .await;
        version = logged["version"].clone();
    }
    let (status, refused) = ask(
        &server,
        &owner,
        "vehicles.add_log",
        json!({ "id": van_id, "version": version, "kind": "fuel", "odometer": 49_000,
                "litres": "5" }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "vehicles.odometer_back");
}

#[tokio::test]
async fn year_turn_closed_depreciation_stays_in_the_check() {
    let server = ready().await;
    server
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-10T09:00:00Z").expect("fixed"));
    for module in ["assets", "accounting"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("grant");
    }
    let owner = server.owner().await;
    server
        .joins(xlarge_platform::identity::Role::Accountant)
        .await;
    call(&server,&owner,"assets.create",json!({"code":"OLD","name":"Desk","category":"computers","acquiredOn":"2026-11-01","cost":"100","lifeMonths":2})).await;
    call(
        &server,
        &owner,
        "accounting.close_period",
        json!({"id":"2026-12"}),
    )
    .await;
    let handle = server.db.tenant(&server.tenant).await.expect("workspace");
    for day in ["2027-01-10T09:00:00Z", "2027-01-11T09:00:00Z"] {
        server
            .db
            .set_clock(xlarge_platform::clock::Clock::fixed(day).expect("fixed"));
        let run = call(&server, &owner, "assets.depreciate", json!({})).await;
        assert_eq!(run["waiting"][0]["month"], "2026-12", "{run}");
        let mut rows = handle
            .conn()
            .query("SELECT VALUE reference FROM posting_wait")
            .await
            .expect("waits")
            .check()
            .expect("wait query");
        assert_eq!(
            rows.take::<Vec<String>>(0).expect("waiting assets"),
            ["OLD"]
        );
        call(&server, &owner, "events.drain", json!({})).await;
        let findings = call(&server, &owner, "accounting.findings", json!({})).await;
        assert_eq!(findings["rows"][0]["kind"], "closed_month", "{findings}");
        assert_eq!(findings["rows"][0]["reference"], "OLD");
        let check = call(&server, &owner, "accounting.check", json!({})).await;
        assert_eq!(check["errors"], 1);
    }

    let mut notices=handle.conn().query("SELECT VALUE type::record('app_user',user).role FROM notification WHERE code='accounting.alert.waits' ORDER BY user").await.expect("notices");
    let mut roles: Vec<String> = notices.take(0).expect("roles");
    roles.sort();
    assert_eq!(roles, ["accountant", "owner"]);
    handle
        .conn()
        .query("UPDATE posting_wait SET amount += 1dec WHERE company = company:the")
        .await
        .expect("change")
        .check()
        .expect("amount");
    for _ in 0..2 {
        call(&server, &owner, "accounting.check", json!({})).await;
    }
    let mut notices=handle.conn().query("SELECT VALUE type::record('app_user',user).role FROM notification WHERE code='accounting.alert.waits' ORDER BY user").await.expect("changed waits");
    let mut roles: Vec<String> = notices.take(0).expect("roles");
    roles.sort();
    assert_eq!(roles, ["accountant", "accountant", "owner", "owner"]);
    call(
        &server,
        &owner,
        "accounting.reopen_period",
        json!({"id":"2026-12","reopenReason":"Post depreciation"}),
    )
    .await;
    let posted = call(&server, &owner, "assets.depreciate", json!({})).await;
    assert_eq!(posted["posted"], 1);
    let mut unread = handle
        .conn()
        .query("SELECT VALUE user FROM notification WHERE code='accounting.alert.waits' AND read_at=NONE")
        .await
        .expect("bell")
        .check()
        .expect("notice query");
    assert!(unread.take::<Vec<String>>(0).expect("roles").is_empty());
    call(&server, &owner, "events.drain", json!({})).await;
    call(&server, &owner, "accounting.post", json!({})).await;
    let findings = call(&server, &owner, "accounting.findings", json!({})).await;
    assert_eq!(findings["rows"], json!([]));
}

#[tokio::test]
async fn year_turn_one_notice_for_new_waits() {
    let server = ready().await;
    server
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-10T09:00:00Z").expect("fixed"));
    for module in ["assets", "accounting"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("grant");
    }
    let token = server.owner().await;
    for n in 1..=6 {
        call(&server,&token,"assets.create",json!({"code":format!("A{n}"),"name":"Desk","category":"computers","acquiredOn":"2026-10-01","cost":"100","lifeMonths":2})).await;
    }
    for month in ["2026-11", "2026-12"] {
        call(
            &server,
            &token,
            "accounting.close_period",
            json!({"id":month}),
        )
        .await;
    }
    call(&server, &token, "assets.depreciate", json!({})).await;
    for _ in 0..2 {
        assert_eq!(
            call(&server, &token, "accounting.check", json!({})).await["errors"],
            12
        );
    }
    let ctx = xlarge_platform::context::Ctx::open(
        &server.db,
        &server.files,
        server.tenant.as_str(),
        &token,
    )
    .await
    .unwrap();
    let notices = xlarge_platform::notify::unread(
        ctx.handle(),
        &ctx.principal().user,
        xlarge_platform::identity::Role::Owner,
    )
    .await
    .unwrap();
    let waits: Vec<_> = notices
        .iter()
        .filter(|n| n.link.as_deref() == Some("screen:accounting.findings"))
        .collect();
    assert_eq!(waits.len(), 1);
    let params = waits[0].params.as_ref().unwrap();
    let items = params["items"].as_str().unwrap();
    assert_eq!(items.matches("2026-").count(), 10);
    assert!(items.contains("A1") && items.contains("2026-11") && items.contains("2026-12"));
    assert_eq!(params["more"], 2);
}
