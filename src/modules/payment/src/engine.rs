//! The provider trait, Demo, and a bank transfer a person confirms (spec 185).
//!
//! Demo answers whatever the test scripted, or a payment with no fee when the
//! script is empty. It opens no socket. A transfer stays pending until a
//! person confirms it, and shows an IBAN from `bank`. iyzico stays pending
//! until a signed notice is retrieved. The HTTP call lives in [`crate::port`],
//! which the host wires. The fee is stored beside the amount, never subtracted
//! from it.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::NoticeIn;
use crate::settings::kind_of;

/// One scripted Demo answer. `paid` false is a failure and keeps no fee.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub paid: bool,
    pub fee_kurus: i64,
}

static SCRIPT: Mutex<VecDeque<Step>> = Mutex::new(VecDeque::new());

fn with_script<T>(body: impl FnOnce(&mut VecDeque<Step>) -> T) -> T {
    let mut queue = SCRIPT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    body(&mut queue)
}

/// Queue the next Demo answer. Tests use this. An empty queue pays with no fee.
pub fn script(step: Step) {
    with_script(|queue| queue.push_back(step));
}

/// How many Demo answers are still queued.
pub fn scripted() -> usize {
    with_script(|queue| queue.len())
}

/// Drop queued Demo answers.
pub fn clear_script() {
    with_script(|queue| queue.clear());
}

/// Tests set this so `begin` and `refund` pause between the read and the
/// write. Two callers then hold the same row. Production leaves it off.
static OVERLAP: AtomicBool = AtomicBool::new(false);

/// Make the next `begin` or `refund` pause once between its read and its
/// write, so a test can overlap two of them. Off again when the test ends.
pub fn overlap_for_test(on: bool) {
    OVERLAP.store(on, Ordering::SeqCst);
}

/// Where `finish` stops in a test, as a crash would, before the rest of its
/// work: after the invoice payment, or after the fee entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    AfterPayment,
    AfterFee,
}

/// Stops armed by tests, each for one transaction, so tests side by side
/// never stop each other's. Production never arms one.
static STOPS: Mutex<Vec<(String, Stop)>> = Mutex::new(Vec::new());

/// Make the next `finish` of transaction `id` stop once at `at`.
pub fn stop_once_for_test(id: &str, at: Stop) {
    STOPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((id.to_string(), at));
}

fn stopped(id: &str, at: Stop) -> Result<()> {
    let mut stops = STOPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match stops
        .iter()
        .position(|(armed, stop)| armed == id && *stop == at)
    {
        Some(found) => {
            stops.remove(found);
            // A code the product already answers with, as bank's test stop does.
            Err(AppError::conflict("payment.stale"))
        }
        None => Ok(()),
    }
}

async fn overlap() {
    if !OVERLAP.load(Ordering::SeqCst) {
        return;
    }
    let mut pending = true;
    std::future::poll_fn(move |cx| {
        if pending {
            pending = false;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
}

fn next_step() -> Step {
    with_script(|queue| queue.pop_front()).unwrap_or(Step {
        paid: true,
        fee_kurus: 0,
    })
}

/// What a provider did with one attempt. The fee is not part of `paid`.
#[derive(Debug, Clone, Copy)]
pub struct Taken {
    pub paid: bool,
    pub fee_kurus: i64,
}

/// What `take` did. A transfer does not settle by being asked.
pub enum Reply {
    Settled(Taken),
    /// The money is not taken by asking. A transfer waits for a person.
    /// iyzico waits for a signed notice.
    Holding,
}

/// A provider this build can ask. The module owns the trait (ADR 0050).
pub trait Provider {
    fn kind(&self) -> &'static str;
    fn allows(&self, currency: &str) -> bool;
    fn take(&self, amount_kurus: i64) -> Result<Reply>;
    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64>;
}

/// Demo: the script, then a payment with no fee. No key and no socket.
pub struct Demo;

impl Provider for Demo {
    fn kind(&self) -> &'static str {
        "demo"
    }

    fn allows(&self, currency: &str) -> bool {
        currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic())
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        let step = next_step();
        if !step.paid {
            return Ok(Reply::Settled(Taken {
                paid: false,
                fee_kurus: 0,
            }));
        }
        if step.fee_kurus < 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Settled(Taken {
            paid: true,
            fee_kurus: step.fee_kurus,
        }))
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(asked_kurus)
    }
}

