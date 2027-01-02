use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A web category.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ShopCategory {
    pub id: String,
    pub name: String,
    pub slug: String,
    /// Another category this one sits under. None is a root.
    #[serde(default)]
    pub parent: Option<String>,
    pub archived: bool,
    pub version: i64,
}

/// What creating a category may set.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewCategory {
    pub name: String,
    pub slug: String,
    /// Another live category. Omitted means a root.
    #[serde(default)]
    pub parent: Option<String>,
}

/// What a caller may change on a category, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    /// Set, or clear with null. A category under itself is refused.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub parent: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// One category in the public tree. `href` is `/shop/category/{slug}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryNode {
    pub name: String,
    pub href: String,
    pub children: Vec<CategoryNode>,
}

/// One step above the page. `href` is none for the page the visitor is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub name: String,
    pub href: Option<String>,
}

/// A price the catalogue list may show. `from` is a variant's lowest price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownPrice {
    pub kurus: i64,
    pub from: bool,
    /// Struck through when it is higher than `kurus`.
    pub compare: Option<i64>,
}

/// A product as the shop shows it. The name and the code are the product's,
/// read through the link, not copied onto this row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ShopListing {
    pub id: String,
    pub product: String,
    pub sku: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub images: Vec<String>,
    pub category: Option<String>,
    pub category_name: Option<String>,
    pub published: bool,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub canonical: Option<String>,
    pub archived: bool,
    pub version: i64,
    /// Whole minor units of the workspace's currency. None stays off the product feed and off the product page.
    pub price_kurus: Option<i64>,
    /// `new`, `sale`, `sold_out`, or a short word. None draws nothing.
    #[serde(default)]
    pub ribbon: Option<String>,
    /// How many of the product's own unit one shop unit holds. None draws no
    /// base-unit price.
    #[serde(default)]
    pub content_qty: Option<i64>,
    /// The compare-at price, in the same units. None draws no struck-through price.
    #[serde(default)]
    pub compare_kurus: Option<i64>,
}

/// A price per kilogram, per litre or per piece (spec 191).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUnit {
    pub kurus: i64,
    /// `kg`, `l` or `piece`.
    pub per: String,
}

/// An accessory offered when a product is added to the cart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionalPick {
    pub listing: String,
    pub name: String,
}

/// The product's own shop words, pictures and neighbours (spec 191).
///
/// These are the product's, not the listing's. An empty gallery draws nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShopShowroom {
    pub description: Option<String>,
    pub images: Vec<String>,
    pub alternatives: Vec<ShopRelated>,
    pub accessories: Vec<ShopRelated>,
}

/// Another product on the shop page. `href` is set when that product has a
/// published listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopRelated {
    pub name: String,
    pub href: Option<String>,
}

/// One attribute on the shop list (spec 191). The name is the attribute's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopFilter {
    pub name: String,
    pub values: Vec<ShopFilterValue>,
}

/// One value. `href` reloads `/shop` with this value added or taken off.
/// `selected` is the value the address already names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopFilterValue {
    pub label: String,
    pub href: String,
    pub selected: bool,
}

/// The shop picker's choice for one product that varies (spec 187).
///
/// `variant` is set when the chosen combination exists and has a price. None
/// means that combination is not for sale. `on_hand` is what an order could
/// hold of it, set only when the workspace counts stock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantOffer {
    pub price: Option<String>,
    /// The same price in whole minor units.
    pub kurus: Option<i64>,
    pub on_hand: Option<String>,
    pub variant: Option<String>,
    pub axes: Vec<VariantAxis>,
}

/// One attribute, and a link for each of its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantAxis {
    pub name: String,
    pub values: Vec<VariantLink>,
}

/// One value. `href` reloads the product page with this value chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantLink {
    pub label: String,
    pub href: String,
    pub selected: bool,
}

/// Variants a visitor set side by side (spec 187, B20). `rows` are the
/// attribute names, in the order the columns first named them. A cell is
/// that column's value, or none when the variant has no such attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparePage {
    pub columns: Vec<CompareColumn>,
    pub rows: Vec<String>,
}

/// One variant on the comparison page. `price` is the listing's plus the
/// variant's extra, in whole minor units, and none when that sum is not a price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareColumn {
    pub listing: String,
    pub variant: String,
    pub name: String,
    pub href: String,
    pub price: Option<i64>,
    pub on_hand: Option<String>,
    pub cells: Vec<Option<String>>,
}

/// What creating a listing may set. It stays unpublished until an update says so.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewListing {
    pub sku: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub seo_title: Option<String>,
    #[serde(default)]
    pub seo_description: Option<String>,
    #[serde(default)]
    pub canonical: Option<String>,
    /// Whole minor units of the workspace's currency. Omitted means the listing has no feed price.
    #[serde(default)]
    pub price_kurus: Option<i64>,
}

/// What a caller may change on a listing, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListingChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub images: Option<Vec<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub category: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub seo_title: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub seo_description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub canonical: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
    /// Set, or clear with null. A negative number is refused.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub price_kurus: Option<Option<i64>>,
    /// Set, or clear with null. A preset or a short word.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub ribbon: Option<Option<String>>,
    /// How many of the product's unit. Set, or clear with null.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub content_qty: Option<Option<i64>>,
    /// The compare-at price. Set, or clear with null.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub compare_kurus: Option<Option<i64>>,
}
