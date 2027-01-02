//! PayTR's road: what PayTR says of one order, and the payment it moves.
//!
//! An order number is PayTR's key to one opening of its page, and is taken
//! once. A payment opened a second time, after a refusal or a page left
//! alone, therefore has a second order. Each is a row of `payment_try`, and
//! a notice finds its payment through that row.

use chrono::{DateTime, Duration, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_AND, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::providers::{self, Hosted, Order, PayTr, PayTrTold};

use super::rows::{THROUGH_PAYMENT, enabled, settled};
use super::{
    Attempt, CAN_FINISH, can_be_recorded, decimal_of, finish, invoice_payment_for, load, overlap,
};

/// How long PayTR's page stays open: `timeout_limit`, thirty minutes when it is
/// not sent (https://dev.paytr.com/en/iframe-api/iframe-api-1-adim, read
/// 2026-12-25).
const PAGE_MINUTES: i64 = 30;
/// How long another request may still be asking PayTR for a page. The egress
/// gives a call ten seconds; past this the one who asked is gone.
const STARTING_SECONDS: i64 = 30;
/// How long after its page closed an order PayTR knows no payment by is held
/// open: a payment finished in the last minute may not be on PayTR's status
/// page yet.
const GRACE_MINUTES: i64 = 5;
/// Minutes until PayTR is asked again, by how often it was. The first two fall
/// while its page is still open, for a notice that never arrived; the last ask
/// is about three days on, and then a person looks.
const ASK_AFTER: [i64; 11] = [5, 5, 10, 15, 30, 60, 120, 240, 720, 1440, 1440];
/// The most orders one pass asks about.
const MOST_AT_ONCE: usize = 20;
/// The most payments left half way one pass finishes. They are drawn at
/// random, so one that never fits does not keep another waiting.
const MOST_LEFT: usize = 100;
/// How long a down payment's fee that could not be posted is tried again: past
/// a closed month, and not back to a time before the accounting was opened.
const FEE_DAYS: u64 = 45;
/// The most lines the seller's list shows.
const MOST_LISTED: usize = 50;

/// What a notice did, for the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// The payment went done.
    Paid,
    /// PayTR refused the payer, and the payment still waits.
    Refused,
    /// Money came for a payment that could not take it: it is kept on the
    /// order for a person to give back.
    Unplaced,
    /// It was stored before. Nothing moved.
    Before,
}

impl Said {
    pub fn as_str(self) -> &'static str {
        match self {
            Said::Paid => "paid",
            Said::Refused => "refused",
            Said::Unplaced => "unplaced",
            Said::Before => "before",
        }
    }
}

/// A notice that was checked and is stored: the payment as it now stands.
#[derive(Debug, Clone)]
pub struct Told {
    pub attempt: Attempt,
    pub order: String,
    pub said: Said,
}

/// One order as it is kept.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Try {
    order: String,
    payment: String,
    state: String,
    test: bool,
    page: Option<String>,
    created_at: DateTime<Utc>,
    closes_at: Option<DateTime<Utc>>,
    asks: i64,
    /// PayTR said that money of it was given back.
    returned: bool,
    returns_known: Option<bool>,
}

/// What a payment is listed by: PayTR's order number. An iyzico payment goes by
/// our own id, which iyzico was given with it; the token of its page is not
/// shown.
const REVIEW_ID: &str =
    "IF provider = 'iyzico' THEN record::id(id) ELSE (provider_ref ?? record::id(id)) END";
const REVIEWABLE: &str =
    "(provider IN ['paytr', 'iyzico'] OR (document_kind = 'quote' AND state IN ['done','partly_refunded'])
    OR (provider = 'transfer' AND document_kind IN ['invoice','order','quote']
        AND state IN ['done','partly_refunded'])
    OR unrecorded IN ['payment.order_cancelled','payment.ticket_unconfirmed',
                       'payment.booth_unconfirmed','payment.transfer_retired'])";

const TRY_FIELDS: &str = "record::id(id) AS order, record::id(payment) AS payment, state, \
     test, page, created_at, closes_at, asks, returns_known, returned_at != NONE AS returned";

async fn try_of(handle: &Handle, order: &str) -> Result<Option<Try>> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS} FROM type::record('payment_try', $order)
             WHERE {THROUGH_PAYMENT}"
        ))
        .bind(("order", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The payment's newest order. An order number sorts by when it was made.
async fn newest_try(handle: &Handle, payment: &str) -> Result<Option<Try>> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS}, id FROM payment_try
             WHERE payment = type::record('payment_transaction', $payment)
                   AND {THROUGH_PAYMENT}
             ORDER BY id DESC LIMIT 1"
        ))
        .bind(("payment", payment.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Try> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Where a payment stands, as its payer and the seller are told. Read from
/// the books alone: PayTR's page says success before its notice arrives, and
/// what the payer's browser brings back is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It can be paid, and nothing is under way.
    Ready,
    /// PayTR's page was opened and PayTR has not said how it ended.
    Waiting,
    /// PayTR refused the last try. Another may be made.
    Refused,
    Paid,
    GivenBack,
    /// It cannot be paid here: the document owes something else now, or the
    /// store is turned off.
    Closed,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Ready => "ready",
            Standing::Waiting => "waiting",
            Standing::Refused => "refused",
            Standing::Paid => "paid",
            Standing::GivenBack => "given_back",
            Standing::Closed => "closed",
        }
    }

    /// Whether the payer may open PayTR's page from here.
    pub fn may_start(self) -> bool {
        matches!(self, Standing::Ready | Standing::Refused)
    }
}

/// One payment, as its public page shows it.
#[derive(Clone)]
pub struct PayPage {
    pub refund: Option<crate::published::Refund>,
    pub standing: Standing,
    pub document_kind: String,
    /// What the payer knows the document by.
    pub label: String,
    pub amount: Decimal,
    pub places: u32,
    pub currency: String,
    /// The store is in test mode, or the money that came was a test's.
    pub test: bool,
    /// PayTR's page, while the one already opened may still be used.
    pub page: Option<String>,
    /// The company the payment is made to. None when it has no name.
    pub seller: Option<String>,
}

/// Who pays. Sent to PayTR, which asks for each, and written nowhere. It has
/// no `Debug`: a log of it would be the payer.
#[derive(Clone)]
pub struct Buyer {
    pub name: String,
    pub email: String,
    pub address: String,
    pub phone: String,
    pub ip: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Linked {
    id: String,
    state: String,
    amount_kurus: i64,
    currency: String,
    document_kind: String,
    document_id: String,
    company: String,
    test: Option<bool>,
}

/// The PayTR payment a link names. Another provider's link is not found: its
/// payment has no page here.
async fn linked(handle: &Handle, link: &str) -> Result<Linked> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus, currency, document_kind,
                    document_id, test,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM payment_transaction
             WHERE link = $link AND provider = 'paytr'{READ_AND} LIMIT 1"
        ))
        .bind(("link", link.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Linked> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("payment.no_such_link"))
}

/// What the document is called, and whether it still owes what the payment
/// is for. An invoice paid or cancelled another way since the link was opened
/// owes less, and its payer is not sent to pay it again; nor is the payer of a
/// quote that was not sent, or was said no to. A document that is gone leaves
/// nothing to pay and no page, unless its money was taken.
async fn document(ctx: &Ctx, row: &Linked) -> Result<(String, bool)> {
    match standing_document(ctx, row).await {
        Err(err) if err.status == 404 && row.state == "pending" => {
            Err(AppError::not_found("payment.no_such_link"))
        }
        Err(err) if err.status == 404 => Ok((String::new(), false)),
        read => read,
    }
}

async fn standing_document(ctx: &Ctx, row: &Linked) -> Result<(String, bool)> {
    let owed = |open: Decimal, places: i64| -> Result<bool> {
        Ok(decimal_of(row.amount_kurus, places)? <= open)
    };
    match row.document_kind.as_str() {
        "invoice" => {
            let invoice =
                xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                    .await?;
            let owes = invoice.issued
                && !invoice.cancelled
                && owed(invoice.open, invoice.places)?
                && (row.state != "pending"
                    || super::links::waiting(ctx, &row.document_id)
                        .await?
                        .is_none());
            Ok((invoice.number.unwrap_or_default(), owes))
        }
        "quote" => {
            let quote =
                xlarge_module_sales::published::quote_to_pay(ctx.handle(), &row.document_id)
                    .await?;
            let owes = quote.stands() && owed(quote.gross, quote.places)?;
            Ok((quote.label, owes))
        }
        "order" if row.state == "pending" => {
            let open =
                match xlarge_module_sales::published::order_prepay(ctx.handle(), &row.document_id)
                    .await
                {
                    Ok(order) => {
                        let balance = super::orders::receipts(ctx, &order, "").await?;
                        let paid = balance.total;
                        !balance.waiting()
                            && order.state == "draft"
                            && order.currency == row.currency
                            && order
                                .advance_minor
                                .is_none_or(|amount| amount - paid == row.amount_kurus)
                    }
                    Err(err) if err.code == "sales.order_has_no_lines" => false,
                    Err(err) => return Err(err),
                };
            Ok((String::new(), open))
        }
        _ => Ok((String::new(), true)),
    }
}

