//! Taking an order prepayment, and the shop and course attempt rows.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::rows::{THROUGH_PAYMENT, settled};
use super::{
    Attempt, CAN_FINISH, Document, READ_AND, begin_with_key, collect, finish, settle_the_order,
};

use xlarge_module_sales::published::{OrderPrepay, money_of};

/// Eligible money, in the order currency's minor units. A linked part
/// remains eligible after a partial refund even though it cannot be delivered again.
pub(super) const KEPT: &str = "document_kind = 'order' AND document_id = $advance_id
    AND currency = $advance_currency AND (company ?? company:the) = type::record('company', $advance_company)
    AND state IN ['done','partly_refunded'] AND dealt_at = NONE
    AND (invoice_payment != NONE OR advance_due != NONE OR record::id(id) = $prepayment)
    AND (unrecorded ?? '') NOTINSIDE ['payment.paytr_given_back','payment.iyzico_late','payment.iyzico_twice','payment.iyzico_amount','payment.iyzico_no_place']";

pub(super) const LINKED: &str =
    "document_kind='order' AND document_id=$advance_id AND (invoice_payment!=NONE OR advance_due=false)
    AND (company ?? company:the)=type::record('company',$advance_company)";

use xlarge_module_invoice::published::{ADVANCE_BILLS, ADVANCE_RECEIPTS};

/// Once a part has a receipt, only its live balance counts. Before that,
/// keep the part and show any competing receipt on its bill separately.
pub(super) const PARTS: &str =
    "record::id(id) AS key, invoice_payment AS receipt, advance_due=false AS waiting,
    amount_kurus - refunded_kurus AS amount, created_at, test ?? false AS test";
pub(super) const UNWRITTEN: &str = "LET $unwritten = array::filter($parts, |$p| $p.receipt = NONE)";
pub(super) const BALANCE: &str = "
    LET $collected = array::filter($live, |$r| !$r.uncertain);
    LET $uncertain = math::sum(array::filter($live, |$r| $r.uncertain).amount);
    LET $total = math::sum($unwritten.amount) + math::sum($collected.amount)";

#[derive(Deserialize, SurrealValue)]
pub(super) struct Collection {
    pub receipt: String,
    pub amount: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize, SurrealValue)]
pub(super) struct Part {
    pub key: String,
    pub waiting: bool,
    pub receipt: Option<String>,
    pub amount: i64,
    pub test: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize, SurrealValue)]
pub(super) struct Balance {
    pub collected: Vec<Collection>,
    pub parts: Vec<Part>,
    pub total: i64,
    pub uncertain: i64,
    // Confirm returns an existing attempt even if only replacement
    // receipts hold money. A historical id contributes no value.
    payment: Option<String>,
}

pub(super) async fn received(ctx: &Ctx, head: &OrderPrepay, current: &str) -> Result<i64> {
    Ok(receipts(ctx, head, current).await?.total)
}

pub(super) async fn receipts(ctx: &Ctx, head: &OrderPrepay, current: &str) -> Result<Balance> {
    balance(
        ctx,
        &head.id,
        &head.company,
        &head.currency,
        head.places,
        current,
    )
    .await
}

