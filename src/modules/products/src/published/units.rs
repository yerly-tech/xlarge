use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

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
