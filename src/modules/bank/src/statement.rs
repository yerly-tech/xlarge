//! A bank statement read from a file (spec 178): CSV, CAMT.053 or MT940.
//!
//! The lines are the same rows a person would type. An amount is a decimal
//! read from the text, then half-up at the account currency's places — the
//! platform's rounding, so a minor unit is whole. A file loaded again adds
//! nothing that was already recorded.
//!
//! Many banks write the same words in every line's reference (`NONREF`,
//! noughts, nines). Such a filler is no reference: the line is told by its
//! day, its amount, its text and its place among the equal lines of the file.
//!
//! An MT940 file gives the balance before and after its lines. They have to
//! add up, or nothing of the file is taken.

use std::collections::HashMap;

use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::import::fold;
use xlarge_platform::money::Rounding;

use crate::banking::{self, tidy};
use crate::model::{Line, NewLine};

const MAX_LINES: usize = 5_000;

/// One line as the file wrote it, before rounding to the currency's places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLine {
    pub day: String,
    /// `in` or `out`.
    pub direction: String,
    /// Above nought.
    pub amount: Decimal,
    pub description: String,
    pub counterparty: Option<String>,
    pub balance: Option<Decimal>,
    /// The bank's own reference, when the file gives one.
    pub bank_id: Option<String>,
    /// What stood in the reference's place and is none. A line loaded before
    /// fillers were known carries it as its id.
    pub filler: Option<String>,
}

/// What a statement file says: the account it names, when it names one, and
/// its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedStatement {
    pub iban: Option<String>,
    pub lines: Vec<ParsedLine>,
}

/// How many lines a file added, and how many were already recorded.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub added: i64,
    pub skipped: i64,
    pub lines: Vec<Line>,
}

/// Read a statement. `format` is `csv`, `camt.053` or `mt940`.
pub fn parse(format: &str, text: &str) -> Result<ParsedStatement> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(AppError::new("bank.statement_empty"));
    }
    // A dot in the format name (`camt.053`) is not a word break for fold.
    let format = fold(format).replace('.', "");
    match format.as_str() {
        "csv" => parse_csv(text),
        "camt053" | "camt" => parse_camt(text),
        "mt940" => parse_mt940(text),
        _ => Err(AppError::new("bank.statement_format").on_field("format")),
    }
}

/// Load a file onto one account. A line already recorded is skipped. Nothing
/// is written when the file names a different account, or a line cannot be
/// read.
pub async fn import(ctx: &Ctx, account: &str, format: &str, text: &str) -> Result<ImportResult> {
    let parsed = parse(format, text)?;
    if parsed.lines.is_empty() {
        return Err(AppError::new("bank.statement_empty"));
    }
    if parsed.lines.len() > MAX_LINES {
        return Err(AppError::new("bank.statement_too_long").with("max", MAX_LINES.to_string()));
    }
    let found = banking::account_named(ctx.handle(), account).await?;
    if let Some(iban) = &parsed.iban {
        let file_iban = banking::iban_of(iban).map_err(|_| {
            AppError::new("bank.statement_account")
                .with("iban", iban.as_str())
                .on_field("account")
        })?;
        if file_iban != found.iban {
            return Err(AppError::new("bank.statement_account")
                .with("iban", file_iban)
                .on_field("account"));
        }
    }
    let places = places(ctx.handle(), &found.currency).await?;
    let rows = rounded(&parsed.lines, places, &found.iban)?;
    let mut added = Vec::new();
    let mut skipped = 0_i64;
    for row in rows {
        match add_once(ctx, &found.id, row).await? {
            Some(line) => added.push(line),
            None => skipped += 1,
        }
    }
    let count = i64::try_from(added.len()).unwrap_or(i64::MAX);
    Ok(ImportResult {
        added: count,
        skipped,
        lines: added,
    })
}

pub(crate) async fn places(handle: &xlarge_platform::db::Handle, currency: &str) -> Result<u32> {
    Ok(xlarge_module_currency::published::by_code(handle, currency)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2))
}

/// A line ready to write, and the names it may already be recorded under.
struct Row {
    line: NewLine,
    /// The bank's reference, when it is this line's alone in the file.
    reference: Option<String>,
    /// The id worked out from the line itself. None where there is no
    /// reference and the running balance tells the line apart
    /// (`banking::add_line`).
    worked_out: Option<String>,
    /// The filler in the reference's place, on the first of equal lines.
    filler: Option<String>,
}

