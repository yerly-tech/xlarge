//! What stock is worth, in the books (spec 079), through the product's own
//! doors and every module at once: goods received on two purchase orders at
//! two prices and some of them delivered to a customer; once the outbox has
//! been drained and the night's posting has run, stock's value on the balance
//! sheet (153) is the valuation's total on the same day, and the income
//! statement carries the cost of what was sold (621).
#![cfg(test)]

use crate::walk_helpers::{Fixture, ready};

async fn call(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> serde_json::Value {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// An amount as written, without the zeros after its point: `1680.00` and
/// `1680` are one amount.
fn amount(value: &serde_json::Value) -> String {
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

/// The amount on a statement's row for an account.
fn row_of(statement: &serde_json::Value, code: &str) -> Option<String> {
    statement["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["code"] == code)
        .map(|row| amount(&row["amount"]))
}

#[tokio::test]
async fn stock_on_the_balance_sheet_is_the_valuation_and_its_cost_reaches_the_income_statement() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    // An order is approved as it is sent: approval has its own tests.
    fixture
        .db
        .tenant(&fixture.tenant)
        .await
        .expect("a handle")
        .conn()
        .query("DELETE approval_policy WHERE subject = 'purchase.order'")
        .await
        .and_then(|response| response.check())
        .expect("the tier put away");

    call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "PAPER", "name": "Filter paper", "unit": "KG" }),
    )
    .await;
    let supplier = call(
        &fixture,
        &owner,
        "partners.create",
        serde_json::json!({ "name": "Reagent Co", "kind": "supplier" }),
    )
    .await["id"]
        .clone();
    let customer = call(
        &fixture,
        &owner,
        "partners.create",
        serde_json::json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await["id"]
        .clone();

    // Ten kilograms at 100 and ten at 140: 120 a kilogram on average.
    for price in ["100", "140"] {
        let order = call(
            &fixture,
            &owner,
            "purchase.create_order",
            serde_json::json!({ "partner": supplier }),
        )
        .await;
        let line = call(
            &fixture,
            &owner,
            "purchase.add_line",
            serde_json::json!({ "id": order["id"], "product": "PAPER", "qty": "10",
                                "unitPrice": price, "vatCode": "KDV20A" }),
        )
        .await;
        let now = call(
            &fixture,
            &owner,
            "purchase.order",
            serde_json::json!({ "id": order["id"] }),
        )
        .await;
        call(
            &fixture,
            &owner,
            "purchase.submit",
            serde_json::json!({ "id": order["id"], "version": now["version"] }),
        )
        .await;
        call(
            &fixture,
            &owner,
            "purchase.receive",
            serde_json::json!({ "id": line["id"], "qty": "10", "place": "STOCK" }),
        )
        .await;
    }

    // Six delivered to the customer: 720 at the average.
    let order = call(
        &fixture,
        &owner,
        "sales.create_order",
        serde_json::json!({ "partner": customer }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "sales.add_order_line",
        serde_json::json!({ "id": order["row"]["id"].as_str().or(order["id"].as_str()),
                            "product": "PAPER", "qty": "6", "unitPrice": "300",
                            "vatCode": "KDV20" }),
    )
    .await;
    let id = order["row"]["id"]
        .as_str()
        .or(order["id"].as_str())
        .expect("the order's id")
        .to_string();
    let now = call(
        &fixture,
        &owner,
        "sales.order",
        serde_json::json!({ "id": id }),
    )
    .await;
    let version = now["row"]["version"].clone();
    let version = if version.is_null() {
        now["version"].clone()
    } else {
        version
    };
    call(
        &fixture,
        &owner,
        "sales.confirm_order",
        serde_json::json!({ "id": id, "version": version }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "stock.ship_order",
        serde_json::json!({ "order": id }),
    )
    .await;

    // What the goods told the books reaches the ledger.
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    let ran = call(&fixture, &owner, "accounting.post", serde_json::json!({})).await;
    assert!(
        ran["refused"].as_array().is_some_and(Vec::is_empty),
        "{ran}"
    );

    let sheet = call(
        &fixture,
        &owner,
        "accounting.balance_sheet",
        serde_json::json!({}),
    )
    .await;
    let worth = call(&fixture, &owner, "stock.value_total", serde_json::json!({})).await;
    assert_eq!(amount(&worth["value"]), "1680");
    assert_eq!(
        row_of(&sheet, "153"),
        Some(amount(&worth["value"])),
        "the balance sheet's stock is the valuation's total: {sheet}"
    );
    let statement = call(
        &fixture,
        &owner,
        "accounting.income_statement",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(
        row_of(&statement, "621"),
        Some("720".to_string()),
        "{statement}"
    );
}

/// History an upgrade must preserve. The supplier's bill adds one cent
/// across two units. Both deliveries have already reached the journal.
#[tokio::test]
async fn goods_day_existing_bill_and_two_deliveries_agree_with_stock() {
    use serde_json::json;
    let fixture = ready().await;
    fixture.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2026-09-30T09:00:00Z").expect("fixed clock"),
    );
    let token = fixture.owner().await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("workspace");
    handle
        .conn()
        .query("DELETE approval_policy WHERE subject IN ['purchase.order', 'stock.issuing']")
        .await
        .expect("approval query")
        .check()
        .expect("direct purchase approval");
    let act = async |action: &str, input| call(&fixture, &token, action, input).await;
    act(
        "products.create",
        json!({"sku":"PAPER","name":"Filter paper","unit":"KG"}),
    )
    .await;
    let supplier = act(
        "partners.create",
        json!({"name":"Mill","kind":"supplier","taxNumber":"2222222224"}),
    )
    .await;
    let order = act("purchase.create_order", json!({"partner":supplier["id"]})).await;
    let id = &order["id"];
    let line = act(
        "purchase.add_line",
        json!({"id":id,"product":"PAPER","qty":"2","unitPrice":"10","vatCode":"KDV20A"}),
    )
    .await;
    let now = act("purchase.order", json!({"id":id})).await;
    act("purchase.submit", json!({"id":id,"version":now["version"]})).await;
    act(
        "purchase.receive",
        json!({"id":line["id"],"qty":"2","place":"STOCK"}),
    )
    .await;
    act(
        "purchase.enter_invoice",
        json!({"id":id,"number":"ABC2026000000123","day":"2026-09-30","net":"20.01","vat":"4.00"}),
    )
    .await;
    for reference in ["D1", "D2"] {
        act(
            "stock.issue",
            json!({"sku":"PAPER","from":"STOCK","to":"CUSTOMER","qty":"1","reference":reference}),
        )
        .await;
    }
    act("events.drain", json!({})).await;
    let ran = act("accounting.post", json!({})).await;
    assert!(
        ran["refused"].as_array().is_some_and(Vec::is_empty),
        "{ran}"
    );
    let mut response = handle.conn().query("SELECT VALUE <string>value FROM stock_move_cost WHERE company = company:the AND product.sku = 'PAPER' AND reason = 'issue'").await.expect("delivery query");
    let costs: Vec<String> = response.take(0).expect("delivery rows");
    assert_eq!(costs.len(), 2);
    let out: rust_decimal::Decimal = costs
        .iter()
        .map(|c| -c.parse::<rust_decimal::Decimal>().expect("cost"))
        .sum();
    let worth = act("stock.value_total", json!({})).await;
    let sheet = act("accounting.balance_sheet", json!({})).await;
    let accounts: Vec<Vec<String>> = handle
        .conn()
        .query(
            "SELECT VALUE lines.account.code FROM journal_entry
         WHERE company = company:the AND ledger = 'VUK' AND day = '2026-09-30'",
        )
        .await
        .expect("journal query")
        .take(0)
        .expect("journal rows");
    let posted = accounts
        .iter()
        .flatten()
        .filter(|code| *code == "153")
        .count();
    assert_eq!(posted, 4);
    assert_goods_agree(
        &worth,
        &sheet,
        rust_decimal::Decimal::new(2001, 2),
        out,
        posted,
    );
}

fn assert_goods_agree(
    worth: &serde_json::Value,
    sheet: &serde_json::Value,
    paid: rust_decimal::Decimal,
    out: rust_decimal::Decimal,
    posted: usize,
) {
    let stock = amount(&worth["value"])
        .parse::<rust_decimal::Decimal>()
        .expect("stock amount");
    assert_eq!(paid, stock + out);
    let ledger = row_of(sheet, "153")
        .unwrap_or_else(|| "0".into())
        .parse::<rust_decimal::Decimal>()
        .expect("ledger amount");
    // The journal rounds each line independently in the fixture's currency.
    let difference = (ledger - stock).abs();
    let allowance = rust_decimal::Decimal::new(posted.try_into().expect("line count"), 2);
    eprintln!("153 differs by {difference} across {posted} lines (limit {allowance})");
    assert!(
        difference <= allowance,
        "ledger {ledger}, stock {stock}, paid {paid}, written cost {out}"
    );
}

/// Exercise the real stock and accounting actions. All costs before the
/// late receipt must survive it, even with goods still on their way.
#[tokio::test]
async fn goods_day_receipt_after_production_repair_and_dispatch() {
    use serde_json::json;
    let server = ready().await;
    server.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2026-09-28T09:00:00Z").expect("fixed clock"),
    );
    for module in [
        "repair",
        "subcontracting",
        "manufacturing",
        "stock",
        "accounting",
        "purchase",
        "sales",
    ] {
        xlarge_platform::entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("module grant");
    }
    let owner = server.owner().await;
    let handle = server.db.tenant(&server.tenant).await.expect("workspace");
    handle
        .conn()
        .query("DELETE approval_policy WHERE subject = 'purchase.order'")
        .await
        .expect("approval query")
        .check()
        .expect("direct purchase approval");
    let act = async |action: &str, input| call(&server, &owner, action, input).await;
    let at = |row: &serde_json::Value| json!({"id":row["id"],"version":row["version"]});
    for sku in ["PART", "KIT", "PUMP"] {
        let p = act(
            "products.create",
            json!({"sku":sku,"name":sku,"unit":"PCS"}),
        )
        .await;
        if sku == "PART" {
            act("sales.set_price",json!({"id":format!("product:{}",p["id"].as_str().expect("part id")),"price":"40","vat":"KDV20"})).await;
        }
    }
    let supplier = act(
        "partners.create",
        json!({"name":"Mill","kind":"supplier","taxNumber":"2222222224"}),
    )
    .await;
    let customer = act("partners.create", json!({"name":"Lab","kind":"customer"})).await;
    let order = async |qty: &str, price: &str| {
        let order = act("purchase.create_order", json!({"partner":supplier["id"]})).await;
        let id = &order["id"];
        let line = act(
            "purchase.add_line",
            json!({"id":id,"product":"PART","qty":qty,"unitPrice":price,"vatCode":"KDV20A"}),
        )
        .await;
        let current = act("purchase.order", json!({"id":id})).await;
        act("purchase.submit", at(&current)).await;
        line["id"].clone()
    };
    let first = order("20", "10").await;
    let late = order("2", "20").await;
    act(
        "purchase.receive",
        json!({"id":first,"qty":"20","place":"STOCK"}),
    )
    .await;
    server.db.advance_days(1);
    let receipts: Vec<String> = handle.conn().query(
        "SELECT VALUE record::id(id) FROM stock_move WHERE company = company:the AND reason = 'receipt' AND qty > 0dec"
    ).await.expect("receipt query").take(0).expect("receipt rows");
    let freight = act(
        "stock.add_landed_cost",
        json!({"code":"F1","kind":"freight","method":"equal","amount":2000,"moves":receipts}),
    )
    .await;
    act("stock.post_landed_cost", at(&freight)).await;
    let bill = act(
        "manufacturing.add_bill",
        json!({"product":"KIT","name":"Kit","yields":"1"}),
    )
    .await;
    let bill = act(
        "manufacturing.add_part",
        json!({"id":bill["id"],"version":bill["version"],"product":"PART","qty":"2"}),
    )
    .await;
    let mut build = act("manufacturing.make", json!({"id":bill["id"],"qty":"1"})).await;
    for action in [
        "manufacturing.confirm",
        "manufacturing.start",
        "manufacturing.complete",
    ] {
        build = act(action, at(&build)).await;
    }
    assert_eq!(amount(&build["materials"]), "22");
    act("manufacturing.unbuild", at(&build)).await;
    let mut repair = act(
        "repair.open",
        json!({"product":"PUMP","partner":customer["id"],"description":"Leaks"}),
    )
    .await;
    for action in ["repair.confirm", "repair.start"] {
        repair = act(action, at(&repair)).await;
    }
    let mut part = at(&repair);
    part["product"] = json!("PART");
    part["qty"] = json!("1");
    let with = act("repair.add_part", part).await;
    assert_eq!(amount(&with["expectedCost"]), "11");
    act("repair.repair", at(&with)).await;
    let painter = act(
        "subcontracting.register",
        json!({"partner":supplier["id"],"specialty":"Painting"}),
    )
    .await;
    let sub = act(
        "subcontracting.create",
        json!({"subcontractor":painter["id"],"bill":bill["id"],"qty":"1","fee":"5"}),
    )
    .await;
    let sent = act("subcontracting.send", at(&sub)).await;
    let received = act("subcontracting.receive", at(&sent)).await;
    assert_eq!(amount(&received["worth"]), "27");
    act(
        "stock.add_location",
        json!({"code":"LAB","name":"Second store","kind":"internal"}),
    )
    .await;
    let transfer = act("stock.new_transfer", json!({"from":"STOCK","to":"LAB"})).await;
    act(
        "stock.transfer_line",
        json!({"id":transfer["id"],"sku":"PART","qty":"2"}),
    )
    .await;
    act("stock.send_transfer", json!({"id":transfer["id"]})).await;
    let written = async || -> Vec<String> {
        handle
            .conn()
            .query(
                "SELECT VALUE <string>value FROM stock_move_cost
            WHERE company = company:the AND reason != 'receipt' ORDER BY at,id",
            )
            .await
            .expect("cost query")
            .take(0)
            .expect("written costs")
    };
    let before = written().await;
    server.db.advance_days(1);
    act(
        "purchase.receive",
        json!({"id":late,"qty":"2","place":"STOCK","movedOn":"2026-09-28"}),
    )
    .await;
    assert_eq!(written().await, before);
    act("stock.receive_transfer", json!({"id":transfer["id"]})).await;
    act("events.drain", json!({})).await;
    let run = act("accounting.post", json!({})).await;
    assert!(
        run["refused"].as_array().is_some_and(Vec::is_empty),
        "{run}"
    );
    for (day, paid, out) in [
        ("2026-09-28", 240, 0),
        ("2026-09-29", 265, 11),
        ("2026-09-30", 265, 11),
    ] {
        let worth = act("stock.value_total", json!({"period":{"to":day}})).await;
        let sheet = act("accounting.balance_sheet", json!({"at":day})).await;
        let accounts: Vec<Vec<String>> = handle
            .conn()
            .query(
                "SELECT VALUE lines.account.code FROM journal_entry
             WHERE company = company:the AND ledger = 'VUK' AND day <= $day",
            )
            .bind(("day", day))
            .await
            .expect("journal query")
            .take(0)
            .expect("journal rows");
        let lines = accounts
            .iter()
            .flatten()
            .filter(|code| *code == "153")
            .count();
        assert_goods_agree(&worth, &sheet, paid.into(), out.into(), lines);
    }
}
