//! VAT of issued invoices, summed by the declaration tag each line carries
//! (spec 178, A3).
//!
//! The tag is a label a person set on the rate. It is not a KDV-1 box: those
//! boxes are enterprise filing (spec 186). A line copies the tag when it is
//! written, so this report reads the copy. A line with no tag is left out.
//! An issued line reads the net and VAT it kept when its invoice was issued
//! (`issued_net`, `issued_vat`), so a later change of the tax policy or of
//! the product a formula reads does not move what was declared.
//! A line an older build issued, before its backfill ran, is worked out again
//! in whole minor units. Reading it twice adds nothing.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Serialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::collections::THROUGH_INVOICE;

/// One tag in one currency: the net the VAT was charged on, and the VAT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxByTag {
    pub tag: String,
    pub currency: String,
    pub base: Decimal,
    pub vat: Decimal,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct RawLine {
    tag: String,
    currency: String,
    places: i64,
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    #[serde(default)]
    vat_formula: Option<String>,
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    issued_net: Option<Decimal>,
    #[serde(default)]
    issued_vat: Option<Decimal>,
}

struct Sum {
    base: Decimal,
    vat: Decimal,
    places: u32,
}

/// Issued invoices only. A draft and a cancelled invoice are not in a return.
/// Untagged lines are not in a row. Order is the tag, then the currency.
/// Only invoices of the companies this request sees are summed (spec 189).
pub async fn by_tag(handle: &Handle) -> Result<Vec<TaxByTag>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT declaration_tag AS tag, invoice.currency AS currency,
                    invoice.places AS places, qty, unit_price, discount, vat_rate, vat_formula,
                    IF product = NONE THEN NONE ELSE product.sku END AS product,
                    issued_net, issued_vat
             FROM invoice_line
             WHERE declaration_tag != NONE AND invoice.state = 'issued' AND {THROUGH_INVOICE}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RawLine> = response.take(0).map_err(AppError::from)?;
    let mut sums: BTreeMap<(String, String), Sum> = BTreeMap::new();
    for row in rows {
        let places = u32::try_from(row.places).unwrap_or(2);
        let formula = row
            .vat_formula
            .clone()
            .filter(|text| !text.trim().is_empty());
        let (net, vat) = match (row.issued_net, row.issued_vat, formula.as_deref()) {
            (Some(net), Some(vat), _) => (net, vat),
            (_, _, Some(formula)) => {
                let read = match row.product.as_deref().filter(|sku| !sku.is_empty()) {
                    Some(sku) => {
                        xlarge_module_products::published::formula_facts(handle, sku).await?
                    }
                    None => xlarge_module_products::published::FormulaFacts::zero(),
                };
                crate::tax_engine::formula_line_of(
                    row.qty,
                    row.unit_price,
                    row.discount,
                    row.vat_rate,
                    formula,
                    places,
                    crate::tax_engine::LineFacts {
                        weight: read.weight,
                        volume: read.volume,
                        category: read.category,
                    },
                )?
            }
            (_, _, None) => crate::tax_engine::kdv_line(
                row.qty,
                row.unit_price,
                row.discount,
                row.vat_rate,
                places,
            )?,
        };
        let sum = sums.entry((row.tag, row.currency)).or_insert_with(|| Sum {
            base: Decimal::new(0, places),
            vat: Decimal::new(0, places),
            places,
        });
        sum.base += net;
        sum.vat += vat;
    }
    Ok(sums
        .into_iter()
        .map(|((tag, currency), sum)| {
            let mut base = sum.base;
            let mut vat = sum.vat;
            base.rescale(sum.places);
            vat.rescale(sum.places);
            TaxByTag {
                tag,
                currency,
                base,
                vat,
            }
        })
        .collect())
}
