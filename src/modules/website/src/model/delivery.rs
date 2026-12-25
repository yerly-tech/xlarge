use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// One fee rule. `from_value` is grams when `kind` is weight, whole minor
/// units of the workspace's currency when it is amount, and zero when it is
/// flat. `fee_kurus` is the same minor units.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryBand {
    pub kind: String,
    pub from_value: i64,
    pub fee_kurus: i64,
}

/// A delivery method and the fee rules the product page shows. No order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryMethod {
    pub id: String,
    pub name: String,
    pub region: Option<String>,
    pub published: bool,
    pub archived: bool,
    pub version: i64,
    pub bands: Vec<DeliveryBand>,
}

/// What creating a delivery method may set. It stays unpublished.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDelivery {
    pub name: String,
    #[serde(default)]
    pub region: Option<String>,
    pub bands: Vec<DeliveryBand>,
}

/// What a caller may change on a delivery method, and which they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub region: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub bands: Option<Vec<DeliveryBand>>,
}

/// A place a customer collects a product. It hangs off a delivery method.
/// The product page offers a published one. No fee lives here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickupPoint {
    pub id: String,
    pub method: String,
    pub method_name: String,
    pub name: String,
    pub city: String,
    pub address: String,
    pub published: bool,
    pub archived: bool,
    pub version: i64,
}

/// What creating a pickup point may set. It stays unpublished.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPickup {
    pub method: String,
    pub name: String,
    pub city: String,
    pub address: String,
}

/// What a caller may change on a pickup point, and which they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickupChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub city: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub address: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// What choosing a pickup point names: the product, the point and the order.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectChoiceInput {
    pub listing: String,
    pub point: String,
    pub order: String,
}

/// The place chosen for one order, as the product page recorded it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectChoice {
    pub id: String,
    pub listing: String,
    pub point: String,
    pub order: String,
    pub name: String,
    pub city: String,
    pub address: String,
}

/// What the order screen shows. `point` is absent when nothing was chosen.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderCollect {
    pub chosen: bool,
    pub point: Option<PickupPoint>,
}

/// The order a screen was opened about. The order screen names the field `order`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfOrder {
    #[serde(alias = "id")]
    pub order: String,
}

/// Pickup points the product page may offer, and the order already chosen.
pub struct CollectOffer<'a> {
    pub points: &'a [PickupPoint],
    pub chosen: Option<&'a str>,
    pub order: &'a str,
}
