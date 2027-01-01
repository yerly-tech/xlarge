//! The workspace's credit wallet (spec 192, the `iap` row).
//!
//! An outside service is never called on a wallet that cannot pay for it. One
//! credit names one call: an SMS, an enrichment, one mined lead, one reveal.
//! The wallet is a whole number of credits; every move is a ledger row, and
//! the balance may not go below nought.
//!
//! A purchase is paid through the payment engine in whole kurus. The wallet
//! tables live here because both `crm` and `communication` already point at
//! partners, and neither may reach into the other just to count a call.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

/// What one call costs, in credits.
pub const SM_SMS: i64 = 1;
pub const ENRICHMENT: i64 = 5;
pub const MINING: i64 = 10;
pub const REVEAL: i64 = 5;

/// The services that may spend a credit. Nothing else names a ledger row.
pub const KINDS: [&str; 4] = ["sms", "enrichment", "mining", "reveal"];

/// A package the owner can buy. The price is whole kurus.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub credits: i64,
    pub amount_kurus: i64,
    pub currency: &'static str,
}

pub const PACKAGES: [Package; 3] = [
    Package {
        credits: 100,
        amount_kurus: 10_000,
        currency: "TRY",
    },
    Package {
        credits: 500,
        amount_kurus: 45_000,
        currency: "TRY",
    },
    Package {
        credits: 1_000,
        amount_kurus: 80_000,
        currency: "TRY",
    },
];

/// The wallet as a screen reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Wallet {
    #[serde(rename = "balance")]
    pub left: i64,
    pub version: i64,
}

/// One move in the ledger.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub credits: i64,
    #[serde(rename = "balanceAfter")]
    pub left_after: i64,
    pub reference: Option<String>,
    pub note: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// A purchase waiting on its payment, or paid.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Purchase {
    pub id: String,
    pub credits: i64,
    pub amount_kurus: i64,
    pub currency: String,
    pub state: String,
    pub transaction: Option<String>,
    pub version: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct WalletRow {
    left: i64,
    version: i64,
}

const ENTRY_FIELDS: &str = "record::id(id) AS id, kind, credits, left_after, reference, \
     note, at";
const PURCHASE_FIELDS: &str = "record::id(id) AS id, credits, amount_kurus, currency, state, \
     transaction, version";

/// The wallet. A workspace that never bought a credit reads nought.
pub async fn wallet(handle: &Handle) -> Result<Wallet> {
    let mut response = handle
        .conn()
        .query("SELECT left, version FROM ONLY type::record('credit_wallet', 'the')")
        .await
        .map_err(AppError::from)?;
    let row: Option<WalletRow> = response.take(0).map_err(AppError::from)?;
    Ok(row
        .map(|row| Wallet {
            left: row.left,
            version: row.version,
        })
        .unwrap_or(Wallet {
            left: 0,
            version: 0,
        }))
}

/// What the ledger screen shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    #[serde(rename = "balance")]
    pub left: i64,
    pub version: i64,
    pub entries: Vec<Entry>,
    pub purchases: Vec<Purchase>,
    pub packages: Vec<Package>,
    pub costs: Vec<Cost>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub kind: String,
    pub credits: i64,
}

pub async fn shown(handle: &Handle) -> Result<Shown> {
    let wallet = wallet(handle).await?;
    let costs = KINDS
        .into_iter()
        .map(|kind| Cost {
            kind: kind.to_string(),
            credits: cost_of(kind).unwrap_or(0),
        })
        .collect();
    Ok(Shown {
        left: wallet.left,
        version: wallet.version,
        entries: entries(handle).await?,
        purchases: purchases(handle).await?,
        packages: PACKAGES.to_vec(),
        costs,
    })
}

/// Every move, newest first.
pub async fn entries(handle: &Handle) -> Result<Vec<Entry>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ENTRY_FIELDS} FROM credit_entry ORDER BY at DESC LIMIT 500"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Every purchase, newest first.
pub async fn purchases(handle: &Handle) -> Result<Vec<Purchase>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PURCHASE_FIELDS} FROM credit_purchase ORDER BY created_at DESC LIMIT 100"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Those of `ids` whose credits are not given yet.
pub async fn purchases_waiting(handle: &Handle, ids: Vec<String>) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM credit_purchase
             WHERE state = 'pending' AND record::id(id) IN $ids",
        )
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What one kind of call costs.
pub fn cost_of(kind: &str) -> Result<i64> {
    match kind.trim() {
        "sms" => Ok(SM_SMS),
        "enrichment" => Ok(ENRICHMENT),
        "mining" => Ok(MINING),
        "reveal" => Ok(REVEAL),
        _ => Err(AppError::new("partners.credits_unknown").on_field("kind")),
    }
}

