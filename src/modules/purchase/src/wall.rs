//! The company wall for purchase orders, requests for quotation and supplier
//! invoices (spec 189).
//!
//! A row written before the field is `company:the`. A line, a receipt and an
//! offer are reached through the parent, which was already filtered.

use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

pub(crate) use xlarge_platform::company::READ_IN;

/// A line's parent order is this request's company. The line table is not
/// tagged; the order is. A row with no company yet is `company:the`.
pub(crate) const ORDER_IN: &str = "($xl_open = true OR \
     record::id(purchase_order.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The company stored on this document. A company this request cannot see is
/// the same as no document. The table is one of the four this module tags;
/// each statement is written here, so a caller's text never becomes the name.
pub(crate) async fn company_of(
    handle: &Handle,
    table: &str,
    id: &str,
    missing: &'static str,
) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let id = id.trim().to_string();
    let read = handle.company_read();
    // Each name is a literal in its own statement. The awaited response is what
    // the source scan follows to `.take`, so the binds stay on that statement.
    let mut response = match table {
        "purchase_order" => read
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) \
                 FROM type::record('purchase_order', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?,
        "rfq" => read
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) \
                 FROM type::record('rfq', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?,
        "purchase_invoice" => read
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) \
                 FROM type::record('purchase_invoice', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?,
        "material_request" => read
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) \
                 FROM type::record('material_request', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?,
        _ => return Err(AppError::not_found(missing).on_field("id")),
    };
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found(missing).on_field("id"))
}
