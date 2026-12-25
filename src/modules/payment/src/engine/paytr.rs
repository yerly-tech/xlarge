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
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::providers::{self, Hosted, Order, PayTr, PayTrTold};

use super::rows::enabled;
use super::{Attempt, decimal_of, finish, load, overlap};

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
}

const TRY_FIELDS: &str = "record::id(id) AS order, record::id(payment) AS payment, state, \
     test, page, created_at, closes_at, asks";

async fn try_of(handle: &Handle, order: &str) -> Result<Option<Try>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS} FROM ONLY type::record('payment_try', $order)"
        ))
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The payment's newest order. An order number sorts by when it was made.
async fn newest_try(handle: &Handle, payment: &str) -> Result<Option<Try>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS}, id FROM payment_try
             WHERE payment = type::record('payment_transaction', $payment)
             ORDER BY id DESC LIMIT 1"
        ))
        .bind(("payment", payment.to_string()))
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
    test: Option<bool>,
}

/// The PayTR payment a link names. Another provider's link is not found: its
/// payment has no page here.
async fn linked(handle: &Handle, link: &str) -> Result<Linked> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, currency, document_kind,
                    document_id, test
             FROM payment_transaction WHERE link = $link AND provider = 'paytr' LIMIT 1",
        )
        .bind(("link", link.trim().to_string()))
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
/// owes less, and its payer is not sent to pay it again.
async fn document(ctx: &Ctx, row: &Linked) -> Result<(String, bool)> {
    let owed = |open: Decimal, places: i64| -> Result<bool> {
        Ok(decimal_of(row.amount_kurus, places)? <= open)
    };
    match row.document_kind.as_str() {
        "invoice" => {
            let invoice =
                xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), &row.document_id)
                    .await?;
            let owes = invoice.issued && !invoice.cancelled && owed(invoice.open, invoice.places)?;
            Ok((invoice.number.unwrap_or_default(), owes))
        }
        "quote" => {
            let quote =
                xlarge_module_sales::published::quote_to_pay(ctx.handle(), &row.document_id)
                    .await?;
            let owes = owed(quote.gross, quote.places)?;
            Ok((quote.label, owes))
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
        self.page.is_none() && now > self.created_at + Duration::seconds(STARTING_SECONDS)
    }

    fn page_is_open(&self, now: DateTime<Utc>) -> bool {
        self.state == "open" && self.closes_at.is_some_and(|closes| now < closes)
    }
}

