//! What this module publishes (spec 092): work centres, bills of materials,
//! and the orders that make goods by them.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

mod definitions;
mod subjects;

pub use definitions::definitions;
pub use subjects::SUBJECTS;

/// Whether one of a row's words holds what was typed into its picker, both
/// folded as an import's headers are, the Turkish I's made one.
fn holds(page: &Page, words: &[&str]) -> bool {
    page.searched().is_none_or(|typed| {
        let typed = xlarge_platform::import::fold(typed);
        words
            .iter()
            .any(|word| xlarge_platform::import::fold(word).contains(&typed))
    })
}

pub(crate) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

use xlarge_platform::registry::WriteCompany;

pub const WRITE_COMPANIES: &[WriteCompany] = &[
    WriteCompany {
        action: "manufacturing.make",
        // The bill's own screen sends it as `id`.
        fields: &["bill", "id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let named = if input["bill"].is_null() {
                    "id"
                } else {
                    "bill"
                };
                let bill: String = xlarge_platform::wire::read(input[named].clone())?;
                Ok(Some(
                    crate::making::bill_row(ctx.handle(), &bill).await?.company,
                ))
            })
        },
    },
    // The order is named by its number or its id.
    WriteCompany {
        action: "manufacturing.open_batch",
        fields: &["order"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let order: String = xlarge_platform::wire::read(input["order"].clone())?;
                Ok(Some(
                    crate::batch::order_of(ctx.handle(), &order).await?.company,
                ))
            })
        },
    },
    WriteCompany {
        action: "manufacturing.convert",
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let product: String = xlarge_platform::wire::read(input["id"].clone())?;
                crate::planning::converts_in(ctx, &product).await
            })
        },
    },
];

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            (
                "manufacturing.add_procedure_step",
                "id",
                "mfg_batch_procedure",
            ),
            ("manufacturing.archive_reason", "id", "mfg_reason"),
            ("manufacturing.finish_batch", "id", "mfg_batch"),
            ("manufacturing.keep_equipment", "id|centre", "mfg_centre"),
            ("manufacturing.record_batch_step", "id", "mfg_batch"),
            (
                "manufacturing.release_procedure",
                "id",
                "mfg_batch_procedure",
            ),
            ("manufacturing.set_state", "centre|id", "mfg_centre"),
            ("manufacturing.start_run", "order", "mfg_order"),
            ("manufacturing.stop_run", "centre|id", "mfg_centre"),
            ("manufacturing.take_equipment", "id|centre", "mfg_centre"),
            ("manufacturing.verify_batch_step", "id", "mfg_batch"),
        ],
        current: &[
            "manufacturing.add_bill",
            "manufacturing.add_centre",
            "manufacturing.add_procedure",
            "manufacturing.add_reason",
            "manufacturing.set_plan",
        ],
    };
