//! Attributes and variants (spec 187).
//!
//! A product may vary by a few attributes — size, colour, material — and each
//! combination of their values is a variant of its own: its own code, barcode,
//! price extra in whole kuruş and cost. A combination is written the first time
//! it is used, not as the whole grid, and `product.variant_limit` (200 unless
//! the product says otherwise) refuses the one past it.
//!
//! Every product also has one default variant: the combination with no values,
//! which is the product itself. It carries the product's own SKU and barcode,
//! and `ensure_defaults` writes it for every product that existed before this
//! module had variants — the migration, with nothing moved (spec 187).

use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey};
use xlarge_platform::wire::tidy;

use crate::categories::{translate, translated};
use crate::model::{
    Attribute, AttributeValue, NewAttribute, NewAttributeValue, NewVariant, ProductAttributes,
    Variant, VariantFilter, VariantPick,
};

const ATTRIBUTE_FIELDS: &str = "record::id(id) AS id, name, sequence, archived, version";
const VALUE_FIELDS: &str =
    "record::id(id) AS id, record::id(attribute) AS attribute, value, sequence, archived, version";
const VARIANT_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, \
     code, code_key, barcode, \
     array::map(values, |$v| { id: record::id($v), value: $v.value, \
         attribute: record::id($v.attribute) }) AS values, \
     price_extra, cost, \
     IF combination_key = '' THEN true ELSE false END AS is_default, archived, version";

/// An attribute row without its values, which are read beside it and grouped
/// in Rust: one query for the attributes and one for every value.
#[derive(Debug, Deserialize, SurrealValue)]
struct AttributeRow {
    id: String,
    name: String,
    sequence: i64,
    archived: bool,
    version: i64,
}

/// The product as a variant write needs it.
#[derive(Debug, Deserialize, SurrealValue)]
struct ProductRow {
    id: String,
    sku: String,
    barcode: Option<String>,
    variant_limit: i64,
}

/// A product that has no default variant yet, for the migration.
#[derive(Debug, serde::Serialize, Deserialize, SurrealValue)]
struct DefaultRow {
    id: String,
    sku: String,
    /// Empty rather than NULL: a `guarded` body binds through JSON, where the
    /// absence of a barcode arrives as NULL, which an optional column refuses.
    barcode: String,
}

/// A name, trimmed, of the length a person can read on a badge.
fn attribute_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        Err(AppError::new("products.attribute_name").on_field("name"))
    } else {
        Ok(name.to_string())
    }
}

fn attribute_value(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 40 {
        Err(AppError::new("products.attribute_value").on_field("value"))
    } else {
        Ok(value.to_string())
    }
}

fn a_sequence(sequence: Option<i64>, field: &str) -> Result<i64> {
    match sequence.unwrap_or(0) {
        at if at >= 0 => Ok(at),
        _ => Err(AppError::new("products.attribute_sequence").on_field(field)),
    }
}

fn bare(id: &str, table: &str) -> String {
    id.trim()
        .trim_start_matches(&format!("{table}:"))
        .trim()
        .to_string()
}

/// Every attribute and its values, in their order.
pub async fn all(handle: &Handle) -> Result<Vec<Attribute>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ATTRIBUTE_FIELDS} FROM product_attribute ORDER BY sequence, name;
             SELECT {VALUE_FIELDS} FROM product_attribute_value ORDER BY sequence, value"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<AttributeRow> = response.take(0).map_err(AppError::from)?;
    let values: Vec<AttributeValue> = response.take(1).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let AttributeRow {
                id,
                name,
                sequence,
                archived,
                version,
            } = row;
            let mine = values
                .iter()
                .filter(|value| value.attribute == id)
                .cloned()
                .collect();
            Attribute {
                id,
                name,
                sequence,
                archived,
                version,
                values: mine,
            }
        })
        .collect())
}

/// One attribute, or a refusal a person can act on.
pub async fn get_attribute(handle: &Handle, id: &str) -> Result<Attribute> {
    let id = bare(id, "product_attribute");
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ATTRIBUTE_FIELDS} FROM type::record('product_attribute', $id);
             SELECT {VALUE_FIELDS} FROM product_attribute_value
                 WHERE attribute = type::record('product_attribute', $id)
                 ORDER BY sequence, value"
        ))
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<AttributeRow> = response.take(0).map_err(AppError::from)?;
    let values: Vec<AttributeValue> = response.take(1).map_err(AppError::from)?;
    let row = row.ok_or_else(|| {
        AppError::not_found("products.no_such_attribute")
            .with("id", id)
            .on_field("id")
    })?;
    Ok(Attribute {
        id: row.id,
        name: row.name,
        sequence: row.sequence,
        archived: row.archived,
        version: row.version,
        values,
    })
}

