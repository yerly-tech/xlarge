//! The provider trait, Demo, and a bank transfer a person confirms (spec 185).
//!
//! Demo answers whatever the test scripted, or a payment with no fee when the
//! script is empty. It opens no socket. A transfer stays pending until a
//! person confirms it, and shows an IBAN from `bank`. iyzico stays pending
//! until iyzico itself, asked about the page, says it was paid. The HTTP call lives in [`crate::port`],
//! which the host wires. The fee is stored beside the amount, never subtracted
//! from it.

mod checkout;
mod late;
mod links;
pub use late::apply_late;
mod money;
mod notice;
mod orders;
mod review;
pub use review::resolve_advance;
mod pages;
mod paytr;
mod provider;
pub(crate) mod returns;
mod rows;
mod script;

pub use checkout::{Page, Payer, checkout, payer_complete, resume_cart};
pub(crate) use links::kind_on_screen;
pub use links::{LinkView, Offers, for_document, offers, open_link, open_paytr_link};
pub use money::{decimal_of, minor_of};
pub use notice::{Notice, notice};
pub(crate) use orders::carry_quote;
pub use orders::{
    Opened, opened, order_instructions, paid_of, refresh_order, release_failed, take_order,
    take_order_keyed, till_page,
};
pub use pages::{
    Did, Heard, IyzicoAsked, iyzico_ask, iyzico_back, iyzico_noted, iyzico_told, webhook,
};
pub use paytr::{
    AskedAbout, Buyer, Dealt, LookAt, PayPage, Said, Standing, Told, dealt, dealt_with, look_at,
    noted, pay_page, pay_start, paytr_ask, paytr_notice, paytr_told, unnoted,
};
pub(crate) use paytr::{may_be_dealt_with, newest_to_look_at, order_company};
pub use provider::{Demo, Hosted, Iyzico, Provider, Reply, Taken, Transfer};
pub use script::{
    Step, Stop, clear_script, overlap_for_test, script, scripted, stop_once_for_test,
};

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_AND, READ_IN, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::settings::kind_of;

use provider::provider_for;
use rows::{Settled, enabled, settled};
use script::{overlap, stopped};

/// One rule for selecting work and for the transaction that delivers it.
/// The transaction marker also covers notices without a separate PayTR try.
/// A transfer still held for a quote can follow its order with the amount
/// kept. Once linked, later refunds belong to the existing receipt.
const CAN_FINISH: &str = "((state = 'done' AND refunded_kurus = 0)
    OR (state = 'partly_refunded' AND provider = 'transfer' AND invoice_payment = NONE
        AND (document_kind = 'quote' OR (document_kind = 'order' AND advance_due = true))))
    AND dealt_at = NONE
    AND (unrecorded ?? '') NOTINSIDE ['payment.paytr_given_back', 'payment.iyzico_late',
        'payment.iyzico_twice', 'payment.iyzico_amount', 'payment.iyzico_no_place']
    AND (provider != 'paytr' OR type::record('payment_try', provider_ref ?? record::id(id)).returned_at = NONE)";

/// Append the payment check to the document's own transaction. Shops and
/// courses can also accept a transfer while it is still pending.
pub fn require_payment<'a>(write: Guarded<'a>, id: &str, accept_transfer: bool) -> Guarded<'a> {
    write.and(format!(
        "IF array::len(SELECT id FROM type::record('payment_transaction', $required_payment)
             WHERE ({CAN_FINISH}) OR ($accept_transfer AND state = 'pending' AND provider = 'transfer')) = 0 {{
             THROW '{{\"code\":\"payment.cannot_move\",\"field\":\"state\"}}'
         }}"
    ))
    .bind("required_payment", id)
    .bind("accept_transfer", accept_transfer)
}

/// Clear the warning in the same write that confirms the place or booth.
pub fn confirm_ticket<'a>(handle: &Handle, write: Guarded<'a>, payment: &str) -> Guarded<'a> {
    let (open, companies) = bound(handle);
    require_payment(write, payment, false)
        .and(format!(
            "UPDATE type::record('payment_transaction', $required_payment)
             SET unrecorded = NONE, version += 1
             WHERE document_kind IN ['event','event_booth']
               AND unrecorded IN ['payment.ticket_unconfirmed','payment.booth_unconfirmed'] {READ_AND}"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
}

/// A transfer may follow its exhibitor to a new booking after release.
/// A late card payment stays on the review list.
pub fn confirm_booth<'a>(
    handle: &Handle,
    write: Guarded<'a>,
    payment: &str,
    original: &str,
    booking: &str,
) -> Guarded<'a> {
    if original == booking {
        return confirm_ticket(handle, write, payment);
    }
    let (open, companies) = bound(handle);
    require_payment(write, payment, false)
        .and(format!(
            r#"LET $linked = (UPDATE type::record('payment_transaction', $required_payment)
                SET document_id = $new_booking, unrecorded = NONE, version += 1
                WHERE document_kind = 'event_booth' AND provider = 'transfer'
                  AND document_id = $old_booking {READ_AND} RETURN VALUE id);
               IF array::len($linked) = 0 {{
                   THROW '{{"code":"payment.cannot_move","field":"state"}}'
               }}"#
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("old_booking", original)
        .bind("new_booking", booking)
}

/// One attempt, in whole minor currency units.
#[derive(Debug, Clone, Deserialize, Serialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    /// True once a refund has withdrawn the purchase, even on a later instalment.
    pub taken_back: bool,
    pub id: String,
    pub state: String,
    pub amount_kurus: i64,
    pub fee_kurus: i64,
    pub refunded_kurus: i64,
    pub currency: String,
    pub provider: String,
    pub version: i64,
    /// Why money taken is not yet recorded against its invoice: the code the
    /// invoice refused the payment with, until a later delivery records it. On
    /// an order this includes a refusal to issue its down-payment invoice.
    pub unrecorded: Option<String>,
}

const ATTEMPT_FIELDS: &str = "record::id(id) AS id, (taken_back ?? false) AS taken_back, state, amount_kurus, fee_kurus, \
     refunded_kurus, currency, provider, version, unrecorded";

/// What the invoice refuses a payment with that a person confirming a
/// transfer must see before it is marked done: no rate for the day, or an
/// amount past what the books hold. Any other miss (no such invoice, nothing
/// left open) leaves the transfer to be confirmed as before.
const REFUSED_BY_NAME: [&str; 2] = ["invoice.no_rate_for_the_day", "invoice.amount_too_large"];

/// Open a pending attempt. Demo only while a trial is open. The currency has
/// to be one the provider allows. An invoice keeps one pending transaction. A second
/// ask returns that row, even when the provider or the amount differs.
pub async fn begin(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
    amount_kurus: i64,
    currency: &str,
) -> Result<Attempt> {
    let document = Document::of(document_kind, document_id);
    begin_with_key(ctx, provider, document, amount_kurus, currency, None).await
}

