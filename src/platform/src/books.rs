//! What the books are owed, said by the module that moved it (spec 079).
//!
//! Stock knows what a delivery cost and purchase what a receipt was worth; the
//! ledger posts them. Neither may know the other: a workspace keeps stock with
//! no books, or books with no stock, and `depends_on` is derived from what a
//! module names (contract rule 10) — a ledger subscribed to `stock.delivered`
//! would depend on stock, and a workspace granted accounting would have to buy
//! stock first. So the event is the platform's, as a notice or a series is: the
//! module that moved something of value writes it inside its own transaction
//! (`statement`), and whichever module keeps the books subscribes to `DUE`.
//!
//! The amount is in the workspace's currency and not rounded: the books round
//! it to the currency's places, once, where the entry is written.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// Coordinate the date of an outbox entry with a concurrent fiscal close.
/// Periods are workspace-wide. An absent period (also without books) is open.
/// Bind the requested month as $month and use $month_closed in this transaction.
/// A write that depends on several months runs it once for each, and asks
/// `fn::books_closed` or `fn::books_closed_between` about a day.
pub const CHECK_MONTH: &str = "
    LET $month_closed = IF schema::table::exists('fiscal_period') {
        UPSERT type::record('fiscal_period_key', $month) SET at = time::now();
        (SELECT VALUE state FROM type::record('fiscal_period', $month))[0] = 'closed'
    } ELSE { false };";

/// Resolve the keys again inside the notification write. A wait can be
/// settled or corrected after the night job reads its findings.
pub(crate) const LIVE_WAITS: &str = "
    SELECT document, day, string::concat(reference, ' (', string::slice(day, 0, 7), ')') AS label
    FROM posting_wait WHERE company = type::record('company', $company)
        AND (document IN $keys OR document IN $old) ORDER BY day, document";

/// One running list of the closed months a producer still owes the books.
pub const WAITS: crate::notify::ItemList = crate::notify::ItemList {
    rule: "accounting.waits",
    code: "accounting.alert.waits",
    more_code: "accounting.alert.more_waits",
    link: "screen:accounting.findings",
    level: crate::notify::Level::Danger,
};

