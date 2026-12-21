//! Spreadsheet loads: a bank statement once, and the phase-two loads with a status per row.
#![cfg(test)]

use crate::walk_helpers::*;

/// Spec 028: a bank's statement loads from its spreadsheet. Two equal
/// lines of one day with no bank id and no balance are two real payments
/// and both stay; the same file a second time adds nothing.
#[tokio::test]
async fn a_bank_statement_loads_once_and_keeps_two_equal_payments() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, account) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "bank.add_account",
                "context": { "name": "Main", "bank": "Ziraat",
                    "iban": "TR33 0006 1005 1978 6457 8413 26", "ledgerAccount": "102" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{account}");
    let statement = "account,day,amount,description,counterparty\n\
                     Main,2026-09-30,100,EFT,Ali Veli\n\
                     Main,2026-09-30,100,EFT,Ali Veli\n";
    let job = loaded(&server, &owner, "statement.csv", "bank.add_line", statement).await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(2), Some(0)),
        "{job}"
    );

    let (status, file) = server
        .send_json(a_sheet(&owner, "statement.csv", statement))
        .await;
    assert_eq!(status, 200, "{file}");
    let (status, again) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.start",
                "context": { "file": file["id"], "action": "bank.add_line" } }),
            Some(&owner),
        )
        .await;
    assert_ne!(status, 200, "the same statement again: {again}");
    assert!(
        again.to_string().contains("imports.already_loaded"),
        "{again}"
    );
    let (_, summary) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "bank.summary", "context": {} }),
            Some(&owner),
        )
        .await;
    assert_eq!(summary["open"], 2, "{summary}");
}

// Spec 003: 1,000 partners, 1,000 products and 200 employees with
// positions load with a status per row, a uniqueness violation is reported
// by code and field, and the job resumes (the platform's own tests prove
// the resuming on a module made for it). Here at a tenth of the partners
// and products, in a debug build; `just rehearse how-heavy` loads the full
// size against a real database.
#[tokio::test]
async fn the_three_loads_of_phase_two_go_in_by_file_with_a_status_per_row() {
    let server = ready().await;
    let owner = server.owner().await;

    // Positions first, then the employees who hold them: one file cannot
    // refer to its own rows, so the order is the person's.
    let positions: String = std::iter::once("Kod,name,Yaka\n".to_string())
        .chain((1..=20).map(|i| {
            format!(
                "P-{i:02},Position {i},{}\n",
                if i % 2 == 0 { "Beyaz yaka" } else { "blue" }
            )
        }))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "positions.csv",
        "employees.add_position",
        &positions,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(20), Some(0)),
        "{job}"
    );

    let employees: String = std::iter::once("name;phone;position;hired_at\n".to_string())
        .chain((1..=200).map(|i| {
            format!(
                "Employee {i};0532 000 {i:04};P-{:02};15.01.2026\n",
                i % 20 + 1
            )
        }))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "employees.csv",
        "employees.create",
        &employees,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(200), Some(0)),
        "{job}"
    );

    // A business's own customer numbers come with them.
    // Each a real company tax number: nine digits and the check digit the
    // tax authority's rule gives them (spec 020).
    let vkn = |i: u32| {
        let first = format!("{i:09}");
        let mut sum = 0;
        for (at, digit) in first.chars().filter_map(|c| c.to_digit(10)).enumerate() {
            let shifted = (digit + 9 - at as u32) % 10;
            let mut weighted = (shifted * 2u32.pow(9 - at as u32)) % 9;
            if shifted != 0 && weighted == 0 {
                weighted = 9;
            }
            sum += weighted;
        }
        format!("{first}{}", (10 - sum % 10) % 10)
    };
    let partners: String = std::iter::once("code,name,kind,tax_number\n".to_string())
        .chain((1..=100).map(|i| format!("LAB-{i:04},Customer {i},customer,{}\n", vkn(i))))
        .collect();
    let job = loaded(
        &server,
        &owner,
        "partners.csv",
        "partners.create",
        &partners,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(100), Some(0)),
        "{job}"
    );

    let mut products: String = std::iter::once("sku,name,unit\n".to_string())
        .chain((1..=100).map(|i| format!("RG-{i:04},Reagent {i},KG\n")))
        .collect();
    products.push_str("RG-0007,Again,KG\nRG-9999,No unit,FURLONG\n");
    let job = loaded(
        &server,
        &owner,
        "products.csv",
        "products.create",
        &products,
    )
    .await;
    assert_eq!(
        (job["done"].as_i64(), job["failed"].as_i64()),
        (Some(100), Some(2)),
        "{job}"
    );
    let (status, problems) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.problems",
                "context": { "job": job["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{problems}");
    let rows = problems["rows"].as_array().expect("rows");
    let said: Vec<(i64, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                r["n"].as_i64().unwrap_or_default(),
                r["code"].as_str().unwrap_or_default(),
                r["field"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            (102, "products.sku_taken", "sku"),
            (103, "products.no_such_unit", "unit"),
        ],
        "{problems}"
    );

    // The employees were made by the person who loaded them, and no phone
    // is kept anywhere but on the employee cards. Every column the import
    // keeps is asked, including any added later — except the ones made of
    // digits by nature: a record id, a time and a checksum hold this
    // phone's first four sooner or later, and `…:13.250532Z` did.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut answer = handle
        .conn()
        .query(
            "SELECT * OMIT id, job, made, sent_at FROM import_row;
             SELECT * OMIT id, file, started_by, created_at, checksum FROM import_job",
        )
        .await
        .expect("a query");
    let rows: Vec<serde_json::Value> = answer.take(0).expect("the rows");
    let jobs: Vec<serde_json::Value> = answer.take(1).expect("the jobs");
    let kept: Vec<serde_json::Value> = rows.into_iter().chain(jobs).collect();
    assert!(
        !serde_json::to_string(&kept)
            .unwrap_or_default()
            .contains("0532"),
        "a phone was kept by the import: {}",
        kept.iter()
            .filter(|row| row.to_string().contains("0532"))
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
    let entries = xlarge_platform::audit::all(&handle)
        .await
        .expect("the chain");
    let imports = entries
        .iter()
        .filter(|e| e.action.starts_with("imports."))
        .map(|e| serde_json::to_string(&e.input).unwrap_or_default())
        .collect::<String>();
    // The cell as the sheet wrote it, and the same with its spaces taken
    // out: a record id in an entry's input is made of digits too, so the
    // needle has to be one a record id cannot grow by chance.
    for needle in ["0532 000", "05320000"] {
        assert!(
            !imports.contains(needle),
            "a phone reached an import's audit entry: {needle}"
        );
    }

    // Somebody who may not make an employee may not load them either.
    let operator = server.joins(Role::Operator).await;
    let (status, targets) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.targets", "context": {} }),
            Some(&operator),
        )
        .await;
    assert_eq!(status, 200, "{targets}");
    let offered: Vec<&str> = targets["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|t| t["action"].as_str())
        .collect();
    assert!(
        !offered.iter().any(|a| a.starts_with("employees.")),
        "{offered:?}"
    );
    assert!(offered.contains(&"partners.create"), "{offered:?}");
}
