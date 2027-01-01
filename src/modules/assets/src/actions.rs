//! What this module can be asked to do (spec 114): the register, its
//! categories, custody, repair and retirement, the plan, and a month's
//! depreciation told to the books.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    AssetChange, AssetFilter, At, ById, CategoryChange, Depreciating, HandingOver, NewAsset,
    NewCategory, Retiring,
};
use crate::{categories, plan, register};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that opens its asset's own screen next.
fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": "screen:assets.asset", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "assets.carried",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.catch_up",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.create",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.update",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.to_repair",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.back",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.retire",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.hand_over",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.take_back",
        kind: "fixed_asset",
        id: "id",
    },
    SubjectDef {
        action: "assets.add_category",
        kind: "asset_category",
        id: "id",
    },
    SubjectDef {
        action: "assets.update_category",
        kind: "asset_category",
        id: "id",
    },
    SubjectDef {
        action: "assets.archive_category",
        kind: "asset_category",
        id: "id",
    },
    SubjectDef {
        action: "assets.restore_category",
        kind: "asset_category",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "assets.list",
            permission: "assets.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The fixed assets, newest first, by state, searched by code and name, with whom each is with and what it is worth",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&register::list(&ctx, read::<AssetFilter>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "assets.get",
            permission: "assets.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One fixed asset: its depreciation plan month by month, who held it and what may be done with it now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&register::asset(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "assets.create",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new fixed asset: its code, name, category, the day acquired, cost, salvage and useful life in months",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = register::create(&ctx, read::<NewAsset>(input)?).await?;
                    let id = made.listed.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "assets.update",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change an asset's name or note; its cost, salvage, life, day and category until a month of it is in the books",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&register::update(&ctx, read::<AssetChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "assets.to_repair",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send an asset in use for repair",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&register::to_repair(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "assets.back",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an asset back from repair into use",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&register::back(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "assets.retire",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Retire an asset on a day: its depreciation stops from that month and whoever held it gives it back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&register::retire(&ctx, read::<Retiring>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "assets.hand_over",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hand an asset over to a member of staff from a day; whoever held it gives it back that day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&register::hand_over(&ctx, read::<HandingOver>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "assets.take_back",
            permission: "assets.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take an asset back from whoever holds it, on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&register::take_back(&ctx, read::<Retiring>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "assets.catch_up",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post the earlier missing months of this asset",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&plan::decide(&ctx, read::<At>(input)?, true).await?) })
            },
        },
        ActionDef {
            name: "assets.carried",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Confirm that the earlier months are in the opening balances",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&plan::decide(&ctx, read::<At>(input)?, false).await?) })
            },
        },
        ActionDef {
            name: "assets.depreciate",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Post depreciation for the named month or all missing ended months",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let run = plan::depreciate(&ctx, read::<Depreciating>(input)?).await?;
                    let mut answer = out(&run)?;
                    if !run.waiting.is_empty() {
                        let items = run
                            .waiting
                            .iter()
                            .map(|w| format!("{} ({})", w.code, w.month))
                            .collect::<Vec<_>>()
                            .join(", ");
                        answer["said"] = serde_json::json!({"code":"assets.closed_months","waits":true,"params":{"items":items}});
                    }
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "assets.categories",
            permission: "assets.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The asset categories and their three accounts, those in use first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": categories::all(ctx.handle()).await? }))
                })
            },
        },
        ActionDef {
            name: "assets.category",
            permission: "assets.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One asset category and its three accounts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&categories::get(ctx.handle(), &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "assets.category_choices",
            permission: "assets.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The asset categories in use, for an asset's picker",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&categories::choices(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "assets.add_category",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new asset category with its accounts (255, 257 and 770 where none are given)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&categories::add(ctx.handle(), read::<NewCategory>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "assets.update_category",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename an asset category or send it to other accounts, from then on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: CategoryChange = read(input)?;
                    ctx.remember(&categories::get(ctx.handle(), &change.id).await?);
                    out(&categories::update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "assets.archive_category",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an asset category away; assets already in it keep it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&categories::set_archived(ctx.handle(), &asked.id, true).await?)
                })
            },
        },
        ActionDef {
            name: "assets.restore_category",
            permission: "assets.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a put-away asset category back into use",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&categories::set_archived(ctx.handle(), &asked.id, false).await?)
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
        current: &["assets.add_category", "assets.create", "assets.depreciate"],
    };
