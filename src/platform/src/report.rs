//! One table, four ways out: a spreadsheet, a comma-separated file, a printed
//! page, and a roll of labels.
//!
//! The same rows a screen shows are the rows that leave the product. There is
//! no second query, no export-shaped copy of a list, and no module that writes
//! its own CSV: a module produces rows, the platform turns them into whatever
//! was asked for. The previous system had exports written four times, each with
//! its own idea of which columns mattered.

mod print;
mod render;
mod sheet;
mod table;

#[cfg(test)]
mod tests;

pub use print::{Paper, labels, pdf_page_count, qr_svg, to_labels, to_pdf};
pub use render::{Shape, render_off_worker, workbook_off_worker};
pub use sheet::{defused, to_csv};
pub use table::{Block, Column, Line, Table};

pub(crate) use sheet::starts_a_formula;
