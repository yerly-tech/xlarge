//! What another module may ask of this one (contract rule 10).
//!
//! A shop cart or a public course opens one attempt, reads it, and collects
//! a demo. The statements that write `payment_transaction` stay in this
//! module. Quote and invoice pay links stay on this module's own screens.

pub use crate::engine::{
    Opened, Payer, adopt_cart, ask_before_the_money, begin, begin_cart, begin_in, booth_methods,
    checkout, collect, confirm_booth, confirm_ticket, instructions, methods, notice, opened,
    order_instructions, paid_of, payer_complete, pending_booth_transfer, refresh_order,
    release_failed, release_failed_cart, require_payment, resume_cart, take_order,
    take_order_keyed, ticket_methods, till_page, webhook,
};
pub use crate::model::NoticeIn;
/// How many places an amount in a currency has: a payment's amount is whole
/// minor units at these.
pub use xlarge_module_sales::published::places_of;
