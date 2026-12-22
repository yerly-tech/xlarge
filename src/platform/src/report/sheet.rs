use crate::error::{AppError, Result};

use super::table::{Cell, Table};

/// A comma-separated file, quoted the way every spreadsheet expects.
///
/// Written here rather than with a crate because the rule is four lines long
/// and a dependency for it would be four lines of somebody else's.
pub fn to_csv(table: &Table) -> String {
    let mut out = String::new();
    let labels: Vec<String> = table.columns.iter().map(|c| quote(&c.label)).collect();
    out.push_str(&labels.join(","));
    out.push_str("\r\n");
    for row in &table.rows {
        let cells: Vec<String> = table
            .columns
            .iter()
            .map(|column| quote(&table.cell(row, column)))
            .collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    if let Some(note) = table.ceiling_note() {
        out.push_str(&quote(&note));
        out.push_str("\r\n");
    }
    out
}

/// A field, quoted if it has to be. A quote inside becomes two quotes, which is
/// the one rule everybody who reads these files agrees on.
pub(super) fn quote(value: &str) -> String {
    let value = defused(value);
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

/// A value a spreadsheet would run rather than show, made into text.
///
/// Excel, LibreOffice and Google Sheets all treat a cell that starts with `=`,
/// `+`, `-` or `@` as a formula when the file is opened, quoted or not. A
/// partner named `=HYPERLINK(...)` would become a link that sends the cell next
/// to it wherever the name says. An apostrophe in front is the mark every one
/// of them reads as "this is text". A number is left alone, because a balance
/// of -5 is a number and not an attack.
pub fn defused(value: &str) -> String {
    let like_a_formula = starts_a_formula(value);
    // `Decimal`, not `f64`: the product has one notion of what a number is, and
    // this is it. It is also the safer of the two here — anything it cannot read
    // as a number is quoted as text, which is the side to fail on.
    if like_a_formula && value.trim().parse::<rust_decimal::Decimal>().is_err() {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

/// Whether a spreadsheet would read the first character it sees as the start
/// of a formula. Spaces, tabs and line breaks are only what comes before it.
pub(crate) fn starts_a_formula(value: &str) -> bool {
    matches!(
        value
            .trim_start_matches([' ', '\t', '\r', '\n'])
            .chars()
            .next(),
        Some('=' | '+' | '-' | '@')
    )
}

/// A spreadsheet, as a real `.xlsx` file rather than a comma-separated one with
/// the wrong name. A person who double-clicks it gets columns, not a wizard.
pub fn to_xlsx(table: &Table) -> Result<Vec<u8>> {
    to_workbook(std::slice::from_ref(table))
}

/// Several tables as one spreadsheet, a sheet each, in their order (spec
/// 038): the laboratory's performance is four tables, and four files for one
/// period are four files somebody has to keep together. Two tables with one
/// name are told apart by a number, because a spreadsheet refuses two sheets
/// of one name.
pub fn to_workbook(tables: &[Table]) -> Result<Vec<u8>> {
    use rust_xlsxwriter::Workbook;

    let mut workbook = Workbook::new();
    let mut named: Vec<String> = Vec::new();
    for table in tables {
        let mut name = sheet_name(&table.title);
        let mut count = 1;
        while named.iter().any(|taken| taken.eq_ignore_ascii_case(&name)) {
            count += 1;
            let mark = format!(" ({count})");
            let room = 31usize.saturating_sub(mark.chars().count());
            name = format!(
                "{}{mark}",
                sheet_name(&table.title)
                    .chars()
                    .take(room)
                    .collect::<String>()
            );
        }
        named.push(name.clone());
        let sheet = workbook.add_worksheet();
        sheet
            .set_name(&name)
            .map_err(|err| spreadsheet_failed(err, "the sheet could not be named"))?;
        write_sheet(sheet, table)?;
    }
    workbook
        .save_to_buffer()
        .map_err(|err| spreadsheet_failed(err, "the spreadsheet could not be finished"))
}

/// One table on one sheet: its headings bold, a number written as one, the
/// line that says where a list stopped, columns as wide as what is in them.
fn write_sheet(sheet: &mut rust_xlsxwriter::Worksheet, table: &Table) -> Result<()> {
    use rust_xlsxwriter::Format;

    let heading = Format::new().set_bold();
    for (index, column) in table.columns.iter().enumerate() {
        sheet
            .write_string_with_format(0, index as u16, &column.label, &heading)
            .map_err(|err| spreadsheet_failed(err, "a heading could not be written"))?;
    }

    for (row_index, row) in table.rows.iter().enumerate() {
        for (column_index, column) in table.columns.iter().enumerate() {
            let at = (row_index as u32 + 1, column_index as u16);
            match table.sheet_cell(row, column) {
                Cell::Number(number) => sheet.write_number(at.0, at.1, number),
                Cell::Flag(yes) => sheet.write_boolean(at.0, at.1, yes),
                Cell::Text(text) => sheet.write_string(at.0, at.1, &text),
            }
            .map_err(|err| spreadsheet_failed(err, "a cell could not be written"))?;
        }
    }

    if let Some(note) = table.ceiling_note() {
        sheet
            .write_string(table.rows.len() as u32 + 1, 0, &note)
            .map_err(|err| spreadsheet_failed(err, "the last line could not be written"))?;
    }

    // Columns as wide as what is in them, so nobody has to drag a divider
    // before they can read their own data.
    sheet.autofit();
    Ok(())
}

fn spreadsheet_failed(err: rust_xlsxwriter::XlsxError, what: &str) -> AppError {
    tracing::error!(error = %err, "{what}");
    AppError::internal("report.spreadsheet_failed")
}

/// A sheet name Excel will accept: at most thirty-one characters, and none of
/// the half-dozen it refuses.
pub(super) fn sheet_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(31)
        .collect();
    if cleaned.trim().is_empty() {
        "Sheet1".to_string()
    } else {
        cleaned
    }
}