fn standing_of(row: &Linked, last: Option<&Try>, open: bool, now: DateTime<Utc>) -> Standing {
    match row.state.as_str() {
        "done" | "partly_refunded" => return Standing::Paid,
        "refunded" => return Standing::GivenBack,
        "failed" => return Standing::Closed,
        _ => {}
    }
    // An order under way is waited for, whatever became of the document: the
    // payer may have paid it already.
    let last_state = last.map(|last| last.state.as_str());
    match last_state {
        Some("open") if last.is_some_and(|last| !last.was_dropped(now)) => Standing::Waiting,
        _ if !open => Standing::Closed,
        Some("refused") => Standing::Refused,
        _ => Standing::Ready,
    }
}

impl Try {
    /// Claimed, and never given a page: the server stopped in between. PayTR
    /// gave nobody its page, so nobody can pay by this number.
    fn was_dropped(&self, now: DateTime<Utc>) -> bool {
        self.state == "open"
            && self.page.is_none()
            && now > self.created_at + Duration::seconds(STARTING_SECONDS)
    }

    fn page_is_open(&self, now: DateTime<Utc>) -> bool {
        self.state == "open" && self.closes_at.is_some_and(|closes| now < closes)
    }
}

/// An unused invoice link can follow a smaller balance. Once a
/// provider order exists, its notices must keep their original amount.
async fn current_balance(ctx: &Ctx, row: &mut Linked, unused: bool) -> Result<()> {
    if unused && row.state == "pending" && row.document_kind == "invoice" {
        let invoice =
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                .await
                .map_err(|err| {
                    if err.status == 404 {
                        AppError::not_found("payment.no_such_link")
                    } else {
                        err
                    }
                })?;
        if invoice.open > Decimal::ZERO {
            row.amount_kurus = row
                .amount_kurus
                .min(super::minor_of(invoice.open, invoice.places)?);
        }
    }
    Ok(())
}

/// The payment a link names, for its public page.
pub async fn pay_page(ctx: &Ctx, link: &str) -> Result<PayPage> {
    let mut row = linked(ctx.handle(), link).await?;
    let last = newest_try(ctx.handle(), &row.id).await?;
    current_balance(ctx, &mut row, last.is_none()).await?;
    let (label, owes) = document(ctx, &row).await?;
    let open = owes && enabled(ctx.handle(), "paytr").await?;
    let now = ctx.now();
    let waits = waits_for_a_person(ctx.handle(), &row.id).await?;
    let standing = match standing_of(&row, last.as_ref(), open, now) {
        next if next.may_start() && waits => Standing::Closed,
        next => next,
    };
    let test = match (row.test, standing, &last) {
        (Some(test), _, _) => test,
        (None, Standing::Waiting, Some(last)) => last.test,
        _ => !crate::settings::is_live(ctx.handle(), "paytr").await?,
    };
    // A document that owes nothing now, an order PayTR gave money of back, and a
    // return of any order nobody has seen to send nobody to pay. What PayTR says of the order is still waited for.
    let page = match last {
        Some(last)
            if standing == Standing::Waiting
                && owes
                && !last.returned
                && !waits
                && last.page_is_open(now) =>
        {
            last.page.as_deref().map(opened_page).transpose()?.flatten()
        }
        _ => None,
    };
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
    let seller = match xlarge_platform::identity::company_of(ctx.handle(), &row.company).await {
        Ok(company) => Some(company.name).filter(|name| !name.trim().is_empty()),
        Err(err) if err.status == 404 => None,
        Err(err) => return Err(err),
    };
    Ok(PayPage {
        refund: crate::published::returned(ctx.handle(), Some(&row.id)).await?,
        seller,
        standing,
        document_kind: row.document_kind,
        label,
        amount: decimal_of(row.amount_kurus, i64::from(places))?,
        places,
        currency: row.currency,
        test,
        page,
    })
}

/// PayTR's page address, sealed: whoever has it sees the payer's order.
fn sealed_page(page: &str) -> Result<String> {
    xlarge_platform::second_step::key()
        .ok_or_else(|| AppError::new("payment.no_sealing_key"))?
        .seal(page.as_bytes())
}

/// None when this server's key is not the one that sealed it.
fn opened_page(sealed: &str) -> Result<Option<String>> {
    let Some(key) = xlarge_platform::second_step::key() else {
        return Ok(None);
    };
    Ok(key
        .open(sealed)
        .ok()
        .and_then(|page| String::from_utf8(page).ok()))
}

/// Open PayTR's page for the payment a link names, or find the one already
/// open. A payment has one open order at a time, held by a unique index: two
/// payers of one link, or one who presses twice, are sent to the same page,
/// and PayTR takes an order's money once. `goods` is what PayTR shows as
/// bought. Afterwards [`pay_page`] says where it stands.
pub async fn pay_start(
    ctx: &Ctx,
    link: &str,
    buyer: &Buyer,
    goods: &str,
    return_url: &str,
    language: &str,
) -> Result<()> {
    let mut row = linked(ctx.handle(), link).await?;
    if row.state != "pending" {
        return Ok(());
    }
    if !enabled(ctx.handle(), "paytr").await? {
        return Err(AppError::new("payment.provider_off").on_field("kind"));
    }
    let paytr = providers::paytr(ctx.handle(), xlarge_platform::egress::current())
        .await?
        .in_language(language);
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
    let expected = row.amount_kurus;
    if row.document_kind == "invoice" {
        let unused = newest_try(ctx.handle(), &row.id).await?.is_none();
        current_balance(ctx, &mut row, unused).await?;
    }
    let order = Order {
        amount_kurus: row.amount_kurus,
        currency: row.currency.clone(),
        places,
        reference: ids::new_id(),
        description: goods.to_string(),
        return_url: return_url.to_string(),
        merchant: String::new(),
        email: buyer.email.clone(),
        ip: buyer.ip.clone(),
        name: buyer.name.clone(),
        address: buyer.address.clone(),
        phone: buyer.phone.clone(),
    };
    providers::paytr_takes(&order)?;
    if !clear_the_way(ctx, &row).await? {
        return Ok(());
    }
    if !document(ctx, &row).await?.1 {
        return Err(AppError::new("payment.nothing_due"));
    }
    can_be_recorded(ctx, &row.document_kind, &row.document_id, row.amount_kurus).await?;
    // The link may outlive the terms in force at checkout.
    if row.document_kind == "cart" {
        if row.document_id.starts_with("pos-sale:") {
            ctx.ask_before_the_money("payment.begin", &["pos", "stock"])?;
        } else {
            ctx.ask_before_the_money("payment.begin", &["website"])?;
            if ctx.is_read_only("loyalty")
                && crate::port::door()?
                    .cart_has_code(ctx, &row.document_id)
                    .await?
            {
                ctx.refuse_read_only("loyalty", "payment.begin")?;
            }
        }
    }
    match claim(ctx, &row, expected, &order.reference, !paytr.is_live()).await {
        Ok(()) => {}
        // Another request opened one in between: its page is this payer's too.
        Err(err) if err.code == "db.duplicate" => return Ok(()),
        Err(err) => return Err(err),
    }
    ask_for_the_page(ctx, &paytr, &order).await
}

/// Whether a new order may be opened: false when one is under way, whose page
/// is the one to use. One that ended with nothing said is closed first.
async fn clear_the_way(ctx: &Ctx, row: &Linked) -> Result<bool> {
    let Some(last) = newest_try(ctx.handle(), &row.id).await? else {
        return Ok(true);
    };
    let now = ctx.now();
    if last.state != "open" {
        return Ok(!waits_for_a_person(ctx.handle(), &row.id).await?);
    }
    if last.was_dropped(now) {
        lapse(ctx, &last.order).await?;
        return Ok(!waits_for_a_person(ctx.handle(), &row.id).await?);
    }
    // A page that has closed is still waited for: PayTR may yet say it was
    // paid, and a second order would let it be paid twice.
    Ok(false)
}