impl Row {
    /// The recorded line is this one: the same day, direction and amount.
    fn is(&self, recorded: &banking::Recorded) -> bool {
        recorded.day == self.line.day
            && Some(&recorded.direction) == self.line.direction.as_ref()
            && recorded.amount == self.line.amount
    }
}

/// Write a line, or nothing when it is already recorded.
///
/// A reference recorded for another day or another amount was not this line's:
/// the bank writes one constant for all, and the line is told by itself.
async fn add_once(ctx: &Ctx, account: &str, row: Row) -> Result<Option<Line>> {
    let handle = ctx.handle();
    if let Some(filler) = &row.filler
        && let Some(recorded) = banking::recorded(handle, account, filler).await?
        && row.is(&recorded)
        && Some(&recorded.description) == row.line.description.as_ref()
    {
        return Ok(None);
    }
    let mut bank_id = row.worked_out.clone();
    if let Some(reference) = &row.reference {
        match banking::recorded(handle, account, reference).await? {
            Some(recorded) if row.is(&recorded) => return Ok(None),
            Some(_) => {}
            None => {
                // In an earlier file the same reference stood on several lines.
                if let Some(worked_out) = &row.worked_out
                    && banking::recorded(handle, account, worked_out)
                        .await?
                        .is_some()
                {
                    return Ok(None);
                }
                bank_id = Some(reference.clone());
            }
        }
    }
    match banking::add_line(
        ctx,
        NewLine {
            bank_id,
            ..row.line
        },
    )
    .await
    {
        Ok(line) => Ok(Some(line)),
        Err(err) if err.code == "bank.line_recorded" => Ok(None),
        Err(err) => Err(err),
    }
}

fn rounded(lines: &[ParsedLine], places: u32, account: &str) -> Result<Vec<Row>> {
    let mut times: HashMap<&str, usize> = HashMap::new();
    for id in lines.iter().filter_map(|line| line.bank_id.as_deref()) {
        *times.entry(id).or_default() += 1;
    }
    let mut equal: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(lines.len());
    for (at, line) in lines.iter().enumerate() {
        let amount = Rounding::HalfUp.apply(line.amount, places);
        if amount <= Decimal::ZERO {
            return Err(line_error(at));
        }
        let balance = line
            .balance
            .map(|balance| Rounding::HalfUp.apply(balance, places));
        let mut key = line_key(line, &amount, balance);
        if let Some(id) = &line.bank_id {
            key = format!("{key}|{id}");
        }
        let nth = equal.entry(key.clone()).or_default();
        let first = *nth == 0;
        // Equal lines with one running balance are one line written twice.
        let place = if balance.is_some() { 0 } else { *nth };
        let digest = hex::encode(Sha256::digest(format!("{key}|{place}").as_bytes()));
        *nth += 1;
        let repeats = line
            .bank_id
            .as_deref()
            .is_some_and(|id| times.get(id).is_some_and(|times| *times > 1));
        let (reference, filler) = if repeats {
            (None, line.bank_id.clone())
        } else {
            (line.bank_id.clone(), line.filler.clone())
        };
        out.push(Row {
            line: NewLine {
                account: account.to_string(),
                bank_id: None,
                day: line.day.clone(),
                amount,
                direction: Some(line.direction.clone()),
                description: Some(line.description.clone()),
                counterparty: line.counterparty.clone(),
                balance,
            },
            reference,
            worked_out: (balance.is_none() || line.bank_id.is_some())
                .then(|| format!("stmt-{}", &digest[..16])),
            filler: filler.filter(|_| first),
        });
    }
    Ok(out)
}

/// What a line without a reference of its own is told by. Lines already
/// recorded carry its digest, so its shape does not change.
fn line_key(line: &ParsedLine, amount: &Decimal, balance: Option<Decimal>) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        line.day,
        line.direction,
        amount.normalize(),
        fold(&line.description),
        fold(line.counterparty.as_deref().unwrap_or("")),
        balance
            .map(|balance| balance.normalize().to_string())
            .unwrap_or_default()
    )
}

