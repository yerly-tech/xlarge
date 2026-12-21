//! A recorded JSON-RPC reply, read as a spreadsheet.
//!
//! This is not a client. Nothing here opens a socket, and a method other
//! than `search_read` is refused so a write is never sent. The 17.0
//! web-services page is still unverified; a live call waits until that
//! page is read.

use std::collections::HashSet;

use serde_json::{Map, Value};

use xlarge_platform::error::Result;
use xlarge_platform::import::MOST_ROWS;

use crate::sheet::{self, Table};

/// The transport method on the 18.0 web-services page. The call that may
/// be recorded under it is `search_read` only.
const TRANSPORT: &str = "call";
const READ: &str = "search_read";

/// The most columns the header union of one reply may hold.
const MOST_COLUMNS: usize = 256;
/// The most cells (rows times columns) one reply may become.
const MOST_CELLS: usize = 500_000;
/// The most bytes one text cell may hold.
const MOST_CELL_BYTES: usize = 64 * 1024;

/// Read a recorded reply. The bytes are the whole file.
pub fn read(bytes: &[u8]) -> Result<Table> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| sheet::file("erp_import.not_a_reply"))?;
    let Some(body) = value.as_object() else {
        return Err(sheet::file("erp_import.not_a_reply"));
    };
    if body.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(sheet::file("erp_import.not_a_reply"));
    }
    if !search_read_only(body) {
        return Err(sheet::file("erp_import.not_search_read"));
    }
    let Some(rows) = body.get("result").and_then(Value::as_array) else {
        return Err(sheet::file("erp_import.not_a_reply"));
    };
    if rows.len() > MOST_ROWS {
        return Err(sheet::file("erp_import.too_many_rows").with("most", MOST_ROWS));
    }
    let mut headers = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let Some(object) = row.as_object() else {
            return Err(sheet::file("erp_import.not_a_reply"));
        };
        for key in object.keys() {
            if seen.insert(key.as_str()) {
                if key.len() > MOST_CELL_BYTES {
                    return Err(
                        sheet::file("erp_import.cell_too_large").with("most", MOST_CELL_BYTES)
                    );
                }
                if headers.len() >= MOST_COLUMNS {
                    return Err(
                        sheet::file("erp_import.too_many_columns").with("most", MOST_COLUMNS)
                    );
                }
                headers.push(key.clone());
            }
        }
    }
    let cells = rows.len().saturating_mul(headers.len());
    if cells > MOST_CELLS {
        return Err(sheet::file("erp_import.too_many_cells").with("most", MOST_CELLS));
    }
    let mut grid = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(object) = row.as_object() else {
            return Err(sheet::file("erp_import.not_a_reply"));
        };
        let mut cells = Vec::with_capacity(headers.len());
        for header in &headers {
            cells.push(cell(object.get(header))?);
        }
        grid.push(cells);
    }
    // A comma file: the reply's numbers are already points, not the
    // decimal commas of a semicolon export.
    sheet::finish(headers, grid, b',')
}

/// True when the envelope names no method, or only `search_read`.
/// `execute` and `execute_kw` are the object-service wrappers; the method
/// they carry is the fifth argument, and that has to be `search_read`.
fn search_read_only(body: &Map<String, Value>) -> bool {
    if let Some(method) = body.get("method").and_then(Value::as_str)
        && method != TRANSPORT
        && method != READ
    {
        return false;
    }
    let Some(params) = body.get("params").and_then(Value::as_object) else {
        return true;
    };
    match params.get("method").and_then(Value::as_str) {
        None | Some(READ) => true,
        Some("execute" | "execute_kw") => object_method(params) == Some(READ),
        Some(_) => false,
    }
}

fn object_method(params: &Map<String, Value>) -> Option<&str> {
    params.get("args")?.as_array()?.get(4)?.as_str()
}

fn cell(value: Option<&Value>) -> Result<String> {
    match value {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => {
            if text.len() > MOST_CELL_BYTES {
                return Err(sheet::file("erp_import.cell_too_large").with("most", MOST_CELL_BYTES));
            }
            Ok(text.clone())
        }
        Some(Value::Number(number)) => Ok(number.to_string()),
        Some(_) => Err(sheet::file("erp_import.not_a_reply")),
    }
}
