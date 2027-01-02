//! iyzico's road: the pages opened for a payment, and what iyzico says of each.
//!
//! An answer reaches us three ways: the visitor comes back from the page,
//! iyzico posts its notice, or a pass asks about a page nobody came back from.
//! None of them is believed. Each makes us ask iyzico for that page, and
//! [`heard`] alone settles what iyzico answers, once, however often it comes.
//!
//! Every page keeps its own line on the payment (`pages`). A second page for the
//! same payment is added beside the first, because either may be paid.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_AND, READ_IN, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::iyzico::{Keys, Retrieved, Standing};

use crate::model::NoticeIn;
use crate::port::Delivered;

use super::checkout::merchant;
use super::{Attempt, finish, load};

/// How long after its time a page nobody paid on is still asked about: whoever
/// is on the bank's own screen has some minutes more.
const GRACE_SECONDS: i64 = 600;
/// How long a page takes a card when iyzico did not say.
const PAGE_SECONDS: i64 = 1_800;
/// Minutes until iyzico is asked again, by how often it was. The first falls
/// after its own notice should have come; the last about three days on, for a
/// payment iyzico is still looking at. iyzico names no time for its review and
/// leaves the asking to the merchant
/// (https://docs.iyzico.com/en/advanced/fraud-notifications, read 2026-12-30).
const ASK_AFTER: [i64; 11] = [5, 5, 10, 15, 30, 60, 120, 240, 720, 1440, 1440];
/// The most pages one pass asks about.
const MOST_AT_ONCE: usize = 20;
/// The most payments one pass reads to find them.
const MOST_READ: usize = 200;
/// How often a write is worked out again when another answer moved the row.
const TRIES: usize = 5;
const MOST_TOKEN: usize = 200;

/// Money for a cart page that was closed.
const LATE: &str = "payment.iyzico_late";
/// A second page of a payment was paid too.
const TWICE: &str = "payment.iyzico_twice";
/// Another sum or currency was paid than was asked for.
const AMOUNT: &str = "payment.iyzico_amount";
/// What was paid for cannot be given any more.
const NO_PLACE: &str = "payment.iyzico_no_place";
/// The shop's order could not be written yet. It is tried again.
const NO_ORDER: &str = "payment.iyzico_no_order";
/// Paid, and the place is not given yet: a person sees it until it is.
const NO_SEAT_YET: &str = "payment.ticket_unconfirmed";
const NO_BOOTH_YET: &str = "payment.booth_unconfirmed";
/// iyzico was still looking at it when the last question was spent.
const IN_REVIEW: &str = "payment.iyzico_in_review";
/// iyzico could not be asked, or did not say how it ended.
const NOT_SAID: &str = "payment.iyzico_not_said";

/// One page, as the payment keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
struct Page {
    token: String,
    until: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<i64>,
    asks: i64,
    said: String,
    unnoted: bool,
}

impl Page {
    fn new(token: &str, now: i64, seconds: i64) -> Self {
        Self {
            token: token.to_string(),
            until: now + seconds,
            next: Some(now + ASK_AFTER[0] * 60),
            asks: 0,
            said: "open".to_string(),
            unnoted: false,
        }
    }

    /// iyzico said how it ended, and it was acted on.
    fn is_settled(&self) -> bool {
        matches!(self.said.as_str(), "paid" | "unplaced")
    }

    /// The questions are spent and iyzico never said how it ended.
    fn unsaid(&self) -> Option<&'static str> {
        match self.said.as_str() {
            "review" if self.next.is_none() => Some(IN_REVIEW),
            "open" | "unanswered" if self.next.is_none() => Some(NOT_SAID),
            _ => None,
        }
    }

    /// This turn is used. The next is set when one is left.
    fn turn(&mut self, now: i64) {
        self.asks += 1;
        self.next = usize::try_from(self.asks)
            .ok()
            .and_then(|asks| ASK_AFTER.get(asks))
            .map(|minutes| now + minutes * 60);
    }

    /// The same for what is paid and could not be given yet: never the last.
    fn turn_again(&mut self, now: i64) {
        self.turn(now);
        self.next = self
            .next
            .or(Some(now + ASK_AFTER[ASK_AFTER.len() - 1] * 60));
    }
}

/// A new page as the payment's write adds it.
pub(super) fn opened_page(ctx: &Ctx, token: &str, seconds: i64) -> impl Serialize {
    Page::new(token, ctx.now().timestamp(), seconds)
}

/// One payment, with what an answer about it is weighed against.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    id: String,
    state: String,
    amount_kurus: i64,
    currency: String,
    document_kind: String,
    document_id: String,
    provider_ref: Option<String>,
    provider_payment_id: Option<String>,
    unrecorded: Option<String>,
    dealt: bool,
    opened: i64,
    pages: Option<Vec<Page>>,
    version: i64,
}