/// The event that takes a settled wait off its readers' notices. The platform
/// writes it, so no schema file names it: whoever removes what a workspace
/// carries and this build does not define has to ask here too.
pub fn wait_notices_rule() -> String {
    let settle = WAITS.settle(
        "SELECT VALUE string::concat(reference, ' (', string::slice(day, 0, 7), ')')
        FROM posting_wait WHERE company = $before.company AND document IN $remaining
        ORDER BY day, document LIMIT 10",
    );
    format!("DEFINE EVENT OVERWRITE posting_wait_resolved ON TABLE posting_wait
        WHEN $event = 'DELETE' OR ($event = 'UPDATE' AND
            ($before.amount != $after.amount OR $before.day != $after.day OR $before.reference != $after.reference))
        THEN {{
            LET $company = record::id($before.company);
            LET $item = $before.document;
            {settle}
            -- Release individual notices created by earlier versions too.
            LET $key = string::concat('accounting.wait:', $company, ':', $item);
            UPDATE notification SET read_at = read_at ?? time::now(), rule = NONE
                WHERE rule = $key AND (company = NONE OR company = $company);
        }};")
}

/// Install only after the ledger creates posting_wait. A workspace without
/// books must not acquire that table merely by installing the platform.
pub async fn install_wait_notices(handle: &crate::db::Handle) -> Result<()> {
    crate::schema::apply_when_changed(handle, "books__wait_notices", &wait_notices_rule()).await?;
    Ok(())
}

/// Keep one finding while a producer has to retry a closed period. Use
/// after CHECK_MONTH with the same bindings as statement(). The fiscal
/// period key serializes reopening, retry and removal of the finding.
pub const TRACK_WAIT: &str = "
    IF schema::table::exists('posting_wait') {
        IF $month_closed {
            UPSERT type::record('posting_wait', $books_document) SET
                document = $books_document, reference = $books_reference,
                day = $books_day, amount = <decimal> $books_amount,
                company = type::record('company', $books_company);
        } ELSE {
            DELETE type::record('posting_wait', $books_document)
                WHERE company = type::record('company', $books_company);
        };
    };";

/// The version-guarded edit has already selected $asset. Keep only waits
/// for months still present and payable in the corrected plan.
pub const RECONCILE_WAITS: &str = "
    IF schema::table::exists('posting_wait') {
        LET $prefix = string::concat('fixed_asset:', $id, ':');
        DELETE posting_wait WHERE company = ($asset.company ?? company:the)
            AND string::starts_with(document, $prefix) AND document NOT IN $due;
    };";

/// A retirement cancels outstanding depreciation from that month on.
/// The caller has just retired $asset under the company and version guard.
pub const RETIRE_WAITS: &str = "
    IF schema::table::exists('posting_wait') {
        LET $prefix = string::concat('fixed_asset:', $id, ':');
        DELETE posting_wait WHERE company = ($asset.company ?? company:the)
            AND string::starts_with(document, $prefix) AND day >= $retired_month;
    };";

/// The event: an entry is due in the books.
pub const DUE: &str = "books.entry_due";

/// What moved, which is the posting profile the books post it by.
pub mod kind {
    /// Goods went out to a customer, at the average of their moment.
    pub const DELIVERY_COST: &str = "delivery.cost";
    /// Goods a customer had came back onto a shelf.
    pub const RETURN_COST: &str = "return.cost";
    /// A stocktake found goods the books did not hold (spec 143).
    pub const STOCKTAKE_SURPLUS: &str = "stocktake.surplus";
    /// A stocktake did not find goods the books held (spec 143).
    pub const STOCKTAKE_SHORTAGE: &str = "stocktake.shortage";
    /// Goods thrown away, from a shelf into a scrap place (spec 143).
    pub const STOCK_SCRAP: &str = "stock.scrap";
    /// Goods arrived from a supplier, at what was paid without VAT.
    pub const RECEIPT_STOCK: &str = "receipt.stock";
    /// A supplier's invoice: the VAT on it, ours to deduct.
    pub const SUPPLIER_VAT: &str = "supplier.vat";
    /// A supplier's invoice asking more than the goods were received at.
    pub const SUPPLIER_DEARER: &str = "supplier.dearer";
    /// A supplier's invoice asking less than the goods were received at.
    pub const SUPPLIER_CHEAPER: &str = "supplier.cheaper";
    /// A supplier's debit note: its net and input VAT, owed to the supplier.
    pub const SUPPLIER_DEBIT: &str = "supplier.debit";
    /// The cash rounding on a supplier's invoice, when it raised what is owed:
    /// the buyer's side of the seller's `sale.rounding.up`, to the document's
    /// own account. Never folded into the cost or the VAT.
    pub const SUPPLIER_ROUNDING_UP: &str = "supplier.rounding.up";
    /// The same rounding, when it lowered what is owed.
    pub const SUPPLIER_ROUNDING_DOWN: &str = "supplier.rounding.down";
    /// A counter sale paid in cash: its revenue, its VAT, the cash (spec 088).
    pub const COUNTER_CASH: &str = "counter.cash";
    /// A counter sale paid by card.
    pub const COUNTER_CARD: &str = "counter.card";
    /// A counter sale paid by bank transfer (spec 178, A47).
    pub const COUNTER_TRANSFER: &str = "counter.transfer";
    /// A counter sale paid in cash, reversed.
    pub const COUNTER_CASH_BACK: &str = "counter.cash_back";
    /// A counter sale paid by card, reversed.
    pub const COUNTER_CARD_BACK: &str = "counter.card_back";
    /// A counter sale paid by bank transfer, reversed (spec 178, A47).
    pub const COUNTER_TRANSFER_BACK: &str = "counter.transfer_back";
    /// A till session closed over its counted cash: the cash was more than
    /// the sales said (spec 178, A46).
    pub const COUNTER_OVER: &str = "counter.over";
    /// A till session closed short: the counted cash was less than the sales
    /// said.
    pub const COUNTER_SHORT: &str = "counter.short";
    /// A part a customer is charged for, used on a service job (spec 090).
    pub const SERVICE_COST: &str = "service.cost";
    /// The same part put back on its shelf.
    pub const SERVICE_COST_BACK: &str = "service.cost_back";
    /// A part a customer is not charged for, under warranty, say.
    pub const SERVICE_WARRANTY: &str = "service.warranty";
    /// The same part put back on its shelf.
    pub const SERVICE_WARRANTY_BACK: &str = "service.warranty_back";
    /// What making goods cost beyond their components: the operations'
    /// minutes at their work centres' rates (spec 092).
    pub const PRODUCTION_CONVERSION: &str = "production.conversion";
    /// The same operations' cost put back when the goods are taken apart
    /// (spec 178, C22): 373 against 153, once.
    pub const PRODUCTION_CONVERSION_BACK: &str = "production.conversion_back";
    /// A spare part a customer is charged for, used on a repair (spec 094).
    pub const REPAIR_COST: &str = "repair.cost";
    /// The same part put back on its shelf.
    pub const REPAIR_COST_BACK: &str = "repair.cost_back";
    /// A spare part a customer is not charged for, under warranty, say.
    pub const REPAIR_WARRANTY: &str = "repair.warranty";
    /// The same part put back on its shelf.
    pub const REPAIR_WARRANTY_BACK: &str = "repair.warranty_back";
    /// An approved expense claim's lines of one category (spec 113): its net
    /// to the category's own account, its VAT to deduct, owed to the person.
    pub const EXPENSE_CLAIM: &str = "expense.claim";
    /// An expense claim paid to its person, from the account it was paid
    /// from.
    pub const EXPENSE_PAID: &str = "expense.paid";
    /// A fixed asset's depreciation for a month (spec 114): its category's
    /// expense account against its accumulated depreciation.
    pub const ASSET_DEPRECIATION: &str = "asset.depreciation";
    /// What a subcontractor charged for goods made from our components (spec
    /// 117): onto the goods' worth, owed to the subcontractor.
    pub const SUBCONTRACT_FEE: &str = "subcontract.fee";
    /// A dropship purchase (spec 178, C18): the supplier's invoice, straight
    /// to the cost of goods. The goods never entered 153.
    pub const DROPSHIP_COST: &str = "dropship.cost";
    /// A month's payroll closed (spec 130): what the wages cost, against the
    /// net owed to the people, the tax withheld (in `vat`) and the social
    /// security owed (in `other`).
    pub const PAYROLL_CLOSED: &str = "payroll.closed";
    /// A payment to a supplier (spec 142): 320 against the account the money
    /// left, by how it left. A cheque given is 103, never 101.
    pub const SUPPLIER_PAYMENT_CASH: &str = "supplier.payment.cash";
    pub const SUPPLIER_PAYMENT_TRANSFER: &str = "supplier.payment.transfer";
    pub const SUPPLIER_PAYMENT_CARD: &str = "supplier.payment.card";
    pub const SUPPLIER_PAYMENT_CHEQUE: &str = "supplier.payment.cheque";
    pub const SUPPLIER_PAYMENT_OTHER: &str = "supplier.payment.other";
    /// The same payment voided: the opposite entry, written in an open month.
    pub const SUPPLIER_PAYMENT_CASH_BACK: &str = "supplier.payment.cash_back";
    pub const SUPPLIER_PAYMENT_TRANSFER_BACK: &str = "supplier.payment.transfer_back";
    pub const SUPPLIER_PAYMENT_CARD_BACK: &str = "supplier.payment.card_back";
    pub const SUPPLIER_PAYMENT_CHEQUE_BACK: &str = "supplier.payment.cheque_back";
    pub const SUPPLIER_PAYMENT_OTHER_BACK: &str = "supplier.payment.other_back";
    /// A payment dated in a closed month. It was refused, so the run does not
    /// post it, and opening the month later does not either.
    pub const SUPPLIER_PAYMENT_REFUSED: &str = "supplier.payment.refused";
    /// Company A pays company B's supplier invoice from A's bank (spec 189).
    /// The bill's payable is not A's, so A debits the intercompany receivable
    /// and credits its own bank.
    pub const INTERCOMPANY_PAYMENT_OUT: &str = "intercompany.payment.out";
    /// The other half of that payment: B debits the supplier (320) and credits
    /// the intercompany payable (336). The pair is one payment.
    pub const INTERCOMPANY_PAYMENT_BILL: &str = "intercompany.payment.bill";

    pub const ALL: [&str; 49] = [
        DELIVERY_COST,
        RETURN_COST,
        STOCKTAKE_SURPLUS,
        STOCKTAKE_SHORTAGE,
        STOCK_SCRAP,
        RECEIPT_STOCK,
        SUPPLIER_VAT,
        SUPPLIER_DEARER,
        SUPPLIER_CHEAPER,
        SUPPLIER_DEBIT,
        SUPPLIER_ROUNDING_UP,
        SUPPLIER_ROUNDING_DOWN,
        COUNTER_CASH,
        COUNTER_CARD,
        COUNTER_TRANSFER,
        COUNTER_CASH_BACK,
        COUNTER_CARD_BACK,
        COUNTER_TRANSFER_BACK,
        COUNTER_OVER,
        COUNTER_SHORT,
        SERVICE_COST,
        SERVICE_COST_BACK,
        SERVICE_WARRANTY,
        SERVICE_WARRANTY_BACK,
        PRODUCTION_CONVERSION,
        PRODUCTION_CONVERSION_BACK,
        REPAIR_COST,
        REPAIR_COST_BACK,
        REPAIR_WARRANTY,
        REPAIR_WARRANTY_BACK,
        EXPENSE_CLAIM,
        EXPENSE_PAID,
        ASSET_DEPRECIATION,
        SUBCONTRACT_FEE,
        DROPSHIP_COST,
        PAYROLL_CLOSED,
        SUPPLIER_PAYMENT_CASH,
        SUPPLIER_PAYMENT_TRANSFER,
        SUPPLIER_PAYMENT_CARD,
        SUPPLIER_PAYMENT_CHEQUE,
        SUPPLIER_PAYMENT_OTHER,
        SUPPLIER_PAYMENT_CASH_BACK,
        SUPPLIER_PAYMENT_TRANSFER_BACK,
        SUPPLIER_PAYMENT_CARD_BACK,
        SUPPLIER_PAYMENT_CHEQUE_BACK,
        SUPPLIER_PAYMENT_OTHER_BACK,
        SUPPLIER_PAYMENT_REFUSED,
        INTERCOMPANY_PAYMENT_OUT,
        INTERCOMPANY_PAYMENT_BILL,
    ];
}

/// One entry due, as the outbox carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    /// What it is posted against, once: `delivery:<id>`, `receipt:<id>`,
    /// `stock_move:<id>`, `supplier_invoice:<id>`.
    pub document: String,
    /// One of `kind::ALL`.
    pub kind: String,
    /// The workspace's day it happened on.
    pub day: String,
    /// What a person reads it as: a delivery note's number, an order's.
    pub reference: String,
    /// The partner it is owed to or by, or whom the goods went to: a
    /// supplier's receipt, a delivery note's customer.
    #[serde(default)]
    pub partner: Option<String>,
    pub amount: Decimal,
    /// The VAT inside `amount`, where the entry is a sale (spec 088); nought
    /// for what moved goods, which carries none. A payroll's tax withheld
    /// (spec 130).
    #[serde(default)]
    pub vat: Decimal,
    /// A part inside the net (`amount` less `vat`), where an entry has one: a
    /// payroll's social security owed (spec 130). A profile line naming
    /// `other` posts it, and one naming `remainder` the rest of the net.
    #[serde(default)]
    pub other: Decimal,
    /// What moved, product by product, where goods did: what a profit by
    /// product and by customer is read from. Each line's cost is not rounded;
    /// the books round each one, and post their sum.
    #[serde(default)]
    pub lines: Vec<DueLine>,
    /// The entry's own account, which a profile line naming `*` posts to:
    /// an expense category's, or the bank an expense was paid from (spec 113).
    /// None for every other kind.
    #[serde(default)]
    pub account: Option<String>,
    /// The entry's other own account, which a profile line naming `**` posts
    /// to: an asset category's accumulated depreciation (spec 114).
    #[serde(default)]
    pub contra: Option<String>,
    /// The company whose books this entry belongs in (spec 189). None leaves
    /// the posting run on the company the request is working in, which is
    /// what a payload written before this field still does.
    #[serde(default)]
    pub company: Option<String>,
}

