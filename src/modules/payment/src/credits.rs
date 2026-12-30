//! The workspace's credit wallet, bought through this module's engine
//! (spec 192, the `iap` row).
//!
//! A package is priced in whole minor currency units. Buying one opens a payment transaction
//! whose document is the purchase; when that transaction reaches `done`, the
//! purchase is paid once and the credits land on the wallet. The wallet and
//! its ledger are partners' tables, so the SMS, enrichment, mining and reveal
//! modules can spend from the same place without reaching into this one.

use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

/// What the credits screen shows: partners' wallet and the packages.
pub async fn shown(ctx: &Ctx) -> Result<xlarge_module_partners::published::Shown> {
    xlarge_module_partners::published::shown(ctx.handle()).await
}

/// What a person sends to buy one package.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Buy {
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub credits: i64,
    pub provider: String,
}

/// A purchase, and the transaction that pays for it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bought {
    pub purchase: xlarge_module_partners::published::Purchase,
    pub transaction: String,
    pub instructions: Option<String>,
    pub state: String,
}

/// Buy one package through the payment engine. The package names its own
/// price; a caller cannot invent one. A demo payment is collected at once;
/// every other provider waits for its own signed answer.
pub async fn buy(ctx: &Ctx, input: Buy) -> Result<Bought> {
    let package = xlarge_module_partners::published::PACKAGES
        .into_iter()
        .find(|package| package.credits == input.credits)
        .ok_or_else(|| AppError::new("payment.credit_package").on_field("credits"))?;
    // The purchase is kept before its payment is opened: asked before both.
    crate::engine::ask_before_the_money(ctx, "credit")?;
    if !crate::engine::credit_providers(ctx)
        .await?
        .contains(&input.provider.as_str())
    {
        return Err(AppError::new("payment.no_method").on_field("provider"));
    }
    let purchase = xlarge_module_partners::published::payment::open_purchase(
        ctx.handle(),
        package.credits,
        package.amount_kurus,
        package.currency,
    )
    .await?;
    let attempt = crate::engine::begin(
        ctx,
        &input.provider,
        "credit",
        &purchase.id,
        package.amount_kurus,
        package.currency,
    )
    .await?;
    let purchase =
        xlarge_module_partners::published::attach_payment(ctx.handle(), &purchase.id, &attempt.id)
            .await?;
    let attempt = if input.provider == "demo" {
        crate::engine::collect(ctx, &attempt.id).await?
    } else {
        attempt
    };
    let purchase = xlarge_module_partners::published::purchase(ctx.handle(), &purchase.id).await?;
    Ok(Bought {
        purchase,
        instructions: crate::engine::instructions(ctx, &attempt.id).await?,
        transaction: attempt.id,
        state: attempt.state,
    })
}
