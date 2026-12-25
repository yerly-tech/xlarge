//! The hosted card payment: asking iyzico for a page, and the signed notice
//! that finishes it.

use serde::Serialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::model::NoticeIn;
use crate::providers::Hosted;

use super::rows::{held, settled};
use super::{Attempt, finish, invoice_needs, load};

/// Who pays. Not stored on the transaction. The caller supplies `ip`.
#[derive(Clone)]
pub struct Payer {
    pub id: String,
    pub name: String,
    pub surname: String,
    pub email: String,
    pub identity_number: String,
    pub address: String,
    pub city: String,
    pub country: String,
    pub zip: String,
    pub ip: String,
}

/// The page the provider gave. Debug prints no address.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub url: String,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Page")
    }
}

/// Ask iyzico for a page. The attempt stays pending. The buyer is sent and
/// not stored. A second workspace's keys are not these keys.
pub async fn checkout(ctx: &Ctx, id: &str, payer: Payer, callback_url: &str) -> Result<Page> {
    let row = held(ctx.handle(), id).await?;
    if row.provider != "iyzico" || row.state != "pending" {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    let about = settled(ctx.handle(), &row.id).await?;
    invoice_needs(
        ctx,
        &about.document_kind,
        &about.document_id,
        about.amount_kurus,
    )
    .await?;
    let keys = merchant(ctx).await?;
    let live = crate::settings::is_live(ctx.handle(), "iyzico").await?;
    if !payer_complete(&payer) {
        return Err(AppError::new("payment.buyer_incomplete"));
    }
    if callback_url.trim().is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("callbackUrl"));
    }
    let started = crate::port::initialize(
        &keys,
        live,
        &xlarge_platform::iyzico::Checkout {
            conversation_id: row.id.clone(),
            amount_kurus: row.amount_kurus,
            callback_url: callback_url.trim().to_string(),
            buyer: xlarge_platform::iyzico::Buyer {
                id: payer.id.trim().to_string(),
                name: payer.name.trim().to_string(),
                surname: payer.surname.trim().to_string(),
                email: payer.email.trim().to_string(),
                identity_number: payer.identity_number.trim().to_string(),
                address: payer.address.trim().to_string(),
                city: payer.city.trim().to_string(),
                country: payer.country.trim().to_string(),
                zip: payer.zip.trim().to_string(),
                ip: payer.ip.trim().to_string(),
            },
        },
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 provider_ref = $provider_ref, version = version + 1",
        )
        .bind("id", row.id)
        .bind("provider_ref", started.token)
        .run()
        .await?;
    Ok(Page {
        url: started.payment_page_url,
    })
}

/// A signed iyzico notice. A bad signature writes nothing. A second notice
/// for a payment already done writes nothing and does not ask again. Done
/// only after the provider's own record matches the amount and our id.
pub async fn webhook(ctx: &Ctx, notice: NoticeIn) -> Result<Attempt> {
    let keys = merchant(ctx).await?;
    let event_type = notice.event_type.trim();
    let payment_id = notice.payment_id.trim();
    let conversation_id = notice.conversation_id.trim();
    let status = notice.status.trim();
    let signed = xlarge_platform::iyzico::webhook_ok(
        keys.secret(),
        notice.signature.as_deref(),
        event_type,
        payment_id,
        conversation_id,
        status,
    );
    if !signed {
        return Err(AppError::new("payment.bad_signature"));
    }
    if conversation_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("id"));
    }
    let row = held(ctx.handle(), conversation_id).await?;
    if row.state == "done" {
        return finish(ctx, &row.id).await;
    }
    if row.provider != "iyzico" || row.state != "pending" {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    let Some(token) = row.provider_ref.filter(|token| !token.is_empty()) else {
        return Err(AppError::new("payment.cannot_move").on_field("providerRef"));
    };
    if payment_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("paymentId"));
    }
    let live = crate::settings::is_live(ctx.handle(), "iyzico").await?;
    let retrieved = crate::port::retrieve(&keys, live, &token, &row.id).await?;
    let paid = status == "SUCCESS"
        && retrieved.payment_status == "SUCCESS"
        && retrieved.paid_kurus == row.amount_kurus
        && retrieved.conversation_id == row.id;
    // A signed notice that is not a full match writes nothing. `failed`
    // cannot move, so writing it here would freeze a payment a later
    // matching notice could still finish (spec 185).
    if !paid {
        return Err(AppError::new("payment.not_settled").on_field("status"));
    }
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', provider_payment_id = $payment, done_on = $day,
                 version = version + 1",
        )
        .bind("id", row.id.clone())
        .bind("payment", payment_id.to_string())
        .bind("day", ctx.today().to_string())
        .run()
        .await?;
    finish(ctx, &row.id).await
}

/// PayTR's notice for one payment, the form it posts as it came. Its order
/// number is our transaction's id. A wrong signature, another amount or
/// currency than the payment's, and a test's notice on a live store write
/// nothing. A failure leaves the payment pending, as another try may still
/// pay it. PayTR repeats a notice until it is answered: a payment that is no
/// longer pending is answered as it stands, and never paid a second time.
pub async fn paytr_notice(ctx: &Ctx, body: &[u8]) -> Result<Attempt> {
    let event = crate::providers::paytr(ctx.handle(), xlarge_platform::egress::current())
        .await?
        .webhook(&[], body)?;
    let attempt = load(ctx.handle(), &event.reference).await?;
    if attempt.provider != "paytr" {
        return Err(AppError::new("payment.cannot_move").on_field("provider"));
    }
    if attempt.state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    if attempt.state != "pending" || event.state != "done" {
        return Ok(attempt);
    }
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &attempt.currency).await?;
    if event.currency != attempt.currency || event.minor_at(places)? != attempt.amount_kurus {
        return Err(AppError::new("payment.not_settled").on_field("amountKurus"));
    }
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', done_on = $day, version = version + 1
             WHERE state = 'pending'",
        )
        .bind("id", attempt.id.clone())
        .bind("day", ctx.today().to_string())
        .run()
        .await?;
    finish(ctx, &attempt.id).await
}

fn payer_complete(payer: &Payer) -> bool {
    let email = payer.email.trim();
    let email_ok = matches!(email.find('@'), Some(at) if at > 0 && at + 1 < email.len());
    email_ok
        && !payer.id.trim().is_empty()
        && !payer.name.trim().is_empty()
        && !payer.surname.trim().is_empty()
        && !payer.identity_number.trim().is_empty()
        && !payer.address.trim().is_empty()
        && !payer.city.trim().is_empty()
        && !payer.country.trim().is_empty()
        && !payer.zip.trim().is_empty()
        && !payer.ip.trim().is_empty()
}

async fn merchant(ctx: &Ctx) -> Result<xlarge_platform::iyzico::Keys> {
    let Some(opened) = crate::settings::open_keys(ctx.handle()).await? else {
        return Err(AppError::new("payment.keys_missing"));
    };
    xlarge_platform::iyzico::Keys::new(opened.api_key, opened.secret)
        .map_err(|_| AppError::new("payment.keys_missing"))
}