/// Hold the payment for this order, before PayTR hears of it.
async fn claim(ctx: &Ctx, row: &Linked, expected: i64, order: &str, test: bool) -> Result<()> {
    overlap().await;
    let now = ctx.now();
    let (open, companies) = bound(ctx.handle());
    ctx.handle()
        .guarded(format!(
            "LET $locked = (UPDATE type::record('payment_transaction',$id)
                 SET version += 1, amount_kurus = $amount
                 WHERE state = 'pending' AND amount_kurus = $expected {READ_AND} RETURN VALUE id);
             IF array::len($locked)=0 {{
                 THROW '{{\"code\":\"payment.cannot_move\",\"field\":\"state\"}}'
             }};
             CREATE type::record('payment_try', $order) SET
                 payment = type::record('payment_transaction', $id),
                 holds = $id, test = $test, created_at = <datetime>$now,
                 closes_at = <datetime>$closes, next_ask_at = <datetime>$ask"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("expected", expected)
        .bind("amount", row.amount_kurus)
        .bind("id", row.id.clone())
        .bind("order", order.to_string())
        .bind("test", test)
        .bind("now", now.to_rfc3339())
        .bind(
            "closes",
            (now + Duration::minutes(PAGE_MINUTES)).to_rfc3339(),
        )
        .bind("ask", (now + Duration::minutes(ASK_AFTER[0])).to_rfc3339())
        .run()
        .await
        .map(|_| ())
}

async fn ask_for_the_page(ctx: &Ctx, paytr: &PayTr, order: &Order) -> Result<()> {
    let page = match paytr.start(order).await {
        Ok(started) => sealed_page(&started.url),
        Err(err) => Err(err),
    };
    let page = match page {
        Ok(page) => page,
        Err(err) => {
            // Nobody was given a page, so nobody can pay by this number.
            lapse(ctx, &order.reference).await?;
            return Err(err);
        }
    };
    ctx.handle()
        .guarded("UPDATE type::record('payment_try', $order) SET page = $page WHERE state = 'open'")
        .bind("order", order.reference.clone())
        .bind("page", page)
        .run()
        .await
        .map(|_| ())
}

/// Close an order nobody paid. Money that comes for it after all is still
/// taken, by PayTR's signature.
async fn lapse(ctx: &Ctx, order: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_try', $order) SET
                 state = 'lapsed', holds = NONE, page = NONE, next_ask_at = NONE
             WHERE state = 'open'",
        )
        .bind("order", order.to_string())
        .run()
        .await
        .map(|_| ())
}

/// PayTR's notice for one payment, the form it posts as it came. See
/// [`paytr_told`].
pub async fn paytr_notice(ctx: &Ctx, body: &[u8]) -> Result<Attempt> {
    Ok(paytr_told(ctx, body).await?.attempt)
}

/// PayTR's notice, checked and stored. A wrong signature, an order this
/// workspace did not open, another amount or currency than the payment's, and
/// a test mark that is not the order's own are refused and move nothing; of a
/// notice PayTR signed, the order keeps why, for the seller to read. A
/// refusal is kept on its order and leaves the payment pending, as another try
/// may still pay it. PayTR repeats a notice until it is answered: one stored
/// before moves nothing.
pub async fn paytr_told(ctx: &Ctx, body: &[u8]) -> Result<Told> {
    let paytr = providers::paytr(ctx.handle(), xlarge_platform::egress::current()).await?;
    let told = match paytr.told(body) {
        Ok(told) => told,
        Err(err) => {
            if let Some(order) = paytr.signed_order(body) {
                let why = match err.code.as_str() {
                    "payment.not_settled" => "payment.notice.amount",
                    _ => "payment.notice.unreadable",
                };
                not_believed(ctx, &order, why).await?;
            }
            return Err(err);
        }
    };
    let order = told.event.reference.clone();
    let kept = try_of(ctx.handle(), &order).await?;
    // An order with no row is the payment's own id, as a payment begun under
    // a caller's key is asked for.
    let payment = kept.as_ref().map_or(&order, |kept| &kept.payment);
    let attempt = load(ctx.handle(), payment).await?;
    if attempt.provider != "paytr" {
        return Err(AppError::new("payment.cannot_move").on_field("provider"));
    }
    // An order with no row has no mark of its own, and follows the store.
    let test = kept.as_ref().map_or(!paytr.is_live(), |kept| kept.test);
    if let Err(err) = same_money(&told, test) {
        let why = if told.unmarked {
            NO_TEST_MARK
        } else {
            "payment.notice.other_money"
        };
        not_believed(ctx, &order, why).await?;
        return Err(err);
    }
    if told.event.state == "done"
        && let Err(err) = same_sum(ctx, &attempt, &told).await
    {
        if err.status < 500 {
            not_believed(ctx, &order, "payment.notice.amount").await?;
        }
        return Err(err);
    }
    if kept.is_some_and(|kept| kept.state == "paid") {
        // The first delivery may have stopped before the invoice's payment.
        let attempt = finish(ctx, &attempt.id).await?;
        return Ok(Told {
            attempt,
            order,
            said: Said::Before,
        });
    }
    if told.event.state != "done" {
        return refused(ctx, attempt, order, &told).await;
    }
    settle(ctx, &attempt, order, told.test, true).await
}

/// The code of a test's order whose money came with no test mark.
const NO_TEST_MARK: &str = "payment.notice.no_test_mark";

/// Keep on its order why a notice PayTR signed was not believed. PayTR says it
/// again and again, and what a person has dealt with stays dealt with.
async fn not_believed(ctx: &Ctx, order: &str, why: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_try', $order) SET
                 refused_notice = $why, dealt_at = NONE, dealt_by = NONE
             WHERE refused_notice != $why",
        )
        .bind("order", order.to_string())
        .bind("why", why)
        .run()
        .await
        .map(|_| ())
}

/// PayTR does not sign its test mark, so it has to be the one the order was
/// opened with, whichever way the store has been switched since: a test's
/// money is none, and real money is not a test's.
fn same_money(told: &PayTrTold, test: bool) -> Result<()> {
    if told.test == test {
        return Ok(());
    }
    Err(AppError::new("payment.not_settled").on_field("status"))
}

/// PayTR says an order was paid: believed only for the payment's own amount
/// and currency.
async fn same_sum(ctx: &Ctx, attempt: &Attempt, told: &PayTrTold) -> Result<()> {
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &attempt.currency).await?;
    if told.event.currency != attempt.currency
        || told.event.minor_at(places)? != attempt.amount_kurus
    {
        return Err(AppError::new("payment.not_settled").on_field("amountKurus"));
    }
    Ok(())
}

/// PayTR took no money for this order. Kept on the order, whose payment stays
/// as it is. One PayTR gave money back of keeps its turns: see [`open_tries`].
async fn refused(ctx: &Ctx, attempt: Attempt, order: String, told: &PayTrTold) -> Result<Told> {
    overlap().await;
    let mut written = ctx
        .handle()
        .guarded(
            "LET $kept = type::record('payment_try', $order).*;
             IF $kept.state IN ['paid', 'refused'] { RETURN 'before' };
             UPSERT type::record('payment_try', $order) SET
                 payment = type::record('payment_transaction', $id),
                 state = 'refused', holds = NONE, page = NONE,
                 next_ask_at = IF $kept.returned_at != NONE { $kept.next_ask_at } ELSE { NONE },
                 trouble = NONE, unnoted = array::append(unnoted ?? [], 'refused'),
                 test = $test, reason = $reason ?? NONE;
             RETURN 'refused'",
        )
        .bind("order", order.clone())
        .bind("id", attempt.id.clone())
        .bind("test", told.test)
        .bind("reason", told.reason.clone())
        .run_block()
        .await?;
    let said = match written.answer::<Option<String>>()?.as_deref() {
        Some("refused") => Said::Refused,
        _ => Said::Before,
    };
    Ok(Told {
        attempt,
        order,
        said,
    })
}

/// What the payment's invoice is given in the write that settles it.
enum Placing {
    /// The payment is of no invoice, or is not waiting any more.
    Nothing,
    Payment(String, xlarge_module_invoice::published::Written),
    /// The invoice does not take it: the code of why.
    Refused(String),
}

/// PayTR said that money of an order was given back in its own panel. How much
/// is not read, so a person puts what is left on the invoice.
pub(super) const GIVEN_BACK: &str = "payment.paytr_given_back";

/// PayTR says that money of this order was given back. Kept whatever state the
/// order is in, as a notice may have settled it while PayTR was asked. Money
/// that is not on its invoice stays off it from now on; a payment that is on
/// it is left for a person. `what` is the digest of the returns PayTR named:
/// the same again is no news, and any other lists the order again, also after
/// a person dealt with it.
async fn returned(ctx: &Ctx, order: &str, what: Option<&String>) -> Result<()> {
    let write = ctx
        .handle()
        .guarded(
            "LET $news = (UPDATE type::record('payment_try', $order) SET
                 returned_at = returned_at ?? <datetime>$now, returned_what = $what ?? NONE,
                 dealt_at = NONE, dealt_by = NONE
             WHERE returned_at = NONE OR returned_what != ($what ?? NONE)
             RETURN VALUE payment);
             LET $payments = (UPDATE payment_transaction SET
                 unrecorded = $given_back, dealt_at = NONE, dealt_by = NONE,
                 version = version + 1
             WHERE id IN $news AND state = 'done' AND provider_ref = $order
                   AND (invoice_payment ?? '') = '' RETURN VALUE id);",
        )
        .bind("order", order)
        .bind("now", ctx.now().to_rfc3339())
        .bind("what", what)
        .bind("given_back", GIVEN_BACK);
    super::discard_advances(ctx, write).run().await.map(|_| ())
}

