//! A write that would stop half way is refused before it starts, the modules
//! page says of a switch what the switch does, and a till the server holds
//! back takes no other module with it.
#![cfg(test)]

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use xlarge_platform::entitlement;

use super::terms::{call, counted, done, read_only};
use crate::walk_helpers::*;

/// Everything stored in these tables, as text to compare.
async fn stored(server: &Fixture, tables: &[&str]) -> String {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut all = String::new();
    for table in tables {
        let mut found = handle
            .conn()
            .query(format!("SELECT * FROM {table} ORDER BY id"))
            .await
            .expect("a question");
        let rows: Vec<Value> = found.take(0).expect("rows");
        all.push_str(&format!("{table}: {rows:?}\n"));
    }
    all
}

/// Refused as read-only, naming the module, with nothing stored in `tables`.
async fn refused_whole(
    server: &Fixture,
    owner: &str,
    (action, input): (&str, &Value),
    module: &str,
    tables: &[&str],
) {
    read_only(server, module, true).await;
    let before = stored(server, tables).await;
    let (status, refused) = call(server, owner, action, input.clone()).await;
    assert_eq!(status, 403, "{action}: {refused}");
    assert_eq!(refused["code"], "entitlement.read_only", "{refused}");
    assert_eq!(refused["params"]["module"], module, "{refused}");
    assert_eq!(refused["params"]["action"], action, "{refused}");
    assert_eq!(stored(server, tables).await, before, "{action} was kept");
    read_only(server, module, false).await;
}

async fn paper(server: &Fixture, owner: &str) {
    let paper = done(
        server,
        owner,
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }),
    )
    .await;
    let id = format!("product:{}", paper["id"].as_str().expect("an id"));
    done(
        server,
        owner,
        "sales.set_price",
        json!({ "id": id, "price": "100", "vat": "KDV20" }),
    )
    .await;
}

/// A sale is completed, and taken back, with its goods or not at all.
#[tokio::test]
async fn a_till_neither_completes_nor_reverses_a_sale_without_its_goods() {
    let server = ready().await;
    entitlement::grant(&server.db, "acme", "pos", None, None)
        .await
        .expect("a till");
    let owner = server.owner().await;
    paper(&server, &owner).await;
    done(
        &server,
        &owner,
        "stock.receive",
        json!({ "sku": "PAPER", "from": "SUPPLIER", "to": "STOCK", "qty": "9", "value": "360" }),
    )
    .await;
    let till = done(
        &server,
        &owner,
        "pos.add_till",
        json!({ "name": "Front counter", "shelf": "STOCK" }),
    )
    .await;
    done(
        &server,
        &owner,
        "pos.open_session",
        json!({ "till": till["id"], "openingCash": "0" }),
    )
    .await;
    let sale = done(
        &server,
        &owner,
        "pos.open_sale",
        json!({ "till": till["id"] }),
    )
    .await;
    let sale = done(
        &server,
        &owner,
        "pos.add_line",
        json!({ "id": sale["id"], "version": sale["version"], "product": "PAPER", "qty": "2" }),
    )
    .await;

    let tables = ["pos_sale", "stock_move", "stock_on_hand"];
    let complete = json!({ "id": sale["id"], "version": sale["version"], "cash": "240" });
    let asked = ("pos.complete", &complete);
    refused_whole(&server, &owner, asked, "stock", &tables).await;
    let sold = done(&server, &owner, "pos.complete", complete).await;
    assert_eq!(sold["state"], "completed", "{sold}");

    let reverse = json!({ "id": sold["id"], "version": sold["version"], "reason": "Returned" });
    let asked = ("pos.reverse", &reverse);
    refused_whole(&server, &owner, asked, "stock", &tables).await;
    let back = done(&server, &owner, "pos.reverse", reverse).await;
    assert_eq!(back["state"], "reversed", "{back}");
}

/// A delivery that comes in is on the order and on the shelf, or on neither.
#[tokio::test]
async fn a_delivery_is_kept_whole_or_not_at_all() {
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query("DELETE approval_policy WHERE subject = 'purchase.order'")
        .await
        .and_then(|response| response.check())
        .expect("the tier put away");
    let owner = server.owner().await;
    paper(&server, &owner).await;
    let supplier = done(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Reagent Co", "kind": "supplier" }),
    )
    .await;
    let order = done(
        &server,
        &owner,
        "purchase.create_order",
        json!({ "partner": supplier["id"] }),
    )
    .await;
    let line = done(
        &server,
        &owner,
        "purchase.add_line",
        json!({ "id": order["id"], "product": "PAPER", "qty": "10", "unitPrice": "1",
                "vatCode": "KDV20A" }),
    )
    .await;
    let now = done(
        &server,
        &owner,
        "purchase.order",
        json!({ "id": order["id"] }),
    )
    .await;
    done(
        &server,
        &owner,
        "purchase.submit",
        json!({ "id": order["id"], "version": now["version"] }),
    )
    .await;

    let tables = [
        "purchase_order_line",
        "purchase_receipt",
        "stock_move",
        "stock_on_hand",
    ];
    let receive = json!({ "id": line["id"], "qty": "10", "place": "STOCK" });
    let before = stored(&server, &tables).await;
    read_only(&server, "stock", true).await;
    let (status, refused) = call(&server, &owner, "purchase.receive", receive.clone()).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.read_only", "{refused}");
    assert_eq!(stored(&server, &tables).await, before, "half a delivery");
    read_only(&server, "stock", false).await;
    done(&server, &owner, "purchase.receive", receive).await;
    assert_ne!(stored(&server, &tables).await, before);
}