/// What a bank writes when it has no reference to give: the standard's own
/// words, noughts, or one digit over and over.
fn is_filler(reference: &str) -> bool {
    let bare: String = reference
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    let mut digits = bare.chars();
    let Some(first) = digits.next() else {
        // Only marks, such as a dash. Other alphabets are words.
        return reference.is_ascii();
    };
    matches!(bare.as_str(), "NONREF" | "NOTPROVIDED")
        || bare == "0"
        || (first.is_ascii_digit() && bare.len() > 1 && digits.all(|digit| digit == first))
}

/// A reference as the file gave it: the line's own, or a filler.
fn told_apart(reference: Option<String>) -> (Option<String>, Option<String>) {
    match tidy(reference) {
        Some(id) if is_filler(&id) => (None, Some(id)),
        id => (id, None),
    }
}

fn line_error(at: usize) -> AppError {
    AppError::new("bank.statement_line")
        .with("line", (at + 1).to_string())
        .on_field("text")
}

fn parse_csv(text: &str) -> Result<ParsedStatement> {
    let sep = if text.lines().next().unwrap_or("").matches(';').count()
        > text.lines().next().unwrap_or("").matches(',').count()
    {
        ';'
    } else {
        ','
    };
    let mut rows = text.lines().filter(|line| !line.trim().is_empty());
    let header = rows
        .next()
        .ok_or_else(|| AppError::new("bank.statement_empty"))?;
    let columns: Vec<Option<&'static str>> = split_row(header, sep)
        .iter()
        .map(|cell| csv_column(cell))
        .collect();
    if !columns.contains(&Some("day")) || !columns.contains(&Some("amount")) {
        return Err(line_error(0));
    }
    let mut lines = Vec::new();
    for (at, row) in rows.enumerate() {
        let cells = split_row(row, sep);
        let mut day = None;
        let mut amount = None;
        let mut direction = None;
        let mut description = String::new();
        let mut counterparty = None;
        let mut balance = None;
        let mut bank_id = None;
        for (index, cell) in cells.iter().enumerate() {
            let Some(column) = columns.get(index).copied().flatten() else {
                continue;
            };
            let cell = cell.trim();
            if cell.is_empty() {
                continue;
            }
            match column {
                "day" => day = Some(day_text(cell).map_err(|()| line_error(at + 1))?),
                "amount" => amount = Some(money_text(cell).map_err(|()| line_error(at + 1))?),
                "direction" => direction = Some(cell.to_string()),
                "description" => description = clip(cell, 500),
                "counterparty" => counterparty = Some(clip(cell, 200)),
                "balance" => balance = Some(money_text(cell).map_err(|()| line_error(at + 1))?),
                "id" => bank_id = Some(clip(cell, 80)),
                _ => {}
            }
        }
        let (Some(day), Some(amount)) = (day, amount) else {
            return Err(line_error(at + 1));
        };
        lines.push(signed_line(
            day,
            amount,
            direction.as_deref(),
            description,
            counterparty,
            balance,
            bank_id,
        )?);
    }
    Ok(ParsedStatement { iban: None, lines })
}

fn csv_column(header: &str) -> Option<&'static str> {
    match fold(header).as_str() {
        "day" | "date" | "bookingdate" | "tarih" | "datum" => Some("day"),
        "amount" | "amt" | "tutar" | "betrag" => Some("amount"),
        // turkish-on-purpose: the column names a Turkish bank writes in its file
        // fold turns `ı` into `i` and leaves `ç`, so `açıklama` arrives as `açiklama`.
        "description" | "desc" | "narrative" | "aciklama" | "açıklama" | "açiklama"
        | "beschreibung" | "text" => Some("description"),
        "counterparty" | "partner" | "name" | "cari" | "gegenpartei" => Some("counterparty"),
        "balance" | "bakiye" | "saldo" => Some("balance"),
        "id" | "reference" | "ref" | "bankid" => Some("id"),
        "direction" | "yon" | "yön" | "dc" => Some("direction"),
        _ => None,
    }
}

fn split_row(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    for ch in line.chars() {
        match ch {
            '"' => quoted = !quoted,
            c if c == sep && !quoted => {
                out.push(std::mem::take(&mut cell));
            }
            c => cell.push(c),
        }
    }
    out.push(cell);
    out
}

