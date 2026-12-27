use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

use super::table::{Block, Line, Table};

/// The page, as Typst sees it.
///
/// The template is data handed to a typesetter, not a string of HTML pretending
/// to be a document. It is one file, it is here rather than in a module, and a
/// module that wants its own report ships its own template later without any of
/// this changing.
const TEMPLATE: &str = include_str!("../../templates/table.typ");

/// A PDF, typeset by Typst.
///
/// Fonts come from Typst's own assets and are compiled into the binary, so a
/// server with no fonts installed still prints the same page as a laptop with
/// every font in the world.
pub fn to_pdf(table: &Table) -> Result<Vec<u8>> {
    written(&laid_out(table)?)
}

/// The printed page, laid out and not yet written: what a test reads the
/// words of.
pub(super) fn laid_out(table: &Table) -> Result<typst_layout::PagedDocument> {
    // Typst takes its own values rather than JSON, so the table is handed over
    // in its terms: a dictionary of the title, the columns, the rows as text,
    // and the line at the bottom.
    let mut input = typst::foundations::Dict::new();
    input.insert("title".into(), text_value(&table.title));
    input.insert(
        "columns".into(),
        typst::foundations::Value::Array(
            table
                .columns
                .iter()
                .map(|column| {
                    let mut entry = typst::foundations::Dict::new();
                    entry.insert("label".into(), text_value(&column.label));
                    entry.insert(
                        "numeric".into(),
                        typst::foundations::Value::Bool(column.numeric),
                    );
                    typst::foundations::Value::Dict(entry)
                })
                .collect(),
        ),
    );
    input.insert(
        "rows".into(),
        typst::foundations::Value::Array(
            table
                .rows
                .iter()
                .map(|row| {
                    typst::foundations::Value::Array(
                        table
                            .columns
                            .iter()
                            .map(|column| text_value(&table.cell(row, column)))
                            .collect(),
                    )
                })
                .collect(),
        ),
    );
    // The line at the bottom, and what the file does not hold beside it.
    let footer = match (table.footer.as_deref(), table.ceiling_note()) {
        (Some(footer), Some(note)) => format!("{footer} · {note}"),
        (Some(footer), None) => footer.to_string(),
        (None, Some(note)) => note,
        (None, None) => String::new(),
    };
    input.insert("footer".into(), text_value(&footer));
    input.insert(
        "marks".into(),
        typst::foundations::Value::Array(table.marks.iter().map(|mark| text_value(mark)).collect()),
    );
    let lines = |lines: &[Line]| {
        typst::foundations::Value::Array(
            lines
                .iter()
                .map(|line| {
                    let mut entry = typst::foundations::Dict::new();
                    entry.insert("label".into(), text_value(&line.label));
                    entry.insert("value".into(), text_value(&line.value));
                    typst::foundations::Value::Dict(entry)
                })
                .collect(),
        )
    };
    // The page's parts in order, each a kind and what it holds; the template
    // decides how each kind looks, and this decides nothing but the order.
    input.insert(
        "parts".into(),
        typst::foundations::Value::Array(
            table
                .parts()
                .iter()
                .map(|part| {
                    let mut entry = typst::foundations::Dict::new();
                    let (kind, held) = match part {
                        Block::Lines { lines } => ("lines", Some(lines)),
                        Block::Table => ("table", None),
                        Block::Totals { lines } => ("totals", Some(lines)),
                        Block::Signatures { lines } => ("signatures", Some(lines)),
                        Block::Text { label, text } => {
                            entry.insert(
                                "label".into(),
                                label
                                    .as_deref()
                                    .map_or(typst::foundations::Value::None, text_value),
                            );
                            entry.insert("text".into(), text_value(text));
                            ("text", None)
                        }
                    };
                    entry.insert("kind".into(), text_value(kind));
                    entry.insert(
                        "lines".into(),
                        held.map_or_else(|| lines(&[]), |held| lines(held)),
                    );
                    typst::foundations::Value::Dict(entry)
                })
                .collect(),
        ),
    );
    input.insert(
        "watermark".into(),
        table
            .watermark
            .as_deref()
            .map_or(typst::foundations::Value::None, text_value),
    );
    // The workspace's own paper. Typst takes the picture as bytes, so the
    // template decides how big it is and where it sits, and this decides
    // nothing but whether there is one.
    input.insert(
        "logo".into(),
        match &table.logo {
            Some(bytes) => {
                typst::foundations::Value::Bytes(typst::foundations::Bytes::new(quiet(bytes)))
            }
            None => typst::foundations::Value::None,
        },
    );
    // The payment code, drawn from its text. None, and the page has no QR.
    input.insert(
        "qr".into(),
        match &table.qr {
            Some(payload) => {
                typst::foundations::Value::Bytes(typst::foundations::Bytes::new(qr_svg(payload)?))
            }
            None => typst::foundations::Value::None,
        },
    );
    input.insert(
        "qr_label".into(),
        table
            .qr_label
            .as_deref()
            .map_or(typst::foundations::Value::None, text_value),
    );
    // Each extra file, and how many of its pages to append. Empty adds nothing.
    let mut extras = typst::foundations::Array::new();
    for bytes in &table.extra_pdfs {
        let pages = pdf_page_count(bytes)?;
        let mut entry = typst::foundations::Dict::new();
        entry.insert(
            "bytes".into(),
            typst::foundations::Value::Bytes(typst::foundations::Bytes::new(bytes.clone())),
        );
        entry.insert("pages".into(), typst::foundations::Value::Int(pages as i64));
        extras.push(typst::foundations::Value::Dict(entry));
    }
    input.insert("extras".into(), typst::foundations::Value::Array(extras));
    // A4 unless the caller asked for the till's roll (spec 088). The template
    // is the one place that turns the word into millimetres.
    input.insert("paper".into(), text_value(table.paper.as_str()));
    typeset(TEMPLATE, input)
}

