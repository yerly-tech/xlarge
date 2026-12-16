//! The opening entry from another ERP's trial balance (spec 164).
//!
//! One journal entry on the day the owner types. A receivable or a payable
//! line needs a partner. Where this load also has the invoices, those lines
//! must match the residuals, partner by partner, within 0.01. The entry
//! is all or nothing. Its idempotence key is the day.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use rust_decimal::Decimal;

use xlarge_module_accounting::published::{account_in_use, month_is_closed};
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::plan::{self, OpeningDraft, OpeningLineDraft, Part, PartnerMoney};
use crate::sheet::Table;

pub const DESCRIPTION: &str = "Opening from another ERP";

/// What the earlier files of this load already decided, for the opening check.
pub struct Books<'a> {
    pub base: &'a str,
    pub partners: &'a BTreeSet<String>,
    pub sides: &'a BTreeMap<String, String>,
    pub ready: &'a BTreeSet<String>,
    pub skipped: &'a BTreeSet<String>,
    pub residuals: &'a [PartnerMoney],
    pub bills: &'a [PartnerMoney],
    pub invoices_loaded: bool,
}

pub async fn plan(
    handle: &Handle,
    table: &Table,
    file: &str,
    day: &str,
    books: &Books<'_>,
) -> Result<Part> {
    let headers = plan::Headers::new(&table.headers);
    let code_col = headers.require(&["code"], "code")?;
    let debit_col = headers.require(&["debit"], "debit")?;
    let credit_col = headers.require(&["credit"], "credit")?;
    let partner_col = headers.require(&["partner"], "partner")?;
    let unmapped = headers.unmapped("opening", file, &["code", "debit", "credit", "partner"]);
    let day = day.trim();
    if day.is_empty() {
        return Ok(refuse(file, "", "day", "field.required", unmapped));
    }
    if NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err() {
        return Ok(refuse(file, "", "day", "erp_import.not_a_day", unmapped));
    }
    if month_is_closed(handle, &day[..7]).await? {
        return Ok(refuse(
            file,
            day,
            "day",
            "accounting.period_closed",
            unmapped,
        ));
    }

    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();
    for cells in &table.rows {
        let code = plan::cell(cells, code_col).to_ascii_uppercase();
        if code.is_empty() {
            return Ok(refuse(file, day, "code", "field.required", unmapped));
        }
        if !plan::code_shape(&code) {
            return Ok(refuse(file, day, "code", "accounting.bad_code", unmapped));
        }
        let partner = plan::cell(cells, partner_col);
        let key = format!("{code}|{partner}");
        if !seen.insert(key) {
            return Ok(refuse(
                file,
                day,
                "code",
                "erp_import.duplicate_row",
                unmapped,
            ));
        }
        let debit = match amount(plan::cell(cells, debit_col)) {
            Ok(value) => value,
            Err(code_name) => return Ok(refuse(file, day, "debit", code_name, unmapped)),
        };
        let credit = match amount(plan::cell(cells, credit_col)) {
            Ok(value) => value,
            Err(code_name) => return Ok(refuse(file, day, "credit", code_name, unmapped)),
        };
        if debit > Decimal::ZERO && credit > Decimal::ZERO || debit.is_zero() && credit.is_zero() {
            return Ok(refuse(
                file,
                day,
                "debit",
                "erp_import.opening_line",
                unmapped,
            ));
        }
        if books.skipped.contains(&code) {
            return Ok(refuse(file, day, "code", "erp_import.deprecated", unmapped));
        }
        let side = side_of(handle, &code, books.sides).await?;
        if !books.ready.contains(&code) && !account_in_use(handle, &code).await? {
            return Ok(refuse(
                file,
                day,
                "code",
                "erp_import.missing_account",
                unmapped,
            ));
        }
        let named = (!partner.is_empty()).then(|| partner.to_string());
        if needs_partner(&code, &side) && named.is_none() {
            return Ok(refuse(
                file,
                day,
                "partner",
                "erp_import.partner_required",
                unmapped,
            ));
        }
        if let Some(id) = &named
            && !partner_ready(handle, books.partners, id).await?
        {
            return Ok(refuse(
                file,
                day,
                "partner",
                "erp_import.missing_partner",
                unmapped,
            ));
        }
        lines.push(Line {
            code,
            partner: named,
            debit,
            credit,
            side,
        });
    }
    if lines.len() < 2 {
        return Ok(refuse(
            file,
            day,
            "lines",
            "accounting.entry_needs_two_lines",
            unmapped,
        ));
    }

    let places = xlarge_module_currency::published::by_code(handle, books.base)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2);
    let kurus = Decimal::new(1, places);
    let drafted = draft_lines(&lines, books.bills, kurus);
    let mark = fingerprint(&drafted);

    if let Some(stored) = plan::remembered(handle, "opening", day).await? {
        let outcome = if stored == mark {
            plan::LEAVE
        } else {
            plan::REFUSE
        };
        let why = (outcome == plan::REFUSE).then_some(("", "erp_import.disagrees"));
        let mut part = Part {
            unmapped,
            ..Part::default()
        };
        part.rows
            .push(plan::done("opening", file, 0, day, outcome, why, None));
        return Ok(part);
    }

    let mut part = Part {
        unmapped,
        ..Part::default()
    };
    if books.invoices_loaded {
        let receivable = net_by_partner(&lines, true);
        let payable = net_by_partner(&lines, false);
        differ(
            &mut part,
            file,
            &receivable,
            &sum_by_partner(books.residuals),
            kurus,
        );
        differ(
            &mut part,
            file,
            &payable,
            &sum_by_partner(books.bills),
            kurus,
        );
        if !part.rows.is_empty() {
            part.rows.push(plan::done(
                "opening",
                file,
                0,
                day,
                plan::REFUSE,
                Some(("", "erp_import.opening_diff")),
                None,
            ));
            return Ok(part);
        }
    }
    let debit: Decimal = lines.iter().map(|line| line.debit).sum();
    let credit: Decimal = lines.iter().map(|line| line.credit).sum();
    if debit != credit {
        return Ok(refuse(
            file,
            day,
            "lines",
            "accounting.unbalanced",
            part.unmapped,
        ));
    }
    part.rows.push(plan::done(
        "opening",
        file,
        0,
        day,
        plan::CREATE,
        None,
        None,
    ));
    part.opening = Some(OpeningDraft {
        day: day.to_string(),
        lines: drafted,
        fingerprint: mark,
    });
    Ok(part)
}