fn parse_camt(text: &str) -> Result<ParsedStatement> {
    let root =
        xml_tree(text).map_err(|_| AppError::new("bank.statement_format").on_field("text"))?;
    let bare = strip_named(&root, "ntry");
    let iban =
        first_text(&bare, "iban").map(|iban| iban.chars().filter(|c| !c.is_whitespace()).collect());
    let mut lines = Vec::new();
    for entry in named(&root, "ntry") {
        let amount_node = named(entry, "amt")
            .into_iter()
            .next()
            .ok_or_else(|| line_error(lines.len()))?;
        let amount = money_text(amount_node.text.trim()).map_err(|()| line_error(lines.len()))?;
        let mark = first_text(entry, "cdtdbtind").unwrap_or_default();
        let day = child_text(entry, "bookgdt", "dt")
            .or_else(|| child_text(entry, "valdt", "dt"))
            .or_else(|| first_text(entry, "dt"))
            .ok_or_else(|| line_error(lines.len()))?;
        let day = day_text(day.trim()).map_err(|()| line_error(lines.len()))?;
        let description = named(entry, "ustrd")
            .into_iter()
            .map(|node| node.text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let description = if description.is_empty() {
            first_text(entry, "addtlntryinf").unwrap_or_default()
        } else {
            description
        };
        let own = |name: &str| first_text(entry, name).map(|id| clip(&id, 80));
        let (bank_id, filler) = match told_apart(own("acctsvcrref")) {
            (None, filler) => {
                let (other, second) = told_apart(own("ntryref"));
                (other, filler.or(second))
            }
            own => own,
        };
        let credit = fold(&mark) == "crdt";
        let counterparty = if credit {
            child_text(entry, "dbtr", "nm")
        } else {
            child_text(entry, "cdtr", "nm")
        };
        lines.push(ParsedLine {
            day,
            direction: if credit { "in" } else { "out" }.to_string(),
            amount: amount.abs(),
            description: clip(&description, 500),
            counterparty: counterparty.map(|name| clip(name.trim(), 200)),
            balance: None,
            bank_id,
            filler,
        });
        if lines
            .last()
            .is_some_and(|line| line.amount <= Decimal::ZERO)
        {
            return Err(line_error(lines.len() - 1));
        }
    }
    Ok(ParsedStatement { iban, lines })
}

fn parse_mt940(text: &str) -> Result<ParsedStatement> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some((tag, value)) = mt_tag(line) {
            fields.push((tag.to_string(), value.to_string()));
        } else if let Some((tag, value)) = fields.last_mut() {
            // A `:61:` has the bank's own words on its second line; anywhere
            // else a new line only wraps the text.
            value.push(if tag == "61" { '\n' } else { ' ' });
            value.push_str(line.trim());
        }
    }
    if fields.is_empty() {
        return Err(AppError::new("bank.statement_format").on_field("text"));
    }
    let iban = fields
        .iter()
        .find(|(tag, _)| tag == "25")
        .and_then(|(_, value)| {
            let compact: String = value
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            banking::iban_of(&compact).ok()
        });
    let mut lines = Vec::new();
    let mut at = 0;
    while at < fields.len() {
        if fields[at].0 != "61" {
            at += 1;
            continue;
        }
        let narrative = fields
            .get(at + 1)
            .filter(|(tag, _)| tag == "86")
            .map(|(_, value)| value.clone());
        let line =
            mt_line(&fields[at].1, narrative.as_deref()).map_err(|()| line_error(lines.len()))?;
        if narrative.is_some() {
            at += 2;
        } else {
            at += 1;
        }
        lines.push(line);
    }
    adds_up(&fields, &lines)?;
    Ok(ParsedStatement { iban, lines })
}

/// What a `:60x:` or `:62x:` says: below nought when the account owes.
struct Balance {
    amount: Decimal,
    currency: String,
}

/// `C261101TRY100,00`: the side, the day, the currency and the amount.
fn mt_balance(value: &str) -> Option<Balance> {
    let value = value.split_whitespace().next()?;
    let (side, rest) = value.split_at_checked(1)?;
    let (day, rest) = rest.split_at_checked(6)?;
    let (currency, amount) = rest.split_at_checked(3)?;
    mt_day(day).ok()?;
    if !currency.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let amount = money_text(amount).ok()?;
    let amount = match side {
        "C" => amount,
        "D" => -amount,
        _ => return None,
    };
    Some(Balance {
        amount,
        currency: currency.to_string(),
    })
}