/// Whether PayTR gave back money of one of this payment's orders and nobody
/// has seen to it: its payer is not sent to pay again meanwhile.
async fn waits_for_a_person(handle: &Handle, payment: &str) -> Result<bool> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM payment_try
             WHERE payment = type::record('payment_transaction', $payment)
                   AND returned_at != NONE AND dealt_at = NONE
                   AND {THROUGH_PAYMENT} LIMIT 1"
        ))
        .bind(("payment", payment.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

async fn placing(ctx: &Ctx, payment: &str, test: bool, day: &str) -> Result<Placing> {
    let mut row = settled(ctx.handle(), payment).await?;
    if row.state != "pending" || row.document_kind != "invoice" {
        return Ok(Placing::Nothing);
    }
    row.test = Some(test);
    row.done_on = Some(day.to_string());
    Ok(
        match invoice_payment_for(ctx, &row, &row.document_id).await {
            Ok((id, written)) => Placing::Payment(id, written),
            Err(err) => Placing::Refused(err.code),
        },
    )
}

/// PayTR took the money for this order. The order is paid, the payment goes
/// done and its invoice is given the payment in one transaction, once: a stop
/// leaves all of it or none, and none is said again by PayTR. An invoice that
/// does not take it leaves why on the payment in that same write. A payment
/// another order paid first, or one that is closed, does not move: the money is
/// kept on this order, by name, for a person to give back. So is an order whose
/// money PayTR gave back: it never takes the payment, which another order of it
/// may still pay; and it keeps its turns to be asked about, see [`open_tries`].
/// `noticed` when PayTR's notice says so, which the chain then says.
async fn settle(
    ctx: &Ctx,
    attempt: &Attempt,
    order: String,
    test: bool,
    noticed: bool,
) -> Result<Told> {
    // A second delivery may have read this same row. The pause is only on in
    // a test.
    overlap().await;
    let day = ctx.today().to_string();
    let mut tries = 0;
    let said = loop {
        tries += 1;
        let placing = placing(ctx, &attempt.id, test, &day).await?;
        let placed = matches!(placing, Placing::Payment(..));
        let settling = Settling {
            payment: &attempt.id,
            order: &order,
            test,
            noticed,
            day: &day,
        };
        match settling.write(ctx, placing).await {
            Ok(said) => break said,
            // The invoice moved meanwhile: worked out again.
            Err(err) if matches!(err.code.as_str(), "invoice.stale" | "db.busy") && tries < 3 => {}
            // The payment could not be written: the money is, with why. When
            // that cannot be written either, nothing is.
            Err(err) if placed => {
                break settling.write(ctx, Placing::Refused(err.code)).await?;
            }
            Err(err) => return Err(err),
        }
    };
    if said == Said::Unplaced {
        tracing::warn!(
            payment = %attempt.id,
            "PayTR collected money for a payment that could not take it"
        );
    }
    Ok(Told {
        attempt: finish(ctx, &attempt.id).await?,
        order,
        said,
    })
}

/// One settlement: which payment, by which order, and what is kept of it.
struct Settling<'a> {
    payment: &'a str,
    order: &'a str,
    test: bool,
    noticed: bool,
    day: &'a str,
}

impl Settling<'_> {
    async fn write(&self, ctx: &Ctx, placing: Placing) -> Result<Said> {
        let (payment, written, refused) = match placing {
            Placing::Nothing => (None, None, None),
            Placing::Payment(id, written) => (Some(id), Some(written), None),
            Placing::Refused(code) => (None, None, Some(code)),
        };
        let statement = written.as_ref().map_or("", |written| written.statement);
        let mut guarded = ctx
            .handle()
            .guarded(format!(
                "LET $kept = type::record('payment_try', $order).*;
                 IF $kept.state = 'paid' {{ RETURN 'before' }};
                 LET $given_back = ($kept.returned_at ?? NONE) != NONE;
                 LET $closed = $kept.state IN ['lapsed','refused'] AND type::record('payment_transaction',$id).document_kind IN ['order','quote'];
                 LET $went = (UPDATE type::record('payment_transaction', $id) SET
                     state = 'done', done_on = $day, provider_ref = $order, test = $test,
                     invoice_payment = $payment ?? NONE, unrecorded = IF document_kind = 'event' THEN 'payment.ticket_unconfirmed'
                     ELSE IF document_kind = 'event_booth' THEN 'payment.booth_unconfirmed' ELSE ($refused ?? NONE) END,
                     advance_due = IF document_kind = 'order' THEN true ELSE NONE END,
                     version = version + 1
                 WHERE state = 'pending' AND !$given_back AND !$closed RETURN VALUE id);
                 IF array::len($went) > 0 {{ {statement} }};
                 LET $now = type::record('payment_transaction', $id).*;
                 LET $unplaced = IF $given_back {{ $known }}
                     ELSE IF $now.provider_ref = $order {{ NONE }}
                     ELSE IF $now.state = 'failed' OR ($closed AND $now.state = 'pending') {{ 'payment.paytr_closed' }}
                     ELSE {{ 'payment.paytr_paid_twice' }};
                 IF $now.document_kind = 'invoice' AND $now.state = 'failed' AND !$given_back {{
                     UPDATE payment_transaction SET state = 'failed', version += 1
                     WHERE document_kind = 'invoice' AND document_id = $now.document_id
                       AND company = $now.company AND state = 'pending';
                 }};
                 LET $said = IF $unplaced = NONE {{ 'paid' }} ELSE {{ 'unplaced' }};
                 UPSERT type::record('payment_try', $order) SET
                     payment = type::record('payment_transaction', $id),
                     state = 'paid', holds = NONE, page = NONE,
                     returns_known = true, returns_checked = IF $noticed {{ NONE }} ELSE {{ <datetime>$checked }},
                     next_ask_at = IF $given_back {{ $kept.next_ask_at }} ELSE {{ NONE }},
                     trouble = NONE, reason = NONE, refused_notice = NONE,
                     dealt_at = IF $given_back {{ $kept.dealt_at }} ELSE {{ NONE }},
                     dealt_by = IF $given_back {{ $kept.dealt_by }} ELSE {{ NONE }},
                     unnoted = IF $noticed {{ array::append(unnoted ?? [], $said) }}
                         ELSE {{ unnoted ?? [] }},
                     test = $test, unplaced = $unplaced;
                 RETURN $said"
            ))
            .bind("order", self.order)
            .bind("id", self.payment)
            .bind("test", self.test)
            .bind("noticed", self.noticed)
            .bind("checked", ctx.now().to_rfc3339())
            .bind("day", self.day)
            .bind("payment", payment)
            .bind("refused", refused)
            .bind("known", GIVEN_BACK);
        if let Some(written) = written {
            guarded = guarded.bind(written.bind, written.values);
        }
        let mut done = guarded.run_block().await?;
        Ok(match done.answer::<Option<String>>()?.as_deref() {
            Some("paid") => Said::Paid,
            Some("unplaced") => Said::Unplaced,
            _ => Said::Before,
        })
    }
}

/// What notices did to this order that the chain does not say yet, first to
/// last. Written with what they did, so a line lost after that is still owed.
pub async fn unnoted(ctx: &Ctx, order: &str) -> Result<Vec<String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Owed {
        unnoted: Vec<String>,
    }
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT unnoted FROM ONLY type::record('payment_try', $order)")
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    let owed: Option<Owed> = response.take(0).map_err(AppError::from)?;
    Ok(owed.map(|owed| owed.unnoted).unwrap_or_default())
}

/// The chain says it now. What another notice did stays owed.
pub async fn noted(ctx: &Ctx, order: &str, said: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_try', $order) SET
                 unnoted = array::complement(unnoted, [$said])
             WHERE unnoted CONTAINS $said",
        )
        .bind("order", order.to_string())
        .bind("said", said.to_string())
        .run()
        .await
        .map(|_| ())
}

/// What asking PayTR about its open orders came to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedAbout {
    pub asked: usize,
    /// PayTR said it was paid, and the payment is done.
    pub paid: usize,
    /// PayTR's page is closed and PayTR knows no payment: another try may be
    /// made.
    pub lapsed: usize,
    /// Still not known, or asked only whether more was given back.
    pub waiting: usize,
    /// Payments for which this pass recorded a receipt, granted credits,
    /// confirmed an order or posted an outstanding fee.
    pub finished: usize,
    /// The same, that still do not fit: the row now says why.
    pub marked: usize,
}

impl AskedAbout {
    /// Nobody was asked and nothing moved.
    pub fn is_nothing(&self) -> bool {
        self.asked == 0 && self.finished == 0 && self.marked == 0
    }
}