/// The payment a link names, for its public page.
pub async fn pay_page(ctx: &Ctx, link: &str) -> Result<PayPage> {
    let row = linked(ctx.handle(), link).await?;
    let last = newest_try(ctx.handle(), &row.id).await?;
    let (label, owes) = document(ctx, &row).await?;
    let open = owes && enabled(ctx.handle(), "paytr").await?;
    let now = ctx.now();
    let standing = standing_of(&row, last.as_ref(), open, now);
    let test = match (row.test, standing, &last) {
        (Some(test), _, _) => test,
        (None, Standing::Waiting, Some(last)) => last.test,
        _ => !crate::settings::is_live(ctx.handle(), "paytr").await?,
    };
    let page = match last {
        Some(last) if standing == Standing::Waiting && last.page_is_open(now) => {
            last.page.as_deref().map(opened_page).transpose()?.flatten()
        }
        _ => None,
    };
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
    Ok(PayPage {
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
    let row = linked(ctx.handle(), link).await?;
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
    match claim(ctx, &row, &order.reference, !paytr.is_live()).await {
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
        return Ok(true);
    }
    if last.was_dropped(now) {
        lapse(ctx, &last.order).await?;
        return Ok(true);
    }
    // A page that has closed is still waited for: PayTR may yet say it was
    // paid, and a second order would let it be paid twice.
    Ok(false)
}

/// Hold the payment for this order, before PayTR hears of it.
async fn claim(ctx: &Ctx, row: &Linked, order: &str, test: bool) -> Result<()> {
    overlap().await;
    let now = ctx.now();
    ctx.handle()
        .guarded(
            "IF type::record('payment_transaction', $id).state != 'pending' {
                 THROW '{\"code\":\"payment.cannot_move\",\"field\":\"state\"}'
             };
             CREATE type::record('payment_try', $order) SET
                 payment = type::record('payment_transaction', $id),
                 holds = $id, test = $test, created_at = <datetime>$now,
                 closes_at = <datetime>$closes, next_ask_at = <datetime>$ask",
        )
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
/// a test mark that is not the order's own are refused and write nothing. A
/// refusal is kept on its order and leaves the payment pending, as another try
/// may still pay it. PayTR repeats a notice until it is answered: one stored
/// before moves nothing.
pub async fn paytr_told(ctx: &Ctx, body: &[u8]) -> Result<Told> {
    let paytr = providers::paytr(ctx.handle(), xlarge_platform::egress::current()).await?;
    let told = paytr.told(body)?;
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
    same_money(
        &told,
        kept.as_ref().map_or(!paytr.is_live(), |kept| kept.test),
    )?;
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
    take(ctx, &attempt, order, &told, true).await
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

/// PayTR says this order was paid: believed only for the payment's own amount
/// and currency. `noticed` when its notice says so, which the chain then says.
async fn take(
    ctx: &Ctx,
    attempt: &Attempt,
    order: String,
    told: &PayTrTold,
    noticed: bool,
) -> Result<Told> {
    let places = xlarge_module_sales::published::places_of(ctx.handle(), &attempt.currency).await?;
    if told.event.currency != attempt.currency
        || told.event.minor_at(places)? != attempt.amount_kurus
    {
        return Err(AppError::new("payment.not_settled").on_field("amountKurus"));
    }
    settle(ctx, attempt, order, told.test, noticed).await
}

/// PayTR took no money for this order. Kept on the order, whose payment stays
/// as it is.
async fn refused(ctx: &Ctx, attempt: Attempt, order: String, told: &PayTrTold) -> Result<Told> {
    overlap().await;
    let mut written = ctx
        .handle()
        .guarded(
            "LET $kept = type::record('payment_try', $order).state;
             IF $kept IN ['paid', 'refused'] { RETURN 'before' };
             UPSERT type::record('payment_try', $order) SET
                 payment = type::record('payment_transaction', $id),
                 state = 'refused', holds = NONE, page = NONE, next_ask_at = NONE,
                 trouble = NONE, unnoted = 'refused',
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

/// PayTR took the money for this order. The order is paid and the payment
/// goes done in one transaction, once. A payment another order paid first, or
/// one that is closed, does not move: the money is kept on this order, by
/// name, for a person to give back.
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
    let mut written = ctx
        .handle()
        .guarded(
            "LET $kept = type::record('payment_try', $order).state;
             IF $kept = 'paid' { RETURN 'before' };
             UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', done_on = $day, provider_ref = $order, test = $test,
                 version = version + 1
             WHERE state = 'pending';
             LET $now = type::record('payment_transaction', $id).*;
             LET $unplaced = IF $now.provider_ref = $order { NONE }
                 ELSE IF $now.state = 'failed' { 'payment.paytr_closed' }
                 ELSE { 'payment.paytr_paid_twice' };
             LET $said = IF $unplaced = NONE { 'paid' } ELSE { 'unplaced' };
             UPSERT type::record('payment_try', $order) SET
                 payment = type::record('payment_transaction', $id),
                 state = 'paid', holds = NONE, page = NONE, next_ask_at = NONE,
                 trouble = NONE, reason = NONE,
                 unnoted = IF $noticed { $said } ELSE { unnoted },
                 test = $test, unplaced = $unplaced;
             RETURN $said",
        )
        .bind("order", order.clone())
        .bind("id", attempt.id.clone())
        .bind("test", test)
        .bind("noticed", noticed)
        .bind("day", ctx.today().to_string())
        .run_block()
        .await?;
    let said = match written.answer::<Option<String>>()?.as_deref() {
        Some("paid") => Said::Paid,
        Some("unplaced") => Said::Unplaced,
        _ => Said::Before,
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

/// What a notice did to this order that the chain does not say yet. Written
/// with what it did, so a line lost after that is still owed.
pub async fn unnoted(ctx: &Ctx, order: &str) -> Result<Option<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE unnoted FROM ONLY type::record('payment_try', $order)")
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The chain says it now. What another notice did meanwhile stays owed.
pub async fn noted(ctx: &Ctx, order: &str, said: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE type::record('payment_try', $order) SET unnoted = NONE
             WHERE unnoted = $said",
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
    /// Still not known.
    pub waiting: usize,
}

/// Ask PayTR's status page about the orders whose notice has not come. The job
/// asks about those whose turn it is; a person who asks is answered about
/// every open one. An order PayTR does not answer for clearly stays open, with
/// what went wrong, and once the last ask is spent it waits for a person.
pub async fn paytr_ask(ctx: &Ctx) -> Result<AskedAbout> {
    let now = ctx.now();
    let due = open_tries(ctx.handle(), ctx.principal().is_system().then_some(now)).await?;
    let mut came_to = AskedAbout::default();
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
                    take(ctx, &attempt, one.order.clone(), &told, false)
                        .await
                        .map(Some)
                }
                Err(err) => Err(err),
            },
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        };
        match taken {
            Ok(Some(_)) => came_to.paid += 1,
            Ok(None) if one.is_over(now) => {
                lapse(ctx, &one.order).await?;
                came_to.lapsed += 1;
            }
            Ok(None) => {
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

impl Try {
    /// PayTR's page is closed, and long enough for its books to say so.
    fn is_over(&self, now: DateTime<Utc>) -> bool {
        self.closes_at
            .is_none_or(|closes| now > closes + Duration::minutes(GRACE_MINUTES))
    }
}

/// The open orders, oldest first: every one, or those due at `due`.
async fn open_tries(handle: &Handle, due: Option<DateTime<Utc>>) -> Result<Vec<Try>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TRY_FIELDS}, id FROM payment_try
             WHERE state = 'open' AND ($due = NONE OR next_ask_at <= $due)
                   AND ($due = NONE OR next_ask_at != NONE)
             ORDER BY id LIMIT {MOST_AT_ONCE}"
        ))
        .bind(("due", due))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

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
             WHERE state = 'open'",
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
    /// PayTR's order number, which is how its panel finds it.
    pub order: String,
    pub amount: Decimal,
    pub currency: String,
    pub test: bool,
    /// The code of why.
    pub why: String,
    pub opened_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LookRow {
    order: String,
    amount_kurus: i64,
    currency: String,
    test: bool,
    unplaced: Option<String>,
    trouble: Option<String>,
    unrecorded: Option<String>,
    created_at: DateTime<Utc>,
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
                _ => "payment.note.unrecorded",
            }
            .to_string()
        });
        unrecorded
            .or(self.unplaced)
            .or(self.trouble)
            .unwrap_or_else(|| "payment.paytr_not_said".to_string())
    }
}