pub(super) async fn balance(
    ctx: &Ctx,
    id: &str,
    company: &str,
    currency: &str,
    places: u32,
    current: &str,
) -> Result<Balance> {
    let (open, companies) = super::bound(ctx.handle());
    // Only the provider's return notices require the editor connection.
    // A company session cannot read payment_try, even for its own orders.
    let returned: Vec<String> = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM payment_try WHERE returned_at != NONE
         AND payment.document_kind='order' AND payment.document_id=$order
         AND (payment.company ?? company:the)=type::record('company',$company)
         AND {THROUGH_PAYMENT}"
        ))
        .bind(("order", id.to_owned()))
        .bind(("company", company.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await?
        .take(0)?;
    let mut response = ctx.handle().company_read().conn().query(format!(
        "LET $parts = (SELECT {PARTS} FROM payment_transaction WHERE {KEPT} {READ_AND}
            AND (provider != 'paytr' OR (provider_ref ?? record::id(id)) NOT IN $returned));
         LET $history = (SELECT record::id(id) AS key, invoice_payment FROM payment_transaction WHERE {LINKED} {READ_AND});
         LET $linked = $history.invoice_payment;
         LET $advance_bills = ({ADVANCE_BILLS});
         {UNWRITTEN}; {ADVANCE_RECEIPTS}; {BALANCE};
         RETURN {{ collected: $collected, parts: $parts, total: $total, uncertain: $uncertain, payment: $parts[0].key ?? $history[0].key }}"
    ))
        .bind(("returned", returned))
        .bind(("advance_id", id.to_owned()))
        .bind(("advance_company", company.to_owned()))
        .bind(("advance_currency", currency.to_owned()))
        .bind(("factor",10i64.saturating_pow(places)))
        .bind(("prepayment", current.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?.check()?;
    response
        .take::<Option<Balance>>(response.num_statements() - 1)?
        .ok_or_else(|| AppError::new("payment.stale"))
}

pub(super) async fn reconsider(ctx: &Ctx, id: &str) -> Result<()> {
    if ctx.is_read_only("sales")
        || ctx.is_read_only("invoice")
        || xlarge_module_sales::published::prepayments_due(ctx.handle(), vec![id.to_owned()])
            .await?
            .is_empty()
    {
        return Ok(());
    }
    let head = match xlarge_module_sales::published::order_prepay(ctx.handle(), id).await {
        Err(err) if err.code == "sales.order_has_no_lines" => return Ok(()),
        other => other?,
    };
    if head.state == "draft" && head.advance_minor.is_some_and(|n| n > 0) {
        super::confirm_advance(ctx, &head, "", false).await?;
    }
    Ok(())
}

/// Reuse the exact receipt calculation for each currency, including bills
/// whose original transaction was refunded or closed by the seller.
pub(super) async fn other_balances(
    ctx: &Ctx,
    id: &str,
    company: &str,
    currency: &str,
) -> Result<Vec<(String, u32, Balance)>> {
    let (open, companies) = super::bound(ctx.handle());
    let currencies: Vec<String> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE currency FROM payment_transaction WHERE document_kind='order'
         AND document_id=$order AND currency!=$currency
         AND (company ?? company:the)=type::record('company',$company)
         AND state IN ['done','partly_refunded','refunded'] {READ_AND} GROUP BY currency"
        ))
        .bind(("order", id.to_owned()))
        .bind(("company", company.to_owned()))
        .bind(("currency", currency.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    let mut held = Vec::new();
    for code in currencies {
        let places = xlarge_module_sales::published::places_of(ctx.handle(), &code).await?;
        let money = balance(ctx, id, company, &code, places, "").await?;
        if money.total > 0 {
            held.push((code, places, money));
        }
    }
    Ok(held)
}

pub(super) fn covered(asked: i64, paid: i64) -> bool {
    paid > 0 && asked.saturating_sub(paid) <= 1
}

pub(super) fn progress(ctx: &Ctx, head: &OrderPrepay, paid: i64) -> String {
    let asked = head.advance_minor.unwrap_or(head.gross_minor);
    let amount = |value| money_of(value, head.places).to_string();
    xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "payment.advance_progress",
        &[
            ("asked", &amount(asked)),
            ("paid", &amount(paid)),
            ("left", &amount((asked - paid).max(0))),
            ("currency", &head.currency),
        ],
    )
}

impl Balance {
    pub(super) fn waiting(&self) -> bool {
        self.parts.iter().any(|part| part.waiting)
    }

    pub(super) fn summary(&self, ctx: &Ctx, head: &OrderPrepay) -> String {
        if head.state == "cancelled"
            && self.total > 0
            && !self.waiting()
            && ctx.principal().portal.is_none()
        {
            return xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                "payment.cancelled_receipt",
                &[
                    ("amount", &money_of(self.total, head.places).to_string()),
                    ("currency", &head.currency),
                ],
            );
        }
        let mut summary = progress(ctx, head, self.total);
        self.explain_review(ctx, &head.currency, head.places, &mut summary);
        summary
    }

    fn explain_review(&self, ctx: &Ctx, currency: &str, places: u32, summary: &mut String) {
        if (self.waiting() || self.uncertain > 0) && ctx.principal().portal.is_none() {
            let warning = xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                if self.uncertain > 0 {
                    "payment.advance_check"
                } else {
                    "payment.advance_waiting"
                },
                &[
                    ("amount", &money_of(self.uncertain, places).to_string()),
                    ("currency", currency),
                ],
            );
            summary.push_str(" · ");
            summary.push_str(&warning);
        }
    }
}

