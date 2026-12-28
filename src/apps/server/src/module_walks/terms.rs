//! A module whose dependency's term has ended is not there either, and a
//! read-only module is not written through another one.
#![cfg(test)]

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use xlarge_platform::entitlement;

use crate::walk_helpers::*;

pub(super) async fn call(
    server: &Fixture,
    token: &str,
    action: &str,
    context: Value,
) -> (u16, Value) {
    server
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

pub(super) async fn done(server: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, body) = call(server, token, action, context).await;
    assert_eq!(status, 200, "{action}: {body}");
    body
}

/// The numbers a query on the workspace's own database answers.
pub(super) async fn counted(server: &Fixture, query: &str) -> i64 {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query(format!("RETURN count({query})"))
        .await
        .expect("a question");
    let found: Option<i64> = response.take(0).expect("a number");
    found.unwrap_or(0)
}

/// An entry the books are owed, waiting in the outbox.
async fn owed(server: &Fixture, document: &str) {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    xlarge_platform::event::publish(
        &handle,
        "books.entry_due",
        json!({ "document": document, "kind": "delivery.cost", "day": "2026-12-01",
                "reference": document, "amount": "10" }),
    )
    .await
    .expect("an event");
}

/// Run what is due in the workspace now, `stock.tell_low` among it, and say
/// what the job answered: nothing where it ran.
async fn the_job_said(server: &Fixture) -> Option<String> {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "UPDATE job SET next_run_at = time::now() + 1d;
             UPDATE job SET next_run_at = time::now() - 1s WHERE key = 'stock.tell_low'",
        )
        .await
        .and_then(|response| response.check())
        .expect("one job due");
    crate::background::one_pass(
        server.db.clone(),
        server.files.clone(),
        server.tenant.clone(),
        modules::registry().expect("a registry"),
        "Europe/Istanbul".into(),
        "terms".into(),
    )
    .await;
    xlarge_platform::jobs::list(&handle)
        .await
        .expect("the jobs")
        .into_iter()
        .find(|job| job.key == "stock.tell_low")
        .expect("stock's job")
        .last_error
}

/// The rows as they are stored, but the one whose term this walk changes.
async fn rows_but_products(server: &Fixture) -> String {
    let rows: Vec<_> = entitlement::list(&server.db, "acme")
        .await
        .expect("the rows")
        .into_iter()
        .filter(|row| row.module != "products")
        .collect();
    serde_json::to_string(&rows).expect("rows")
}

