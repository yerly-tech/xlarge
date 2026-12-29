//! A grid of one product's two attributes on a sales order (spec 187).
//!
//! Quantities typed at once become lines. A cell left empty, or set to zero,
//! is skipped. A combination that has no variant yet is written the first
//! time a quantity names it. The price is the list price plus that variant's
//! extra, the same way one line is priced.

use rust_decimal::Decimal;
use serde::Deserialize;
use xlarge_module_products::published::{self as products, MatrixGrid};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::model::NewLine;
use crate::orders::{self, Order};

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

/// The cells to turn into lines on one order.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyMatrix {
    pub id: String,
    pub product: String,
    #[serde(default)]
    pub cells: Vec<MatrixCell>,
}

/// The two axes of a product. One attribute, or three, is not a grid.
pub async fn order_matrix(ctx: &Ctx, ask: MatrixAsk) -> Result<MatrixGrid> {
    let handle = ctx.handle();
    let code = ask.product.trim();
    let product = products::by_sku(handle, code).await?.ok_or_else(|| {
        AppError::not_found("sales.no_such_product")
            .with("product", code)
            .on_field("product")
    })?;
    products::matrix_of(handle, &product).await
}

/// Each filled cell becomes a line. An empty grid adds nothing.
pub async fn apply_matrix(ctx: &Ctx, input: ApplyMatrix) -> Result<Order> {
    let handle = ctx.handle();
    let code = input.product.trim();
    let product = products::by_sku(handle, code).await?.ok_or_else(|| {
        AppError::not_found("sales.no_such_product")
            .with("product", code)
            .on_field("product")
    })?;
    // The grid is checked before any line is written, so a product with one
    // attribute adds nothing.
    products::matrix_of(handle, &product).await?;
    let wanted = filled(&input.cells)?;
    for cell in wanted {
        let variant = products::variant_on_use(handle, &product.id, cell.values).await?;
        orders::add_line(
            ctx,
            NewLine {
                id: input.id.clone(),
                version: None,
                panel: None,
                product: Some(product.sku.clone()),
                variant: Some(variant.id),
                description: None,
                qty: cell.qty,
                unit: None,
                unit_price: None,
                discount: None,
                vat_code: None,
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
        if cell.qty.is_sign_negative() || cell.qty > Decimal::from(1_000_000_000_i64) {
            return Err(
                AppError::new("sales.qty_out_of_range").on_field(format!("cells.{index}.qty"))
            );
        }
        wanted.push(cell.clone());
    }
    if wanted.is_empty() {
        return Err(AppError::new("sales.matrix_empty").on_field("cells"));
    }
    Ok(wanted)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.order_matrix",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The two attributes of a product, as the rows and columns of a grid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: MatrixAsk = xlarge_platform::wire::read(input)?;
                    crate::actions::out(order_matrix(&ctx, ask).await?)
                })
            },
        },
        ActionDef {
            name: "sales.apply_matrix",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add one line for each quantity typed on a product's grid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyMatrix = xlarge_platform::wire::read(input)?;
                    crate::actions::out(apply_matrix(&ctx, input).await?)
                })
            },
        },
    ]
}
