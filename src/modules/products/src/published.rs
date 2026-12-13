//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. This is the Rust half — read-only lookups that turn
//! what a person types into the product another module links to — and the
//! other half is `[publishes] fields` in `module.toml`, the columns another
//! module may read through that link.
//!
//! A lookup runs **before** the caller's write, and that is enough: whatever
//! must still be true at write time is checked in the write, by the schema.
//! `stock_move.product` is a `record<product>` asserting the row exists, so a
//! product that vanished between the lookup and the write is refused there.
//!
//! Absent is `None` or an empty list, never a refusal. The caller knows which
//! of its own fields the code came from, and names its own refusal.
//!
//! What "the same code" means stays here. A SKU is matched through
//! `fn::fold_key`, the fold this module's unique index is built on, so a
//! Turkish code typed in capitals finds the product whose index holds it.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A product, as much of it as another module needs to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct ProductRef {
    pub id: String,
    pub sku: String,
    pub name: String,
    /// The id of the unit it is counted in, so a caller that turns a quantity
    /// into this product's unit can check, in its own write, that the unit is
    /// still the one it counted in.
    pub unit: String,
    /// Set when a scan named this variant's own code or barcode. Absent when
    /// the code is the product's SKU or barcode, and on a lookup that did
    /// not scan. A caller that only needed the product leaves it unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[surreal(default)]
    pub variant: Option<String>,
}

const REF_FIELDS: &str =
    "record::id(id) AS id, sku, name, IF unit = NONE THEN '' ELSE record::id(unit) END AS unit";

/// Every product a counter may sell, in SKU order: the catalogue a public menu
/// is drawn from (spec 178, A52). A service is left out; only goods are
/// ordered. A caller prices each through the module that owns prices.
pub async fn catalogue(handle: &Handle) -> Result<Vec<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM product
             WHERE archived = false AND kind != 'service'
             ORDER BY sku"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The product a SKU names.