/// The page and the switch say the same of a module, also when the term of
/// something in between has ended: what is still switched on still holds what
/// it needs, though nobody can open it.
#[tokio::test]
async fn the_modules_page_says_what_the_switch_does_when_a_term_has_ended() {
    let server = ready().await;
    let owner = server.owner().await;
    entitlement::grant(
        &server.db,
        "acme",
        "products",
        None,
        Some(Utc::now() - Duration::days(1)),
    )
    .await
    .expect("a term that ended");
    let listed = done(&server, &owner, "workspace.modules", json!({})).await;
    let keys: Vec<String> = listed["rows"]
        .as_array()
        .or_else(|| listed["modules"].as_array())
        .expect("the modules")
        .iter()
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .collect();
    assert!(keys.iter().any(|key| key == "uom"), "{keys:?}");

    // One that is needed by a module that waits, and is not itself waiting.
    let row = done(&server, &owner, "workspace.module", json!({ "id": "uom" })).await;
    let row = &row["module"];
    assert_eq!(row["mayOff"], false, "{row}");
    let needed: Vec<&str> = row["neededBy"]
        .as_array()
        .expect("names")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(needed.contains(&"stock.module_name"), "{needed:?}");
    assert!(!needed.contains(&"products.module_name"), "its term ended");
    let (status, refused) = call(
        &server,
        &owner,
        "workspace.switch_off",
        json!({ "id": "uom" }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "entitlement.needed_by", "{refused}");

    // What waits is still switched on, so it can be switched off.
    let row = done(
        &server,
        &owner,
        "workspace.module",
        json!({ "id": "stock" }),
    )
    .await;
    let off = row["module"]["mayOff"].as_bool().expect("a yes or a no");
    let (status, said) = call(
        &server,
        &owner,
        "workspace.switch_off",
        json!({ "id": "stock" }),
    )
    .await;
    assert_eq!(status == 200, off, "{row} but {said}");
}

const ALONE: &str = "XLARGE_WALK_ALONE";

/// A server that offers no till (`XLARGE_POS` is off unless it is asked for)
/// keeps loyalty where it was given: its screens, its menu entries, and its
/// discount on an order. What a server holds back is one list for the whole
/// process, and other walks sell at a till beside this one, so this walk runs
/// itself again in a process of its own.
#[tokio::test]
async fn a_till_the_server_holds_back_leaves_loyalty_where_it_was() {
    if std::env::var_os(ALONE).is_none() {
        let ran = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args([
                "--exact",
                "module_walks::halves::a_till_the_server_holds_back_leaves_loyalty_where_it_was",
                "--nocapture",
            ])
            .env(ALONE, "1")
            .output()
            .expect("a process");
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{said}\n{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        return;
    }
    entitlement::hold_back("pos", true);
    let server = ready().await;
    for module in ["pos", "loyalty"] {
        entitlement::grant(&server.db, "acme", module, None, None)
            .await
            .expect("given");
    }
    let owner = server.owner().await;
    let (status, refused) = call(&server, &owner, "pos.tills", json!({})).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.not_enabled", "{refused}");
    let menu = done(&server, &owner, "shell.describe", json!({})).await["nav"].to_string();
    assert!(!menu.contains("screen:pos."), "{menu}");
    assert!(menu.contains("screen:loyalty.programs"), "{menu}");

    let program = done(
        &server,
        &owner,
        "loyalty.add_program",
        json!({ "code": "TEN", "name": "Ten per cent", "kind": "discount", "percent": "10" }),
    )
    .await;
    done(
        &server,
        &owner,
        "loyalty.issue_code",
        json!({ "code": "WELCOME10", "program": program["id"] }),
    )
    .await;
    let listed = done(&server, &owner, "loyalty.programs", json!({})).await;
    assert!(listed.to_string().contains("Ten per cent"), "{listed}");
    paper(&server, &owner).await;
    let partner = done(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await;
    let order = done(
        &server,
        &owner,
        "sales.create_order",
        json!({ "partner": partner["id"] }),
    )
    .await;
    done(
        &server,
        &owner,
        "sales.add_order_line",
        json!({ "id": order["id"], "product": "PAPER", "qty": "1", "unitPrice": "100",
                "vatCode": "KDV20" }),
    )
    .await;
    let applied = done(
        &server,
        &owner,
        "loyalty.apply",
        json!({ "code": "WELCOME10", "documentKind": "order", "document": order["id"] }),
    )
    .await;
    assert_eq!(applied["amountKurus"], 1200, "a tenth of 120.00: {applied}");
    assert_eq!(
        counted(&server, "SELECT id FROM loyalty_redemption").await,
        1
    );

    // The till's own term is another matter: it ends, and loyalty goes.
    let ended = Some(Utc::now() - Duration::days(1));
    entitlement::grant(&server.db, "acme", "pos", None, ended)
        .await
        .expect("a term that ended");
    let (status, refused) = call(&server, &owner, "loyalty.programs", json!({})).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.not_enabled", "{refused}");
}
