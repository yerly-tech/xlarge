//! One export as a header and rows of text.
//!
//! CSV goes through the spreadsheet door's reader (`import::parse`) and then
//! through this module's own reading of a cell. The number rules are the
//! door's private ones, copied here on purpose: this load is not that door,
//! and a change there must not silently change an export file. A slash or dash
//! date is refused here; the door would have accepted `01/03/2026`.

use chrono::NaiveDate;
use rust_decimal::Decimal;

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::import::{self, MOST_ROWS};
use xlarge_platform::money::Rounding;

/// A file as its header and its data rows. Cells are trimmed text. A day is
/// `YYYY-MM-DD`. A number is a canonical decimal. Nothing has been written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Read `name` (the extension chooses the format) from `bytes`.
///
/// `.csv`, `.xls`, `.xlsx`, and a recorded `.json` reply. One sheet. At
/// most [`MOST_ROWS`] data rows. A second sheet, an ambiguous date and row
/// 10,001 each refuse the whole file. The `.json` path opens no socket.
pub fn read(name: &str, bytes: &[u8]) -> Result<Table> {
    if bytes.is_empty() {
        return Err(file("erp_import.empty"));
    }
    match extension(name)? {
        Ext::Csv => from_csv(bytes),
        Ext::Xls => crate::xls::read(bytes),
        Ext::Xlsx => crate::xlsx::read(bytes),
        Ext::Json => crate::rpc::read(bytes),
    }
}

enum Ext {
    Csv,
    Xls,
    Xlsx,
    Json,
}

fn extension(name: &str) -> Result<Ext> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "csv" => Ok(Ext::Csv),
        "xls" => Ok(Ext::Xls),
        "xlsx" => Ok(Ext::Xlsx),
        "json" => Ok(Ext::Json),
        _ => Err(file("erp_import.not_a_spreadsheet")),
    }
}

fn from_csv(bytes: &[u8]) -> Result<Table> {
    let sheet = import::parse(bytes).map_err(mapped)?;
    finish(
        sheet.headers,
        sheet.rows.into_iter().map(|(_, cells)| cells).collect(),
        sheet.delimiter,
    )
}

fn mapped(err: AppError) -> AppError {
    let code = match err.code.as_str() {
        "imports.too_many_rows" => "erp_import.too_many_rows",
        "imports.empty" => "erp_import.empty",
        "imports.not_csv" | "imports.not_text" => "erp_import.not_a_spreadsheet",
        _ => return err,
    };
    let mut next = file(code);
    if let Some(most) = err.params.get("most") {
        next = next.with("most", most);
    }
    next
}

/// Headers stay as written, trimmed. A cell is read only when its column is a
/// number or a day; every other column is the text the file wrote. A comma
/// file uses a point as the decimal mark; a semicolon or tab file uses a
/// decimal comma.
pub(crate) fn finish(headers: Vec<String>, rows: Vec<Vec<String>>, delimiter: u8) -> Result<Table> {
    if headers.is_empty() {
        return Err(file("erp_import.empty"));
    }
    if rows.len() > MOST_ROWS {
        return Err(file("erp_import.too_many_rows").with("most", MOST_ROWS));
    }
    let headers: Vec<String> = headers
        .into_iter()
        .map(|cell| cell.trim().to_string())
        .collect();
    let kinds: Vec<Kind> = headers.iter().map(|header| kind_of(header)).collect();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut cells = Vec::with_capacity(row.len());
        for (at, cell) in row.into_iter().enumerate() {
            let kind = kinds.get(at).copied().unwrap_or(Kind::Text);
            cells.push(normalize_cell(&cell, delimiter, kind)?);
        }
        out.push(cells);
    }
    Ok(Table { headers, rows: out })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Day,
}

/// A header names a number or a day, or it names text. Folding is the
/// planner's: white space and underscores go, letters lower.
fn kind_of(header: &str) -> Kind {
    let folded: String = header
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .flat_map(|c| c.to_lowercase())
        .collect();
    match folded.as_str() {
        "date" | "duedate" | "day" => Kind::Day,
        "debit" | "credit" | "total" | "residual" | "amount" | "quantity" | "unitprice" | "tax"
        | "customerrank" | "supplierrank" => Kind::Number,
        _ => Kind::Text,
    }
}

pub(crate) fn file(code: &str) -> AppError {
    AppError::new(code).on_field("file")
}

