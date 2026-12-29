//! A sale rung up offline, sent by two clients. A browser may have a tab with
//! an older client open beside a newer one, and each sends what it has queued:
//! the older one without a retry key, in a batch of its own, the newer one with
//! one. Both keep the sale's own key, and the till's queue rests on the door
//! booking that key once, whoever comes first and whoever waits.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::entitlement;
use xlarge_platform::identity::Role;

use crate::agent_walks::said_of;
use crate::walk_helpers::{Fixture, holding_the_till, ready};

struct Till {
    server: Fixture,
    owner: String,
    manager: String,
    till: String,
}

impl Till {
    async fn open() -> Self {
        let server = ready().await;
        entitlement::grant(&server.db, server.tenant.as_str(), "pos", None, None)
            .await
            .expect("granted");
        let owner = server.owner().await;
        let manager = server.joins(Role::Manager).await;
        let mut desk = Self {
            server,
            owner,
            manager,
            till: String::new(),
        };
        let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
        let paper = desk.call("products.create", paper).await;
        let id = format!("product:{}", paper["id"].as_str().expect("an id"));
        let price = json!({ "id": id, "price": "100", "vat": "KDV20" });
        desk.call("sales.set_price", price).await;
        let goods = json!({ "sku": "PAPER", "from": "SUPPLIER", "to": "STOCK", "qty": "90", "value": "3600" });
        desk.call("stock.receive", goods).await;
        let till = json!({ "name": "Front counter", "shelf": "STOCK" });
        let till = desk.call("pos.add_till", till).await;
        desk.till = till["id"].as_str().expect("an id").to_string();
        let session = json!({ "till": desk.till, "openingCash": "0" });
        desk.call("pos.open_session", session).await;
        desk
    }

    async fn call(&self, action: &str, input: Value) -> Value {
        let (status, _, answer) = said_of(&self.server, &self.owner, action, &input, None).await;
        assert_eq!(status, 200, "{action}: {answer}");
        answer
    }

    /// Send the sales with these keys: the status, and what became of it.
    async fn send(&self, keys: &[&str], batch: Option<&str>) -> (u16, Option<String>) {
        let sales: Vec<Value> = keys
            .iter()
            .map(|key| {
                json!({ "key": key, "localCode": format!("L-{key}"), "cash": "120",
                        "lines": [{ "product": "PAPER", "qty": "1" }] })
            })
            .collect();
        let input = json!({ "till": self.till, "sales": sales });
        let action = "pos.flush_offline";
        let (status, [_, outcome], _) =
            said_of(&self.server, &self.owner, action, &input, batch).await;
        (status, outcome)
    }

    /// The same sale from a client: the older one has it in a batch with
    /// another sale and sends no key of the batch's.
    async fn sends(&self, client: &str, sale: &str) -> (u16, Option<String>) {
        match client {
            "older" => self.send(&[&format!("{sale}-other"), sale], None).await,
            _ => self.send(&[sale], Some(&format!("batch-{sale}"))).await,
        }
    }

    /// How many sales are booked under this key's code.
    async fn booked(&self, key: &str) -> usize {
        let handle = self
            .server
            .db
            .tenant(&self.server.tenant)
            .await
            .expect("a handle");
        let mut found = handle
            .conn()
            .query("SELECT VALUE state FROM pos_sale WHERE local_code = $code")
            .bind(("code", format!("L-{key}")))
            .await
            .expect("asked");
        let states: Vec<String> = found.take(0).expect("states");
        assert!(
            states.iter().all(|state| state == "completed"),
            "{states:?}"
        );
        states.len()
    }

    async fn gated(&self) {
        let tier = json!({ "subject": "action:pos.flush_offline", "firstStep": "manager" });
        self.call("approvals.add_policy", tier).await;
    }

    /// The steps a manager has to decide.
    async fn inbox(&self) -> Vec<String> {
        let action = "approvals.inbox";
        let (_, _, inbox) = said_of(&self.server, &self.manager, action, &json!({}), None).await;
        let rows = inbox["rows"].as_array().expect("rows");
        rows.iter()
            .map(|row| row["id"].as_str().expect("a step").to_string())
            .collect()
    }

    async fn decide(&self, step: &str, decision: &str) {
        let action = "approvals.decide";
        let input = json!({ "step": step, "decision": decision, "reason": "So" });
        let (status, _, answer) = said_of(&self.server, &self.manager, action, &input, None).await;
        assert_eq!(status, 200, "{answer}");
    }
}

fn done(said: &str) -> (u16, Option<String>) {
    (200, Some(said.to_string()))
}

const ORDERS: [[&str; 2]; 2] = [["older", "newer"], ["newer", "older"]];

