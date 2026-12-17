use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::lookup::{ProductRef, REF_FIELDS, by_id};

/// One attribute on the shop's picker, with the values a visitor can choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopAxis {
    pub name: String,
    pub values: Vec<ShopValue>,
}

/// One value of one attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopValue {
    pub id: String,
    pub label: String,
}

/// A live variant the shop can price. `values` are the attribute value ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopVariant {
    pub id: String,
    pub price_extra: i64,
    pub is_default: bool,
    pub values: Vec<String>,
}

/// The axes and live variants of a product that actually varies.
///
/// None when the product has only its default variant: the shop page stays
/// as it is today (spec 187). Archived attributes and values are left out.
pub async fn for_shop(
    handle: &Handle,
    product: &str,
) -> Result<Option<(Vec<ShopAxis>, Vec<ShopVariant>)>> {
    let rows = crate::variants::live(handle, product, false).await?;
    if !rows.iter().any(|row| !row.is_default) {
        return Ok(None);
    }
    let attribute_ids = crate::variants::of_product(handle, product).await?;
    let mut axes = Vec::new();
    for id in attribute_ids {
        let attribute = match crate::variants::get_attribute(handle, &id).await {
            Ok(row) if !row.archived => row,
            Ok(_) => continue,
            Err(err) if err.code == "products.no_such_attribute" => continue,
            Err(err) => return Err(err),
        };
        let values: Vec<ShopValue> = attribute
            .values
            .into_iter()
            .filter(|value| !value.archived)
            .map(|value| ShopValue {
                id: value.id,
                label: value.value,
            })
            .collect();
        if values.is_empty() {
            continue;
        }
        axes.push(ShopAxis {
            name: attribute.name,
            values,
        });
    }
    if axes.is_empty() {
        return Ok(None);
    }
    let variants = rows
        .into_iter()
        .map(|row| ShopVariant {
            id: row.id,
            price_extra: row.price_extra,
            is_default: row.is_default,
            values: row.values.into_iter().map(|value| value.id).collect(),
        })
        .collect();
    Ok(Some((axes, variants)))
}

/// One axis of a matrix: an attribute and the values a person can type against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixAxis {
    pub name: String,
    pub values: Vec<MatrixValue>,
}

/// One value along an axis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixValue {
    pub id: String,
    pub label: String,
}

/// A product's two attributes, as the rows and columns of one grid (spec 187).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixGrid {
    pub product: String,
    pub sku: String,
    pub rows: MatrixAxis,
    pub columns: MatrixAxis,
}

/// The grid for a product that varies by exactly two attributes.
///
/// Anything else is `products.matrix_needs_two`: one attribute is a line, and
/// three do not fit a grid. Archived attributes and values are left out.
pub async fn matrix_of(handle: &Handle, product: &ProductRef) -> Result<MatrixGrid> {
    let ids = crate::variants::of_product(handle, &product.id).await?;
    let mut axes = Vec::new();
    for id in ids {
        let attribute = match crate::variants::get_attribute(handle, &id).await {
            Ok(row) if !row.archived => row,
            Ok(_) => continue,
            Err(err) if err.code == "products.no_such_attribute" => continue,
            Err(err) => return Err(err),
        };
        let values: Vec<MatrixValue> = attribute
            .values
            .into_iter()
            .filter(|value| !value.archived)
            .map(|value| MatrixValue {
                id: value.id,
                label: value.value,
            })
            .collect();
        if values.is_empty() {
            continue;
        }
        axes.push(MatrixAxis {
            name: attribute.name,
            values,
        });
    }
    if axes.len() != 2 {
        return Err(AppError::new("products.matrix_needs_two").on_field("product"));
    }
    let columns = axes.remove(1);
    let rows = axes.remove(0);
    Ok(MatrixGrid {
        product: product.id.clone(),
        sku: product.sku.clone(),
        rows,
        columns,
    })
}

/// What the shop shows of a product besides the listing (spec 191).
///
/// Pictures are addresses. An empty gallery is an empty list. Alternatives
/// and accessories are the other product, whether this product wrote the link
/// or the other one did. An archived product is left out: the shop does not
/// offer it. Absent is not a refusal when the product is missing: the caller
/// is showing a page it already found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Showroom {
    pub description: Option<String>,
    pub images: Vec<String>,
    pub alternatives: Vec<ProductRef>,
    pub accessories: Vec<ProductRef>,
}

pub async fn showroom(handle: &Handle, id: &str) -> Result<Option<Showroom>> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        description: Option<String>,
        images: Vec<String>,
    }
    let id = id.trim().trim_start_matches("product:");
    if id.is_empty() || by_id(handle, id).await?.is_none() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT website_description AS description, website_images ?? [] AS images
             FROM type::record('product', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let Some(head) = head else {
        return Ok(None);
    };
    Ok(Some(Showroom {
        description: head.description,
        images: head.images,
        alternatives: related(handle, id, "alternative").await?,
        accessories: related(handle, id, "accessory").await?,
    }))
}

async fn related(handle: &Handle, id: &str, kind: &str) -> Result<Vec<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM product
             WHERE archived = false AND (
                 id IN (SELECT VALUE other FROM product_related
                        WHERE kind = $kind AND product = type::record('product', $id))
                 OR id IN (SELECT VALUE product FROM product_related
                           WHERE kind = $kind AND other = type::record('product', $id))
             )
             ORDER BY sku"
        ))
        .bind(("id", id.to_string()))
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