/// Havale/EFT. Asking it does not take the money: a person confirms, and a
/// refund is that person recording the minor units returned.
pub struct Transfer;

impl Provider for Transfer {
    fn kind(&self) -> &'static str {
        "transfer"
    }

    fn allows(&self, currency: &str) -> bool {
        currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic())
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(asked_kurus)
    }
}

/// iyzico. `initialize` sends TRY, so nothing else is allowed. Asking does
/// not finish the payment: checkout and a signed notice do. No refund call
/// is documented, so giving money back is refused here.
pub struct Iyzico;

impl Provider for Iyzico {
    fn kind(&self) -> &'static str {
        "iyzico"
    }

    fn allows(&self, currency: &str) -> bool {
        currency == "TRY"
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, _still_kurus: i64, _asked_kurus: i64) -> Result<i64> {
        Err(AppError::new("payment.refund_not_with_iyzico"))
    }
}

/// A hosted provider whose start, refund and webhook are
/// [`crate::providers`]'s. The engine holds a payment for its signed answer.
pub struct Hosted(&'static str);

impl Provider for Hosted {
    fn kind(&self) -> &'static str {
        self.0
    }

    fn allows(&self, currency: &str) -> bool {
        currency == "TRY"
            || (currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic()))
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Err(AppError::new("payment.refund_at_provider"))
    }
}

fn provider_for(kind: &str) -> Result<Box<dyn Provider>> {
    match kind_of(kind)? {
        "demo" => Ok(Box::new(Demo)),
        "transfer" => Ok(Box::new(Transfer)),
        "iyzico" => Ok(Box::new(Iyzico)),
        other => Ok(Box::new(Hosted(other))),
    }
}

/// One attempt, in whole minor currency units.
#[derive(Debug, Clone, Deserialize, Serialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub id: String,
    pub state: String,
    pub amount_kurus: i64,
    pub fee_kurus: i64,
    pub refunded_kurus: i64,
    pub currency: String,
    pub provider: String,
    pub version: i64,
}

const ATTEMPT_FIELDS: &str = "record::id(id) AS id, state, amount_kurus, fee_kurus, \
     refunded_kurus, currency, provider, version";

/// Open a pending attempt. Demo only while a trial is open. The currency has
/// to be one the provider allows. One document has one transaction: a second
/// ask returns that row, even when the provider or the amount differs.
pub async fn begin(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
    amount_kurus: i64,
    currency: &str,
) -> Result<Attempt> {
    begin_with_key(
        ctx,
        provider,
        document_kind,
        document_id,
        amount_kurus,
        currency,
        None,
    )
    .await
}

/// Open a pending attempt under a caller's stable idempotency key.
pub async fn begin_keyed(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
    amount_kurus: i64,
    currency: &str,
    key: &str,
) -> Result<Attempt> {
    begin_with_key(
        ctx,
        provider,
        document_kind,
        document_id,
        amount_kurus,
        currency,
        Some(key),
    )
    .await
}

