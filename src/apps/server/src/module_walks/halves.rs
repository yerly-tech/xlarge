//! A write that would stop half way is refused before it starts, the modules
//! page says of a switch what the switch does, and a till the server holds
//! back takes no other module with it.
#![cfg(test)]

use chrono::{Duration, Utc};
use serde_json::json;
use xlarge_platform::entitlement;

use super::terms::{call, counted, done};
use crate::walk_helpers::*;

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
