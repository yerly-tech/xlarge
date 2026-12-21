use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::lookup::by_id;

/// A variant, as much as another module needs to name it on a line or a move
/// (spec 187). Sales, purchase and stock ask here and do not read the table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct VariantRef {
    pub id: String,
    pub product: String,
    pub code: String,
    /// Added to the product's price, in whole kuruş.
    pub price_extra: i64,
    /// What one of this variant costs, in whole kuruş.
    pub cost: i64,
    /// The combination with no values: the product itself.
    pub is_default: bool,
    pub archived: bool,
}

const VARIANT_REF: &str = "record::id(id) AS id, record::id(product) AS product, code, \
     price_extra, cost, \
     IF combination_key = '' THEN true ELSE false END AS is_default, archived";

fn as_variant_ref(row: crate::model::Variant) -> VariantRef {
    VariantRef {
        id: row.id,
        product: row.product,
        code: row.code,
        price_extra: row.price_extra,
        cost: row.cost,
        is_default: row.is_default,
        archived: row.archived,
    }
}

/// The default variant of a product: the product itself. Written if it is
/// missing, so a product made around the back still has one. None when there
/// is no such product.
pub async fn default_variant(handle: &Handle, product: &str) -> Result<Option<VariantRef>> {
    let product = product.trim().trim_start_matches("product:");
    if product.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {VARIANT_REF} FROM product_variant
             WHERE product = type::record('product', $product)
               AND combination_key = '' ORDER BY id LIMIT 1"
        ))
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<VariantRef> = response.take(0).map_err(AppError::from)?;
    if found.is_some() {
        return Ok(found);
    }
    if by_id(handle, product).await?.is_none() {
        return Ok(None);
    }
    let made = crate::variants::first_use(
        handle,
        crate::model::VariantPick {
            product: product.to_string(),
            values: Vec::new(),
        },
    )
    .await?;
    Ok(Some(as_variant_ref(made)))
}

/// The variant an id names. None when there is no such variant.
pub async fn variant_named(handle: &Handle, id: &str) -> Result<Option<VariantRef>> {
    let id = id.trim().trim_start_matches("product_variant:");
    if id.is_empty() {
        return Ok(None);
    }
    match crate::variants::get_variant(handle, id).await {
        Ok(row) => Ok(Some(as_variant_ref(row))),
        Err(err) if err.code == "products.no_such_variant" => Ok(None),
        Err(err) => Err(err),
    }
}

/// The variant a line names, or the product's default when none is named.
/// None when there is no such product, and none when a named id is not a
/// variant of this product: the caller names its own refusal.
pub async fn variant_for(
    handle: &Handle,
    product: &str,
    asked: Option<&str>,
) -> Result<Option<VariantRef>> {
    let product = product.trim().trim_start_matches("product:");
    match asked.map(str::trim).filter(|id| !id.is_empty()) {
        None => default_variant(handle, product).await,
        Some(id) => {
            let found = variant_named(handle, id).await?;
            Ok(found.filter(|row| row.product == product))
        }
    }
}

/// The variant of these values, written the first time they are used.
///
/// An archived combination is refused, because it was put away on purpose.
/// The caller has already decided the combination belongs on a line (spec 187).
pub async fn variant_on_use(
    handle: &Handle,
    product: &str,
    values: Vec<String>,
) -> Result<VariantRef> {
    let made = crate::variants::first_use(
        handle,
        crate::model::VariantPick {
            product: product.to_string(),
            values,
        },
    )
    .await?;
    Ok(as_variant_ref(made))
}

/// A variant a till can sell: its code, its barcode and the words that name
/// the combination. The default variant's label is empty, because it is the
/// product itself (spec 187).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct VariantChoice {
    pub id: String,
    pub product: String,
    pub code: String,
    pub barcode: String,
    pub label: String,
    /// Added to the product's price, in whole kuruş.
    pub price_extra: i64,
    pub is_default: bool,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ChoiceRow {
    id: String,
    product: String,
    code: String,
    barcode: Option<String>,
    values: Vec<crate::model::VariantValue>,
    price_extra: i64,
    is_default: bool,
}

fn as_choice(row: ChoiceRow) -> VariantChoice {
    let label = if row.is_default {
        String::new()
    } else {
        row.values
            .iter()
            .map(|value| value.value.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    VariantChoice {
        id: row.id,
        product: row.product,
        code: row.code,
        barcode: row.barcode.unwrap_or_default(),
        label,
        price_extra: row.price_extra,
        is_default: row.is_default,
    }
}

const CHOICE_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, code, barcode, \
     array::map(values, |$v| { id: record::id($v), value: $v.value, \
         attribute: record::id($v.attribute) }) AS values, \
     price_extra, IF combination_key = '' THEN true ELSE false END AS is_default";

/// Every live variant whose code or barcode is this scan, in code order.
///
/// Absent is an empty list. A product's own SKU is its default variant's
/// code, so a scan of the product comes back as that default; the caller
/// decides whether that opens a picker.
pub async fn variant_by_scan(handle: &Handle, code: &str) -> Result<Vec<VariantChoice>> {
    let read = crate::gs1::read(code);
    let primary = read.keys.first().cloned().unwrap_or_default();
    let alt = read.keys.get(1).cloned().unwrap_or_else(|| primary.clone());
    if primary.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CHOICE_FIELDS} FROM product_variant
             WHERE archived = false
               AND (code_key = fn::fold_key($code) OR barcode_key = fn::fold_key($code)
                 OR code_key = fn::fold_key($alt) OR barcode_key = fn::fold_key($alt))
             ORDER BY code"
        ))
        .bind(("code", primary))
        .bind(("alt", alt))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ChoiceRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().map(as_choice).collect())
}

/// One product's live variants, default first.
pub async fn variants_of(handle: &Handle, product: &str) -> Result<Vec<VariantChoice>> {
    let rows = crate::variants::live(handle, product, false).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            as_choice(ChoiceRow {
                id: row.id,
                product: row.product,
                code: row.code,
                barcode: row.barcode,
                values: row.values,
                price_extra: row.price_extra,
                is_default: row.is_default,
            })
        })
        .collect())
}
