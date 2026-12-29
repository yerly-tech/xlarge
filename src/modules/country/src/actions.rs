//! Choosing the country package, and reading the one this workspace has.

use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    country: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Current {
    country: Option<String>,
}

/// Remember `tr` on the workspace and on the platform record, then load the
/// package. Any other id is refused before either write, so nothing is
/// loaded. Choosing `tr` again adds only a row the package gained since.
/// The platform write stays in the platform crate: a module does not open
/// that database itself.
pub async fn choose(ctx: &Ctx, id: &str) -> Result<String> {
    // The package is loaded into each of these in turn: asked before the first.
    for module in ["accounting", "tax", "invoice"] {
        ctx.refuse_read_only(module, "country.choose")?;
    }
    let package = xlarge_platform::country::choose(ctx, id).await?;
    crate::package::apply(ctx.handle()).await?;
    Ok(package)
}

pub const SUBJECTS: &[SubjectDef] = &[];

fn out(value: impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "country.choose",
            permission: "country.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Choose the country package this workspace loads",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let choice: Choice = xlarge_platform::wire::read(input)?;
                    let package = choose(&ctx, &choice.country).await?;
                    out(Current {
                        country: Some(package),
                    })
                })
            },
        },
        ActionDef {
            name: "country.current",
            permission: "country.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The country package this workspace loads, if it chose one",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let country = xlarge_platform::country::chosen(ctx.handle()).await?;
                    out(Current { country })
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["country.choose"],
    };