/// Ask PayTR's status page about the orders whose notice has not come. The job
/// asks about those whose turn it is; a person who asks is answered about
/// every open one of their companies. An order PayTR does not answer for clearly stays open, with
/// what went wrong, and once the last ask is spent it waits for a person.
///
/// Before that, what is done and unfinished is finished: a payment with
/// neither the invoice's payment nor why there is none, one whose reason may
/// be gone by now, credits that were paid for and not given, and an order
/// whose prepayment is done and that still waits for it.
pub async fn paytr_ask(ctx: &Ctx) -> Result<AskedAbout> {
    let now = ctx.now();
    let mut came_to = AskedAbout::default();
    crate::cards::recover(ctx).await?;
    finish_what_is_left(ctx, &mut came_to).await?;
    check_returns(ctx, &mut came_to).await?;
    let due = open_tries(ctx.handle(), ctx.principal().is_system().then_some(now)).await?;
    if due.is_empty() {
        return Ok(came_to);
    }
    // A store whose key is gone cannot ask. Its orders say so.
    let paytr = providers::paytr(ctx.handle(), xlarge_platform::egress::current()).await;
    for one in due.iter().take(MOST_AT_ONCE) {
        came_to.asked += 1;
        if one.was_dropped(now) {
            lapse(ctx, &one.order).await?;
            came_to.lapsed += 1;
            continue;
        }
        let said = match &paytr {
            Ok(paytr) => paytr.ask(&one.order).await,
            Err(err) => Err(err.clone()),
        };
        let taken = match said {
            Ok(Some(told)) => match same_money(&told, one.test) {
                Ok(()) => {
                    let attempt = load(ctx.handle(), &one.payment).await?;
                    match same_sum(ctx, &attempt, &told).await {
                        Ok(()) => settle(ctx, &attempt, one.order.clone(), told.test, false)
                            .await
                            .map(Some),
                        Err(err) => Err(err),
                    }
                }
                Err(_) if told.unmarked => Err(AppError::new(NO_TEST_MARK)),
                Err(err) => Err(err),
            },
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        };
        match taken {
            Ok(Some(_)) => {
                // One that keeps its turns has used this one. A refused order PayTR
                // now says it took the money of is settled as by its notice.
                ask_later(ctx, one, now, None).await?;
                if one.state == "paid" {
                    came_to.waiting += 1;
                } else {
                    came_to.paid += 1;
                }
            }
            Ok(None) if one.state == "open" && one.is_over(now) => {
                lapse(ctx, &one.order).await?;
                came_to.lapsed += 1;
            }
            Ok(None) => {
                ask_later(ctx, one, now, None).await?;
                came_to.waiting += 1;
            }
            Err(err) if err.code == GIVEN_BACK => {
                returned(ctx, &one.order, err.params.get("returns")).await?;
                ask_later(ctx, one, now, None).await?;
                came_to.waiting += 1;
            }
            Err(err) => {
                tracing::warn!(
                    payment = %one.payment,
                    code = %err.code,
                    "PayTR could not be asked about a payment"
                );
                ask_later(ctx, one, now, Some(&err.code)).await?;
                came_to.waiting += 1;
            }
        }
    }
    Ok(came_to)
}

/// The credit purchases whose payment is done and whose credits are not given.
async fn credits_not_given(handle: &Handle) -> Result<Vec<String>> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE document_id FROM payment_transaction
             WHERE document_kind = 'credit' AND {CAN_FINISH} AND unrecorded = NONE {READ_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let paid: Vec<String> = response.take(0).map_err(AppError::from)?;
    if paid.is_empty() {
        return Ok(paid);
    }
    xlarge_module_partners::published::payment::purchases_waiting(handle, paid).await
}

/// Orders settled by a build that did not mark their advance, whose money is
/// there and whose confirmation is not. They are confirmed and nothing is
/// recorded on their invoice. A reason that build left on a confirmed one is
/// cleared here, without waiting for a turn in the bounded queue.
async fn orders_not_confirmed(ctx: &Ctx, came_to: &mut AskedAbout) -> Result<Vec<String>> {
    let handle = ctx.handle();
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE document_id FROM payment_transaction
             WHERE document_kind = 'order' AND advance_due = NONE
                   AND (invoice_payment ?? '') = '' AND {CAN_FINISH} {READ_AND};
             SELECT VALUE document_id FROM payment_transaction
             WHERE document_kind = 'order' AND advance_due = NONE
                   AND unrecorded != NONE AND {CAN_FINISH} {READ_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let paid: Vec<String> = response.take(0).map_err(AppError::from)?;
    let marked: Vec<String> = response.take(1).map_err(AppError::from)?;
    if !marked.is_empty() {
        let received = xlarge_module_sales::published::prepayments_received(handle, marked).await?;
        if !received.is_empty() {
            let mut cleared = handle
                .guarded(format!(
                    "UPDATE payment_transaction SET unrecorded = NONE, version += 1
                     WHERE document_kind = 'order' AND document_id IN $received
                       AND advance_due = NONE AND unrecorded != NONE AND {CAN_FINISH} {READ_AND}
                     RETURN VALUE record::id(id)"
                ))
                .bind("xl_open", open)
                .bind("xl_companies", companies)
                .bind("received", received)
                .run()
                .await?;
            came_to.finished += cleared.answer::<Vec<String>>()?.len();
        }
    }
    if paid.is_empty() || ctx.is_read_only("sales") || ctx.is_read_only("invoice") {
        return Ok(Vec::new());
    }
    xlarge_module_sales::published::prepayments_due(handle, paid).await
}

/// Pick up unfinished payments from any provider. Only advances marked at
/// settlement can be recorded automatically, even after order confirmation.
async fn finish_what_is_left(ctx: &Ctx, came_to: &mut AskedAbout) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Left {
        id: String,
        unrecorded: Option<String>,
        // A fee alone is finished only if posting it moved the row.
        fee_version: Option<i64>,
    }
    // Nothing is given while the partners' wallet is read-only: it waits here.
    let credits = if ctx.is_read_only("partners") {
        Vec::new()
    } else {
        credits_not_given(ctx.handle()).await?
    };
    let unconfirmed = orders_not_confirmed(ctx, came_to).await?;
    if !ctx.is_read_only("invoice") && !ctx.is_read_only("sales") {
        let (open, companies) = bound(ctx.handle());
        let booked: Vec<String> = ctx
            .handle()
            .company_read()
            .conn()
            .query(format!(
                "SELECT VALUE document_id FROM payment_transaction WHERE document_kind='order'
             AND (invoice_payment!=NONE OR advance_due=false) {READ_AND}
             GROUP BY document_id"
            ))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await?
            .take(0)?;
        for id in xlarge_module_sales::published::prepayments_due(ctx.handle(), booked).await? {
            if let Err(err) = super::orders::refresh_order(ctx, &id).await {
                tracing::warn!(order=%id,code=%err.code,"booked advance still waiting");
            }
        }
    }
    let orders = !ctx.is_read_only("invoice") && !ctx.is_read_only("sales");
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, unrecorded,
                    IF invoice_payment != NONE OR advance_due = false THEN version END AS fee_version
             FROM payment_transaction
             WHERE {CAN_FINISH}
                   AND ((document_kind IN ['invoice','quote'] AND (invoice_payment ?? '') = '')
                        OR ($fees AND fee_posted = false AND fee_kurus > 0 AND fee_profile != NONE
                            AND document_kind = 'order' AND (done_on ?? '') >= $fees_since
                            AND (invoice_payment != NONE OR advance_due = false))
                        OR (document_kind = 'credit' AND document_id IN $credits)
                        OR (document_kind = 'order' AND $orders AND (invoice_payment ?? '') = '' AND (unrecorded ?? '') != 'payment.order_cancelled'
                            AND (advance_due = true OR (advance_due = NONE AND document_id IN $unconfirmed)))) {READ_AND}
             ORDER BY RAND() LIMIT {MOST_LEFT}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("fees", ctx.workspace_has("accounting") && !ctx.is_read_only("accounting")))
        .bind(("fees_since", (ctx.today().date - chrono::Days::new(FEE_DAYS)).to_string()))
        .bind(("orders", orders))
        .bind(("unconfirmed", unconfirmed))
        .bind(("credits", credits))
        .await
        .map_err(AppError::from)?;
    let left: Vec<Left> = response.take(0).map_err(AppError::from)?;
    for one in left {
        match finish(ctx, &one.id).await {
            Ok(now) if now.unrecorded.is_none() && Some(now.version) != one.fee_version => {
                came_to.finished += 1
            }
            Ok(now) if now.unrecorded != one.unrecorded => came_to.marked += 1,
            Ok(_) => {}
            // It stays in the list, and the next pass takes it up again.
            Err(err) => tracing::warn!(
                payment = %one.id,
                code = %err.code,
                "a payment that is done could not be finished"
            ),
        }
    }
    Ok(())
}

