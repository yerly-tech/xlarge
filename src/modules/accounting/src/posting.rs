//! Posting profiles and the posting run (spec 027).
//!
//! Which accounts a document moves is a profile the owner sees and changes —
//! never an account code in code. The run asks the invoice module for every
//! issued invoice, payment and return, and posts each once; a document undone
//! since is reversed; a document whose amount moved (a return that took
//! another line) is reversed and posted again. Running it twice posts nothing
//! new. A document whose day falls into a closed month is not posted: it
//! belongs to that month's VAT return, so it waits, and the consistency check
//! says so (2026-10-03).

use std::collections::HashMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::ToPost;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::ledger::{self, Draft, DraftLine, MOVED};

/// One line of a profile: a side, which amount of the document, the account's
/// code, and whether it carries the document's partner.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLine {
    pub position: i64,
    pub side: String,
    pub amount: String,
    pub account: String,
    pub partner: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// `sale.home`.
    pub id: String,
    pub lines: Vec<ProfileLine>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileChange {
    /// The profile's key.
    pub id: String,
    /// The version read, when a screen has one.
    #[serde(default)]
    pub version: Option<i64>,
    /// Which line, from one.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    /// The account's code.
    pub account: String,
}

/// What one run did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ran {
    pub posted: usize,
    pub reversed: usize,
    /// Documents whose day falls into a closed month.
    pub waiting: usize,
    pub refused: Vec<Refused>,
}

/// A document not posted, and why: a profile naming an account the chart has
/// not, or has archived.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    pub document: String,
    pub reference: String,
    pub code: String,
    pub account: String,
}

