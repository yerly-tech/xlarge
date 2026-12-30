//! A pay link for a draft sale (spec 178, `pos_online_payment`).
//!
//! The till asks the payment module through [`OnlinePay`], which the host
//! wires (ADR 0050). This module does not name that crate. The link is the
//! payment's own token. The sale closes only when that payment is paid. A
//! cancelled or expired link leaves the draft as it was.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};

use crate::counter;
use crate::model::{PayAsk, Paying, Sale};

/// How long a link stays open. The payment module has no expiry of its own.
const OPEN_FOR: chrono::Duration = chrono::Duration::minutes(15);

/// The payment module's document kind for a till sale.
///
/// A cart is the only kind whose amount the caller supplies and whose failed
/// attempt can be dropped, so a cancelled link can be opened again. The id is
/// `pos-sale:<sale>` so it does not collide with a shop cart.
pub const PAYMENT_KIND: &str = "cart";

/// The document id the payment module stores for one sale.
pub fn document_ref(sale: &str) -> String {
    format!("pos-sale:{}", sale.trim())
}

/// What the payment module answered about one link.
pub struct PayAnswer {
    pub payment: String,
    pub link: String,
    pub state: String,
    pub amount_kurus: i64,
}

/// The payment module, as the till asks it (ADR 0050).
///
/// `open` returns the attempt for this sale, including one that already
/// exists; the money is for `company`, the till's. `read` does not ask the
/// provider. `pull` asks, and a paid attempt stays paid.
pub trait OnlinePay: Send + Sync {
    fn available<'a>(
        &'a self,
        ctx: &'a Ctx,
        currency: &'a str,
        amount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>>;

    /// Recheck the payment when the goods leave the shelf.
    fn require_payment<'a>(&self, write: Guarded<'a>, payment: &str) -> Guarded<'a>;

    fn open<'a>(
        &'a self,
        ctx: &'a Ctx,
        company: &'a str,
        sale: &'a str,
        amount_kurus: i64,
        currency: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>>;

    fn read<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>>;

    fn pull<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>>;
}

/// The one implementation the host wired. A second `wire` is ignored.
static PORT: OnceLock<&'static dyn OnlinePay> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn OnlinePay) {
    let _ = PORT.set(port);
}

/// Whether the host has wired a payment module.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

pub(crate) fn port() -> Result<&'static dyn OnlinePay> {
    PORT.get()
        .copied()
        .ok_or_else(|| AppError::new("pos.pay_not_wired"))
}

/// The order total in whole kurus, half up. An amount that does not fit is
/// refused rather than truncated.
fn kurus(amount: Decimal, places: u32) -> Result<i64> {
    let rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    let factor = 10i64
        .checked_pow(places)
        .ok_or_else(|| AppError::new("pos.pay_amount"))?;
    let minor = (rounded * Decimal::from(factor))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    minor
        .to_i64()
        .ok_or_else(|| AppError::new("pos.pay_amount"))
}

/// The same rounding, for a kiosk order that is not a sale yet.
pub(crate) fn minor_units(amount: Decimal, places: u32) -> Result<i64> {
    kurus(amount, places)
}

/// Open a pay link for an amount that is not a draft sale yet: a kiosk order
/// the guest pays before staff confirm it. The document id is the order's.
pub(crate) async fn open_amount(
    ctx: &Ctx,
    till: &str,
    document: &str,
    amount_kurus: i64,
) -> Result<PayAnswer> {
    payable(ctx)?;
    may_ask_for_money(ctx)?;
    if amount_kurus <= 0 {
        return Err(AppError::new("pos.pay_amount"));
    }
    let (currency, _) = counter::currency(ctx).await?;
    let company = counter::till_company(ctx.handle(), till).await?;
    let answer = port()?
        .open(ctx, &company, document, amount_kurus, &currency)
        .await?;
    if answer.state == "failed" {
        return Err(AppError::new("pos.pay_cancelled"));
    }
    if answer.state != "done" && answer.amount_kurus != amount_kurus {
        return Err(AppError::new("pos.pay_amount"));
    }
    Ok(answer)
}

/// Hang a link that was opened for a kiosk order onto the sale staff accept
/// it onto, so the till's QR and `settle` are the same payment.
pub(crate) async fn attach(
    ctx: &Ctx,
    sale: &str,
    payment: &str,
    link: &str,
    amount_kurus: i64,
) -> Result<()> {
    let expires = ctx.now() + OPEN_FOR;
    remember(
        ctx,
        sale,
        &PayAnswer {
            payment: payment.to_string(),
            link: link.to_string(),
            state: "open".into(),
            amount_kurus,
        },
        "open",
        expires,
    )
    .await
}