/// [`begin`] for a document whose company the caller has read, as a till's
/// sale: the payment is made to `company`.
pub async fn begin_in(
    ctx: &Ctx,
    company: &str,
    provider: &str,
    document_kind: &str,
    document_id: &str,
    amount_kurus: i64,
    currency: &str,
) -> Result<Attempt> {
    let document = Document {
        company: Some(company),
        ..Document::of(document_kind, document_id)
    };
    begin_with_key(ctx, provider, document, amount_kurus, currency, None).await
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
    let document = Document::of(document_kind, document_id);
    begin_with_key(ctx, provider, document, amount_kurus, currency, Some(key)).await
}

/// What a payment is for.
struct Document<'a> {
    kind: &'a str,
    id: &'a str,
    /// The company it is paid to, where the caller has read it. None asks
    /// [`document_company`].
    company: Option<&'a str>,
    attach: Option<Guarded<'a>>,
    replacing: Option<&'a Attempt>,
}

impl<'a> Document<'a> {
    fn of(kind: &'a str, id: &'a str) -> Self {
        Self {
            kind,
            id,
            company: None,
            attach: None,
            replacing: None,
        }
    }
}

/// One currency at a time. The wallet reads all enabled providers once and
/// shares the currency lookup across them. A write always checks afresh.
#[derive(Default)]
struct ProviderCheck<'a> {
    enabled: Option<&'a [String]>,
    places: Option<Result<u32>>,
}
impl ProviderCheck<'_> {
    async fn check(
        &mut self,
        ctx: &Ctx,
        kind: &str,
        currency: &str,
        amount_kurus: i64,
    ) -> Result<()> {
        // The provider box is not `Send`. Drop it before the next await.
        if !provider_for(kind)?.allows(currency) {
            return Err(AppError::new("payment.currency").on_field("currency"));
        }
        // A card provider takes the currencies its own document names. A demo and
        // a transfer send nothing to one.
        if !matches!(kind, "demo" | "transfer") {
            if self.places.is_none() {
                self.places =
                    Some(xlarge_module_sales::published::places_of(ctx.handle(), currency).await);
            }
            let places = self.places.as_ref().expect("loaded above").clone()?;
            crate::units::taken(kind, currency, places)?;
        }
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state").on_field("amountKurus"));
        }
        let on = match self.enabled {
            Some(kinds) => kinds.iter().any(|k| k == kind),
            None => enabled(ctx.handle(), kind).await?,
        };
        if !on {
            return Err(AppError::new("payment.provider_off").on_field("kind"));
        }
        if kind == "demo" && !xlarge_platform::plan::trial_is_open(ctx).await? {
            return Err(AppError::new("payment.demo_live"));
        }

        Ok(())
    }
}

pub(crate) async fn credit_providers(ctx: &Ctx) -> Result<Vec<&'static str>> {
    use xlarge_module_partners::published::PACKAGES;
    let package = PACKAGES[0];
    // All packages are positive and priced in the same currency.
    if can_be_recorded(ctx, "credit", "", package.amount_kurus)
        .await
        .is_err()
    {
        return Ok(vec![]);
    }
    let Ok(company) = document_company(ctx, "credit", "").await else {
        return Ok(vec![]);
    };
    methods(ctx, &company, package.currency, package.amount_kurus, true).await
}

/// Providers that can finish here. A till can show a QR for a page,
/// but cannot give bank instructions. A trial can settle locally.
pub async fn methods(
    ctx: &Ctx,
    company: &str,
    currency: &str,
    amount: i64,
    transfer: bool,
) -> Result<Vec<&'static str>> {
    let enabled = rows::enabled_kinds(ctx.handle()).await?;
    let mut check = ProviderCheck {
        enabled: Some(&enabled),
        places: None,
    };
    let mut offered = Vec::new();
    for kind in ["demo", "transfer", "paytr"] {
        if !enabled.iter().any(|e| e == kind)
            || check.check(ctx, kind, currency, amount).await.is_err()
        {
            continue;
        }
        match kind {
            "transfer"
                if !transfer || transfer_iban(ctx, kind, company, currency).await.is_err() =>
            {
                continue;
            }
            "paytr"
                if payer_page(ctx, "").is_none()
                    || crate::providers::paytr(
                        ctx.handle(),
                        xlarge_platform::egress::current(),
                    )
                    .await
                    .is_err() =>
            {
                continue;
            }
            _ => offered.push(kind),
        }
    }
    Ok(offered)
}

pub async fn ticket_methods(ctx: &Ctx, currency: &str, amount: i64) -> Result<Vec<&'static str>> {
    if !ctx.workspace_has("payment") || ask_before_the_money(ctx, "event").is_err() {
        return Ok(vec![]);
    }
    // The seat is held for minutes. Only Demo finishes on this form.
    Ok(
        if ProviderCheck::default()
            .check(ctx, "demo", currency, amount)
            .await
            .is_ok()
        {
            vec!["demo"]
        } else {
            vec![]
        },
    )
}

fn payer_page(ctx: &Ctx, link: &str) -> Option<String> {
    let page = crate::settings::address_at(ctx, &format!("/pay/{link}"))?;
    let address = page
        .strip_prefix("https://")
        .or_else(|| page.strip_prefix("http://"))?;
    if address.starts_with('/') || address.chars().any(char::is_whitespace) {
        return None;
    }
    Some(page)
}

/// The saved account and reference or the workspace's own payer page.
pub async fn instructions(ctx: &Ctx, id: &str) -> Result<Option<String>> {
    let payment = load(ctx.handle(), id).await?;
    if payment.state != "pending" {
        return Ok(None);
    }
    match payment.provider.as_str() {
        "transfer" => {
            let note = notice(ctx, id).await?;
            let places =
                xlarge_module_sales::published::places_of(ctx.handle(), &note.currency).await?;
            let amount = decimal_of(note.amount_kurus, i64::from(places))?;
            Ok(Some(format!(
                "{amount} {} · {} · {}",
                note.currency, note.iban, note.reference
            )))
        }
        "paytr" => Ok(payer_page(ctx, &opened(ctx, id).await?.link)),
        _ => Ok(None),
    }
}

async fn transfer_iban(
    ctx: &Ctx,
    kind: &str,
    company: &str,
    currency: &str,
) -> Result<Option<String>> {
    if kind == "transfer" {
        crate::settings::iban_for(ctx.handle(), company, currency)
            .await
            .map(Some)
    } else {
        Ok(None)
    }
}

/// Release a failed cart payment together with the quote it held.
pub fn release_failed_cart<'a>(
    ctx: &Ctx,
    write: Guarded<'a>,
    payment: &str,
    cart: &str,
) -> Guarded<'a> {
    let (open, companies) = bound(ctx.handle());
    write.and(format!(
        "LET $removed = (DELETE type::record('payment_transaction', $failed)
            WHERE state = 'failed' AND document_kind = 'cart' AND document_id = $failed_cart
                {READ_AND} RETURN BEFORE);
         IF array::len($removed) = 0 {{ THROW '{{\"code\":\"payment.cannot_move\",\"field\":\"state\"}}' }}"
    ))
    .bind("xl_open", open)
    .bind("xl_companies", companies)
    .bind("failed", payment)
    .bind("failed_cart", cart)
}