/// Add credits and keep the row that says why.
pub async fn top_up(
    handle: &Handle,
    credits: i64,
    reference: Option<String>,
    note: Option<String>,
) -> Result<Wallet> {
    if credits <= 0 {
        return Err(AppError::new("partners.credits_amount").on_field("credits"));
    }
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM credit_wallet LIMIT 1) = 0 {
                 CREATE type::record('credit_wallet', 'the') SET left = 0, version = 1;
             };
             LET $previous_balance = (SELECT VALUE left FROM ONLY type::record('credit_wallet', 'the'));
             UPDATE type::record('credit_wallet', 'the') SET
                 left = left + $credits, version = version + 1;
             CREATE credit_entry SET
                 kind = $kind, credits = $credits, left_after = $previous_balance + $credits,
                 reference = $reference, note = $note;",
        )
        .bind("credits", credits)
        .bind("kind", "purchase")
        .bind("reference", reference.unwrap_or_default())
        .bind("note", note.unwrap_or_default())
        .run()
        .await?;
    wallet(handle).await
}

/// Give credits back after a call that was paid for and then did not land.
/// `refund` is already a ledger kind. Nothing outside this module writes one.
pub(crate) async fn refund(
    handle: &Handle,
    credits: i64,
    reference: Option<&str>,
) -> Result<Wallet> {
    if credits <= 0 {
        return Err(AppError::new("partners.credits_amount").on_field("credits"));
    }
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM credit_wallet LIMIT 1) = 0 {
                 CREATE type::record('credit_wallet', 'the') SET left = 0, version = 1;
             };
             LET $previous_balance = (SELECT VALUE left FROM ONLY type::record('credit_wallet', 'the'));
             UPDATE type::record('credit_wallet', 'the') SET
                 left = left + $credits, version = version + 1;
             CREATE credit_entry SET
                 kind = 'refund', credits = $credits, left_after = $previous_balance + $credits,
                 reference = $reference;",
        )
        .bind("credits", credits)
        .bind("reference", reference.unwrap_or_default())
        .run()
        .await?;
    wallet(handle).await
}

/// Spend one call's worth. An empty wallet refuses before anything is called.
pub async fn charge(handle: &Handle, kind: &str, reference: Option<&str>) -> Result<()> {
    let credits = cost_of(kind)?;
    spend(handle, kind, credits, reference).await
}

/// Spend `credits` for `kind`. A wallet below that keeps its balance and
/// answers `partners.credits_empty`.
pub async fn spend(
    handle: &Handle,
    kind: &str,
    credits: i64,
    reference: Option<&str>,
) -> Result<()> {
    spend_in(handle.guarded(""), kind, credits, reference)?
        .run()
        .await?;
    Ok(())
}

/// Spend a call's credits in the transaction that records the call as paid.
pub fn charge_in<'a>(write: Guarded<'a>, kind: &str, reference: &str) -> Result<Guarded<'a>> {
    spend_in(write, kind, cost_of(kind)?, Some(reference))
}

fn spend_in<'a>(
    write: Guarded<'a>,
    kind: &str,
    credits: i64,
    reference: Option<&str>,
) -> Result<Guarded<'a>> {
    // Credits are bought with money: spending them is spending it.
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    let kind = KINDS
        .into_iter()
        .find(|known| *known == kind.trim())
        .ok_or_else(|| AppError::new("partners.credits_unknown").on_field("kind"))?;
    if credits <= 0 {
        return Err(AppError::new("partners.credits_amount").on_field("credits"));
    }
    Ok(write.and(
            "IF array::len(SELECT VALUE id FROM credit_wallet LIMIT 1) = 0 {
                 CREATE type::record('credit_wallet', 'the') SET left = 0, version = 1;
             };
             LET $previous_balance = (SELECT VALUE left FROM ONLY type::record('credit_wallet', 'the'));
             IF $previous_balance < $credits {
                 THROW '{\"code\":\"partners.credits_empty\",\"field\":\"credits\"}'
             };
             UPDATE type::record('credit_wallet', 'the') SET
                 left = left - $credits, version = version + 1;
             CREATE credit_entry SET
                 kind = $kind, credits = -$credits, left_after = $previous_balance - $credits,
                 reference = $reference;",
        )
        .bind("credits", credits)
        .bind("kind", kind)
        .bind("reference", reference.unwrap_or_default()))
}

