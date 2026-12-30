//! The hosted card payment: asking iyzico for a page, and the signed notice
//! that finishes it.

use serde::Serialize;
use xlarge_platform::company::{READ_AND, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};

use crate::model::NoticeIn;

use super::rows::{held, settled};
use super::{Attempt, can_be_recorded, finish};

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
    let cart = about.document_kind == "cart";
    can_be_recorded(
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
    if cart {
        // Claim the one initialization before calling out. A concurrent
        // press waits for its answer and never sends a second request. A claim
        // whose server stopped is free again after a minute, six times what
        // one call may take.
        let mut claim = ctx
            .handle()
            .guarded(
                "UPDATE type::record('payment_transaction', $id) SET checkout_page = '',
                   checkout_until = time::now() + 1m, version += 1
                 WHERE state = 'pending' AND provider_ref = NONE AND (checkout_page = NONE
                   OR (checkout_page = '' AND (checkout_until = NONE OR checkout_until < time::now())))
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &row.id)
            .run()
            .await?;
        if claim.take::<Vec<String>>(0)?.is_empty() {
            for _ in 0..100 {
                let current = held(ctx.handle(), id).await?;
                if current.state != "pending" || current.checkout_page.is_none() {
                    break;
                }
                if let Some(url) = current.checkout_page.filter(|url| !url.is_empty()) {
                    return Ok(Page { url });
                }
                ctx.handle().conn().query("SLEEP 50ms").await?.check()?;
            }
            return Err(AppError::new("iyzico.unreachable"));
        }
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
    .await;
    let started = match started {
        Ok(page) => page,
        Err(err) => {
            // Only this answer carries the page's address. Without it nobody
            // can pay there, so the next press may ask for a page again.
            if cart {
                ctx.handle()
                    .guarded(
                        "UPDATE type::record('payment_transaction', $id)
                    SET checkout_page = NONE, checkout_until = NONE, version += 1
                    WHERE state = 'pending' AND provider_ref = NONE AND checkout_page = ''",
                    )
                    .bind("id", &row.id)
                    .run()
                    .await?;
            }
            return Err(err);
        }
    };
    ctx.handle()
        .guarded(
            r#"LET $saved = (UPDATE type::record('payment_transaction', $id) SET
                 provider_ref = $provider_ref, checkout_page = $page ?? NONE,
                 checkout_until = IF $page THEN time::now() + duration::from_secs($seconds) ELSE NONE END,
                 version = version + 1
                 WHERE state = 'pending' AND (document_kind != 'cart' OR provider_ref = NONE)
                 RETURN VALUE id);
               IF array::len($saved) = 0 { THROW '{"code":"payment.already_started"}' }"#,
        )
        .bind("id", row.id)
        .bind("provider_ref", started.token)
        .bind("page", cart.then_some(&started.payment_page_url))
        .bind("seconds", started.page_seconds)
        .run()
        .await?;
    Ok(Page {
        url: started.payment_page_url,
    })
}

/// Reuse a cart page while it can still take a card. It ends when iyzico says
/// so, or when its own time has passed and iyzico knows of no payment on it.
/// Free the cart in the same write that retires the document key. The
/// conversation and token stay on this attempt for a signed notice that
/// arrives later.
pub async fn resume_cart(
    ctx: &Ctx,
    id: &str,
    cart: &str,
    release: Guarded<'_>,
) -> Result<Option<Page>> {
    let row = held(ctx.handle(), id).await?;
    let token = row
        .provider_ref
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    if row.provider != "iyzico" || row.state != "pending" {
        return Err(AppError::new("payment.cannot_move"));
    }
    let live = crate::settings::is_live(ctx.handle(), "iyzico").await?;
    // An answer that says nothing of this page, such as one about our keys,
    // ends here: a page that may have been paid is never given up on it.
    let result = crate::port::retrieve(&merchant(ctx).await?, live, &token, id).await?;
    if result.conversation_id != id || result.token != token {
        return Err(AppError::new("iyzico.refused"));
    }
    let page = row.checkout_page.filter(|url| !url.is_empty());
    let over = match result.payment_status.as_str() {
        "FAILURE" | "EXPIRED" => true,
        "PENDING" => row.checkout_over || page.is_none(),
        // The bank's own screen was opened and never finished. Whoever is
        // still on it has some minutes more.
        "INIT_THREEDS" | "CALLBACK_THREEDS" => row.checkout_long_over || page.is_none(),
        _ => false,
    };
    if !over {
        let url = page.ok_or_else(|| AppError::new("iyzico.refused"))?;
        return Ok(Some(Page { url }));
    }
    let (open, companies) = bound(ctx.handle());
    release
        .and(format!(
            r#"LET $retired = (UPDATE type::record('payment_transaction', $ended)
         SET state = 'failed', document_id = $history, checkout_page = NONE, checkout_until = NONE,
           version += 1
         WHERE document_kind = 'cart' AND document_id = $document AND provider = 'iyzico'
           AND provider_ref = $page_token AND state = 'pending' {READ_AND} RETURN VALUE id);
         IF array::len($retired) = 0 {{ THROW '{{"code":"payment.cannot_move","field":"state"}}' }}"#))
        .bind("ended", id)
        .bind("history", format!("closed:{cart}:{id}"))
        .bind("document", cart)
        .bind("page_token", token)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    Ok(None)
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
        notice.token.trim(),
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
    if row.provider != "iyzico" || !matches!(row.state.as_str(), "pending" | "failed") {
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
    if !paid {
        return Err(AppError::new("payment.not_settled").on_field("status"));
    }
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 unrecorded = IF state = 'failed' THEN 'payment.iyzico_late'
                     ELSE IF document_kind = 'event' THEN 'payment.ticket_unconfirmed'
                     ELSE IF document_kind = 'event_booth' THEN 'payment.booth_unconfirmed' ELSE unrecorded END,
                 provider_ref = IF state = 'failed' THEN NONE ELSE provider_ref END,
                 state = 'done', provider_payment_id = $payment, done_on = $day, checkout_page = NONE,
                 advance_due = IF document_kind = 'order' THEN true ELSE NONE END,
                 version = version + 1 WHERE provider_ref = $page_token AND (state = 'pending'
                   OR (state = 'failed' AND document_kind = 'cart' AND string::starts_with(document_id, 'closed:')))",
        )
        .bind("id", row.id.clone())
        .bind("page_token", token)
        .bind("payment", payment_id.to_string())
        .bind("day", ctx.today().to_string())
        .run()
        .await?;
    finish(ctx, &row.id).await
}

pub fn payer_complete(payer: &Payer) -> bool {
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