/// Attach a quote to an earlier attempt only at the original amount.
pub async fn adopt_cart(
    ctx: &Ctx,
    write: Guarded<'_>,
    id: &str,
    cart: &str,
    amount: i64,
    currency: &str,
) -> Result<()> {
    let (open, companies) = bound(ctx.handle());
    write
        .and(format!(
            r#"IF array::len(SELECT id FROM type::record('payment_transaction', $earlier)
        WHERE document_kind = 'cart' AND document_id = $document
          AND amount_kurus = $amount AND currency = $currency
          AND (state = 'pending' OR ({CAN_FINISH})) {READ_AND}) = 0 {{
        THROW '{{"code":"payment.cannot_move","field":"state"}}'
    }}"#
        ))
        .bind("earlier", id)
        .bind("document", cart)
        .bind("amount", amount)
        .bind("currency", currency)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    Ok(())
}

/// Commit a cart's quote in the same transaction as its new attempt.
/// The quote uses the attempt key as its payment reference.
pub async fn begin_cart(
    ctx: &Ctx,
    provider: &str,
    cart: &str,
    amount_kurus: i64,
    currency: &str,
    key: &str,
    quote: Guarded<'_>,
) -> Result<Attempt> {
    begin_with_key(
        ctx,
        provider,
        Document {
            attach: Some(quote),
            ..Document::of("cart", cart)
        },
        amount_kurus,
        currency,
        Some(key),
    )
    .await
}

/// The booth form collects Demo here and has the payer fields for iyzico.
pub async fn booth_methods(ctx: &Ctx, currency: &str, amount: i64) -> Result<Vec<&'static str>> {
    if !ctx.workspace_has("payment") || ask_before_the_money(ctx, "event_booth").is_err() {
        return Ok(vec![]);
    }
    let mut kinds = ticket_methods(ctx, currency, amount).await?;
    if ProviderCheck::default()
        .check(ctx, "iyzico", currency, amount)
        .await
        .is_ok()
        && crate::settings::open_keys(ctx.handle()).await?.is_some()
    {
        kinds.push("iyzico");
    }
    Ok(kinds)
}

async fn begin_with_key(
    ctx: &Ctx,
    provider: &str,
    document: Document<'_>,
    amount_kurus: i64,
    currency: &str,
    key: Option<&str>,
) -> Result<Attempt> {
    let (document_kind, document_id) = (document.kind, document.id.trim());
    if key.is_some_and(|key| key.trim().is_empty() || key.chars().count() > 128) {
        return Err(AppError::new("payment.bad_idempotency_key").on_field("idempotencyKey"));
    }
    if !payable_document(document_kind) || document_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("documentKind"));
    }
    if let Some(existing) = existing_document(ctx.handle(), document_kind, document_id).await?
        && document.replacing.is_none_or(|old| old.id != existing)
    {
        return load(ctx.handle(), &existing).await;
    }
    if let Some(key) = key
        && document_kind == "order"
        && let Ok(previous) = settled(ctx.handle(), key).await
        && previous.document_kind == "order"
        && previous.document_id == document_id
    {
        return load(ctx.handle(), key).await;
    }
    let kind = kind_of(provider)?;
    let currency = currency.trim().to_ascii_uppercase();
    ProviderCheck::default()
        .check(ctx, kind, &currency, amount_kurus)
        .await?;
    can_be_recorded(ctx, document_kind, document_id, amount_kurus).await?;
    let id = key.map(str::to_string).unwrap_or_else(ids::new_id);
    // Whoever has the link has the payer's page, so no other id leads to it.
    let link = ids::unguessable();
    // A transfer has nothing to show until the document's company named an
    // account IBAN for this currency. That IBAN is copied onto the transfer,
    // so one named later does not change what it shows. The reference is the
    // tail of our id.
    let company = match document.company {
        Some(company) => company.to_string(),
        None => document_company(ctx, document_kind, document_id).await?,
    };
    let company = xlarge_platform::company::write_company(ctx.handle(), Some(&company))?;
    let (reference, iban) =
        if let Some(iban) = transfer_iban(ctx, kind, &company, &currency).await? {
            (short_reference(&id), iban)
        } else {
            (String::new(), String::new())
        };
    let fee_profile = fee_profile_of(ctx.handle(), kind).await?;
    // The document check above can miss a row another begin is inserting.
    // The pause is only on in a test, so two of them meet the unique index.
    overlap().await;
    let create = "CREATE type::record('payment_transaction', $id) SET
                 state = 'pending', amount_kurus = $amount, fee_kurus = 0,
                 refunded_kurus = 0, currency = $currency, provider = $provider,
                 document_kind = $document_kind, document_id = $document_id,
                 company = type::record('company', $company), link = $link,
                 fee_profile = IF $fee_profile = '' THEN NONE ELSE $fee_profile END,
                 reference = IF $reference = '' THEN NONE ELSE $reference END,
                 iban = IF $iban = '' THEN NONE ELSE $iban END";
    let write = match (document.replacing, document.attach) {
        (Some(old), _) => orders::retiring(ctx, old).and(create),
        (_, Some(write)) => write.and(create),
        _ => ctx.handle().guarded(create),
    };
    let inserted = write
        .bind("id", id.clone())
        .bind("amount", amount_kurus)
        .bind("currency", currency)
        .bind("provider", kind)
        .bind("document_kind", document_kind)
        .bind("document_id", document_id.to_string())
        .bind("company", company)
        .bind("link", link)
        .bind("fee_profile", fee_profile)
        .bind("reference", reference)
        .bind("iban", iban)
        .run()
        .await;
    if let Err(err) = inserted {
        // The other begin wrote the document's one row. Return that row
        // instead of the index error. A row this request does not see is
        // another company's, and is said to be there without its company. A
        // duplicate link is still the database error.
        if err.code == "db.duplicate" {
            if let Some(existing) =
                existing_document(ctx.handle(), document_kind, document_id).await?
            {
                return load(ctx.handle(), &existing).await;
            }
            if err.params.get("index").map(String::as_str) == Some("payment_transaction_document") {
                return Err(AppError::conflict("payment.already_started"));
            }
        }
        return Err(err);
    }
    load(ctx.handle(), &id).await
}

/// Asked wherever a payer is about to be asked for money: when a payment is
/// opened, and before a provider is asked for its page.
async fn can_be_recorded(ctx: &Ctx, kind: &str, id: &str, minor_units: i64) -> Result<()> {
    ask_before_the_money(ctx, kind)?;
    invoice_needs(ctx, kind, id, minor_units).await?;
    invoice_counts(ctx, kind, id, minor_units).await
}

/// The modules a payment of this kind writes in until what it pays for is
/// finished, asked while nobody has paid (`Ctx::ask_before_the_money`). A door
/// that keeps something of its own first, a seat or a booth, asks it before
/// that too. What was paid meanwhile is kept and waits.
///
/// A cart is the shop's or the till's. The till's document is `pos-sale:…`,
/// and what else it needs it asks itself: this module cannot tell.
pub fn ask_before_the_money(ctx: &Ctx, kind: &str) -> Result<()> {
    let finished_by: &[&str] = match kind {
        "order" => &["payment", "invoice", "sales"],
        "invoice" => &["payment", "invoice"],
        "credit" => &["payment", "partners"],
        "course" => &["payment", "trainings"],
        "event" | "event_booth" => &["payment", "company_events"],
        _ => &["payment"],
    };
    ctx.ask_before_the_money("payment.begin", finished_by)
}