/// A purchase waiting on the payment engine. The transaction is filled after
/// the engine opened one.
pub async fn open_purchase(
    handle: &Handle,
    credits: i64,
    amount_kurus: i64,
    currency: &str,
) -> Result<Purchase> {
    if credits <= 0 || amount_kurus <= 0 {
        return Err(AppError::new("partners.credits_amount").on_field("credits"));
    }
    let currency = currency.trim().to_ascii_uppercase();
    if currency.len() != 3 {
        return Err(AppError::new("partners.credits_amount").on_field("currency"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('credit_purchase', $id) SET
                 credits = $credits, amount_kurus = $amount, currency = $currency,
                 state = 'pending'",
        )
        .bind("id", id.clone())
        .bind("credits", credits)
        .bind("amount", amount_kurus)
        .bind("currency", currency)
        .run()
        .await?;
    purchase(handle, &id).await
}

/// Remember which payment transaction pays for a purchase.
pub async fn attach_payment(handle: &Handle, id: &str, transaction: &str) -> Result<Purchase> {
    let id = id.trim();
    if id.is_empty() || transaction.trim().is_empty() {
        return Err(AppError::new("partners.credits_amount").on_field("id"));
    }
    handle
        .guarded(
            "UPDATE type::record('credit_purchase', $id) SET
                 transaction = $transaction, version = version + 1;",
        )
        .bind("id", id.to_string())
        .bind("transaction", transaction.trim().to_string())
        .run()
        .await?;
    purchase(handle, id).await
}

/// The payment engine finished: pay the credits once. The credits are added
/// only in the same statement that moves `pending` to `paid`, so a second
/// finish — and one that retries after the first has committed — adds nothing.
pub async fn settle_purchase(handle: &Handle, id: &str) -> Result<Purchase> {
    settle_purchase_checked(handle, id, std::convert::identity).await
}

/// The payment engine supplies a condition for the same wallet transaction.
pub async fn settle_purchase_checked<'a>(
    handle: &'a Handle,
    id: &str,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<Purchase> {
    let id = id.trim();
    let row = purchase(handle, id).await?;
    if row.state != "pending" {
        return Ok(row);
    }
    let credits = row.credits;
    let reference = format!("purchase:{id}");
    let write = handle
        .guarded(
            "LET $changed = (UPDATE type::record('credit_purchase', $id)
                 SET state = 'paid', version = version + 1
                 WHERE state = 'pending' RETURN VALUE id);
             IF array::len($changed) > 0 {
                 IF array::len(SELECT VALUE id FROM credit_wallet LIMIT 1) = 0 {
                     CREATE type::record('credit_wallet', 'the') SET left = 0, version = 1;
                 };
                 LET $previous_balance = (SELECT VALUE left FROM ONLY type::record('credit_wallet', 'the'));
                 UPDATE type::record('credit_wallet', 'the') SET
                     left = left + $credits, version = version + 1;
                 CREATE credit_entry SET
                     kind = 'purchase', credits = $credits, left_after = $previous_balance + $credits,
                     reference = $reference;
             };",
        )
        .bind("id", id.to_string())
        .bind("credits", credits)
        .bind("reference", reference);
    check(write).run().await?;
    purchase(handle, id).await
}

/// Cancel a purchase whose payment failed. A paid one stays paid.
pub async fn cancel_purchase(handle: &Handle, id: &str) -> Result<Purchase> {
    handle
        .guarded(
            "UPDATE type::record('credit_purchase', $id) SET state = 'cancelled',
                 version = version + 1 WHERE state = 'pending';",
        )
        .bind("id", id.trim().to_string())
        .run()
        .await?;
    purchase(handle, id).await
}

pub async fn purchase(handle: &Handle, id: &str) -> Result<Purchase> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PURCHASE_FIELDS} FROM ONLY type::record('credit_purchase', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Purchase> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("partners.credits_unknown").on_field("id"))
}

/// Used in the seller's preview and again under the payment version guard.
/// Only the purchase this transaction paid for may affect the decision.
pub const REFUND_USAGE: &str = "IF document_kind = 'credit' {
    LET $purchase = type::record('credit_purchase', $this.document_id);
    IF $purchase.transaction = record::id($this.id) AND $purchase.state = 'paid' {
        IF $purchase.unused < $purchase.credits { 'spent' } ELSE { 'unused' }
    } ELSE { NONE }
} ELSE { NONE }";

/// The caller binds the original payment id and selects its returned purchase
/// into $returned_purchase. The state guard makes subsequent refunds harmless.
pub fn return_purchase(write: Guarded<'_>) -> Guarded<'_> {
    write.and(
        "IF $returned_purchase != NONE {
        UPDATE type::record('credit_purchase', $returned_purchase)
        SET state = 'refunded', version += 1 WHERE transaction = $id AND state = 'paid';
    }",
    )
}
