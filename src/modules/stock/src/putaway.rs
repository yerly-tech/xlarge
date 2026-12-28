//! Putaway rules and storage categories (spec 181, slice 4).
//!
//! A receipt's route names the place the goods were headed. A rule may send
//! them on, into a shelf inside that place: one product, or every product of
//! one category. The shelf's storage category is how much it may hold. A
//! shelf that cannot take this quantity is skipped. With no shelf that can,
//! the goods stay where the route sent them.
//!
//! Which shelf is a pure function. Storage writes the rule and reads what the
//! shelves already hold.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};

use crate::WAREHOUSE_AND;

/// One shelf a rule offers, already known to sit somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    pub location: String,
    /// The places this shelf sits inside, nearest first.
    pub ancestors: Vec<String>,
    /// Set, this rule is for that product alone.
    pub product: Option<String>,
    /// Set, this rule is for every product of that category.
    pub category: Option<String>,
    pub sequence: i64,
    /// None holds any quantity. A number is the most the shelf may hold.
    pub capacity: Option<Decimal>,
    pub occupied: Decimal,
}

/// Where `qty` of `product` lands when the route headed for `into`.
///
/// A product rule beats a category rule. Among one kind, the lower sequence
/// wins, and a code breaks a tie so the same rules give the same shelf.
/// A shelf whose occupied quantity plus this one would pass its capacity is
/// not a candidate. Nothing suitable returns `into`.
pub fn choose(
    product: &str,
    category: Option<&str>,
    qty: Decimal,
    into: &str,
    shelves: &[Shelf],
) -> String {
    let mut ranked: Vec<&Shelf> = shelves
        .iter()
        .filter(|shelf| shelf.ancestors.iter().any(|code| code == into))
        .filter(|shelf| match &shelf.product {
            Some(named) => named == product,
            None => category.is_some() && shelf.category.as_deref() == category,
        })
        .filter(|shelf| match shelf.capacity {
            Some(max) => shelf.occupied + qty <= max,
            None => true,
        })
        .collect();
    ranked.sort_by_key(|shelf| {
        let kind = if shelf.product.is_some() { 0 } else { 1 };
        (kind, shelf.sequence, shelf.location.clone())
    });
    ranked
        .first()
        .map(|shelf| shelf.location.clone())
        .unwrap_or_else(|| into.to_string())
}

/// A storage category: a name and, where it has one, how much a shelf of it holds.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StorageCategory {
    pub id: String,
    pub name: String,
    pub max_qty: Option<Decimal>,
    /// `empty`, `same` or `mixed`. A category from before the field is mixed.
    pub allow_new: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewStorageCategory {
    pub name: String,
    #[serde(default)]
    pub max_qty: Option<Decimal>,
}

/// A putaway rule as it is stored. The product and the category are ids; the
/// location is the shelf's code.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PutawayRule {
    pub id: String,
    pub product: Option<String>,
    pub category: Option<String>,
    pub location: String,
    pub sequence: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPutaway {
    /// The product, by SKU. Set, or `category` is, and not both.
    #[serde(default)]
    pub product: Option<String>,
    /// The category's id.
    #[serde(default)]
    pub category: Option<String>,
    /// The shelf, by its code.
    pub location: String,
    #[serde(default)]
    pub sequence: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorageOn {
    pub location: String,
    pub category: String,
}

const CATEGORY_FIELDS: &str =
    "record::id(id) AS id, name, max_qty, allow_new ?? 'mixed' AS allow_new";
const RULE_FIELDS: &str = "record::id(id) AS id, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, \
     IF category = NONE THEN NONE ELSE record::id(category) END AS category, \
     location.code AS location, sequence";

/// Open a storage category. The name is unique however it is typed.
pub async fn add_storage_category(
    handle: &Handle,
    input: NewStorageCategory,
) -> Result<StorageCategory> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("stock.storage_name").on_field("name"));
    }
    if input.max_qty.is_some_and(|max| max < Decimal::ZERO) {
        return Err(AppError::new("stock.storage_capacity").on_field("maxQty"));
    }
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('stock_storage_category', $id) SET
                 name = $name, max_qty = IF $set THEN <decimal>$max ELSE NONE END
             RETURN {CATEGORY_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("name", name.to_string()))
        .bind(("set", input.max_qty.is_some()))
        .bind(("max", input.max_qty.map(|max| max.to_string())))
        .await
        .map_err(AppError::from)?;
    let row: Option<StorageCategory> = response.take(0).map_err(|err| {
        let mapped = AppError::from(err);
        if mapped.code == "db.duplicate"
            && mapped.params.get("index").map(String::as_str) == Some("stock_storage_category_name")
        {
            AppError::conflict("stock.storage_category_taken")
                .on_field("name")
                .with("name", name)
        } else {
            mapped
        }
    })?;
    row.ok_or_else(|| AppError::internal("stock.storage_category_not_created"))
}