/// One product's part of an entry due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueLine {
    /// The product, by id.
    pub product: String,
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub cost: Decimal,
}

/// The statement that writes the event, for a module's own `Handle::guarded`
/// body: the entry cannot be committed without the move or the move without it.
///
/// Bind `$books_document`, `$books_kind`, `$books_day`, `$books_reference` and
/// `$books_partner` (null for none), and `$books_vat` where the entry is a sale
/// and carries VAT (unbound, it is nought), `$books_other` where it has a third
/// part (spec 130), and set `$books_amount` with a `LET` in the
/// same body — it is usually what the move itself just cost, which only the
/// transaction knows. Goods that moved set `$books_lines` too: one object per
/// line, `product`, `sku`, `name`, `qty` and `cost`, the numbers as text.
/// An entry whose profile posts to its own account binds `$books_account`, and
/// to its other own account `$books_contra`. `$books_company` is the company
/// whose books the entry belongs in (spec 189); unbound, the posting run uses
/// the company the request is working in. `$script_depth` is the run that
/// is writing. `Handle::guarded` binds it when the caller does not, so a
/// script that reached this entry cannot start the next one at depth zero.
pub fn statement() -> &'static str {
    "CREATE type::record('_outbox', rand::ulid()) SET
         name = 'books.entry_due',
         payload = {
             document: $books_document, kind: $books_kind, day: $books_day,
             reference: $books_reference, partner: $books_partner ?? NONE,
             amount: <string> $books_amount, vat: <string> ($books_vat ?? 0),
             other: <string> ($books_other ?? 0),
             lines: $books_lines ?? [], account: $books_account ?? NONE,
             contra: $books_contra ?? NONE, company: $books_company ?? NONE
         },
         at = time::now(), attempts = 0, delivered = [], delivered_at = NONE,
         last_error = NONE, asked_by = $event_origin, approval_chain = $event_approvals, triggered_by = $event_trigger ?? NONE, unknown_origin = $event_origin_unknown, script_depth = $script_depth"
}

