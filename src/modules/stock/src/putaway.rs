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

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};

use crate::{SHELF_AND, WAREHOUSE_AND};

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
    choose_from(product, category, qty, into, shelves, |shelf| {
        Some(shelf.occupied)
    })
    .unwrap_or(into)
    .to_string()
}

fn choose_from<'a>(
    product: &str,
    category: Option<&str>,
    qty: Decimal,
    into: &str,
    shelves: &'a [Shelf],
    occupied: impl Fn(&Shelf) -> Option<Decimal>,
) -> Option<&'a str> {
    shelves
        .iter()
        .filter(|shelf| shelf.ancestors.iter().any(|code| code == into))
        .filter(|shelf| match &shelf.product {
            Some(named) => named == product,
            None => category.is_some() && shelf.category.as_deref() == category,
        })
        .filter(|shelf| {
            occupied(shelf).is_some_and(|used| shelf.capacity.is_none_or(|max| used + qty <= max))
        })
        .min_by_key(|shelf| (shelf.product.is_none(), shelf.sequence, &shelf.location))
        .map(|shelf| shelf.location.as_str())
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
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE stock_location SET
                 storage_category = type::record('stock_storage_category', $category),
                 version = version + 1
             WHERE code = $code {WAREHOUSE_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"stock.no_such_location\",\"field\":\"location\"}}' }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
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
        .bind((
            "location",
            crate::actions::location_by_code(handle, location, "location").await?,
        ))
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
    let mut plan = Plan::load(handle, into).await?;
    Ok(plan
        .place(product, category.as_deref(), qty)
        .map_or(into, |(code, _)| code)
        .to_string())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Loaded {
    product: Option<String>,
    category: Option<String>,
    location: String,
    location_id: String,
    sequence: i64,
    capacity: Option<Decimal>,
    rule: String,
    ancestors: Vec<String>,
}

#[derive(Deserialize, SurrealValue)]
struct Load {
    location: String,
    product: String,
    qty: Decimal,
}

#[derive(Default)]
struct Contents {
    id: String,
    rule: String,
    occupied: Decimal,
    products: BTreeSet<String>,
}

/// A picking shares one view of what is there and what is coming. Lines
/// assigned here consume space and determine the product, but together form
/// one arrival for a shelf that must start empty.
pub(crate) struct Plan {
    into: String,
    shelves: Vec<Shelf>,
    contents: BTreeMap<String, Contents>,
}

impl Plan {
    pub(crate) async fn load(handle: &Handle, into: &str) -> Result<Self> {
        let (open, companies) = company::bound(handle);
        #[derive(Deserialize, SurrealValue)]
        struct Snapshot {
            rules: Vec<Loaded>,
            loads: Vec<Load>,
        }
        // A warehouse hidden by the company session also has no readable
        // company. Only a shelf with no warehouse link belongs to the first
        // company by default.
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "RETURN {{
                 LET $visible = SELECT VALUE id FROM stock_warehouse WHERE {READ_IN};
                 LET $rules = (SELECT
                     IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                     IF category = NONE THEN NONE ELSE record::id(category) END AS category,
                     location.code AS location, record::id(location) AS location_id, sequence,
                     location.storage_category.allow_new ?? 'mixed' AS rule,
                     location.storage_category.max_qty AS capacity,
                     array::filter([location.parent.code, location.parent.parent.code,
                                    location.parent.parent.parent.code], |$code| $code != NONE) AS ancestors
                 FROM stock_putaway_rule
                 WHERE location.warehouse IN $visible
                    OR (location.warehouse = NONE AND ($xl_open OR 'the' IN $xl_companies)))
                    .filter(|$r| $into IN $r.ancestors);
                 IF array::len($rules) = 0 {{ RETURN {{rules: [], loads: []}} }};
                 LET $places = array::distinct($rules.map(|$r| type::record('stock_location', $r.location_id)));
                 LET $sent = SELECT VALUE id FROM stock_transfer WHERE state = 'sent'
                        AND to_location IN $places {READ_AND};
                 LET $held = SELECT location.code AS location, record::id(product) AS product, qty
                     FROM stock_on_hand WHERE location IN $places AND qty > 0dec {SHELF_AND};
                 LET $coming = IF array::len($sent) = 0 {{ [] }} ELSE {{
                     (SELECT transfer.to_location.code AS location, record::id(product) AS product, qty
                      FROM stock_transfer_line WHERE transfer IN $sent)
                 }};
                 RETURN {{rules: $rules, loads: array::concat($held, $coming)}};
                 }}"
            ))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .bind(("into", into.to_string()))
            .await?
            .check()?;
        let Snapshot { rules, loads } = response
            .take::<Option<Snapshot>>(0)?
            .ok_or_else(|| AppError::internal("db.unexpected"))?;
        let mut contents = BTreeMap::<String, Contents>::new();
        for load in loads {
            let stock = contents.entry(load.location).or_default();
            stock.occupied += load.qty;
            stock.products.insert(load.product);
        }
        let mut shelves = Vec::new();
        for row in rules {
            let stock = contents.entry(row.location.clone()).or_default();
            stock.id = row.location_id;
            stock.rule = row.rule;
            if stock.rule == "empty" && !stock.products.is_empty() {
                continue;
            }
            shelves.push(Shelf {
                location: row.location,
                ancestors: row.ancestors,
                product: row.product,
                category: row.category,
                sequence: row.sequence,
                capacity: row.capacity,
                occupied: stock.occupied,
            });
        }
        Ok(Self {
            into: into.to_string(),
            shelves,
            contents,
        })
    }

    pub(crate) fn place(
        &mut self,
        product: &str,
        category: Option<&str>,
        qty: Decimal,
    ) -> Option<(&str, &str)> {
        let location = choose_from(product, category, qty, &self.into, &self.shelves, |shelf| {
            let stock = self.contents.get(&shelf.location)?;
            (stock.rule != "same" || stock.products.iter().all(|p| p == product))
                .then_some(stock.occupied)
        })?;
        let stock = self.contents.get_mut(location)?;
        stock.products.insert(product.to_string());
        stock.occupied += qty;
        Some((location, &stock.id))
    }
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
    let row: Option<StorageCategory> = handle
        .guarded(format!(
            "UPDATE type::record('stock_storage_category', $id) SET allow_new = $allow
             RETURN {CATEGORY_FIELDS}"
        ))
        .bind("id", category.trim())
        .bind("allow", allow)
        .run()
        .await?
        .answer()?;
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
