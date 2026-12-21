use std::collections::BTreeMap;
use std::io::Cursor as IoCursor;

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use zip::ZipArchive;

use crate::archive::{self, Budget};
use crate::error::{AppError, Result};

use super::{MOST_BYTES, MOST_COLUMNS, MOST_ROWS, Sheet};

// ────────────────────────── a binary workbook ──────────────────────────

fn xlsx_error(code: &'static str) -> AppError {
    AppError::new(code).on_field("file")
}

/// The text of one entry, under the size limits that refuse a zip bomb.
fn entry_text(
    zip: &mut ZipArchive<IoCursor<&[u8]>>,
    name: &str,
    budget: &mut Budget,
) -> Result<Option<String>> {
    let Ok(mut entry) = zip.by_name(name) else {
        return Ok(None);
    };
    let declared = entry.size();
    let bytes = budget
        .read(&mut entry, declared)
        .map_err(|refusal| match refusal {
            archive::Refusal::Unreadable => xlsx_error("imports.not_xlsx"),
            _ => xlsx_error("imports.zip_bomb"),
        })?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.local_name().as_ref() == name)
        .and_then(|attribute| {
            attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned())
        })
}

fn xml_text(text: &quick_xml::events::BytesText<'_>) -> Option<String> {
    Some((**text).to_owned())
}

fn xml_reference(reference: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    let name = &**reference;
    if let Some(hex) = name
        .strip_prefix("#x")
        .or_else(|| name.strip_prefix("#X"))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
    {
        return char::from_u32(hex).map(String::from);
    }
    if let Some(code) = name
        .strip_prefix('#')
        .and_then(|code| code.parse::<u32>().ok())
    {
        return char::from_u32(code).map(String::from);
    }
    quick_xml::escape::resolve_predefined_entity(name).map(String::from)
}

/// The sheets a workbook names, in their order, with the relationship each is
/// kept under.
fn sheets_of(workbook: &str) -> Vec<(String, Option<String>)> {
    let mut reader = Reader::from_str(workbook);
    reader.config_mut().trim_text(true);
    let mut sheets = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element))
                if element.local_name().as_ref() == "sheet" =>
            {
                let name = attribute(&element, "name").unwrap_or_default();
                sheets.push((name, attribute(&element, "id")));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    sheets
}

/// `rId1` → `xl/worksheets/sheet1.xml`, as the workbook's own relationships
/// name them.
fn relationships_of(rels: &str) -> BTreeMap<String, String> {
    let mut reader = Reader::from_str(rels);
    reader.config_mut().trim_text(true);
    let mut found = BTreeMap::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element))
                if element.local_name().as_ref() == "Relationship" =>
            {
                let Some(id) = attribute(&element, "Id") else {
                    continue;
                };
                let Some(target) = attribute(&element, "Target") else {
                    continue;
                };
                let target = target.trim_start_matches('/');
                found.insert(
                    id,
                    if target.starts_with("xl/") {
                        target.to_string()
                    } else {
                        format!("xl/{target}")
                    },
                );
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    found
}

