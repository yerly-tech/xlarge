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

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

use xlarge_platform::registry::WriteCompany;

pub const WRITE_COMPANIES: &[WriteCompany] = &[WriteCompany {
    action: "manufacturing.make",
    fields: &["bill"],
    resolve: |ctx, input| {
        Box::pin(async move {
            let bill: String = xlarge_platform::wire::read(input["bill"].clone())?;
            Ok(Some(
                crate::making::bill_row(ctx.handle(), &bill).await?.company,
            ))
        })
    },
}];
