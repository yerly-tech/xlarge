//! What a caller sends and what comes back.
//!
//! JSON is camel case and a column is not, so every type here renames; the
//! database is read by the Rust names and the wire is written camel case, and
//! `SurrealValue` is not serde, so the two do not collide.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// Where something is.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub id: String,
    pub code: String,
    /// The folded code the list is ordered by. Not on the wire — a caller reads
    /// `code` — but a cursor has to be the value the database sorted by, and
    /// folding it a second time in Rust is a different answer for a Turkish
    /// code.
    #[serde(skip_serializing)]
    pub code_key: String,
    pub name: String,
    /// `internal`, `supplier`, `customer`, `scrap` or `production`.
    ///
    /// What the rules do turns on this and on nothing a caller sends: a place
    /// that is not internal is the other side of a move, so a negative balance
    /// there is a count of everything that ever came from it rather than a
    /// shortage.
    pub kind: String,
    /// Whether what arrives here is issued to work, and so may not be expired.
    pub issues_to_work: bool,
    pub archived: bool,
    pub version: i64,
    /// The place it is inside. One place names it by code. The places list
    /// names it by id, so a row nests under the place already on the page.
    pub parent: Option<String>,
    /// Its codes from the outermost place in, `STOCK / A / 3`.
    pub path: String,
    /// What a route reads (spec 181). `kind` still decides the ledger.
    /// `inventory` is an inventory loss; `view` holds no stock.
    pub usage: String,
    /// The warehouse this place belongs to, by its code. Absent until the
    /// place is attached.
    pub warehouse: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewLocation {
    pub code: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub issues_to_work: bool,
    /// The code of the internal place it is inside (spec 016).
    #[serde(default)]
    pub parent: Option<String>,
}

/// A place renamed or moved inside another; absent keeps, `null` takes it out.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocationChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub parent: Option<Option<String>>,
}

/// One batch of one product.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Lot {
    pub id: String,
    /// The product's own id, so a caller reading a lot knows what it is of.
    pub product: String,
    pub code: String,
    /// The folded code the unique index and the list's order are built on.
    #[serde(skip_serializing)]
    pub code_key: String,
    /// A calendar day, `2026-01-15`.
    pub produced_on: Option<String>,
    /// A calendar day, `2026-01-15`.
    pub expires_on: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewLot {
    /// The product's SKU, not its id: a caller reading a delivery note has the
    /// SKU in front of them and an id is a thing to look up.
    pub sku: String,
    pub code: String,
    #[serde(default)]
    /// A calendar day, `2026-01-15`.
    pub produced_on: Option<String>,
    #[serde(default)]
    /// A calendar day, `2026-01-15`.
    pub expires_on: Option<String>,
}

/// What a lot is, right now, for whoever is about to use it.
///
/// Its own type because it is read inside somebody else's transaction — the
/// laboratory attaching a lot to a result asks this before it writes — and a
/// caller needs the date as well as the verdict, so that a refusal can say when
/// rather than only no.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LotStatus {
    pub id: String,
    pub code: String,
    /// `usable` or `expired`.
    pub status: String,
    /// A calendar day, `2026-01-15`.
    pub expires_on: Option<String>,
    /// The product it is a batch of, by id.
    #[serde(default)]
    pub product: String,
}

/// One signed line of the ledger.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Move {
    pub id: String,
    pub product: String,
    /// The product's code. The place on this line is already a code rather than
    /// an id, for the reason every code in this module is one — it is what is
    /// printed on the thing — and the product was the one field that was not.
    pub sku: String,
    /// The variant this line shelves, when it is a size and not the product's
    /// own default. None is that default: the shelf issues already count
    /// (spec 187).
    #[serde(default)]
    pub variant: Option<String>,
    pub lot: Option<String>,
    /// The batch's code, for the same reason as `sku`: a person typed it off a
    /// label, and an answer that gave back only the id could not be checked
    /// against what they typed.
    pub lot_code: Option<String>,
    pub location: String,
    /// Into this place is positive, out of it is negative.
    pub qty: Decimal,
    /// What was paid, net of VAT, and only on a receipt. A **value**, never a
    /// unit cost: ADR 0019.
    pub value: Option<Decimal>,
    pub reason: String,
    pub reference: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// What a person is moving, and from where to where.
///
/// One type for every reason, because a receipt, an issue and a transfer are
/// the same two lines with different places at the ends — and writing three
/// types would be three places to forget the guard.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Moving {
    pub sku: String,
    /// The batch's **code**, as the supplier wrote it, not its id: a person
    /// entering a delivery note has the batch number in front of them. Required
    /// where the product is kept in batches, refused where it is not — and that
    /// refusal comes from the database, not from here.
    #[serde(default)]
    pub lot: Option<String>,
    /// Where it comes from and where it goes. Both are location codes.
    pub from: String,
    pub to: String,
    pub qty: Decimal,
    /// The unit `qty` was counted in, when it is not the product's own: two
    /// TON of a product kept in KG, or litres of one that says how much a litre
    /// weighs. Converted before the move is written, so the ledger is always in
    /// the product's own unit. Absent means the product's own.
    #[serde(default)]
    pub unit: Option<String>,
    /// What was paid for what arrived, net of VAT. Only meaningful when the
    /// stock is coming from outside.
    #[serde(default)]
    pub value: Option<Decimal>,
    #[serde(default)]
    pub reference: Option<String>,
}

