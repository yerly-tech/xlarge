//! One `.xlsx` sheet: a zip of XML, numbers read as the text Excel stored.
//!
//! No XML crate. The tags this reader needs are the ones a spreadsheet writes
//! for a list: shared strings, one worksheet, and a cell's value or inline text.

use std::collections::BTreeMap;
use std::io::Cursor;

use rust_decimal::Decimal;
use zip::ZipArchive;

use xlarge_platform::archive::{self, Budget};
use xlarge_platform::error::Result;
use xlarge_platform::import::MOST_ROWS;

use crate::sheet::{self, Table, day_from_serial, file, is_day_format};

pub fn read(bytes: &[u8]) -> Result<Table> {
    let mut zip =
        ZipArchive::new(Cursor::new(bytes)).map_err(|_| file("erp_import.not_a_workbook"))?;
    let names: Vec<String> = zip
        .file_names()
        .take(archive::MOST_ENTRIES + 1)
        .map(|name| name.map(|name| name.into_owned()))
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| file("erp_import.not_a_workbook"))?;
    if names.len() > archive::MOST_ENTRIES {
        return Err(file("erp_import.zip_bomb"));
    }
    let mut budget = Budget::new();
    let sheets: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| is_worksheet(name))
        .collect();
    let workbook = zip_text(&mut zip, &names, "xl/workbook.xml", &mut budget)?;
    let declared = sheet_tags(&workbook);
    if declared == 0 || sheets.is_empty() {
        return Err(file("erp_import.not_a_workbook"));
    }
    if declared != 1 || sheets.len() != 1 {
        return Err(file("erp_import.second_sheet"));
    }
    let shared = match zip_text(&mut zip, &names, "xl/sharedStrings.xml", &mut budget) {
        Ok(text) => shared_strings(&text),
        Err(_) => Vec::new(),
    };
    let styles = zip_text(&mut zip, &names, "xl/styles.xml", &mut budget).unwrap_or_default();
    let (formats, xfs) = styles_of(&styles);
    let sheet = zip_text(&mut zip, &names, sheets[0], &mut budget)?;
    let (headers, rows) = grid(&sheet, &shared, &formats, &xfs)?;
    // A point is the decimal mark: the XML stores a number that way.
    sheet::finish(headers, rows, b',')
}

fn is_worksheet(name: &str) -> bool {
    let name = name.trim_start_matches('/');
    let Some(rest) = name.strip_prefix("xl/worksheets/") else {
        return false;
    };
    rest.starts_with("sheet") && rest.ends_with(".xml") && !rest.contains('/')
}

fn sheet_tags(xml: &str) -> usize {
    let mut count = 0;
    let mut rest = xml;
    while let Some(at) = rest.find("<sheet") {
        let after = rest[at + 6..].chars().next();
        if matches!(after, Some(' ' | '>' | '/')) {
            count += 1;
        }
        rest = &rest[at + 6..];
    }
    count
}

fn zip_text(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    names: &[String],
    want: &str,
    budget: &mut Budget,
) -> Result<String> {
    let found = names
        .iter()
        .find(|name| name.trim_start_matches('/') == want);
    let Some(found) = found else {
        return Err(file("erp_import.not_a_workbook"));
    };
    let mut entry = zip
        .by_name(found)
        .map_err(|_| file("erp_import.not_a_workbook"))?;
    let declared = entry.size();
    let buf = budget
        .read(&mut entry, declared)
        .map_err(|refusal| match refusal {
            archive::Refusal::Unreadable => file("erp_import.not_a_workbook"),
            _ => file("erp_import.zip_bomb"),
        })?;
    String::from_utf8(buf).map_err(|_| file("erp_import.not_a_workbook"))
}

fn shared_strings(xml: &str) -> Vec<String> {
    elements(xml, "si")
        .into_iter()
        .map(|inner| {
            elements(inner, "t")
                .into_iter()
                .map(unescape)
                .collect::<String>()
        })
        .collect()
}

fn styles_of(xml: &str) -> (BTreeMap<u16, String>, Vec<u16>) {
    let mut formats = BTreeMap::new();
    for inner in element_opens(xml, "numFmt") {
        let Some(id) = attr(inner, "numFmtId").and_then(|text| text.parse().ok()) else {
            continue;
        };
        let Some(code) = attr(inner, "formatCode") else {
            continue;
        };
        formats.insert(id, unescape(code));
    }
    let mut xfs = Vec::new();
    // cellXfs, not the named styles. The cell's `s` points into cellXfs.
    let cell_xfs = elements(xml, "cellXfs").into_iter().next().unwrap_or("");
    for open in element_opens(cell_xfs, "xf") {
        let ifmt = attr(open, "numFmtId")
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        xfs.push(ifmt);
    }
    (formats, xfs)
}

fn grid(
    xml: &str,
    shared: &[String],
    formats: &BTreeMap<u16, String>,
    xfs: &[u16],
) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    let mut rows = Vec::new();
    for row in elements(xml, "row") {
        if rows.len() > MOST_ROWS {
            return Err(file("erp_import.too_many_rows").with("most", MOST_ROWS));
        }
        let cells = row_cells(row, shared, formats, xfs)?;
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        rows.push(cells);
    }
    if rows.is_empty() {
        return Err(file("erp_import.empty"));
    }
    let headers = rows.remove(0);
    let width = headers.len();
    for row in &mut rows {
        if row.len() < width {
            row.resize(width, String::new());
        }
    }
    Ok((headers, rows))
}