/// A repair changes a derived report, never a journal entry. Keep it
/// visible to the ledger check for a week, including across a weekend.
#[derive(surrealdb::types::SurrealValue)]
pub struct Rebuilt {
    pub id: String,
    pub sku: String,
    pub day: String,
    pub company: String,
}

pub async fn rebuilt(ctx: &crate::context::Ctx) -> Result<Vec<Rebuilt>> {
    let (open, companies) = crate::company::bound(ctx.handle());
    let since = ctx.today().date - chrono::Duration::days(6);
    let mut response = ctx.handle().conn().query(
        "SELECT record::id(id) AS id, after.sku AS sku, after.day AS day, after.company AS company
         FROM audit WHERE action = 'stock.rebuilt_days' AND after.day >= $since
           AND ($xl_open = true OR after.company IN $xl_companies)"
    ).bind(("since",since.to_string())).bind(("xl_open",open)).bind(("xl_companies",companies))
        .await?.check()?;
    Ok(response.take(0)?)
}

/// A shelf below zero: a till sold goods without a connection that nobody has
/// entered yet. The ledger check lists it until they are entered.
#[derive(surrealdb::types::SurrealValue)]
pub struct Short {
    pub id: String,
    pub sku: String,
    pub place: String,
    pub qty: Decimal,
    /// The last day goods moved there, where the shelf says.
    pub day: Option<String>,
    pub company: String,
}