async fn begin_with_key(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
    amount_kurus: i64,
    currency: &str,
    key: Option<&str>,
) -> Result<Attempt> {
    let document_id = document_id.trim();
    if key.is_some_and(|key| key.trim().is_empty() || key.chars().count() > 128) {
        return Err(AppError::new("payment.bad_idempotency_key").on_field("idempotencyKey"));
    }
    if !payable_document(document_kind) || document_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("documentKind"));
    }
    if let Some(existing) = existing_document(ctx.handle(), document_kind, document_id).await? {
        return load(ctx.handle(), &existing).await;
    }
    let kind = kind_of(provider)?;
    let currency = currency.trim().to_ascii_uppercase();
    // The provider box is not `Send`. Drop it before the next await.
    if !provider_for(kind)?.allows(&currency) {
        return Err(AppError::new("payment.currency").on_field("currency"));
    }
    if amount_kurus <= 0 {
        return Err(AppError::new("payment.refund_state").on_field("amountKurus"));
    }
    if !enabled(ctx.handle(), kind).await? {
        return Err(AppError::new("payment.provider_off").on_field("kind"));
    }
    if kind == "demo" && !xlarge_platform::plan::trial_is_open(ctx).await? {
        return Err(AppError::new("payment.demo_live"));
    }
    let id = key.map(str::to_string).unwrap_or_else(ids::new_id);
    let link = ids::new_id();
    // A transfer has nothing to show until the document's company named an
    // account IBAN for this currency. That IBAN is copied onto the transfer,
    // so one named later does not change what it shows. The reference is the
    // tail of our id.
    let (reference, iban) = if kind == "transfer" {
        let company = document_company(ctx, document_kind, document_id).await?;
        let iban = crate::settings::iban_for(ctx.handle(), &company, &currency).await?;
        (short_reference(&id), iban)
    } else {
        (String::new(), String::new())
    };
    let fee_profile = fee_profile_of(ctx.handle(), kind).await?;
    // The document check above can miss a row another begin is inserting.
    // The pause is only on in a test, so two of them meet the unique index.
    overlap().await;
    let inserted = ctx
        .handle()
        .guarded(
            "CREATE type::record('payment_transaction', $id) SET
                 state = 'pending', amount_kurus = $amount, fee_kurus = 0,
                 refunded_kurus = 0, currency = $currency, provider = $provider,
                 document_kind = $document_kind, document_id = $document_id,
                 link = $link,
                 fee_profile = IF $fee_profile = '' THEN NONE ELSE $fee_profile END,
                 reference = IF $reference = '' THEN NONE ELSE $reference END,
                 iban = IF $iban = '' THEN NONE ELSE $iban END",
        )
        .bind("id", id.clone())
        .bind("amount", amount_kurus)
        .bind("currency", currency)
        .bind("provider", kind)
        .bind("document_kind", document_kind)
        .bind("document_id", document_id.to_string())
        .bind("link", link)
        .bind("fee_profile", fee_profile)
        .bind("reference", reference)
        .bind("iban", iban)
        .run()
        .await;
    if let Err(err) = inserted {
        // The other begin wrote the document's one row. Return that row
        // instead of the index error. A duplicate link with no document
        // row is still the database error.
        if err.code == "db.duplicate"
            && let Some(existing) =
                existing_document(ctx.handle(), document_kind, document_id).await?
        {
            return load(ctx.handle(), &existing).await;
        }
        return Err(err);
    }
    load(ctx.handle(), &id).await
}

/// The company a payment for this document is made to: the company of the
/// invoice, quote or sales order, read through the company wall. A document
/// of a kind every company shares (a shop cart, a course, an event), and one
/// this request does not see, is paid to the company the request works in.
async fn document_company(ctx: &Ctx, kind: &str, id: &str) -> Result<String> {
    let handle = ctx.handle();
    let found = match kind {
        "invoice" => match xlarge_module_invoice::published::company_of(handle, id).await {
            Ok(company) => Some(company),
            Err(err) if err.code == "invoice.no_such_invoice" => None,
            Err(err) => return Err(err),
        },
        "quote" => xlarge_module_sales::published::company_of_quote(handle, id).await?,
        "order" => xlarge_module_sales::published::order_to_deliver(handle, id)
            .await?
            .map(|order| order.company),
        _ => None,
    };
    match found {
        Some(company) => Ok(company),
        None => xlarge_platform::company::write_company(handle, None),
    }
}

fn short_reference(id: &str) -> String {
    let start = id.len().saturating_sub(8);
    id[start..].to_ascii_uppercase()
}

/// Ask the provider and move a pending attempt to `done` or `failed`.
/// A second call after `done` changes nothing and does not ask again.
pub async fn collect(ctx: &Ctx, id: &str) -> Result<Attempt> {
    let attempt = load(ctx.handle(), id).await?;
    if attempt.state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    if attempt.state != "pending" {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    // The provider box is not `Send`. Drop it before the next await, and
    // again before the write that follows `take`.
    if !provider_for(&attempt.provider)?.allows(&attempt.currency) {
        return Err(AppError::new("payment.currency").on_field("currency"));
    }
    if !enabled(ctx.handle(), &attempt.provider).await? {
        return Err(AppError::new("payment.provider_off").on_field("kind"));
    }
    if attempt.provider == "demo" && !xlarge_platform::plan::trial_is_open(ctx).await? {
        return Err(AppError::new("payment.demo_live"));
    }
    let taken = match provider_for(&attempt.provider)?.take(attempt.amount_kurus)? {
        Reply::Settled(taken) => taken,
        Reply::Holding => return Ok(attempt),
    };
    let state = if taken.paid { "done" } else { "failed" };
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = $state, fee_kurus = $fee, version = version + 1",
        )
        .bind("id", attempt.id.clone())
        .bind("state", state)
        .bind("fee", taken.fee_kurus)
        .run()
        .await?;
    if state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    load(ctx.handle(), &attempt.id).await
}

