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
        rows(
            s,
            "SELECT state, unrecorded, refunded_kurus FROM payment_transaction",
        )
        .await,
    )
}

/// The session screen was read before a sale of its till was completed.
#[tokio::test]
async fn a_session_closes_from_the_screen_it_was_read_on() {
    let (s, o) = selling().await;
    let (a, first) = a_sale(&s, &o).await;
    done(
        &s,
        &o,
        "pos.complete",
        json!({"id":a["id"],"version":a["version"],"cash":"120"}),
    )
    .await;
    let (status, z) = call(
        &s,
        &o,
        "pos.close_session",
        json!({"id":first["id"],"version":first["version"],"countedCash":"120"}),
    )
    .await;
    assert_eq!(status, 200, "{z}");
}

async fn claimed_draft() -> (Fixture, String, Ctx) {
    let (s, o, c) = waiting_order().await;
    assert!(
        db::stopped_after(claims, engine::paytr_ask(&c))
            .await
            .is_none()
    );
    (s, o, c)
}

/// The draft is claimed, the run stops, a person throws the draft away.
#[tokio::test]
async fn a_claimed_draft_a_person_deletes_is_made_again() {
    let (s, o, c) = claimed_draft().await;
    let draft = rows(&s, "SELECT record::id(id) AS id, version FROM invoice").await[0].clone();
    done(&s, &o, "invoice.delete_draft", draft).await;
    assert_eq!(counted(&s, "SELECT id FROM invoice_down_payment").await, 0);
    for _ in 0..2 {
        engine::paytr_ask(&c).await.unwrap();
    }
    let now = stands(&s).await;
    assert_eq!(now.1, [json!({"state":"confirmed"})], "{now:?}");
    assert_eq!(now.0.len(), 1);
    assert_eq!(now.0[0]["state"], "issued");
}

