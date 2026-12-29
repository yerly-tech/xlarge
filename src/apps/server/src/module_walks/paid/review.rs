use super::recovery::waiting_order;
use super::*;
use xlarge_platform::db;

fn claims(body: &str) -> bool {
    body.contains("CREATE type::record('invoice_down_payment'")
}
fn numbers(body: &str) -> bool {
    body.contains("$required_payment") && !claims(body)
}
fn confirms(body: &str) -> bool {
    body.contains("$prepayment")
}

async fn stands(s: &Fixture) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    (
        rows(s, "SELECT state, number, id FROM invoice ORDER BY id").await,
        rows(s, "SELECT state FROM sales_order").await,
        rows(s, "SELECT state, unrecorded, refunded_kurus FROM payment_transaction").await,
    )
}

/// The session screen was read before a sale of its till was completed.
#[tokio::test]
async fn review_a_session_closes_from_the_screen_it_was_read_on() {
    let (s, o) = selling().await;
    let (a, first) = a_sale(&s, &o).await;
    done(&s, &o, "pos.complete", json!({"id":a["id"],"version":a["version"],"cash":"120"})).await;
    let (status, z) = call(&s, &o, "pos.close_session",
        json!({"id":first["id"],"version":first["version"],"countedCash":"120"})).await;
    assert_eq!(status, 200, "{z}");
}

/// The draft is claimed, the run stops, a person throws the draft away.
#[tokio::test]
async fn review_a_claimed_draft_a_person_deletes_is_made_again() {
    let (s, o, c) = waiting_order().await;
    assert!(db::stopped_after(claims, engine::paytr_ask(&c)).await.is_none());
    let draft = rows(&s, "SELECT record::id(id) AS id, version FROM invoice").await[0].clone();
    done(&s, &o, "invoice.delete_draft", draft).await;
    for _ in 0..2 {
        engine::paytr_ask(&c).await.unwrap();
    }
    let now = stands(&s).await;
    assert_eq!(now.1, [json!({"state":"confirmed"})], "{now:?}");
}

/// An older build's draft, without its claim, and two runs together.
#[tokio::test]
async fn review_an_unclaimed_draft_is_taken_once() {
    let (s, _, c) = waiting_order().await;
    assert!(db::stopped_after(claims, engine::paytr_ask(&c)).await.is_none());
    rows(&s, "DELETE invoice_down_payment RETURN NONE").await;
    let d = machine(&s).await;
    let (a, b) = tokio::join!(engine::paytr_ask(&c), engine::paytr_ask(&d));
    a.unwrap();
    b.unwrap();
    engine::paytr_ask(&c).await.unwrap();
    let now = stands(&s).await;
    assert_eq!(now.0.len(), 1, "{now:?}");
    assert_eq!(now.0[0]["state"], "issued", "{now:?}");
    assert_eq!(now.1, [json!({"state":"confirmed"})], "{now:?}");
    assert!(engine::look_at(&c).await.unwrap().is_empty());
}

/// Each write of the prepayment loses its reply once.
#[tokio::test]
async fn review_a_prepayment_whose_replies_are_lost_is_finished_once() {
    for here in [claims as fn(&str) -> bool, numbers, confirms] {
        let (s, _, c) = waiting_order().await;
        db::reply_lost(here, engine::paytr_ask(&c)).await.unwrap();
        engine::paytr_ask(&c).await.unwrap();
        let now = stands(&s).await;
        assert_eq!(now.0.len(), 1, "{now:?}");
        assert_eq!(now.0[0]["state"], "issued", "{now:?}");
        assert_eq!(now.1, [json!({"state":"confirmed"})], "{now:?}");
        assert!(now.2[0]["unrecorded"].is_null(), "{now:?}");
        assert!(engine::look_at(&c).await.unwrap().is_empty());
    }
}

/// Read-only after the draft, and after the number, then open again.
#[tokio::test]
async fn review_a_prepayment_stopped_at_each_step_and_read_only_is_finished_once() {
    for (here, module) in [
        (claims as fn(&str) -> bool, "invoice"),
        (claims, "sales"),
        (numbers, "sales"),
        (numbers, "invoice"),
    ] {
        let (s, _, c) = waiting_order().await;
        assert!(db::stopped_after(here, engine::paytr_ask(&c)).await.is_none());
        read_only(&s, module, true).await;
        engine::paytr_ask(&machine(&s).await).await.unwrap();
        read_only(&s, module, false).await;
        engine::paytr_ask(&machine(&s).await).await.unwrap();
        let now = stands(&s).await;
        assert_eq!(now.0.len(), 1, "{module} {now:?}");
        assert_eq!(now.0[0]["state"], "issued", "{module} {now:?}");
        assert_eq!(now.1, [json!({"state":"confirmed"})], "{module} {now:?}");
    }
}

/// A paid link's sale stops after its number; the session closes, the next
/// opens, and two people finish it at once.
#[tokio::test]
async fn review_a_stopped_link_sale_is_finished_once_by_two_people() {
    let (s, o) = selling().await;
    let manager = s.joins(Role::Manager).await;
    let (sale, first) = a_sale(&s, &o).await;
    let c = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    use xlarge_module_pos::pay;
    let begun = db::stopped_after(
        |body| body.contains("state = 'completing', cash"),
        pay::open(&c, sale["id"].as_str().unwrap()),
    )
    .await;
    // A demo's link is only opened here; settling asks for the money.
    if begun.is_some() {
        let now = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
        let ask = serde_json::from_value(json!({"id":now["id"],"version":now["version"]})).unwrap();
        assert!(db::stopped_after(
            |body| body.contains("state = 'completing', cash"),
            pay::settle(&c, ask),
        ).await.is_none());
    }
    closed(&s, &o, &first).await;
    let second = opened(&s, &o, &sale["till"]).await;
    let now = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
    assert_eq!(now["state"], "completing", "{now}");
    let ask = json!({"id":now["id"],"version":now["version"]});
    let (a, b) = tokio::join!(
        call(&s, &o, "pos.settle_pay", ask.clone()),
        call(&s, &manager, "pos.settle_pay", ask.clone())
    );
    assert!(a.0 == 200 || b.0 == 200, "{a:?} {b:?}");
    assert_eq!(rows(&s, "SELECT state FROM pos_sale").await, [json!({"state":"completed"})]);
    assert_eq!(counted(&s, "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'").await, 1);
    let z = report(&closed(&s, &o, &second).await);
    assert_eq!(z["receipts"], 1, "{z}");
}