/// Each statement of the file, and each page of one in pages, opens with a
/// balance its lines carry to the closing one. Where they do not, a line is
/// missing or was read wrongly, and the whole file is refused. A file that
/// gives no opening balance is taken as it is: there is nothing to add up.
fn adds_up(fields: &[(String, String)], lines: &[ParsedLine]) -> Result<()> {
    let refused = |code: &str, statement: &str| {
        AppError::new(code)
            .with("statement", statement)
            .on_field("text")
    };
    let mut lines = lines.iter().enumerate();
    let (mut account, mut statement) = ("", "");
    // The opening balance, and what the lines have brought it to.
    let mut open: Option<(Balance, Decimal)> = None;
    // The account and closing balance of a page that goes on in the next one.
    let mut page: Option<(&str, Decimal)> = None;
    for (tag, value) in fields {
        match tag.as_str() {
            "20" | "60F" | "60M" if open.is_some() => {
                return Err(refused("bank.statement_cut_short", statement));
            }
            "20" | "28" | "28C" => statement = value.trim(),
            "25" => account = value.trim(),
            "61" => {
                let Some((at, line)) = lines.next() else {
                    continue;
                };
                if let Some((_, reached)) = &mut open {
                    let moved = if line.direction == "in" {
                        line.amount
                    } else {
                        -line.amount
                    };
                    *reached = reached.checked_add(moved).ok_or_else(|| line_error(at))?;
                }
            }
            "60F" | "60M" | "62F" | "62M" => {
                let balance = mt_balance(value).ok_or_else(|| {
                    refused("bank.statement_balance", statement).with("balance", value.trim())
                })?;
                let shown = |amount: Decimal| format!("{amount} {}", balance.currency);
                if tag.starts_with("60") {
                    if tag == "60M"
                        && let Some((of, closing)) = page.take()
                        && of == account
                        && closing != balance.amount
                    {
                        return Err(refused("bank.statement_page_missing", statement)
                            .with("opening", shown(balance.amount))
                            .with("closing", shown(closing))
                            .with("difference", shown((balance.amount - closing).abs())));
                    }
                    let reached = balance.amount;
                    open = Some((balance, reached));
                    continue;
                }
                if let Some((opening, reached)) = open.take()
                    && reached != balance.amount
                {
                    return Err(refused("bank.statement_does_not_add_up", statement)
                        .with("opening", shown(opening.amount))
                        .with("reached", shown(reached))
                        .with("closing", shown(balance.amount))
                        .with("difference", shown((balance.amount - reached).abs())));
                }
                page = (tag == "62M").then_some((account, balance.amount));
            }
            _ => {}
        }
    }
    if open.is_some() {
        return Err(refused("bank.statement_cut_short", statement));
    }
    Ok(())
}

fn mt_tag(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix(':')?;
    let end = rest.find(':')?;
    let tag = &rest[..end];
    if (2..=3).contains(&tag.len()) && tag.chars().next()?.is_ascii_digit() {
        Some((tag, &rest[end + 1..]))
    } else {
        None
    }
}

fn mt_line(value: &str, narrative: Option<&str>) -> std::result::Result<ParsedLine, ()> {
    let (value, more) = value.trim().split_once('\n').unwrap_or((value.trim(), ""));
    let more = more.replace('\n', " ");
    let (day, mut rest) = value.split_at_checked(6).ok_or(())?;
    let day = mt_day(day)?;
    if rest.len() >= 4 && rest.as_bytes()[..4].iter().all(|b| b.is_ascii_digit()) {
        rest = &rest[4..];
    }
    let (credit, rest) = if let Some(rest) = rest.strip_prefix("RC") {
        (false, rest)
    } else if let Some(rest) = rest.strip_prefix("RD") {
        (true, rest)
    } else if let Some(rest) = rest.strip_prefix('C') {
        (true, rest)
    } else if let Some(rest) = rest.strip_prefix('D') {
        (false, rest)
    } else {
        return Err(());
    };
    let rest = match rest.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => &rest[c.len_utf8()..],
        _ => rest,
    };
    let amount_end = rest
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let amount = money_text(&rest[..amount_end])?.abs();
    if amount <= Decimal::ZERO {
        return Err(());
    }
    let after = rest[amount_end..].trim();
    let (reference, bank_ref) = after.split_once("//").unwrap_or((after, ""));
    let reference = reference.get(4..).unwrap_or(reference).trim();
    // The bank's own reference before the customer's, and a real one before a
    // filler. The words of the second line stay with it, as they always have.
    let whole = |id: &str| clip(format!("{id} {more}").trim(), 80);
    let given = [bank_ref.trim(), reference]
        .into_iter()
        .filter(|id| !id.is_empty());
    let bank_id = given.clone().find(|id| !is_filler(id)).map(whole);
    let filler = given.clone().find(|id| is_filler(id)).map(whole);
    let narrative = narrative.map(str::trim).filter(|text| !text.is_empty());
    let description = match narrative {
        Some(text) => text.to_string(),
        None => format!("{reference} {more}"),
    };
    Ok(ParsedLine {
        day,
        direction: if credit { "in" } else { "out" }.to_string(),
        amount,
        description: clip(&description, 500),
        counterparty: None,
        balance: None,
        bank_id,
        filler,
    })
}

