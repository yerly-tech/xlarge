//! What the tax authority asks of every document's file, for a world whose tests
//! are about something else: who sells, and why a line has no VAT.

use serde_json::json;
use xlarge_module_invoice::{fiscal, identity};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

/// The seller has the name and the number that every file carries.
pub(crate) async fn seller(ctx: &Ctx) -> Result<()> {
    identity::set(
        ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("an identity"),
    )
    .await
    .map(|_| ())
}

/// This customer's lines without VAT say why: 351, a sale that is no exemption.
pub(crate) async fn untaxed(ctx: &Ctx, customer: &str) -> Result<()> {
    let handle = ctx.handle();
    let position = fiscal::save(
        handle,
        serde_json::from_value(json!({ "name": customer, "exemptionCode": "351" }))
            .expect("a position"),
    )
    .await?;
    let found = identity::partner_fiscal(handle, customer).await?;
    identity::set_partner_fiscal(
        ctx,
        serde_json::from_value(json!({
            "id": customer, "version": found.version, "fiscalPosition": position.id,
        }))
        .expect("a change"),
    )
    .await
    .map(|_| ())
}
