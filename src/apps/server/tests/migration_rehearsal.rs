//! Migration rehearsal for spec 198.
//!
//! The fast tests prove the checker. The ignored test builds a workspace with
//! commit `e6df71c0`, upgrades it through the console's books mount, and opens
//! it with this build. It is not part of `just test-fast`: it compiles an old tree.
//!
//! ```text
//! cargo build -p xlarge-server --bin xlarge-server
//! cargo test -p xlarge-server --test migration_rehearsal -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

const COMMIT: &str = "e6df71c0";
const TENANT: &str = "rehearsal";
const DATABASE: &str = "t_rehearsal";
const DB_PASSWORD: &str = "rehearsal";
const PASSWORD: &str = "a long enough password";
const OWNER: &str = "owner@example.com";
const CLERK: &str = "ada@example.com";

/// Keys a migration may add or rewrite without that being a different amount.
/// `company` is the wall. `version` moves when a row is rewritten in place.
const VOLATILE: &[&str] = &[
    "version",
    "updated_at",
    "company",
    "fingerprint",
    "applied_at",
];

/// Field names whose numbers are money or a quantity. A code such as `100`
/// (an account) is a string of digits too, and is not one of these.
const AMOUNTS: &[&str] = &[
    "amount",
    "qty",
    "quantity",
    "price",
    "unitprice",
    "debit",
    "credit",
    "gross",
    "net",
    "vat",
    "tax",
    "total",
    "balance",
    "paid",
    "cash",
    "card",
    "open",
    "value",
    "cost",
    "wage",
    "extra",
    "change",
    "discount",
];

#[derive(Clone, Debug, Default, PartialEq)]
struct Snap {
    tables: BTreeMap<String, BTreeMap<String, Value>>,
}

fn as_decimal(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(number) => Decimal::from_str_exact(&number.to_string()).ok(),
        Value::String(text) => Decimal::from_str_exact(text.trim()).ok(),
        _ => None,
    }
}

fn canon(value: &Value) -> String {
    if let Some(amount) = as_decimal(value) {
        return amount.normalize().to_string();
    }
    value.to_string()
}

fn record_text(value: &Value) -> String {
    let raw = if let Some(text) = value.as_str() {
        text.to_string()
    } else if let Some(table) = value.get("tb").and_then(Value::as_str) {
        let id = value.get("id").map(record_text).unwrap_or_default();
        format!("{table}:{id}")
    } else {
        value.to_string()
    };
    raw.replace(['⟨', '⟩'], "")
}

fn row_id(row: &Value, index: usize) -> String {
    row.get("id")
        .map(record_text)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("#{index}"))
}

fn snap_from(tables: BTreeMap<String, Vec<Value>>) -> (Snap, Vec<String>) {
    let mut snap = Snap::default();
    let mut issues = Vec::new();
    for (table, rows) in tables {
        let mut kept = BTreeMap::new();
        for (index, row) in rows.into_iter().enumerate() {
            let id = row_id(&row, index);
            if kept.insert(id.clone(), row).is_some() {
                issues.push(format!("{table} has two rows id {id}"));
            }
        }
        snap.tables.insert(table, kept);
    }
    (snap, issues)
}

/// `before` still fits inside `after`. A new field is allowed. A new line in
/// an array, a missing row and a different amount are not.
fn fits(before: &Value, after: &Value) -> bool {
    match (before, after) {
        (Value::Object(before), Value::Object(after)) => before.iter().all(|(key, value)| {
            if VOLATILE.contains(&key.as_str()) {
                return true;
            }
            after.get(key).is_some_and(|got| fits(value, got))
        }),
        (Value::Array(before), Value::Array(after)) => {
            before.len() == after.len()
                && before
                    .iter()
                    .zip(after)
                    .all(|(left, right)| fits(left, right))
        }
        _ => canon(before) == canon(after),
    }
}

fn same_value(before: &Value, after: &Value) -> bool {
    match (before, after) {
        (Value::Object(before), Value::Object(after)) => {
            before.len() == after.len()
                && before
                    .iter()
                    .all(|(key, value)| after.get(key).is_some_and(|got| same_value(value, got)))
        }
        (Value::Array(before), Value::Array(after)) => {
            before.len() == after.len()
                && before
                    .iter()
                    .zip(after)
                    .all(|(left, right)| same_value(left, right))
        }
        _ => canon(before) == canon(after),
    }
}

fn amount_key(key: &str) -> bool {
    let folded = key.to_ascii_lowercase().replace('_', "");
    AMOUNTS
        .iter()
        .any(|name| folded == *name || folded.ends_with(name))
}

fn amount_sum(value: &Value) -> Decimal {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, child)| {
                if amount_key(key)
                    && let Some(amount) = as_decimal(child)
                {
                    return amount;
                }
                amount_sum(child)
            })
            .sum(),
        Value::Array(items) => items.iter().map(amount_sum).sum(),
        _ => Decimal::ZERO,
    }
}

fn counts_and_sums(snap: &Snap) -> BTreeMap<String, (usize, Decimal)> {
    snap.tables
        .iter()
        .map(|(table, rows)| {
            let sum = rows.values().map(amount_sum).sum();
            (table.clone(), (rows.len(), sum))
        })
        .collect()
}

/// Tables this build sows into on an upgrade: the chart, a posting profile, a
/// scheduled job, an alert rule, and the country package's dated code lists.
/// A new row there is the seed, not a second copy of a document. A business
/// table is not in this list.
const SEEDED: &[&str] = &[
    "account",
    "alert_rule",
    "country_exemption",
    "invoice_withholding",
    "job",
    "posting_profile",
];

/// Counts the platform recompute deletes on purpose. They are a quarter of an
/// hour's door, not a business record (tenant schema, the door recompute).
const OPERATIONAL: &[&str] = &["door_count", "call_count"];

/// Bookkeeping the migration is allowed to add. A business table is not here:
/// one extra partner is the company wall's own partner, and only that one. The
/// journal's exception is a linked TFRS/IFRS base mirror, never another VUK row.
fn extra_rows_allowed(table: &str, extras: &[&Value]) -> bool {
    if table.starts_with('_')
        || table == "audit"
        || table == "workspace_country"
        || table == "company"
        || SEEDED.contains(&table)
    {
        return true;
    }
    if table == "journal_entry"
        && extras.iter().all(|row| {
            row.get("ledger").and_then(Value::as_str) == Some("TFRS_IFRS")
                && row.get("base").is_some_and(|base| !base.is_null())
        })
    {
        return true;
    }
    table == "partner" && extras.len() == 1 && extras.iter().all(|row| amount_sum(row).is_zero())
}

fn operational(table: &str) -> bool {
    OPERATIONAL.contains(&table)
}

/// Spec 190: a planned event is the board's first column, named `new`. The
/// title, the times and the amounts stay. Any other change is still a change.
fn planned_event_became_new(table: &str, before: &Value, after: &Value) -> bool {
    table == "event"
        && before.get("state").and_then(Value::as_str) == Some("planned")
        && after.get("state").and_then(Value::as_str) == Some("new")
        && fits_ignoring(before, after, "state")
}