fn mt_day(yymmdd: &str) -> std::result::Result<String, ()> {
    if yymmdd.len() != 6 || !yymmdd.chars().all(|c| c.is_ascii_digit()) {
        return Err(());
    }
    let year: i32 = yymmdd[..2].parse().map_err(|_| ())?;
    let year = if year >= 70 { 1900 + year } else { 2000 + year };
    let month: u32 = yymmdd[2..4].parse().map_err(|_| ())?;
    let day: u32 = yymmdd[4..6].parse().map_err(|_| ())?;
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day).ok_or(())?;
    Ok(date.to_string())
}

fn signed_line(
    day: String,
    amount: Decimal,
    direction: Option<&str>,
    description: String,
    counterparty: Option<String>,
    balance: Option<Decimal>,
    bank_id: Option<String>,
) -> Result<ParsedLine> {
    let direction = match direction.map(fold).as_deref() {
        // turkish-on-purpose: the words a Turkish bank writes for in and out
        Some("in" | "credit" | "c" | "crdt" | "giris" | "giriş" | "alacak") => "in",
        Some("out" | "debit" | "d" | "dbit" | "cikis" | "çıkış" | "borc" | "borç") => "out",
        Some(_) => return Err(AppError::new("bank.no_such_direction").on_field("direction")),
        None if amount < Decimal::ZERO => "out",
        None => "in",
    };
    let (bank_id, filler) = told_apart(bank_id);
    Ok(ParsedLine {
        day,
        direction: direction.to_string(),
        amount: amount.abs(),
        description,
        counterparty: counterparty.filter(|text| !text.is_empty()),
        balance,
        bank_id,
        filler,
    })
}

fn money_text(raw: &str) -> std::result::Result<Decimal, ()> {
    let mut text = raw.trim().replace(['\u{00a0}', ' '], "");
    let mut negative = false;
    if text.starts_with('(') && text.ends_with(')') && text.len() >= 2 {
        negative = true;
        text = text[1..text.len() - 1].to_string();
    }
    if let Some(stripped) = text.strip_suffix('-') {
        negative = true;
        text = stripped.to_string();
    }
    if let Some(stripped) = text.strip_prefix('+') {
        text = stripped.to_string();
    }
    if let Some(stripped) = text.strip_prefix('-') {
        negative = true;
        text = stripped.to_string();
    }
    let digits: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .collect();
    if digits.is_empty() {
        return Err(());
    }
    let decimal = match (digits.rfind(','), digits.rfind('.')) {
        (Some(comma), Some(dot)) if comma > dot => digits.replace('.', "").replace(',', "."),
        (Some(_), Some(_)) => digits.replace(',', ""),
        (Some(_), None) => digits.replace(',', "."),
        _ => digits,
    };
    let mut amount: Decimal = decimal.parse().map_err(|_| ())?;
    if negative {
        amount = -amount;
    }
    Ok(amount)
}

fn day_text(raw: &str) -> std::result::Result<String, ()> {
    let raw = raw.trim();
    let parsed = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .or_else(|_| chrono::NaiveDate::parse_from_str(raw, "%d.%m.%Y"))
        .or_else(|_| chrono::NaiveDate::parse_from_str(raw, "%d/%m/%Y"))
        .or_else(|_| chrono::NaiveDate::parse_from_str(raw, "%Y%m%d"));
    parsed.map(|day| day.to_string()).map_err(|_| ())
}

