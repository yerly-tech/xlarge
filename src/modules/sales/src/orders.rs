//! Sales orders (spec 015): what a customer asked to be delivered.
//!
//! An order has the lines a quote has, kept the same way — what each was
//! priced with and nothing worked out from it — so its totals are worked out by
//! the same arithmetic (`totals::work_out`). It is written by hand or from an
//! accepted quote, once per quote, numbered from its own gapless yearly series,
//! and moves from draft to confirmed, or is cancelled, by the database's own
//! state machine. What is reserved and shipped against it is stock's.

mod actions;
mod model;
mod read;
mod state;
mod write;

pub use actions::definitions;
pub use model::{NewOrder, Order, OrderChange, OrderLineView, OrderRow, OrderSummary};
pub use read::{get, list, of_quote};
pub use state::{
    cancel, confirm, settle_prepayment, settle_prepayment_checked, settle_priced_prepayment,
};
pub use write::{add_line, create, from_quote, line, remove_line, update, update_line};

pub(crate) use read::{lines_of, priced};
pub(crate) use write::{
    add_lines, create_with_id, lines_added, prepare_line, required_vat, the_series,
};

/// The order number series: SIP-2026-0001, counted again each year.
pub const SERIES: &str = "sales.order";