/// Labels, one to a page, for a label printer.
const LABEL_TEMPLATE: &str = include_str!("../../templates/label.typ");

/// Labels: one per row, each with a QR code of its first column.
///
/// The first column is what a scanner reads back — for a sample, its number,
/// which says nothing about the customer, rather than an id or an address that
/// would. The other columns are printed small under it, in the screen's order,
/// and an empty one is left out rather than printed as a blank line.
pub fn to_labels(table: &Table) -> Result<Vec<u8>> {
    written(&labels(table)?)
}

/// The labels, laid out and not yet written: what a test counts pages on.
pub fn labels(table: &Table) -> Result<typst_layout::PagedDocument> {
    let mut labels = Vec::new();
    for row in &table.rows {
        let mut cells = table.columns.iter().map(|column| table.cell(row, column));
        let code = cells.next().unwrap_or_default();
        let mut entry = typst::foundations::Dict::new();
        entry.insert("code".into(), text_value(&code));
        entry.insert(
            "qr".into(),
            if code.is_empty() {
                typst::foundations::Value::None
            } else {
                typst::foundations::Value::Bytes(typst::foundations::Bytes::new(qr_svg(&code)?))
            },
        );
        entry.insert(
            "lines".into(),
            typst::foundations::Value::Array(
                cells
                    .filter(|text| !text.is_empty())
                    .map(|text| text_value(&text))
                    .collect(),
            ),
        );
        labels.push(typst::foundations::Value::Dict(entry));
    }
    let mut input = typst::foundations::Dict::new();
    input.insert(
        "labels".into(),
        typst::foundations::Value::Array(labels.into_iter().collect()),
    );
    typeset(LABEL_TEMPLATE, input)
}

/// A QR code of this text, as SVG, which Typst draws as it is.
///
/// Error correction at M — the level most label printers' own software uses —
/// so a sticker scuffed in a fridge still scans.
pub fn qr_svg(payload: &str) -> Result<Vec<u8>> {
    let code = qrcode::QrCode::with_error_correction_level(payload.as_bytes(), qrcode::EcLevel::M)
        .map_err(|_| AppError::new("report.label_too_long").with("code", payload))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .quiet_zone(true)
        .build()
        .into_bytes())
}

/// Lay a page out with Typst, from one of the platform's own templates.
fn typeset(
    template: &'static str,
    input: typst::foundations::Dict,
) -> Result<typst_layout::PagedDocument> {
    use typst_as_lib::TypstEngine;

    let engine = TypstEngine::builder()
        .main_file(template)
        // Our own set, never the machine's fonts: a page that looks different
        // on a laptop and on a server is a page nobody can check.
        .fonts(crate::fonts::typst())
        .build();
    engine.compile_with_input(input).output.map_err(|err| {
        tracing::error!(error = ?err, "the report could not be typeset");
        AppError::internal("report.pdf_failed")
    })
}