impl Try {
    /// PayTR's page is closed, and long enough for its books to say so.
    fn is_over(&self, now: DateTime<Utc>) -> bool {
        self.closes_at
            .is_none_or(|closes| now > closes + Duration::minutes(GRACE_MINUTES))
    }
}

/// The open orders, oldest first: every one, or those due at `due`. One PayTR
/// gave money back of is asked about to its last turn, as PayTR may name
/// another return: neither the person who closed the return nor a notice ends
/// that. With no turn left it is asked about no more.
async fn open_tries(handle: &Handle, due: Option<DateTime<Utc>>) -> Result<Vec<Try>> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS}, id FROM payment_try
             WHERE (state = 'open'
                    OR (returned_at != NONE AND next_ask_at != NONE))
                   AND ($due = NONE OR next_ask_at <= $due)
                   AND ($due = NONE OR next_ask_at != NONE)
                   AND {THROUGH_PAYMENT}
             ORDER BY id LIMIT {MOST_AT_ONCE}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("due", due))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// This turn is used, and the next one is set, if one is left. An order a
/// notice ended meanwhile keeps the end, unless it still had a turn for its
/// return.
async fn ask_later(ctx: &Ctx, one: &Try, now: DateTime<Utc>, trouble: Option<&str>) -> Result<()> {
    let next = usize::try_from(one.asks + 1)
        .ok()
        .and_then(|asks| ASK_AFTER.get(asks))
        .map(|minutes| (now + Duration::minutes(*minutes)).to_rfc3339());
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_try', $order) SET
                 asks = asks + 1, trouble = $trouble ?? NONE,
                 next_ask_at = IF $next = NULL OR $next = NONE { NONE } ELSE { <datetime>$next }
             WHERE state = 'open'
                   OR (returned_at != NONE AND (state = 'lapsed' OR next_ask_at != NONE))",
        )
        .bind("order", one.order.clone())
        .bind("trouble", trouble)
        .bind("next", next)
        .run()
        .await
        .map(|_| ())
}

/// A PayTR payment a person has to look at, as the settings screen lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookAt {
    pub apply_id: Option<String>,
    pub review_id: Option<String>,
    pub sales_order: Option<String>,
    pub advance: Option<String>,
    /// PayTR's order number, which is how its panel finds it.
    pub order: String,
    pub amount: Decimal,
    pub currency: String,
    pub test: bool,
    /// The code of why.
    pub why: String,
    pub opened_at: DateTime<Utc>,
    /// A person may say it is dealt with. Not while PayTR or the machine may
    /// still finish it.
    pub may_be_dealt_with: bool,
}

#[derive(Debug, Default, Deserialize, SurrealValue)]
struct LookRow {
    review_id: Option<String>,
    payment_id: Option<String>,
    sales_order: Option<String>,
    order: String,
    amount_kurus: i64,
    currency: String,
    test: bool,
    returned: Option<String>,
    unplaced: Option<String>,
    refused_notice: Option<String>,
    trouble: Option<String>,
    unrecorded: Option<String>,
    /// Neither PayTR nor the machine will move it by itself.
    over: bool,
    created_at: DateTime<Utc>,
    dealt_by: Option<String>,
    dealt_at: Option<DateTime<Utc>>,
}

impl LookRow {
    /// The code of why it is listed. An invoice's own words for a refusal are
    /// said to whoever types a payment in, and name what this list has not.
    fn why(self) -> String {
        let unrecorded = self.unrecorded.map(|code| {
            match code.as_str() {
                "invoice.no_rate_for_the_day" => "payment.unrecorded.no_rate",
                "invoice.pays_more_than_open" => "payment.unrecorded.more_than_open",
                "invoice.not_issued" => "payment.unrecorded.not_issued",
                "payment.order_currency" => "payment.order_currency",
                "payment.ticket_unconfirmed"
                | "payment.booth_unconfirmed"
                | "payment.advance_waiting"
                | "payment.advance_foreign"
                | "payment.advance_paid"
                | "payment.late_refunded"
                | "payment.transfer_retired"
                | "payment.charge_unknown"
                | "payment.order_cancelled"
                | "payment.quote_waiting"
                | "payment.quote_revised"
                | "payment.quote_refused"
                | "payment.quote_review" => code.as_str(),
                code if code.starts_with("payment.iyzico_") => code,
                GIVEN_BACK => GIVEN_BACK,
                NOT_YET => NOT_YET,
                CREDITS_NOT_GIVEN => CREDITS_NOT_GIVEN,
                _ => "payment.note.unrecorded",
            }
            .to_string()
        });
        unrecorded
            .or(self.returned)
            .or(self.unplaced)
            .or(self.refused_notice)
            .or(self.trouble)
            .unwrap_or_else(|| "payment.paytr_not_said".to_string())
    }
}

/// Done, with neither the invoice's payment nor why there is none.
pub(super) const NOT_YET: &str = "payment.unrecorded.not_yet";
/// Paid for, and the credits are not on the wallet.
const CREDITS_NOT_GIVEN: &str = "payment.credits_not_given";

/// The payments PayTR has not settled by itself, newest first and fifty at
/// most: money it collected that is on no payment, whose invoice did not take
/// the payment or whose credits were not given, notices it signed that were not
/// believed, orders PayTR gave money of back, and orders whose page is closed
/// with nothing said. Those of the reader's companies.
pub async fn look_at(ctx: &Ctx) -> Result<Vec<LookAt>> {
    Ok(newest_to_look_at(ctx).await?.0)
}

/// Why an order is listed for a return, as the database works it out: nothing
/// when its payment's own row says it already.
const RETURNED: &str = "IF returned_at != NONE
        AND !(payment.provider_ref = record::id(id) AND payment.unrecorded != NONE)
        { 'payment.paytr_given_back' } ELSE { NONE }";

/// [`look_at`], and whether there are more than it shows.
pub(crate) async fn newest_to_look_at(ctx: &Ctx) -> Result<(Vec<LookAt>, bool)> {
    let mut rows = listed(ctx, "", false, MOST_LISTED + 1).await?;
    let cut = rows.len() > MOST_LISTED;
    rows.truncate(MOST_LISTED);
    Ok((rows, cut))
}

/// The newest payments a person may mark as dealt with, one line an order.
/// `typed` keeps the orders whose number holds it, in capitals or not.
pub(crate) async fn may_be_dealt_with(ctx: &Ctx, typed: &str, most: usize) -> Result<Vec<LookAt>> {
    // An order and its payment may each have a line.
    let mut rows = listed(ctx, typed, true, most.saturating_mul(2)).await?;
    let mut seen = std::collections::BTreeSet::new();
    rows.retain(|row| seen.insert(row.order.clone()));
    rows.truncate(most);
    Ok(rows)
}

/// Refunded transactions still identify the order for receipts entered
/// directly on its invoices. Keep the original payment id where available.
async fn list_advances(
    ctx: &Ctx,
    rows: &mut Vec<LookRow>,
) -> Result<std::collections::BTreeMap<String, String>> {
    use xlarge_module_sales::published as sales;
    let (open, companies) = bound(ctx.handle());
    // Confirmation settles the order currency only. A different currency
    // or an unanswered receipt still needs review after confirmation.
    #[derive(Deserialize, SurrealValue)]
    struct History {
        document_id: String,
        currencies: Vec<String>,
        waiting: i64,
    }
    let history: Vec<History> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT document_id, array::group(currency) AS currencies,
                count(advance_due=false AND dealt_at=NONE) AS waiting
             FROM payment_transaction WHERE document_kind='order'
             AND (invoice_payment!=NONE OR advance_due=false)
             {READ_AND} GROUP BY document_id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    let mut ids = Vec::new();
    let mut exceptions = Vec::new();
    for entry in history {
        if entry.waiting > 0 || entry.currencies.len() > 1 {
            exceptions.push(entry.document_id.clone());
        }
        ids.push(entry.document_id);
    }
    let mut summaries = std::collections::BTreeMap::new();
    for head in sales::advances_for_review(ctx.handle(), ids, exceptions).await? {
        let places = sales::places_of(ctx.handle(), &head.currency).await?;
        let balance =
            super::orders::balance(ctx, &head.id, &head.company, &head.currency, places, "")
                .await?;
        let mut balances =
            super::orders::other_balances(ctx, &head.id, &head.company, &head.currency).await?;
        if balances.is_empty() && (balance.total == 0 || (head.confirmed && !balance.waiting())) {
            continue;
        }
        let summary = match sales::order_prepay(ctx.handle(), &head.id).await {
            Ok(order) => format!("{} · {}", head.code, balance.summary(ctx, &order)),
            Err(err) => {
                tracing::warn!(order=%head.id,code=%err.code,"advance details unavailable");
                head.code
            }
        };
        summaries.insert(head.id.clone(), summary);
        if balance.total > 0 && (!head.confirmed || balance.waiting()) {
            balances.push((head.currency.clone(), places, balance));
        }
        for (currency, _, balance) in balances {
            let mut ordinary = balance.total;
            for part in balance.parts.iter().filter(|part| part.waiting) {
                ordinary -= part.amount;
                rows.push(LookRow {
                    order: part.key.clone(),
                    review_id: Some(part.key.clone()),
                    sales_order: Some(head.id.clone()),
                    currency: currency.clone(),
                    amount_kurus: part.amount,
                    test: part.test,
                    created_at: part.created_at,
                    unrecorded: Some("payment.advance_waiting".into()),
                    ..LookRow::default()
                });
            }
            if ordinary == 0 || (head.confirmed && currency == head.currency) {
                continue;
            }
            let mut held = Vec::new();
            for receipt in &balance.collected {
                let original = balance
                    .parts
                    .iter()
                    .find(|part| part.receipt.as_ref() == Some(&receipt.receipt));
                held.push((
                    original.map_or(&receipt.receipt, |p| &p.key),
                    receipt.amount,
                    original.is_some_and(|p| p.test),
                    receipt.created_at,
                ));
            }
            for part in &balance.parts {
                if !part.waiting
                    && part.receipt.is_none()
                    && !rows
                        .iter()
                        .any(|r| r.payment_id.as_ref() == Some(&part.key))
                {
                    held.push((&part.key, part.amount, part.test, part.created_at));
                }
            }
            held.sort_by_key(|entry| std::cmp::Reverse(entry.3));
            for (key, amount, test, created_at) in held {
                rows.push(LookRow {
                    order: key.clone(),
                    sales_order: Some(head.id.clone()),
                    currency: currency.clone(),
                    amount_kurus: if head.cancelled { amount } else { ordinary },
                    test,
                    created_at,
                    unrecorded: if head.cancelled {
                        Some("payment.order_cancelled".into())
                    } else if currency != head.currency {
                        Some("payment.advance_foreign".into())
                    } else {
                        None
                    },
                    ..LookRow::default()
                });
                if !head.cancelled {
                    break;
                }
            }
        }
    }
    Ok(summaries)
}