/// A person confirms a pending transfer. A second confirmation of one that
/// is already `done` changes nothing. Any other provider is refused.
pub async fn confirm(ctx: &Ctx, id: &str) -> Result<Attempt> {
    let attempt = load(ctx.handle(), id).await?;
    if attempt.provider == "transfer" && attempt.state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    if attempt.provider != "transfer" || attempt.state != "pending" {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', version = version + 1",
        )
        .bind("id", attempt.id.clone())
        .run()
        .await?;
    finish(ctx, &attempt.id).await
}

/// What a transfer's pay page shows: the workspace's account IBAN and a short
/// reference. Not the company's subscription IBAN.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub iban: String,
    pub reference: String,
    pub state: String,
    pub amount_kurus: i64,
    pub currency: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct NoticeRow {
    state: String,
    provider: String,
    currency: String,
    amount_kurus: i64,
    reference: Option<String>,
    iban: Option<String>,
}

/// The IBAN and reference for one transfer: the IBAN copied onto it when it
/// was prepared, whatever has been named since. A
/// transfer with no copy is `payment.iban_currency`.
pub async fn notice(ctx: &Ctx, id: &str) -> Result<Notice> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT state, provider, currency, amount_kurus, reference, iban
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<NoticeRow> = response.take(0).map_err(AppError::from)?;
    let Some(row) = found else {
        return Err(AppError::not_found("payment.cannot_move").on_field("id"));
    };
    if row.provider != "transfer" {
        return Err(AppError::new("payment.cannot_move").on_field("provider"));
    }
    let Some(reference) = row.reference.filter(|text| !text.is_empty()) else {
        return Err(AppError::new("payment.cannot_move").on_field("reference"));
    };
    let Some(iban) = row.iban.filter(|text| !text.is_empty()) else {
        return Err(AppError::new("payment.iban_currency").on_field("iban"));
    };
    Ok(Notice {
        iban,
        reference,
        state: row.state,
        amount_kurus: row.amount_kurus,
        currency: row.currency,
    })
}

/// Give back part or all of what is still taken. The fee stays as it was.
///
/// A settlement that recorded an invoice payment gives that payment back in
/// the same transaction: a part lowers the amount it holds, and a full refund
/// voids it as the invoice's own void does. The invoice's open amount and
/// payment state therefore come back, and the posting intake
/// (`xlarge_module_invoice::published::to_post`) reports the smaller or
/// voided payment, so the ledger run reverses what it posted.
pub async fn refund(ctx: &Ctx, id: &str, asked_kurus: i64) -> Result<Attempt> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    let attempt = load(ctx.handle(), id).await?;
    if !matches!(attempt.state.as_str(), "done" | "partly_refunded") {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    let still = attempt.amount_kurus - attempt.refunded_kurus;
    let given = provider_for(&attempt.provider)?.give_back(still, asked_kurus)?;
    // A quote or an order records no invoice payment: its refund stays what
    // it was. An invoice's payment comes back with the money.
    let row = settled(ctx.handle(), &attempt.id).await?;
    let invoice = match (row.document_kind.as_str(), row.invoice_payment.as_deref()) {
        ("invoice", Some(payment)) if !payment.is_empty() => {
            let invoice =
                xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                    .await?;
            Some((payment.to_string(), decimal_of(given, invoice.places)?))
        }
        _ => None,
    };
    let invoice_write = match invoice {
        Some((payment, amount)) => {
            Some(xlarge_module_invoice::published::payment_refunded(ctx, &payment, amount).await?)
        }
        None => None,
    };
    // A second refund may have read this same row. The pause is only on in a
    // test. The write adds inside the database and keeps the version this
    // read saw, so the second sum cannot replace the first.
    overlap().await;
    let (open, companies) = xlarge_platform::company::bound(ctx.handle());
    let mut body = String::from(
        "LET $taken = (UPDATE type::record('payment_transaction', $id) SET
             state = IF (refunded_kurus + $given) = amount_kurus
                 THEN 'refunded' ELSE 'partly_refunded' END,
             refunded_kurus = refunded_kurus + $given,
             version = version + 1
         WHERE version = $version
         RETURN VALUE id);
         IF array::len($taken) = 0 { THROW '{\"code\":\"payment.stale\",\"field\":\"version\"}' };",
    );
    if let Some(written) = &invoice_write {
        body.push_str(written.statement);
    }
    let mut guarded = ctx
        .handle()
        .guarded(body)
        .bind("id", attempt.id.clone())
        .bind("given", given)
        .bind("version", attempt.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies);
    if let Some(written) = invoice_write {
        guarded = guarded.bind(written.bind, written.values);
    }
    guarded.run().await?;
    load(ctx.handle(), &attempt.id).await
}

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
                 state = 'done', provider_payment_id = $payment, version = version + 1",
        )
        .bind("id", row.id.clone())
        .bind("payment", payment_id.to_string())
        .run()
        .await?;
    finish(ctx, &row.id).await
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

