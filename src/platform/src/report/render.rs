use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

use super::print::{to_labels, to_pdf};
use super::sheet::{to_csv, to_workbook, to_xlsx};
use super::table::Table;

/// What a caller asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Csv,
    Xlsx,
    Pdf,
    /// Labels for a label printer: one row to a sticker, a QR code of the
    /// first column on each. A PDF, like the printed page, sized for the roll.
    Label,
    /// A document the action wrote itself, such as an invoice's UBL-TR file
    /// (spec 020): its answer's `printed.xml`, handed over as it is.
    Xml,
    /// A file a person uploaded, such as a document's (spec 021): the
    /// attachment its answer's `printed.file` names, handed over as a download
    /// to whoever may read it.
    File,
}

impl Shape {
    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Csv => "csv",
            Shape::Xlsx => "xlsx",
            Shape::Pdf => "pdf",
            Shape::Label => "label",
            Shape::Xml => "xml",
            Shape::File => "file",
        }
    }

    /// What the file is called at the end, which is what it is, not what it
    /// was asked for as: labels are a PDF.
    pub fn extension(self) -> &'static str {
        match self {
            Shape::Label => "pdf",
            other => other.as_str(),
        }
    }

    /// What a browser should be told this is.
    pub fn content_type(self) -> &'static str {
        match self {
            Shape::Csv => "text/csv; charset=utf-8",
            Shape::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Shape::Pdf | Shape::Label => "application/pdf",
            Shape::Xml => "application/xml; charset=utf-8",
            // The attachment's own, recorded when it was uploaded.
            Shape::File => "application/octet-stream",
        }
    }
}

impl std::str::FromStr for Shape {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "csv" => Ok(Shape::Csv),
            "xlsx" => Ok(Shape::Xlsx),
            "pdf" => Ok(Shape::Pdf),
            "label" => Ok(Shape::Label),
            "xml" => Ok(Shape::Xml),
            "file" => Ok(Shape::File),
            other => Err(AppError::new("report.unknown_shape").with("shape", other)),
        }
    }
}
/// One table, whichever shape was asked for.
pub fn render(table: &Table, shape: Shape) -> Result<Vec<u8>> {
    match shape {
        Shape::Csv => Ok(to_csv(table).into_bytes()),
        Shape::Xlsx => to_xlsx(table),
        Shape::Pdf => to_pdf(table),
        Shape::Label => to_labels(table),
        // Written by the action, not drawn from a table: the export route
        // hands it over before it would render anything.
        Shape::Xml | Shape::File => Err(AppError::new("report.written_by_the_action")),
    }
}

/// How long one file's drawing may take: the same deadline a read has, so a
/// list of fifty thousand rows cannot hold a request for ever.
pub const RENDER_DEADLINE: Duration = crate::db::READ_DEADLINE;

/// Draw a table off the threads that answer requests, within
/// [`RENDER_DEADLINE`].
///
/// Typesetting fifty thousand labels is seconds of arithmetic. On a Tokio
/// worker that is seconds in which nothing else in the process runs, so the
/// work goes to a blocking thread and the caller waits for it no longer than
/// a read waits. A blocking thread cannot be interrupted; a drawing cut off
/// here still finishes in the background, but its caller is free at once.
pub async fn render_off_worker(table: Table, shape: Shape) -> Result<Vec<u8>> {
    off_worker_within(RENDER_DEADLINE, move || render(&table, shape)).await
}

/// The same for a spreadsheet of several sheets (spec 038).
pub async fn workbook_off_worker(tables: Vec<Table>) -> Result<Vec<u8>> {
    off_worker_within(RENDER_DEADLINE, move || to_workbook(&tables)).await
}

/// Run one drawing off the async workers, with `deadline` as its limit.
pub(super) async fn off_worker_within<T, F>(deadline: Duration, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let running = tokio::task::spawn_blocking(work);
    match tokio::time::timeout(deadline, running).await {
        Ok(joined) => joined.map_err(|err| {
            tracing::error!(error = %err, "the drawing of a report stopped");
            AppError::internal("report.render_failed")
        })?,
        Err(_) => {
            Err(AppError::took_too_long("report.render_too_long")
                .with("seconds", deadline.as_secs()))
        }
    }
}