pub async fn short_shelves(ctx: &crate::context::Ctx) -> Result<Vec<Short>> {
    let (open, companies) = crate::company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "RETURN IF schema::table::exists('stock_on_hand') {
                 SELECT key AS id, product.sku AS sku, location.code AS place, qty,
                        last_day AS day,
                        record::id(location.warehouse.company ?? company:the) AS company
                 FROM stock_on_hand
                 WHERE qty < 0dec AND location.kind = 'internal' AND owner = NONE
                   AND ($xl_open = true
                        OR record::id(location.warehouse.company ?? company:the) IN $xl_companies)
             } ELSE { [] }",
        )
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .check()?;
    Ok(response.take(0)?)
}

/// A line of a till's late sale whose shelf was counted after the sale was made
/// and before it arrived. The count had the goods gone, and the sale took them
/// again.
#[derive(Debug, PartialEq, surrealdb::types::SurrealValue)]
pub struct Recount {
    pub id: String,
    /// The sale's code.
    pub sale: String,
    pub product: String,
    pub sku: String,
    pub place: String,
    pub day: Option<String>,
    pub company: String,
}

/// The late sales whose shelf has to be counted again. One is listed from the
/// closing of the count it came too late for until a later count of the same
/// goods there is closed. A sale undone is no longer listed, unless that count
/// had its goods gone: they are back on the shelf and not in the books. A later
/// count does not answer while the first one's shortage waits for its approval,
/// or where that came after it: the approval takes the goods once more. The
/// ledger check names the sale, the list on hand the product.
pub async fn recounts(handle: &crate::db::Handle) -> Result<Vec<Recount>> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "RETURN IF schema::table::exists('stock_counter_sale') {
                 LET $lines = array::flatten((SELECT VALUE recount_lines FROM stock_counter_sale
                     WHERE recount = true
                       AND ($xl_open = true OR record::id(company) IN $xl_companies)));
                 SELECT record::id(id) AS id, reference ?? '' AS sale,
                        record::id(product) AS product, product.sku AS sku,
                        location.code AS place, moved_on AS day, record::id(company) AS company
                 FROM $lines
                 WHERE {
                     LET $sale = $this;
                     LET $counts = (SELECT counted, book, request, counted_at FROM stock_count_line
                         WHERE product = $sale.product AND location = $sale.location
                           AND variant = $sale.variant AND lot = $sale.lot
                           AND counted != NONE AND count.state = 'closed'
                           AND counted_at > $sale.counter_sale.sold_at);
                     LET $early = $counts.filter(|$c| $c.counted_at <= $sale.at);
                     -- What the early counts asked for, unless it was refused.
                     LET $asked = (SELECT record::id(id) AS id, state, resolved_at
                         FROM $early.filter(|$c| $c.request != NONE)
                             .map(|$c| type::record('approval_request', $c.request))
                         WHERE state != 'rejected');
                     LET $gone = $early.filter(|$c| $c.counted < $c.book AND $c.request IN $asked.id);
                     -- A later count answers once nothing they asked for can
                     -- still come, or came after it.
                     LET $again = $counts.filter(|$c| $c.counted_at > $sale.at)
                         .filter(|$c| array::len($asked.filter(|$r| $r.state = 'pending'
                             OR $r.resolved_at > $c.counted_at)) = 0);
                     LET $left = math::sum((SELECT VALUE qty FROM stock_move
                         WHERE product = $sale.product AND location = $sale.location
                           AND reference = $sale.reference)) < 0dec;
                     array::len($early) > 0 AND array::len($again) = 0
                         AND ($left OR array::len($gone) > 0)
                 }
             } ELSE { [] }",
        )
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut found: Vec<Recount> = response.take(0).map_err(AppError::from)?;
    found.sort_by(|a, b| (&a.sale, &a.sku, &a.place).cmp(&(&b.sale, &b.sku, &b.place)));
    found.dedup_by(|a, b| a.sale == b.sale && a.product == b.product && a.place == b.place);
    Ok(found)
}