/// What the invoice of an order's prepayment will need, asked before anybody
/// is charged: the money cannot be taken for an invoice that cannot be
/// issued. Any other document has its invoice already, or needs none.
async fn invoice_needs(ctx: &Ctx, kind: &str, id: &str, amount_kurus: i64) -> Result<()> {
    if kind == "invoice" {
        return links::check_invoice(ctx, id).await;
    }
    if kind != "order" {
        return Ok(());
    }
    if xlarge_module_sales::published::order_to_deliver(ctx.handle(), id)
        .await?
        .is_some_and(|o| o.state == "cancelled")
    {
        return Err(AppError::new("payment.order_cancelled"));
    }
    xlarge_module_invoice::published::check_down_payment(ctx, id, amount_kurus).await
}

/// Money an invoice cannot record is not asked for. It is asked before
/// the money and not when it lands: what has been paid is taken in, and can be
/// given back whole.
async fn invoice_counts(ctx: &Ctx, kind: &str, id: &str, minor_units: i64) -> Result<()> {
    if kind != "invoice" {
        return Ok(());
    }
    // An invoice that cannot be read is not judged here, as it never was.
    match xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), id).await {
        Ok(invoice) if !counts(&invoice, minor_units)? => {
            Err(AppError::new("payment.amount_places").on_field("amountKurus"))
        }
        _ => Ok(()),
    }
}

/// Whether the invoice can record this many of its currency's minor units: it
/// may count at fewer places than the currency has.
fn counts(
    invoice: &xlarge_module_invoice::published::InvoiceToPay,
    minor_units: i64,
) -> Result<bool> {
    let amount = decimal_of(minor_units, invoice.places)?;
    Ok(i64::from(amount.normalize().scale()) <= invoice.counted)
}

/// The company a payment for this document is made to: the company of the
/// invoice, quote or sales order, read through the company wall. A document
/// of a kind every company shares (a shop cart, a course, an event), and one
/// this request does not see, is paid to the company the request works in.
pub(crate) async fn document_company(ctx: &Ctx, kind: &str, id: &str) -> Result<String> {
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

/// The company a payment was opened for ([`document_company`]): money follows
/// what it was asked for. Another company's payment is not there.
pub(crate) async fn transaction_company(ctx: &Ctx, id: &str) -> Result<String> {
    rows::company_of(ctx.handle(), id).await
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
    let row = settled(ctx.handle(), &attempt.id).await?;
    ask_before_the_money(ctx, &row.document_kind)?;
    invoice_needs(ctx, &row.document_kind, &row.document_id, row.amount_kurus).await?;
    let taken = match provider_for(&attempt.provider)?.take(attempt.amount_kurus)? {
        Reply::Settled(taken) => taken,
        Reply::Holding => return Ok(attempt),
    };
    let state = if taken.paid { "done" } else { "failed" };
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = $state, fee_kurus = $fee,
                 unrecorded = IF $state = 'done' AND document_kind = 'event' THEN 'payment.ticket_unconfirmed'
                     ELSE IF $state = 'done' AND document_kind = 'event_booth' THEN 'payment.booth_unconfirmed' ELSE unrecorded END,
                 done_on = IF $state = 'done' THEN $day ELSE done_on END,
                 advance_due = IF $state = 'done' AND document_kind = 'order' THEN true ELSE NONE END,
                 version = version + 1 WHERE state = 'pending'",
        )
        .bind("id", attempt.id.clone())
        .bind("state", state)
        .bind("fee", taken.fee_kurus)
        .bind("day", ctx.today().to_string())
        .run()
        .await?;
    if state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    load(ctx.handle(), &attempt.id).await
}

/// A person confirms a pending transfer. A second confirmation of one that
/// is already `done` changes nothing. Any other provider is refused. The
/// invoice payment it records is checked first: one the invoice refuses by
/// name (no rate for the day) refuses the confirmation, and the transfer
/// stays pending until it can be recorded. So does a prepayment whose own
/// invoice still lacks something.
pub async fn confirm(ctx: &Ctx, id: &str) -> Result<Attempt> {
    let attempt = load(ctx.handle(), id).await?;
    if attempt.provider == "transfer" && attempt.state == "done" {
        return finish(ctx, &attempt.id).await;
    }
    // The request stays closed. Record receipt on that same row so a retry
    // cannot apply it to a replacement or reopen a person's decision.
    if attempt.provider == "transfer" && attempt.state == "failed" {
        let (open, companies) = bound(ctx.handle());
        ctx.handle()
            .guarded(format!(
                "UPDATE type::record('payment_transaction', $id) SET
                 done_on = $day, unrecorded = 'payment.transfer_retired', version += 1
             WHERE provider = 'transfer' AND state = 'failed' AND dealt_at = NONE
               AND unrecorded = NONE {READ_AND}"
            ))
            .bind("id", &attempt.id)
            .bind("day", ctx.today().to_string())
            .bind("xl_open", open)
            .bind("xl_companies", companies)
            .run()
            .await?;
        return load(ctx.handle(), &attempt.id).await;
    }
    if attempt.provider != "transfer" || attempt.state != "pending" {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    // One day for the rate the payment is checked at and the day it is done
    // on: a confirmation at midnight must not check one and keep the other.
    let day = ctx.today().to_string();
    let mut row = settled(ctx.handle(), &attempt.id).await?;
    row.done_on = Some(day.clone());
    if row.document_kind == "invoice"
        && row.invoice_payment.as_deref().is_none_or(str::is_empty)
        && let Err(err) = invoice_payment_for(ctx, &row, &row.document_id).await
        && REFUSED_BY_NAME.contains(&err.code.as_str())
    {
        return Err(err);
    }
    invoice_needs(ctx, &row.document_kind, &row.document_id, row.amount_kurus).await?;
    ctx.handle()
        .guarded(
            r#"LET $confirmed = (UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', done_on = $day,
                 unrecorded = IF document_kind = 'event' THEN 'payment.ticket_unconfirmed'
                     ELSE IF document_kind = 'event_booth' THEN 'payment.booth_unconfirmed' ELSE unrecorded END,
                 advance_due = IF document_kind = 'order' THEN true ELSE NONE END,
                 version = version + 1 WHERE state = 'pending'
                   RETURN VALUE id);
              IF array::len($confirmed) = 0 AND type::record('payment_transaction',$id).state != 'done' {
                  THROW '{"code":"payment.cannot_move","field":"state"}'
              }"#,
        )
        .bind("id", attempt.id.clone())
        .bind("day", day)
        .run()
        .await?;
    finish(ctx, &attempt.id).await
}

/// Give back part or all of what is still taken. The fee stays as it was.
///
/// A settlement that recorded an invoice payment records the refund against
/// it in the same transaction, as a row of its own dated today: the payment's
/// row and its entries are not touched, and a full refund does not void it.
/// The invoice's open amount and payment state therefore come back, and the
/// posting intake (`xlarge_module_invoice::published::to_post`) reports the
/// refund and its own exchange difference. A refund worked out against an
/// invoice another document moved meanwhile is worked out again, three times
/// at most. Money taken in another currency than the invoice's is refused:
/// its minor units are not the invoice's, and nothing is converted here.
pub async fn refund(ctx: &Ctx, id: &str, asked_kurus: i64) -> Result<Attempt> {
    refund_with(ctx, id, asked_kurus, returns::Decision::default()).await
}

