//! Wires the payment module's pay link into the till (ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.
//! The till's test double is kept in step with this file: both open the
//! provider the workspace has on. Demo only while a trial is open.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_payment::published::{self, Opened};
use xlarge_module_payment::settings;
use xlarge_module_pos::pay::{self, OnlinePay, PayAnswer};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::plan;

fn answer(opened: Opened) -> PayAnswer {
    PayAnswer {
        payment: opened.id,
        link: opened.link,
        state: opened.state,
        amount_kurus: opened.amount_kurus,
    }
}

/// The provider the workspace has turned on.
///
/// Demo only while a trial is open: a server of one's own refuses it. Then
/// iyzico, then a transfer. None of the three is `payment.provider_off`.
async fn provider_on(ctx: &Ctx) -> Result<&'static str> {
    if plan::trial_is_open(ctx).await? && turned_on(ctx, "demo").await? {
        return Ok("demo");
    }
    if turned_on(ctx, "iyzico").await? {
        return Ok("iyzico");
    }
    if turned_on(ctx, "transfer").await? {
        return Ok("transfer");
    }
    Err(AppError::new("payment.provider_off").on_field("kind"))
}

async fn turned_on(ctx: &Ctx, kind: &str) -> Result<bool> {
    Ok(settings::provider(ctx.handle(), kind)
        .await?
        .is_some_and(|row| row.enabled))
}

struct Door;

impl OnlinePay for Door {
    fn require_payment<'a>(&self, write: Guarded<'a>, payment: &str) -> Guarded<'a> {
        published::require_payment(write, payment, false)
    }

    fn open<'a>(
        &'a self,
        ctx: &'a Ctx,
        company: &'a str,
        sale: &'a str,
        amount_kurus: i64,
        currency: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move {
            let kind = provider_on(ctx).await?;
            let begun = published::begin_in(
                ctx,
                company,
                kind,
                pay::PAYMENT_KIND,
                &pay::document_ref(sale),
                amount_kurus,
                currency,
            )
            .await?;
            let mut seen = published::opened(ctx, &begun.id).await?;
            if seen.state == "failed" {
                // A failed cart can be dropped. Ignoring the error leaves the
                // failed attempt in place, and the till reports it cancelled.
                let _ = published::release_failed(ctx, &seen.id).await;
                let begun = published::begin_in(
                    ctx,
                    company,
                    kind,
                    pay::PAYMENT_KIND,
                    &pay::document_ref(sale),
                    amount_kurus,
                    currency,
                )
                .await?;
                seen = published::opened(ctx, &begun.id).await?;
            }
            Ok(answer(seen))
        })
    }

    fn read<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move { Ok(answer(published::opened(ctx, payment).await?)) })
    }

    fn pull<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move {
            let current = published::opened(ctx, payment).await?;
            if current.provider == "demo" && current.state == "pending" {
                published::collect(ctx, payment).await?;
            }
            Ok(answer(published::opened(ctx, payment).await?))
        })
    }
}

static DOOR: Door = Door;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    pay::wire(&DOOR);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_the_till_pay_link() {
        super::wire();
        assert!(xlarge_module_pos::pay::is_wired());
    }
}