fn clip(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

// ─────────────────────────── a small XML reader ───────────────────────────
//
// CAMT.053 is namespaced. Only the local names matter, and a statement is
// not a document this needs a parser crate for.

struct Xml {
    name: String,
    text: String,
    children: Vec<Xml>,
}

fn xml_tree(text: &str) -> std::result::Result<Xml, ()> {
    let mut rest = text;
    skip_prolog(&mut rest);
    xml_node(&mut rest)
}

fn skip_prolog(rest: &mut &str) {
    loop {
        let trimmed = rest.trim_start();
        *rest = trimmed;
        if let Some(stripped) = trimmed.strip_prefix("<?") {
            let Some(end) = stripped.find("?>") else {
                return;
            };
            *rest = &stripped[end + 2..];
            continue;
        }
        if let Some(stripped) = trimmed.strip_prefix("<!--") {
            let Some(end) = stripped.find("-->") else {
                return;
            };
            *rest = &stripped[end + 3..];
            continue;
        }
        break;
    }
}

fn xml_node(rest: &mut &str) -> std::result::Result<Xml, ()> {
    skip_prolog(rest);
    let Some(stripped) = rest.strip_prefix('<') else {
        return Err(());
    };
    if stripped.starts_with('/') {
        return Err(());
    }
    let (name_raw, after_name) = take_name(stripped)?;
    let name = name_raw.rsplit(':').next().unwrap_or(name_raw).to_string();
    let (empty, mut body) = take_attrs_end(after_name)?;
    if empty {
        *rest = body;
        return Ok(Xml {
            name,
            text: String::new(),
            children: Vec::new(),
        });
    }
    let mut children = Vec::new();
    let mut text = String::new();
    loop {
        body = body.trim_start();
        if let Some(stripped) = body.strip_prefix("</") {
            let close = stripped.trim_start();
            let (close_name, after) = take_name(close)?;
            let close_name = close_name.rsplit(':').next().unwrap_or(close_name);
            if !close_name.eq_ignore_ascii_case(&name) {
                return Err(());
            }
            let after = after.trim_start();
            let Some(stripped) = after.strip_prefix('>') else {
                return Err(());
            };
            *rest = stripped;
            return Ok(Xml {
                name,
                text: text.trim().to_string(),
                children,
            });
        }
        if body.starts_with('<') {
            children.push(xml_node(&mut body)?);
        } else if body.is_empty() {
            return Err(());
        } else {
            let end = body.find('<').unwrap_or(body.len());
            text.push_str(&body[..end]);
            body = &body[end..];
        }
    }
}

fn take_name(text: &str) -> std::result::Result<(&str, &str), ()> {
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric() && c != ':' && c != '_' && c != '-')
        .unwrap_or(text.len());
    if end == 0 {
        return Err(());
    }
    Ok((&text[..end], &text[end..]))
}

fn take_attrs_end(text: &str) -> std::result::Result<(bool, &str), ()> {
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(stripped) = rest.strip_prefix("/>") {
            return Ok((true, stripped));
        }
        if let Some(stripped) = rest.strip_prefix('>') {
            return Ok((false, stripped));
        }
        if rest.is_empty() {
            return Err(());
        }
        if rest.starts_with('"') || rest.starts_with('\'') {
            let quote = rest
                .chars()
                .next()
                .expect("a quote character was just matched");
            let Some(end) = rest[1..].find(quote) else {
                return Err(());
            };
            rest = &rest[end + 2..];
            continue;
        }
        rest = &rest[rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1)..];
    }
}

fn named<'a>(node: &'a Xml, name: &str) -> Vec<&'a Xml> {
    let mut out = Vec::new();
    if node.name.eq_ignore_ascii_case(name) {
        out.push(node);
    }
    for child in &node.children {
        out.extend(named(child, name));
    }
    out
}

fn first_text(node: &Xml, name: &str) -> Option<String> {
    named(node, name)
        .into_iter()
        .find(|found| !found.text.is_empty())
        .map(|found| found.text.clone())
}

fn child_text(node: &Xml, parent: &str, child: &str) -> Option<String> {
    named(node, parent)
        .into_iter()
        .find_map(|found| first_text(found, child))
}