/// A provider reports a cumulative amount. It must still be the same
/// transaction version when we calculate and commit the difference.
async fn refund_with(
    ctx: &Ctx,
    id: &str,
    asked_kurus: i64,
    decision: returns::Decision,
) -> Result<Attempt> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    // Take the version before checking the link. A delivery attaching a
    // payment afterwards invalidates a transaction-only refund.
    let mut attempt = load(ctx.handle(), id).await?;
    let mut row = settled(ctx.handle(), &attempt.id).await?;
    // All of it given back before the order was confirmed: nothing was kept, so
    // no invoice is made for it and the order stays a draft.
    let still = attempt.amount_kurus - attempt.refunded_kurus;
    let whole_of_a_draft = row.advance_due == Some(true)
        && asked_kurus == still
        && xlarge_module_sales::published::prepayments_received(
            ctx.handle(),
            vec![row.document_id.clone()],
        )
        .await?
        .is_empty();
    if row.advance_due == Some(true) && !whole_of_a_draft && (1..=still).contains(&asked_kurus) {
        // Use the link even if another delivery won the receipt. Only a
        // complete refund can leave an advance without a receipt.
        attempt = finish_for(ctx, &attempt.id, Finish::Refund).await?;
        if attempt.amount_kurus - attempt.refunded_kurus != still {
            return Err(AppError::conflict("payment.stale").on_field("version"));
        }
        row = settled(ctx.handle(), &attempt.id).await?;
        if row.invoice_payment.is_none() && asked_kurus != still {
            return Err(unrecorded());
        }
    }
    let invoice = match (row.document_kind.as_str(), row.invoice_payment.as_deref()) {
        ("invoice", _) => Some(
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                .await?,
        ),
        ("order" | "quote", Some(payment)) if !payment.is_empty() => {
            let invoice =
                xlarge_module_invoice::published::invoice_of_payment(ctx.handle(), payment).await?;
            if row.document_kind == "order"
                && invoice.paid > rust_decimal::Decimal::ZERO
                && !xlarge_module_invoice::published::payment_is_live(ctx.handle(), payment).await?
            {
                return Err(AppError::new("payment.refund_replacement").on_field("id"));
            }
            Some(invoice)
        }
        _ => None,
    };
    if let Some(invoice) = &invoice {
        if !attempt.currency.eq_ignore_ascii_case(&invoice.currency) {
            return Err(AppError::new("payment.refund_currency")
                .with("taken", &attempt.currency)
                .with("currency", &invoice.currency)
                .on_field("currency"));
        }
        // Before the provider is asked: a refund the invoice cannot record
        // would leave the money given back and the invoice still paid.
        // A payment taken finer than that was never recorded on it, so it is
        // given back to its last minor unit, beside the invoice.
        if counts(invoice, attempt.amount_kurus)? && !counts(invoice, asked_kurus)? {
            return Err(AppError::new("payment.amount_places").on_field("amount"));
        }
        ctx.refuse_read_only("invoice", "payment.refund")?;
    }
    if !matches!(attempt.state.as_str(), "done" | "partly_refunded") {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    if decision.version.is_some_and(|v| v != attempt.version) {
        return Err(AppError::conflict("payment.stale").on_field("version"));
    }
    // A seller may record a return already made in the panel. This never
    // invokes a provider and cannot acknowledge a different payment version.
    if decision.record_panel && (attempt.provider != "iyzico" || decision.version.is_none()) {
        return Err(AppError::new("payment.cannot_move").on_field("id"));
    }
    let given = if decision.provider || decision.record_panel {
        if !(1..=still).contains(&asked_kurus) {
            return Err(AppError::conflict("payment.stale").on_field("version"));
        }
        asked_kurus
    } else {
        provider_for(&attempt.provider)?.give_back(still, asked_kurus)?
    };
    let mut refused = None;
    let paid = if let Some(invoice) = invoice {
        let payment = match row.invoice_payment.filter(|id| !id.is_empty()) {
            Some(payment) => Some(payment),
            None if attempt.refunded_kurus != 0 => {
                // Only continue an unlinked refund with a known refusal.
                // A later correction must never attach the gross payment.
                refused = match attempt.unrecorded.as_deref() {
                    Some(
                        code @ ("invoice.not_issued"
                        | "invoice.pays_more_than_open"
                        | "invoice.amount_places"),
                    ) => Some(code),
                    _ => return Err(unrecorded()),
                };
                None
            }
            None if invoice.cancelled
                || !counts(&invoice, attempt.amount_kurus)?
                || (invoice.issued
                    && decimal_of(attempt.amount_kurus, invoice.places)? > invoice.open) =>
            {
                // The invoice cannot take the full receipt. Preserve the reason
                // across partial refunds even if the invoice later reopens.
                refused = Some(if invoice.cancelled {
                    "invoice.not_issued"
                } else if !counts(&invoice, attempt.amount_kurus)? {
                    "invoice.amount_places"
                } else {
                    "invoice.pays_more_than_open"
                });
                None
            }
            None => {
                attempt = finish_for(ctx, &attempt.id, Finish::Refund).await?;
                if attempt.state != "done" || attempt.refunded_kurus != 0 {
                    return Err(AppError::conflict("payment.stale").on_field("version"));
                }
                Some(
                    settled(ctx.handle(), &attempt.id)
                        .await?
                        .invoice_payment
                        .filter(|id| !id.is_empty())
                        .ok_or_else(unrecorded)?,
                )
            }
        };
        payment.map(|id| (id, invoice.places))
    } else {
        // What is left of it still waits for a person, for the same reason. A
        // quote's money waits with none until its order takes it, and part of
        // it is not taken any more.
        refused = match attempt.unrecorded.as_deref() {
            None if row.document_kind == "quote" => Some(paytr::NOT_YET),
            why => why,
        };
        None
    };
    // A busy guarded write has exhausted conflict retries without a commit.
    // The transaction version also fences redelivery. Never retry the provider.
    let mut tries = 0;
    loop {
        tries += 1;
        let written = match &paid {
            Some((payment, places)) => {
                let amount = decimal_of(given, *places)?;
                Some(
                    xlarge_module_invoice::published::payment_refunded(ctx, payment, amount)
                        .await?,
                )
            }
            None => None,
        };
        // A second refund may have read this same row. The pause is only on
        // in a test. The write adds inside the database and keeps the version
        // this read saw, so the second sum cannot replace the first.
        overlap().await;
        match write_the_refund(ctx, &attempt, given, written, refused, &decision).await {
            Ok(()) => {
                let paid = load(ctx.handle(), &attempt.id).await?;
                if let Err(err) = returns::notify(ctx, &paid).await {
                    tracing::warn!(payment=%paid.id, code=%err.code, "refund mail could not be queued");
                }
                return Ok(paid);
            }
            Err(err) if matches!(err.code.as_str(), "invoice.stale" | "db.busy") && tries < 3 => {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

/// The transaction moved by what was given back and the invoice's refund row,
/// in one transaction.
async fn write_the_refund(
    ctx: &Ctx,
    attempt: &Attempt,
    given: i64,
    written: Option<xlarge_module_invoice::published::Written>,
    refused: Option<&str>,
    decision: &returns::Decision,
) -> Result<()> {
    use crate::hooks::{CREDIT_USAGE, REFUND_USAGE};
    stopped(&attempt.id, Stop::RefundBusy)?;
    let (open, companies) = bound(ctx.handle());
    let mut body = format!(
        "LET $usage = (SELECT VALUE ({REFUND_USAGE} ?? ({CREDIT_USAGE})) FROM ONLY type::record('payment_transaction', $id) WHERE {READ_IN});
         IF ($seen != '' OR ($panel AND $usage != NONE)) AND $seen != $usage {{ THROW '{{\"code\":\"payment.refund.changed\"}}' }};
         LET $withdraw = $usage != NONE AND ($explicit OR ($whole AND $usage = 'unused' AND !$legacy));
         LET $taken = (UPDATE type::record('payment_transaction', $id) SET
             refund_pending = IF $usage = NONE THEN NONE ELSE $provider_return AND taken_back != true AND !$withdraw END,
             taken_back = taken_back = true OR $withdraw,
             state = IF (refunded_kurus + $given) = amount_kurus
                 THEN 'refunded' ELSE 'partly_refunded' END,
             unrecorded = IF dealt_at = NONE THEN $unrecorded ?? NONE ELSE unrecorded END,
             advance_due = IF advance_due=false THEN false ELSE NONE END,
             refunded_kurus = refunded_kurus + $given,
             version = version + 1
         WHERE version = $version {READ_AND}
         RETURN VALUE id);
         IF array::len($taken) = 0 {{ THROW '{{\"code\":\"payment.stale\",\"field\":\"version\"}}' }};",
    );
    if let Some(written) = &written {
        body.push_str(written.statement);
    }
    let mut guarded = ctx
        .handle()
        .guarded(body)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("explicit", decision.take)
        .bind("seen", decision.seen.clone().unwrap_or_default())
        .bind("provider_return", decision.provider)
        .bind("panel", decision.record_panel)
        .bind("legacy", decision.legacy)
        .bind(
            "whole",
            given == attempt.amount_kurus - attempt.refunded_kurus,
        )
        .bind("id", attempt.id.clone())
        .bind("given", given)
        .bind(
            "unrecorded",
            if given == attempt.amount_kurus - attempt.refunded_kurus {
                None
            } else {
                refused.map(str::to_owned)
            },
        )
        .bind("version", attempt.version);
    if let Some(written) = written {
        guarded = guarded.bind(written.bind, written.values);
    }
    let guarded = crate::hooks::return_purchase(guarded);
    discard_advances(ctx, guarded.and("LET $payments = $taken"))
        .run()
        .await
        .map(|_| ())
}

/// Only an order can own an advance. A workspace taking cart payments
/// may not even have the invoice tables.
fn discard_advances<'a>(ctx: &Ctx, write: Guarded<'a>) -> Guarded<'a> {
    xlarge_module_invoice::published::discard_unissued_advances(
        ctx.handle(),
        write.and(
            "LET $stopped_payments = array::filter($payments, |$p| $p.document_kind = 'order')",
        ),
    )
}

fn unrecorded() -> AppError {
    AppError::new("payment.refund_unrecorded").on_field("id")
}

enum Finish {
    Delivery,
    Refund,
}

/// The first time an invoice payment reaches `done`, record what the customer
/// paid. A miss — no such invoice, nothing left open, no rate for the day —
/// leaves the transaction `done`, records no payment and marks the row with
/// what the invoice refused it with (`unrecorded`), so the money taken shows
/// as waiting to be reconciled and a later delivery can try again; the one
/// that records it clears the mark. When neither the payment nor the mark can
/// be written the delivery fails, so whoever brought it brings it again. Money a
/// person has dealt with is left alone. A fee that cannot be posted stays
/// unposted and does not move the version.
///
/// A settlement delivered twice, at the same moment or after a stop half way,
/// pays the invoice once and posts the fee once. The fee is posted under a
/// key made from this transaction, and the ledger keeps one entry per key.
/// The invoice payment is written in the same transaction that names it on
/// this row, and only while the row names none.
async fn finish(ctx: &Ctx, id: &str) -> Result<Attempt> {
    finish_for(ctx, id, Finish::Delivery).await
}

async fn finish_for(ctx: &Ctx, id: &str, mode: Finish) -> Result<Attempt> {
    let row = settled(ctx.handle(), id).await?;
    if matches!(mode, Finish::Delivery)
        && row.document_kind == "order"
        && row.invoice_payment.is_some()
    {
        orders::reconsider(ctx, &row.document_id).await?;
    }
    // Money PayTR gave back waits for a person: nothing is made of it here.
    if !row.can_finish {
        return load(ctx.handle(), id).await;
    }
    // A second delivery may have read this same row. The pause is only on in
    // a test.
    overlap().await;
    // A refund must leave even the fee and reconciliation status alone
    // when recording the receipt fails. Delivery can still flag a failure.
    let recovering = matches!(mode, Finish::Refund);
    if recovering && row.invoice_payment.as_deref().is_none_or(str::is_empty) {
        let recorded = match row.document_kind.as_str() {
            "order" if row.advance_due == Some(true) => match settle_the_order(ctx, &row).await {
                Ok(invoice) => record_the_invoice(ctx, &row, &invoice, false).await,
                Err(err) => Err(err),
            },
            "invoice" => record_the_invoice(ctx, &row, &row.document_id, false).await,
            _ => return Err(unrecorded()),
        };
        // The refund checks the link again before giving anything back.
        if recorded.is_err() && settled(ctx.handle(), id).await?.invoice_payment.is_none() {
            return load(ctx.handle(), id).await;
        }
    }
    let profile = row.fee_profile.as_deref().unwrap_or_default().trim();
    let posted = !row.fee_posted
        && row.fee_kurus > 0
        && !profile.is_empty()
        && ctx.workspace_has("accounting")
        && !ctx.is_read_only("accounting")
        && post_the_fee(ctx, &row, profile).await;
    stopped(&row.id, Stop::AfterFee)?;
    let paid_already = row
        .invoice_payment
        .as_deref()
        .is_some_and(|payment| !payment.is_empty());
    let marked = match row.document_kind.as_str() {
        _ if paid_already || recovering => false,
        "invoice" => match record_the_invoice(ctx, &row, &row.document_id, posted).await {
            Ok(()) => true,
            Err(refused) => {
                mark_unrecorded(ctx, &row, refused).await?;
                false
            }
        },
        "quote" => match orders::place_quote(ctx, &row, posted).await {
            Ok(marked) => marked,
            Err(err) => {
                mark_unrecorded(ctx, &row, err).await?;
                false
            }
        },
        "order" if row.advance_due != Some(false) => settle_or_mark(ctx, &row, posted).await?,
        _ => false,
    };
    stopped(&row.id, Stop::AfterPayment)?;
    if posted && !marked {
        ctx.handle()
            .guarded(format!(
                "UPDATE type::record('payment_transaction', $id) SET
                     fee_posted = true, version = version + 1
                 WHERE fee_posted = false AND {CAN_FINISH}"
            ))
            .bind("id", row.id.clone())
            .run()
            .await?;
    }
    // The receipt is committed. Recovery retries the order independently
    // so a failed refresh never invites the payer to pay again.
    if row.document_kind == "invoice"
        && !recovering
        && (paid_already || marked)
        && let Err(err) = orders::refresh_invoice(ctx, &row.document_id).await
    {
        tracing::warn!(payment=%row.id,code=%err.code,"advance refresh deferred");
    }
    if row.document_kind == "credit" {
        match xlarge_module_partners::published::payment::settle_purchase_checked(
            ctx.handle(),
            &row.document_id,
            |write| require_payment(write, &row.id, false),
        )
        .await
        {
            // The money stays done and its credits are owed: the pass that
            // finishes what is left gives them once partners are open.
            Err(err) if err.is_read_only() => tracing::warn!(
                payment = %row.id,
                "credits that were paid for wait for a read-only module"
            ),
            settled => {
                settled?;
            }
        }
    }
    load(ctx.handle(), id).await
}

/// Confirmation moves the transaction version. A refusal to record the
/// receipt must name the version after that move, even on a later delivery.
async fn settle_or_mark(ctx: &Ctx, row: &Settled, posted: bool) -> Result<bool> {
    let invoice = match settle_the_order(ctx, row).await {
        Ok(invoice) => invoice,
        Err(mut refused) => {
            if refused.code == "sales.order_cancelled" {
                refused = AppError::new("payment.order_cancelled");
            }
            let failed = (refused.status >= 500).then(|| refused.clone());
            mark_unrecorded(ctx, row, refused).await?;
            return failed.map_or(Ok(false), Err);
        }
    };
    let current = settled(ctx.handle(), &row.id).await?;
    if !current.can_finish || current.advance_due != Some(true) {
        return Ok(false);
    }
    match record_the_invoice(ctx, &current, &invoice, posted).await {
        Ok(()) => return Ok(true),
        Err(err)
            if err.code == "invoice.pays_more_than_open"
                && xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &invoice)
                    .await?
                    .paid
                    > rust_decimal::Decimal::ZERO =>
        {
            // A person has already covered some or all of the advance.
            ctx.handle()
                .guarded(format!(
                    "UPDATE type::record('payment_transaction', $id) SET
                     advance_due = false, unrecorded = NONE, version += 1
                 WHERE {CAN_FINISH} AND advance_due = true AND (invoice_payment ?? '') = ''"
                ))
                .bind("id", &row.id)
                .run()
                .await?;
        }
        Err(refused) => mark_unrecorded(ctx, &current, refused).await?,
    }
    Ok(false)
}

/// The prepayment is done: issue its down-payment invoice and confirm the
/// order. Both or neither: one of them read-only leaves the other as it was.
async fn settle_the_order(ctx: &Ctx, row: &Settled) -> Result<String> {
    for module in ["invoice", "sales"] {
        ctx.refuse_read_only(module, "payment.settle_order")?;
    }
    let order =
        xlarge_module_sales::published::order_prepay(ctx.handle(), &row.document_id).await?;
    if order.state == "cancelled" {
        return Err(AppError::new("payment.order_cancelled"));
    }
    if !row.currency.eq_ignore_ascii_case(&order.currency) {
        return Err(AppError::new("payment.order_currency").on_field("currency"));
    }
    let invoice = xlarge_module_invoice::published::issue_down_payment_checked(
        ctx,
        &order,
        &row.id,
        row.amount_kurus,
        |write| {
            xlarge_module_sales::published::require_active_order(
                ctx.handle(),
                require_payment(write, &row.id, false),
                &order.id,
            )
        },
    )
    .await
    .map_err(|err| {
        if err.code == "sales.order_cancelled" {
            AppError::new("payment.order_cancelled")
        } else {
            err
        }
    })?;
    // Numbering writes the order. Reprice after it, then fence that exact
    // version in the confirmation write.
    let order =
        xlarge_module_sales::published::order_prepay(ctx.handle(), &row.document_id).await?;
    if order.state == "draft" && order.currency == row.currency {
        confirm_advance(ctx, &order, &row.id, false).await?;
    }
    Ok(invoice)
}

/// A booked payment can complete an edited draft without a second delivery.
async fn confirm_advance(
    ctx: &Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
    current: &str,
    seller_confirmed: bool,
) -> Result<()> {
    use orders::{BALANCE, KEPT, LINKED, PARTS, UNWRITTEN};
    use xlarge_module_invoice::published::{ADVANCE_RECEIPTS, advance_bills};
    let bills = advance_bills();
    let asked = order.advance_minor.unwrap_or(0);
    if asked > 0 {
        let balance = orders::receipts(ctx, order, current).await?;
        if !orders::covered(asked, balance.total)
            || ((balance.waiting() || balance.uncertain > 0) && !seller_confirmed)
        {
            return Ok(());
        }
    }
    let confirmed =
        xlarge_module_sales::published::settle_priced_prepayment(ctx, &order.id,order.version, |write| {
            // Lock the contributing payments and bills against concurrent
            // refunds and voids, and recompute inside the order write.
            let write=write.and(format!(
                "LET $parts = (UPDATE payment_transaction SET version+=1 WHERE {KEPT} {READ_AND}
                 AND (provider != 'paytr' OR type::record('payment_try', provider_ref ?? record::id(id)).returned_at = NONE)
                 RETURN {PARTS});
                 LET $linked = (SELECT VALUE invoice_payment FROM payment_transaction WHERE {LINKED} {READ_AND});
                 LET $advance_bills = ({bills});
                 {UNWRITTEN}; {ADVANCE_RECEIPTS}; {BALANCE}"
            ));
            xlarge_module_invoice::published::guard_advance_collections(write)
                .and(format!(
                    "IF $asked > 0 {{
                    IF $total <= 0 OR $total < $asked - 1 OR (($uncertain > 0 OR true IN $parts.waiting) AND !$seller_confirmed) {{
                        THROW '{{\"code\":\"payment.stale\"}}'
                    }}
                 }};
                 UPDATE payment_transaction SET state='failed', version+=1,
                    document_id=IF document_kind='order' THEN string::concat('closed:',document_id,':',record::id(id)) ELSE document_id END
                 WHERE state='pending' AND (company ?? company:the)=type::record('company',$advance_company)
                   AND ((document_kind='order' AND document_id=$advance_id)
                     OR (document_kind='quote' AND document_id=$advance_quote)) {READ_AND};
                 IF $prepayment != '' {{
                 LET $recorded = (UPDATE type::record('payment_transaction', $prepayment)
                 SET unrecorded = IF advance_due = true THEN unrecorded ELSE NONE END,
                     version += 1 WHERE {CAN_FINISH} RETURN VALUE id);
             IF array::len($recorded) = 0 {{
                 THROW '{{\"code\":\"payment.cannot_move\",\"field\":\"state\"}}'
             }} }}",
                ))
                .bind("seller_confirmed",seller_confirmed)
                .bind("advance_id", &order.id)
                .bind("advance_currency", &order.currency)
                .bind("advance_company", &order.company)
                .bind("advance_quote", order.quote.as_deref().unwrap_or_default())
                .bind("factor",10i64.saturating_pow(order.places))
                .bind("asked", asked)
                .bind("prepayment", current)
        })
        .await;
    if let Err(ref err) = confirmed
        && !xlarge_module_sales::published::prepayments_received(
            ctx.handle(),
            vec![order.id.clone()],
        )
        .await?
        .is_empty()
    {
        tracing::debug!(reason=%err.code,"another delivery confirmed the order");
    } else {
        confirmed?;
    }
    Ok(())
}