fn fits_ignoring(before: &Value, after: &Value, skip: &str) -> bool {
    match (before, after) {
        (Value::Object(before), Value::Object(after)) => before.iter().all(|(key, value)| {
            if key == skip || VOLATILE.contains(&key.as_str()) {
                return true;
            }
            after.get(key).is_some_and(|got| fits(value, got))
        }),
        _ => fits(before, after),
    }
}

/// The first fields that do not fit, so a rehearsal failure names the field.
fn changed_keys(before: &Value, after: &Value) -> String {
    let (Value::Object(before), Value::Object(after)) = (before, after) else {
        return format!("{before} -> {after}");
    };
    let mut parts = Vec::new();
    for (key, value) in before {
        if VOLATILE.contains(&key.as_str()) {
            continue;
        }
        match after.get(key) {
            Some(got) if fits(value, got) => {}
            Some(got) => parts.push(format!("{key}: {value} -> {got}")),
            None => parts.push(format!("{key}: missing afterwards")),
        }
        if parts.len() == 6 {
            break;
        }
    }
    parts.join("; ")
}

fn migration_issues(before: &Snap, after: &Snap) -> Vec<String> {
    let mut issues = Vec::new();
    for (table, rows) in &before.tables {
        let Some(now) = after.tables.get(table) else {
            if !operational(table) {
                issues.push(format!("{table} is gone ({})", rows.len()));
            }
            continue;
        };
        let mut extras = Vec::new();
        for id in now.keys() {
            if !rows.contains_key(id) {
                extras.push(id.clone());
            }
        }
        let extra_rows: Vec<&Value> = extras.iter().filter_map(|id| now.get(id)).collect();
        if !extras.is_empty() && !extra_rows_allowed(table, &extra_rows) {
            issues.push(format!(
                "{table} gained {} row(s): {}",
                extras.len(),
                extras.join(", ")
            ));
        }
        for (id, row) in rows {
            let Some(kept) = now.get(id) else {
                if !operational(table) {
                    issues.push(format!("{table} lost {id}"));
                }
                continue;
            };
            if !fits(row, kept) && !planned_event_became_new(table, row, kept) {
                issues.push(format!(
                    "{table} {id} changed ({})",
                    changed_keys(row, kept)
                ));
            }
        }
        let before_sum: Decimal = rows.values().map(amount_sum).sum();
        let after_sum: Decimal = rows
            .keys()
            .filter_map(|id| now.get(id))
            .map(amount_sum)
            .sum();
        if before_sum != after_sum {
            issues.push(format!(
                "{table} sum {before_sum} became {after_sum} on the rows that were already there"
            ));
        }
    }
    issues
}

fn identical_issues(first: &Snap, second: &Snap) -> Vec<String> {
    let mut issues = Vec::new();
    let tables: BTreeSet<&String> = first.tables.keys().chain(second.tables.keys()).collect();
    for table in tables {
        // The version rows and the index fingerprints are the apply's own
        // record. A later pass writes them once an index is ready, and that
        // is not a business row changing.
        if table.starts_with('_') {
            continue;
        }
        let left = first.tables.get(table);
        let right = second.tables.get(table);
        match (left, right) {
            (None, Some(rows)) => {
                let extras: Vec<&Value> = rows.values().collect();
                // The country mark waits until the identity schema is recorded.
                // A short apply can leave that for the next pass. The row is
                // the package, the same bookkeeping a first apply may add.
                if !extra_rows_allowed(table, &extras) {
                    issues.push(format!(
                        "{table} appeared on the second apply ({})",
                        rows.len()
                    ));
                }
            }
            (Some(rows), None) => {
                if !operational(table) {
                    issues.push(format!(
                        "{table} vanished on the second apply ({})",
                        rows.len()
                    ));
                }
            }
            (Some(left), Some(right)) => {
                let ids: BTreeSet<&String> = left.keys().chain(right.keys()).collect();
                let mut gained = Vec::new();
                let mut gained_ids = Vec::new();
                for id in ids {
                    match (left.get(id), right.get(id)) {
                        (Some(before), Some(after)) if !same_value(before, after) => {
                            issues.push(format!(
                                "{table} {id} changed on the second apply ({})",
                                changed_keys(before, after)
                            ));
                        }
                        (None, Some(row)) => {
                            gained_ids.push(id.as_str());
                            gained.push(row);
                        }
                        (Some(_), None) if !operational(table) => {
                            issues.push(format!("{table} lost {id} on the second apply"));
                        }
                        _ => {}
                    }
                }
                if !gained.is_empty() && !extra_rows_allowed(table, &gained) {
                    issues.push(format!(
                        "{table} gained {} on the second apply: {}",
                        gained.len(),
                        gained_ids.join(", ")
                    ));
                }
            }
            (None, None) => {}
        }
    }
    issues
}

/// A company the row actually stores. None, null and an empty value are not a
/// stored company: an issued invoice and a posted entry keep none, and a read
/// treats that as `company:the` (the invoice and journal schemas say the
/// migration does not rewrite those rows).
fn stored_company(row: &Value) -> Option<String> {
    let company = row.get("company")?;
    if company.is_null() {
        return None;
    }
    let text = record_text(company);
    if text.is_empty() || text == "NONE" || text == "null" {
        return None;
    }
    Some(text)
}

fn company_issues(snap: &Snap) -> Vec<String> {
    let mut issues = Vec::new();
    for (table, rows) in &snap.tables {
        for (id, row) in rows {
            let Some(company) = stored_company(row) else {
                continue;
            };
            if company != "company:the" {
                issues.push(format!(
                    "{table} {id} company is {company:?}, not company:the"
                ));
            }
        }
    }
    issues
}

fn trial_rows(value: &Value) -> BTreeMap<String, (String, String, String)> {
    let mut out = BTreeMap::new();
    let Some(rows) = value.get("rows").and_then(Value::as_array) else {
        return out;
    };
    for row in rows {
        if row.get("kind").and_then(Value::as_str) == Some("total") {
            continue;
        }
        let Some(code) = row.get("code").and_then(Value::as_str) else {
            continue;
        };
        if code.is_empty() {
            continue;
        }
        out.insert(
            code.to_string(),
            (
                canon(row.get("debit").unwrap_or(&Value::Null)),
                canon(row.get("credit").unwrap_or(&Value::Null)),
                canon(row.get("balance").unwrap_or(&Value::Null)),
            ),
        );
    }
    out
}

fn trial_issues(before: &Value, after: &Value) -> Vec<String> {
    let mut issues = Vec::new();
    for side in [("before", before), ("after", after)] {
        let (debit, credit) = trial_totals(side.1);
        if debit != credit {
            issues.push(format!(
                "trial balance {0} does not balance: debit {debit} credit {credit}",
                side.0
            ));
        }
    }
    let left = trial_rows(before);
    let right = trial_rows(after);
    if left != right {
        issues.push(format!(
            "trial balance moved\nbefore {left:?}\nafter {right:?}"
        ));
    }
    issues
}

fn trial_totals(value: &Value) -> (Decimal, Decimal) {
    let debit = value
        .get("debit")
        .and_then(as_decimal)
        .unwrap_or(Decimal::ZERO);
    let credit = value
        .get("credit")
        .and_then(as_decimal)
        .unwrap_or(Decimal::ZERO);
    (debit, credit)
}