fn normalize_cell(raw: &str, delimiter: u8, kind: Kind) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(String::new());
    }
    match kind {
        Kind::Text => Ok(text.to_string()),
        Kind::Day => {
            if ambiguous_date(text) {
                return Err(file("erp_import.ambiguous_date"));
            }
            if let Some(day) = dotted_day(text) {
                return day;
            }
            if let Some(day) = iso_day(text) {
                return day;
            }
            Ok(text.to_string())
        }
        Kind::Number => {
            if !looks_like_number(text) {
                return Ok(text.to_string());
            }
            let parsed = number_of(text, delimiter)?;
            let parsed = parsed.strip_prefix('+').unwrap_or(parsed.as_str());
            let decimal: Decimal = parsed
                .parse()
                .map_err(|_| file("erp_import.not_a_number"))?;
            Ok(decimal.normalize().to_string())
        }
    }
}

/// `01/03/2026` and `01-03-2016`. An ISO day starts with the four-digit year,
/// so it is not this. `INV/2024/0001` is not all digits, so it stays text.
fn ambiguous_date(text: &str) -> bool {
    let sep = if text.contains('/') && !text.contains('-') {
        '/'
    } else if text.contains('-') && !text.contains('/') {
        '-'
    } else {
        return false;
    };
    let parts: Vec<&str> = text.split(sep).collect();
    if parts.len() != 3 || parts[0].len() == 4 {
        return false;
    }
    parts[2].len() == 4
        && parts[0].len() <= 2
        && parts[1].len() <= 2
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// `15.01.2026` is `2026-01-15`. A code `120.01` has one dot, so it is a number.
fn dotted_day(text: &str) -> Option<Result<String>> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 3 || parts[2].len() != 4 || parts[0].is_empty() || parts[1].is_empty() {
        return None;
    }
    if parts[0].len() > 2 || parts[1].len() > 2 {
        return None;
    }
    if !parts
        .iter()
        .all(|part| part.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(match NaiveDate::parse_from_str(text, "%d.%m.%Y") {
        Ok(day) => Ok(day.format("%Y-%m-%d").to_string()),
        Err(_) => Err(file("erp_import.not_a_day")),
    })
}

fn iso_day(text: &str) -> Option<Result<String>> {
    let parts: Vec<&str> = text.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return None;
    }
    if !parts
        .iter()
        .all(|part| part.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(match NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        Ok(_) => Ok(text.to_string()),
        Err(_) => Err(file("erp_import.not_a_day")),
    })
}

fn looks_like_number(text: &str) -> bool {
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        && body.chars().any(|c| c.is_ascii_digit())
}

/// Copied from `xlarge_platform::import`'s private `number_of`. A semicolon or
/// a tab file is a decimal comma. A lone point with exactly three digits
/// (`12.345`, `10.000`) is refused rather than read a thousandfold off.
fn number_of(cell: &str, delimiter: u8) -> Result<String> {
    if delimiter == b',' {
        if cell.matches('.').count() == 1 && groups_thousands(cell) {
            return Err(AppError::new("imports.number_two_ways"));
        }
        return Ok(cell.to_string());
    }
    as_turkish_excel_writes_it(cell)
}

fn as_turkish_excel_writes_it(cell: &str) -> Result<String> {
    let Some((whole, fraction)) = cell.split_once(',') else {
        if cell.matches('.').count() == 1 && groups_thousands(cell) {
            return Err(AppError::new("imports.number_two_ways"));
        }
        return Ok(if cell.matches('.').count() > 1 {
            cell.replace('.', "")
        } else {
            cell.to_string()
        });
    };
    if whole.contains('.') && !groups_thousands(whole) {
        return Err(file("erp_import.not_a_number"));
    }
    Ok(format!("{}.{fraction}", whole.replace('.', "")))
}

fn groups_thousands(whole: &str) -> bool {
    let mut groups = whole.strip_prefix(['+', '-']).unwrap_or(whole).split('.');
    let Some(first) = groups.next() else {
        return false;
    };
    if first.is_empty()
        || first.len() > 3
        || first.starts_with('0')
        || !first.chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    groups.all(|group| group.len() == 3 && group.chars().all(|c| c.is_ascii_digit()))
}

/// An Excel serial day, 1900 date system, including the fake 29 February 1900.
/// The integer days are the date. A time fraction is discarded toward zero
/// ([`Rounding::Down`]), so 15:59 stays on that day.
pub(crate) fn day_from_serial(value: Decimal) -> Result<String> {
    if value.is_sign_negative() {
        return Err(file("erp_import.not_a_day"));
    }
    let text = Rounding::Down.apply(value, 0).normalize().to_string();
    let mut serial: i64 = text.parse().map_err(|_| file("erp_import.not_a_day"))?;
    if serial >= 60 {
        serial -= 1;
    }
    let epoch =
        NaiveDate::from_ymd_opt(1899, 12, 31).ok_or_else(|| file("erp_import.not_a_day"))?;
    let day = epoch
        .checked_add_signed(chrono::Duration::days(serial))
        .ok_or_else(|| file("erp_import.not_a_day"))?;
    Ok(day.format("%Y-%m-%d").to_string())
}