/// How long before and after its moment a document's entry is looked for.
const NEAR: chrono::Duration = chrono::Duration::minutes(10);

/// Whether the books were told of any of these documents around `at`: for a
/// module that finishes what an earlier version wrote in steps, so that it
/// tells them once.
pub async fn told(
    handle: &crate::db::Handle,
    documents: Vec<String>,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE payload.document FROM _outbox
             WHERE name = $due AND at >= <datetime> $from AND at <= <datetime> $until
               AND payload.document IN $documents LIMIT 1",
        )
        .bind(("due", DUE))
        .bind(("from", (at - NEAR).to_rfc3339()))
        .bind(("until", (at + NEAR).to_rfc3339()))
        .bind(("documents", documents))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// An event's payload read back, refused by name when it is not one.
pub fn read(payload: &serde_json::Value) -> Result<Due> {
    let refused = || AppError::internal("books.payload_unreadable").on_field("payload");
    let text = |key: &str| payload.get(key).and_then(|value| value.as_str());

    let number = |value: Option<&serde_json::Value>| match value {
        Some(serde_json::Value::String(text)) => Decimal::from_str_exact(text.trim()).ok(),
        Some(serde_json::Value::Number(number)) => {
            Decimal::from_str_exact(&number.to_string()).ok()
        }
        _ => None,
    };
    let mut lines = Vec::new();
    for line in payload
        .get("lines")
        .and_then(|lines| lines.as_array())
        .into_iter()
        .flatten()
    {
        let text = |key: &str| line.get(key).and_then(|value| value.as_str());
        lines.push(DueLine {
            product: text("product").ok_or_else(refused)?.to_string(),
            sku: text("sku").unwrap_or_default().to_string(),
            name: text("name").unwrap_or_default().to_string(),
            qty: number(line.get("qty")).ok_or_else(refused)?,
            cost: number(line.get("cost")).ok_or_else(refused)?,
        });
    }
    let due = Due {
        lines,
        document: text("document").ok_or_else(refused)?.to_string(),
        kind: text("kind").ok_or_else(refused)?.to_string(),
        day: text("day").ok_or_else(refused)?.to_string(),
        reference: text("reference").unwrap_or_default().to_string(),
        partner: text("partner")
            .filter(|partner| !partner.is_empty())
            .map(str::to_string),
        amount: number(payload.get("amount")).ok_or_else(refused)?,
        vat: match payload.get("vat") {
            None | Some(serde_json::Value::Null) => Decimal::ZERO,
            given => number(given).ok_or_else(refused)?,
        },
        other: match payload.get("other") {
            None | Some(serde_json::Value::Null) => Decimal::ZERO,
            given => number(given).ok_or_else(refused)?,
        },
        account: text("account")
            .filter(|account| !account.is_empty())
            .map(str::to_string),
        contra: text("contra")
            .filter(|contra| !contra.is_empty())
            .map(str::to_string),
        company: text("company")
            .filter(|company| !company.is_empty())
            .map(str::to_string),
    };
    if !kind::ALL.contains(&due.kind.as_str())
        || due.document.is_empty()
        || chrono::NaiveDate::parse_from_str(&due.day, "%Y-%m-%d").is_err()
    {
        return Err(refused());
    }
    Ok(due)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_is_read_back_and_a_stranger_is_refused() {
        let due = read(&serde_json::json!({
            "document": "delivery:01", "kind": "delivery.cost", "day": "2026-10-10",
            "reference": "IRS-2026-0001", "partner": null, "amount": "12.3456"
        }))
        .expect("a due entry");
        assert_eq!(due.amount, Decimal::new(123456, 4));
        assert_eq!(due.partner, None);
        for wrong in [
            serde_json::json!({ "document": "x", "kind": "salary", "day": "2026-10-10", "amount": "1" }),
            serde_json::json!({ "document": "x", "kind": "delivery.cost", "day": "10.10.2026", "amount": "1" }),
            serde_json::json!({ "document": "x", "kind": "delivery.cost", "day": "2026-10-10", "amount": "a lot" }),
        ] {
            assert!(read(&wrong).is_err(), "{wrong} was read");
        }
    }
}