/// The profiles a workspace starts with (spec 027, the company's corrections):
/// the VAT of a return goes to 391 for the one who issues its invoice and to
/// 191 for the one who receives it. The accountant confirms (question 24);
/// if they say otherwise, only rows change.
/// A default profile line: its side, which amount, the account's code, and
/// whether it carries the partner.
type DefaultLine = (&'static str, &'static str, &'static str, bool);

fn defaults() -> Vec<(&'static str, Vec<DefaultLine>)> {
    // What the customer owes is the gross less the VAT they withhold. The
    // withheld line ships with no account: the workspace names one, and a
    // posting with a withheld amount and an empty account is refused (spec 163).
    let sale = |revenue: &'static str| {
        vec![
            ("debit", "owed", "120", true),
            ("debit", "withheld", "", false),
            ("credit", "net", revenue, false),
            ("credit", "vat", "391", false),
        ]
    };
    let counter = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "net", "600", false),
            ("credit", "vat", "391", false),
        ]
    };
    let counter_back = |from: &'static str| {
        vec![
            ("debit", "net", "600", false),
            ("debit", "vat", "391", false),
            ("credit", "gross", from, false),
        ]
    };
    let paid = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "gross", "120", true),
        ]
    };
    // A payment to a supplier (spec 142): 320 against the account the money
    // left. Voiding writes the opposite entry.
    let to_supplier = |from: &'static str| {
        vec![
            ("debit", "gross", "320", true),
            ("credit", "gross", from, false),
        ]
    };
    let to_supplier_back = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "gross", "320", true),
        ]
    };
    vec![
        ("sale.home", sale("600")),
        ("sale.abroad", sale("601")),
        // A price credit note (spec 178). It reverses the revenue the sale
        // posted — 600 at home, 601 abroad — and the output VAT on 391.
        // Not 610 or 611: those are goods coming back, and this note has
        // no quantity, so stock does not move.
        (
            "credit.price",
            vec![
                ("debit", "net", "600", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
            ],
        ),
        (
            "credit.price.abroad",
            vec![
                ("debit", "net", "601", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
            ],
        ),
        // A price debit note (spec 178) adds the revenue and the output VAT
        // the same way a sale does. 600 at home, 601 abroad. Not a new
        // invoice of goods: the lines are amounts, so stock does not move.
        (
            "debit.note",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "net", "600", false),
                ("credit", "vat", "391", false),
            ],
        ),
        (
            "debit.note.abroad",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "net", "601", false),
                ("credit", "vat", "391", false),
            ],
        ),
        // Cash rounding (spec 178), posted apart from the sale so the
        // revenue and the output VAT stay the lines' own amounts. `*` is
        // the account the invoice copied from the setting.
        (
            "sale.rounding.up",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        (
            "sale.rounding.down",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "owed", "120", true),
            ],
        ),
        // A foreign-currency payment's realised difference (spec 178, A8).
        // The payment itself still clears the receivable at the invoice's
        // rate. This entry is the gap to the rate of the day the money
        // arrived: a gain on 646, a loss on 656, against the same cash
        // account the payment used (`*`).
        (
            "fx.gain",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "gross", "646", false),
            ],
        ),
        (
            "fx.loss",
            vec![
                ("debit", "gross", "656", false),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        ("payment.cash", paid("100")),
        ("payment.transfer", paid("102")),
        ("payment.card", paid("102")),
        ("payment.cheque", paid("101")),
        ("payment.other", paid("100")),
        // A customer's return with their own invoice: their VAT is ours to deduct.
        (
            "return.invoice",
            vec![
                ("debit", "net", "610", false),
                ("debit", "vat", "191", false),
                ("credit", "owed", "120", true),
                ("credit", "withheld", "", false),
            ],
        ),
        // A consumer's return on an expense slip or a return form: the VAT we
        // calculated is corrected.
        (
            "return.slip",
            vec![
                ("debit", "net", "610", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
                ("credit", "withheld", "", false),
            ],
        ),
        // Our IADE to a supplier: we issue it, so its VAT is calculated. 153
        // gives up what the goods took off the stock (`other`), at the rate
        // they came in at; the IADE is at the rate of its own day, and what
        // lies between the two is realised here: a gain on 646, a loss on
        // 656. In the workspace's own currency there is neither.
        (
            "return.supplier",
            vec![
                ("debit", "owed", "320", true),
                ("debit", "withheld", "", false),
                ("credit", "other", "153", false),
                ("credit", "vat", "391", false),
                ("credit", "gain", RATE_GAIN, false),
                ("debit", "loss", RATE_LOSS, false),
            ],
        ),
        // Goods delivered leave the shelf at the average of their moment:
        // the cost of what was sold, never 770 as the previous system posted
        // it (spec 079; the accountant's M5).
        (
            "delivery.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // A customer's goods back on a shelf put their cost back.
        (
            "return.cost",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        // A stocktake surplus, a shortage, and scrap (spec 143). The
        // accounts are rows: a later name changes the row, not this run.
        (
            "stocktake.surplus",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "397", false),
            ],
        ),
        (
            "stocktake.shortage",
            vec![
                ("debit", "gross", "197", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "stock.scrap",
            vec![
                ("debit", "gross", "689", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // Goods received, at what was paid without VAT, owed to the supplier;
        // their invoice adds its VAT and any difference in price.
        (
            "receipt.stock",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // The supplier's invoice: its VAT is ours to deduct, owed to them.
        (
            "supplier.vat",
            vec![
                ("debit", "gross", "191", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // What it asks beyond what the goods were received at is what the
        // goods cost (153); what it asks below comes off them.
        (
            "supplier.dearer",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        (
            "supplier.cheaper",
            vec![
                ("debit", "gross", "320", true),
                ("credit", "gross", "153", false),
            ],
        ),
        // A supplier's debit note is a further price difference and input VAT,
        // owed to the supplier as one balanced document (spec 200).
        (
            "supplier.debit",
            vec![
                ("debit", "net", "153", false),
                ("debit", "vat", "191", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // A counter sale (spec 088): the money in the till, due from the
        // card's bank or in the bank by transfer (spec 178, A47), the revenue
        // and its VAT; reversed, the other way. A session closed over or short
        // posts the difference once against the count accounts (A46).
        ("counter.cash", counter("100")),
        ("counter.card", counter("108")),
        ("counter.transfer", counter("102")),
        ("counter.cash_back", counter_back("100")),
        ("counter.card_back", counter_back("108")),
        ("counter.transfer_back", counter_back("102")),
        (
            "counter.over",
            vec![
                ("debit", "gross", "100", false),
                ("credit", "gross", "397", false),
            ],
        ),
        (
            "counter.short",
            vec![
                ("debit", "gross", "197", false),
                ("credit", "gross", "100", false),
            ],
        ),
        // A service job's parts (spec 090): what the customer is charged for
        // is the cost of what was sold; what they are not, under warranty,
        // is the business's own expense. Put back, the other way.
        (
            "service.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "service.cost_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        (
            "service.warranty",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "service.warranty_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "770", false),
            ],
        ),
        // Goods made (spec 092): their components leave 153 and come back on
        // the goods, so only what the operations added is an entry, into
        // stock against the costs it is provided from (the previous
        // system's pair).
        (
            "production.conversion",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "373", false),
            ],
        ),
        // Taking the goods apart (spec 178, C22): the operations' cost goes
        // back, the reverse of the pair above. The components' moves carry
        // no value of their own.
        (
            "production.conversion_back",
            vec![
                ("debit", "gross", "373", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // A repair's spare parts (spec 094), as a service job's: charged, the
        // cost of what was sold; under warranty, the business's own expense.
        (
            "repair.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "repair.cost_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        (
            "repair.warranty",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "repair.warranty_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "770", false),
            ],
        ),
        // An expense claim (spec 113), one entry a category: its net to the
        // category's own account (`*`), its VAT to deduct, owed to the
        // person; paid, what was owed against the account it was paid from.
        (
            "expense.claim",
            vec![
                ("debit", "net", OWN_ACCOUNT, false),
                ("debit", "vat", "191", false),
                ("credit", "gross", "335", false),
            ],
        ),
        (
            "expense.paid",
            vec![
                ("debit", "gross", "335", false),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        // A fixed asset's month of depreciation (spec 114): its category's
        // expense account against its accumulated depreciation.
        (
            "asset.depreciation",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "gross", OWN_CONTRA, false),
            ],
        ),
        // A subcontractor's fee for goods made from our components (spec
        // 117): onto the goods' worth, owed to the subcontractor.
        // TODO(spec 178 C27): withholding (tevkifat) on a subcontractor's
        // supplier bill stays out until the accountant says which account
        // it posts to. Do not add a withholding line.
        (
            "subcontract.fee",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // A dropship purchase (spec 178, C18): the supplier's invoice is the
        // cost of goods. The goods never entered the warehouse, so 153 is
        // not in this entry.
        (
            "dropship.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // A month's payroll closed (spec 130): what the wages cost, the
        // employer's share with them, against the net owed to the people, the
        // tax withheld and the social security owed. The accountant may move
        // the expense to 720 or 730 where the people make goods.
        (
            "payroll.closed",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "remainder", "335", false),
                ("credit", "vat", "360", false),
                ("credit", "other", "361", false),
            ],
        ),
        // Cash is 100, a transfer or a card is 102, a cheque given is 103
        // (never 101, which holds cheques received).
        ("supplier.payment.cash", to_supplier("100")),
        ("supplier.payment.transfer", to_supplier("102")),
        ("supplier.payment.card", to_supplier("102")),
        ("supplier.payment.cheque", to_supplier("103")),
        ("supplier.payment.other", to_supplier("100")),
        ("supplier.payment.cash_back", to_supplier_back("100")),
        ("supplier.payment.transfer_back", to_supplier_back("102")),
        ("supplier.payment.card_back", to_supplier_back("102")),
        ("supplier.payment.cheque_back", to_supplier_back("103")),
        ("supplier.payment.other_back", to_supplier_back("100")),
        // Company A pays company B's supplier from A's bank (spec 189). A
        // does not hold the supplier payable: 136 against A's own bank. B
        // pays the bill: 320 against the intercompany payable 336.
        (
            "intercompany.payment.out",
            vec![
                ("debit", "gross", "136", true),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        (
            "intercompany.payment.bill",
            vec![
                ("debit", "gross", "320", true),
                ("credit", "gross", "336", false),
            ],
        ),
        // Uninvoiced fulfilled orders recognise only net revenue or expense.
        // The temporary accounts reverse on the first day of the next period.
        (
            "accrual.sale",
            vec![
                ("debit", "net", "181", false),
                ("credit", "net", "600", false),
            ],
        ),
        (
            "accrual.purchase",
            vec![
                ("debit", "net", "153", false),
                ("credit", "net", "381", false),
            ],
        ),
    ]
}

/// Where a supplier return's rate gain and loss go until the owner says
/// otherwise.
const RATE_GAIN: &str = "646";
const RATE_LOSS: &str = "656";

/// What a profile line names to post to the document's own account (spec
/// 113): an expense's category's, or the bank it was paid from.
pub const OWN_ACCOUNT: &str = "*";

/// What a profile line names to post to the document's other own account
/// (spec 114): an asset category's accumulated depreciation.
pub const OWN_CONTRA: &str = "**";

/// Every document the ledger posts: what invoice issued, was paid and came
/// back, and what goods cost and were worth as they moved (spec 079).
pub(crate) async fn documents(ctx: &Ctx) -> Result<Vec<ToPost>> {
    let mut documents =
        xlarge_module_invoice::published::to_post(ctx.handle(), ctx.timezone()).await?;
    documents.extend(crate::intake::to_post(ctx).await?);
    Ok(documents)
}

/// Sown once: a profile already there is left as the owner set it.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let mut added = 0;
    for (key, lines) in defaults() {
        let mut response = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM type::record('posting_profile', $key)")
            .bind(("key", key.to_string()))
            .await
            .map_err(AppError::from)?;
        let there: Option<String> = response.take(0).map_err(AppError::from)?;
        if there.is_some() {
            continue;
        }
        let lines: Vec<serde_json::Value> = lines
            .into_iter()
            .map(|(side, amount, account, partner)| {
                serde_json::json!({ "side": side, "amount": amount, "account": account, "partner": partner })
            })
            .collect();
        handle
            .guarded("CREATE type::record('posting_profile', $key) SET lines = $lines;")
            .bind("key", key.to_string())
            .bind("lines", lines)
            .run()
            .await?;
        added += 1;
    }
    // A workspace that already had these five profiles keeps the account the
    // owner named on the partner line, and gains the withheld line with no
    // account. A profile that already has that line is left as it is.
    ensure_withholding_lines(handle).await?;
    ensure_return_rate_lines(handle).await?;
    Ok(added)
}

/// The profiles a sale or a return posts by. Each gains one withheld line.
const WITHHOLDING_PROFILES: [&str; 5] = [
    "sale.home",
    "sale.abroad",
    "return.invoice",
    "return.slip",
    "return.supplier",
];

/// Where a profile still posts the whole gross to the partner, name that
/// amount `owed` and add the withheld line, empty. One partner line, so the
/// counts the balance rule checks stay as they were.
async fn ensure_withholding_lines(handle: &Handle) -> Result<()> {
    for key in WITHHOLDING_PROFILES {
        let found = match profile(handle, key).await {
            Ok(found) => found,
            Err(_) => continue,
        };
        if found.lines.iter().any(|line| line.amount == "withheld") {
            continue;
        }
        let partners: Vec<&ProfileLine> = found
            .lines
            .iter()
            .filter(|line| line.partner && line.amount == "gross")
            .collect();
        let Some(partner) = partners.first().filter(|_| partners.len() == 1) else {
            continue;
        };
        let side = partner.side.clone();
        let mut lines: Vec<serde_json::Value> = found
            .lines
            .iter()
            .map(|line| {
                let amount = if line.partner && line.amount == "gross" {
                    "owed"
                } else {
                    line.amount.as_str()
                };
                serde_json::json!({
                    "side": line.side,
                    "amount": amount,
                    "account": line.account,
                    "partner": line.partner,
                })
            })
            .collect();
        lines.push(serde_json::json!({
            "side": side,
            "amount": "withheld",
            "account": "",
            "partner": false,
        }));
        rewrite_lines(handle, &found, lines).await?;
    }
    Ok(())
}

/// Where the supplier return still credits its stock account with the IADE's
/// whole net, name that amount `other`, what the goods took off the stock,
/// and add the lines of the rate's gain and loss. The accounts the owner named
/// stay, and so does every line's number.
async fn ensure_return_rate_lines(handle: &Handle) -> Result<()> {
    let found = profile(handle, "return.supplier").await?;
    let has = |amount: &str| found.lines.iter().any(|line| line.amount == amount);
    if has("gain") || has("loss") || !has("net") {
        return Ok(());
    }
    let mut lines: Vec<serde_json::Value> = found
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "side": line.side,
                "amount": if line.amount == "net" { "other" } else { line.amount.as_str() },
                "account": line.account,
                "partner": line.partner,
            })
        })
        .collect();
    for (side, amount, account) in [("credit", "gain", RATE_GAIN), ("debit", "loss", RATE_LOSS)] {
        lines.push(serde_json::json!({
            "side": side, "amount": amount, "account": account, "partner": false,
        }));
    }
    rewrite_lines(handle, &found, lines).await
}

/// A profile's lines replaced, if nobody changed it since it was read.
async fn rewrite_lines(
    handle: &Handle,
    found: &Profile,
    lines: Vec<serde_json::Value>,
) -> Result<()> {
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('posting_profile', $key) SET
                 lines = $lines, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("key", found.id.clone())
        .bind("lines", lines)
        .bind("version", found.version)
        .run()
        .await
        .map(|_| ())
}

const PROFILE_FIELDS: &str = "record::id(id) AS id, \
     array::map(lines, |$line, $at| { position: $at + 1, side: $line.side, amount: $line.amount, \
         account: $line.account, partner: $line.partner }) AS lines, version";

pub async fn profile(handle: &Handle, key: &str) -> Result<Profile> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROFILE_FIELDS} FROM type::record('posting_profile', $key)"
        ))
        .bind(("key", key.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Profile> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_profile").on_field("id"))
}

pub async fn profiles(handle: &Handle) -> Result<Vec<Profile>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROFILE_FIELDS} FROM posting_profile ORDER BY id"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One line's account changed: from then on, never for an entry already
/// written.
pub async fn update_profile(ctx: &Ctx, change: ProfileChange) -> Result<Profile> {
    let handle = ctx.handle();
    let found = profile(handle, &change.id).await?;
    if change
        .version
        .is_some_and(|version| version != found.version)
    {
        return Err(AppError::conflict("accounting.stale").on_field("version"));
    }
    let at = usize::try_from(change.position - 1)
        .ok()
        .filter(|at| *at < found.lines.len())
        .ok_or_else(|| AppError::new("accounting.no_such_line").on_field("position"))?;
    let account = ledger::by_code(handle, &change.account)
        .await?
        .ok_or_else(|| AppError::not_found("accounting.no_such_account").on_field("account"))?;
    if account.archived {
        return Err(AppError::new("accounting.account_archived")
            .with("code", &account.code)
            .on_field("account"));
    }
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('posting_profile', $key) SET
                 lines[$at].account = $account, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("key", found.id.clone())
        .bind("at", at)
        .bind("account", account.code)
        .bind("version", found.version)
        .run()
        .await?;
    profile(handle, &found.id).await
}

#[derive(Deserialize, SurrealValue)]
pub(crate) struct Posted {
    pub id: String,
    pub gross: Decimal,
}

/// What the document's `other` part has beyond its net: what a supplier return
/// lost by the rate. Nought for every document whose part is inside its net.
fn loss(document: &ToPost) -> Decimal {
    (document.other - document.net).max(Decimal::ZERO)
}

impl Posted {
    /// Whether the entry still says what the document comes to. A loss is a
    /// debit of its own beside the gross. An entry written before the profile
    /// had a line for it stands as it was written, so it is right without.
    pub(crate) fn says(&self, document: &ToPost) -> bool {
        self.gross == document.gross || self.gross == document.gross + loss(document)
    }
}

/// The entry that stands for a document now: posted from it and not reversed.
pub(crate) async fn standing(handle: &Handle, document: &str) -> Result<Option<Posted>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, math::sum(lines.debit) AS gross FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'{READ_AND}
               AND {{ LET $entry = $this.id;
                   (SELECT VALUE id FROM journal_entry WHERE reverses = $entry
                     AND (ledger ?? 'VUK') = 'VUK'{READ_AND})[0] = NONE }}
             ORDER BY id LIMIT 1"
        ))
        .bind(("document", document.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Posted> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn times_posted(handle: &Handle, document: &str) -> Result<usize> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT count() AS n FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'{READ_AND} GROUP ALL"
        ))
        .bind(("document", document.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(counted.and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}

#[derive(Deserialize, SurrealValue)]
struct Chart {
    id: String,
    code: String,
    kind: String,
    archived: bool,
}

/// Which journal a document's posting belongs to. The profile is the document
/// kind (`sale.home`, `receipt.stock`, `payment.cash`). A kind the books do
/// not name stays on the general journal, with the entries written by hand.
pub(crate) fn journal_of(profile: &str) -> &'static str {
    const CASH: &[&str] = &[
        "payment.cash",
        "payment.other",
        "supplier.payment.cash",
        "supplier.payment.other",
        "supplier.payment.cash_back",
        "supplier.payment.other_back",
        "counter.cash",
        "counter.cash_back",
        "counter.over",
        "counter.short",
    ];
    const BANK: &[&str] = &[
        "payment.transfer",
        "payment.card",
        "payment.cheque",
        "supplier.payment.transfer",
        "supplier.payment.card",
        "supplier.payment.cheque",
        "supplier.payment.transfer_back",
        "supplier.payment.card_back",
        "supplier.payment.cheque_back",
        "counter.card",
        "counter.card_back",
        "counter.transfer",
        "counter.transfer_back",
        "fx.gain",
        "fx.loss",
        "expense.paid",
        "intercompany.payment.out",
    ];
    const PURCHASE: &[&str] = &[
        "return.supplier",
        "receipt.stock",
        "supplier.vat",
        "supplier.dearer",
        "supplier.cheaper",
        "supplier.debit",
        "subcontract.fee",
        "dropship.cost",
        "intercompany.payment.bill",
    ];
    if CASH.contains(&profile) {
        return "cash";
    }
    if BANK.contains(&profile) {
        return "bank";
    }
    if PURCHASE.contains(&profile) {
        return "purchase";
    }
    if profile.starts_with("sale.")
        || profile.starts_with("credit.price")
        || profile.starts_with("debit.note")
        || profile == "return.invoice"
        || profile == "return.slip"
    {
        return "sales";
    }
    "general"
}

/// One run: everything to post posted once, everything undone reversed.
pub async fn run(ctx: &Ctx) -> Result<Ran> {
    let handle = ctx.handle();
    let by = "posting";
    let today = ctx.today().to_string();
    crate::intake::collect_pending(ctx).await?;
    let documents = documents(ctx).await?;
    let profiles: HashMap<String, Profile> = profiles(handle)
        .await?
        .into_iter()
        .map(|found| (found.id.clone(), found))
        .collect();
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, kind, archived FROM account")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Chart> = response.take(0).map_err(AppError::from)?;
    let chart: HashMap<String, Chart> = rows
        .into_iter()
        .map(|account| (account.code.clone(), account))
        .collect();
    let sides: Vec<crate::analytic::LedgerSide> = chart
        .values()
        .map(|account| crate::analytic::LedgerSide {
            id: account.id.clone(),
            code: account.code.clone(),
            kind: account.kind.clone(),
        })
        .collect();
    let places = crate::intake::places(ctx).await?;
    let mut ran = Ran::default();
    for document in documents {
        let standing = standing(handle, &document.document).await?;
        let wanted = document.live && document.gross > Decimal::ZERO;
        if let Some(posted) = &standing {
            if wanted && posted.says(&document) {
                continue;
            }
            // Undone, or its amount moved: what stands is reversed — on the
            // day it was undone, or today when it moved.
            let day = match (&document.undone_on, wanted) {
                (Some(day), false) => day.clone(),
                _ => today.clone(),
            };
            if ledger::closed(handle, &day[..7]).await? {
                ran.waiting += 1;
                continue;
            }
            ledger::reverse_entry(handle, by, &posted.id, &day, None).await?;
            ran.reversed += 1;
        }
        if !wanted {
            continue;
        }
        if ledger::closed(handle, &document.day[..7]).await? {
            ran.waiting += 1;
            continue;
        }
        let Some(profile) = profiles.get(&document.profile) else {
            ran.refused.push(Refused {
                document: document.document.clone(),
                reference: document.reference.clone(),
                code: "accounting.no_such_profile".into(),
                account: document.profile.clone(),
            });
            continue;
        };
        let mut lines = Vec::new();
        let mut refusal = None;
        // A fiscal position replaces the profile's accounts for this partner
        // (spec 178). The profile stays what the document is; only the code changes.
        let account_maps =
            xlarge_module_invoice::published::account_maps(handle, &document.partner)
                .await?
                .into_iter()
                .collect::<HashMap<_, _>>();
        for line in &profile.lines {
            let amount = match line.amount.as_str() {
                "net" => document.net,
                "vat" => document.vat,
                "other" => document.other,
                "remainder" => document.net - document.other,
                "gain" => (document.net - document.other).max(Decimal::ZERO),
                "loss" => loss(&document),
                "owed" => document.gross - document.withheld,
                "withheld" => document.withheld,
                // A provider's fee is not an amount of this document (spec 185).
                "fee" => Decimal::ZERO,
                _ => document.gross,
            };
            if amount.is_zero() {
                continue;
            }
            // The withheld line ships with no account. A nought amount was
            // skipped above, so a document that withholds nothing still posts.
            if line.account.is_empty() && line.amount == "withheld" {
                refusal = Some(Refused {
                    document: document.document.clone(),
                    reference: document.reference.clone(),
                    code: "accounting.withholding_account_missing".into(),
                    account: String::new(),
                });
                break;
            }
            // `*` is the document's own account: an expense's category's,
            // or the bank it was paid from (spec 113).
            let code = match line.account.as_str() {
                OWN_ACCOUNT => document.account.clone().unwrap_or_default(),
                OWN_CONTRA => document.contra.clone().unwrap_or_default(),
                _ => line.account.clone(),
            };
            let code = account_maps.get(&code).cloned().unwrap_or(code);
            match chart.get(&code) {
                Some(account) if !account.archived => lines.push(DraftLine {
                    account: account.id.clone(),
                    partner: line.partner.then(|| document.partner.clone()),
                    debit: if line.side == "debit" {
                        amount
                    } else {
                        Decimal::ZERO
                    },
                    credit: if line.side == "credit" {
                        amount
                    } else {
                        Decimal::ZERO
                    },
                    note: None,
                    analytic: Vec::new(),
                }),
                found => {
                    refusal = Some(Refused {
                        document: document.document.clone(),
                        reference: document.reference.clone(),
                        code: if found.is_some() {
                            "accounting.account_archived".into()
                        } else {
                            "accounting.profile_account_missing".into()
                        },
                        account: code.clone(),
                    });
                    break;
                }
            }
        }
        if let Some(refusal) = refusal {
            ran.refused.push(refusal);
            continue;
        }
        crate::analytic::carry(handle, &document.document, places, &sides, &mut lines).await?;
        let n = times_posted(handle, &document.document).await? + 1;
        let written = ledger::write(
            handle,
            by,
            Draft {
                day: document.day.clone(),
                // The document's own reference. The profile id (`sale.home`) is
                // a code the profile screen names; writing the code here put
                // it on the journal as text.
                description: document.reference.clone(),
                source: "posting",
                posting: Some(format!("{}#{n}", document.document)),
                reverses: None,
                document: Some(document.document.clone()),
                journal: journal_of(&document.profile).into(),
                company: document.company.clone(),
                lines,
            },
        )
        .await;
        match written {
            Ok(_) => ran.posted += 1,
            Err(err)
                if err.code == "db.duplicate"
                    && crate::posting::standing(handle, &document.document)
                        .await?
                        .is_some() => {}
            Err(err) => return Err(err),
        }
    }
    Ok(ran)
}

#[cfg(test)]
mod journals {
    use super::{defaults, journal_of};

    fn books(kind: &str) -> &'static str {
        match kind {
            "receipt.stock"
            | "supplier.vat"
            | "supplier.dearer"
            | "supplier.cheaper"
            | "supplier.debit"
            | "subcontract.fee"
            | "dropship.cost"
            | "intercompany.payment.bill" => "purchase",
            "counter.cash"
            | "counter.cash_back"
            | "counter.over"
            | "counter.short"
            | "supplier.payment.cash"
            | "supplier.payment.other"
            | "supplier.payment.cash_back"
            | "supplier.payment.other_back" => "cash",
            "counter.card"
            | "counter.card_back"
            | "counter.transfer"
            | "counter.transfer_back"
            | "expense.paid"
            | "supplier.payment.transfer"
            | "supplier.payment.card"
            | "supplier.payment.cheque"
            | "supplier.payment.transfer_back"
            | "supplier.payment.card_back"
            | "supplier.payment.cheque_back"
            | "intercompany.payment.out" => "bank",
            _ => "general",
        }
    }

    #[test]
    fn every_posting_profile_kind_has_a_label() {
        for (kind, _) in defaults() {
            let code = format!("accounting.profile.{kind}");
            for language in xlarge_platform::i18n::LANGUAGES {
                let label =
                    xlarge_platform::i18n::say_from(crate::dictionary, language, &code, &[]);
                assert!(
                    !label.trim().is_empty() && label != code,
                    "{language} has no label for {code}"
                );
            }
        }
    }

    #[test]
    fn every_books_kind_chooses_its_journal() {
        for kind in xlarge_platform::books::kind::ALL {
            assert_eq!(journal_of(kind), books(kind), "{kind}");
        }
    }

    #[test]
    fn an_invoice_a_payment_and_a_note_choose_theirs() {
        for profile in [
            "sale.home",
            "sale.abroad",
            "sale.rounding.up",
            "sale.rounding.down",
            "credit.price",
            "credit.price.abroad",
            "debit.note",
            "debit.note.abroad",
            "return.invoice",
            "return.slip",
        ] {
            assert_eq!(journal_of(profile), "sales", "{profile}");
        }
        assert_eq!(journal_of("payment.cash"), "cash");
        assert_eq!(journal_of("payment.other"), "cash");
        assert_eq!(journal_of("payment.transfer"), "bank");
        assert_eq!(journal_of("payment.card"), "bank");
        assert_eq!(journal_of("payment.cheque"), "bank");
        assert_eq!(journal_of("fx.gain"), "bank");
        assert_eq!(journal_of("fx.loss"), "bank");
        assert_eq!(journal_of("return.supplier"), "purchase");
        assert_eq!(journal_of("expense.claim"), "general");
        assert_eq!(journal_of("delivery.cost"), "general");
        assert_eq!(journal_of("payroll.closed"), "general");
    }
}