/// The shelf holds only as much as this category says. The category is its id.
pub async fn set_storage(handle: &Handle, place: &str, category: &str) -> Result<()> {
    let place = place.trim();
    let found = place_kind(handle, place).await?;
    if found.is_none() {
        return Err(AppError::not_found("stock.no_such_location").on_field("location"));
    }
    if !category_exists(handle, category.trim()).await? {
        return Err(AppError::not_found("stock.no_such_storage_category").on_field("category"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE stock_location SET
                 storage_category = type::record('stock_storage_category', $category),
                 version = version + 1
             WHERE code = $code RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"stock.no_such_location\",\"field\":\"location\"}' };",
        )
        .bind("category", category.trim().to_string())
        .bind("code", place.to_string())
        .run()
        .await?;
    Ok(())
}

/// A rule: this product, or this category, lands on this shelf.
pub async fn add_putaway_rule(handle: &Handle, input: NewPutaway) -> Result<PutawayRule> {
    let product = tidy(input.product);
    let category = tidy(input.category);
    match (&product, &category) {
        (Some(_), None) | (None, Some(_)) => {}
        _ => return Err(AppError::new("stock.putaway_one").on_field("product")),
    }
    let sequence = input.sequence.unwrap_or(1);
    if sequence < 1 {
        return Err(AppError::new("stock.putaway_sequence").on_field("sequence"));
    }
    let location = input.location.trim();
    match place_kind(handle, location).await? {
        Some(kind) if kind == "internal" => {}
        Some(_) => return Err(AppError::new("stock.putaway_shelf").on_field("location")),
        None => return Err(AppError::not_found("stock.no_such_location").on_field("location")),
    }
    let product_id = match &product {
        Some(sku) => Some(crate::actions::product_named(handle, sku).await?.id),
        None => None,
    };
    if let Some(category) = &category
        && !xlarge_module_products::published::category_exists(handle, category).await?
    {
        return Err(AppError::not_found("products.no_such_category")
            .with("category", category.as_str())
            .on_field("category"));
    }
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('stock_putaway_rule', $id) SET
                 product = IF $product = NONE THEN NONE ELSE type::record('product', $product) END,
                 category = IF $category = NONE THEN NONE
                            ELSE type::record('product_category', $category) END,
                 location = type::record('stock_location', $location),
                 sequence = $sequence
             RETURN {RULE_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("product", product_id))
        .bind(("category", category))
        .bind(("location", location_id(handle, location).await?))
        .bind(("sequence", sequence))
        .await
        .map_err(AppError::from)?;
    let row: Option<PutawayRule> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("stock.putaway_not_created"))
}

/// The place a receipt of this product should use instead of `into`, when a
/// rule says so. `product` is the product's id.
pub async fn land(handle: &Handle, product: &str, into: &str, qty: Decimal) -> Result<String> {
    let category = xlarge_module_products::published::category_of(handle, product).await?;
    let rules = load_rules(handle).await?;
    let mut occupied: BTreeMap<String, Decimal> = BTreeMap::new();
    let mut shelves = Vec::with_capacity(rules.len());
    for rule in rules {
        let there = match occupied.get(&rule.location) {
            Some(found) => *found,
            None => {
                let found = occupied_at(handle, &rule.location).await?;
                occupied.insert(rule.location.clone(), found);
                found
            }
        };
        shelves.push(Shelf {
            occupied: there,
            location: rule.location,
            ancestors: rule.ancestors,
            product: rule.product,
            category: rule.category,
            sequence: rule.sequence,
            capacity: rule.capacity,
        });
    }
    Ok(choose(product, category.as_deref(), qty, into, &shelves))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Loaded {
    product: Option<String>,
    category: Option<String>,
    location: String,
    sequence: i64,
    capacity: Option<Decimal>,
    ancestors: Vec<String>,
}

async fn load_rules(handle: &Handle) -> Result<Vec<Loaded>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT
                 IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                 IF category = NONE THEN NONE ELSE record::id(category) END AS category,
                 location.code AS location, sequence,
                 IF location.storage_category = NONE THEN NONE
                    ELSE location.storage_category.max_qty END AS capacity,
                 array::filter([
                     IF location.parent = NONE THEN NONE ELSE location.parent.code END,
                     IF location.parent.parent = NONE THEN NONE ELSE location.parent.parent.code END,
                     IF location.parent.parent.parent = NONE THEN NONE
                        ELSE location.parent.parent.parent.code END
                 ], |$code| $code != NONE) AS ancestors
             FROM stock_putaway_rule",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn occupied_at(handle: &Handle, code: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            // The sum of nothing is the integer 0, which will not decode as a
            // decimal, so the cast is the whole of the answer.
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_on_hand
                     WHERE location.code = $code)",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// The kind of a place of a company this request sees (spec 189). None is a
/// place that is not there, or another company's.
async fn place_kind(handle: &Handle, code: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE kind FROM stock_location WHERE code = $code{WAREHOUSE_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn location_id(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM stock_location WHERE code = $code LIMIT 1")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_location").on_field("location"))
}

/// Whether this internal shelf may take more of `product`. No category, or
/// `mixed`, allows anything. `empty` refuses while anything is already there.
/// `same` refuses a different product. A customer or supplier place is not a
/// shelf, so it is not asked.
pub(crate) async fn shelf_allows(handle: &Handle, location: &str, product: &str) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Rule {
        kind: String,
        category: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT kind,
                    IF storage_category = NONE THEN NONE
                    ELSE record::id(storage_category) END AS category
             FROM stock_location WHERE id = type::record('stock_location', $id) LIMIT 1",
        )
        .bind(("id", location.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Rule> = response.take(0).map_err(AppError::from)?;
    let Some(rule) = rows.into_iter().next() else {
        return Ok(());
    };
    if rule.kind != "internal" {
        return Ok(());
    }
    let allow = match rule.category {
        // No category is the same as mixed: a shelf already in use keeps taking goods.
        None => "mixed".to_string(),
        Some(id) => {
            let mut response = handle
                .conn()
                .query(
                    "SELECT VALUE allow_new ?? 'mixed'
                     FROM type::record('stock_storage_category', $id)",
                )
                .bind(("id", id))
                .await
                .map_err(AppError::from)?;
            let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
            rows.into_iter()
                .next()
                .unwrap_or_else(|| "mixed".to_string())
        }
    };
    if allow == "mixed" {
        return Ok(());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(product) FROM stock_on_hand
             WHERE location = type::record('stock_location', $id) AND qty > 0dec",
        )
        .bind(("id", location.to_string()))
        .await
        .map_err(AppError::from)?;
    let held: Vec<String> = response.take(0).map_err(AppError::from)?;
    if held.is_empty() {
        return Ok(());
    }
    if allow == "empty" {
        return Err(AppError::new("stock.shelf_not_empty").on_field("to"));
    }
    if held.iter().any(|id| id != product) {
        return Err(AppError::new("stock.shelf_same_product").on_field("to"));
    }
    Ok(())
}

/// Say whether shelves of this category take a new product when empty, when
/// they already hold that product, or when they hold a mix.
pub async fn set_allow_new(
    handle: &Handle,
    category: &str,
    allow: &str,
) -> Result<StorageCategory> {
    let allow = allow.trim();
    if allow != "empty" && allow != "same" && allow != "mixed" {
        return Err(AppError::new("stock.bad_allow").on_field("allow"));
    }
    if !category_exists(handle, category.trim()).await? {
        return Err(AppError::not_found("stock.no_such_storage_category").on_field("category"));
    }
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('stock_storage_category', $id) SET allow_new = $allow
             RETURN {CATEGORY_FIELDS}"
        ))
        .bind(("id", category.trim().to_string()))
        .bind(("allow", allow.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<StorageCategory> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("stock.no_such_storage_category").on_field("category"))
}

async fn category_exists(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('stock_storage_category', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.add_storage_category",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a storage category and, where it has one, its capacity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewStorageCategory = read(input)?;
                    out(&add_storage_category(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.set_storage",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say which storage category a shelf uses",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: StorageOn = read(input)?;
                    set_storage(ctx.handle(), &input.location, &input.category).await?;
                    out(&serde_json::json!({
                        "location": input.location,
                        "category": input.category,
                    }))
                })
            },
        },
        ActionDef {
            name: "stock.add_putaway_rule",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a product or a category to a shelf on receipt",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPutaway = read(input)?;
                    out(&add_putaway_rule(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.set_allow_new",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say whether a storage category takes a new product when the shelf is empty, holds the same product, or allows a mix",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        category: String,
                        allow: String,
                    }
                    let input: Asked = read(input)?;
                    out(&set_allow_new(ctx.handle(), &input.category, &input.allow).await?)
                })
            },
        },
    ]
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    fn shelf(
        location: &str,
        ancestors: &[&str],
        product: Option<&str>,
        category: Option<&str>,
        sequence: i64,
        capacity: Option<&str>,
        occupied: &str,
    ) -> Shelf {
        Shelf {
            location: location.into(),
            ancestors: ancestors.iter().map(|code| (*code).to_string()).collect(),
            product: product.map(str::to_string),
            category: category.map(str::to_string),
            sequence,
            capacity: capacity.map(d),
            occupied: d(occupied),
        }
    }

    #[test]
    fn a_product_rule_sends_the_receipt_to_its_rack() {
        let shelves = vec![shelf("RACK", &["STOCK"], Some("acid"), None, 1, None, "0")];
        assert_eq!(choose("acid", None, d("10"), "STOCK", &shelves), "RACK");
    }

    #[test]
    fn a_product_rule_beats_the_category_even_when_the_category_is_first() {
        let shelves = vec![
            shelf("CAT", &["STOCK"], None, Some("chem"), 1, None, "0"),
            shelf("OWN", &["STOCK"], Some("acid"), None, 5, None, "0"),
        ];
        assert_eq!(
            choose("acid", Some("chem"), d("1"), "STOCK", &shelves),
            "OWN"
        );
    }

    #[test]
    fn a_full_shelf_is_skipped_for_the_next_rule() {
        let shelves = vec![
            shelf("SMALL", &["STOCK"], Some("acid"), None, 1, Some("4"), "4"),
            shelf("BIG", &["STOCK"], Some("acid"), None, 2, Some("100"), "0"),
        ];
        assert_eq!(choose("acid", None, d("10"), "STOCK", &shelves), "BIG");
    }

    #[test]
    fn nowhere_that_fits_stays_where_the_route_headed() {
        let shelves = vec![shelf(
            "SMALL",
            &["STOCK"],
            Some("acid"),
            None,
            1,
            Some("4"),
            "0",
        )];
        assert_eq!(choose("acid", None, d("10"), "STOCK", &shelves), "STOCK");
    }

    #[test]
    fn a_shelf_outside_the_destination_is_not_used() {
        let shelves = vec![shelf("RACK", &["OTHER"], Some("acid"), None, 1, None, "0")];
        assert_eq!(choose("acid", None, d("1"), "STOCK", &shelves), "STOCK");
    }
}