fn row(id: &str, fields: Value) -> Value {
    let mut object = Map::new();
    object.insert("id".into(), Value::String(id.into()));
    if let Value::Object(extra) = fields {
        object.extend(extra);
    }
    Value::Object(object)
}

fn one_table(name: &str, rows: Vec<Value>) -> Snap {
    let mut tables = BTreeMap::new();
    tables.insert(name.to_string(), rows);
    snap_from(tables).0
}

#[test]
fn a_lost_row_a_changed_amount_and_a_doubled_table_are_refused() {
    let before = one_table(
        "invoice",
        vec![row(
            "invoice:1",
            json!({"gross": "360.00", "lines": [{"qty": "2", "unitPrice": "150"}]}),
        )],
    );
    let lost = one_table("invoice", vec![]);
    assert!(
        migration_issues(&before, &lost)
            .iter()
            .any(|issue| issue.contains("lost")),
        "a missing invoice must be named"
    );

    let changed = one_table(
        "invoice",
        vec![row(
            "invoice:1",
            json!({"gross": "720", "lines": [{"qty": "2", "unitPrice": "150"}]}),
        )],
    );
    assert!(
        migration_issues(&before, &changed)
            .iter()
            .any(|issue| issue.contains("changed") || issue.contains("sum")),
        "a doubled gross must be named"
    );

    let doubled = one_table(
        "invoice",
        vec![
            row(
                "invoice:1",
                json!({"gross": "360.00", "lines": [{"qty": "2", "unitPrice": "150"}]}),
            ),
            row(
                "invoice:2",
                json!({"gross": "360.00", "lines": [{"qty": "2", "unitPrice": "150"}]}),
            ),
        ],
    );
    assert!(
        migration_issues(&before, &doubled)
            .iter()
            .any(|issue| issue.contains("gained")),
        "a second invoice must be named"
    );

    let company_added = one_table(
        "invoice",
        vec![row(
            "invoice:1",
            json!({"gross": "360", "company": "company:the", "lines": [{"qty": "2", "unitPrice": "150.00"}]}),
        )],
    );
    assert!(
        migration_issues(&before, &company_added).is_empty(),
        "the company field and an equal amount are the same record: {:?}",
        migration_issues(&before, &company_added)
    );
}

#[test]
fn one_company_partner_is_the_wall_and_a_second_is_not() {
    let before = one_table("partner", vec![row("partner:ada", json!({"name": "Ada"}))]);
    let wall = one_table(
        "partner",
        vec![
            row(
                "partner:ada",
                json!({"name": "Ada", "company": "company:the"}),
            ),
            row(
                "partner:the",
                json!({"name": "Rehearsal", "company": "company:the"}),
            ),
        ],
    );
    assert!(
        migration_issues(&before, &wall).is_empty(),
        "{:?}",
        migration_issues(&before, &wall)
    );
    let two = one_table(
        "partner",
        vec![
            row("partner:ada", json!({"name": "Ada"})),
            row("partner:the", json!({"name": "Rehearsal"})),
            row("partner:extra", json!({"name": "Extra"})),
        ],
    );
    assert!(
        migration_issues(&before, &two)
            .iter()
            .any(|issue| issue.contains("gained"))
    );
}

#[test]
fn a_company_other_than_the_is_refused_and_a_missing_one_is_the_wall() {
    let other = one_table(
        "invoice",
        vec![row(
            "invoice:1",
            json!({"company": "company:other", "gross": "1"}),
        )],
    );
    assert!(
        company_issues(&other)
            .iter()
            .any(|issue| issue.contains("invoice:1")),
        "{:?}",
        company_issues(&other)
    );
    // An issued invoice stores no company. A read treats that as company:the.
    let unset = one_table(
        "journal_entry",
        vec![row(
            "journal_entry:1",
            json!({"company": Value::Null, "debit": "1"}),
        )],
    );
    assert!(
        company_issues(&unset).is_empty(),
        "{:?}",
        company_issues(&unset)
    );
    let ok = one_table(
        "invoice",
        vec![row("invoice:1", json!({"company": "company:⟨the⟩"}))],
    );
    assert!(company_issues(&ok).is_empty(), "{:?}", company_issues(&ok));
}

#[test]
fn a_sown_account_a_deleted_door_count_and_a_renamed_event_are_kept() {
    let accounts = one_table("account", vec![row("account:100", json!({"code": "100"}))]);
    let chart = one_table(
        "account",
        vec![
            row("account:100", json!({"code": "100"})),
            row("account:102", json!({"code": "102"})),
        ],
    );
    assert!(
        migration_issues(&accounts, &chart).is_empty(),
        "{:?}",
        migration_issues(&accounts, &chart)
    );

    let door = one_table(
        "door_count",
        vec![row("door_count:1", json!({"refused": 1}))],
    );
    let cleared = one_table("door_count", vec![]);
    assert!(
        migration_issues(&door, &cleared).is_empty(),
        "{:?}",
        migration_issues(&door, &cleared)
    );

    let planned = one_table(
        "event",
        vec![row(
            "event:1",
            json!({"title": "Rehearsal day", "state": "planned", "version": 1}),
        )],
    );
    let renamed = one_table(
        "event",
        vec![row(
            "event:1",
            json!({"title": "Rehearsal day", "state": "new", "version": 2}),
        )],
    );
    assert!(
        migration_issues(&planned, &renamed).is_empty(),
        "{:?}",
        migration_issues(&planned, &renamed)
    );
    let retitled = one_table(
        "event",
        vec![row(
            "event:1",
            json!({"title": "Other day", "state": "new", "version": 2}),
        )],
    );
    assert!(
        migration_issues(&planned, &retitled)
            .iter()
            .any(|issue| issue.contains("changed")),
        "{:?}",
        migration_issues(&planned, &retitled)
    );
}

#[test]
fn a_trial_balance_that_moved_is_refused_and_one_that_matches_is_not() {
    let before = json!({
        "debit": "100.00",
        "credit": "100",
        "rows": [
            {"code": "100", "debit": "100", "credit": "0", "balance": "100", "kind": "asset"},
            {"code": "600", "debit": "0", "credit": "100.00", "balance": "-100", "kind": "income"},
            {"code": "", "debit": "100", "credit": "100", "balance": "0", "kind": "total"}
        ]
    });
    assert!(
        trial_issues(&before, &before).is_empty(),
        "{:?}",
        trial_issues(&before, &before)
    );
    let moved = json!({
        "debit": "200",
        "credit": "200",
        "rows": [
            {"code": "100", "debit": "200", "credit": "0", "balance": "200", "kind": "asset"},
            {"code": "600", "debit": "0", "credit": "200", "balance": "-200", "kind": "income"},
            {"code": "", "debit": "200", "credit": "200", "balance": "0", "kind": "total"}
        ]
    });
    assert!(
        trial_issues(&before, &moved)
            .iter()
            .any(|issue| issue.contains("moved"))
    );
    let open = json!({"debit": "10", "credit": "9", "rows": []});
    assert!(
        trial_issues(&open, &open)
            .iter()
            .any(|issue| issue.contains("does not balance"))
    );
}