impl Kept {
    /// Every page. A row an older build wrote names its last one alone.
    fn pages(&self) -> Vec<Page> {
        if let Some(pages) = &self.pages {
            return pages.clone();
        }
        let Some(token) = self.provider_ref.as_deref() else {
            return Vec::new();
        };
        let mut page = Page::new(token, self.opened, PAGE_SECONDS);
        if !matches!(self.state.as_str(), "pending" | "failed") {
            page.said = "paid".to_string();
            page.next = None;
        }
        vec![page]
    }

    fn page(&self, token: &str) -> Option<Page> {
        self.pages().into_iter().find(|page| page.token == token)
    }

    /// The pages with this one changed, or added when it was not known.
    fn with(&self, now: i64, token: &str, change: impl FnOnce(&mut Page)) -> Vec<Page> {
        let mut pages = self.pages();
        let at = pages
            .iter()
            .position(|page| page.token == token)
            .unwrap_or_else(|| {
                pages.push(Page::new(token, now, PAGE_SECONDS));
                pages.len() - 1
            });
        change(&mut pages[at]);
        pages
    }
}

/// What a write says of a page's own line on the seller's list. The payment's
/// mark tells what became of its money. A page iyzico never answered for is no
/// money yet, so it is listed beside the payment, each page for itself, and a
/// person closes one without closing another.
#[derive(Default)]
struct Beside {
    /// The questions about this page are spent: it needs a line.
    unsaid: Vec<Unsaid>,
    /// iyzico has answered for this one: its line leaves the list.
    said: Vec<String>,
}

#[derive(Serialize)]
struct Unsaid {
    id: String,
    document: String,
    link: String,
    why: &'static str,
}

impl Kept {
    /// The line of one page. Pages are only ever added, so its place is its name.
    fn line_of(&self, token: &str) -> Option<String> {
        let at = self.pages().iter().position(|page| page.token == token)?;
        Some(format!("{}q{at}", self.id))
    }

    /// The line a page needs once its questions are spent.
    fn unsaid(&self, page: &Page) -> Option<Unsaid> {
        let (why, id) = (page.unsaid()?, self.line_of(&page.token)?);
        Some(Unsaid {
            document: format!("closed:{}:{id}", self.document_id),
            link: ids::unguessable(),
            id,
            why,
        })
    }

    /// The statements of [`Beside`], in the transaction that moves the row.
    fn beside<'a>(&self, write: Guarded<'a>, beside: &Beside) -> Guarded<'a> {
        if beside.unsaid.is_empty() && beside.said.is_empty() {
            return write;
        }
        write
            .and(format!(
                "FOR $line IN $unsaid {{
                     IF !record::exists(type::record('payment_transaction', $line.id)) {{
                         CREATE type::record('payment_transaction', $line.id) SET
                             state = 'failed', amount_kurus = $unsaid_amount,
                             currency = $unsaid_currency, provider = 'iyzico',
                             document_kind = $unsaid_kind, document_id = $line.document,
                             company = $kept[0], link = $line.link, unrecorded = $line.why;
                     }} ELSE {{
                         UPDATE type::record('payment_transaction', $line.id) SET
                             unrecorded = $line.why, version += 1
                         WHERE provider = 'iyzico' AND state = 'failed' AND dealt_at = NONE
                             AND unrecorded != $line.why {READ_AND};
                     }};
                 }};
                 FOR $line IN $said {{
                     UPDATE type::record('payment_transaction', $line) SET
                         unrecorded = NONE, version = version + 1
                     WHERE state = 'failed' AND dealt_at = NONE {READ_AND};
                 }};"
            ))
            .bind("unsaid", &beside.unsaid)
            .bind("unsaid_amount", self.amount_kurus)
            .bind("unsaid_currency", &self.currency)
            .bind("unsaid_kind", &self.document_kind)
            .bind("said", &beside.said)
    }
}

/// Refuses the whole write when another one moved the row first.
const STILL: &str = "IF array::len($kept) = 0 {
         THROW '{\"code\":\"payment.stale\",\"field\":\"version\"}'
     };";

/// Whether the write went in: false when another one came first.
async fn went(write: Guarded<'_>) -> Result<bool> {
    match write.run().await {
        Ok(_) => Ok(true),
        Err(err) if err.code == "payment.stale" => Ok(false),
        Err(err) => Err(err),
    }
}

/// Read by the editor, within the reader's companies: a page's token is kept
/// from every session.
async fn kept(ctx: &Ctx, id: &str) -> Result<Option<Kept>> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus, currency, document_kind,
                    document_id, provider_ref, provider_payment_id, unrecorded,
                    dealt_at != NONE AS dealt, time::unix(created_at) AS opened, pages, version
             FROM type::record('payment_transaction', $id)
             WHERE provider = 'iyzico' AND {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Who brought the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// A door with no action behind it, so the chain has yet to be told.
    Door,
    /// An action, whose own line the registry writes.
    Action,
}