/// Add an attribute and the values it starts with. One transaction, so an
/// attribute is never left with half the values somebody typed.
pub async fn add_attribute(handle: &Handle, input: NewAttribute) -> Result<Attribute> {
    let name = attribute_name(&input.name)?;
    let sequence = a_sequence(input.sequence, "sequence")?;
    let id = ids::new_id();
    let mut values: Vec<serde_json::Value> = Vec::new();
    for (at, value) in input.values.iter().enumerate() {
        values.push(json!({
            "id": ids::new_id(),
            "value": attribute_value(value)?,
            "sequence": at as i64,
        }));
    }
    handle
        .guarded(
            "CREATE type::record('product_attribute', $id)
                 SET name = $name, sequence = $sequence;
             FOR $v IN $values {
                 CREATE type::record('product_attribute_value', $v.id) SET
                     attribute = type::record('product_attribute', $id),
                     value = $v.value,
                     sequence = $v.sequence;
             };",
        )
        .bind("id", id.clone())
        .bind("name", name)
        .bind("sequence", sequence)
        .bind("values", values)
        .run()
        .await
        .map_err(translated)?;
    get_attribute(handle, &id).await
}

/// One more value on an attribute that exists and is in use.
pub async fn add_attribute_value(
    handle: &Handle,
    input: NewAttributeValue,
) -> Result<AttributeValue> {
    let value = attribute_value(&input.value)?;
    let sequence = a_sequence(input.sequence, "sequence")?;
    let attribute = bare(&input.attribute, "product_attribute");
    let found = get_attribute(handle, &attribute).await?;
    if found.archived {
        return Err(AppError::new("products.attribute_archived")
            .with("id", found.id)
            .on_field("attribute"));
    }
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('product_attribute_value', $id) SET
                 attribute = type::record('product_attribute', $attribute),
                 value = $value, sequence = $sequence
             RETURN {VALUE_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("attribute", attribute))
        .bind(("value", value))
        .bind(("sequence", sequence))
        .await
        .map_err(AppError::from)?;
    let row: Option<AttributeValue> = response.take(0).map_err(translate)?;
    row.ok_or_else(|| AppError::internal("products.attribute_value_not_created"))
}

/// Put an attribute away. Its values stay, because a variant already names
/// them; it cannot be given to another product until it comes back.
pub async fn archive_attribute(handle: &Handle, id: &str, version: i64) -> Result<Attribute> {
    set_archived(handle, id, version, true).await
}

