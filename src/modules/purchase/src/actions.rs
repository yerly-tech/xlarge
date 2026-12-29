//! What this module publishes (spec 019): purchase orders, their lines, their
//! approval and what arrives for them, and material requests. The registry
//! turns each of these into an HTTP endpoint, an entry in the API document, a
//! tool an agent may call, and the action name a button carries.

use serde::Serialize;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    ApplyBillTerm, At, ById, DespatchNote, LineChange, NewBilling, NewBlanket, NewBlanketLine,
    NewEvaluation, NewLine, NewOrder, NewQuote, NewRequest, NewReturn, NewRfq, NewRfqLine,
    NewSupplierInvoice, NewSupplierPayment, NewSupplierPrice, OrderChange, OrderFilter, Ordering,
    Receiving, RequestFilter, StateFilter, SupplierPriceFilter, ToSupplier, VoidSupplierPayment,
};
use crate::{
    bill_hold, blankets, debit, intercompany, mailing, matrix, orders, payments, prices, requests,
    returns, rfqs, scorecards, supplier_invoices, terms,
};

pub(crate) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that leads the client to a record's own screen next.
fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What a workspace starts with: an order of any amount waits for a manager's
/// yes, until the workspace sets its own tiers (without a rule the subject is
/// blocked, and nothing could be bought at all).
pub async fn seed(handle: &Handle) -> Result<usize> {
    xlarge_platform::approval::ensure_default_policy(handle, orders::SUBJECT, &["manager"]).await?;
    Ok(1)
}

mod defs_blankets;
mod defs_orders;
mod defs_payments;
mod defs_requests;
mod defs_returns;
mod defs_rfqs;
mod subjects;

pub use subjects::SUBJECTS;

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = defs_orders::definitions();
    defs.extend(defs_requests::definitions());
    defs.extend(defs_rfqs::definitions());
    defs.extend(defs_returns::definitions());
    defs.extend(defs_payments::definitions());
    defs.extend(defs_blankets::definitions());
    defs.extend(matrix::definitions());
    defs
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[
            ("purchase.add_quote", "id", "rfq"),
            ("purchase.award", "id", "rfq_quote"),
            ("purchase.close_rfq", "id", "rfq"),
            ("purchase.hold_bill", "id", "purchase_order"),
            ("purchase.note_waybill", "id", "purchase_order"),
            ("purchase.open_rfq", "id", "rfq"),
            ("purchase.order_from_request", "id", "material_request"),
            ("purchase.order_from_rfq", "id", "rfq"),
            ("purchase.return_to_supplier", "receipt", "purchase_receipt"),
        ],
        current: &[
            "purchase.add_blanket",
            "purchase.add_rfq",
            "purchase.approve",
            "purchase.create_order",
            "purchase.evaluate",
            "purchase.set_supplier_price",
        ],
    };