/// What a write answers when another delivery already named this row's
/// invoice payment: nothing more is recorded.
const PAID_ALREADY: &str = r#"{"code":"payment.cannot_move","field":"invoicePayment"}"#;

/// The invoice payment a settled row records, checked as `record_payment`
/// checks one and handed back unwritten: its id, and what to run. It is paid
/// on the day the transaction went done, so a delivery retried on a later
/// day records it on that first day, at that day's rate. A row an older
/// build wrote, or one not done yet, has no such day: today is.
async fn invoice_payment_for(
    ctx: &Ctx,
    row: &Settled,
    invoice_id: &str,
) -> Result<(String, xlarge_module_invoice::published::Written)> {
    let invoice =
        xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), invoice_id).await?;
    let amount = decimal_of(row.amount_kurus, invoice.places)?;
    let method = if row.provider == "transfer" {
        "transfer"
    } else {
        "card"
    };
    let input = xlarge_module_invoice::published::NewPayment {
        id: invoice.id,
        paid_on: row
            .done_on
            .clone()
            .filter(|day| !day.is_empty())
            .unwrap_or_else(|| ctx.today().to_string()),
        amount,
        method: method.to_string(),
        // A test's money is none, and the invoice's own screen says so
        // where the payment is listed.
        reference: Some(if row.test == Some(true) {
            format!("TEST {}", row.id)
        } else {
            row.id.clone()
        }),
    };
    if row.document_kind == "order" && row.advance_due == Some(false) {
        xlarge_module_invoice::published::reviewed_advance(ctx, input, &row.id).await
    } else {
        xlarge_module_invoice::published::payment_unwritten(ctx, input).await
    }
}