/// What is where.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OnHand {
    /// Where the row sits in the list: its product, lot and place, which is
    /// what the list pages by. Not a thing to show anybody.
    pub key: String,
    pub product: String,
    pub sku: String,
    pub lot: Option<String>,
    pub lot_code: Option<String>,
    /// The batch's last day, when it has one (spec 016).
    pub expires_on: Option<String>,
    pub location: String,
    /// The place's path, `STOCK / A / 3` (spec 016).
    pub place: String,
    pub qty: Decimal,
}

/// What happened to a batch.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LotEvent {
    pub id: String,
    pub lot: String,
    pub what: String,
    pub note: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
    /// Who recorded it, by e-mail, because a person reading a lot's history
    /// wants a name and not an id.
    pub by: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewLotEvent {
    pub lot: String,
    pub what: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// What a product's stock has cost, derived.
///
/// Nothing here is stored. The average is the total value of everything
/// received divided by the total quantity received — which is the previous
/// system's own formula, computed rather than kept in a column it could never
/// correct (ADR 0019).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub product: String,
    pub sku: String,
    /// Absent when nothing priced has ever been received: a product with no
    /// purchases has no average, which is a different answer from zero.
    pub average: Option<Decimal>,
    pub received_qty: Decimal,
    pub received_value: Decimal,
    /// The moving weighted average the books use (spec 079).
    pub moving: Option<Decimal>,
    /// What the current company holds of it now, and what that is worth at the
    /// moving average.
    pub on_hand_qty: Decimal,
    pub on_hand_value: Decimal,
    /// How much of it went onto a shelf with no price to put it in at.
    pub unvalued: Decimal,
}

/// One thing a scanned code turned out to be.
///
/// A person points a scanner at a label and does not know what kind of label it
/// is: a product's barcode, its SKU, or a supplier's batch number. So the
/// answer is a list of what matched, each saying which — and it is a list
/// rather than one row because a lot code is unique **per product**, so one
/// batch number can belong to two products and refusing to say so would be
/// hiding half the answer.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ScanHit {
    /// `lot` or `product`.
    pub what: String,
    pub id: String,
    /// The code as it is written on the record, not as it was typed.
    pub code: String,
    pub product: String,
    pub sku: String,
    pub product_name: String,
    /// Only on a lot, and only when it has one — or, on a product a GS1 code
    /// found, the expiry that code carried (spec 178).
    /// A calendar day, `2026-01-15`.
    pub expires_on: Option<String>,
    /// The lot a GS1 code carried. Empty when the scan was a plain code.
    #[serde(default)]
    pub scanned_lot: Option<String>,
    /// The serial a GS1 code carried.
    #[serde(default)]
    pub scanned_serial: Option<String>,
    /// How much of it the internal shelves hold (spec 016): the batch's, or
    /// the product's over all its batches.
    #[serde(default)]
    pub on_hand: Decimal,
}

/// Whether one product is kept in batches: asked for by its SKU.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepingBySerial {
    pub sku: String,
    pub serials: bool,
}

/// Whether one product is kept by serial number, as it now stands.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Serials {
    pub sku: String,
    pub serials: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepingInBatches {
    pub sku: String,
    pub batches: bool,
}

/// Whether one product is kept in batches, as it now stands.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Batches {
    pub sku: String,
    pub batches: bool,
}

/// The rate a value in another currency was turned into the workspace's at
/// (spec 019): the currency, the rate and the day it was the rate on.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateUsed {
    pub currency: String,
    pub rate: Decimal,
    pub day: String,
}

/// Goods arriving from a supplier (spec 019): onto a shelf, into the
/// supplier's batch with its days when the product is kept in batches, counted
/// in the unit they were ordered in, with what was paid for them in the
/// workspace's currency without VAT.
#[derive(Debug, Clone)]
pub struct Receiving {
    pub sku: String,
    pub lot: Option<String>,
    pub produced_on: Option<String>,
    pub expires_on: Option<String>,
    /// The shelf's code.
    pub to: String,
    pub qty: Decimal,
    /// The unit it was ordered in, by its code.
    pub unit: Option<String>,
    pub value: Decimal,
    pub reference: String,
    pub rate: Option<RateUsed>,
    /// The variant the purchase line names, by its id; none is the product's
    /// own default (spec 187). Stored as no variant when it is the default.
    pub variant: Option<String>,
}

/// Goods going back to the supplier they came from, as purchase sends them
/// (spec 025): off the shelf they were put on, of the batch they arrived in.
#[derive(Debug, Clone)]
pub struct SendingBack {
    pub sku: String,
    pub lot: Option<String>,
    /// The shelf's code.
    pub from: String,
    pub qty: Decimal,
    /// The unit it was ordered in, by its code.
    pub unit: Option<String>,
    /// What the supplier's return invoice takes off the stock account.
    pub value: Decimal,
    /// The variant the receipt shelved, as it was stored on the move: none is
    /// the product's own shelf (spec 187).
    pub variant: Option<String>,
}

/// Goods sold over a counter (spec 088), as another module hands them to
/// stock: off a shelf to the customer, or back onto it when the sale is
/// undone.
#[derive(Debug, Clone)]
pub struct Selling {
    pub sku: String,
    pub lot: Option<String>,
    /// The shelf's code.
    pub shelf: String,
    pub qty: Decimal,
    /// What a person reads the move as: the sale's number.
    pub reference: String,
}
