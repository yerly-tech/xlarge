//! No tool gives an outside agent a person's wage (spec 211 §6): every read of
//! payroll is called as a connector at the owner's masked level, with a closed
//! month, a pay card and a payslip there, and no figure of anybody's pay may
//! arrive in clear. A read this file does not know fails, so a new one is
//! weighed the day it is written.

use std::collections::BTreeSet;

use xlarge_platform::registry::ActionKind;

use super::*;
use crate::modules;

/// The numbers of a payroll answer that are nobody's pay: counts of people,
/// days and hours, and the version a write must carry.
const NOT_PAY: [&str; 5] = ["days", "mealDays", "overtimeHours", "people", "version"];

/// The reads that answer the law's own rates and the workspace's choices.
const NOBODYS: [&str; 4] = [
    "payroll.rates",
    "payroll.awaited",
    "payroll.rate",
    "payroll.settings",
];

/// The path of every figure in clear that [`NOT_PAY`] does not name, and of
/// every note: a masked answer has none.
fn pay_in(answer: &Value, path: &str, found: &mut BTreeSet<String>) {
    match answer {
        Value::Object(map) => {
            for (key, inner) in map {
                if !NOT_PAY.contains(&key.as_str()) {
                    let path = format!("{path}.{key}");
                    if key == "note" && inner.is_string() && inner != "[masked]" {
                        found.insert(path);
                    } else {
                        pay_in(inner, &path, found);
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                pay_in(item, path, found);
            }
        }
        Value::Number(_) => {
            found.insert(path.to_string());
        }
        Value::String(text) if text.parse::<rust_decimal::Decimal>().is_ok() => {
            found.insert(path.to_string());
        }
        _ => {}
    }
}

/// **Every payroll read masks every figure of pay to an outside agent**, and
/// the person's own session reads the same answer whole.
#[tokio::test]
async fn no_payroll_read_gives_a_masked_connector_a_figure_of_anybodys_pay() {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let run = a_worked_run(&fixture, &owner).await;
    let act = async |action: &str, context: Value| {
        let (status, answer) = call(&fixture, &owner, action, context).await;
        assert_eq!(status, 200, "{action}: {answer}");
        answer
    };

    // The owner's own payslip: their account on the card, the month closed.
    let worked = act("payroll.run", json!({ "id": run })).await;
    let line = worked["items"][0].clone();
    let card = act("employees.get", json!({ "id": line["employee"] })).await;
    let accounts = act("employees.unlinked_accounts", json!({})).await;
    act(
        "employees.link_user",
        json!({ "id": card["id"], "version": card["version"], "user": accounts["rows"][0]["id"] }),
    )
    .await;
    act(
        "payroll.add_card",
        json!({ "employee": card["id"], "fromOn": "2026-04-01", "gross": "41000",
                "mealDaily": "150", "travelDaily": "90", "disability": "2",
                "note": "A rise agreed in March" }),
    )
    .await;
    let reviewed = act(
        "payroll.review",
        json!({ "id": run, "version": worked["version"] }),
    )
    .await;
    act(
        "payroll.close",
        json!({ "id": run, "version": reviewed["version"] }),
    )
    .await;
    let cards = act("payroll.cards", json!({})).await;
    let rates = act("payroll.rates", json!({ "year": "2026" })).await;

    let connected = connect(&fixture, &owner).await;
    let registry = modules::registry().expect("a registry");
    let mut leaks = BTreeSet::new();
    for def in registry
        .iter()
        .filter(|def| def.kind == ActionKind::Read && def.name.starts_with("payroll."))
    {
        let input = match def.name {
            "payroll.cards" | "payroll.runs" | "payroll.payslips" | "payroll.settings"
            | "payroll.awaited" => json!({}),
            "payroll.rates" => json!({ "year": "2026" }),
            "payroll.rate" => json!({ "id": rates["rows"][0]["id"] }),
            "payroll.card" => json!({ "id": cards["rows"][0]["id"] }),
            "payroll.run" => json!({ "id": run }),
            "payroll.payslip" => json!({ "id": line["id"] }),
            new => panic!("{new}: say here what it is asked, and mask its pay"),
        };
        let own = act(def.name, input.clone()).await;
        assert!(!own.to_string().contains("[masked]"), "{}: {own}", def.name);
        let shown = tool(
            &fixture,
            &connected.access,
            &def.name.replace('.', "_"),
            input,
        )
        .await;
        if NOBODYS.contains(&def.name) {
            assert!(!shown.to_string().contains("[masked]"), "{shown}");
            continue;
        }
        let mut pay = BTreeSet::new();
        pay_in(&own, def.name, &mut pay);
        assert!(!pay.is_empty(), "{} had no pay to mask: {own}", def.name);
        pay_in(&shown, def.name, &mut leaks);
    }
    assert!(
        leaks.is_empty(),
        "{} figures of pay reach an outside agent in clear:\n{}",
        leaks.len(),
        leaks.into_iter().collect::<Vec<_>>().join("\n")
    );
}

/// **An employment contract's wage is masked to an outside agent** too: it is
/// what payroll pays. Reading the contracts and ending one both answer it.
#[tokio::test]
async fn a_connector_sees_an_employment_contract_without_its_wage() {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let (status, card) = call(
        &fixture,
        &owner,
        "employees.create",
        json!({ "name": "Ayla Contract" }),
    )
    .await;
    assert_eq!(status, 200, "{card}");
    let (status, made) = call(
        &fixture,
        &owner,
        "employees.add_contract",
        json!({ "employee": card["id"], "startsOn": "2026-01-01",
                "kind": "open", "wageKurus": 4_000_000 }),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let (connected, _) = connect_granting(
        &fixture,
        &owner,
        Some("xl.read xl.write.employees"),
        json!({ "reading": true, "writes": ["xl.write.employees"] }),
    )
    .await;
    let shown = tool(
        &fixture,
        &connected.access,
        "employees_contracts",
        json!({}),
    )
    .await;
    assert_eq!(shown["rows"][0]["employeeName"], "Ayla Contract", "{shown}");
    assert_eq!(shown["rows"][0]["wageKurus"], "[masked]", "{shown}");
    let ended = tool(
        &fixture,
        &connected.access,
        "employees_end_contract",
        json!({ "id": made["id"], "version": made["version"], "endsOn": "2026-06-30" }),
    )
    .await;
    assert_eq!(ended["endsOn"], "2026-06-30", "{ended}");
    assert_eq!(ended["wageKurus"], "[masked]", "{ended}");
    let (_, own) = call(&fixture, &owner, "employees.contracts", json!({})).await;
    assert_eq!(own["rows"][0]["wageKurus"], 4_000_000, "{own}");
}