#[derive(Debug, SurrealValue)]
struct Held {
    payment: String,
    link: String,
    amount_kurus: i64,
    state: String,
    expires_at: DateTime<Utc>,
}

async fn held(ctx: &Ctx, sale: &str) -> Result<Option<Held>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT payment, link, amount_kurus, state, expires_at FROM pos_pay_link
             WHERE sale = type::record('pos_sale', $sale)",
        )
        .bind(("sale", sale.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Held> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn remember(
    ctx: &Ctx,
    sale: &str,
    answer: &PayAnswer,
    state: &str,
    expires_at: DateTime<Utc>,
) -> Result<()> {
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE pos_pay_link SET
                 payment = $payment, link = $link, amount_kurus = $amount,
                 state = $state, expires_at = <datetime>$expires
             WHERE sale = type::record('pos_sale', $sale) AND state != 'paid');
             IF array::len($moved) = 0 {
                 CREATE pos_pay_link SET
                     sale = type::record('pos_sale', $sale),
                     payment = $payment, link = $link, amount_kurus = $amount,
                     state = $state, expires_at = <datetime>$expires;
             };",
        )
        .bind("sale", sale.to_string())
        .bind("payment", answer.payment.clone())
        .bind("link", answer.link.clone())
        .bind("amount", answer.amount_kurus)
        .bind("state", state.to_string())
        .bind("expires", expires_at)
        .run()
        .await?;
    Ok(())
}

async fn mark(ctx: &Ctx, sale: &str, state: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE pos_pay_link SET state = $state
             WHERE sale = type::record('pos_sale', $sale) AND state != 'paid';",
        )
        .bind("sale", sale.to_string())
        .bind("state", state.to_string())
        .run()
        .await?;
    Ok(())
}

/// Nobody is asked to pay for what this till may not finish: the order is the
/// till's, and its goods leave the shelf.
fn may_ask_for_money(ctx: &Ctx) -> Result<()> {
    ctx.ask_before_the_money("pos.open_pay_link", &["payment", "pos", "stock"])
}

pub(crate) async fn available(ctx: &Ctx, sale: &Sale) -> Result<bool> {
    if payable(ctx).is_err()
        || may_ask_for_money(ctx).is_err()
        || !sale.draft
        || sale.row.lines.is_empty()
    {
        return Ok(false);
    }
    let (currency, places) = counter::currency(ctx).await?;
    port()?
        .available(ctx, &currency, kurus(sale.due, places)?)
        .await
}

pub(crate) fn payable(ctx: &Ctx) -> Result<()> {
    if !ctx.workspace_has("payment") {
        return Err(AppError::new("pos.pay_off"));
    }
    if !is_wired() {
        return Err(AppError::new("pos.pay_not_wired"));
    }
    Ok(())
}

/// Close the draft for the amount the link was opened for, paid by card. The
/// customer has paid, so a refusal, such as a shelf that is read-only, leaves
/// the link as it is: it holds the draft's lines and its amount, and settling
/// it again finishes the sale, whichever session is open by then.
async fn close(ctx: &Ctx, sale: &Sale, amount_kurus: i64) -> Result<Sale> {
    let (_, places) = counter::currency(ctx).await?;
    if kurus(sale.due, places)? != amount_kurus {
        return Err(AppError::new("pos.pay_amount"));
    }
    counter::complete_paid(
        ctx,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: None,
            card: Some(sale.due),
            transfer: None,
        },
    )
    .await
}

/// Open a pay link for the draft's total, or close the sale when the payment
/// is already paid.
pub async fn open(ctx: &Ctx, id: &str) -> Result<Sale> {
    payable(ctx)?;
    let sale = counter::sale(ctx, id).await?;
    if !sale.draft {
        return Err(AppError::new("pos.not_a_draft"));
    }
    if sale.row.lines.is_empty() {
        return Err(AppError::new("pos.no_lines"));
    }
    may_ask_for_money(ctx)?;
    let (currency, places) = counter::currency(ctx).await?;
    let due = kurus(sale.due, places)?;
    let company =
        counter::document_company(ctx.handle(), "pos_sale", &sale.row.id, "pos.no_such_sale")
            .await?;
    let answer = port()?
        .open(ctx, &company, &sale.row.id, due, &currency)
        .await?;
    if answer.state != "failed" && answer.amount_kurus != due {
        return Err(AppError::new("pos.pay_amount"));
    }
    if answer.state == "failed" {
        return Err(AppError::new("pos.pay_cancelled"));
    }
    let expires = ctx.now() + OPEN_FOR;
    remember(ctx, &sale.row.id, &answer, "open", expires).await?;
    if answer.state == "done" {
        return close(ctx, &sale, answer.amount_kurus).await;
    }
    counter::sale(ctx, &sale.row.id).await
}