#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    id: String,
    state: String,
    amount_kurus: i64,
    provider: String,
    provider_ref: Option<String>,
}

async fn held(handle: &Handle, id: &str) -> Result<Held> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, provider, provider_ref
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Held> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

async fn enabled(handle: &Handle, kind: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE enabled FROM ONLY type::record('payment_provider', $kind)")
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    let enabled: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(enabled.unwrap_or(false))
}

/// Whole minor units as a decimal of `places`.
pub fn decimal_of(minor: i64, places: i64) -> Result<Decimal> {
    Ok(Decimal::from(minor) / scale_of(places)?)
}

/// A decimal amount as whole minor units. An amount with more places than the
/// currency writes, or one that does not fit in an `i64`, is refused.
pub fn minor_of(amount: Decimal, places: i64) -> Result<i64> {
    let scale = scale_of(places)?;
    if amount.normalize().scale() > places_of(places)? {
        return Err(AppError::new("payment.amount_places"));
    }
    let minor = (amount * scale).normalize();
    if minor.scale() > 0 {
        return Err(AppError::new("payment.amount_places"));
    }
    minor
        .to_i64()
        .ok_or_else(|| AppError::new("payment.amount_places"))
}

fn places_of(places: i64) -> Result<u32> {
    let places = u32::try_from(places).map_err(|_| AppError::new("payment.amount_places"))?;
    if places > 8 {
        return Err(AppError::new("payment.amount_places"));
    }
    Ok(places)
}

fn scale_of(places: i64) -> Result<Decimal> {
    let mut scale = Decimal::ONE;
    for _ in 0..places_of(places)? {
        scale *= Decimal::from(10);
    }
    Ok(scale)
}

/// The pay link for one quote or invoice. The amount is what is still owed,
/// in that document's currency. A link already opened is returned as it is.
pub async fn open_link(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
) -> Result<Attempt> {
    let document_id = document_id.trim();
    if !matches!(document_kind, "quote" | "invoice") || document_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("documentKind"));
    }
    if let Some(existing) = existing_document(ctx.handle(), document_kind, document_id).await? {
        return load(ctx.handle(), &existing).await;
    }
    let (currency, places, amount) = if document_kind == "quote" {
        let quote = xlarge_module_sales::published::quote_to_pay(ctx.handle(), document_id).await?;
        if quote.gross <= Decimal::ZERO {
            return Err(AppError::new("payment.nothing_due"));
        }
        (quote.currency, quote.places, quote.gross)
    } else {
        let invoice =
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), document_id).await?;
        if !invoice.issued || invoice.open <= Decimal::ZERO {
            return Err(AppError::new("payment.nothing_due"));
        }
        (invoice.currency, invoice.places, invoice.open)
    };
    begin(
        ctx,
        provider,
        document_kind,
        document_id,
        minor_of(amount, places)?,
        &currency,
    )
    .await
}

/// The link a quote or invoice screen shows. Missing input, and a document
/// with no transaction yet, are an empty list: the screen still opens.
pub async fn for_document(ctx: &Ctx, input: &serde_json::Value) -> Result<Vec<LinkView>> {
    let Some((kind, id)) = asked(input) else {
        return Ok(Vec::new());
    };
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT link, state FROM payment_transaction
             WHERE document_kind = $kind AND document_id = $id ORDER BY id LIMIT 1",
        )
        .bind(("kind", kind))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One pay link, as the screen lists it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub link: String,
    pub state: String,
}

