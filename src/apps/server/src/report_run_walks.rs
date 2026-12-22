//! `report.run` through the product's own door (spec 148, part D): every
//! declared source answers the rows the test computes, an undeclared part is
//! refused by name, a person's row permissions apply, the query holds no input
//! text, and the model is told only done, `@r` and a count.
#![cfg(test)]

use std::sync::{Arc, Mutex};

use xlarge_platform::agents::provider::{Asked, Line, Reply, Scripted};
use xlarge_platform::agents::turn::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::identity::{self, Role};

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

async fn refused(fixture: &Fixture, token: &str, context: serde_json::Value) -> (u16, String) {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": "report.run", "context": context }),
            Some(token),
        )
        .await;
    assert_ne!(status, 200, "report.run: {answer}");
    (
        status,
        answer["code"].as_str().unwrap_or_default().to_string(),
    )
}

/// Every core source's table, and how many rows the seed below makes. A
/// vertical's own source is walked where the vertical is (spec 207 step
/// 2.4).
const SOURCES: [(&str, &str); 9] = [
    ("partners", "partner"),
    ("invoice", "invoice"),
    ("payments", "invoice_payment"),
    ("products", "product"),
    ("stock", "stock_on_hand"),
    ("sales", "sales_order"),
    ("purchase", "purchase_order"),
    ("appointment", "appointment"),
    ("employees", "employees"),
];

async fn seeded() -> Fixture {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let mut partners = Vec::new();
    for name in ["Acme One", "Acme Two"] {
        let partner = call(
            &fixture,
            &owner,
            "partners.create",
            serde_json::json!({ "name": name, "kind": "customer", "city": "Istanbul" }),
        )
        .await;
        partners.push(partner["id"].as_str().expect("an id").to_string());
    }
    for sku in ["REPORT-1", "REPORT-2"] {
        call(
            &fixture,
            &owner,
            "products.create",
            serde_json::json!({ "sku": sku, "name": format!("Product {sku}"), "unit": "KG" }),
        )
        .await;
    }
    let first = &partners[0];
    let second = &partners[1];
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE invoice:a SET number = 'INV2026000000001', profile = 'efatura',
                 state = 'draft', kind = 'sale', partner = type::record('partner', $first),
                 currency = 'TRY', places = 2, base_currency = 'TRY',
                 issued_on = '2026-09-10', written_on = '2026-09-10',
                 due_on = '2026-10-10', payment_days = 30,
                 customer_name = 'Acme One', customer_country = 'TR', created_by = $owner;
             CREATE invoice:b SET number = 'INV2026000000002', profile = 'efatura',
                 state = 'draft', kind = 'sale', partner = type::record('partner', $second),
                 currency = 'TRY', places = 2, base_currency = 'TRY',
                 issued_on = '2026-09-11', written_on = '2026-09-11',
                 due_on = '2026-10-11', payment_days = 30,
                 customer_name = 'Acme Two', customer_country = 'TR', created_by = $owner;
             CREATE invoice_line:a SET invoice = invoice:a, position = 1,
                 description = 'Service', qty = 1dec, unit_price = 1000dec,
                 discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
             CREATE invoice_line:b SET invoice = invoice:b, position = 1,
                 description = 'Service', qty = 1dec, unit_price = 1000dec,
                 discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;
             UPDATE invoice:a SET state = 'issued', version += 1;
             UPDATE invoice:b SET state = 'issued', version += 1;
             CREATE invoice_payment:a SET invoice = invoice:a, paid_on = '2026-09-15',
                 amount = 0.10dec, method = 'transfer', created_by = $owner;
             CREATE invoice_payment:b SET invoice = invoice:b, paid_on = '2026-09-16',
                 amount = 200.00dec, method = 'cash', created_by = $owner;
             CREATE stock_location:a SET code = 'WH-A', name = 'Warehouse A',
                 kind = 'internal', issues_to_work = true;
             CREATE stock_location:b SET code = 'WH-B', name = 'Warehouse B',
                 kind = 'internal', issues_to_work = true;
             CREATE stock_move:a SET product = (SELECT VALUE id FROM product WHERE sku = 'REPORT-1')[0],
                 location = stock_location:a, qty = 2.00dec, reason = 'receipt',
                 by = $owner;
             CREATE stock_move:b SET product = (SELECT VALUE id FROM product WHERE sku = 'REPORT-1')[0],
                 location = stock_location:b, qty = 3.00dec, reason = 'receipt',
                 by = $owner;
             CREATE sales_order:a SET code = 'SO-A', partner = type::record('partner', $first),
                 currency = 'TRY', state = 'draft', created_by = $owner;
             CREATE sales_order:b SET code = 'SO-B', partner = type::record('partner', $second),
                 currency = 'TRY', state = 'draft', created_by = $owner;
             CREATE purchase_order:a SET code = 'PO-A', partner = type::record('partner', $first),
                 currency = 'TRY', state = 'draft', created_by = $owner;
             CREATE purchase_order:b SET code = 'PO-B', partner = type::record('partner', $second),
                 currency = 'TRY', state = 'draft', created_by = $owner;
             CREATE appointment_type:a SET name = 'Consultation', minutes = 30,
                 capacity = 1, opens = '09:00', closes = '17:00';
             CREATE appointment:a SET kind = appointment_type:a, partner = $first,
                 starts_at = time::now(), ends_at = time::now() + 30m,
                 day = '2026-10-25', state = 'booked', holds = 'a', created_by = $owner;
             CREATE appointment:b SET kind = appointment_type:a, partner = $second,
                 starts_at = time::now() + 1h, ends_at = time::now() + 90m,
                 day = '2026-10-25', state = 'booked', holds = 'b', created_by = $owner;
             CREATE employees:a SET name = 'Report One', phone = '+90 555 000 0001',
                 hired_at = '2026-01-01', created_by = $owner;
             CREATE employees:b SET name = 'Report Two', phone = '+90 555 000 0002',
                 hired_at = '2026-01-02', created_by = $owner;",
        )
        .bind(("first", first.clone()))
        .bind(("second", second.clone()))
        .await
        .expect("the seed")
        .check()
        .expect("the seed holds");
    fixture
}