// An expiry is only the till's clock. Both states still hold the
// draft and allow a check with the provider.
fn settlement(state: &str) -> Result<Settlement> {
    match state {
        "paid" => Ok(Settlement::Close),
        "cancelled" => Err(AppError::new("pos.pay_cancelled")),
        "open" | "expired" => Ok(Settlement::Check),
        _ => Err(AppError::new("pos.pay_none")),
    }
}

enum Settlement {
    Close,
    Check,
}

/// Close the sale when the link's payment is paid. A cancelled or expired
/// link, or one still waiting, leaves the draft open.
pub async fn settle(ctx: &Ctx, ask: PayAsk) -> Result<Sale> {
    payable(ctx)?;
    let sale = counter::sale(ctx, &ask.id).await?;
    // A shortage was answered to the screen from before numbering.
    // Both that screen and a fresh one resume the same paid sale.
    if sale.paid_by.is_some()
        && (ask.version == sale.row.version || ask.version.checked_add(1) == Some(sale.row.version))
    {
        return counter::finish_sale(ctx, &sale).await;
    }
    if sale.row.version != ask.version {
        return Err(AppError::new("pos.stale").on_field("version"));
    }
    if sale.row.state == "completed" {
        return Ok(sale);
    }
    if !sale.draft {
        return Err(AppError::new("pos.not_a_draft"));
    }
    let Some(row) = held(ctx, &ask.id).await? else {
        return Err(AppError::new("pos.pay_none"));
    };
    if let Settlement::Close = settlement(&row.state)? {
        return close(ctx, &sale, row.amount_kurus).await;
    }
    // A payment that is already paid closes the sale even after the clock
    // we stored has passed. Asking again would be a second collection.
    let seen = port()?.read(ctx, &row.payment).await?;
    if seen.state == "done" {
        return close(ctx, &sale, seen.amount_kurus).await;
    }
    if row.expires_at <= ctx.now() {
        mark(ctx, &ask.id, "expired").await?;
        return Err(AppError::new("pos.pay_expired"));
    }
    // Asking may be what takes the money, so what the sale needs is asked first.
    may_ask_for_money(ctx)?;
    let pulled = port()?.pull(ctx, &row.payment).await?;
    match pulled.state.as_str() {
        "done" => close(ctx, &sale, pulled.amount_kurus).await,
        "failed" => {
            mark(ctx, &ask.id, "cancelled").await?;
            Err(AppError::new("pos.pay_cancelled"))
        }
        _ => Err(AppError::new("pos.pay_waiting")),
    }
}

/// Fill the pay link onto a sale a screen is about to show. No row, or a row
/// that is no longer open, leaves the QR off.
pub async fn show(ctx: &Ctx, sale: &mut Sale) -> Result<()> {
    sale.pay_link.clear();
    sale.pay_qr.clear();
    sale.pay_open = false;
    sale.editable = sale.draft;
    sale.can_settle = false;
    sale.paid_by = None;
    let Some(row) = held(ctx, &sale.row.id).await? else {
        return Ok(());
    };
    let next = settlement(&row.state);
    sale.editable = sale.draft && !matches!(next, Ok(Settlement::Check));
    sale.can_settle = sale.draft && next.is_ok();
    if sale.row.state == "completing" || row.state != "open" {
        // A stop after numbering leaves the finish button, without asking
        // the customer to scan an already paid code. An earlier version
        // called the link paid only once its sale was completed, so its own
        // half-finished sale never stands here.
        sale.pay_open = row.state == "paid" && sale.row.state == "completing";
        sale.paid_by = sale.pay_open.then_some(row.payment);
        sale.can_settle |= sale.paid_by.is_some();
        return Ok(());
    }
    sale.pay_open = true;
    // A trial is settled here at the counter. Only a payer page has a QR.
    if !row.link.starts_with("https://") && !row.link.starts_with("http://") {
        return Ok(());
    }
    sale.pay_link.clone_from(&row.link);
    sale.pay_qr = xlarge_platform::report::qr_svg(&row.link)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    Ok(())
}
