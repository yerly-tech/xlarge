//! Wires the payment module's pay link into the till (ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.
//! The till's test double is kept in step with this file: both open the
//! provider the workspace has on. Demo only while a trial is open.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_payment::published::{self, Opened};
use xlarge_module_pos::pay::{self, OnlinePay, PayAnswer};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};

fn answer(opened: Opened) -> PayAnswer {
    PayAnswer {
        payment: opened.id,
        link: opened.link,
        state: opened.state,
        amount_kurus: opened.amount_kurus,
    }
}

struct Door;

impl OnlinePay for Door {
    fn available<'a>(
        &'a self,
        ctx: &'a Ctx,
        currency: &'a str,
        amount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async move {
            Ok(!published::methods(ctx, "", currency, amount, false)
                .await?
                .is_empty())
        })
    }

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
            let seen = published::till_page(
                ctx,
                company,
                pay::PAYMENT_KIND,
                &pay::document_ref(sale),
                amount_kurus,
                currency,
            )
            .await
            .map_err(|why| {
                if why.code == "payment.no_method" {
                    AppError::new("pos.pay_off")
                } else {
                    why
                }
            })?;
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