struct Line {
    code: String,
    partner: Option<String>,
    debit: Decimal,
    credit: Decimal,
    side: String,
}

fn draft_lines(lines: &[Line], bills: &[PartnerMoney], kurus: Decimal) -> Vec<OpeningLineDraft> {
    lines
        .iter()
        .map(|line| {
            let amount = line.credit - line.debit;
            let note = if is_payable(&line.code, &line.side) {
                note_for(
                    line.partner.as_deref().unwrap_or(""),
                    amount.abs(),
                    bills,
                    kurus,
                )
            } else {
                None
            };
            OpeningLineDraft {
                code: line.code.clone(),
                partner: line.partner.clone(),
                debit: line.debit,
                credit: line.credit,
                note,
            }
        })
        .collect()
}

fn note_for(
    partner: &str,
    amount: Decimal,
    bills: &[PartnerMoney],
    kurus: Decimal,
) -> Option<String> {
    if partner.is_empty() {
        return None;
    }
    let mut numbers: Vec<&str> = bills
        .iter()
        .filter(|bill| bill.partner == partner && (bill.amount - amount).abs() <= kurus)
        .map(|bill| bill.number.as_str())
        .collect();
    if numbers.is_empty() {
        return None;
    }
    numbers.sort_unstable();
    numbers.dedup();
    Some(numbers.join(", "))
}