/// IEEE 754 binary64 bits as a decimal, without naming a float: the format
/// stores one, and a quantity here is never one. Ten decimal places, half up,
/// recover a money cell the binary value only approximated, and an integer a
/// spreadsheet actually holds stays exact.
pub(crate) fn decimal_from_ieee(bits: u64) -> Result<Decimal> {
    let negative = bits >> 63 == 1;
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & 0x000f_ffff_ffff_ffff;
    if exp == 0x7ff {
        return Err(file("erp_import.not_a_number"));
    }
    if exp == 0 && frac == 0 {
        return Ok(Decimal::ZERO);
    }
    let (mant, power) = if exp == 0 {
        (frac, 1 - 1023 - 52)
    } else {
        ((1u64 << 52) | frac, exp - 1023 - 52)
    };
    let mut value = if power >= 0 {
        // 2^53 shifted by 75 already exceeds a decimal's coefficient.
        if power >= 75 {
            return Err(file("erp_import.not_a_number"));
        }
        let shifted = (mant as u128) << power;
        // A decimal's coefficient is 96 bits. More than that cannot be held,
        // and `Decimal::from` would abort rather than round it.
        if shifted >> 96 != 0 {
            return Err(file("erp_import.not_a_number"));
        }
        Decimal::from(shifted)
    } else {
        // value = mant * 5^k / 10^k. A tinier power than this is not money.
        let k = -power;
        if k > 400 {
            return Ok(Decimal::ZERO);
        }
        let mut digits = digits_of(mant);
        for _ in 0..k {
            mul_digits(&mut digits, 5);
        }
        let mut scale = k;
        let mut start = 0usize;
        while digits.len() - start > 28 || scale > 28 {
            if start >= digits.len() {
                return Ok(Decimal::ZERO);
            }
            if scale == 0 {
                return Err(file("erp_import.not_a_number"));
            }
            let dropped = digits[start];
            start += 1;
            scale -= 1;
            if dropped >= 5 {
                add_one(&mut digits, start);
            }
            while digits.len() > start + 1 && digits.last() == Some(&0) {
                digits.pop();
            }
        }
        let coeff = digits_to_i128(&digits[start..])?;
        let exact = Decimal::try_from_i128_with_scale(coeff, scale as u32)
            .map_err(|_| file("erp_import.not_a_number"))?;
        Rounding::HalfUp.apply(exact, 10)
    };
    if negative {
        value.set_sign_negative(true);
    }
    Ok(value.normalize())
}

/// Least-significant digit first.
fn digits_of(mut n: u64) -> Vec<u8> {
    if n == 0 {
        return vec![0];
    }
    let mut digits = Vec::new();
    while n > 0 {
        digits.push((n % 10) as u8);
        n /= 10;
    }
    digits
}

fn mul_digits(digits: &mut Vec<u8>, factor: u8) {
    let mut carry = 0u16;
    for digit in digits.iter_mut() {
        let next = u16::from(*digit) * u16::from(factor) + carry;
        *digit = (next % 10) as u8;
        carry = next / 10;
    }
    while carry > 0 {
        digits.push((carry % 10) as u8);
        carry /= 10;
    }
}

fn add_one(digits: &mut Vec<u8>, from: usize) {
    let mut carry = 1u8;
    for digit in digits.iter_mut().skip(from) {
        let next = *digit + carry;
        *digit = next % 10;
        carry = next / 10;
        if carry == 0 {
            return;
        }
    }
    if carry > 0 {
        digits.push(carry);
    }
}

fn digits_to_i128(digits: &[u8]) -> Result<i128> {
    let mut n: i128 = 0;
    for digit in digits.iter().rev() {
        n = n
            .checked_mul(10)
            .ok_or_else(|| file("erp_import.not_a_number"))?;
        n += i128::from(*digit);
    }
    Ok(n)
}

/// A built-in date format, or a custom format that names both a day and a year.
pub(crate) fn is_day_format(ifmt: u16, custom: Option<&str>) -> bool {
    if (14..=22).contains(&ifmt) || (45..=47).contains(&ifmt) {
        return true;
    }
    let Some(custom) = custom else {
        return false;
    };
    let lower = custom.to_ascii_lowercase();
    lower.contains('d') && lower.contains('y')
}