#[test]
fn a_second_snapshot_that_writes_is_refused() {
    let first = one_table(
        "invoice",
        vec![row("invoice:1", json!({"gross": "10", "version": 1}))],
    );
    assert!(identical_issues(&first, &first).is_empty());
    let bumped = one_table(
        "invoice",
        vec![row("invoice:1", json!({"gross": "10", "version": 2}))],
    );
    assert!(
        identical_issues(&first, &bumped)
            .iter()
            .any(|issue| issue.contains("second apply"))
    );
    let empty = Snap::default();
    let mut country = Snap::default();
    country.tables.insert(
        "workspace_country".into(),
        BTreeMap::from([("workspace_country:chosen".into(), json!({"package": "tr"}))]),
    );
    assert!(
        identical_issues(&empty, &country).is_empty(),
        "{:?}",
        identical_issues(&empty, &country)
    );
    let clock = one_table(
        "employment_contract_lock",
        vec![row(
            "employment_contract_lock:only",
            json!({"at": "2020-01-01T00:00:00Z"}),
        )],
    );
    let moved = one_table(
        "employment_contract_lock",
        vec![row(
            "employment_contract_lock:only",
            json!({"at": "2026-11-17T00:00:00Z"}),
        )],
    );
    assert!(
        identical_issues(&clock, &moved)
            .iter()
            .any(|issue| issue.contains("at:")),
        "{:?}",
        identical_issues(&clock, &moved)
    );
}

#[test]
fn the_rehearsal_allows_only_linked_tfrs_base_mirrors_in_the_journal() {
    let mirror = json!({"ledger": "TFRS_IFRS", "base": "journal_entry:old"});
    assert!(extra_rows_allowed("journal_entry", &[&mirror]));
    let unlinked = json!({"ledger": "TFRS_IFRS", "base": Value::Null});
    assert!(!extra_rows_allowed("journal_entry", &[&unlinked]));
    let second_vuk = json!({"ledger": "VUK", "base": Value::Null});
    assert!(!extra_rows_allowed("journal_entry", &[&second_vuk]));
}

#[test]
fn counts_and_sums_add_the_amounts_and_not_the_account_codes() {
    let snap = one_table(
        "journal_entry",
        vec![row(
            "journal_entry:1",
            json!({"lines": [{"account": "100", "debit": "25.00", "credit": "0"}]}),
        )],
    );
    let (count, sum) = counts_and_sums(&snap)["journal_entry"];
    assert_eq!(count, 1);
    assert_eq!(sum, Decimal::from(25));
}