/// Payment instructions remain on the order while its advance is due.
pub async fn order_instructions(ctx: &Ctx, order: &str) -> Result<Option<String>> {
    let head = xlarge_module_sales::published::order_prepay(ctx.handle(), order).await?;
    if ctx
        .principal()
        .portal
        .as_ref()
        .is_some_and(|partner| partner != &head.partner)
    {
        return Ok(None);
    }
    let balance = receipts(ctx, &head, "").await?;
    let paid = balance.total;
    let others = other_balances(ctx, order, &head.company, &head.currency).await?;
    let confirmed = head.state == "confirmed" && balance.payment.is_some();
    let text = if confirmed || head.state == "cancelled" || balance.waiting() {
        None
    } else {
        remaining_instructions(ctx, order, &head, paid).await?
    };
    let mut summary = if confirmed
        && let Some(asked) = head.advance_minor.filter(|n| *n > 0 && !covered(*n, paid))
    {
        xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "payment.advance_short",
            &[
                ("amount", &money_of(asked - paid, head.places).to_string()),
                ("currency", &head.currency),
            ],
        )
    } else if others.is_empty()
        && !balance.waiting()
        && (paid == 0
            || (head.advance_minor.is_none() && head.state != "cancelled")
            || (head.state == "confirmed" && balance.collected.len() <= 1))
    {
        return Ok(text);
    } else {
        balance.summary(ctx, &head)
    };
    for (code, places, held) in others {
        summary.push_str(" · ");
        summary.push_str(&xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "payment.advance_other",
            &[
                ("amount", &money_of(held.total, places).to_string()),
                ("currency", &code),
            ],
        ));
        held.explain_review(ctx, &code, places, &mut summary);
    }
    Ok(Some(match text {
        Some(text) => format!("{summary} · {text}"),
        None => summary,
    }))
}

async fn remaining_instructions(
    ctx: &Ctx,
    order: &str,
    head: &OrderPrepay,
    paid: i64,
) -> Result<Option<String>> {
    let payment = order_payment(ctx, order, head.quote.as_deref()).await?;
    if let Some(id) = payment {
        let attempt = super::load(ctx.handle(), &id).await?;
        // The edit was saved even if its replacement failed. Derive the
        // warning on every read, including the customer's copy of the quote.
        if attempt.state == "pending"
            && (head.state != "draft"
                || attempt.currency != head.currency
                || head
                    .advance_minor
                    .is_some_and(|amount| amount - paid != attempt.amount_kurus))
        {
            let code = if ctx.principal().portal.is_some() {
                "payment.advance_stale"
            } else if head.state != "draft" || head.advance_minor.is_none_or(|amount| amount <= 0) {
                "payment.advance_unavailable"
            } else if ctx.is_read_only("sales") {
                "payment.advance_sales_read_only"
            } else if ctx.is_read_only("payment") {
                "payment.advance_payment_read_only"
            } else if ctx.is_read_only("invoice") {
                "payment.advance_read_only"
            } else {
                "payment.advance_replace"
            };
            return Ok(Some(xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                code,
                &[],
            )));
        }
        if attempt.state == "pending"
            && super::enabled(ctx.handle(), &attempt.provider).await?
            && let Ok(Some(text)) = super::instructions(ctx, &id).await
        {
            return Ok(Some(text));
        }
    }
    if !super::methods(
        ctx,
        &head.company,
        &head.currency,
        head.advance_minor.unwrap_or(head.gross_minor) - paid,
        true,
    )
    .await?
    .is_empty()
    {
        return Ok(None);
    }
    Ok(Some(xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "payment.no_method",
        &[],
    )))
}