/// What an answer came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    /// The payment went done.
    Paid,
    /// Money came that the payment could not take. It is kept in a line of
    /// its own, for a person.
    Unplaced,
    /// It was settled before. No money moved.
    Before,
    /// iyzico is still looking at it.
    Review,
    /// Nobody has paid on this page, or iyzico has not said.
    Waiting,
}

/// A payment iyzico was asked about, as it now stands.
#[derive(Debug, Clone)]
pub struct Heard {
    pub attempt: Attempt,
    pub did: Did,
    /// The page, for [`iyzico_noted`].
    pub token: String,
    /// What became of the page's money, `paid` or `unplaced`, while the chain
    /// does not say it yet.
    pub unnoted: Option<String>,
}

/// A signed iyzico notice, as an action. One that is not of a payment here,
/// and one after which iyzico says that nobody has paid, are refused.
pub async fn webhook(ctx: &Ctx, notice: NoticeIn) -> Result<Attempt> {
    let Some(heard) = told(ctx, notice, By::Action).await? else {
        return Err(AppError::not_found("payment.cannot_move").on_field("id"));
    };
    match heard.did {
        Did::Paid | Did::Unplaced | Did::Before => Ok(heard.attempt),
        Did::Review | Did::Waiting => Err(AppError::new("payment.not_settled").on_field("status")),
    }
}

/// iyzico's notice as its server posts it. None when it is signed and names no
/// payment of this workspace: the owner's other shop may share the account.
pub async fn iyzico_told(ctx: &Ctx, notice: NoticeIn) -> Result<Option<Heard>> {
    told(ctx, notice, By::Door).await
}

/// The signature is checked with this workspace's own secret before anything
/// of the notice is looked up. What it says of the payment is not read: a card
/// turned down and the next one taken send two notices for one page, in any
/// order, so iyzico is asked how the page stands.
async fn told(ctx: &Ctx, notice: NoticeIn, by: By) -> Result<Option<Heard>> {
    let asking = Asking::open(ctx).await?;
    let id = notice.conversation_id.trim();
    let token = notice.token.trim();
    if !xlarge_platform::iyzico::webhook_ok(
        asking.keys.secret(),
        notice.signature.as_deref(),
        notice.event_type.trim(),
        notice.payment_id.trim(),
        token,
        id,
        notice.status.trim(),
    ) {
        return Err(AppError::new("payment.bad_signature"));
    }
    if id.is_empty() {
        return Ok(None);
    }
    let Some(row) = kept(ctx, id).await? else {
        return Ok(None);
    };
    let token = match token {
        "" => row
            .pages()
            .pop()
            .map(|page| page.token)
            .ok_or_else(|| AppError::new("payment.cannot_move").on_field("providerRef"))?,
        // The secret signed this page and this payment together, so a page
        // whose token was lost on the way to our row is known by it.
        named => named.to_string(),
    };
    ask_about(ctx, &asking, &row, &token, by).await.map(Some)
}

/// The visitor is back from iyzico's page, whose token their browser brings.
/// It is a name and no proof: iyzico is asked. None when the page is of no
/// payment here.
pub async fn iyzico_back(ctx: &Ctx, token: &str) -> Result<Option<Heard>> {
    let token = token.trim();
    if token.is_empty() || token.len() > MOST_TOKEN {
        return Ok(None);
    }
    let asking = Asking::open(ctx).await?;
    if let Some(id) = payment_of(ctx, token).await?
        && let Some(row) = kept(ctx, &id).await?
    {
        return ask_about(ctx, &asking, &row, token, By::Door)
            .await
            .map(Some);
    }
    // The server stopped before it wrote the page down. The basket is what we
    // named when the page was opened, so it says whose page it is.
    let answer = asking.about(token, "").await?;
    let Some(id) = answer.basket_id.clone() else {
        return Ok(None);
    };
    let Some(row) = kept(ctx, &id).await? else {
        return Ok(None);
    };
    heard(ctx, &row.id, token, &answer, By::Door)
        .await
        .map(Some)
}