/// The way back.
pub async fn restore_attribute(handle: &Handle, id: &str, version: i64) -> Result<Attribute> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(
    handle: &Handle,
    id: &str,
    version: i64,
    archived: bool,
) -> Result<Attribute> {
    let id = bare(id, "product_attribute");
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('product_attribute', $id)
             SET archived = $archived, version = version + 1
             WHERE version = $version
             RETURN {ATTRIBUTE_FIELDS}"
        ))
        .bind(("id", id.clone()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<AttributeRow> = response.take(0).map_err(AppError::from)?;
    match rows.into_iter().next() {
        Some(row) => {
            let values: Vec<AttributeValue> = get_attribute(handle, &row.id).await?.values;
            Ok(Attribute {
                id: row.id,
                name: row.name,
                sequence: row.sequence,
                archived: row.archived,
                version: row.version,
                values,
            })
        }
        None => Err(AppError::new("products.stale")
            .with("id", id)
            .on_field("version")),
    }
}

/// The attributes a product varies by, as ids, in their order.
pub async fn of_product(handle: &Handle, product: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(attribute) FROM product_attribute_link
             WHERE product = type::record('product', $product)
             ORDER BY sequence",
        )
        .bind(("product", bare(product, "product")))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Replace the attributes a product varies by. An attribute a live variant
/// still names cannot be taken away: the variant would then name a value of an
/// attribute its product no longer has.
pub async fn set_on_product(
    handle: &Handle,
    input: ProductAttributes,
) -> Result<crate::model::Record> {
    let product = bare(&input.id, "product");
    let mut kept: Vec<String> = Vec::new();
    let mut named: Vec<serde_json::Value> = Vec::new();
    for attribute in &input.attributes {
        let id = bare(attribute, "product_attribute");
        if kept.contains(&id) {
            continue;
        }
        let found = get_attribute(handle, &id).await.map_err(|_| {
            AppError::not_found("products.no_such_attribute")
                .with("id", id.clone())
                .on_field("attributes")
        })?;
        if found.archived {
            return Err(AppError::new("products.attribute_archived")
                .with("id", found.id)
                .on_field("attributes"));
        }
        named.push(json!({ "id": id.clone(), "sequence": kept.len() as i64 }));
        kept.push(id);
    }
    let was = of_product(handle, &product).await?;
    let used: Vec<String> = live(handle, &product, false)
        .await?
        .into_iter()
        .flat_map(|variant| variant.values.into_iter().map(|value| value.attribute))
        .collect();
    for gone in was.iter().filter(|id| !kept.contains(id)) {
        if used.contains(gone) {
            return Err(AppError::new("products.attribute_in_use")
                .with("attribute", gone.clone())
                .on_field("attributes"));
        }
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('product', $product)
                 SET version = version + 1 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"products.stale\",\"field\":\"version\"}'
             };
             DELETE product_attribute_link WHERE product = type::record('product', $product);
             FOR $a IN $attributes {
                 CREATE product_attribute_link SET
                     product = type::record('product', $product),
                     attribute = type::record('product_attribute', $a.id),
                     sequence = $a.sequence;
             };",
        )
        .bind("product", product.clone())
        .bind("version", input.version)
        .bind("attributes", named)
        .run()
        .await?;
    crate::actions::get(handle, &product).await
}

