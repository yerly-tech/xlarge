//! A workspace written on SurrealDB 3.3.5, moved to 4.1 the one supported way
//! (deploy/README.md, "Upgrading from SurrealDB 3.3.5"): a takeout on the 3.3.5
//! build, imported by this build into a new 4.1 store.
//!
//! SurrealDB 4.1 refuses to open a store a 3.x release last wrote unless an
//! experimental flag rewrites it in place, after which no 3.x release opens it
//! again (surrealdb-core 4.1.4, `Datastore::refuse_upgrade_from_3x`). So the
//! move is export and import, and harbor's update does the same: the backup it
//! takes on 3.3.5 before the swap is the takeout this walk restores.
//!
//! The fixture was written by 749e961, the last commit of main on 3.3.5, through
//! its own door (`tests/fixtures/surrealdb-3.3.5/make.rs` says how), together
//! with the answers 3.3.5 gave to the reads below. After the move this build
//! boots on the workspace, its schema applies, and the same reads give the same
//! rows: money in decimals, a range over a datetime index, a unique index, and
//! entries behind the company wall.
#![cfg(test)]

use std::str::FromStr;

use serde_json::{Value, json};

use super::*;
use crate::http::Api;
use crate::walk_helpers::{Fixture, router};

const TAKEOUT: &str = include_str!("../../tests/fixtures/surrealdb-3.3.5/workspace.json");
const EXPECTED: &str = include_str!("../../tests/fixtures/surrealdb-3.3.5/expected.json");

/// The reads, word for word what the 3.3.5 build asked (`make.rs`, `READS`).
const READS: [(&str, &str); 3] = [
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

/// One value as both engines mean it, whichever way each writes it: a decimal
/// by its value (`0.10` and `0.1` are one amount), a time as an instant, a
/// record id without the quoting a release puts around a key that starts with
/// a digit.
fn meant(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(meant).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), meant(value)))
                .collect(),
        ),
        Value::Number(number) => meant(&Value::String(number.to_string())),
        Value::String(text) => {
            let text: String = text
                .trim_start_matches("d'")
                .trim_end_matches('\'')
                .chars()
                .filter(|c| !matches!(c, '⟨' | '⟩' | '`'))
                .collect();
            let text = text.trim_end_matches("dec").to_string();
            if let Ok(amount) = rust_decimal::Decimal::from_str(&text) {
                return Value::String(amount.normalize().to_string());
            }
            if let Ok(at) = chrono::DateTime::parse_from_rfc3339(&text) {
                return Value::String(
                    at.with_timezone(&chrono::Utc)
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                );
            }
            Value::String(text)
        }
        other => other.clone(),
    }
}

/// Every `description` an answer carries, sorted: what a person sees of the
/// journal, however the list is laid out (the same as `make.rs`).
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

async fn call(server: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = server
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

async fn seen_in(server: &Fixture, token: &str, company: &str) -> Vec<String> {
    call(
        server,
        token,
        "shell.set_company",
        json!({ "company": company }),
    )
    .await;
    let answer = call(server, token, "accounting.entries", json!({})).await;
    let mut found = Vec::new();
    descriptions(&answer, &mut found);
    found.sort();
    found
}

#[tokio::test]
async fn a_takeout_of_the_3_3_5_build_comes_back_the_same_on_4_1() -> Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED).expect("the answers 3.3.5 gave");
    assert_eq!(expected["surrealdb"], "3.3.5", "the fixture is a 3.3.5 one");

    // The new 4.1 store, and the backup harbor took on 3.3.5 going into it.
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let (restored, not_granted) = restore(
        &db,
        &store,
        "acme",
        "Acme",
        TAKEOUT,
        "before-surrealdb-4.xlarge",
    )
    .await?;
    assert!(not_granted.is_empty(), "{not_granted:?}");
    // This build boots on it: the schema applies, the indexes it changed
    // are rebuilt, the community modules are granted.
    let handle = db.tenant_as_server(&restored.id()?).await?;
    upgraded(&db, &handle).await?;

    for (name, text) in READS {
        let rows: Vec<Value> = handle
            .conn()
            .query(text)
            .bind(("from", expected["from"].as_str().expect("from").to_string()))
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .take(0)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let before = &expected["reads"][name];
        assert!(
            before.as_array().is_some_and(|rows| !rows.is_empty()),
            "{name}: the fixture has rows"
        );
        assert_eq!(meant(&Value::Array(rows)), meant(before), "{name}");
    }

    // The wall, through the door: the member of the first company sees its
    // entries and not the south's, the owner sees both, as on 3.3.5.
    crate::walk_helpers::no_network();
    let server = Fixture {
        router: router(Api {
            db: db.clone(),
            files: store.clone(),
            registry: modules::registry()?,
            served: crate::workspaces::Served::One(restored.id()?),
            turns: crate::workspaces::Turns::default(),
            demo: None,
            sign_up: None,
            client_header: None,
            legal: None,
            site_domain: None,
        }),
        db: db.clone(),
        files: store.clone(),
        tenant: restored.id()?,
        password: "a long enough password".into(),
    };
    let owner = server.owner().await;
    let member = server
        .sign_in("staff@example.com", "a long enough password")
        .await;
    for (who, token, company) in [
        ("owner in the", &owner, "the"),
        ("owner in south", &owner, "south"),
        ("member in the", &member, "the"),
    ] {
        assert_eq!(
            json!(seen_in(&server, token, company).await),
            expected["wall"][who],
            "{who}"
        );
    }
    assert!(
        !expected["wall"]["member in the"]
            .as_array()
            .expect("a list")
            .contains(&json!("cash in the south")),
        "the fixture's wall holds"
    );
    Ok(())
}