fn strip_named(node: &Xml, name: &str) -> Xml {
    Xml {
        name: node.name.clone(),
        text: node.text.clone(),
        children: node
            .children
            .iter()
            .filter(|child| !child.name.eq_ignore_ascii_case(name))
            .map(|child| strip_named(child, name))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn a_csv_with_comma_decimals_and_a_signed_amount() {
        let parsed = parse(
            "csv",
            // turkish-on-purpose: a Turkish bank's own file
            "tarih;tutar;açıklama;bakiye;ref\n01.11.2026;1.500,50;KİRA;10.000,00;R1\n02.11.2026;-200,00;MASRAF;;\n",
        )
        .expect("csv");
        assert!(parsed.iban.is_none());
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].day, "2026-11-01");
        assert_eq!(parsed.lines[0].direction, "in");
        assert_eq!(parsed.lines[0].amount, d("1500.50"));
        // turkish-on-purpose: a Turkish bank's own file
        assert_eq!(parsed.lines[0].description, "KİRA");
        assert_eq!(parsed.lines[0].balance, Some(d("10000.00")));
        assert_eq!(parsed.lines[0].bank_id.as_deref(), Some("R1"));
        assert_eq!(parsed.lines[1].direction, "out");
        assert_eq!(parsed.lines[1].amount, d("200.00"));
        assert!(parsed.lines[1].bank_id.is_none());
    }

    #[test]
    fn camt_053_reads_the_account_and_both_directions() {
        let xml = r#"<?xml version="1.0"?>
            <Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.02">
              <BkToCstmrStmt><Stmt>
                <Acct><Id><IBAN>TR330006100519786457841326</IBAN></Id></Acct>
                <Ntry>
                  <Amt Ccy="TRY">1500.50</Amt>
                  <CdtDbtInd>CRDT</CdtDbtInd>
                  <BookgDt><Dt>2026-11-01</Dt></BookgDt>
                  <AcctSvcrRef>REF1</AcctSvcrRef>
                  <NtryDtls><TxDtls>
                    <RltdPties><Dbtr><Nm>Acme</Nm></Dbtr></RltdPties>
                    <RmtInf><Ustrd>KIRA</Ustrd></RmtInf>
                  </TxDtls></NtryDtls>
                </Ntry>
                <Ntry>
                  <Amt Ccy="TRY">12.00</Amt>
                  <CdtDbtInd>DBIT</CdtDbtInd>
                  <BookgDt><Dt>2026-11-02</Dt></BookgDt>
                  <AddtlNtryInf>MASRAF</AddtlNtryInf>
                </Ntry>
              </Stmt></BkToCstmrStmt>
            </Document>"#;
        let parsed = parse("camt.053", xml).expect("camt");
        assert_eq!(parsed.iban.as_deref(), Some("TR330006100519786457841326"));
        assert_eq!(parsed.lines[0].direction, "in");
        assert_eq!(parsed.lines[0].amount, d("1500.50"));
        assert_eq!(parsed.lines[0].counterparty.as_deref(), Some("Acme"));
        assert_eq!(parsed.lines[0].bank_id.as_deref(), Some("REF1"));
        assert_eq!(parsed.lines[1].direction, "out");
        assert_eq!(parsed.lines[1].description, "MASRAF");
    }

    #[test]
    fn mt940_reads_credit_and_debit() {
        let text = "\
:20:START
:25:TR330006100519786457841326
:61:2611011101C1500,50NTRFREF1//BANK1
:86:KIRA ODEMESI
:61:261102D12,00NCHG
:86:MASRAF
:62F:C261102TRY0,00
";
        let parsed = parse("mt940", text).expect("mt940");
        assert_eq!(parsed.iban.as_deref(), Some("TR330006100519786457841326"));
        assert_eq!(parsed.lines[0].day, "2026-11-01");
        assert_eq!(parsed.lines[0].direction, "in");
        assert_eq!(parsed.lines[0].amount, d("1500.50"));
        assert_eq!(parsed.lines[0].description, "KIRA ODEMESI");
        assert_eq!(parsed.lines[0].bank_id.as_deref(), Some("BANK1"));
        assert_eq!(parsed.lines[1].direction, "out");
        assert_eq!(parsed.lines[1].amount, d("12.00"));
    }
}