async fn counted(fixture: &Fixture, table: &str) -> usize {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut found = handle
        .conn()
        .query(format!("SELECT count() AS count FROM {table} GROUP ALL;"))
        .await
        .expect("a count");
    let rows: Vec<serde_json::Value> = found.take(0).expect("rows");
    rows.first()
        .and_then(|row| row["count"].as_u64())
        .unwrap_or(0) as usize
}

#[tokio::test]
async fn a_report_for_each_core_source_answers_the_rows_the_test_computes() {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    for (source, table) in SOURCES {
        let expected = counted(&fixture, table).await;
        assert!(expected >= 2, "{table} was not seeded");
        let answer = call(
            &fixture,
            &owner,
            "report.run",
            serde_json::json!({ "source": source, "view": "table", "limit": 200 }),
        )
        .await;
        assert_eq!(answer["surface"], "report", "{source}: {answer}");
        assert_eq!(
            answer["rows"].as_array().map(Vec::len),
            Some(expected),
            "{source} answered {} rows, the table holds {expected}: {answer}",
            answer["rows"]
        );
        assert_eq!(answer["count"], expected, "{source}");
        assert!(
            !answer["columns"].as_array().expect("columns").is_empty(),
            "{source} drew no column"
        );
    }
}

#[tokio::test]
async fn every_undeclared_part_is_refused_by_name_and_a_personal_field_by_right() {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    for (input, code) in [
        (
            serde_json::json!({ "source": "nobody" }),
            "report.unknown_source",
        ),
        (
            serde_json::json!({ "source": "partners", "columns": ["colour"] }),
            "report.unknown_field",
        ),
        (
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": "like", "value": "Acme" }],
                "columns": ["name"],
            }),
            "report.unknown_operator",
        ),
        (
            serde_json::json!({
                "source": "partners",
                "measures": [{ "fn": "median", "field": "name" }],
            }),
            "report.unknown_function",
        ),
        (
            serde_json::json!({
                "source": "partners",
                "measures": [{ "fn": "sum", "field": "name" }],
            }),
            "report.measure_needs_number",
        ),
    ] {
        let (_, got) = refused(&fixture, &owner, input.clone()).await;
        assert_eq!(got, code, "{input}");
    }

    let staff = fixture
        .joins_as("report-staff@example.com", Role::Staff)
        .await;
    let (_, code) = refused(
        &fixture,
        &staff,
        serde_json::json!({ "source": "partners", "columns": ["tax_number"] }),
    )
    .await;
    assert_eq!(code, "report.personal_not_readable");
}

