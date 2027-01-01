//! What another module may ask of this one (contract rule 10).
//!
//! A shop cart or a public course opens one attempt, reads it, and collects
//! a demo. The statements that write `payment_transaction` stay in this
//! module. Quote and invoice pay links stay on this module's own screens.

pub use crate::engine::{
    Opened, Payer, adopt_cart, ask_before_the_money, begin, begin_cart, begin_in, booth_methods,
    checkout, collect, confirm_booth, confirm_ticket, instructions, methods, notice, opened,
    order_instructions, paid_of, payer_complete, refresh_order, release_failed,
    release_failed_cart, require_payment, resume_cart, take_order, take_order_keyed,
    ticket_methods, till_page, webhook,
};
pub use crate::model::NoticeIn;
/// How many places an amount in a currency has: a payment's amount is whole
/// minor units at these.
pub use xlarge_module_sales::published::places_of;

#[derive(Debug, Clone, Copy, serde::Deserialize, surrealdb::types::SurrealValue)]
pub struct Refund {
    pub taken: bool,
    pub partial: bool,
    pub purchase: bool,
}

impl Refund {
    pub fn message(self) -> &'static str {
        match (self.purchase, self.partial, self.taken) {
            (false, true, _) => "payment.refund.money_part",
            (false, false, _) => "payment.refund.money",
            (true, true, true) => "payment.refund.part_returned",
            (true, true, false) => "payment.refund.part_kept",
            (true, false, true) => "payment.refund.returned",
            (true, false, false) => "payment.refund.kept",
        }
    }
}

/// The outcome for the holder of a ticket or course enrolment. No payment
/// details leave this module. Older refunds did not record a decision.
pub async fn returned(
    handle: &xlarge_platform::db::Handle,
    payment: Option<&str>,
) -> xlarge_platform::error::Result<Option<Refund>> {
    use xlarge_platform::company::{READ_IN, bound};
    let Some(id) = payment else { return Ok(None) };
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT taken_back AS taken, (state = 'partly_refunded') AS partial, (refund_pending = false) AS purchase FROM ONLY type::record('payment_transaction',$id)
         WHERE refunded_kurus > 0 AND taken_back != NONE AND {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    Ok(response.take(0)?)
}