async fn payment_of(ctx: &Ctx, token: &str) -> Result<Option<String>> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM payment_transaction
             WHERE provider = 'iyzico'
               AND (provider_ref = $page_token OR pages.token CONTAINS $page_token){READ_AND}
             LIMIT 1"
        ))
        .bind(("page_token", token.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// This workspace's keys, and which of iyzico's two servers they are for.
struct Asking {
    keys: Keys,
    live: bool,
}

impl Asking {
    async fn open(ctx: &Ctx) -> Result<Self> {
        Ok(Self {
            keys: merchant(ctx).await?,
            live: crate::settings::is_live(ctx.handle(), "iyzico").await?,
        })
    }

    async fn about(&self, token: &str, id: &str) -> Result<Retrieved> {
        crate::port::retrieve(&self.keys, self.live, token, id).await
    }
}

/// Ask iyzico about one page and settle its answer. A page that is settled is
/// not asked about again; what it paid for is given if it was not yet.
async fn ask_about(ctx: &Ctx, asking: &Asking, row: &Kept, token: &str, by: By) -> Result<Heard> {
    if row.page(token).is_some_and(|page| page.is_settled()) {
        return again(ctx, &row.id, token).await;
    }
    let answer = asking.about(token, &row.id).await?;
    if answer.conversation_id != row.id {
        return Err(AppError::new("payment.not_settled").on_field("status"));
    }
    heard(ctx, &row.id, token, &answer, by).await
}

/// What iyzico answered about one page of a payment, settled. This is the one
/// place that takes money in for iyzico, whichever way the answer came.
///
/// The row is read, weighed and written at the version it was read at, so of
/// two answers at once one is written and the other finds it so.
async fn heard(ctx: &Ctx, id: &str, token: &str, answer: &Retrieved, by: By) -> Result<Heard> {
    // A page opened for another payment never pays this one.
    if answer
        .basket_id
        .as_deref()
        .is_some_and(|basket| basket != id)
    {
        return Err(AppError::new("payment.not_settled").on_field("status"));
    }
    let did = match answer.standing() {
        Standing::Paid => return taken_in(ctx, id, token, answer, by).await,
        Standing::Review => Did::Review,
        Standing::Unpaid | Standing::Underway => Did::Waiting,
    };
    remember(ctx, id, token, did).await?;
    Ok(Heard {
        attempt: load(ctx.handle(), id).await?,
        did,
        token: token.to_string(),
        unnoted: None,
    })
}

/// A page we had no line for is given one, so that the pass asks about it.
/// A late review resumes questions about an expired page. Repeated notices
/// leave the next question and the number already asked alone.
async fn remember(ctx: &Ctx, id: &str, token: &str, did: Did) -> Result<()> {
    for _ in 0..TRIES {
        let row = found(ctx, id).await?;
        if let Some(page) = row.page(token)
            && (page.said != "ended" || did != Did::Review)
        {
            return Ok(());
        }
        let now = ctx.now().timestamp();
        let pages = row.with(now, token, |page| {
            if did == Did::Review {
                page.said = "review".into();
                page.next = Some(now + ASK_AFTER[0] * 60);
            }
        });
        if write(ctx, &row, &pages, row.unrecorded.as_deref()).await? {
            return Ok(());
        }
    }
    Err(AppError::busy("db.busy"))
}

async fn found(ctx: &Ctx, id: &str) -> Result<Kept> {
    kept(ctx, id)
        .await?
        .ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// The pages and why the money waits, written while the row is as it was read.
/// False when another write came first.
async fn write(ctx: &Ctx, row: &Kept, pages: &[Page], unrecorded: Option<&str>) -> Result<bool> {
    marked(ctx, row, pages, unrecorded, &Beside::default()).await
}

/// The pages and the lines beside the payment, whose own mark stays.
async fn write_beside(ctx: &Ctx, row: &Kept, pages: &[Page], beside: &Beside) -> Result<bool> {
    marked(ctx, row, pages, row.unrecorded.as_deref(), beside).await
}

async fn marked(
    ctx: &Ctx,
    row: &Kept,
    pages: &[Page],
    unrecorded: Option<&str>,
    beside: &Beside,
) -> Result<bool> {
    let (open, companies) = bound(ctx.handle());
    let write = ctx
        .handle()
        .guarded(format!(
            "LET $kept = (UPDATE type::record('payment_transaction', $id) SET
                 pages = $pages, unrecorded = $unrecorded ?? NONE, version = version + 1
             WHERE version = $version{READ_AND}
             RETURN VALUE company ?? type::record('company', 'the'));
             {STILL}"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &row.id)
        .bind("version", row.version)
        .bind("pages", pages)
        .bind("unrecorded", unrecorded);
    went(row.beside(write, beside)).await
}

async fn taken_in(ctx: &Ctx, id: &str, token: &str, answer: &Retrieved, by: By) -> Result<Heard> {
    for _ in 0..TRIES {
        let row = found(ctx, id).await?;
        let number = answer.payment_id.as_deref().unwrap_or(token);
        if row.page(token).is_some_and(|page| page.is_settled())
            || row.provider_payment_id.as_deref() == Some(number)
        {
            return again(ctx, id, token).await;
        }
        let same_money = answer.paid_kurus == row.amount_kurus
            && answer
                .currency
                .as_deref()
                .is_none_or(|currency| currency.eq_ignore_ascii_case(&row.currency));
        let closed_cart = row.state == "failed"
            && row.document_kind == "cart"
            && row.document_id.starts_with("closed:");
        let did = if !same_money {
            apart(ctx, &row, token, answer, AMOUNT, by).await?
        } else if row.state == "pending" || closed_cart {
            // A person saw to this one by hand while iyzico had not said: what
            // comes now is theirs to look at too.
            let late = closed_cart
                || row.dealt
                || (matches!(row.document_kind.as_str(), "order" | "quote")
                    && row.page(token).is_some_and(|p| p.said == "ended"));
            done(ctx, &row, token, number, late, by).await?
        } else if row.state == "failed" {
            apart(ctx, &row, token, answer, LATE, by).await?
        } else {
            apart(ctx, &row, token, answer, TWICE, by).await?
        };
        let Some(did) = did else { continue };
        let mut heard = again(ctx, id, token).await?;
        heard.did = did;
        return Ok(heard);
    }
    Err(AppError::busy("db.busy"))
}

/// The payment is done. What it pays for is given after, by [`again`]: the page
/// stays due until then, so a server that stops in between takes it up again.
async fn done(
    ctx: &Ctx,
    row: &Kept,
    token: &str,
    number: &str,
    late: bool,
    by: By,
) -> Result<Option<Did>> {
    let now = ctx.now().timestamp();
    let given = delivers(&row.document_kind);
    let pages = row.with(now, token, |page| {
        page.said = "paid".to_string();
        page.asks = 0;
        page.next = given.then_some(now);
        page.unnoted = by == By::Door;
    });
    let mut late_pages = pages.clone();
    if let Some(page) = late_pages.iter_mut().find(|page| page.token == token) {
        page.next = None;
    }
    let beside = Beside {
        said: row.line_of(token).into_iter().collect(),
        ..Beside::default()
    };
    let (open, companies) = bound(ctx.handle());
    // Clearing the line below writes the same record as a concurrent
    // closure. A retry reads the decision again before scheduling delivery.
    let write = ctx
        .handle()
        .guarded(format!(
            "LET $late = $closed OR IF $page_line = NONE THEN false ELSE
                 (SELECT VALUE dealt_at FROM type::record('payment_transaction', $page_line)
                  WHERE {READ_IN})[0] != NONE END;
             LET $kept = (UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', provider_payment_id = $number, done_on = $day,
                 provider_ref = IF $late THEN NONE ELSE $page_token END, checkout_page = NONE,
                 unrecorded = IF $late THEN $late_reason ELSE $unrecorded ?? NONE END, dealt_at = NONE, dealt_by = NONE,
                 advance_due = IF document_kind = 'order' AND !$late THEN true ELSE NONE END,
                 pages = IF $late THEN $late_pages ELSE $pages END, version = version + 1
             WHERE version = $version{READ_AND}
             RETURN VALUE company ?? type::record('company', 'the'));
             {STILL}"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &row.id)
        .bind("version", row.version)
        .bind("number", number)
        .bind("day", ctx.today().to_string())
        .bind("page_token", token)
        .bind(
            "unrecorded",
            match row.document_kind.as_str() {
                "event" => Some(NO_SEAT_YET),
                "event_booth" => Some(NO_BOOTH_YET),
                _ => None,
            },
        )
        .bind("page_line", row.line_of(token))
        .bind("closed", late)
        .bind("late_reason", LATE)
        .bind("late_pages", late_pages)
        .bind("pages", pages);
    let write = row.beside(write, &beside).and("RETURN $late");
    match write.run().await {
        Ok(mut result) => Ok(Some(if result.answer::<Option<bool>>()? == Some(true) {
            Did::Unplaced
        } else {
            Did::Paid
        })),
        Err(err) if err.code == "payment.stale" => Ok(None),
        Err(err) => Err(err),
    }
}

/// Money this payment cannot take, in a line of its own with why: what was
/// paid is on record, and the payment stays what it was. Written with the page
/// that brought it, so it is there once.
async fn apart(
    ctx: &Ctx,
    row: &Kept,
    token: &str,
    answer: &Retrieved,
    why: &str,
    by: By,
) -> Result<Option<Did>> {
    let pages = row.with(ctx.now().timestamp(), token, |page| {
        page.said = "unplaced".to_string();
        page.next = None;
        page.unnoted = by == By::Door;
    });
    let other = ids::new_id();
    let beside = Beside {
        said: row.line_of(token).into_iter().collect(),
        ..Beside::default()
    };
    let (open, companies) = bound(ctx.handle());
    let write = ctx
        .handle()
        .guarded(format!(
            "LET $kept = (UPDATE type::record('payment_transaction', $id) SET
                 pages = $pages, version = version + 1
             WHERE version = $version{READ_AND}
             RETURN VALUE company ?? type::record('company', 'the'));
             {STILL}
             CREATE type::record('payment_transaction', $other) SET
                 state = 'done', amount_kurus = $amount, currency = $currency,
                 provider = 'iyzico', provider_payment_id = $number, done_on = $day,
                 document_kind = $kind, document_id = $document, company = $kept[0],
                 link = $link, unrecorded = $why"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &row.id)
        .bind("version", row.version)
        .bind("pages", pages)
        .bind("other", &other)
        .bind("amount", answer.paid_kurus)
        .bind(
            "currency",
            answer.currency.as_deref().unwrap_or(&row.currency),
        )
        .bind("number", answer.payment_id.as_deref().unwrap_or(token))
        .bind("day", ctx.today().to_string())
        .bind("kind", &row.document_kind)
        .bind("document", format!("closed:{}:{other}", row.document_id))
        .bind("link", ids::unguessable())
        .bind("why", why);
    let went = went(row.beside(write, &beside)).await?;
    Ok(went.then_some(Did::Unplaced))
}

/// Whether the module that owns the document gives it once it is paid. The
/// others are finished in this module's own writes ([`finish`]).
fn delivers(kind: &str) -> bool {
    matches!(kind, "cart" | "course" | "event" | "event_booth")
}

/// A page that is settled, said again or taken up after a stop: what it pays
/// for is finished and given, where it is still owed.
async fn again(ctx: &Ctx, id: &str, token: &str) -> Result<Heard> {
    let mut attempt = load(ctx.handle(), id).await?;
    if attempt.state == "done" {
        finish(ctx, id).await?;
        give(ctx, id, token).await?;
        attempt = load(ctx.handle(), id).await?;
    }
    let unnoted = found(ctx, id)
        .await?
        .page(token)
        .filter(|page| page.unnoted)
        .map(|page| page.said);
    Ok(Heard {
        attempt,
        did: Did::Before,
        token: token.to_string(),
        unnoted,
    })
}

/// Give what was paid for. A refusal of the module that owns it is the end:
/// the place went to somebody else, or the booking was cancelled, and the money
/// waits for a person with that reason. A module that is read-only or busy, and
/// an order the shop cannot write yet, are tried again.
async fn give(ctx: &Ctx, id: &str, token: &str) -> Result<()> {
    let row = found(ctx, id).await?;
    let owed = row
        .page(token)
        .is_some_and(|page| page.said == "paid" && page.next.is_some());
    if !owed {
        return Ok(());
    }
    // A person dealt with it, or it was given back, before it was given.
    let stands = row.state == "done"
        && !row.dealt
        && matches!(
            row.unrecorded.as_deref(),
            None | Some(NO_ORDER | NO_SEAT_YET | NO_BOOTH_YET)
        );
    let (why, more) = if !stands {
        (row.unrecorded.clone(), false)
    } else {
        match crate::port::deliver(ctx, &row.document_kind, &row.document_id, id).await {
            Ok(Delivered::Yes) => (None, false),
            Ok(Delivered::NotHere) => (row.unrecorded.clone(), true),
            Err(err) if err.is_read_only() || err.status >= 500 => {
                tracing::warn!(payment = %id, code = %err.code, "what was paid for waits");
                (row.unrecorded.clone(), true)
            }
            Err(err) => {
                tracing::warn!(payment = %id, code = %err.code, "what was paid for was refused");
                if row.document_kind == "cart" {
                    (Some(NO_ORDER.to_string()), true)
                } else {
                    (Some(NO_PLACE.to_string()), false)
                }
            }
        }
    };
    for _ in 0..TRIES {
        let row = found(ctx, id).await?;
        // A refund or a person moved it meanwhile: their word stays.
        let why = if row.state == "done" && !row.dealt {
            why.as_deref()
        } else {
            row.unrecorded.as_deref()
        };
        let now = ctx.now().timestamp();
        let pages = row.with(now, token, |page| {
            if more {
                page.turn_again(now);
            } else {
                page.next = None;
            }
        });
        if write(ctx, &row, &pages, why).await? {
            return Ok(());
        }
    }
    Err(AppError::busy("db.busy"))
}

/// The chain says that this page was paid.
pub async fn iyzico_noted(ctx: &Ctx, id: &str, token: &str) -> Result<()> {
    for _ in 0..TRIES {
        let row = found(ctx, id).await?;
        if !row.page(token).is_some_and(|page| page.unnoted) {
            return Ok(());
        }
        let pages = row.with(ctx.now().timestamp(), token, |page| page.unnoted = false);
        if write(ctx, &row, &pages, row.unrecorded.as_deref()).await? {
            return Ok(());
        }
    }
    Err(AppError::busy("db.busy"))
}

/// What asking iyzico about its open pages came to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IyzicoAsked {
    pub asked: usize,
    /// iyzico said it was paid, and the payment is done.
    pub paid: usize,
    /// Money that is listed for a person.
    pub unplaced: usize,
    /// Pages that are over: nobody paid in time, or what was paid for before is
    /// given now.
    pub ended: usize,
    /// Under review, not said, or paid for and not given yet.
    pub waiting: usize,
}

impl IyzicoAsked {
    pub fn is_nothing(&self) -> bool {
        self.asked == 0
    }
}

/// Ask iyzico about the pages nobody came back from. The job asks about those
/// whose turn it is, longest due first, one at a time; a person who asks is
/// answered about every open one of their companies. One that cannot be asked
/// uses its turn and stops no other. When the last turn is spent on a payment
/// iyzico never settled, the seller's list says so.
pub async fn iyzico_ask(ctx: &Ctx) -> Result<IyzicoAsked> {
    let mut came_to = IyzicoAsked::default();
    let due = due(ctx).await?;
    if due.is_empty() {
        return Ok(came_to);
    }
    let asking = Asking::open(ctx).await;
    for (id, token) in due {
        came_to.asked += 1;
        let one = match &asking {
            Ok(asking) => one_page(ctx, asking, &id, &token).await,
            Err(err) => Err(err.clone()),
        };
        let did = match one {
            Ok(Some((did, underway))) => {
                let said = match did {
                    Did::Review => "review",
                    _ if underway => "unanswered",
                    _ => "open",
                };
                match did {
                    Did::Paid | Did::Unplaced | Did::Before => Ok(did),
                    Did::Review | Did::Waiting => turned(ctx, &id, &token, said).await,
                }
            }
            Ok(None) => Ok(Did::Before),
            Err(err) => {
                tracing::warn!(
                    payment = %id,
                    code = %err.code,
                    "iyzico could not be asked about a payment"
                );
                turned(ctx, &id, &token, "unanswered").await
            }
        };
        match did {
            Ok(Did::Paid) => came_to.paid += 1,
            Ok(Did::Unplaced) => came_to.unplaced += 1,
            Ok(Did::Before) => came_to.ended += 1,
            Ok(Did::Review | Did::Waiting) => came_to.waiting += 1,
            Err(err) => {
                came_to.waiting += 1;
                tracing::error!(
                    payment = %id,
                    code = %err.code,
                    "what iyzico said of a payment could not be stored"
                );
            }
        }
    }
    Ok(came_to)
}

/// One page of the pass, and whether something slower than a card was begun on
/// it. None when the payment is gone.
async fn one_page(
    ctx: &Ctx,
    asking: &Asking,
    id: &str,
    token: &str,
) -> Result<Option<(Did, bool)>> {
    let Some(row) = kept(ctx, id).await? else {
        return Ok(None);
    };
    if row.page(token).is_some_and(|page| page.is_settled()) {
        again(ctx, id, token).await?;
        return Ok(Some((Did::Before, false)));
    }
    let answer = asking.about(token, id).await?;
    if answer.conversation_id != id {
        return Err(AppError::new("payment.not_settled").on_field("status"));
    }
    let underway = answer.standing() == Standing::Underway;
    let heard = heard(ctx, id, token, &answer, By::Action).await?;
    Ok(Some((heard.did, underway)))
}

/// This page's turn is used. `open` is a page nobody has paid on: it ends once
/// its time is over. The others are asked about to the last turn, and a person
/// looks after that.
async fn turned(ctx: &Ctx, id: &str, token: &str, said: &str) -> Result<Did> {
    for _ in 0..TRIES {
        let row = found(ctx, id).await?;
        // Another answer settled it while iyzico was being asked.
        if row.page(token).is_some_and(|page| page.is_settled()) {
            return Ok(Did::Before);
        }
        let now = ctx.now().timestamp();
        let mut over = false;
        let mut beside = Beside::default();
        let pages = row.with(now, token, |page| {
            // A person can ask as often as they like: the page keeps its turns,
            // and one that was listed is not listed again.
            let its_turn = page.next.is_some_and(|next| next <= now);
            if its_turn {
                page.turn(now);
            }
            page.said = said.to_string();
            over = said == "open" && now > page.until + GRACE_SECONDS;
            if over {
                page.said = "ended".to_string();
                page.next = None;
            } else if its_turn {
                beside.unsaid.extend(row.unsaid(page));
            }
        });
        if over {
            beside.said.extend(row.line_of(token));
        }
        if write_beside(ctx, &row, &pages, &beside).await? {
            return Ok(match said {
                _ if over => Did::Before,
                "review" => Did::Review,
                _ => Did::Waiting,
            });
        }
    }
    Err(AppError::busy("db.busy"))
}

/// The pages to ask about now, longest due first: the payment and the token.
async fn due(ctx: &Ctx) -> Result<Vec<(String, String)>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        provider_ref: Option<String>,
        opened: i64,
        pages: Option<Vec<Page>>,
    }
    let now = ctx.now().timestamp();
    let by_turn = ctx.principal().is_system();
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, provider_ref, time::unix(created_at) AS opened, pages
             FROM payment_transaction
             WHERE provider = 'iyzico' {READ_AND}
                   AND ((pages = NONE AND provider_ref != NONE AND state IN ['pending', 'failed'])
                        OR array::len((pages ?? [])[WHERE
                            (next != NONE AND next <= $now)
                            OR (!$by_turn AND said IN ['open', 'review', 'unanswered'])]) > 0)
             LIMIT {MOST_READ}"
        ))
        .bind(("now", now))
        .bind(("by_turn", by_turn))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut due = Vec::new();
    for row in rows {
        let pages = match (row.pages, row.provider_ref) {
            (Some(pages), _) => pages,
            (None, Some(token)) => vec![Page::new(&token, row.opened, PAGE_SECONDS)],
            (None, None) => Vec::new(),
        };
        for page in pages {
            let its_turn = page.next.is_some_and(|next| next <= now);
            let asked_for = !by_turn && !page.is_settled() && page.said != "ended";
            if its_turn || asked_for {
                due.push((page.next.unwrap_or(now), row.id.clone(), page.token));
            }
        }
    }
    due.sort();
    due.truncate(MOST_AT_ONCE);
    Ok(due.into_iter().map(|(_, id, token)| (id, token)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::{
        db::{Db, TenantId},
        files::Store,
        identity, tenant,
    };

    async fn unanswered() -> Result<Ctx> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let h = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&h).await?;
        crate::migrate(&h).await?;
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
        let company = xlarge_platform::company::write_company(&h, None)?;
        h.guarded(
            "CREATE payment_transaction:seat SET company=type::record('company',$company), provider='iyzico', document_kind='event',
            document_id='seat', link='seat', amount_kurus=1000, currency='TRY',
            pages=[{token:'page',until:1,next:1,asks:10,said:'open',unnoted:false}]",
        )
        .bind("company", company)
        .run()
        .await?;
        turned(&ctx, "seat", "page", "unanswered").await?;
        assert_eq!(
            found(&ctx, "seatq0").await?.unrecorded.as_deref(),
            Some(NOT_SAID)
        );
        Ok(ctx)
    }

    async fn close(ctx: &Ctx) -> Result<()> {
        let (open, companies) = bound(ctx.handle());
        ctx.handle()
            .guarded(format!(
                "UPDATE payment_transaction:seatq0 SET dealt_at=time::now(),
                dealt_by=app_user:owner, version+=1 WHERE {READ_IN}"
            ))
            .bind("xl_open", open)
            .bind("xl_companies", companies)
            .run()
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_late_review_reopens_only_a_cleared_line() -> Result<()> {
        for closed in [false, true] {
            let ctx = unanswered().await?;
            if closed {
                close(&ctx).await?;
            }
            turned(&ctx, "seat", "page", "open").await?;
            if !closed {
                assert!(found(&ctx, "seatq0").await?.unrecorded.is_none());
            }
            remember(&ctx, "seat", "page", Did::Review).await?;
            let (open, companies) = bound(ctx.handle());
            ctx.handle()
                .guarded(format!("UPDATE payment_transaction:seat SET pages[0].next=1, version+=1 WHERE {READ_IN}"))
                .bind("xl_open", open)
                .bind("xl_companies", companies)
                .run()
                .await?;
            turned(&ctx, "seat", "page", "review").await?;
            let line = found(&ctx, "seatq0").await?;
            assert_eq!(line.dealt, closed);
            assert_eq!(
                line.unrecorded.as_deref(),
                Some(if closed { NOT_SAID } else { IN_REVIEW })
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn closing_a_page_between_read_and_write_prevents_delivery() -> Result<()> {
        let ctx = unanswered().await?;
        let row = found(&ctx, "seat").await?;
        close(&ctx).await?;
        let did = done(&ctx, &row, "page", "paid", false, By::Action).await?;
        assert_eq!(did, Some(Did::Unplaced));
        let paid = found(&ctx, "seat").await?;
        assert_eq!(paid.unrecorded.as_deref(), Some(LATE));
        assert_eq!(paid.page("page").unwrap().next, None);
        assert!(found(&ctx, "seatq0").await?.dealt);
        Ok(())
    }
}
