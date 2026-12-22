use serde::{Deserialize, Serialize};

use super::print::Paper;

/// A column, as a screen and a spreadsheet both understand it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    /// The field in each row.
    pub field: String,
    /// What to call it. A code, translated before it gets here: a file a person
    /// opens in Excel has to say "Unvan", not "partners.field.name".
    pub label: String,
    /// Numbers right, words left. The only formatting decision a table makes.
    #[serde(default)]
    pub numeric: bool,
}

impl Column {
    pub fn new(field: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            label: label.into(),
            numeric: false,
        }
    }

    pub fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }
}

/// What is being exported: a title, some columns, and the rows themselves.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub title: String,
    pub columns: Vec<Column>,
    pub rows: Vec<serde_json::Value>,
    /// A line under the table: who asked for it, and when. Optional, because a
    /// spreadsheet somebody is about to sort does not want one.
    #[serde(default)]
    pub footer: Option<String>,
    /// How many rows this file holds when the list went on past what one file
    /// may carry. `None` means the file is the whole list.
    ///
    /// Every shape says so on its own face, because a file holding half a
    /// register and a file holding all of it look identical to whoever opens
    /// one, and the half is reconciled against as if it were the whole.
    #[serde(default)]
    pub cut_short: Option<usize>,
    /// The workspace's own logo, at the top of the printed page. Bytes rather
    /// than an id, because by the time a page is typeset the file store is no
    /// longer reachable — and a page that had to go and fetch something while
    /// it was being drawn is a page that can fail halfway.
    ///
    /// Never serialised: it is not part of what a table *is*, and a picture in
    /// the middle of a JSON body would be carried through every log and every
    /// error message that ever prints one.
    #[serde(skip)]
    pub logo: Option<Vec<u8>>,
    /// PDF files appended after the document, in order. Bytes, like the logo,
    /// so a page is drawn from what was already read and nothing is logged.
    #[serde(skip)]
    pub extra_pdfs: Vec<Vec<u8>>,
    /// What other modules put in the screen's slots, as the printed page says
    /// it: a line each, above the table (ADR 0025). An accreditation mark in
    /// phase 5 is one of these.
    #[serde(default)]
    pub marks: Vec<String>,
    /// What a document says about itself above its lines, a label and a value
    /// each: a quote's number, its customer, how long it stands. From the
    /// answer of the screen's own query (`printed.heading`), in the reader's
    /// words.
    #[serde(default)]
    pub heading: Vec<Line>,
    /// What it comes to, under its lines: the amount before tax, the tax by
    /// rate, the total (`printed.closing`).
    #[serde(default)]
    pub closing: Vec<Line>,
    /// What the page prints between its title and its footer, in the order a
    /// document's layout puts it (spec 038, `printed.blocks`). Empty is the
    /// page every document had before: the heading, the table, the closing.
    #[serde(default)]
    pub blocks: Vec<Block>,
    /// A word across every page, for a page that is not the document itself:
    /// a layout drawn before it was saved (spec 038). Nothing on a real one.
    #[serde(default)]
    pub watermark: Option<String>,
    /// Which paper the printed page uses. A4 unless a till asks for its roll
    /// (spec 088). A spreadsheet and a comma-separated file ignore it.
    #[serde(default)]
    pub paper: Paper,
    /// A QR code drawn under the totals, from this text. Bytes are made when
    /// the page is typeset, so a spreadsheet never carries the picture.
    /// Never serialised: it is not part of what a table is.
    #[serde(skip)]
    pub qr: Option<String>,
    /// The words beside that code, already in the reader's language.
    #[serde(skip)]
    pub qr_label: Option<String>,
}

/// A line printed beside a document's table: a label and what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub label: String,
    pub value: String,
}

/// One part of a printed page, in the order a layout puts the parts (spec
/// 038). Every document's page is built of these; a module that arranges its
/// own says which, and in what order, and the others get the platform's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Block {
    /// Labels and values on the left: what a document says about itself.
    Lines { lines: Vec<Line> },
    /// The rows, under the columns.
    Table,
    /// Labels and values on the right: what it comes to.
    Totals { lines: Vec<Line> },
    /// A paragraph, under its label when it has one.
    Text {
        #[serde(default)]
        label: Option<String>,
        text: String,
    },
    /// Who signs it: each label over a line to sign on and the name under
    /// it, side by side.
    Signatures { lines: Vec<Line> },
}

impl Table {
    pub fn new(
        title: impl Into<String>,
        columns: Vec<Column>,
        rows: Vec<serde_json::Value>,
    ) -> Self {
        Self {
            title: title.into(),
            columns,
            rows,
            footer: None,
            cut_short: None,
            logo: None,
            extra_pdfs: Vec::new(),
            marks: Vec::new(),
            heading: Vec::new(),
            closing: Vec::new(),
            blocks: Vec::new(),
            watermark: None,
            paper: Paper::A4,
            qr: None,
            qr_label: None,
        }
    }

    /// Draw this text as a QR code under the totals, with a label when one
    /// was given. An empty payload leaves the page as it was.
    pub fn with_qr(mut self, payload: impl Into<String>, label: Option<String>) -> Self {
        let payload = payload.into();
        if payload.is_empty() {
            self.qr = None;
            self.qr_label = None;
        } else {
            self.qr = Some(payload);
            self.qr_label = label.filter(|text| !text.is_empty());
        }
        self
    }