async fn order_payment(ctx: &Ctx, order: &str, quote: Option<&str>) -> Result<Option<String>> {
    let payment = super::existing_document(ctx.handle(), "order", order).await?;
    if payment.is_none()
        && let Some(quote) = quote
    {
        return super::existing_document(ctx.handle(), "quote", quote).await;
    }
    Ok(payment)
}

pub(super) async fn refresh_invoice(ctx: &Ctx, invoice: &str) -> Result<()> {
    if let Some(order) =
        xlarge_module_invoice::published::advance_order(ctx.handle(), invoice).await?
    {
        refresh_order(ctx, &order).await?;
    }
    Ok(())
}

/// Refresh only a request already sent. Editing a line never collects a charge.
pub async fn refresh_order(ctx: &Ctx, order: &str) -> Result<()> {
    refresh_balance(ctx, order, false).await
}

pub(super) async fn refresh_balance(ctx: &Ctx, order: &str, open_missing: bool) -> Result<()> {
    let head = match xlarge_module_sales::published::order_prepay(ctx.handle(), order).await {
        Err(err) if err.code == "sales.order_has_no_lines" => return Ok(()),
        other => other?,
    };
    let Some(amount) = head.advance_minor.filter(|amount| *amount > 0) else {
        return Ok(());
    };
    if head.state != "draft" {
        return Ok(());
    }
    let balance = receipts(ctx, &head, "").await?;
    if balance.waiting() {
        return Ok(());
    }
    let paid = balance.total;
    if covered(amount, paid) {
        return reconsider(ctx, order).await;
    }
    let amount = amount - paid;
    let payment = match order_payment(ctx, order, head.quote.as_deref()).await? {
        Some(id) => Some(super::load(ctx.handle(), &id).await?),
        None if open_missing => None,
        None => return Ok(()),
    };
    if payment.as_ref().is_some_and(|p| {
        p.state != "pending" || (p.amount_kurus == amount && p.currency == head.currency)
    }) {
        return Ok(());
    }
    let methods = super::methods(ctx, &head.company, &head.currency, amount, true).await?;
    if let Some(provider) = methods
        .iter()
        .find(|&&kind| payment.as_ref().is_some_and(|p| kind == p.provider))
        .or(methods.first())
    {
        begin_with_key(
            ctx,
            provider,
            Document {
                replacing: payment.as_ref(),
                ..Document::of("order", order)
            },
            amount,
            &head.currency,
            None,
        )
        .await?;
    } else if let Some(payment) = payment {
        retire(ctx, &payment).await?;
    }
    Ok(())
}

/// Take a prepayment on an order: begin it, and collect it when it is still
/// pending. One order has one open request. A finished one settles again,
/// which issues the down-payment invoice once. When that invoice is refused
/// after the money was taken, the refusal is the answer and the money stays
/// marked `unrecorded`: asking again finishes it.
pub async fn take_order(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
) -> Result<Attempt> {
    take_order_inner(ctx, order, amount_kurus, currency, None).await
}

/// Take an order's prepayment under its accepted quote's stable key. The key
/// is the attempt id, so a retry returns the same row before asking again.
pub async fn take_order_keyed(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
    key: &str,
) -> Result<Attempt> {
    take_order_inner(ctx, order, amount_kurus, currency, Some(key)).await
}

