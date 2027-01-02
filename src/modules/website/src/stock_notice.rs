//! "Tell me when it is back" (gap B19). A customer who asked on their own
//! wishlist gets one mail when an order could hold the product again, and a
//! second restock sends nothing more for that wish. Goods that are held for
//! somebody else or past their day are not back.
//!
//! The hourly job is the module's own work, declared in `seed` outside the
//! once. It reads the shelves through stock's published answer and the
//! customer's address through partners', both only where the workspace was
//! granted them; a workspace without either sends nothing.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Outgoing};

#[derive(Debug, SurrealValue)]
struct Waiting {
    id: String,
    subject: String,
    product: String,
    name: String,
}

/// Send what is due: one mail per waiting wish whose product can be
/// bought.
/// Answers how many went.
pub async fn tell_waiting(ctx: &Ctx) -> Result<usize> {
    // Neither answer is required: without the shelves there is nothing to
    // ask, and without partners there is no address to send to.
    if !ctx.workspace_has("stock") || !ctx.workspace_has("partners") {
        return Ok(0);
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, subject, record::id(listing.product) AS product,
                    listing.product.name AS name
             FROM wish
             WHERE notify = true AND told_on = NONE
               AND listing.published = true AND listing.archived = false
             ORDER BY created_at
             LIMIT 500",
        )
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    let products: Vec<String> = waiting.iter().map(|wish| wish.product.clone()).collect();
    let there = crate::shop::for_sale(ctx.handle(), &products, &ctx.today().to_string()).await?;
    let mut sent = 0usize;
    for wish in waiting {
        if there.of(&wish.product) <= Decimal::ZERO {
            continue;
        }
        let Some(address) = address_of(ctx, &wish.subject).await? else {
            continue;
        };
        if !claim(ctx, &wish.id).await? {
            continue;
        }
        if let Err(err) = outgoing::queue(
            ctx,
            Outgoing {
                kind: "website.back_in_stock".into(),
                about: format!("wish:{}", wish.id),
                address,
                subject: letter(ctx, "website.mail.back_in_stock.subject", &wish.name),
                body: letter(ctx, "website.mail.back_in_stock.body", &wish.name),
                files: Vec::new(),
                draft: false,
                for_whom: Some(wish.subject.clone()),
            },
        )
        .await
        {
            release(ctx, &wish.id).await?;
            return Err(err);
        }
        sent += 1;
    }
    Ok(sent)
}

/// The customer's address, from the partner the wish names. A wish names
/// `partner:<id>`; anything else has no address here.
async fn address_of(ctx: &Ctx, subject: &str) -> Result<Option<String>> {
    let Some(id) = subject.strip_prefix("partner:") else {
        return Ok(None);
    };
    xlarge_module_partners::published::email_of(ctx.handle(), id).await
}

fn letter(ctx: &Ctx, code: &str, name: &str) -> String {
    xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), code, &[("name", name)])
}

/// Write the day the mail went, once. Two runners on the same wish find one.
async fn claim(ctx: &Ctx, id: &str) -> Result<bool> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "UPDATE type::record('wish', $id) SET told_on = time::now()
             WHERE notify = true AND told_on = NONE
             RETURN record::id(id) AS id",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// A mail that could not be queued leaves the wish waiting, not silent.
async fn release(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("UPDATE type::record('wish', $id) SET told_on = NONE")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}