#[tokio::test]
async fn a_person_without_the_module_gets_fewer_rows() {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    let all = call(
        &fixture,
        &owner,
        "report.run",
        serde_json::json!({ "source": "partners", "columns": ["name"], "limit": 200 }),
    )
    .await;
    assert!(
        all["rows"].as_array().map(Vec::len).unwrap_or(0) >= 2,
        "{all}"
    );

    let narrowed = fixture
        .joins_as("report-narrowed@example.com", Role::Staff)
        .await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    identity::set_modules(
        &handle,
        "report-narrowed@example.com",
        Some(vec!["products".into()]),
    )
    .await
    .expect("narrowed");

    let fewer = call(
        &fixture,
        &narrowed,
        "report.run",
        serde_json::json!({ "source": "partners", "columns": ["name"], "limit": 200 }),
    )
    .await;
    assert_eq!(fewer["rows"], serde_json::json!([]), "{fewer}");
    assert_eq!(fewer["count"], 0);
}

#[tokio::test]
async fn the_query_body_holds_no_text_from_the_input() {
    let catalog = crate::modules::reportable().expect("the sources");
    let today = xlarge_platform::clock::LocalDay {
        date: chrono::NaiveDate::from_ymd_opt(2026, 10, 24).expect("a day"),
        timezone: "Europe/Istanbul".into(),
    };
    let asked = "DROP TABLE partner; USE DB other";
    let plan = catalog
        .plan(
            Role::Owner,
            &|_| true,
            &today,
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": "eq", "value": asked }],
                "columns": ["name"],
            }),
        )
        .expect("a plan");
    let query = plan.statement();
    assert!(!query.body.contains(asked), "{}", query.body);
    assert!(!query.body.contains("DROP"), "{}", query.body);
    assert!(!query.body.contains("other"), "{}", query.body);
    assert!(
        query
            .binds
            .iter()
            .any(|(_, value)| value == &serde_json::json!(asked)),
        "the value did not travel as a bound parameter: {:?}",
        query.binds
    );
}

