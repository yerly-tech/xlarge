use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::lookup::{ProductRef, REF_FIELDS};

use crate::gs1::Barcode;

/// What a scanner read: a plain code, a GS1-128 or DataMatrix element string,
/// or an in-store weight or price barcode (spec 178).
pub fn read_barcode(code: &str) -> Barcode {
    crate::gs1::read(code)
}

/// Every product whose SKU or barcode is this code, in SKU order, and every
/// product that owns a variant whose own code or barcode is this code.
///
/// A list, because a code on a label may be one product's SKU and another's
/// barcode, and naming only the first would be an answer that looks right and
/// is wrong half the time. A variant's own code is the same kind of answer:
/// `variant` names that row, so a caller does not have to guess which size
/// the label was. The default variant is the product itself and leaves
/// `variant` empty.
///
/// A GS1 element string is looked up by the GTIN it carries (and by the EAN-13
/// that GTIN is, when its indicator digit is zero), not by the whole string.
/// A weight or price barcode is looked up by its seven-digit item key.
pub async fn by_sku_or_barcode(handle: &Handle, code: &str) -> Result<Vec<ProductRef>> {
    let read = crate::gs1::read(code);
    let primary = read.keys.first().cloned().unwrap_or_default();
    let alt = read.keys.get(1).cloned().unwrap_or_else(|| primary.clone());
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS}, sku_key FROM product
             WHERE sku_key = fn::fold_key($code) OR barcode_key = fn::fold_key($code)
                OR sku_key = fn::fold_key($alt) OR barcode_key = fn::fold_key($alt)
             ORDER BY sku_key;
             SELECT record::id(id) AS id, record::id(product) AS product,
                    (barcode_key = fn::fold_key($code) OR barcode_key = fn::fold_key($alt))
                        AS by_barcode,
                    combination_key = '' AS is_default
             FROM product_variant
             WHERE code_key = fn::fold_key($code) OR barcode_key = fn::fold_key($code)
                OR code_key = fn::fold_key($alt) OR barcode_key = fn::fold_key($alt)"
        ))
        .bind(("code", primary))
        .bind(("alt", alt))
        .await
        .map_err(AppError::from)?;
    let products: Vec<Listed> = response.take(0).map_err(AppError::from)?;
    let mut named: Vec<VariantNamed> = response.take(1).map_err(AppError::from)?;
    // A barcode match names the variant even when a code match found another.
    named.sort_by_key(|row| row.by_barcode);
    let mut hits: Vec<(String, ProductRef)> =
        products.into_iter().map(|row| row.into_ref(None)).collect();
    for row in named {
        if row.is_default && hits.iter().any(|(_, product)| product.id == row.product) {
            continue;
        }
        if let Some(hit) = hits
            .iter_mut()
            .find(|(_, product)| product.id == row.product)
        {
            if !row.is_default {
                hit.1.variant = Some(row.id);
            }
            continue;
        }
        let Some(listed) = listed_product(handle, &row.product).await? else {
            continue;
        };
        let variant = if row.is_default { None } else { Some(row.id) };
        hits.push(listed.into_ref(variant));
    }
    hits.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(hits.into_iter().map(|(_, product)| product).collect())
}

/// A product row plus the folded SKU the list is ordered by.
#[derive(Debug, Deserialize, SurrealValue)]
struct Listed {
    sku_key: String,
    id: String,
    sku: String,
    name: String,
    unit: String,
}

impl Listed {
    fn into_ref(self, variant: Option<String>) -> (String, ProductRef) {
        (
            self.sku_key,
            ProductRef {
                id: self.id,
                sku: self.sku,
                name: self.name,
                unit: self.unit,
                variant,
            },
        )
    }
}

/// One variant a scan named.
#[derive(Debug, Deserialize, SurrealValue)]
struct VariantNamed {
    id: String,
    product: String,
    by_barcode: bool,
    is_default: bool,
}

async fn listed_product(handle: &Handle, id: &str) -> Result<Option<Listed>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS}, sku_key FROM type::record('product', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Listed> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}