#[test]
fn a_module_that_is_off_is_not_a_broken_list_and_an_id_is_not_a_list() {
    assert!(matches!(classify_list(200, "{}"), ListHit::Answered));
    assert!(matches!(
        classify_list(403, r#"{"code":"entitlement.not_enabled"}"#),
        ListHit::NotGranted
    ));
    assert!(matches!(
        classify_list(400, r#"{"code":"action.bad_input","field":"id"}"#),
        ListHit::NeedsInput
    ));
    assert!(matches!(
        classify_list(500, r#"{"code":"db.unexpected"}"#),
        ListHit::Broken
    ));
    assert!(matches!(
        classify_list(404, r#"{"code":"helper.closed"}"#),
        ListHit::NeedsInput
    ));
    assert!(matches!(
        classify_list(403, r#"{"code":"group.not_yours"}"#),
        ListHit::NeedsInput
    ));
    let names = vec!["dealers.orders".into(), "dealers.dealers".into()];
    assert_eq!(
        list_candidates("dealers", &names),
        vec!["dealers.orders".to_string(), "dealers.dealers".to_string()]
    );
    let projects = vec![
        "project.project".into(),
        "project.projects".into(),
        "project.create".into(),
    ];
    assert_eq!(
        list_candidates("project", &projects),
        vec![
            "project.projects".to_string(),
            "project.project".to_string()
        ]
    );
}

// --- the rehearsal -------------------------------------------------------

struct Stop(Option<Child>);

impl Drop for Stop {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("the repository root")
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    listener.local_addr().expect("the port").port()
}

fn wait_tcp(port: u16, what: &str) {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(200));
    }
    panic!("{what} did not open {port}");
}

fn http(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&str>) -> (u16, String) {
    let mut command = Command::new("curl");
    command.args([
        "-sS",
        "-m",
        "120",
        "-w",
        "\n%{http_code}",
        "-X",
        method,
        url,
    ]);
    let owned: Vec<String> = headers
        .iter()
        .map(|(key, value)| format!("{key}: {value}"))
        .collect();
    for header in &owned {
        command.args(["-H", header]);
    }
    if let Some(body) = body {
        command.args(["--data-binary", body]);
    }
    let output = command.output().unwrap_or_else(|err| panic!("curl: {err}"));
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() && text.is_empty() {
        panic!(
            "curl {url}: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let (body, code) = text.rsplit_once('\n').unwrap_or((text.as_str(), "0"));
    let status = code.trim().parse().unwrap_or(0);
    (status, body.to_string())
}

fn surreal_sql(port: u16, statement: &str) -> Value {
    let (status, body) = http(
        "POST",
        &format!("http://127.0.0.1:{port}/sql"),
        &[
            ("Accept", "application/json"),
            ("Authorization", "Basic cm9vdDpyZWhlYXJzYWw="),
            ("surreal-ns", "yerly"),
            ("surreal-db", DATABASE),
        ],
        Some(statement),
    );
    assert_eq!(status, 200, "sql {statement}: {body}");
    serde_json::from_str(&body).unwrap_or_else(|err| panic!("sql json {err}: {body}"))
}

fn sql_ok(answer: &Value) -> Result<&Value, String> {
    let Some(first) = answer.as_array().and_then(|rows| rows.first()) else {
        return Err(format!("sql answered {answer}"));
    };
    if first.get("status").and_then(Value::as_str) == Some("OK") {
        Ok(first.get("result").unwrap_or(&Value::Null))
    } else {
        Err(first.to_string())
    }
}

fn head_binary(root: &Path) -> PathBuf {
    root.join("target/debug/xlarge-server")
}

fn xl_command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command.args(["--db-user", "root", "--db-pass", DB_PASSWORD]);
    command
}

fn run_inherit(command: &mut Command, what: &str) {
    let status = command
        .status()
        .unwrap_or_else(|err| panic!("{what}: {err}"));
    assert!(status.success(), "{what} exited {status}");
}

fn run_text(command: &mut Command, what: &str) -> String {
    let output = command
        .output()
        .unwrap_or_else(|err| panic!("{what}: {err}"));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "{what} exited {}\n{text}",
        output.status
    );
    text
}

fn ensure_old_tree(root: &Path, tree: &Path) {
    if tree.join("Cargo.toml").is_file() {
        let head = run_text(
            Command::new("git").args(["-C", &tree.display().to_string(), "rev-parse", "HEAD"]),
            "rev-parse",
        );
        assert!(
            head.starts_with(COMMIT),
            "checkout {} is {head}, not {COMMIT}",
            tree.display()
        );
        return;
    }
    if tree.exists() {
        panic!(
            "{} exists but is not a checkout of {COMMIT}",
            tree.display()
        );
    }
    fs::create_dir_all(tree.parent().expect("parent")).expect("rehearsal dir");
    // This workspace is itself a linked worktree. `git worktree add` writes
    // under the common git dir, outside this tree. A shared clone writes
    // only under target/ and still builds that commit.
    eprintln!("cloning {COMMIT} under {}", tree.display());
    let status = Command::new("git")
        .args([
            "clone",
            "--shared",
            "--no-checkout",
            &root.display().to_string(),
            &tree.display().to_string(),
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .status()
        .expect("git clone");
    assert!(status.success(), "git clone exited {status}");
    let status = Command::new("git")
        .args([
            "-C",
            &tree.display().to_string(),
            "checkout",
            "--detach",
            COMMIT,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .status()
        .expect("git checkout");
    assert!(status.success(), "git checkout {COMMIT} exited {status}");
}

fn ensure_old_binary(tree: &Path, target: &Path) -> PathBuf {
    let binary = target.join("debug/xlarge");
    if binary.is_file() {
        return binary;
    }
    eprintln!("building {COMMIT} (this is the slow part)");
    let status = Command::new("cargo")
        .args(["build", "--locked", "--bin", "xlarge", "--manifest-path"])
        .arg(tree.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target)
        .status()
        .expect("cargo");
    assert!(status.success(), "the old tree did not build");
    assert!(binary.is_file(), "no binary at {}", binary.display());
    binary
}

fn spawn_logged(command: &mut Command, log_path: &Path) -> Stop {
    let log = File::create(log_path).unwrap_or_else(|err| panic!("{}: {err}", log_path.display()));
    let err = log.try_clone().expect("a log");
    command.stdout(Stdio::from(log)).stderr(Stdio::from(err));
    let child = command.spawn().unwrap_or_else(|err| panic!("spawn: {err}"));
    Stop(Some(child))
}

fn surreal_bin() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME");
    let pinned = PathBuf::from(home).join(".local/share/surrealdb/4.1.4/surreal");
    assert!(
        pinned.is_file(),
        "SurrealDB 4.1.4 is not at {}. The pin script is scripts/surreal-pinned.sh.",
        pinned.display()
    );
    pinned
}

struct Old {
    base: String,
    token: String,
}

fn sign_in(base: &str, email: &str) -> String {
    let body = json!({
        "surfaceId": "auth.sign-in",
        "action": "auth.sign_in",
        "context": {"email": email, "password": PASSWORD}
    })
    .to_string();
    let (status, text) = http(
        "POST",
        &format!("{base}/api/v1/action"),
        &[("content-type", "application/json")],
        Some(&body),
    );
    assert_eq!(status, 200, "sign in {email}: {text}");
    serde_json::from_str::<Value>(&text).expect("sign-in json")["token"]
        .as_str()
        .expect("a token")
        .to_string()
}

impl Old {
    fn act(&self, action: &str, context: Value) -> Value {
        let body = json!({"surfaceId": "", "action": action, "context": context}).to_string();
        let (status, text) = http(
            "POST",
            &format!("{}/api/v1/action", self.base),
            &[
                ("content-type", "application/json"),
                ("authorization", &format!("Bearer {}", self.token)),
            ],
            Some(&body),
        );
        assert_eq!(status, 200, "{action}: {text}");
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("{action} json {err}: {text}"))
    }
}

fn id_of(value: &Value) -> String {
    value
        .get("id")
        .or_else(|| value.pointer("/row/id"))
        .map(record_text)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| panic!("no id in {value}"))
}

fn version_of(value: &Value) -> i64 {
    let found = value
        .get("version")
        .or_else(|| value.pointer("/row/version"));
    match found {
        Some(Value::Number(number)) => number.as_i64().unwrap_or_else(|| panic!("version {value}")),
        Some(Value::String(text)) => text.parse().unwrap_or_else(|_| panic!("version {value}")),
        _ => panic!("no version in {value}"),
    }
}

fn money_of(value: &Value, key: &str) -> String {
    let found = value
        .get(key)
        .or_else(|| value.pointer(&format!("/row/{key}")));
    match found {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => panic!("no {key} in {value}"),
    }
}

fn at_version(value: &Value) -> Value {
    json!({"id": id_of(value), "version": version_of(value)})
}

/// What `e6df71c0` can write. That commit has no POS session table: a till
/// and a completed sale are its session. An event's registration is the
/// person's answer, not a ticket.
fn seed(old: &Old, clerk: &Old, surreal: u16, today: &str) -> Value {
    let product = old.act(
        "products.create",
        json!({"sku": "REH-PAPER", "name": "Rehearsal paper", "unit": "PCS"}),
    );
    // That commit's product id is the key alone. The price names the row
    // with its table, `product:…`.
    let product_key = id_of(&product);
    let priced = if product_key.contains(':') {
        product_key
    } else {
        format!("product:{product_key}")
    };
    old.act(
        "sales.set_price",
        json!({"id": priced, "price": "150", "vat": "KDV20"}),
    );
    let supplier = old.act(
        "partners.create",
        json!({"name": "Rehearsal Supplier", "kind": "supplier"}),
    );
    let customer = old.act(
        "partners.create",
        json!({"name": "Rehearsal Customer", "kind": "customer"}),
    );

    // The owner's purchase would otherwise wait on the default approval.
    // The receipt itself is still the old action. Same step as books_walks.
    let cleared = surreal_sql(
        surreal,
        "DELETE approval_policy WHERE subject = 'purchase.order';",
    );
    sql_ok(&cleared).expect("the purchase approval clears");

    let purchase = old.act(
        "purchase.create_order",
        json!({"partner": id_of(&supplier)}),
    );
    let line = old.act(
        "purchase.add_line",
        json!({
            "id": id_of(&purchase),
            "product": "REH-PAPER",
            "qty": "10",
            "unitPrice": "40",
            "vatCode": "KDV20A"
        }),
    );
    let purchase_now = old.act("purchase.order", json!({"id": id_of(&purchase)}));
    old.act(
        "purchase.submit",
        json!({"id": id_of(&purchase), "version": version_of(&purchase_now)}),
    );
    old.act(
        "purchase.receive",
        json!({"id": id_of(&line), "qty": "10", "place": "STOCK"}),
    );

    let sale = old.act("sales.create_order", json!({"partner": id_of(&customer)}));
    old.act(
        "sales.add_order_line",
        json!({
            "id": id_of(&sale),
            "product": "REH-PAPER",
            "qty": "2",
            "unitPrice": "150",
            "vatCode": "KDV20"
        }),
    );
    let sale_now = old.act("sales.order", json!({"id": id_of(&sale)}));
    old.act(
        "sales.confirm_order",
        json!({"id": id_of(&sale), "version": version_of(&sale_now)}),
    );
    old.act("stock.ship_order", json!({"order": id_of(&sale)}));

    let invoice = old.act("invoice.create", json!({"partner": id_of(&customer)}));
    old.act(
        "invoice.add_line",
        json!({
            "id": id_of(&invoice),
            "description": "Rehearsal analysis",
            "qty": "2",
            "unitPrice": "150",
            "vatCode": "KDV20"
        }),
    );
    let draft = old.act("invoice.invoice", json!({"id": id_of(&invoice)}));
    old.act("invoice.issue", at_version(&draft));
    let issued = old.act("invoice.invoice", json!({"id": id_of(&invoice)}));
    old.act(
        "invoice.record_payment",
        json!({
            "id": id_of(&invoice),
            "paidOn": "2026-11-01",
            "amount": money_of(&issued, "open"),
            "method": "cash"
        }),
    );

    old.act("payroll.load_file", json!({"file": "tr-2026"}));
    old.act(
        "payroll.accept",
        json!({"from": "2026-01-01", "until": "2026-12-31"}),
    );
    let employee = old.act("employees.create", json!({"name": "Ada Rehearsal"}));
    old.act(
        "payroll.add_card",
        json!({"employee": id_of(&employee), "fromOn": "2026-10-01", "gross": "30000"}),
    );
    let run = old.act("payroll.create_run", json!({"month": "2026-10"}));
    let run = old.act("payroll.work_out", at_version(&run));
    let run = old.act("payroll.review", at_version(&run));
    old.act("payroll.close", at_version(&run));

    let claim = clerk.act(
        "expense.create",
        json!({"title": "Ankara visit", "period": "2026-10"}),
    );
    clerk.act(
        "expense.add_line",
        json!({
            "id": id_of(&claim),
            "day": "2026-10-02",
            "category": "travel",
            "gross": "250",
            "vatCode": "KDV20A"
        }),
    );
    let claim = clerk.act("expense.get", json!({"id": id_of(&claim)}));
    let claim = clerk.act("expense.submit", at_version(&claim));
    old.act("expense.approve", at_version(&claim));

    let till = old.act(
        "pos.add_till",
        json!({"name": "Rehearsal till", "shelf": "STOCK"}),
    );
    let mut pos = old.act("pos.open_sale", json!({"till": id_of(&till)}));
    pos = old.act(
        "pos.add_line",
        json!({"id": id_of(&pos), "version": version_of(&pos), "product": "REH-PAPER", "qty": "1"}),
    );
    old.act(
        "pos.complete",
        json!({"id": id_of(&pos), "version": version_of(&pos), "cash": money_of(&pos, "gross")}),
    );

    let event = old.act(
        "company_events.create",
        json!({"title": "Rehearsal day", "day": "2026-11-02", "place": "Hall"}),
    );
    old.act(
        "company_events.answer",
        json!({"id": id_of(&event), "coming": true}),
    );

    old.act(
        "accounting.add_simple_entry",
        json!({
            "description": "Rehearsal opening",
            "debitAccount": "100",
            "creditAccount": "102",
            "amount": "25",
            "day": "2026-11-01"
        }),
    );
    old.act("events.drain", json!({}));
    let posted = old.act("accounting.post", json!({}));
    let refused = posted
        .get("refused")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(refused.is_empty(), "posting refused {refused:?}");

    old.act(
        "accounting.trial_balance",
        json!({"from": "2026-01-01", "to": today}),
    )
}

fn snapshot(port: u16) -> Snap {
    let info = surreal_sql(port, "INFO FOR DB;");
    let result = sql_ok(&info).expect("INFO FOR DB");
    let tables = result
        .get("tables")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("INFO FOR DB has no tables: {result}"));
    let mut loaded = BTreeMap::new();
    for name in tables.keys() {
        let answer = surreal_sql(port, &format!("SELECT * FROM `{name}`;"));
        let rows = sql_ok(&answer).unwrap_or_else(|err| panic!("{name}: {err}"));
        let rows = rows
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("{name} did not answer rows: {rows}"));
        loaded.insert(name.clone(), rows);
    }
    let (snap, issues) = snap_from(loaded);
    assert!(issues.is_empty(), "{issues:?}");
    snap
}

/// A stored company that is not `company:the`. A table with no company field,
/// and a row that stores none, both read as `company:the` (the wall). Surreal
/// omits a NONE field from a row, so this is asked in SQL. `⟨the⟩` is the
/// same record as `the`.
fn company_sql_issues(port: u16, tables: &BTreeSet<String>) -> Vec<String> {
    let mut issues = Vec::new();
    for table in tables {
        let answer = surreal_sql(
            port,
            &format!(
                "SELECT count() AS n FROM `{table}` \
                 WHERE company != NONE AND string::replace(string::replace(<string>company, '⟨', ''), '⟩', '') != 'company:the' \
                 GROUP ALL;"
            ),
        );
        let Ok(result) = sql_ok(&answer) else {
            continue;
        };
        let count = result
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("n").or_else(|| row.get("count")))
            .and_then(as_decimal)
            .unwrap_or(Decimal::ZERO);
        if !count.is_zero() {
            issues.push(format!(
                "{table} has {count} row(s) that are not company:the"
            ));
        }
    }
    issues
}

fn print_counts(label: &str, snap: &Snap) {
    eprintln!("{label}");
    for (table, (count, sum)) in counts_and_sums(snap) {
        if count == 0 {
            continue;
        }
        eprintln!("  {table} {count} sum {sum}");
    }
}

fn schema_apply_output(binary: &Path, db: &str, files: &Path) -> String {
    run_text(
        xl_command(binary)
            .args(["--db", db, "--files"])
            .arg(files)
            .args(["admin", "schema", "apply", "--tenant", TENANT]),
        "schema apply",
    )
}

fn schema_apply(binary: &Path, db: &str, files: &Path) -> usize {
    let text = schema_apply_output(binary, db, files);
    eprintln!("{text}");
    text.lines()
        .find_map(|line| {
            let line = line.trim();
            if !line.contains("schema(s) applied to") {
                return None;
            }
            line.split_whitespace().next()?.parse().ok()
        })
        .unwrap_or_else(|| panic!("schema apply did not say how many: {text}"))
}

const LIST_VERBS: &[&str] = &[
    "entries",
    "invoices",
    "orders",
    "runs",
    "sales",
    "moves",
    "accounts",
    "dealers",
    "directory",
    "quotes",
    "claims",
    "products",
    "partners",
    "events",
    "tills",
];

/// Lists worth asking with an empty context, in the order to try them.
/// `{module}.list` first, then the usual collection names, then the module's
/// own noun (`dealers.dealers`).
fn list_candidates(module: &str, names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<String>, name: String| {
        if names.iter().any(|known| known == &name) && !out.contains(&name) {
            out.push(name);
        }
    };
    push(&mut out, format!("{module}.list"));
    for verb in LIST_VERBS {
        push(&mut out, format!("{module}.{verb}"));
    }
    // `project.projects` is the list; `project.project` wants an id.
    push(&mut out, format!("{module}.{module}s"));
    push(&mut out, format!("{module}.{module}"));
    for name in names {
        let Some(verb) = name.split_once('.').map(|(_, verb)| verb) else {
            continue;
        };
        if verb.ends_with('s') {
            push(&mut out, name.clone());
        }
    }
    out
}

fn list_actions() -> BTreeMap<String, Vec<String>> {
    // Read from the built server's own list, so a module added on this build
    // is asked too. Parsing `admin actions` keeps this test off the crate's
    // private registry.
    let root = repo_root();
    let text = run_text(
        Command::new(head_binary(&root)).args(["admin", "actions"]),
        "admin actions",
    );
    let mut by_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in text.lines() {
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        let Some((module, _)) = name.split_once('.') else {
            continue;
        };
        by_module
            .entry(module.to_string())
            .or_default()
            .push(name.to_string());
    }
    by_module
        .into_iter()
        .filter_map(|(module, names)| {
            let candidates = list_candidates(&module, &names);
            (!candidates.is_empty()).then_some((module, candidates))
        })
        .collect()
}

/// What one answer means for the rehearsal. A module the workspace was never
/// granted says so. An action that wants an id is not this module's list, so
/// the next candidate is asked. Anything else, including a 500, is a break.
fn classify_list(status: u16, text: &str) -> ListHit {
    if status == 200 {
        return ListHit::Answered;
    }
    if status == 403 && text.contains("entitlement.not_enabled") {
        return ListHit::NotGranted;
    }
    // A 500 is the migration failing under a read. A 400 or a 404 is the
    // action answering that this empty context is not its list, or that the
    // desk is closed. Try the next candidate.
    if status >= 500 || text.contains("db.unexpected") {
        return ListHit::Broken;
    }
    ListHit::NeedsInput
}

enum ListHit {
    Answered,
    NotGranted,
    NeedsInput,
    Broken,
}

fn server_answers_lists(base: &str, token: &str) {
    let mut failed = Vec::new();
    for (module, actions) in list_actions() {
        let mut broken = None;
        let mut tried = Vec::new();
        let mut answered = false;
        for action in &actions {
            let body = json!({"surfaceId": "", "action": action, "context": {}}).to_string();
            let (status, text) = http(
                "POST",
                &format!("{base}/api/v1/action"),
                &[
                    ("content-type", "application/json"),
                    ("authorization", &format!("Bearer {token}")),
                ],
                Some(&body),
            );
            tried.push(format!("{action} -> {status}"));
            match classify_list(status, &text) {
                ListHit::Answered | ListHit::NotGranted => {
                    answered = true;
                    break;
                }
                ListHit::NeedsInput => continue,
                ListHit::Broken => {
                    broken = Some(format!("{module} {action} -> {status} {text}"));
                    break;
                }
            }
        }
        if let Some(broken) = broken {
            failed.push(broken);
        } else if !answered && tried.is_empty() {
            failed.push(format!("{module} had no list to ask"));
        }
    }
    assert!(
        failed.is_empty(),
        "a list did not answer:\n{}",
        failed.join("\n")
    );
}

#[test]
#[ignore = "needs the pinned SurrealDB server and the xlarge-server binary"]
fn two_schema_processes_finish_one_background_upgrade() {
    race_upgrade(false);
}

#[test]
#[ignore = "needs the pinned SurrealDB server and the xlarge-server binary"]
fn two_servers_starting_together_finish_one_background_upgrade() {
    race_upgrade(true);
}

fn race_upgrade(serve: bool) {
    let root = repo_root();
    let head = head_binary(&root);
    let files = root.join(if serve {
        "target/rehearsal-servers"
    } else {
        "target/rehearsal-index"
    });
    fs::create_dir_all(&files).expect("files");
    let port = free_port();
    let db = format!("ws://127.0.0.1:{port}");
    let _server = spawn_logged(
        Command::new(surreal_bin()).args([
            "start",
            "--user",
            "root",
            "--pass",
            DB_PASSWORD,
            "--bind",
            &format!("127.0.0.1:{port}"),
            "memory",
        ]),
        &files.join("surreal.log"),
    );
    wait_tcp(port, "surreal");
    run_inherit(
        xl_command(&head)
            .args(["--db", &db, "--files"])
            .arg(&files)
            .args(["admin", "tenant", "create", "--tenant", TENANT]),
        "create",
    );
    let sql = |statement| sql_ok(&surreal_sql(port, statement)).expect("sql").clone();
    let record = "SELECT version, fingerprint FROM _schema_version WHERE module = 'identity'";
    let expected = sql(record);
    assert_eq!(expected.as_array().expect("rows").len(), 1);
    // Make even identical fingerprint writes observable across processes.
    sql("DEFINE TABLE completed SCHEMALESS");
    sql("DEFINE FIELD stamp ON _index_fingerprint TYPE uuid VALUE rand::uuid()");
    sql("DEFINE EVENT count_build ON _index_fingerprint
        WHEN $after.id = _index_fingerprint:['audit','audit_action'] AND $after.shown != NONE
        THEN { CREATE completed; }");
    sql("REMOVE INDEX audit_action ON audit");
    sql("UPDATE _schema_version:identity SET fingerprint = NONE");
    let mut servers = Vec::new();
    if serve {
        let other = std::net::TcpListener::bind("127.0.0.1:0").expect("reserve the second port");
        let ports = [
            free_port(),
            other.local_addr().expect("reserved port").port(),
        ];
        drop(other);
        for port in ports {
            servers.push(spawn_logged(
                xl_command(&head)
                    .args(["--db", &db, "--files"])
                    .arg(&files)
                    .args(["serve", "--tenant", TENANT, "--port", &port.to_string()]),
                &files.join(format!("server-{port}.log")),
            ));
        }
        for port in ports {
            wait_tcp(port, "server");
        }
        let start = Instant::now();
        while sql(record) != expected {
            assert!(start.elapsed() < xlarge_platform::db::TEST_BUDGET);
            thread::sleep(Duration::from_millis(50));
        }
    } else {
        thread::scope(|scope| {
            let other = scope.spawn(|| schema_apply_output(&head, &db, &files));
            let here = schema_apply_output(&head, &db, &files);
            let both = here + &other.join().expect("second process");
            assert!(both.contains("Waiting for 1 background index"), "{both}");
        });
    }
    assert_eq!(sql("RETURN count(SELECT * FROM completed)"), 1);
    assert_eq!(sql(record), expected);
    assert_eq!(
        sql("INFO FOR INDEX audit_action ON audit")["building"]["status"],
        "ready"
    );
}

#[test]
#[ignore = "builds commit e6df71c0, fills a workspace and migrates it; not part of the fast suite"]
fn rehearsal_from_e6df71c0() {
    let root = repo_root();
    let head = head_binary(&root);
    assert!(
        head.is_file(),
        "build this tree first: cargo build -p xlarge-server --bin xlarge-server (looked at {})",
        head.display()
    );

    let home = root.join("target/rehearsal-198");
    let tree = home.join("e6df71c0");
    let old_target = home.join("old-target");
    let files = home.join("files");
    let store = home.join("db");
    fs::create_dir_all(&files).expect("files");
    // A failed run leaves the store. The next one starts empty, or tenant
    // create refuses a workspace that is already there.
    if store.exists() {
        fs::remove_dir_all(&store).expect("a clean store");
    }
    fs::create_dir_all(&store).expect("db");
    ensure_old_tree(&root, &tree);
    let old_bin = ensure_old_binary(&tree, &old_target);

    let surreal_port = free_port();
    let server_port = free_port();
    let db_url = format!("ws://127.0.0.1:{surreal_port}");
    let store_url = format!("surrealkv://{}", store.display());
    eprintln!("surreal on {surreal_port}, old server on {server_port}");
    let _surreal = spawn_logged(
        Command::new(surreal_bin()).args([
            "start",
            "--user",
            "root",
            "--pass",
            DB_PASSWORD,
            "--no-banner",
            "--log",
            "warn",
            "--bind",
            &format!("127.0.0.1:{surreal_port}"),
            &store_url,
        ]),
        &home.join("surreal.log"),
    );
    wait_tcp(surreal_port, "surreal");
    let ready = surreal_sql(surreal_port, "RETURN 1;");
    sql_ok(&ready).expect("surreal answers");

    let old_files = files.clone();
    run_inherit(
        xl_command(&old_bin)
            .args(["--db", &db_url, "--files"])
            .arg(&old_files)
            .args([
                "admin",
                "tenant",
                "create",
                "--tenant",
                TENANT,
                "--name",
                "Rehearsal",
                "--owner",
                OWNER,
                "--timezone",
                "Europe/Istanbul",
                "--base-currency",
                "TRY",
            ]),
        "tenant create",
    );
    for email in [OWNER, CLERK] {
        let mut command = xl_command(&old_bin);
        command
            .args(["--db", &db_url, "--files"])
            .arg(&old_files)
            .args(["admin", "user"]);
        if email == CLERK {
            run_inherit(
                xl_command(&old_bin)
                    .args(["--db", &db_url, "--files"])
                    .arg(&old_files)
                    .args([
                        "admin", "user", "invite", "--tenant", TENANT, "--email", CLERK, "--name",
                        "Ada", "--role", "operator",
                    ]),
                "invite",
            );
        }
        run_inherit(
            command.args([
                "password",
                "--tenant",
                TENANT,
                "--email",
                email,
                "--password",
                PASSWORD,
            ]),
            "password",
        );
    }

    // That commit holds the counter sale back unless the server says
    // `--pos on` (XLARGE_POS). A till is what the rehearsal writes.
    let _old_server = spawn_logged(
        xl_command(&old_bin)
            .args(["--db", &db_url, "--files"])
            .arg(&old_files)
            .args([
                "--pos",
                "on",
                "serve",
                "--tenant",
                TENANT,
                "--port",
                &server_port.to_string(),
            ]),
        &home.join("old-server.log"),
    );
    wait_tcp(server_port, "the old server");
    let base = format!("http://127.0.0.1:{server_port}");
    let start = Instant::now();
    // bounded: /health is polled for at most 90 seconds, then the test panics
    loop {
        let (status, _) = http("GET", &format!("{base}/health"), &[], None);
        if status == 200 {
            break;
        }
        if start.elapsed() > Duration::from_secs(90) {
            panic!("the old server's /health did not answer");
        }
        thread::sleep(Duration::from_millis(300));
    }
    let old = Old {
        token: sign_in(&base, OWNER),
        base: base.clone(),
    };
    let clerk = Old {
        token: sign_in(&base, CLERK),
        base: base.clone(),
    };
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    eprintln!("seeding through {COMMIT}");
    let trial_before = seed(&old, &clerk, surreal_port, &today);
    drop(_old_server);

    let before = snapshot(surreal_port);
    print_counts("before", &before);
    migrate_books(&db_url);
    let applied = schema_apply(&head, &db_url, &files);
    assert!(
        applied > 0,
        "the first apply changed nothing, so it measured nothing"
    );
    let after = snapshot(surreal_port);
    print_counts("after", &after);

    let mut issues = migration_issues(&before, &after);
    issues.extend(company_issues(&after));
    let business: BTreeSet<String> = before
        .tables
        .keys()
        .filter(|name| !name.starts_with('_'))
        .cloned()
        .collect();
    issues.extend(company_sql_issues(surreal_port, &business));
    assert!(issues.is_empty(), "migration:\n{}", issues.join("\n"));

    // The first command waits through the last version write.
    assert_eq!(schema_apply(&head, &db_url, &files), 0);
    let second = snapshot(surreal_port);
    let drift = identical_issues(&after, &second);
    assert!(drift.is_empty(), "not idempotent:\n{}", drift.join("\n"));

    let head_port = free_port();
    let _head_server = spawn_logged(
        xl_command(&head)
            .args(["--db", &db_url, "--files"])
            .arg(&files)
            .args([
                "--pos",
                "on",
                "serve",
                "--tenant",
                TENANT,
                "--port",
                &head_port.to_string(),
            ]),
        &home.join("head-server.log"),
    );
    wait_tcp(head_port, "this build");
    let head_base = format!("http://127.0.0.1:{head_port}");
    let start = Instant::now();
    // bounded: /health is polled for at most 90 seconds, then the test panics
    loop {
        let (status, _) = http("GET", &format!("{head_base}/health"), &[], None);
        if status == 200 {
            break;
        }
        if start.elapsed() > Duration::from_secs(90) {
            panic!("this build's /health did not answer");
        }
        thread::sleep(Duration::from_millis(300));
    }
    let token = sign_in(&head_base, OWNER);
    let body = json!({
        "surfaceId": "",
        "action": "accounting.trial_balance",
        "context": {"from": "2026-01-01", "to": today}
    })
    .to_string();
    let (status, text) = http(
        "POST",
        &format!("{head_base}/api/v1/action"),
        &[
            ("content-type", "application/json"),
            ("authorization", &format!("Bearer {token}")),
        ],
        Some(&body),
    );
    assert_eq!(status, 200, "trial balance: {text}");
    let trial_after: Value = serde_json::from_str(&text).expect("trial json");
    let books = trial_issues(&trial_before, &trial_after);
    assert!(books.is_empty(), "{}", books.join("\n"));
    server_answers_lists(&head_base, &token);
    eprintln!("rehearsal passed");
}

/// The company console carries invoice before partners, unlike the full server.
/// Use its mount and workspace-editor handle so their upgrade order is covered.
fn migrate_books(db_url: &str) {
    use xlarge_platform::db::{Credentials, Db, Level, TenantId};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let db = Db::connect_as(
            db_url,
            "yerly",
            Some(Credentials {
                username: "root".into(),
                password: DB_PASSWORD.into(),
                level: Level::Root,
            }),
        )
        .await
        .expect("connect");
        let handle = db
            .tenant(&TenantId::parse(TENANT).expect("tenant"))
            .await
            .expect("workspace handle");
        xlarge_platform::identity::migrate(&handle)
            .await
            .expect("identity");
        let mount = xlarge_door::mount![
            xlarge_module_expense,
            xlarge_module_partners,
            xlarge_module_currency,
            xlarge_module_tax,
            xlarge_module_accounting,
            xlarge_module_bank ;
            xlarge_module_invoice,
            xlarge_module_products,
            xlarge_module_sales,
            xlarge_module_uom
        ]
        .expect("mount");
        mount.migrate_all(&handle).await.expect("books");
    });
}