pub async fn by_sku(handle: &Handle, sku: &str) -> Result<Option<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM product WHERE sku_key = fn::fold_key($sku) LIMIT 1"
        ))
        .bind(("sku", sku.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ProductRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Weight, volume and the category code a tax formula reads (spec 196).
///
/// Zero when the SKU is blank or names nothing. `category` is the category's
/// `formula_code`, not its name: the formula engine takes a decimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct FormulaFacts {
    pub weight: Decimal,
    pub volume: Decimal,
    pub category: Decimal,
}

impl FormulaFacts {
    pub fn zero() -> Self {
        Self {
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
        }
    }
}

pub async fn formula_facts(handle: &Handle, sku: &str) -> Result<FormulaFacts> {
    let sku = sku.trim();
    if sku.is_empty() {
        return Ok(FormulaFacts::zero());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT type::decimal(weight ?? 0) AS weight,
                    type::decimal(volume ?? 0) AS volume,
                    type::decimal(IF category = NONE THEN 0 ELSE category.formula_code ?? 0 END)
                        AS category
             FROM product WHERE sku_key = fn::fold_key($sku) LIMIT 1",
        )
        .bind(("sku", sku.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<FormulaFacts> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().unwrap_or_else(FormulaFacts::zero))
}

pub use crate::gs1::Barcode;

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

/// How many of a product's own unit one of its conversion unit is: the
/// formula, read and worked out, and required to be a positive number.
///
/// A formula with no names in it, so it needs nothing and every conversion is
/// proportional (ADR 0020). Zero or less is `products.conversion_not_positive`;
/// a formula that names something is the engine's own
/// `formula.missing_variable`.
pub fn per_unit(formula: &str) -> Result<Decimal> {
    let value = xlarge_platform::formula::Expression::parse(formula)?
        .evaluate(&std::collections::BTreeMap::new())?;
    if value <= Decimal::ZERO {
        return Err(AppError::new("products.conversion_not_positive").with("value", value));
    }
    Ok(value)
}

/// A quantity counted in `unit`, in the product's own unit.
///
/// Three ways, the first that fits: the product's own unit, as it is; a unit
/// of the same kind, through uom's factors; a unit of the conversion's kind,
/// through uom's factors into the conversion unit and then the product's
/// formula — 500 ML of a product kept in KG with `{L, 1.1}` is 0.5 L and so
/// 0.55 KG. Nothing else converts, and saying so is `products.no_conversion`.
///
/// **Not a lookup, and it refuses.** The header's rule — absent is `None`,
/// never a refusal — is for turning a code into an id; this is arithmetic a
/// caller asks for, and its refusals are the answer. Stock converts through it
/// and names nothing of products but the SKU a person typed.
///
/// The stored formula is read again on every use, so a row written some other
/// way is a named refusal here, never a wrong number.
/// A quantity said in a product's own unit, with which unit that is and
/// whether a conversion happened to say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub qty: Decimal,
    /// The own unit it is in: the id, to check at write time that it is still
    /// the product's, and the code, to say it.
    pub unit: String,
    pub code: String,
    /// False when the quantity was already in the own unit: nothing was
    /// worked out, so there is nothing for a caller to cut.
    pub converted: bool,
}

pub async fn in_own_unit(
    handle: &Handle,
    product: &str,
    qty: Decimal,
    unit: &str,
) -> Result<Counted> {
    use xlarge_module_uom::published::{convert, unit_ref};
    let mut response = handle
        .conn()
        .query(
            "SELECT unit.code AS unit,
                    IF conversion_unit = NONE THEN NONE ELSE conversion_unit.code END AS through,
                    conversion_formula AS formula
             FROM type::record('product', $product)",
        )
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Owned> = response.take(0).map_err(AppError::from)?;
    let owned = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("products.not_found"))?;
    let asked = unit_ref(handle, unit).await?.ok_or_else(|| {
        AppError::new("products.no_such_unit")
            .on_field("unit")
            .with("unit", unit)
    })?;
    let own = unit_ref(handle, &owned.unit)
        .await?
        .ok_or_else(|| AppError::internal("products.own_unit_missing"))?;
    let counted = |qty: Decimal, converted: bool| Counted {
        qty,
        unit: own.id.clone(),
        code: own.code.clone(),
        converted,
    };
    if asked.id == own.id {
        return Ok(counted(qty, false));
    }
    if asked.category == own.category {
        return Ok(counted(convert(qty, &asked, &own)?, true));
    }
    let no_conversion = || {
        AppError::new("products.no_conversion")
            .on_field("unit")
            .with("from", &asked.code)
            .with("to", &own.code)
    };
    let (Some(through), Some(formula)) = (owned.through, owned.formula) else {
        return Err(no_conversion());
    };
    let through = unit_ref(handle, &through)
        .await?
        .ok_or_else(no_conversion)?;
    if asked.category != through.category {
        return Err(no_conversion());
    }
    let in_through = convert(qty, &asked, &through)?;
    Ok(counted(
        xlarge_platform::formula::multiply(in_through, per_unit(&formula)?)?,
        true,
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
struct Owned {
    unit: String,
    through: Option<String>,
    formula: Option<String>,
}

/// The code of the unit a product is counted in, as a document writes it
/// beside a quantity: a quote's line (spec 013).
pub async fn unit_code(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE unit.code FROM type::record('product', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// What kind of thing a product is (spec 015): `stocked`, `consumable` or
/// `service`; a product written before kinds existed is stocked.
pub async fn kind_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE kind ?? 'stocked' FROM type::record('product', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// The category a product sits in, by id. None when it has none, and none
/// when there is no such product. Stock's putaway reads this rather than
/// the product table (spec 181).
pub async fn category_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        category: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT IF category = NONE THEN NONE ELSE record::id(category) END AS category
             FROM type::record('product', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().and_then(|row| row.category))
}

/// Whether this category id is one the workspace has. Stock's putaway names a
/// category and must not read the product tables itself (spec 181).
pub async fn category_exists(handle: &Handle, id: &str) -> Result<bool> {
    let id = id.trim().trim_start_matches("product_category:");
    if id.is_empty() {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('product_category', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// A product by its id; none when there is no such product.
pub async fn by_id(handle: &Handle, id: &str) -> Result<Option<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM type::record('product', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ProductRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// A product brought from a load that has already checked the row (spec 164).
/// Answers its id. The SKU is the internal reference, and it is not changed
/// again.
pub struct Brought {
    pub sku: String,
    pub name: String,
    pub barcode: Option<String>,
    pub customs_code: Option<String>,
    pub kind: String,
    pub unit: String,
}

pub async fn bring(handle: &Handle, brought: Brought) -> Result<String> {
    let made = crate::actions::create(
        handle,
        crate::model::NewRecord {
            sku: brought.sku,
            name: brought.name,
            barcode: brought.barcode,
            customs_code: brought.customs_code,
            kind: Some(brought.kind),
            unit: brought.unit,
        },
    )
    .await?;
    Ok(made.id)
}

/// A product's customs tariff code (GTIP), which an export invoice's line
/// carries (spec 020).
pub async fn customs_code_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE customs_code FROM type::record('product', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().flatten().next())
}

/// The accounts and the tax in force for a product: its own where it has one,
/// otherwise its category's (spec 178).
///
/// Absent is `None`, never a refusal, when there is no such product. A product
/// that is there and has neither its own nor a category's answers with empty
/// fields inside `Some`. Codes only: this does not read the chart or the tax
/// table, and posting a sale does not call it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    pub category: Option<String>,
    pub income_account: Option<String>,
    pub expense_account: Option<String>,
    pub tax: Option<String>,
}

pub async fn accounts_of(handle: &Handle, id: &str) -> Result<Option<Accounts>> {
    match crate::actions::get(handle, id).await {
        Ok(product) => Ok(Some(Accounts {
            category: product.category,
            income_account: product.income_account,
            expense_account: product.expense_account,
            tax: product.tax,
        })),
        Err(err) if err.code == "products.not_found" => Ok(None),
        Err(err) => Err(err),
    }
}

/// A combo's choice and the split of its price (spec 178). Another module
/// asks here and does not read the combo tables.
pub use crate::combos::{ComboPick, chosen, spread};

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