/// This product's variants, in the order of their combination.
pub async fn live(handle: &Handle, product: &str, include_archived: bool) -> Result<Vec<Variant>> {
    // Two literal bodies rather than a filter built at runtime: a query body
    // holds only words this code wrote (a caller's text could carry `USE DB`).
    let mut response = if include_archived {
        handle
            .conn()
            .query(format!(
                "SELECT {VARIANT_FIELDS} FROM product_variant
                 WHERE product = type::record('product', $product)
                 ORDER BY combination_key"
            ))
            .bind(("product", bare(product, "product")))
            .await
    } else {
        handle
            .conn()
            .query(format!(
                "SELECT {VARIANT_FIELDS} FROM product_variant
                 WHERE product = type::record('product', $product) AND archived = false
                 ORDER BY combination_key"
            ))
            .bind(("product", bare(product, "product")))
            .await
    }
    .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A page of variants, for one product or every product.
pub async fn list(handle: &Handle, page: Page, asked: VariantFilter) -> Result<Listing<Variant>> {
    let mut filter: Vec<&str> = Vec::new();
    if asked.product.is_some() {
        filter.push("product = type::record('product', $product)");
    }
    if !asked.include_archived {
        filter.push("archived = false");
    }
    if page.searched().is_some() {
        // The code a picker shows, any case. A fragment from the middle still
        // matches, which is what the box asks: the walk types the start of the
        // first code, and a sentence no row holds (spec 187).
        filter.push("code_key CONTAINS fn::fold_key($query)");
    }
    let mut binds = page.query_binds();
    if let Some(product) = &asked.product {
        binds.push(("product", json!(bare(product, "product"))));
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "product_variant",
            fields: VARIANT_FIELDS,
            order_by: "code_key",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Variant| Cursor::at(row.code_key.clone(), row.id.clone()),
    )
    .await
}

/// A combination that is used for the first time: the variant when it is
/// already written (an archived one is refused, because it was put away on
/// purpose), a new one otherwise.
pub async fn first_use(handle: &Handle, pick: VariantPick) -> Result<Variant> {
    write(
        handle,
        NewVariant {
            product: pick.product,
            code: None,
            barcode: None,
            values: pick.values,
            price_extra: None,
            cost: None,
        },
        true,
    )
    .await
}

/// Write one variant. The combination must not already have one: use
/// `first_use` for "the variant of this combination".
pub async fn add_variant(handle: &Handle, input: NewVariant) -> Result<Variant> {
    write(handle, input, false).await
}

async fn write(handle: &Handle, input: NewVariant, existing_is_an_answer: bool) -> Result<Variant> {
    let product = bare(&input.product, "product");
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, sku, barcode, variant_limit ?? 200 AS variant_limit
             FROM type::record('product', $id)",
        )
        .bind(("id", product.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ProductRow> = response.take(0).map_err(AppError::from)?;
    let found =
        found.ok_or_else(|| AppError::not_found("products.not_found").on_field("product"))?;

    // One value per attribute, each one live and one this product varies by.
    let mut chosen: Vec<AttributeValue> = Vec::new();
    let mut attributes: Vec<String> = Vec::new();
    for value in &input.values {
        let id = bare(value, "product_attribute_value");
        if chosen.iter().any(|kept| kept.id == id) {
            continue;
        }
        let mut response = handle
            .conn()
            .query(format!(
                "SELECT {VALUE_FIELDS} FROM type::record('product_attribute_value', $id)"
            ))
            .bind(("id", id.clone()))
            .await
            .map_err(AppError::from)?;
        let row: Option<AttributeValue> = response.take(0).map_err(AppError::from)?;
        let row = row.ok_or_else(|| {
            AppError::not_found("products.no_such_attribute_value")
                .with("id", id)
                .on_field("values")
        })?;
        if row.archived {
            return Err(AppError::new("products.attribute_value_archived")
                .with("id", row.id)
                .on_field("values"));
        }
        if attributes.contains(&row.attribute) {
            return Err(AppError::new("products.variant_attribute_twice")
                .with("attribute", row.attribute.clone())
                .on_field("values"));
        }
        attributes.push(row.attribute.clone());
        chosen.push(row);
    }
    let varies_by = of_product(handle, &found.id).await?;
    for attribute in &attributes {
        if !varies_by.contains(attribute) {
            return Err(AppError::new("products.attribute_not_on_product")
                .with("attribute", attribute.clone())
                .on_field("values"));
        }
    }
    let mut ids: Vec<String> = chosen.iter().map(|value| value.id.clone()).collect();
    ids.sort();
    let key = ids.join("|");

    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {VARIANT_FIELDS} FROM product_variant
             WHERE product = type::record('product', $product)
               AND combination_key = $key ORDER BY id LIMIT 1"
        ))
        .bind(("product", product.clone()))
        .bind(("key", key))
        .await
        .map_err(AppError::from)?;
    let already: Option<Variant> = response.take(0).map_err(AppError::from)?;
    if let Some(found) = already {
        if found.archived {
            return Err(AppError::new("products.variant_archived")
                .with("code", found.code)
                .on_field("values"));
        }
        if existing_is_an_answer {
            return Ok(found);
        }
        return Err(AppError::new("products.variant_exists")
            .with("code", found.code)
            .on_field("values"));
    }

    let price_extra = input.price_extra.unwrap_or(0);
    let cost = input.cost.unwrap_or(0);
    if price_extra < 0 {
        return Err(AppError::new("products.variant_amount").on_field("priceExtra"));
    }
    if cost < 0 {
        return Err(AppError::new("products.variant_amount").on_field("cost"));
    }
    let code = match input.code.as_deref().map(str::trim) {
        Some(code) if !code.is_empty() => code.to_string(),
        _ => made_code(&found.sku, &chosen),
    };
    let id = ids::new_id();
    let values: Vec<String> = chosen.iter().map(|value| value.id.clone()).collect();
    let mut committed = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('product', $product)
                 SET version = version + 1 RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"products.not_found\",\"field\":\"product\"}}'
             }};
             LET $count = array::len(SELECT VALUE id FROM product_variant
                 WHERE product = type::record('product', $product) AND archived = false);
             IF $count >= $limit {{
                 THROW '{{\"code\":\"products.variant_limit\",\"field\":\"values\"}}'
             }};
             CREATE type::record('product_variant', $id) SET
                 product = type::record('product', $product),
                 code = $code,
                 barcode = $barcode,
                 values = array::map($values, |$v| type::record('product_attribute_value', $v)),
                 price_extra = $price_extra,
                 cost = $cost;
             RETURN (SELECT {VARIANT_FIELDS} FROM type::record('product_variant', $id));"
        ))
        .bind("product", product)
        .bind("id", id)
        .bind("code", code)
        .bind("barcode", tidy(input.barcode).unwrap_or_default())
        .bind("values", values)
        .bind("price_extra", price_extra)
        .bind("cost", cost)
        .bind("limit", found.variant_limit)
        .run()
        .await
        .map_err(translated)?;
    let rows: Vec<Variant> = committed.answer().map_err(translated)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::internal("products.variant_not_created"))
}