async fn listed(ctx: &Ctx, typed: &str, closable: bool, most: usize) -> Result<Vec<LookAt>> {
    let credits = credits_not_given(ctx.handle()).await?;
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS order, record::id(payment) AS payment_id, payment.amount_kurus - (payment.refunded_kurus ?? 0) AS amount_kurus,
                    payment.currency AS currency, test, unplaced, refused_notice, trouble,
                    {RETURNED} AS returned,
                    state != 'open' OR returned_at != NONE AS over, created_at, id
             FROM payment_try
             WHERE payment.amount_kurus != NONE AND dealt_at = NONE AND {THROUGH_PAYMENT}
                   AND string::contains(string::uppercase(record::id(id)), $typed)
                   AND (!$closable OR state != 'open' OR returned_at != NONE)
                   AND (({RETURNED}) != NONE OR unplaced != NONE OR refused_notice != NONE
                        OR (state = 'open' AND closes_at < $now))
             ORDER BY created_at DESC, `order` DESC LIMIT $most;
             SELECT ({REVIEW_ID}) AS order, record::id(id) AS payment_id, amount_kurus - refunded_kurus AS amount_kurus, currency,
                    test ?? false AS test, unrecorded ?? $not_yet AS unrecorded,
                    unrecorded != NONE AS over, created_at
             FROM payment_transaction
             WHERE {REVIEWABLE} AND dealt_at = NONE {READ_AND}
                   AND string::contains(string::uppercase({REVIEW_ID}), $typed)
                   AND (!$closable OR unrecorded != NONE)
                   AND (unrecorded != NONE
                        OR ((state = 'done' AND (document_kind IN ['invoice','quote'] OR advance_due = true)
                            OR state = 'partly_refunded' AND (document_kind = 'quote' OR advance_due = true))
                            AND (invoice_payment ?? '') = ''))
             ORDER BY created_at DESC, `order` DESC LIMIT $most;
             SELECT ({REVIEW_ID}) AS order, amount_kurus, currency,
                    test ?? false AS test, $not_given AS unrecorded, false AS over, created_at
             FROM payment_transaction
             WHERE provider IN ['paytr', 'iyzico'] AND state = 'done' AND document_kind = 'credit'{READ_AND}
                   AND string::contains(string::uppercase({REVIEW_ID}), $typed)
                   AND !$closable
                   AND document_id IN $credits
             ORDER BY created_at DESC, `order` DESC LIMIT $most;
             SELECT record::id(id) AS order, amount_kurus, currency, false AS test,
                    'payment.charge_unknown' AS unrecorded, true AS over, created_at
             FROM card_charge WHERE state='review' {READ_AND}
                   AND string::contains(string::uppercase(record::id(id)), $typed)
             ORDER BY created_at DESC, `order` DESC LIMIT $most"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("now", ctx.now()))
        .bind(("typed", typed.to_uppercase()))
        .bind(("closable", closable))
        .bind(("most", i64::try_from(most).unwrap_or(i64::MAX)))
        .bind(("not_yet", NOT_YET))
        .bind(("not_given", CREDITS_NOT_GIVEN))
        .bind(("credits", credits))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<LookRow> = Vec::new();
    for of in 0..4 {
        let some: Vec<LookRow> = response.take(of).map_err(AppError::from)?;
        rows.extend(some);
    }
    let summaries = if closable {
        Default::default()
    } else {
        list_advances(ctx, &mut rows).await?
    };
    // The queries' own order, so that a page goes on where the last one ended.
    rows.sort_by(|a, b| (b.created_at, &b.order).cmp(&(a.created_at, &a.order)));
    rows.truncate(most);
    let mut listed = Vec::with_capacity(rows.len());
    for mut row in rows {
        let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
        let mut advance = row
            .sales_order
            .as_ref()
            .and_then(|id| summaries.get(id).cloned());
        let mut apply_id = None;
        let partial = row.sales_order.is_some() && row.unrecorded.is_none();
        if let Some(id) = &row.payment_id
            && (row.unplaced.as_deref() == Some("payment.paytr_closed")
                || matches!(
                    row.unrecorded.as_deref(),
                    Some("payment.transfer_retired" | "payment.iyzico_late")
                ))
            && let Some(late) = super::late::find(
                ctx,
                id,
                row.unplaced.as_ref().map(|_| row.order.clone()),
            )
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(payment=%id,code=%err.code,"late payment details unavailable");
                None
            })
        {
            row.sales_order = Some(late.head.id.clone());
            advance = Some(format!(
                "{} · {}",
                late.head.code,
                super::orders::progress(ctx, &late.head, late.paid)
            ));
            if let Some(reason) = late.refusal {
                row.unrecorded = Some(reason.into());
            } else {
                apply_id = Some(if row.unplaced.is_some() {
                    row.order.clone()
                } else {
                    id.clone()
                });
            }
        }
        listed.push(LookAt {
            apply_id,
            review_id: row.review_id.clone(),
            sales_order: row.sales_order.clone(),
            advance,
            order: row.order.clone(),
            amount: decimal_of(row.amount_kurus, i64::from(places))?,
            currency: row.currency.clone(),
            test: row.test,
            opened_at: row.created_at,
            may_be_dealt_with: row.over,
            why: if partial {
                "payment.advance_partial".into()
            } else {
                row.why()
            },
        });
    }
    Ok(listed)
}

/// A listed payment a person has seen to, with who and when.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dealt {
    pub order: String,
    pub amount: Decimal,
    pub currency: String,
    /// The code of why it was listed.
    pub why: String,
    pub dealt_by: Option<String>,
    pub dealt_at: Option<DateTime<Utc>>,
}

/// What was dealt with last, newest first, of the reader's companies.
pub async fn dealt(ctx: &Ctx) -> Result<Vec<Dealt>> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS order, dealt_kurus ?? ((payment.amount_kurus ?? 0) - (payment.refunded_kurus ?? 0)) AS amount_kurus,
                    payment.currency ?? 'TRY' AS currency, test, unplaced, refused_notice,
                    {RETURNED} AS returned, true AS over, created_at, dealt_by.name ?? fn::named(dealt_by) AS dealt_by, dealt_at
             FROM payment_try
             WHERE dealt_at != NONE AND {THROUGH_PAYMENT}
                   AND (({RETURNED}) != NONE OR unplaced != NONE OR refused_notice != NONE)
             ORDER BY dealt_at DESC LIMIT {MOST_LISTED};
             SELECT ({REVIEW_ID}) AS order, dealt_kurus ?? (amount_kurus - refunded_kurus) AS amount_kurus, currency,
                    test ?? false AS test, unrecorded,
                    IF advance_due=false AND invoice_payment=NONE THEN 'payment.advance_same' ELSE NONE END AS trouble,
                    true AS over, created_at,
                    dealt_by.name ?? fn::named(dealt_by) AS dealt_by, dealt_at
             FROM payment_transaction WHERE dealt_at != NONE {READ_AND}
             ORDER BY dealt_at DESC LIMIT {MOST_LISTED};
             SELECT record::id(id) AS order, amount_kurus, currency, false AS test,
                    'payment.charge_unknown' AS unrecorded, true AS over, created_at,
                    dealt_by.name ?? fn::named(dealt_by) AS dealt_by, dealt_at
             FROM card_charge WHERE state = 'reviewed' {READ_AND}
             ORDER BY dealt_at DESC LIMIT {MOST_LISTED}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<LookRow> = response.take(0).map_err(AppError::from)?;
    let unrecorded: Vec<LookRow> = response.take(1).map_err(AppError::from)?;
    rows.extend(unrecorded);
    rows.extend(response.take::<Vec<LookRow>>(2).map_err(AppError::from)?);
    rows.sort_by_key(|row| std::cmp::Reverse(row.dealt_at));
    rows.truncate(MOST_LISTED);
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
        listed.push(Dealt {
            order: row.order.clone(),
            amount: decimal_of(row.amount_kurus, i64::from(places))?,
            currency: row.currency.clone(),
            dealt_by: row.dealt_by.clone(),
            dealt_at: row.dealt_at,
            why: row.why(),
        });
    }
    Ok(listed)
}