#[tokio::test]
async fn a_sale_two_clients_send_is_booked_once() {
    let desk = Till::open().await;
    for order in ORDERS {
        let sale = format!("free-{}", order[0]);
        for client in order {
            assert_eq!(desk.sends(client, &sale).await, done("done"), "{order:?}");
            assert_eq!(desk.booked(&sale).await, 1, "{client} of {order:?}");
        }
        // The newer one asks again, as after an answer it never heard.
        assert_eq!(desk.sends("newer", &sale).await, done("done; repeat"));
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.booked(&format!("{sale}-other")).await, 1);
    }
    // At the same moment one may be told that the sale is on its way. That is
    // an error, so its client keeps the sale and sends it again.
    for round in 0..4 {
        let sale = format!("at-once-{round}");
        tokio::join!(desk.sends("older", &sale), desk.sends("newer", &sale));
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.sends("older", &sale).await.0, 200);
        assert_eq!(desk.sends("newer", &sale).await.0, 200);
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.booked(&format!("{sale}-other")).await, 1);
    }
    // One was booked before the other had to wait.
    for [first, _] in ORDERS {
        let sale = format!("before-{first}");
        assert_eq!(desk.sends(first, &sale).await, done("done"));
    }
    desk.gated().await;
    for [first, second] in ORDERS {
        let sale = format!("before-{first}");
        assert_eq!(desk.sends(second, &sale).await, done("waiting"));
        for step in desk.inbox().await {
            desk.decide(&step, "approved").await;
        }
        assert_eq!(desk.booked(&sale).await, 1, "{first}, then {second}");
    }
}

/// Both wait, and each is decided for itself: whichever is approved first books
/// the sale, and the other finds it booked. One that is refused takes nothing
/// from the one that is approved.
#[tokio::test]
async fn a_sale_two_clients_wait_with_is_booked_once() {
    let desk = Till::open().await;
    desk.gated().await;
    let (yes, no) = ("approved", "rejected");
    for order in ORDERS {
        for decisions in [[yes, yes], [no, yes], [yes, no]] {
            for last_first in [false, true] {
                let sale = format!("{}-{}-{last_first}", order[0], decisions.join("-"));
                let mut steps: Vec<String> = Vec::new();
                for client in order {
                    let sent = desk.sends(client, &sale).await;
                    assert_eq!(sent, done("waiting"), "{sale}");
                    let inbox = desk.inbox().await.into_iter();
                    let new: Vec<_> = inbox.filter(|step| !steps.contains(step)).collect();
                    steps.extend(new);
                }
                assert_eq!(steps.len(), 2, "{sale}");
                assert_eq!(desk.booked(&sale).await, 0, "{sale}");
                let mut each: Vec<_> = steps.iter().zip(decisions).collect();
                if last_first {
                    each.reverse();
                }
                for (step, decision) in each {
                    desk.decide(step, decision).await;
                }
                assert_eq!(desk.booked(&sale).await, 1, "{sale}");
                let newer = usize::from(order[1] == "newer");
                let became = if decisions[newer] == yes {
                    "approved"
                } else {
                    "refused"
                };
                let again = desk.sends("newer", &sale).await;
                assert_eq!(again, done(&format!("{became}; repeat")), "{sale}");
                assert_eq!(desk.booked(&sale).await, 1, "{sale}");
            }
        }
    }
}

/// A code presented on a draft sale through the door: refused, and the sale
/// left as it was, where the till has no row and where the server holds it
/// back; taken off the sale once the workspace has its till.
#[tokio::test]
async fn a_code_is_taken_off_a_sale_only_where_there_is_a_till() {
    if !holding_the_till("till_walks::a_code_is_taken_off_a_sale_only_where_there_is_a_till") {
        return;
    }
    entitlement::hold_back("pos", false);
    let desk = Till::open().await;
    let (db, tenant) = (&desk.server.db, desk.server.tenant.as_str());
    let sale = desk
        .call("pos.open_sale", json!({ "till": desk.till }))
        .await;
    let line =
        json!({ "id": sale["id"], "version": sale["version"], "product": "PAPER", "qty": "2" });
    desk.call("pos.add_line", line).await;
    let tenth = json!({ "code": "TENTH", "name": "A tenth", "kind": "discount", "percent": "10" });
    let program = desk.call("loyalty.add_program", tenth).await;
    let code = json!({ "code": "TEN", "program": program["id"] });
    desk.call("loyalty.issue_code", code).await;
    let gross = async || desk.call("pos.sale", json!({ "id": sale["id"] })).await["gross"].clone();
    let apply = json!({ "code": "TEN", "documentKind": "sale", "document": sale["id"] });

    for held in [false, true] {
        if held {
            entitlement::hold_back("pos", true);
        } else {
            let platform = db.platform().await.expect("the platform");
            platform
                .conn()
                .query("DELETE entitlement WHERE tenant = $tenant AND module = 'pos'")
                .bind(("tenant", tenant.to_string()))
                .await
                .and_then(|response| response.check())
                .expect("no row");
        }
        let (status, _, said) =
            said_of(&desk.server, &desk.owner, "loyalty.apply", &apply, None).await;
        assert_eq!(status, 403, "held {held}: {said}");
        assert!(
            said.to_string().contains("entitlement.not_enabled"),
            "{said}"
        );
        entitlement::hold_back("pos", false);
        entitlement::grant(db, tenant, "pos", None, None)
            .await
            .expect("granted");
        assert_eq!(gross().await, "240.00", "held {held}");
    }
    desk.call("loyalty.apply", apply).await;
    assert_eq!(gross().await, "216.00");
}
