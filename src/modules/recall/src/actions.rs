//! What this module can be asked to do (spec 108, decision 1).

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{Asking, ById, Filter, Opening};
use crate::packs;
use crate::recalls;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn onto<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "recall.open",
        kind: "recall",
        id: "id",
    },
    SubjectDef {
        action: "recall.tell",
        kind: "recall",
        id: "id",
    },
    SubjectDef {
        action: "recall.ask_pack",
        kind: "recall_pack",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "recall.recalls",
            permission: "recall.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Recalls, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&recalls::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recall.recall",
            permission: "recall.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One recall, with what it froze and who it told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&recalls::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "recall.open",
            permission: "recall.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a recall and tell each customer once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Opening = read(input)?;
                    let opened = recalls::open(&ctx, input).await?;
                    onto(&opened, "screen:recall.recall", &opened.row.id)
                })
            },
        },
        ActionDef {
            name: "recall.tell",
            permission: "recall.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell any customer of this recall who has not been told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let told = recalls::tell(&ctx, &input.id).await?;
                    onto(&told, "screen:recall.recall", &told.row.id)
                })
            },
        },
        ActionDef {
            name: "recall.packs",
            permission: "recall.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Traceability packs, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&packs::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recall.pack",
            permission: "recall.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One traceability pack",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&packs::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "recall.ask_pack",
            permission: "recall.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for one lot's traceability pack",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Asking = read(input)?;
                    let asked = packs::ask(&ctx, &input.lot).await?;
                    onto(&asked, "screen:recall.pack", &asked.id)
                })
            },
        },
        ActionDef {
            name: "recall.make_packs",
            permission: "recall.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Make the packs that are waiting",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let made = packs::make(&ctx).await?;
                    let answer = out(&made)?;
                    if made.made == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "recall.forget_packs",
            permission: "recall.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Forget packs whose seven days have passed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let forgotten = packs::forget(&ctx).await?;
                    let answer = out(&forgotten)?;
                    if forgotten.forgotten == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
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
        current: &[
            "recall.ask_pack",
            "recall.forget_packs",
            "recall.make_packs",
            "recall.open",
        ],
    };