fn field<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn asked(input: &serde_json::Value) -> Option<(String, String)> {
    let kind = match field(input, "documentKind") {
        Some(kind @ ("quote" | "invoice")) => kind,
        _ if field(input, "quote").is_some() => "quote",
        _ if field(input, "invoice").is_some() => "invoice",
        _ => return None,
    };
    let id = ["documentId", "document_id", kind, "id"]
        .iter()
        .find_map(|key| field(input, key))?;
    Some((kind.to_string(), id.to_string()))
}

/// A row that has reached `done`, with what a payment and a fee need.
#[derive(Debug, Deserialize, SurrealValue)]
struct Settled {
    id: String,
    state: String,
    amount_kurus: i64,
    fee_kurus: i64,
    provider: String,
    document_kind: String,
    document_id: String,
    invoice_payment: Option<String>,
    fee_profile: Option<String>,
    fee_posted: bool,
}

async fn settled(handle: &Handle, id: &str) -> Result<Settled> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, fee_kurus, provider,
                    document_kind, document_id, invoice_payment, fee_profile, fee_posted
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Settled> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// The first time an invoice payment reaches `done`, record what the customer
/// paid. A miss — no such invoice, or nothing left open — leaves the
/// transaction `done` and writes nothing, so a later delivery can try again.
/// A fee that cannot be posted stays unposted. Neither failure moves the version.
///
/// A settlement delivered twice, at the same moment or after a stop half way,
/// pays the invoice once and posts the fee once. The fee is posted under a
/// key made from this transaction, and the ledger keeps one entry per key.
/// The invoice payment is written in the same transaction that names it on
/// this row, and only while the row names none.
async fn finish(ctx: &Ctx, id: &str) -> Result<Attempt> {
    let row = settled(ctx.handle(), id).await?;
    if row.state != "done" {
        return load(ctx.handle(), id).await;
    }
    // A second delivery may have read this same row. The pause is only on in
    // a test.
    overlap().await;
    let profile = row.fee_profile.clone().unwrap_or_default();
    let posted = !row.fee_posted
        && row.fee_kurus > 0
        && !profile.trim().is_empty()
        && ctx.workspace_has("accounting")
        && post_the_fee(ctx, &row, profile.trim()).await;
    stopped(&row.id, Stop::AfterFee)?;
    let paid_already = row
        .invoice_payment
        .as_deref()
        .is_some_and(|payment| !payment.is_empty());
    let mut marked = false;
    if row.document_kind == "invoice" && !paid_already {
        marked = record_the_invoice(ctx, &row, posted).await;
    }
    stopped(&row.id, Stop::AfterPayment)?;
    if posted && !marked {
        ctx.handle()
            .guarded(
                "UPDATE type::record('payment_transaction', $id) SET
                     fee_posted = true, version = version + 1
                 WHERE fee_posted = false",
            )
            .bind("id", row.id.clone())
            .run()
            .await?;
    }
    if row.document_kind == "order" {
        settle_the_order(ctx, &row).await?;
    }
    if row.document_kind == "credit" {
        xlarge_module_partners::published::payment::settle_purchase(ctx.handle(), &row.document_id)
            .await?;
    }
    load(ctx.handle(), id).await
}

/// The prepayment is done: issue its down-payment invoice and confirm the order.
async fn settle_the_order(ctx: &Ctx, row: &Settled) -> Result<()> {
    xlarge_module_invoice::published::issue_down_payment(
        ctx,
        &row.document_id,
        &row.id,
        row.amount_kurus,
    )
    .await?;
    xlarge_module_sales::published::settle_prepayment(ctx, &row.document_id).await?;
    Ok(())
}

/// What a write answers when another delivery already named this row's
/// invoice payment: nothing more is recorded.
const PAID_ALREADY: &str = r#"{"code":"payment.cannot_move","field":"invoicePayment"}"#;