async fn take_order_inner(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
    key: Option<&str>,
) -> Result<Attempt> {
    let head = xlarge_module_sales::published::order_prepay(ctx.handle(), order).await?;
    let draft = if head.state == "draft"
        && let Some(asked) = head.advance_minor
    {
        let balance = receipts(ctx, &head, "").await?;
        if balance.waiting() && !covered(asked, balance.total) {
            return Err(AppError::new("payment.advance_waiting"));
        }
        Some(balance)
    } else {
        None
    };
    if let Some(attempt) = carry_payment(ctx, &head).await? {
        return Ok(attempt);
    }
    // A resumed acceptance may carry both the original amount and currency.
    let currency = if head.advance_minor.is_some() {
        head.currency.as_str()
    } else {
        currency
    };
    let mut replacing = None;
    let amount_kurus = head.advance_minor.unwrap_or(amount_kurus);
    let amount_kurus = if let Some(Balance {
        total: paid,
        payment: receipt,
        ..
    }) = draft
    {
        if covered(amount_kurus, paid) {
            let id = receipt.ok_or_else(|| AppError::new("payment.stale"))?;
            let seller = !ctx.principal().is_system()
                && ctx.principal().portal.is_none()
                && key.is_none_or(|value| {
                    value == ctx.handle().keyed_digest("sales.order-prepayment", order)
                });
            super::confirm_advance(ctx, &head, "", seller).await?;
            return super::load(ctx.handle(), &id).await;
        }
        amount_kurus - paid
    } else {
        amount_kurus
    };
    let mut current = None;
    if let Some(id) = super::existing_document(ctx.handle(), "order", order).await? {
        let payment = super::load(ctx.handle(), &id).await?;
        if payment.state == "pending"
            && (payment.amount_kurus != amount_kurus
                || payment.currency != currency
                || !super::enabled(ctx.handle(), &payment.provider).await?)
        {
            replacing = Some(payment);
        } else {
            current = Some(payment);
        }
    }
    let attempt = if let Some(payment) = current {
        payment
    } else {
        let company = super::document_company(ctx, "order", order).await?;
        let Some(provider) = super::methods(ctx, &company, currency, amount_kurus, true)
            .await?
            .into_iter()
            .next()
        else {
            if let Some(old) = &replacing {
                retire(ctx, old).await?;
            }
            return Err(AppError::new("payment.no_method").on_field("kind"));
        };
        // The original intent key may still identify the retired page.
        let mut key = key.filter(|key| replacing.as_ref().is_none_or(|old| old.id != *key));
        if let Some(original) = key
            && let Ok(row) = settled(ctx.handle(), original).await
            && (row.document_id == format!("closed:{order}:{original}")
                || (row.document_kind == "order"
                    && row.document_id == order
                    && row.state != "pending"))
        {
            key = None;
        }
        begin_with_key(
            ctx,
            provider,
            Document {
                replacing: replacing.as_ref(),
                ..Document::of("order", order)
            },
            amount_kurus,
            currency,
            key,
        )
        .await?
    };
    let attempt = match attempt.state.as_str() {
        "pending" => collect(ctx, &attempt.id).await?,
        "done" => finish(ctx, &attempt.id).await?,
        "partly_refunded" => return finish(ctx, &attempt.id).await,
        _ => return Ok(attempt),
    };
    if attempt.unrecorded.is_none()
        || !xlarge_module_sales::published::prepayments_received(
            ctx.handle(),
            vec![order.to_owned()],
        )
        .await?
        .is_empty()
    {
        return Ok(attempt);
    }
    // A draft still needs its invoice. Ask again for the full refusal,
    // including the names that the stored code alone cannot give.
    settle_the_order(ctx, &settled(ctx.handle(), &attempt.id).await?).await?;
    finish(ctx, &attempt.id).await
}

/// One attempt with the link and the document it belongs to. The shop and a
/// course read this instead of the payment tables.
#[derive(Debug, Clone, Deserialize, Serialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub id: String,
    pub state: String,
    pub amount_kurus: i64,
    pub fee_kurus: i64,
    pub refunded_kurus: i64,
    pub currency: String,
    pub provider: String,
    pub version: i64,
    pub link: String,
    pub document_kind: String,
    pub document_id: String,
    pub provider_ref: Option<String>,
    /// Whether this payment can still be used to deliver its document.
    pub can_finish: bool,
}