/// One variant by id, or a refusal a person can act on.
pub async fn get_variant(handle: &Handle, id: &str) -> Result<Variant> {
    let id = bare(id, "product_variant");
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {VARIANT_FIELDS} FROM type::record('product_variant', $id)"
        ))
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Variant> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| {
        AppError::not_found("products.no_such_variant")
            .with("id", id)
            .on_field("id")
    })
}

/// Put a variant away. It is not deleted: a stock move or a line will name it.
pub async fn archive_variant(handle: &Handle, id: &str, version: i64) -> Result<Variant> {
    set_variant_archived(handle, id, version, true).await
}

/// The way back.
pub async fn restore_variant(handle: &Handle, id: &str, version: i64) -> Result<Variant> {
    set_variant_archived(handle, id, version, false).await
}

async fn set_variant_archived(
    handle: &Handle,
    id: &str,
    version: i64,
    archived: bool,
) -> Result<Variant> {
    let id = bare(id, "product_variant");
    // The count and the write are one transaction, the way a new variant is
    // counted. Restoring is what adds a live row; putting one away never is.
    // The check is after the write and a refusal rolls the write back, so a
    // variant that was already live is not counted twice.
    let mut committed = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('product_variant', $id)
                 SET archived = $archived, version = version + 1
                 WHERE version = $version
                 RETURN {VARIANT_FIELDS});
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"products.stale\",\"field\":\"version\"}}'
             }};
             IF $archived = false {{
                 LET $product = $moved[0].product;
                 LET $count = array::len(SELECT VALUE id FROM product_variant
                     WHERE product = type::record('product', $product) AND archived = false);
                 LET $limit = (SELECT VALUE variant_limit ?? 200
                     FROM type::record('product', $product))[0];
                 IF $count > $limit {{
                     THROW '{{\"code\":\"products.variant_limit\",\"field\":\"values\"}}'
                 }};
             }};
             RETURN $moved;"
        ))
        .bind("id", id.clone())
        .bind("version", version)
        .bind("archived", archived)
        .run()
        .await
        .map_err(translated)?;
    let rows: Vec<Variant> = committed.answer().map_err(translated)?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::new("products.stale")
            .with("id", id)
            .on_field("version")
    })
}

/// Write the default variant for every product that has none — the migration
/// of spec 187. Nothing moves: the product keeps its SKU, barcode and version,
/// and the variant is a new row that says the same thing. Safe to call at every
/// boot, which is where it is called: a product that already has one is not in
/// the select.
pub async fn ensure_defaults(handle: &Handle) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, sku, barcode ?? '' AS barcode FROM product
             WHERE id NOT IN (SELECT VALUE product FROM product_variant
                              WHERE combination_key = '')",
        )
        .await
        .map_err(AppError::from)?;
    let missing: Vec<DefaultRow> = response.take(0).map_err(AppError::from)?;
    if missing.is_empty() {
        return Ok(0);
    }
    let made = missing.len();
    handle
        .guarded(
            "FOR $p IN $products {
                 CREATE product_variant SET
                     product = type::record('product', $p.id),
                     code = $p.sku,
                     barcode = $p.barcode,
                     values = [],
                     price_extra = 0,
                     cost = 0;
             };",
        )
        .bind("products", missing)
        .run()
        .await?;
    Ok(made)
}

/// A code nobody typed: the product's SKU and the values it is, cut to the
/// length a code may be. A collision is refused by the unique index, so this
/// never silently stands for two variants.
fn made_code(sku: &str, values: &[AttributeValue]) -> String {
    let mut code = sku.trim().to_string();
    if !values.is_empty() {
        let names: Vec<String> = values
            .iter()
            .map(|value| value.value.replace(' ', "-"))
            .collect();
        code = format!("{code}-{}", names.join("-"));
    }
    code.chars().take(64).collect()
}
