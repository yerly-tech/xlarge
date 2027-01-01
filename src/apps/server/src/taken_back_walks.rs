//! A colleague takes back a waiting order the asker sent, through the door, in a
//! workspace the server has started on again since.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::identity::Role;

use crate::gate_walks::call;
use crate::walk_helpers::*;

async fn press(fixture: &Fixture, token: &str, action: &str, order: &Value) -> (u16, Value) {
    let context = json!({ "id": order["id"], "version": order["version"] });
    let body = json!({ "surfaceId": "", "action": action, "context": context });
    fixture.post(body, Some(token)).await
}

/// The ways back the order's own screen offers this person.
async fn offered(fixture: &Fixture, token: &str, order: &Value) -> Vec<&'static str> {
    let context = json!({ "id": order["id"] });
    let body = json!({ "surfaceId": "", "action": "screen:purchase.order", "context": context });
    let (status, screen) = fixture.post(body, Some(token)).await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    ["purchase.withdraw", "purchase.cancel"]
        .into_iter()
        .filter(|action| drawn.contains(&format!("\"{action}\"")))
        .collect()
}

/// **Somebody who may change the order is offered both and does both; somebody
/// who may only read it is offered neither and refused.** A start of the server
/// keeps the rule, and removes nothing of it as a stranger's.
#[tokio::test]
async fn a_colleague_takes_a_waiting_order_back_and_a_reader_does_not() {
    let fixture = ready().await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    crate::admin::bring_up_to_date(&handle)
        .await
        .expect("a start");
    let asker = fixture.joins_as("asker@example.com", Role::Operator).await;
    let colleague = fixture
        .joins_as("colleague@example.com", Role::Operator)
        .await;
    fixture.joins(Role::Manager).await;
    let reader = fixture.joins(Role::Staff).await;
    let supplier = json!({ "name": "Ege Kimya", "kind": "supplier" });
    let supplier = call(&fixture, &asker, "partners.create", supplier).await;
    let product = json!({ "sku": "ACID", "name": "Acid", "unit": "KG" });
    call(&fixture, &asker, "products.create", product).await;

    for (action, state) in [
        ("purchase.withdraw", "draft"),
        ("purchase.cancel", "cancelled"),
    ] {
        let order = json!({ "partner": supplier["id"] });
        let order = call(&fixture, &asker, "purchase.create_order", order).await;
        let line = json!({ "id": order["id"], "product": "ACID", "qty": "2", "unit": "KG",
            "unitPrice": "25", "vatCode": "KDV20A" });
        call(&fixture, &asker, "purchase.add_line", line).await;
        let order = call(
            &fixture,
            &asker,
            "purchase.order",
            json!({ "id": order["id"] }),
        )
        .await;
        let (status, sent) = press(&fixture, &asker, "purchase.submit", &order).await;
        assert_eq!(status, 200, "{sent}");
        let sent = call(
            &fixture,
            &asker,
            "purchase.order",
            json!({ "id": order["id"] }),
        )
        .await;
        assert_eq!(sent["state"], "waiting", "{sent}");

        assert!(offered(&fixture, &reader, &sent).await.is_empty());
        let (status, refused) = press(&fixture, &reader, action, &sent).await;
        assert_eq!(status, 403, "{refused}");
        assert_eq!(
            offered(&fixture, &colleague, &sent).await,
            ["purchase.withdraw", "purchase.cancel"]
        );
        let (status, done) = press(&fixture, &colleague, action, &sent).await;
        assert_eq!(status, 200, "{done}");
        let now = call(
            &fixture,
            &asker,
            "purchase.order",
            json!({ "id": order["id"] }),
        )
        .await;
        assert_eq!(now["state"], state, "{now}");

        let mine = call(&fixture, &asker, "approvals.mine", json!({})).await;
        assert_eq!(mine["rows"][0]["takenBackBy"], "colleague@example.com");
        let request = json!({ "id": mine["rows"][0]["id"] });
        let card = call(&fixture, &asker, "approvals.request", request).await;
        assert_eq!(card["state"], mine["rows"][0]["state"], "{card}");
        assert_eq!(card["canWithdraw"], false, "{card}");
    }
}