/// The shared strings, each rich text run joined as one.
fn shared_strings_of(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = Vec::new();
    let mut inside = false;
    let mut current = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => match element.local_name().as_ref() {
                "si" => {
                    inside = true;
                    current.clear();
                }
                "t" => {}
                _ => {}
            },
            Ok(Event::End(element)) => {
                if element.local_name().as_ref() == "si" {
                    inside = false;
                    out.push(current.trim().to_string());
                }
            }
            Ok(Event::Text(text)) => {
                if inside && let Some(text) = xml_text(&text) {
                    current.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if inside && let Some(text) = xml_reference(&reference) {
                    current.push_str(&text);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Whether a built-in number format is one a spreadsheet shows as a date or a
/// time.
fn a_date_number_format(id: u32) -> bool {
    matches!(id, 14..=22 | 45..=47)
}

/// The formats of a workbook's cell styles: whether the style at each index
/// shows a date. A number under one of them is a serial number, not a number.
pub(super) fn date_styles_of(styles: &str) -> Vec<bool> {
    let mut custom = BTreeMap::<u32, bool>::new();
    let mut reader = Reader::from_str(styles);
    reader.config_mut().trim_text(true);
    let mut inside = false;
    let mut formats = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                match element.local_name().as_ref() {
                    "numFmt" => {
                        if let (Some(id), Some(code)) = (
                            attribute(&element, "numFmtId").and_then(|id| id.parse().ok()),
                            attribute(&element, "formatCode"),
                        ) {
                            custom.insert(id, looks_like_a_date(&code));
                        }
                    }
                    "cellXfs" => inside = true,
                    "xf" if inside => {
                        let id = attribute(&element, "numFmtId")
                            .and_then(|id| id.parse::<u32>().ok())
                            .unwrap_or(0);
                        formats.push(
                            custom
                                .get(&id)
                                .copied()
                                .unwrap_or_else(|| a_date_number_format(id)),
                        );
                    }
                    _ => {}
                }
            }
            Ok(Event::End(element)) => {
                if element.local_name().as_ref() == "cellXfs" {
                    inside = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    formats
}

/// A custom format that shows a day, a month, a year, an hour, a minute or a
/// second. Quoted words and bracketed sections are not the format.
fn looks_like_a_date(code: &str) -> bool {
    let mut shown = String::new();
    let mut quoted = false;
    let mut bracketed = false;
    for char in code.chars() {
        match char {
            '"' => quoted = !quoted,
            '[' if !quoted => bracketed = true,
            ']' if !quoted => bracketed = false,
            _ if !quoted && !bracketed => shown.push(char.to_ascii_lowercase()),
            _ => {}
        }
    }
    shown
        .chars()
        .any(|char| matches!(char, 'y' | 'm' | 'd' | 'h' | 's'))
}

/// The zero-based column a cell address names, or `None` when it names no
/// column or one past Excel's last, `XFD` (the 16,384th). The arithmetic is
/// checked: a short run of letters is otherwise enough to overflow the count
/// before the row is ever resized.
fn column_of(reference: &str) -> Option<usize> {
    let letters: String = reference
        .chars()
        .take_while(|char| char.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        return None;
    }
    let mut at = 0usize;
    for letter in letters.chars() {
        at = at
            .checked_mul(26)?
            .checked_add(letter.to_ascii_uppercase() as usize - 'A' as usize + 1)?;
    }
    (at <= MOST_COLUMNS).then_some(at - 1)
}

/// A column past the sheet is refused rather than asked for room it could
/// never fill.
fn too_many_columns() -> AppError {
    AppError::new("imports.too_many_columns")
        .on_field("file")
        .with("most", MOST_COLUMNS)
}

/// The day an Excel serial number names. The workbook counts from the last day
/// of 1899, leap-year bug included, which is why the epoch is the thirtieth.
pub(super) fn day_of_serial(serial: &str) -> Option<String> {
    // The part before the point is the day; a time behind it does not move the
    // day. Read as text rather than as a float, which cannot hold a date.
    let days = serial.split('.').next()?.parse::<i64>().ok()?;
    chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
        .checked_add_signed(chrono::Duration::days(days))
        .map(|day| day.format("%Y-%m-%d").to_string())
}

/// A worksheet's header and numbered rows.
type Worksheet = (Vec<String>, Vec<(i64, Vec<String>)>);

/// One worksheet as rows, its cells resolved from shared strings and its
/// serial dates turned into days.
pub(super) fn worksheet_rows(xml: &str, shared: &[String], dates: &[bool]) -> Result<Worksheet> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut headers: Option<Vec<String>> = None;
    let mut rows = Vec::new();
    let mut row_number = 0i64;
    let mut cells: Vec<String> = Vec::new();
    let mut next_column = 0usize;
    let mut cell_column = 0usize;
    let mut kind = String::new();
    let mut date_style = false;
    let mut raw = String::new();
    let mut text = String::new();
    let mut in_value = false;
    let mut in_text = false;
    let mut in_inline = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => match element.local_name().as_ref() {
                "row" => {
                    row_number = attribute(&element, "r")
                        .and_then(|number| number.parse().ok())
                        .unwrap_or(row_number + 1);
                    next_column = 0;
                    cells.clear();
                }
                "c" => {
                    kind = attribute(&element, "t").unwrap_or_default();
                    date_style = attribute(&element, "s")
                        .and_then(|style| style.parse::<usize>().ok())
                        .and_then(|style| dates.get(style).copied())
                        .unwrap_or(false);
                    cell_column = match attribute(&element, "r") {
                        Some(reference) => column_of(&reference).ok_or_else(too_many_columns)?,
                        None if next_column < MOST_COLUMNS => next_column,
                        None => return Err(too_many_columns()),
                    };
                    next_column = cell_column + 1;
                    raw.clear();
                    text.clear();
                    in_value = false;
                    in_text = false;
                    in_inline = false;
                }
                "v" => in_value = true,
                "is" => in_inline = true,
                "t" => in_text = true,
                _ => {}
            },
            Ok(Event::End(element)) => match element.local_name().as_ref() {
                "v" => in_value = false,
                "t" => in_text = false,
                "is" => in_inline = false,
                "c" => {
                    let value = match kind.as_str() {
                        "s" => raw
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| shared.get(index).cloned())
                            .unwrap_or_default(),
                        "inlineStr" => text.clone(),
                        "b" => {
                            if raw.trim() == "1" {
                                "1".into()
                            } else {
                                "0".into()
                            }
                        }
                        "str" | "e" => raw.clone(),
                        _ if raw.trim().is_empty() => String::new(),
                        _ if date_style => {
                            day_of_serial(raw.trim()).unwrap_or_else(|| raw.trim().to_string())
                        }
                        _ => raw.trim().to_string(),
                    };
                    if cells.len() <= cell_column {
                        cells.resize(cell_column + 1, String::new());
                    }
                    cells[cell_column] = value;
                }
                "row" => {
                    if cells.iter().any(|cell| !cell.trim().is_empty()) {
                        if headers.is_none() {
                            headers = Some(cells.clone());
                        } else {
                            rows.push((row_number, cells.clone()));
                            if rows.len() > MOST_ROWS {
                                return Err(AppError::new("imports.too_many_rows")
                                    .on_field("file")
                                    .with("most", MOST_ROWS));
                            }
                        }
                    }
                    cells.clear();
                }
                _ => {}
            },
            Ok(Event::Empty(element)) if element.local_name().as_ref() == "c" => {
                let at = match attribute(&element, "r") {
                    Some(reference) => column_of(&reference).ok_or_else(too_many_columns)?,
                    None if next_column < MOST_COLUMNS => next_column,
                    None => return Err(too_many_columns()),
                };
                next_column = at + 1;
                if cells.len() <= at {
                    cells.resize(at + 1, String::new());
                }
            }
            Ok(Event::Text(value)) => {
                if in_value && let Some(value) = xml_text(&value) {
                    raw.push_str(&value);
                }
                if in_inline
                    && in_text
                    && let Some(value) = xml_text(&value)
                {
                    text.push_str(&value);
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if in_inline
                    && in_text
                    && let Some(value) = xml_reference(&reference)
                {
                    text.push_str(&value);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return Err(xlsx_error("imports.not_xlsx")),
            _ => {}
        }
    }
    let headers = headers.ok_or_else(|| AppError::new("imports.empty").on_field("file"))?;
    Ok((headers, rows))
}

/// Read the first sheet of a workbook, or the one named.
pub(super) fn parse_xlsx(bytes: &[u8], sheet: Option<&str>) -> Result<Sheet> {
    if bytes.len() > MOST_BYTES {
        return Err(AppError::new("imports.too_large")
            .on_field("file")
            .with("most", MOST_BYTES));
    }
    let mut zip =
        ZipArchive::new(IoCursor::new(bytes)).map_err(|_| xlsx_error("imports.not_xlsx"))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .collect();
    let mut budget = Budget::new();
    if budget.entries(names.len()).is_err() {
        return Err(xlsx_error("imports.zip_bomb"));
    }
    let workbook = entry_text(&mut zip, "xl/workbook.xml", &mut budget)?;
    let sheets = workbook.as_deref().map(sheets_of).unwrap_or_default();
    let rels = entry_text(&mut zip, "xl/_rels/workbook.xml.rels", &mut budget)?
        .map(|text| relationships_of(&text))
        .unwrap_or_default();
    let first = names
        .iter()
        .find(|name| {
            name.trim_start_matches('/')
                .starts_with("xl/worksheets/sheet")
                && name.ends_with(".xml")
        })
        .cloned();
    let path = match sheet {
        Some(wanted) => {
            let found = sheets
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted.trim()))
                .ok_or_else(|| AppError::new("imports.no_such_sheet").on_field("sheet"))?;
            found
                .1
                .as_ref()
                .and_then(|id| rels.get(id).cloned())
                .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", sheets.len()))
        }
        None => sheets
            .first()
            .and_then(|(_, id)| id.as_ref())
            .and_then(|id| rels.get(id).cloned())
            .or_else(|| first.clone())
            .ok_or_else(|| xlsx_error("imports.not_xlsx"))?,
    };
    let worksheet =
        entry_text(&mut zip, &path, &mut budget)?.ok_or_else(|| xlsx_error("imports.not_xlsx"))?;
    let shared = entry_text(&mut zip, "xl/sharedStrings.xml", &mut budget)?
        .map(|xml| shared_strings_of(&xml))
        .unwrap_or_default();
    let dates = entry_text(&mut zip, "xl/styles.xml", &mut budget)?
        .map(|xml| date_styles_of(&xml))
        .unwrap_or_default();
    let (headers, rows) = worksheet_rows(&worksheet, &shared, &dates)?;
    Ok(Sheet {
        headers,
        rows,
        encoding: "xlsx",
        delimiter: b',',
    })
}