impl Opened {
    /// A shop or a course also accepts a pending bank transfer.
    pub fn can_order(&self) -> bool {
        self.can_finish || (self.state == "pending" && self.provider == "transfer")
    }
}

/// The attempt, including its link and document, whatever its company: the
/// module that asks holds the id on its own record, which it has read where
/// that record belongs. A booth's paid hold is not freed because somebody of
/// another company ran the pass that frees unpaid ones.
pub async fn opened(ctx: &Ctx, id: &str) -> Result<Opened> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus, fee_kurus, refunded_kurus,
                    currency, provider, version, link, document_kind, document_id, provider_ref,
                    ({CAN_FINISH}) AS can_finish
             FROM ONLY type::record('payment_transaction', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Opened> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// Of these payments, the ones whose money has been taken and not given back.
/// The shop asks for the carts that still wait for their order, which are every
/// company's, as [`opened`] does.
pub async fn paid_of(handle: &Handle, ids: Vec<String>) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id)
             FROM array::map($ids, |$id| type::record('payment_transaction', $id))
             WHERE {CAN_FINISH}"
        ))
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Drop a failed cart or course attempt so a later ask can open another.
/// A quote, an invoice, or an attempt that is not failed, stays.
pub async fn release_failed(ctx: &Ctx, id: &str) -> Result<()> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "DELETE type::record('payment_transaction', $id)
             WHERE state = 'failed' AND document_kind IN ['cart', 'course', 'event', 'event_booth']
             RETURN BEFORE",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let gone: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if gone.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    Ok(())
}

/// Preserve the page and provider orders for any late notice. A retired
/// order attempt frees its document slot, just like a closed cart page.
pub(super) fn retiring<'a>(ctx: &'a Ctx, payment: &Attempt) -> xlarge_platform::db::Guarded<'a> {
    let (open, companies) = super::bound(ctx.handle());
    ctx.handle()
        .guarded(format!(
            "LET $retired = (UPDATE type::record('payment_transaction', $old) SET state = 'failed',
             document_id = IF document_kind = 'order'
                 THEN string::concat('closed:', document_id, ':', $old) ELSE document_id END,
             version += 1
             WHERE state = 'pending' AND version = $seen {READ_AND} RETURN VALUE id);
             IF array::len($retired) = 0 {{ THROW '{{\"code\":\"payment.stale\"}}' }}"
        ))
        .bind("old", &payment.id)
        .bind("seen", payment.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
}

async fn retire(ctx: &Ctx, payment: &Attempt) -> Result<()> {
    retiring(ctx, payment).run().await.map(|_| ())
}

/// Use an accepted quote's money before requesting an advance. The
/// transaction itself moves, keeping its day, fee and provider order.
pub(crate) async fn carry_quote(ctx: &Ctx, order: &str) -> Result<Option<Attempt>> {
    let head = xlarge_module_sales::published::order_prepay(ctx.handle(), order).await?;
    carry_payment(ctx, &head).await
}

async fn carry_payment(
    ctx: &Ctx,
    head: &xlarge_module_sales::published::OrderPrepay,
) -> Result<Option<Attempt>> {
    let Some(quote) = head.quote.as_deref() else {
        return Ok(None);
    };
    let Some(id) = super::existing_document(ctx.handle(), "quote", quote).await? else {
        return Ok(None);
    };
    let payment = settled(ctx.handle(), &id).await?;
    if payment.can_finish {
        return finish(ctx, &id).await.map(Some);
    }
    if payment.state == "pending" {
        let paid = received(ctx, head, "").await?;
        let attempt = super::load(ctx.handle(), &id).await?;
        if head
            .advance_minor
            .is_some_and(|amount| amount - paid != payment.amount_kurus)
            || head.currency != payment.currency
            || !super::enabled(ctx.handle(), &payment.provider).await?
        {
            retire(ctx, &attempt).await?;
            return Ok(None);
        }
        return Ok(Some(attempt));
    }
    Ok(None)
}

