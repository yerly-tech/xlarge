use std::collections::BTreeMap;

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// One value the shop can filter a list by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterValue {
    pub id: String,
    pub label: String,
}

/// One attribute, and the live values products in this list actually use.
///
/// A product that has only its default variant adds nothing here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterAxis {
    pub name: String,
    pub values: Vec<FilterValue>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Varying {
    product: String,
    values: Vec<VaryBit>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct VaryBit {
    id: String,
    label: String,
    attribute: String,
    archived: bool,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AttributeName {
    id: String,
    name: String,
}

/// Live variants that name at least one value, for these products only.
async fn varying(handle: &Handle, products: &[String]) -> Result<Vec<Varying>> {
    if products.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(product) AS product,
                    array::map(values, |$v| {
                        id: record::id($v),
                        label: $v.value,
                        attribute: record::id($v.attribute),
                        archived: $v.archived
                    }) AS values
             FROM product_variant
             WHERE archived = false
               AND array::len(values) > 0
               AND record::id(product) IN $ids",
        )
        .bind(("ids", products.to_vec()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Product ids, in the order given, that have one live variant carrying every
/// named value. An empty value list is every product given back. A product
/// with only its default variant matches nothing once a value is named.
pub async fn carrying(
    handle: &Handle,
    products: &[String],
    values: &[String],
) -> Result<Vec<String>> {
    let wanted = tidy_ids(values);
    if wanted.is_empty() {
        return Ok(products.to_vec());
    }
    let rows = varying(handle, products).await?;
    let mut matched = Vec::new();
    for product in products {
        let hit = rows.iter().any(|row| {
            row.product == *product
                && wanted
                    .iter()
                    .all(|want| row.values.iter().any(|bit| bit.id == *want))
        });
        if hit && !matched.iter().any(|id| id == product) {
            matched.push(product.clone());
        }
    }
    Ok(matched)
}

/// The attributes a shop list can offer, from the live variants of these
/// products. Archived values are left out. Names are in alphabetical order.
pub async fn filter_axes(handle: &Handle, products: &[String]) -> Result<Vec<FilterAxis>> {
    let rows = varying(handle, products).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name FROM product_attribute
             WHERE archived = false",
        )
        .await
        .map_err(AppError::from)?;
    let names: Vec<AttributeName> = response.take(0).map_err(AppError::from)?;
    let mut by_attribute: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for row in rows {
        for bit in row.values {
            if bit.archived {
                continue;
            }
            let Some(attribute) = names.iter().find(|name| name.id == bit.attribute) else {
                continue;
            };
            by_attribute
                .entry(attribute.name.clone())
                .or_default()
                .insert(bit.id, bit.label);
        }
    }
    Ok(by_attribute
        .into_iter()
        .map(|(name, values)| {
            let mut values: Vec<FilterValue> = values
                .into_iter()
                .map(|(id, label)| FilterValue { id, label })
                .collect();
            values.sort_by(|left, right| {
                left.label
                    .cmp(&right.label)
                    .then_with(|| left.id.cmp(&right.id))
            });
            FilterAxis { name, values }
        })
        .filter(|axis| !axis.values.is_empty())
        .collect())
}

/// Ids a shop address may name: the unreserved letters a value id is made of.
fn tidy_ids(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty()
            || !value
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || letter == '_' || letter == '-')
        {
            continue;
        }
        if !out.iter().any(|have| have == value) {
            out.push(value.to_string());
        }
    }
    out
}
