//! What this module listens for: a customer's purchase is the moment points
//! are earned.
//!
//! A subscriber cannot refuse anything, so a card that is missing, inactive or
//! of another kind simply earns nothing; the sale or the order it follows is
//! already committed and must not be undone for a loyalty rule.

use serde_json::Value;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::event::SubscriberDef;

use crate::model::Earn;

async fn earn_on(ctx: &Ctx, payload: &Value, kind: &str, field: &str) -> Result<()> {
    let Some(document) = payload.get(field).and_then(Value::as_str) else {
        return Ok(());
    };
    let Some(company_id) = crate::actions::document_company(ctx, kind, document).await? else {
        return Ok(());
    };
    let Some(partner) = payload
        .get("partner")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|partner| !partner.is_empty())
    else {
        return Ok(());
    };
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE code FROM loyalty_card
             WHERE partner = type::record('partner', $partner)
                 AND company = type::record('company', $company)
                 AND kind = 'points' AND active = true
                 {READ_AND}
             ORDER BY created_at LIMIT 1"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("company", company_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .and_then(|response| response.check())
        .map_err(xlarge_platform::error::AppError::from)?;
    let codes: Vec<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let Some(code) = codes.into_iter().next() else {
        return Ok(());
    };
    crate::actions::earn(
        ctx,
        Earn {
            card: code,
            document_kind: kind.to_string(),
            document: document.to_string(),
        },
    )
    .await?;
    Ok(())
}

pub fn definitions() -> Vec<SubscriberDef> {
    vec![
        SubscriberDef {
            name: "loyalty.earns_on_a_counter_sale",
            event: "pos.sale_completed",
            summary: "Give a customer's points card what the counter sale earned",
            handler: |ctx, event| {
                Box::pin(async move {
                    // An event from before the till was taken away.
                    if !ctx.workspace_has("pos") {
                        return Ok(());
                    }
                    earn_on(&ctx, &event.payload, "sale", "sale").await
                })
            },
        },
        SubscriberDef {
            name: "loyalty.earns_on_an_order",
            event: "sales.order_confirmed",
            summary: "Give a customer's points card what the confirmed order earned",
            handler: |ctx, event| {
                Box::pin(async move { earn_on(&ctx, &event.payload, "order", "order").await })
            },
        },
    ]
}