/// The payments PayTR has not settled by itself: money it collected that is on
/// no payment, or whose invoice did not take the payment, and orders whose
/// page is closed with nothing said.
pub async fn look_at(ctx: &Ctx) -> Result<Vec<LookAt>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS order, payment.amount_kurus AS amount_kurus,
                    payment.currency AS currency, test, unplaced, trouble, created_at, id
             FROM payment_try
             WHERE payment.amount_kurus != NONE
                   AND (unplaced != NONE OR (state = 'open' AND closes_at < $now))
             ORDER BY id DESC LIMIT 50;
             SELECT provider_ref ?? record::id(id) AS order, amount_kurus, currency,
                    test ?? false AS test, unrecorded, created_at
             FROM payment_transaction
             WHERE provider = 'paytr' AND unrecorded != NONE
             ORDER BY created_at DESC LIMIT 50",
        )
        .bind(("now", ctx.now()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<LookRow> = response.take(0).map_err(AppError::from)?;
    let unrecorded: Vec<LookRow> = response.take(1).map_err(AppError::from)?;
    rows.extend(unrecorded);
    rows.sort_by_key(|row| std::cmp::Reverse(row.created_at));
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        let places = xlarge_module_sales::published::places_of(ctx.handle(), &row.currency).await?;
        listed.push(LookAt {
            order: row.order.clone(),
            amount: decimal_of(row.amount_kurus, i64::from(places))?,
            currency: row.currency.clone(),
            test: row.test,
            opened_at: row.created_at,
            why: row.why(),
        });
    }
    Ok(listed)
}

/// What a quote's or an invoice's own screen is told of its PayTR payment:
/// where it stands, whether it is a test's, and what a person has to do.
pub(super) async fn of_document(ctx: &Ctx, link: &str) -> Result<(PayPage, Option<String>)> {
    let page = pay_page(ctx, link).await?;
    let row = linked(ctx.handle(), link).await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE unplaced FROM payment_try
             WHERE payment = type::record('payment_transaction', $payment)
                   AND unplaced != NONE LIMIT 1",
        )
        .bind(("payment", row.id))
        .await
        .map_err(AppError::from)?;
    let unplaced: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok((page, unplaced.into_iter().next()))
}