    /// The page's parts in a layout's order, in place of the heading, the
    /// table and the closing.
    pub fn with_blocks(mut self, blocks: Vec<Block>) -> Self {
        self.blocks = blocks;
        self
    }

    /// A word across every page: this is not the document itself.
    pub fn with_watermark(mut self, word: Option<String>) -> Self {
        self.watermark = word;
        self
    }

    /// Print on this paper. A4 is what every page used before a till's roll.
    pub fn with_paper(mut self, paper: Paper) -> Self {
        self.paper = paper;
        self
    }

    /// The page's parts, in order: the layout's, or the heading, the table
    /// and the closing.
    pub(super) fn parts(&self) -> Vec<Block> {
        if !self.blocks.is_empty() {
            return self.blocks.clone();
        }
        vec![
            Block::Lines {
                lines: self.heading.clone(),
            },
            Block::Table,
            Block::Totals {
                lines: self.closing.clone(),
            },
        ]
    }

    /// What a document says about itself above its lines.
    pub fn with_heading(mut self, heading: Vec<Line>) -> Self {
        self.heading = heading;
        self
    }

    /// What it comes to, under its lines.
    pub fn with_closing(mut self, closing: Vec<Line>) -> Self {
        self.closing = closing;
        self
    }

    /// Print what the screen's slots say above the table.
    pub fn with_marks(mut self, marks: Vec<String>) -> Self {
        self.marks = marks;
        self
    }

    /// Print it on this workspace's own paper.
    pub fn with_logo(mut self, logo: Option<Vec<u8>>) -> Self {
        self.logo = logo;
        self
    }

    /// Append these PDFs, in order, after the document. An empty list leaves
    /// the page as it was.
    pub fn with_extra_pdfs(mut self, extra_pdfs: Vec<Vec<u8>>) -> Self {
        self.extra_pdfs = extra_pdfs;
        self
    }

    pub fn with_footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    /// Say that the list went on and this is where the file stopped.
    pub fn cut_short_at(mut self, rows: usize) -> Self {
        self.cut_short = Some(rows);
        self
    }

    /// What a file that is not the whole list says about itself: the count it
    /// holds, and a `+`.
    ///
    /// A number and a sign, because this line is read by whoever opens the file
    /// and the file does not know their language. It is deliberately the last
    /// thing in the table rather than only in the printed page's footer: two of
    /// the three shapes never had a footer at all, which is how a file that
    /// stopped at fifty thousand rows looked complete in a spreadsheet.
    pub(super) fn ceiling_note(&self) -> Option<String> {
        self.cut_short.map(|rows| format!("… {rows}+"))
    }

    /// One cell, in a spreadsheet's own terms.
    ///
    /// A number is written as a number, so that a total at the bottom of
    /// somebody's spreadsheet adds up. Which values are numbers is the screen's
    /// declaration and not the JSON's: a decimal crosses the wire as a string
    /// (`docs/module-contract.md` rule 13), so deciding by the JSON type made
    /// every quantity and every amount a text cell — left aligned, flagged
    /// "number stored as text", and left out of `SUM`. The branch that wrote
    /// numbers was unreachable for exactly the columns it was written for.
    pub fn sheet_cell(&self, row: &serde_json::Value, column: &Column) -> Cell {
        match row.get(&column.field) {
            // A JSON fraction is a float already, so only a whole number can round.
            Some(serde_json::Value::Number(fraction)) if fraction.is_f64() => {
                Cell::Number(fraction.as_f64().unwrap_or_default())
            }
            Some(serde_json::Value::Number(number)) => {
                let text = number.to_string();
                as_a_sheet_number(&text).map_or(Cell::Text(text), Cell::Number)
            }
            Some(serde_json::Value::Bool(yes)) => Cell::Flag(*yes),
            _ => {
                let text = self.cell(row, column);
                match column.numeric.then(|| as_a_sheet_number(&text)).flatten() {
                    Some(number) => Cell::Number(number),
                    None => Cell::Text(text),
                }
            }
        }
    }

    /// One cell, as text. A missing field is empty rather than the word "null",
    /// which is what a person reading a spreadsheet expects.
    pub(super) fn cell(&self, row: &serde_json::Value, column: &Column) -> String {
        match row.get(&column.field) {
            None | Some(serde_json::Value::Null) => String::new(),
            Some(serde_json::Value::String(text)) => text.clone(),
            Some(serde_json::Value::Bool(yes)) => if *yes { "yes" } else { "no" }.to_string(),
            Some(other) => other.to_string(),
        }
    }
}

/// What one cell of a spreadsheet holds. Three kinds, because a spreadsheet has
/// three, and the choice between them is a decision a test can read rather than
/// a branch buried in the writing.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Number(f64),
    Flag(bool),
    Text(String),
}

/// A decimal as the number a spreadsheet can hold, or nothing.
///
/// A spreadsheet has no decimal: every number in one is a binary float, good
/// for about fifteen significant digits and no more. Quantities and amounts in
/// this product are decimals and cross the wire as text, so they are read back
/// here — and one that does not survive the crossing unchanged is left as text
/// rather than written as a number that is nearly right. A column that totals
/// to the wrong figure is worse than one that will not total at all.
fn as_a_sheet_number(text: &str) -> Option<f64> {
    use rust_decimal::prelude::{FromPrimitive, ToPrimitive};

    let exact: rust_decimal::Decimal = text.trim().parse().ok()?;
    let crossed = exact.to_f64()?;
    (rust_decimal::Decimal::from_f64(crossed)? == exact).then_some(crossed)
}