/// The company of what an order was to pay for, by the order's number: whose
/// managers a gated [`dealt_with`] asks. A number nothing goes by, and one of
/// a company the asker is not in, is refused in the same words. None in a workspace with one company.
pub(crate) async fn order_company(ctx: &Ctx, order: &str) -> Result<Option<String>> {
    if !xlarge_platform::registry::tells_companies_apart(ctx.handle()).await? {
        return Ok(None);
    }
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(payment) FROM type::record('payment_try', $order)
             WHERE {THROUGH_PAYMENT};
             SELECT VALUE record::id(id) FROM payment_transaction
             WHERE {REVIEWABLE} AND ({REVIEW_ID}) = $order {READ_AND};
             SELECT VALUE record::id(company ?? type::record('company','the'))
             FROM type::record('card_charge',$order) WHERE state = 'review' {READ_AND};"
        ))
        .bind(("order", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut payments: Vec<String> = response.take(0).map_err(AppError::from)?;
    payments.extend(response.take::<Vec<String>>(1).map_err(AppError::from)?);
    if payments.is_empty()
        && let Some(company) = response.take::<Option<String>>(2)?
    {
        return Ok(Some(company));
    }
    let payment = payments
        .first()
        .ok_or_else(|| AppError::new("payment.nothing_to_deal_with").on_field("order"))?;
    super::transaction_company(ctx, payment).await.map(Some)
}

/// A person says the money of this order was seen to: given back in PayTR's
/// panel, or agreed otherwise. It leaves the list, and neither the job nor a
/// notice said again puts it on the invoice. An order PayTR may still say the
/// end of, and one the machine is to finish, is not a person's to close, unless
/// PayTR said its money was given back: that one ends here, and its payer may
/// pay again.
pub async fn dealt_with(ctx: &Ctx, order: &str) -> Result<()> {
    if ctx.principal().is_system() {
        return Err(AppError::new("payment.needs_a_person"));
    }
    let (open, companies) = bound(ctx.handle());
    let write = ctx
        .handle()
        .guarded(format!(
            "LET $orders = (UPDATE type::record('payment_try', $order) SET
                 dealt_kurus = payment.amount_kurus - (payment.refunded_kurus ?? 0),
                 dealt_at = <datetime>$now, dealt_by = type::record('app_user', $by)
             WHERE dealt_at = NONE AND payment.amount_kurus != NONE AND {THROUGH_PAYMENT}
                   AND (returned_at != NONE
                        OR (state != 'open' AND (unplaced != NONE OR refused_notice != NONE)))
             RETURN VALUE id);
             UPDATE type::record('payment_try', $order) SET
                 state = 'lapsed', holds = NONE, page = NONE
             WHERE state = 'open' AND id IN $orders;
             LET $payments = (UPDATE payment_transaction SET
                 dealt_kurus = amount_kurus - refunded_kurus,
                 dealt_at = <datetime>$now, dealt_by = type::record('app_user', $by),
                 version = version + 1
             WHERE {REVIEWABLE} AND dealt_at = NONE AND unrecorded != NONE
                   AND (invoice_payment ?? '') = ''
                   AND ({REVIEW_ID}) = $order {READ_AND} RETURN VALUE id);
             LET $charges = (UPDATE type::record('card_charge', $order) SET state = 'reviewed',
                 dealt_at = <datetime>$now, dealt_by = type::record('app_user', $by)
                 WHERE state = 'review' AND array::len($orders) + array::len($payments) = 0
                   {READ_AND} RETURN VALUE id);
             IF array::len($orders) + array::len($payments) + array::len($charges) = 0 {{
                 THROW '{{\"code\":\"payment.nothing_to_deal_with\",\"field\":\"order\"}}'
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("order", order.trim().to_string())
        .bind("now", ctx.now().to_rfc3339())
        .bind("by", ctx.principal().user.clone());
    super::discard_advances(ctx, write).run().await.map(|_| ())
}

/// What a quote's or an invoice's own screen is told of its PayTR payment:
/// where it stands, whether it is a test's, and what a person has to do.
pub(super) async fn of_document(ctx: &Ctx, link: &str) -> Result<(PayPage, Option<String>)> {
    let page = pay_page(ctx, link).await?;
    let row = linked(ctx.handle(), link).await?;
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE IF returned_at != NONE {{ $given_back }} ELSE {{ unplaced }}
             FROM payment_try
             WHERE payment = type::record('payment_transaction', $payment)
                   AND (unplaced != NONE OR returned_at != NONE) AND dealt_at = NONE
                   AND {THROUGH_PAYMENT} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("given_back", GIVEN_BACK))
        .bind(("payment", row.id))
        .await
        .map_err(AppError::from)?;
    let unplaced: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok((page, unplaced.into_iter().next()))
}

/// Keep paid orders separate from the missing-notice queue. A status
/// answer covers all returns on one order, not just its most recent one.
async fn check_returns(ctx: &Ctx, counts: &mut AskedAbout) -> Result<()> {
    let (open, companies) = bound(ctx.handle());
    // A successful status read already included the order's returns.
    let due = ctx.now() - Duration::hours(1);
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS}, returns_checked, id FROM payment_try
         WHERE state = 'paid' AND returned_at = NONE AND unplaced = NONE
           AND payment.provider = 'paytr' AND payment.provider_ref = record::id(id)
           AND payment.state IN ['done','partly_refunded'] AND {THROUGH_PAYMENT}
           AND (returns_checked = NONE OR returns_checked <= $due)
         ORDER BY returns_checked, id LIMIT {MOST_AT_ONCE}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .bind(("due", due))
        .await?;
    let rows: Vec<Try> = response.take(0)?;
    if rows.is_empty() {
        return Ok(());
    }
    let Ok(provider) = providers::paytr(ctx.handle(), xlarge_platform::egress::current()).await
    else {
        return Ok(());
    };
    for row in rows {
        ctx.handle()
            .guarded(format!(
                "UPDATE type::record('payment_try', $order)
                 SET returns_checked = <datetime>$now WHERE {THROUGH_PAYMENT}"
            ))
            .bind("xl_open", open)
            .bind("xl_companies", companies.clone())
            .bind("order", row.order.clone())
            .bind("now", ctx.now().to_rfc3339())
            .run()
            .await?;
        match check_return(ctx, &provider, &row).await {
            Ok(true) => counts.finished += 1,
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(payment=%row.payment,code=%err.code,"could not reconcile a provider return")
            }
        }
    }
    Ok(())
}

async fn check_return(ctx: &Ctx, provider: &PayTr, row: &Try) -> Result<bool> {
    let Some((answer, total)) = provider.returns(&row.order).await? else {
        return Ok(false);
    };
    same_money(&answer, row.test)?;
    let attempt = load(ctx.handle(), &row.payment).await?;
    same_sum(ctx, &attempt, &answer).await?;
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &attempt.currency).await?;
    if total == 0 {
        if row.returns_known != Some(true) {
            let (open, companies) = bound(ctx.handle());
            ctx.handle().guarded(format!("UPDATE type::record('payment_try',$order) SET returns_known=true WHERE {THROUGH_PAYMENT}"))
                .bind("order",row.order.clone()).bind("xl_open",open).bind("xl_companies",companies).run().await?;
        }
        return Ok(false);
    }
    let total = crate::units::read("paytr", total, &attempt.currency, places)?;
    if total <= attempt.refunded_kurus {
        return Ok(false);
    }
    super::refund_with(
        ctx,
        &row.payment,
        total - attempt.refunded_kurus,
        super::returns::Decision {
            version: Some(attempt.version),
            provider: true,
            legacy: row.returns_known != Some(true),
            ..Default::default()
        },
    )
    .await?;
    Ok(true)
}
