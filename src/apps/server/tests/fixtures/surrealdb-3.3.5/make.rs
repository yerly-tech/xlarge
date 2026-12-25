//! Writes `tests/fixtures/surrealdb-3.3.5/`: a takeout and the answers of a
//! few reads, both taken by this build (749e961, the last on SurrealDB 3.3.5)
//! of a workspace it provisioned and used through its own door.
//!
//! ```text
//! git worktree add ../main335 749e961
//! cp src/apps/server/tests/fixtures/surrealdb-3.3.5/make.rs \
//!    ../main335/src/apps/server/src/surrealdb_335_make.rs
//! echo '#[cfg(test)] mod surrealdb_335_make;' >> ../main335/src/apps/server/src/lib.rs
//! cd ../main335 && XLARGE_335_OUT=<folder> cargo test -p xlarge-server --lib \
//!     surrealdb_335_make -- --ignored --exact surrealdb_335_make::write_the_fixture
//! ```
#![cfg(test)]

use serde_json::{Value, json};

use crate::walk_helpers::{Fixture, ready};

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// Every `description` an answer carries, sorted: what a person sees of the
/// journal, however the list is laid out.
fn descriptions(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if key == "description"
                    && let Some(text) = value.as_str()
                {
                    found.push(text.to_string());
                }
                descriptions(value, found);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| descriptions(item, found)),
        _ => {}
    }
}

async fn seen_in(fixture: &Fixture, token: &str, company: &str) -> Vec<String> {
    call(fixture, token, "shell.set_company", json!({ "company": company })).await;
    let answer = call(fixture, token, "accounting.entries", json!({})).await;
    let mut found = Vec::new();
    descriptions(&answer, &mut found);
    found.sort();
    found
}

/// The reads the walk of this build asks again after the move. The same text
/// both sides; `$from` is the second stock move's time.
pub(crate) const READS: [(&str, &str); 3] = [
    (
        "unique",
        "SELECT code, name FROM partner WHERE code IN ['C-000001', 'C-000002', 'C-000003'] ORDER BY code",
    ),
    (
        "dated",
        "SELECT <string> id AS id, <string> at AS at, qty, <string> company AS company FROM stock_move \
         WHERE at >= <datetime> $from ORDER BY at, id",
    ),
    (
        "money",
        "SELECT description, day, ledger, <string> company AS company, lines.debit AS debit, \
         lines.credit AS credit FROM journal_entry ORDER BY day, description, ledger",
    ),
];

#[tokio::test]
#[ignore = "writes the SurrealDB 3.3.5 fixture; run by hand on 749e961"]
async fn write_the_fixture() {
    let out = std::path::PathBuf::from(std::env::var("XLARGE_335_OUT").expect("XLARGE_335_OUT"));
    std::fs::create_dir_all(&out).expect("the folder");
    let server = ready().await;
    let owner = server.owner().await;

    for name in ["Acme Kimya", "Globex Lab", "Initech"] {
        call(&server, &owner, "partners.create", json!({ "name": name })).await;
    }
    call(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "ACID-1", "name": "Acid", "unit": "pcs" }),
    )
    .await;
    for (qty, value) in [("5", "1234.56"), ("0.125", "0.10"), ("12", "99999999.99")] {
        call(
            &server,
            &owner,
            "stock.receive",
            json!({ "sku": "ACID-1", "from": "SUPPLIER", "to": "STOCK", "qty": qty, "value": value }),
        )
        .await;
    }
    for (day, description, amount) in [
        ("2026-03-01", "cash in the first company", "1234.56"),
        ("2026-03-15", "a dime in the first company", "0.10"),
    ] {
        call(
            &server,
            &owner,
            "accounting.add_simple_entry",
            json!({ "day": day, "description": description,
                    "debitAccount": "100", "creditAccount": "102", "amount": amount }),
        )
        .await;
    }
    call(
        &server,
        &owner,
        "identity.add_company",
        json!({ "id": "south", "name": "South" }),
    )
    .await;
    call(&server, &owner, "shell.set_company", json!({ "company": "south" })).await;
    call(
        &server,
        &owner,
        "accounting.add_simple_entry",
        json!({ "day": "2026-03-10", "description": "cash in the south",
                "debitAccount": "100", "creditAccount": "102", "amount": "500.05" }),
    )
    .await;

    let handle = server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("a handle");
    let times: Vec<Value> = handle
        .conn()
        .query("SELECT VALUE <string> at FROM stock_move ORDER BY at, id")
        .await
        .expect("the moves")
        .take(0)
        .expect("times");
    assert!(times.len() >= 3, "{times:?}");
    let from = times[times.len() - 2].as_str().expect("a time").to_string();
    let mut reads = serde_json::Map::new();
    for (name, text) in READS {
        let rows: Vec<Value> = handle
            .conn()
            .query(text)
            .bind(("from", from.clone()))
            .await
            .expect("a read")
            .take(0)
            .expect("rows");
        reads.insert(name.to_string(), Value::Array(rows));
    }
    // The wall: a member of the first company only, and the owner, who is in
    // both. The member's password is in the takeout, so the walk after the
    // move signs them in again.
    let staff = xlarge_platform::identity::create_user(
        &handle,
        xlarge_platform::identity::NewUser {
            email: "staff@example.com".into(),
            name: "Staff".into(),
            role: xlarge_platform::identity::Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("a staff account");
    xlarge_platform::identity::add_company_member(&handle, "the", &staff.id)
        .await
        .expect("a member of the first company");
    let member = server
        .sign_in("staff@example.com", "a long enough password")
        .await;
    let mut wall = serde_json::Map::new();
    for (who, token, company) in [
        ("owner in the", &owner, "the"),
        ("owner in south", &owner, "south"),
        ("member in the", &member, "the"),
    ] {
        wall.insert(who.to_string(), json!(seen_in(&server, token, company).await));
    }
    let expected = json!({
        "surrealdb": "3.3.5",
        "commit": "749e961",
        "from": from,
        "reads": reads,
        "wall": wall,
    });
    std::fs::write(
        out.join("expected.json"),
        serde_json::to_string_pretty(&expected).expect("json") + "\n",
    )
    .expect("expected.json");

    let mut file = std::fs::File::create(out.join("workspace.json")).expect("the takeout");
    xlarge_platform::tenant::export_to(&server.db, &server.files, "acme", &mut file)
        .await
        .expect("a takeout");
}