fn row_cells(
    row: &str,
    shared: &[String],
    formats: &BTreeMap<u16, String>,
    xfs: &[u16],
) -> Result<Vec<String>> {
    let mut placed: BTreeMap<usize, String> = BTreeMap::new();
    let mut next = 0usize;
    let mut search = row;
    while let Some(at) = search.find("<c") {
        let after = search[at + 2..].chars().next();
        if !matches!(after, Some(' ' | '>' | '/')) {
            search = &search[at + 2..];
            continue;
        }
        let Some(open_end) = search[at..].find('>') else {
            break;
        };
        let open = &search[at..at + open_end + 1];
        let rest = &search[at + open_end + 1..];
        let (inner, next_search) = if open.ends_with("/>") {
            ("", rest)
        } else {
            let Some(close) = rest.find("</c>") else {
                break;
            };
            (&rest[..close], &rest[close + 4..])
        };
        let col = attr(open, "r").and_then(column_index).unwrap_or(next);
        next = col.saturating_add(1);
        placed.insert(col, cell_text(open, inner, shared, formats, xfs)?);
        search = next_search;
    }
    let width = placed.keys().next_back().map(|col| col + 1).unwrap_or(0);
    // A cell reference is read from the file, and `XFD` is Excel's last
    // column. Past that the file is not a workbook, and the row is refused
    // rather than asked for room it could never fill.
    const MOST_COLUMNS: usize = 16_384;
    if width > MOST_COLUMNS {
        return Err(file("erp_import.not_a_workbook"));
    }
    let mut cells = vec![String::new(); width];
    for (col, text) in placed {
        if let Some(slot) = cells.get_mut(col) {
            *slot = text;
        }
    }
    Ok(cells)
}

fn cell_text(
    open: &str,
    inner: &str,
    shared: &[String],
    formats: &BTreeMap<u16, String>,
    xfs: &[u16],
) -> Result<String> {
    let kind = attr(open, "t").unwrap_or("");
    let value = elements(inner, "v").into_iter().next().unwrap_or("").trim();
    match kind {
        "s" => {
            let index: usize = value
                .parse()
                .map_err(|_| file("erp_import.not_a_workbook"))?;
            Ok(shared
                .get(index)
                .cloned()
                .ok_or_else(|| file("erp_import.not_a_workbook"))?)
        }
        "inlineStr" => Ok(elements(inner, "t").into_iter().map(unescape).collect()),
        "b" | "e" | "str" => Ok(unescape(value)),
        _ => number_cell(open, value, formats, xfs),
    }
}

fn number_cell(
    open: &str,
    value: &str,
    formats: &BTreeMap<u16, String>,
    xfs: &[u16],
) -> Result<String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let style: usize = attr(open, "s")
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let ifmt = xfs.get(style).copied().unwrap_or(0);
    let custom = formats.get(&ifmt).map(String::as_str);
    // The XML text is already a point decimal. Read that, never a binary float.
    let decimal: Decimal = value.parse().map_err(|_| file("erp_import.not_a_number"))?;
    if is_day_format(ifmt, custom) {
        return day_from_serial(decimal);
    }
    Ok(decimal.normalize().to_string())
}

fn column_index(reference: &str) -> Option<usize> {
    let letters: String = reference
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        return None;
    }
    let mut n = 0usize;
    for letter in letters.chars() {
        let value = letter.to_ascii_uppercase() as usize - 'A' as usize + 1;
        n = n.checked_mul(26)?.checked_add(value)?;
    }
    Some(n - 1)
}

/// Inner text of every `<tag ...>...</tag>`, in order. A self-closing tag is empty.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    while let Some(at) = rest.find(&open) {
        let boundary = rest[at + open.len()..].chars().next();
        if !matches!(boundary, Some(' ' | '>' | '/')) {
            rest = &rest[at + open.len()..];
            continue;
        }
        let Some(end) = rest[at..].find('>') else {
            break;
        };
        let after = &rest[at + end + 1..];
        if rest[at..at + end + 1].ends_with("/>") {
            out.push("");
            rest = after;
            continue;
        }
        let Some(close_at) = after.find(&close) else {
            break;
        };
        out.push(&after[..close_at]);
        rest = &after[close_at + close.len()..];
    }
    out
}

/// The opening tag of every `<tag ...>`.
fn element_opens<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    let open = format!("<{tag}");
    while let Some(at) = rest.find(&open) {
        let boundary = rest[at + open.len()..].chars().next();
        if !matches!(boundary, Some(' ' | '>' | '/')) {
            rest = &rest[at + open.len()..];
            continue;
        }
        let Some(end) = rest[at..].find('>') else {
            break;
        };
        out.push(&rest[at..at + end + 1]);
        rest = &rest[at + end + 1..];
    }
    out
}

fn attr<'a>(open: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let at = open.find(&key)?;
    let rest = &open[at + key.len()..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let token = &rest[1..end];
        let decoded = if token == "amp" {
            Some("&".to_string())
        } else if token == "lt" {
            Some("<".to_string())
        } else if token == "gt" {
            Some(">".to_string())
        } else if token == "quot" {
            Some("\"".to_string())
        } else if token == "apos" {
            Some("'".to_string())
        } else if let Some(hex) = token.strip_prefix("#x") {
            u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
        } else if let Some(dec) = token.strip_prefix('#') {
            dec.parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
        } else {
            None
        };
        if let Some(decoded) = decoded {
            out.push_str(&decoded);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workbook that stops in the middle is refused by this module, with its
    /// own error, and never by a panic out of the zip reader.
    #[test]
    fn a_truncated_workbook_is_refused_rather_than_panicking() {
        let bytes = b"PK\x03\x04this is not the rest of a zip";
        let read = std::panic::catch_unwind(|| read(bytes));
        let refused = read.expect("a truncated workbook must not panic");
        assert_eq!(
            refused.expect_err("a truncated workbook").code,
            "erp_import.not_a_workbook"
        );
    }
}