/// An older build's draft, without its claim, and two runs together.
#[tokio::test]
async fn an_unclaimed_draft_is_taken_once() {
    let (s, _, c) = claimed_draft().await;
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

/// The same draft, issued by a person, as they could before there were claims.
#[tokio::test]
async fn an_unclaimed_draft_is_issued_by_hand() {
    let (s, o, _) = claimed_draft().await;
    rows(&s, "DELETE invoice_down_payment RETURN NONE").await;
    let draft = rows(&s, "SELECT record::id(id) AS id, version FROM invoice").await[0].clone();
    done(&s, &o, "invoice.issue", draft).await;
    assert_eq!(stands(&s).await.0[0]["state"], "issued");
}

/// Each write of the prepayment loses its reply once.
#[tokio::test]
async fn a_prepayment_whose_replies_are_lost_is_finished_once() {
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
async fn a_prepayment_stopped_at_each_step_and_read_only_is_finished_once() {
    for (here, module) in [
        (claims as fn(&str) -> bool, "invoice"),
        (claims, "sales"),
        (numbers, "sales"),
        (numbers, "invoice"),
    ] {
        let (s, _, c) = waiting_order().await;
        assert!(
            db::stopped_after(here, engine::paytr_ask(&c))
                .await
                .is_none()
        );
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
async fn a_stopped_link_sale_is_finished_once_by_two_people() {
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
        assert!(
            db::stopped_after(
                |body| body.contains("state = 'completing', cash"),
                pay::settle(&c, ask),
            )
            .await
            .is_none()
        );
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
    assert_eq!(
        rows(&s, "SELECT state FROM pos_sale").await,
        [json!({"state":"completed"})]
    );
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'"
        )
        .await,
        1
    );
    let z = report(&closed(&s, &o, &second).await);
    assert_eq!(z["receipts"], 1, "{z}");
}

#[tokio::test]
async fn an_advance_with_a_changed_total_waits() {
    edited("gross").await;
}

#[tokio::test]
async fn an_advance_with_a_changed_currency_waits() {
    edited("currency").await;
}

#[tokio::test]
async fn an_advance_with_a_changed_customer_waits() {
    edited("partner").await;
}

async fn edited(field: &str) {
    let (s, o, c) = claimed_draft().await;
    let mut draft = rows(&s, "SELECT record::id(id) AS id, version FROM invoice").await[0].clone();
    if field == "gross" {
        rows(
            &s,
            "UPDATE invoice_line SET signed_gross = 48dec, unit_price = 40dec RETURN NONE",
        )
        .await;
    } else {
        draft[field] = if field == "currency" {
            json!("EUR")
        } else {
            done(
                &s,
                &o,
                "partners.create",
                json!({"name":"Another customer","kind":"customer","taxNumber":"1111111114"}),
            )
            .await["id"]
                .clone()
        };
        draft = done(&s, &o, "invoice.update", draft).await;
        // Its screen corrects it or throws it away, and adds no line to it.
        assert_eq!(draft["correctable"], true, "{draft}");
        assert_eq!(draft["editable"], false, "{draft}");
    }
    let mut ask = json!({"id":draft["id"], "version":draft["version"]});
    if field == "currency" {
        ask["rate"] = json!("40");
    }
    let (_, refusal) = call(&s, &o, "invoice.issue", ask).await;
    assert_eq!(
        refusal["code"], "invoice.down_payment_mismatch",
        "{refusal}"
    );
    engine::paytr_ask(&c).await.unwrap();
    let now = stands(&s).await;
    assert_eq!(now.0[0]["state"], "draft", "{field} {now:?}");
    assert_eq!(now.1[0]["state"], "draft");
    assert_eq!(
        now.2[0]["unrecorded"], "invoice.down_payment_mismatch",
        "{field} {now:?}"
    );
    if field == "currency" {
        let fix = json!({"id":draft["id"], "version":draft["version"], "currency":"TRY"});
        let corrected = done(&s, &o, "invoice.update", fix).await;
        let issue = json!({"id":draft["id"], "version":corrected["version"]});
        done(&s, &o, "invoice.issue", issue).await;
    }
}

#[tokio::test]
async fn stopping_a_payment_keeps_the_draft_in_another_company() {
    let (s, o, _) = claimed_draft().await;
    done(
        &s,
        &o,
        "identity.add_company",
        json!({"id":"north","name":"North"}),
    )
    .await;
    let north = crate::company_reads_walks::only_in(&s, "north").await;
    // The payment is its order's company's: nobody of another one closes it.
    let refused = engine::dealt_with(&north, "ORDER1").await.unwrap_err();
    assert_eq!(refused.code, "payment.nothing_to_deal_with");
    for table in ["invoice", "invoice_line", "invoice_down_payment"] {
        assert_eq!(counted(&s, &format!("SELECT id FROM {table}")).await, 1);
    }
}

#[tokio::test]
async fn a_refund_before_numbering_removes_the_unissued_advance() {
    let (s, _, c) = claimed_draft().await;
    // Use the local refund path. Hosted payments are refunded at the provider.
    rows(
        &s,
        "UPDATE payment_transaction SET provider = 'transfer', version += 1 RETURN NONE",
    )
    .await;
    engine::refund(&c, "ORDER1", 3600).await.unwrap();
    for table in ["invoice", "invoice_line", "invoice_down_payment"] {
        assert_eq!(counted(&s, &format!("SELECT id FROM {table}")).await, 0);
    }
}

#[tokio::test]
async fn a_paid_short_sale_finishes_once_after_restocking() {
    let (s, o) = selling().await;
    let manager = s.joins(Role::Manager).await;
    let (a, first) = a_sale(&s, &o).await;
    done(
        &s,
        &o,
        "pos.add_line",
        json!({"id":a["id"],"version":a["version"],"product":"PAPER","qty":"9"}),
    )
    .await;
    let link = done(&s, &o, "pos.open_pay_link", json!({"id":a["id"]})).await;
    let ask = json!({"id":a["id"],"version":link["version"]});
    let (_, why) = call(&s, &o, "pos.settle_pay", ask.clone()).await;
    assert_eq!(why["code"], "stock.would_go_negative", "{why}");
    assert_eq!(why["params"]["place"], "STOCK", "{why}");
    let waiting = done(&s, &o, "pos.sale", json!({"id":a["id"]})).await;
    assert_eq!(waiting["payOpen"], true, "{waiting}");
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'"
        )
        .await,
        0
    );
    done(
        &s,
        &o,
        "stock.receive",
        json!({"sku":"PAPER","from":"SUPPLIER","to":"STOCK","qty":"1","value":"40"}),
    )
    .await;
    let (left, right) = tokio::join!(
        call(&s, &manager, "pos.settle_pay", ask.clone()),
        call(&s, &o, "pos.settle_pay", ask)
    );
    assert!(left.0 == 200 || right.0 == 200, "{left:?} {right:?}");
    assert_eq!(counted(&s, "SELECT id FROM payment_transaction").await, 1);
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM _outbox WHERE name = 'pos.sale_completed'"
        )
        .await,
        1
    );
    assert_eq!(report(&closed(&s, &o, &first).await)["receipts"], 1);
}

