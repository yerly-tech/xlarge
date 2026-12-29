//! A grid of one product's two attributes on a purchase order (spec 187).
//!
//! Quantities typed at once become lines. A cell left empty, or set to zero,
//! is skipped. A combination that has no variant yet is written the first
//! time a quantity names it. The price is the supplier's price plus that
//! variant's extra, the same way one line is priced. The VAT is the one the
//! form names, because a purchase line cannot guess it.

use rust_decimal::Decimal;
use serde::Deserialize;
use xlarge_module_products::published::{self as products, MatrixGrid};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::model::{NewLine, Order};
use crate::orders;

/// The product a grid is asked for, by its SKU.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatrixAsk {
    pub product: String,
}

/// One cell: the two attribute values, and how many of that combination.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatrixCell {
    pub values: Vec<String>,
    pub qty: Decimal,
}

/// The cells to turn into lines on one order, at one buying VAT rate.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyMatrix {
    pub id: String,
    pub product: String,
    pub vat_code: String,
    #[serde(default)]
    pub cells: Vec<MatrixCell>,
}

/// The two axes of a product. One attribute, or three, is not a grid.
pub async fn order_matrix(ctx: &Ctx, ask: MatrixAsk) -> Result<MatrixGrid> {
    let handle = ctx.handle();
    let product = products::by_sku(handle, ask.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    products::matrix_of(handle, &product).await
}

/// Each filled cell becomes a line. An empty grid adds nothing.
///
/// The typed unit price is zero so the supplier's price, plus the variant's
/// extra, is what the line keeps.
pub async fn apply_matrix(ctx: &Ctx, input: ApplyMatrix) -> Result<Order> {
    let handle = ctx.handle();
    let product = products::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    products::matrix_of(handle, &product).await?;
    let wanted = filled(&input.cells)?;
    for cell in wanted {
        let variant = products::variant_on_use(handle, &product.id, cell.values).await?;
        orders::add_line(
            ctx,
            NewLine {
                id: input.id.clone(),
                product: product.sku.clone(),
                variant: Some(variant.id),
                qty: cell.qty,
                unit: None,
                unit_price: Decimal::ZERO,
                discount: None,
                expected_on: None,
                vat_code: input.vat_code.clone(),
                description: None,
            },
        )
        .await?;
    }
    orders::get(handle, &input.id).await
}

/// The cells that name a quantity. Zero is an empty cell. A negative quantity
/// is refused before any line is written.
fn filled(cells: &[MatrixCell]) -> Result<Vec<MatrixCell>> {
    let mut wanted = Vec::new();
    for (index, cell) in cells.iter().enumerate() {
        if cell.qty.is_zero() {
            continue;
        }
        if cell.qty.is_sign_negative() {
            return Err(AppError::new("purchase.quantity_must_be_positive")
                .on_field(format!("cells.{index}.qty")));
        }
        wanted.push(cell.clone());
    }
    if wanted.is_empty() {
        return Err(AppError::new("purchase.matrix_empty").on_field("cells"));
    }
    Ok(wanted)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "purchase.order_matrix",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The two attributes of a product, as the rows and columns of a grid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: MatrixAsk = xlarge_platform::wire::read(input)?;
                    crate::actions::out(&order_matrix(&ctx, ask).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.apply_matrix",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add one line for each quantity typed on a product's grid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyMatrix = xlarge_platform::wire::read(input)?;
                    crate::actions::out(&apply_matrix(&ctx, input).await?)
                })
            },
        },
    ]
}