/// A quote without a matching order stays visible until it is used or
/// someone reconciles it. A revision has its own identity.
pub(super) async fn place_quote(ctx: &Ctx, row: &super::Settled, posted: bool) -> Result<bool> {
    let h = ctx.handle();
    let quote = xlarge_module_sales::published::quote_to_pay(h, &row.document_id).await?;
    let review = || AppError::new("payment.quote_review");
    match quote.state.as_str() {
        "superseded" => return Err(AppError::new("payment.quote_revised")),
        "rejected" => return Err(AppError::new("payment.quote_refused")),
        "sent" | "accepted" => {}
        _ => return Err(review()),
    }
    let id = quote
        .order
        .ok_or_else(|| AppError::new("payment.quote_waiting"))?;
    let order = xlarge_module_sales::published::order_prepay(h, &id).await?;
    if order.state == "cancelled" {
        return Err(AppError::new("payment.order_cancelled"));
    }
    if order.company != super::transaction_company(ctx, &row.id).await?
        || order.partner != quote.partner
        || order.currency != row.currency
        || quote.currency != row.currency
        || order.gross_minor < row.amount_kurus
        || super::minor_of(quote.gross, quote.places)? < row.amount_kurus
        || (order.advance_minor.is_none()
            && super::existing_document(h, "order", &id).await?.is_some())
    {
        return Err(review());
    }
    if let Some(invoice) = xlarge_module_invoice::published::final_invoice(h, &id).await? {
        if invoice.currency != row.currency
            || !invoice.issued
            || invoice.cancelled
            || super::minor_of(invoice.open, invoice.places)? < row.amount_kurus
        {
            return Err(review());
        }
        super::record_the_invoice(ctx, row, &invoice.id, posted).await?;
        return Ok(true);
    }
    if order.state != "draft" {
        return Err(review());
    }
    ctx.refuse_read_only("sales", "payment.settle_order")?;
    ctx.refuse_read_only("invoice", "payment.settle_order")?;
    let (open, companies) = super::bound(h);
    let mut changed = h
        .guarded(format!(
            "UPDATE type::record('payment_transaction', $id) SET
             document_kind = 'order', document_id = $order,
             advance_due = true, unrecorded = NONE, version += 1
         WHERE document_kind = 'quote' AND version = $version
           AND {CAN_FINISH} AND invoice_payment = NONE {READ_AND}
         RETURN VALUE record::id(id)"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &row.id)
        .bind("order", &id)
        .bind("version", row.version)
        .run()
        .await?;
    if changed.answer::<Vec<String>>()?.is_empty() {
        // Another delivery, refund or review already moved the payment.
        return Ok(false);
    }
    let moved = settled(h, &row.id).await?;
    if moved.document_kind == "order" && moved.can_finish && moved.advance_due == Some(true) {
        return super::settle_or_mark(ctx, &moved, posted).await;
    }
    Ok(false)
}

/// A till can finish a trial here or give the customer a PayTR page.
/// After a stop, the existing payment returns the same page.
pub async fn till_page(
    ctx: &Ctx,
    company: &str,
    document_kind: &str,
    reference: &str,
    amount: i64,
    currency: &str,
) -> Result<Opened> {
    let available = super::methods(ctx, company, currency, amount, false).await?;
    let unavailable = || AppError::new("payment.no_method");
    let kind = *available.first().ok_or_else(unavailable)?;
    let begin = || {
        super::begin_in(
            ctx,
            company,
            kind,
            document_kind,
            reference,
            amount,
            currency,
        )
    };
    let mut payment = begin().await?;
    if payment.state == "failed" {
        release_failed(ctx, &payment.id).await?;
        payment = begin().await?;
    }
    let mut seen = opened(ctx, &payment.id).await?;
    if seen.state == "pending" {
        if !available.contains(&seen.provider.as_str()) {
            return Err(unavailable());
        }
        if seen.provider == "paytr" {
            seen.link = super::instructions(ctx, &seen.id)
                .await?
                .ok_or_else(unavailable)?;
        }
    }
    Ok(seen)
}