async fn numbered(s: &Fixture, o: &str, sale: &Value) -> Value {
    let c = Ctx::open(&s.db, &s.files, "acme", o).await.unwrap();
    let ask = json!({"id":sale["id"],"version":sale["version"],"cash":"120"});
    assert!(
        db::stopped_after(
            |body| body.contains("state = 'completing', cash"),
            xlarge_module_pos::counter::complete(&c, serde_json::from_value(ask.clone()).unwrap())
        )
        .await
        .is_none()
    );
    ask
}

#[tokio::test]
async fn pressing_complete_again_uses_the_number_and_money_already_taken() {
    let (s, o) = selling().await;
    let (sale, first) = a_sale(&s, &o).await;
    let ask = numbered(&s, &o, &sale).await;
    let before = rows(&s, "SELECT code FROM pos_sale").await;
    let sold = done(&s, &o, "pos.complete", ask).await;
    assert_eq!(sold["code"], before[0]["code"]);
    assert_eq!(report(&closed(&s, &o, &first).await)["receipts"], 1);
}

#[tokio::test]
async fn opening_the_till_finishes_a_numbered_sale_or_records_the_closed_session() {
    for closed_first in [false, true] {
        let (s, o) = selling().await;
        let (sale, first) = a_sale(&s, &o).await;
        numbered(&s, &o, &sale).await;
        if closed_first {
            closed(&s, &o, &first).await;
            opened(&s, &o, &sale["till"]).await;
        } else {
            done(&s, &o, "pos.open_sale", json!({"till":sale["till"]})).await;
        }
        let sold = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
        assert_eq!(
            sold["state"],
            if closed_first { "failed" } else { "completed" }
        );
    }
}

#[tokio::test]
async fn taking_a_sale_back_moves_the_open_session_version() {
    let (s, o) = selling().await;
    let (sale, first) = a_sale(&s, &o).await;
    let sold = done(
        &s,
        &o,
        "pos.complete",
        json!({"id":sale["id"],"version":sale["version"],"cash":"120"}),
    )
    .await;
    let session = || done(&s, &o, "pos.session", json!({"id":first["id"]}));
    let before = session().await["version"].as_i64().unwrap();
    done(
        &s,
        &o,
        "pos.reverse",
        json!({"id":sale["id"],"version":sold["version"],"reason":"Returned"}),
    )
    .await;
    assert_eq!(session().await["version"], before + 1);
}

/// Rung up before a till had sessions: it belongs to none, and is taken back.
#[tokio::test]
async fn a_sale_of_no_session_is_taken_back() {
    let (s, o) = selling().await;
    let (sale, _) = a_sale(&s, &o).await;
    let sold = done(
        &s,
        &o,
        "pos.complete",
        json!({"id":sale["id"],"version":sale["version"],"cash":"120"}),
    )
    .await;
    let handle = s.db.tenant(&s.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE till_session ON pos_sale TYPE option<record<pos_session>>;
             UPDATE type::record('pos_sale', $id) SET till_session = NONE, version += 1;",
        )
        .bind(("id", sale["id"].as_str().expect("an id").to_string()))
        .await
        .expect("the database")
        .check()
        .expect("an older sale");
    let back = done(
        &s,
        &o,
        "pos.reverse",
        json!({"id":sale["id"],"version":sold["version"].as_i64().expect("a version") + 1,"reason":"Returned"}),
    )
    .await;
    assert_eq!(back["state"], "reversed");
}