/// `products` is given for a while and `stock`, which cannot work without it,
/// for good. When the term ends stock is gone with it: from the menu, its
/// screens, its actions, its jobs and what it listens for. The owner still
/// reaches the module screen and the takeout, and it all comes back by itself
/// when the term is extended, with nothing written to any other row.
#[tokio::test]
async fn a_module_goes_with_the_term_of_what_it_needs_and_comes_back_with_it() {
    let server = ready().await;
    let owner = server.owner().await;
    done(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "TERM-1", "name": "Flour", "unit": "KG" }),
    )
    .await;
    let received = json!({ "sku": "TERM-1", "from": "SUPPLIER", "to": "STOCK", "qty": "5" });
    done(&server, &owner, "stock.receive", received.clone()).await;
    let before = rows_but_products(&server).await;

    let until = Utc::now() + Duration::milliseconds(400);
    entitlement::grant(&server.db, "acme", "products", None, Some(until))
        .await
        .expect("a short term");
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    let mut still_there = Vec::new();
    let menu = done(&server, &owner, "shell.describe", json!({})).await["nav"].to_string();
    if menu.contains("screen:stock.") {
        still_there.push("the menu");
    }
    if call(&server, &owner, "screen:stock.on_hand", json!({}))
        .await
        .0
        == 200
    {
        still_there.push("a screen");
    }
    let (status, refused) = call(&server, &owner, "stock.receive", received.clone()).await;
    if status == 200 {
        still_there.push("an action");
    } else {
        assert_eq!(refused["code"], "entitlement.not_enabled", "{refused}");
        assert_eq!(refused["params"]["module"], "stock", "{refused}");
    }
    if the_job_said(&server).await.is_none() {
        still_there.push("a job");
    }
    // The books need products through invoices and sales, two steps away.
    owed(&server, "delivery:while-away").await;
    done(&server, &owner, "events.drain", json!({})).await;
    if counted(&server, "SELECT id FROM posting_intake").await > 0 {
        still_there.push("an event");
    }
    assert!(still_there.is_empty(), "still there: {still_there:?}");

    // What the owner gets out with, and what they switch it on again with.
    let screen = done(&server, &owner, "workspace.modules", json!({})).await;
    let stock = screen["modules"]
        .as_array()
        .expect("the modules")
        .iter()
        .find(|row| row["id"] == "stock")
        .expect("stock")
        .clone();
    assert_eq!(stock["state"], "off", "{stock}");
    assert_eq!(stock["mayOn"], true, "{stock}");
    assert!(
        stock["alsoOn"].to_string().contains("products.module_name"),
        "what comes on with it is named: {stock}"
    );
    done(&server, &owner, "screen:workspace.modules", json!({})).await;
    let takeout = xlarge_platform::tenant::export(&server.db, &server.files, "acme")
        .await
        .expect("a takeout");
    let header: Value =
        serde_json::from_str(takeout.lines().next().expect("a first line")).expect("a header");
    assert!(
        header["switchedOn"].to_string().contains("\"stock\""),
        "the takeout keeps what the owner chose"
    );

    assert_eq!(
        rows_but_products(&server).await,
        before,
        "no row was written"
    );
    entitlement::grant(
        &server.db,
        "acme",
        "products",
        None,
        Some(Utc::now() + Duration::days(30)),
    )
    .await
    .expect("a longer term");
    done(&server, &owner, "stock.receive", received).await;
    done(&server, &owner, "screen:stock.on_hand", json!({})).await;
    assert_eq!(the_job_said(&server).await, None);
    assert_eq!(rows_but_products(&server).await, before, "nor now");
}

/// The owner's own switch brings a module back with what it needs.
#[tokio::test]
async fn switching_on_a_module_whose_dependency_ended_brings_both() {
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
    let (status, refused) = call(&server, &owner, "stock.locations", json!({})).await;
    assert_eq!(status, 403, "{refused}");
    done(
        &server,
        &owner,
        "workspace.switch_on",
        json!({ "id": "stock" }),
    )
    .await;
    done(&server, &owner, "stock.locations", json!({})).await;
    done(&server, &owner, "products.list", json!({})).await;
}

pub(super) async fn read_only(server: &Fixture, module: &str, on: bool) {
    let platform = server.db.platform().await.expect("the platform");
    let modules = [module.to_string()];
    if on {
        entitlement::mark_read_only(&platform, "acme", &modules).await
    } else {
        entitlement::clear_read_only_in(&platform, "acme", &modules).await
    }
    .expect("the mark");
}

