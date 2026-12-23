//! A combo on a quote or an order (spec 178, A25).
//!
//! The combo's price — a price rule when one matches, otherwise the list — is
//! spread over the chosen products in whole minor units, the remainder on the last
//! line. Each of those products is its own line. A line typed in by hand is
//! not this.

use rust_decimal::Decimal;
use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::actions::{self, base_of};
use crate::model::{NewLine, Quote};
use crate::orders::{self, Order};
use crate::prices;

use xlarge_module_products::published::ComboPick;

/// A combo added to a draft quote or a draft order. `id` is that document.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddCombo {
    pub id: String,
    pub combo: String,
    pub choices: Vec<ComboPick>,
}

struct Part {
    sku: String,
    price: Decimal,
    vat: Option<String>,
}

async fn parts(
    ctx: &Ctx,
    combo: &str,
    partner: &str,
    currency: &str,
    choices: &[ComboPick],
) -> Result<Vec<Part>> {
    let base = base_of(ctx).await?;
    if currency != base {
        return Err(AppError::new("sales.price_required").on_field("combo"));
    }
    let handle = ctx.handle();
    let named = combo.trim();
    let product = match xlarge_module_products::published::by_sku(handle, named).await? {
        Some(found) => found,
        None => xlarge_module_products::published::by_id(handle, named)
            .await?
            .ok_or_else(|| {
                AppError::not_found("sales.no_such_product")
                    .with("product", named)
                    .on_field("combo")
            })?,
    };
    let ids = xlarge_module_products::published::chosen(handle, &product.id, choices).await?;
    let (listed, combo_vat) = actions::listed_price(handle, &product.id).await?;
    let ruled = prices::for_sale(ctx, &product.id, Some(partner), Decimal::ONE, listed).await?;
    let price = ruled
        .or(listed)
        .ok_or_else(|| AppError::new("sales.price_required").on_field("combo"))?;
    let places = actions::places_of(handle, &base).await?;
    let shares = xlarge_module_products::published::spread(
        crate::cost::kurus_of(price, places)?,
        ids.len(),
    )?;
    let mut parts = Vec::with_capacity(ids.len());
    for (id, share) in ids.into_iter().zip(shares) {
        let found = xlarge_module_products::published::by_id(handle, &id)
            .await?
            .ok_or_else(|| {
                AppError::not_found("sales.no_such_product")
                    .with("product", &id)
                    .on_field("choices")
            })?;
        let (_, vat) = actions::listed_price(handle, &id).await?;
        parts.push(Part {
            sku: found.sku,
            price: prices::major_of(share, places),
            vat: vat.or_else(|| combo_vat.clone()),
        });
    }
    Ok(parts)
}

fn line(document: &str, part: &Part) -> NewLine {
    NewLine {
        id: document.to_string(),
        version: None,
        panel: None,
        product: Some(part.sku.clone()),
        variant: None,
        description: None,
        qty: Decimal::ONE,
        unit: None,
        unit_price: Some(part.price),
        discount: None,
        vat_code: part.vat.clone(),
    }
}

/// The chosen products, as lines of the draft quote, at the spread price.
pub async fn add_quote(ctx: &Ctx, input: AddCombo) -> Result<Quote> {
    let quote = actions::get(ctx.handle(), &input.id).await?;
    let chosen = parts(
        ctx,
        &input.combo,
        &quote.row.partner,
        &quote.row.currency,
        &input.choices,
    )
    .await?;
    for part in &chosen {
        actions::add_line(ctx, line(&quote.row.id, part)).await?;
    }
    actions::get(ctx.handle(), &quote.row.id).await
}

/// The same lines on a draft order.
pub async fn add_order(ctx: &Ctx, input: AddCombo) -> Result<Order> {
    let order = orders::get(ctx.handle(), &input.id).await?;
    let chosen = parts(
        ctx,
        &input.combo,
        &order.row.partner,
        &order.row.currency,
        &input.choices,
    )
    .await?;
    for part in &chosen {
        orders::add_line(ctx, line(&order.row.id, part)).await?;
    }
    orders::get(ctx.handle(), &order.row.id).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.add_combo",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a combo to a draft quote. Its price is spread over the chosen lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: AddCombo = xlarge_platform::wire::read(input)?;
                    actions::out(add_quote(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_order_combo",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a combo to a draft order. Its price is spread over the chosen lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: AddCombo = xlarge_platform::wire::read(input)?;
                    actions::out(add_order(&ctx, input).await?)
                })
            },
        },
    ]
}