/// Record what the customer paid and name it on the row, in one transaction,
/// only while the row names no payment yet. A fee just posted is marked in
/// that same write. A payment worked out against
/// an invoice another document moved meanwhile is worked out again, three
/// times at most. Only delivery marks a refused payment for reconciliation.
async fn record_the_invoice(
    ctx: &Ctx,
    row: &Settled,
    invoice_id: &str,
    posted: bool,
) -> Result<()> {
    let mut tries = 0;
    loop {
        tries += 1;
        let written = match invoice_payment_for(ctx, row, invoice_id).await {
            Ok(written) => write_the_invoice_payment(ctx, row, posted, written).await,
            Err(err) => Err(err),
        };
        match written {
            Ok(()) => return Ok(()),
            Err(err) if matches!(err.code.as_str(), "invoice.stale" | "db.busy") && tries < 3 => {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Keep on the row why its money is not on the invoice. A row that another
/// delivery recorded, or a refund moved, is not marked.
async fn mark_unrecorded(ctx: &Ctx, row: &Settled, refused: AppError) -> Result<()> {
    if refused.code == "payment.cannot_move" {
        return Ok(());
    }
    let mut marked = ctx
        .handle()
        .guarded(format!(
            "UPDATE type::record('payment_transaction', $id) SET
                 unrecorded = $code, version = version + 1
             WHERE {CAN_FINISH} AND (invoice_payment ?? '') = ''
                   AND (unrecorded ?? '') != $code
                   AND (document_kind NOTINSIDE ['order','quote'] OR version = $seen)
             RETURN VALUE record::id(id)"
        ))
        .bind("seen", row.version)
        .bind("id", row.id.clone())
        .bind("code", &refused.code)
        .run()
        .await?;
    if marked.answer::<Vec<String>>()?.is_empty() {
        // A repeated refusal or a later decision needs no new mark.
        tracing::debug!(payment = %row.id, code = %refused.code, "payment left unchanged");
    }
    Ok(())
}

async fn write_the_invoice_payment(
    ctx: &Ctx,
    row: &Settled,
    posted: bool,
    (payment, written): (String, xlarge_module_invoice::published::Written),
) -> Result<()> {
    ctx.handle()
        .guarded(format!(
            "LET $taken = (UPDATE type::record('payment_transaction', $id) SET
                 invoice_payment = $payment, fee_posted = fee_posted OR $posted,
                 advance_due = NONE, unrecorded = NONE, version = version + 1
             WHERE {CAN_FINISH} AND (invoice_payment ?? '') = ''
               AND amount_kurus - refunded_kurus = $recording
               AND (document_kind != 'order' OR advance_due = true) RETURN VALUE id);
             IF array::len($taken) = 0 {{ THROW '{PAID_ALREADY}' }};
             {}",
            written.statement
        ))
        .bind("id", row.id.clone())
        .bind("payment", payment)
        .bind("recording", row.amount_kurus)
        .bind("posted", posted)
        .bind(written.bind, written.values)
        .run()
        .await
        .map(|_| ())
}

async fn post_the_fee(ctx: &Ctx, row: &Settled, profile: &str) -> bool {
    let places = match row.document_kind.as_str() {
        "invoice" => {
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                .await
                .map(|invoice| invoice.places)
        }
        "order" if row.advance_due.is_some() || row.invoice_payment.is_some() => {
            xlarge_module_sales::published::places_of(ctx.handle(), &row.currency)
                .await
                .map(i64::from)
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
    let day = ctx.today().to_string();
    let Ok(fee) =
        xlarge_module_invoice::published::fee_in_base(ctx, &row.currency, &day, fee).await
    else {
        return false;
    };
    // One key per settlement: a second delivery finds the first one's entry.
    matches!(
        xlarge_module_accounting::published::post_fee_once(
            ctx,
            &format!("payment_fee:{}", row.id),
            profile,
            &day,
            "payment fee",
            fee,
        )
        .await,
        Ok(Some(_))
    )
}

pub(crate) async fn existing_document(
    handle: &Handle,
    kind: &str,
    id: &str,
) -> Result<Option<String>> {
    let (open, companies) = bound(handle);
    let waiting = kind == "order"
        && !xlarge_module_sales::published::prepayments_due(handle, vec![id.to_owned()])
            .await?
            .is_empty();
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM payment_transaction
             WHERE document_kind = $kind AND document_id = $id AND ($kind != 'invoice' OR state='pending')
               AND ($kind != 'course' OR taken_back != true)
               AND (!$waiting OR state = 'pending' OR advance_due = true)
               {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("waiting", waiting))
        .bind(("kind", kind.to_string()))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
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

pub(super) async fn load(handle: &Handle, id: &str) -> Result<Attempt> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ATTEMPT_FIELDS} FROM type::record('payment_transaction', $id)
             WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Attempt> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}