/// A payment the bank confirms is a write in invoices. While invoices are
/// read-only it is refused naming them, nothing is stored on either side, and
/// the same confirm goes through once they are open again.
#[tokio::test]
async fn the_bank_does_not_write_a_payment_into_read_only_invoices() {
    let server = ready().await;
    server.sells().await;
    let owner = server.owner().await;
    let partner = done(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890" }),
    )
    .await;
    let draft = done(
        &server,
        &owner,
        "invoice.create",
        json!({ "partner": partner["id"] }),
    )
    .await;
    done(
        &server,
        &owner,
        "invoice.add_line",
        json!({ "id": draft["id"], "description": "Analysis", "qty": "1",
                "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await;
    let draft = done(
        &server,
        &owner,
        "invoice.invoice",
        json!({ "id": draft["id"] }),
    )
    .await;
    let invoice = done(
        &server,
        &owner,
        "invoice.issue",
        json!({ "id": draft["id"], "version": draft["version"] }),
    )
    .await;
    let account = done(
        &server,
        &owner,
        "bank.add_account",
        json!({ "name": "Main", "bank": "Ziraat", "iban": "TR330006100519786457841326",
                "ledgerAccount": "102" }),
    )
    .await;
    let line = done(
        &server,
        &owner,
        "bank.add_line",
        json!({ "account": account["id"], "day": Utc::now().date_naive().to_string(),
                "amount": "120", "description": "EFT", "counterparty": "Deniz Su" }),
    )
    .await;
    let confirm = json!({ "id": line["id"], "version": line["version"], "invoice": invoice["id"] });

    read_only(&server, "invoice", true).await;
    let (status, refused) = call(&server, &owner, "bank.confirm", confirm.clone()).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.read_only", "{refused}");
    assert_eq!(refused["params"]["module"], "invoice", "{refused}");
    assert_eq!(refused["params"]["app"], "invoice.module_name", "{refused}");
    for language in ["tr", "en", "de"] {
        let words = modules::dictionary(language).expect("the words");
        assert!(
            words["entitlement.read_only"]
                .as_str()
                .expect("a sentence")
                .contains("{app}"),
            "{language} does not name the module"
        );
        assert!(words["invoice.module_name"].is_string(), "{language}");
    }
    let now = done(&server, &owner, "bank.line", json!({ "id": line["id"] })).await;
    assert_eq!(now["state"], "open", "{now}");
    assert_eq!(counted(&server, "SELECT id FROM invoice_payment").await, 0);

    read_only(&server, "invoice", false).await;
    let paid = done(&server, &owner, "bank.confirm", confirm).await;
    assert_eq!(paid["state"], "matched", "{paid}");
    assert_eq!(counted(&server, "SELECT id FROM invoice_payment").await, 1);
}

/// Confirming an order is sales' own, and holding goods for it is stock's.
/// While stock is read-only the order is confirmed and stock is left as it
/// was, as it is where the workspace has no stock.
#[tokio::test]
async fn a_hook_of_a_read_only_module_leaves_it_as_it_was() {
    let server = ready().await;
    let owner = server.owner().await;
    let partner = done(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await;
    done(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "HOOK-1", "name": "Flour", "unit": "KG" }),
    )
    .await;
    done(
        &server,
        &owner,
        "stock.receive",
        json!({ "sku": "HOOK-1", "from": "SUPPLIER", "to": "STOCK", "qty": "5" }),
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
        json!({ "id": order["id"], "product": "HOOK-1", "qty": "2", "unitPrice": "10",
                "vatCode": "KDV20" }),
    )
    .await;

    read_only(&server, "stock", true).await;
    let confirmed = done(
        &server,
        &owner,
        "sales.confirm_order",
        json!({ "id": order["id"], "version": order["version"] }),
    )
    .await;
    assert_eq!(confirmed["state"], "confirmed", "{confirmed}");
    assert_eq!(
        counted(&server, "SELECT id FROM stock_reservation").await,
        0
    );
}

/// What the books are owed while they are read-only waits in the outbox with
/// no attempt spent on it, and is kept once they are open again.
#[tokio::test]
async fn an_event_for_a_read_only_module_waits_for_it() {
    let server = ready().await;
    let owner = server.owner().await;
    read_only(&server, "accounting", true).await;
    owed(&server, "delivery:waits").await;
    for _ in 0..7 {
        done(&server, &owner, "events.drain", json!({})).await;
        ask_again(&server).await;
    }
    assert_eq!(counted(&server, "SELECT id FROM posting_intake").await, 0);
    assert_eq!(
        counted(
            &server,
            "SELECT id FROM _outbox WHERE delivered_at = NONE AND attempts = 0
                 AND last_error = 'entitlement.read_only'"
        )
        .await,
        1
    );

    read_only(&server, "accounting", false).await;
    done(&server, &owner, "events.drain", json!({})).await;
    assert_eq!(counted(&server, "SELECT id FROM posting_intake").await, 1);
    assert_eq!(
        counted(&server, "SELECT id FROM _outbox WHERE delivered_at = NONE").await,
        0
    );
}

/// The wait a held event has, over: the walk does not sit through it.
async fn ask_again(server: &Fixture) {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query("UPDATE _outbox SET claimed_until = NONE WHERE delivered_at = NONE")
        .await
        .and_then(|response| response.check())
        .expect("no wait");
}