/// A laid-out document, as a PDF.
///
/// A title such as `Lot 4 0 objects` holds what a viewer looks for that lost
/// its way in the file, and a check of a signature refuses such a page. So the
/// title says the same in other bytes, and so does everything else on the page.
fn written(document: &typst_layout::PagedDocument) -> Result<Vec<u8>> {
    typst_pdf::pdf(document, &typst_pdf::PdfOptions::default())
        .map(xlarge_pdf_words::without_words)
        .map_err(|err| {
            tracing::error!(error = ?err, "the typeset report could not be written as a pdf");
            AppError::internal("report.pdf_failed")
        })
}

/// A picture as it goes on the page. A JPEG stands in the file byte for byte,
/// its comments and its record of where it was taken with it. Where such a text
/// holds what a viewer takes for a part of the file, those texts are left out;
/// the colours and the way up stay. Any other picture is not touched.
fn quiet(picture: &[u8]) -> Vec<u8> {
    let has_words =
        picture.starts_with(&[0xff, 0xd8]) && xlarge_pdf_words::Rebuilt::finds_any(picture);
    let without = has_words.then(|| crate::pictures::without_metadata(picture));
    match without {
        Some(Ok(Some(without))) => without,
        _ => picture.to_vec(),
    }
}

/// One string, as Typst holds strings.
fn text_value(text: &str) -> typst::foundations::Value {
    typst::foundations::Value::Str(text.into())
}

/// The paper a printed page is set on.
///
/// A4 is every document this product printed before a counter receipt asked
/// for a roll (spec 088). The roll is 80 mm wide and as long as the sale;
/// measured on typst 0.15.1, where a page height of `auto` grows to the
/// content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    #[default]
    A4,
    /// An 80 mm till roll.
    Roll,
}

impl Paper {
    pub fn as_str(self) -> &'static str {
        match self {
            Paper::A4 => "a4",
            Paper::Roll => "roll",
        }
    }
}

impl std::str::FromStr for Paper {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "a4" => Ok(Paper::A4),
            "roll" => Ok(Paper::Roll),
            other => Err(AppError::new("report.unknown_paper")
                .with("paper", other)
                .on_field("paper")),
        }
    }
}
/// How many pages a PDF holds.
///
/// Counted from the clear text: a `/Type /Page` leaf, or, when the leaves are
/// not in the clear, the largest `/Count` on a `/Type /Pages` node. An
/// encrypted file is refused, because a page cannot embed it. Measured against
/// the PDFs Typst 0.15.1 writes and against a clear-text page object.
pub fn pdf_page_count(bytes: &[u8]) -> Result<usize> {
    let head = &bytes[..bytes.len().min(2048)];
    if !head.windows(5).any(|window| window == b"%PDF-") {
        return Err(AppError::new("report.not_a_pdf"));
    }
    if bytes.windows(8).any(|window| window == b"/Encrypt") {
        return Err(AppError::new("report.pdf_unreadable"));
    }
    let leaves = page_leaves(bytes);
    if leaves > 0 {
        return Ok(leaves);
    }
    let counted = pages_count(bytes);
    if counted > 0 {
        return Ok(counted);
    }
    Err(AppError::new("report.pdf_unreadable"))
}

/// `/Type /Page` that is a leaf, not the `/Type /Pages` tree.
fn page_leaves(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut from = 0usize;
    while let Some(at) = find_at(bytes, b"/Type", from) {
        let mut cursor = at + 5;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes[cursor..].starts_with(b"/Page") {
            let after = cursor + 5;
            let next = bytes.get(after).copied();
            if next.is_none_or(|byte| !byte.is_ascii_alphanumeric()) {
                count += 1;
            }
        }
        from = at + 5;
    }
    count
}

/// The largest `/Count` written on a `/Type /Pages` node, which is the root
/// of a tree whose leaves are not in the clear.
fn pages_count(bytes: &[u8]) -> usize {
    let mut largest = 0usize;
    let mut from = 0usize;
    while let Some(at) = find_at(bytes, b"/Type", from) {
        let mut cursor = at + 5;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes[cursor..].starts_with(b"/Pages") {
            let window = &bytes[cursor..(cursor + 80).min(bytes.len())];
            if let Some(count) = count_after(window) {
                largest = largest.max(count);
            }
        }
        from = at + 5;
    }
    largest
}

fn count_after(window: &[u8]) -> Option<usize> {
    let at = find_at(window, b"/Count", 0)?;
    let mut cursor = at + 6;
    while cursor < window.len() && window[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    let rest = &window[cursor..];
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()
}

fn find_at(bytes: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}
