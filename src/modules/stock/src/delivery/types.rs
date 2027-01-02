//! The shapes a delivery note, a pick and an order's delivery are read as.

use super::*;

/// The delivery note series: IRS-2026-0001, counted again each year.
pub const SERIES: &str = "stock.delivery";

/// Where one order line stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineState {
    pub line: String,
    pub position: i64,
    pub sku: Option<String>,
    pub description: String,
    pub unit: Option<String>,
    /// The product's kind; none for a test panel or words, which are neither
    /// reserved nor shipped.
    pub kind: Option<String>,
    pub ordered: Decimal,
    pub reserved: Decimal,
    pub shipped: Decimal,
    pub to_ship: Decimal,
}

/// A batch on a shelf the pick list says to take, for one line.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub line: String,
    pub description: String,
    pub sku: String,
    pub lot: Option<String>,
    pub place: String,
    pub expires_on: Option<String>,
    pub qty: Decimal,
    #[serde(skip_serializing)]
    pub(super) product: String,
    #[serde(skip_serializing)]
    pub(super) lot_id: Option<String>,
    #[serde(skip_serializing)]
    pub(super) location: String,
    /// The size this pick takes. None is the product's default (spec 187).
    #[serde(skip)]
    pub(super) variant: Option<String>,
    /// Kits this pick stands for. None means `qty` itself is what the line ships.
    #[serde(default, skip_serializing)]
    pub(super) counts: Option<Decimal>,
    /// The reservation this pick lowers. None is the sales line.
    #[serde(skip)]
    pub(super) reserve: Option<String>,
}

/// A delivery note, as a link.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRef {
    pub id: String,
    pub code: String,
    pub shipped_on: String,
}

/// What stock says about one sales order: its lines, what to pick, its notes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDelivery {
    pub order: String,
    pub code: String,
    pub state: String,
    pub lines: Vec<LineState>,
    pub picks: Vec<Pick>,
    pub deliveries: Vec<DeliveryRef>,
    /// No longer a draft: what is held and shipped means something.
    pub placed: bool,
    /// Confirmed, with a stocked line that holds less than it still needs.
    pub reservable: bool,
    /// Confirmed, with something the shelves can give now.
    pub shippable: bool,
    pub partly_held: bool,
    pub all_held: bool,
    /// The pick list needs a weight and parcel count for its carrier.
    pub consignment: bool,
    /// Still a draft, so a shipping line can still be added.
    pub draft: bool,
}

/// One delivery note and its lines.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: String,
    pub code: String,
    pub order: String,
    pub order_code: String,
    pub partner_name: String,
    pub shipped_on: String,
    /// The carrier's code, when the order was charged for one.
    pub carrier: Option<String>,
    pub tracking: Option<String>,
    pub weight_kg: Option<Decimal>,
    pub parcels: Option<i64>,
    pub lines: Vec<DeliveryLine>,
    pub order_ref: Vec<DeliveryRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryLine {
    pub position: i64,
    pub description: String,
    pub sku: String,
    pub lot: Option<String>,
    pub place: String,
    pub qty: Decimal,
    pub unit: Option<String>,
}

/// One line shipped by hand: which batch, from which shelf, how much.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShipLine {
    pub line: String,
    #[serde(default)]
    pub lot: Option<String>,
    pub from: String,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfOrder {
    #[serde(alias = "id")]
    pub order: String,
}

/// A shipment. Weight and parcels are what a carrier is booked with. A button
/// that only names the order leaves them out, and a note with no carrier
/// still ships.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShipOrder {
    #[serde(alias = "id")]
    pub(super) order: String,
    #[serde(default)]
    pub(super) weight_kg: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub(super) parcels: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

pub(super) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