#[tokio::test]
async fn the_model_is_told_only_done_its_result_set_and_a_count() {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "agents.set_model",
        serde_json::json!({ "place": "local", "endpoint": "in-the-building", "model": "scripted" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "agents.lend",
        serde_json::json!({ "rights": "agents.reading" }),
    )
    .await;

    let told: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
    let seen = told.clone();
    let first: Line = Box::new(|_| {
        Reply::calling(
            "report.run",
            serde_json::json!({
                "source": "partners",
                "columns": ["name", "city"],
                "view": "table",
            }),
        )
    });
    let second: Line = Box::new(move |asked: &Asked| {
        *seen.lock().expect("the told slot") = asked.last_told().cloned();
        Reply::saying("done")
    });
    let provider = Scripted::answering(vec![first, second]);

    let registry = crate::modules::registry().expect("a registry");
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .expect("the owner's session");
    let answered = turn::ask(
        &registry,
        &ctx,
        &provider,
        "list the partners",
        "agents.reading",
    )
    .await
    .expect("an answer");

    let Outcome::Done { answer } = &answered.steps[0].outcome else {
        panic!("the report was not done: {:?}", answered.steps[0]);
    };
    assert_eq!(answer["surface"], "report");
    // The partners this workspace already had, plus the partner that is the
    // company (spec 189).
    assert_eq!(answer["rows"].as_array().map(Vec::len), Some(3));
    let told = told
        .lock()
        .expect("the told slot")
        .clone()
        .expect("the model was told something");
    assert_eq!(told["done"], "@r1", "{told}");
    assert_eq!(told["records"], 3, "{told}");
    let text = told.to_string();
    assert!(!text.contains("Acme"), "a value reached the model: {text}");
    assert!(
        !text.contains("Istanbul"),
        "a value reached the model: {text}"
    );
    assert_eq!(
        told.as_object()
            .map(|map| map.keys().cloned().collect::<Vec<_>>()),
        Some(vec!["done".into(), "records".into()]),
        "{told}"
    );
}

/// A payment reports what it still holds: its amount less what was given back,
/// in the rows and in the sum. A void contributes zero (invoice schema 37).
#[tokio::test]
async fn a_payment_reports_what_it_still_holds_after_a_refund() {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE invoice_refund SET payment = invoice_payment:b, invoice = invoice:b,
                 amount = 50.00dec, refunded_on = '2026-09-20',
                 base_settled = 5000, base_cash = 5000, created_by = $owner;",
        )
        .await
        .expect("the refund")
        .check()
        .expect("the refund holds");
    // The old full-refund path voided the receipt without a refund row.
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE invoice_payment:old SET invoice = invoice:a, paid_on = '2026-09-15',
                 amount = 13dec, method = 'card', created_by = $owner;
             UPDATE invoice_payment:old SET voided_at = time::now(), voided_by = $owner,
                 void_reason = 'Full refund', version += 1;",
        )
        .await
        .expect("a legacy full refund")
        .check()
        .expect("payment voided");
    let of = |answer: &serde_json::Value, field: &str| {
        let row = &answer["rows"][0];
        let value = &row[field];
        value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string())
            .parse::<rust_decimal::Decimal>()
            .unwrap_or_else(|_| panic!("{field}: {answer}"))
    };
    let rows = call(
        &fixture,
        &owner,
        "report.run",
        serde_json::json!({
            "source": "payments",
            "columns": ["amount"],
            "filters": [{ "field": "amount", "op": "eq", "value": 150 }],
        }),
    )
    .await;
    assert_eq!(rows["count"], 1, "{rows}");
    assert_eq!(of(&rows, "amount"), rust_decimal::Decimal::from(150));
    let sums = call(
        &fixture,
        &owner,
        "report.run",
        serde_json::json!({
            "source": "payments",
            "group_by": "method",
            "measures": [{ "fn": "sum", "field": "amount" }],
            "filters": [{ "field": "method", "op": "eq", "value": "cash" }],
        }),
    )
    .await;
    assert_eq!(sums["count"], 1, "{sums}");
    assert_eq!(of(&sums, "sum_amount"), rust_decimal::Decimal::from(150));
    let all = call(
        &fixture,
        &owner,
        "report.run",
        serde_json::json!({
            "source":"payments","group_by":"method",
            "measures":[{"fn":"sum","field":"amount"}]
        }),
    )
    .await;
    let old = all["rows"]
        .as_array()
        .expect("one row per payment method")
        .iter()
        .find(|r| r["method"] == "card")
        .expect("voided card payment");
    assert_eq!(
        of(&serde_json::json!({"rows":[old]}), "sum_amount"),
        rust_decimal::Decimal::ZERO
    );
}

async fn check_payment_filter(op: &str, value: serde_json::Value) {
    let fixture = seeded().await;
    let owner = fixture.owner().await;
    let answer = call(
        &fixture,
        &owner,
        "report.run",
        serde_json::json!({
            "source": "payments",
            "columns": ["method"],
            "filters": [{ "field": "amount", "op": op, "value": value }],
        }),
    )
    .await;
    assert_eq!(answer["count"], 1, "{answer}");
    assert_eq!(answer["rows"][0]["method"], "transfer", "{answer}");
}

#[tokio::test]
async fn money_equality_compares_a_fractional_input_as_decimal() {
    check_payment_filter("eq", serde_json::json!(0.1)).await;
}

#[tokio::test]
async fn money_membership_binds_each_decimal() {
    check_payment_filter("in", serde_json::json!([0.1, "0.20"])).await;
}

#[tokio::test]
async fn money_range_includes_both_decimal_endpoints() {
    check_payment_filter("between", serde_json::json!(["0.10", 0.1])).await;
}