fn differ(
    part: &mut Part,
    file: &str,
    lines: &BTreeMap<String, Decimal>,
    open: &BTreeMap<String, Decimal>,
    kurus: Decimal,
) {
    let mut partners: BTreeSet<&str> = lines.keys().map(String::as_str).collect();
    partners.extend(open.keys().map(String::as_str));
    for partner in partners {
        let line = lines.get(partner).copied().unwrap_or_default();
        let owed = open.get(partner).copied().unwrap_or_default();
        if (line - owed).abs() <= kurus {
            continue;
        }
        part.rows.push(plan::done(
            "opening",
            file,
            0,
            partner,
            plan::REFUSE,
            Some(("partner", "erp_import.opening_diff")),
            Some(format!("{}|{}", owed.normalize(), line.normalize())),
        ));
    }
}

fn net_by_partner(lines: &[Line], receivable: bool) -> BTreeMap<String, Decimal> {
    let mut sums = BTreeMap::new();
    for line in lines {
        let keep = if receivable {
            is_receivable(&line.code, &line.side)
        } else {
            is_payable(&line.code, &line.side)
        };
        let Some(partner) = &line.partner else {
            continue;
        };
        if !keep {
            continue;
        }
        let net = if receivable {
            line.debit - line.credit
        } else {
            line.credit - line.debit
        };
        *sums.entry(partner.clone()).or_insert(Decimal::ZERO) += net;
    }
    sums
}

fn sum_by_partner(rows: &[PartnerMoney]) -> BTreeMap<String, Decimal> {
    let mut sums = BTreeMap::new();
    for row in rows {
        *sums.entry(row.partner.clone()).or_insert(Decimal::ZERO) += row.amount;
    }
    sums
}

fn is_receivable(code: &str, side: &str) -> bool {
    side == "receivable" || side.is_empty() && code == "120"
}

fn is_payable(code: &str, side: &str) -> bool {
    side == "payable" || side.is_empty() && code == "320"
}

fn needs_partner(code: &str, side: &str) -> bool {
    is_receivable(code, side) || is_payable(code, side)
}

fn fingerprint(lines: &[OpeningLineDraft]) -> String {
    let mut rows: Vec<String> = lines
        .iter()
        .map(|line| {
            format!(
                "{}|{}|{}|{}|{}",
                line.code,
                line.partner.as_deref().unwrap_or(""),
                line.debit.normalize(),
                line.credit.normalize(),
                line.note.as_deref().unwrap_or("")
            )
        })
        .collect();
    rows.sort();
    plan::fingerprint(&[("lines", &rows.join("\n"))])
}

fn amount(cell: &str) -> std::result::Result<Decimal, &'static str> {
    if cell.is_empty() {
        return Ok(Decimal::ZERO);
    }
    if cell.contains('(') || cell.contains(')') || cell.starts_with('-') {
        return Err("erp_import.negative");
    }
    Decimal::from_str_exact(cell).map_err(|_| "erp_import.not_a_number")
}

async fn side_of(
    handle: &Handle,
    code: &str,
    from_file: &BTreeMap<String, String>,
) -> Result<String> {
    if let Some(side) = from_file.get(code) {
        return Ok(side.clone());
    }
    Ok(plan::linked(handle, "account_side", code)
        .await?
        .unwrap_or_default())
}

async fn partner_ready(handle: &Handle, partners: &BTreeSet<String>, id: &str) -> Result<bool> {
    if partners.contains(id) {
        return Ok(true);
    }
    Ok(plan::linked(handle, "partner", id).await?.is_some())
}

fn refuse(file: &str, day: &str, field: &str, code: &str, unmapped: Vec<plan::Unmapped>) -> Part {
    let mut part = Part {
        unmapped,
        ..Part::default()
    };
    part.rows.push(plan::done(
        "opening",
        file,
        0,
        day,
        plan::REFUSE,
        Some((field, code)),
        None,
    ));
    part
}
