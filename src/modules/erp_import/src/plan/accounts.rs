use std::collections::BTreeSet;

use xlarge_module_accounting::published::by_code as account_by_code;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::sheet::Table;

use super::{
    AccountDraft, CREATE, Headers, LEAVE, Part, REFUSE, SKIP, cell, done, fingerprint,
    fold_letters, remembered, truthy,
};

pub async fn accounts(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let code = headers.require(&["code"], "code")?;
    let name = headers
        .find(&["accountname"])
        .or_else(|| headers.find(&["name"]));
    if name.is_none() {
        return Err(AppError::new("erp_import.missing_header").on_field("name"));
    }
    let kind = headers.require(&["type"], "type")?;
    let deprecated = headers.find(&["deprecated"]);
    let mut part = Part {
        unmapped: headers.unmapped(
            "accounts",
            file,
            &["code", "accountname", "name", "type", "deprecated"],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let code_cell = cell(cells, code).to_ascii_uppercase();
        if code_cell.is_empty() {
            part.rows.push(done(
                "accounts",
                file,
                at,
                "",
                REFUSE,
                Some(("code", "field.required")),
                None,
            ));
            continue;
        }
        if !seen.insert(code_cell.clone()) {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("code", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        if !code_shape(&code_cell) {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("code", "accounting.bad_code")),
                None,
            ));
            continue;
        }
        if truthy(cell(cells, deprecated)) {
            part.accounts_skipped.insert(code_cell.clone());
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                SKIP,
                Some(("", "erp_import.deprecated")),
                None,
            ));
            continue;
        }
        let raw_type = cell(cells, kind).to_string();
        let mapped = account_kind(&raw_type);
        let kind = match mapped {
            Some("") => {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.off_balance")),
                    None,
                ));
                continue;
            }
            Some(kind) => kind,
            None => {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.unknown_type")),
                    None,
                ));
                continue;
            }
        };
        let theirs = cell(cells, name);
        let mark = fingerprint(&[("name", theirs), ("kind", kind)]);
        if let Some(stored) = remembered(handle, "account", &code_cell).await? {
            if stored == mark {
                note_account(&mut part, &code_cell, &raw_type);
                part.rows
                    .push(done("accounts", file, at, &code_cell, LEAVE, None, None));
            } else {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            continue;
        }
        if let Some(existing) = account_by_code(handle, &code_cell).await? {
            if existing.kind != kind {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.kind_disagrees")),
                    None,
                ));
                continue;
            }
            let other = (theirs != existing.name).then(|| theirs.to_string());
            note_account(&mut part, &code_cell, &raw_type);
            part.rows
                .push(done("accounts", file, at, &code_cell, LEAVE, None, other));
            continue;
        }
        if theirs.is_empty() {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        note_account(&mut part, &code_cell, &raw_type);
        part.rows
            .push(done("accounts", file, at, &code_cell, CREATE, None, None));
        part.accounts.push(AccountDraft {
            code: code_cell,
            name: theirs.to_string(),
            kind: kind.to_string(),
            fingerprint: mark,
        });
    }
    Ok(part)
}

fn note_account(part: &mut Part, code: &str, raw_type: &str) {
    part.accounts_ready.insert(code.to_string());
    let side = account_side(raw_type);
    if !side.is_empty() {
        part.sides.insert(code.to_string(), side.to_string());
    }
}

/// Three digits, then optional dot-segments of one to six letters or digits.
/// `120` and `120.01` pass. `131200` does not, and is not rewritten.
pub(crate) fn code_shape(code: &str) -> bool {
    let mut parts = code.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    first.len() == 3
        && first.chars().all(|c| c.is_ascii_digit())
        && parts.all(|part| {
            (1..=6).contains(&part.len())
                && part
                    .chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        })
}

/// `receivable`, `payable`, or nothing. Folding both into asset and
/// liability would make every liability demand a partner.
pub(crate) fn account_side(cell: &str) -> &'static str {
    match fold_letters(cell).as_str() {
        "receivable" | "assetreceivable" => "receivable",
        "payable" => "payable",
        _ => "",
    }
}

/// `""` is off-balance, which is refused rather than mapped.
fn account_kind(cell: &str) -> Option<&'static str> {
    match fold_letters(cell).as_str() {
        "receivable" | "bankandcash" | "currentassets" | "noncurrentassets" | "prepayments"
        | "fixedassets" | "assetreceivable" | "assetcurrent" => Some("asset"),
        "payable" | "creditcard" | "currentliabilities" | "noncurrentliabilities" => {
            Some("liability")
        }
        "equity" | "currentyearearnings" => Some("equity"),
        "income" | "otherincome" => Some("income"),
        "expense" | "expenses" | "depreciation" | "costofrevenue" => Some("expense"),
        "offbalancesheet" => Some(""),
        _ => None,
    }
}