/// Record what the customer paid and name it on the row, in one transaction,
/// only while the row names no payment yet. A fee just posted is marked in
/// that same write. Whether this call wrote it.
async fn record_the_invoice(ctx: &Ctx, row: &Settled, posted: bool) -> bool {
    let Ok(invoice) =
        xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id).await
    else {
        return false;
    };
    let Ok(amount) = decimal_of(row.amount_kurus, invoice.places) else {
        return false;
    };
    let method = if row.provider == "transfer" {
        "transfer"
    } else {
        "card"
    };
    let Ok((payment, written)) = xlarge_module_invoice::published::payment_unwritten(
        ctx,
        xlarge_module_invoice::published::NewPayment {
            id: invoice.id,
            paid_on: ctx.today().to_string(),
            amount,
            method: method.to_string(),
            reference: Some(row.id.clone()),
        },
    )
    .await
    else {
        return false;
    };
    ctx.handle()
        .guarded(format!(
            "LET $taken = (UPDATE type::record('payment_transaction', $id) SET
                 invoice_payment = $payment, fee_posted = fee_posted OR $posted,
                 version = version + 1
             WHERE (invoice_payment ?? '') = '' RETURN VALUE id);
             IF array::len($taken) = 0 {{ THROW '{PAID_ALREADY}' }};
             {}",
            written.statement
        ))
        .bind("id", row.id.clone())
        .bind("payment", payment)
        .bind("posted", posted)
        .bind(written.bind, written.values)
        .run()
        .await
        .is_ok()
}

async fn post_the_fee(ctx: &Ctx, row: &Settled, profile: &str) -> bool {
    let places = match row.document_kind.as_str() {
        "invoice" => {
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                .await
                .map(|invoice| invoice.places)
        }
        "quote" => xlarge_module_sales::published::quote_to_pay(ctx.handle(), &row.document_id)
            .await
            .map(|quote| quote.places),
        _ => return false,
    };
    let Ok(places) = places else {
        return false;
    };
    let Ok(fee) = decimal_of(row.fee_kurus, places) else {
        return false;
    };
    // One key per settlement: a second delivery finds the first one's entry.
    matches!(
        xlarge_module_accounting::published::post_fee_once(
            ctx,
            &format!("payment_fee:{}", row.id),
            profile,
            &ctx.today().to_string(),
            "payment fee",
            fee,
        )
        .await,
        Ok(Some(_))
    )
}

async fn existing_document(handle: &Handle, kind: &str, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM payment_transaction
             WHERE document_kind = $kind AND document_id = $id ORDER BY id LIMIT 1",
        )
        .bind(("kind", kind.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn fee_profile_of(handle: &Handle, kind: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE fee_profile FROM ONLY type::record('payment_provider', $kind)")
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// A quote, an invoice, an order prepayment, a shop cart, a public course, an
/// event registration (`event`), a booth booking (`event_booth`) or a credit
/// purchase. The two event kinds are not one document: a notice has to tell
/// a ticket from a booth. The pay link that looks up a document's own amount
/// stays quote and invoice.
fn payable_document(kind: &str) -> bool {
    matches!(
        kind,
        "quote" | "invoice" | "order" | "cart" | "course" | "event" | "event_booth" | "credit"
    )
}

/// The first enabled provider, in the order demo, transfer, iyzico.
async fn enabled_provider(ctx: &Ctx) -> Result<String> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE record::id(id) FROM payment_provider WHERE enabled = true")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    for kind in ["demo", "transfer", "iyzico"] {
        if ids.iter().any(|id| id == kind) {
            return Ok(kind.to_string());
        }
    }
    Err(AppError::new("payment.provider_off").on_field("kind"))
}

/// Take a prepayment on an order: begin it, and collect it when it is still
/// pending. One order has one transaction. A finished one settles again,
/// which issues the down-payment invoice once.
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
    let provider = enabled_provider(ctx).await?;
    let attempt =
        begin_with_key(ctx, &provider, "order", order, amount_kurus, currency, key).await?;
    if attempt.state == "pending" {
        collect(ctx, &attempt.id).await
    } else if attempt.state == "done" {
        finish(ctx, &attempt.id).await
    } else {
        Ok(attempt)
    }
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
}

/// The attempt, including its link and document.
pub async fn opened(ctx: &Ctx, id: &str) -> Result<Opened> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, fee_kurus, refunded_kurus,
                    currency, provider, version, link, document_kind, document_id, provider_ref
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Opened> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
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

async fn load(handle: &Handle, id: &str) -> Result<Attempt> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ATTEMPT_FIELDS} FROM ONLY type::record('payment_transaction', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Attempt> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}
