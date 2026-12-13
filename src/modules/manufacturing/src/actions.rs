//! What this module publishes (spec 092): work centres, bills of materials,
//! and the orders that make goods by them.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::batch;
use crate::making;
use crate::model::{
    At, BillChange, ById, CentreChange, Completing, LineGone, MergeWith, NewBill, NewByproduct,
    NewCentre, NewOrder, NewPart, NewProcedure, NewProcedureStep, NewStep, OnStep, OpenBatch,
    OrderFilter, RecordedStep, SplitAt, VerifiedStep,
};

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

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "manufacturing.start_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.done_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.skip_step",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_centre",
        kind: "mfg_centre",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.update_centre",
        kind: "mfg_centre",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_bill",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.update_bill",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_part",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_part",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_byproduct",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_byproduct",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.add_step",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.remove_step",
        kind: "mfg_bill",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.make",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.confirm",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.start",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.cancel",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.complete",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.unbuild",
        kind: "mfg_order",
        id: "order",
    },
    SubjectDef {
        action: "manufacturing.split",
        kind: "mfg_order",
        id: "id",
    },
    SubjectDef {
        action: "manufacturing.merge",
        kind: "mfg_order",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "manufacturing.centres",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The work centres by code, each with what an hour costs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&making::centres(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.centre",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One work centre",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::centre(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_centre",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A work centre: its code, name, hourly cost and minutes a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let centre: NewCentre = read(input)?;
                    out(&making::add_centre(ctx.handle(), centre).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.update_centre",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a work centre, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: CentreChange = read(input)?;
                    ctx.remember(&making::centre(ctx.handle(), &change.id).await?);
                    out(&making::update_centre(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.bills",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The bills of materials by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&making::bills(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.bill",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One bill, its components and its operations",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::bill(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_bill",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A bill for a product, yielding one a run unless another is said",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let bill: NewBill = read(input)?;
                    let made = making::add_bill(ctx.handle(), bill).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:manufacturing.bill", "about": { "id": made.id } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "manufacturing.update_bill",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a bill's name, yield or whether it is used",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: BillChange = read(input)?;
                    ctx.remember(&making::bill_row(ctx.handle(), &change.id).await?);
                    out(&making::update_bill(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_part",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A component on a bill, so many a run",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let part: NewPart = read(input)?;
                    out(&making::add_part(ctx.handle(), part).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.remove_part",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a component off a bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&making::remove_line(ctx.handle(), gone, "parts").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_byproduct",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A by-product on a bill, so many a run, taking a share of the cost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let line: NewByproduct = read(input)?;
                    out(&making::add_byproduct(ctx.handle(), line).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.remove_byproduct",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a by-product off a bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&making::remove_line(ctx.handle(), gone, "byproducts").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_step",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An operation on a bill, at a work centre, so many minutes a run",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let step: NewStep = read(input)?;
                    out(&making::add_step(ctx.handle(), step).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.remove_step",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take an operation off a bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&making::remove_line(ctx.handle(), gone, "steps").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.orders",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The manufacturing orders, newest first, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: OrderFilter = read(input)?;
                    out(&making::orders(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.order",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One order, its copy of the bill, and the batches on its shelf for each component",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::order(ctx.handle(), &at.id, &making::today(&ctx)).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.make",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An order to make so many by a bill, a draft, numbered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let order: NewOrder = read(input)?;
                    let made = making::make(&ctx, order).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:manufacturing.order", "about": { "id": made.id } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "manufacturing.confirm",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Confirm a draft: its bill copied onto it, scaled to what it makes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &at.id).await?);
                    out(&making::confirm(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.start",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a confirmed order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &at.id).await?);
                    out(&making::step(&ctx, at, &["confirmed"], "in_progress").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.cancel",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an order that is not done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &at.id).await?);
                    out(&making::step(
                        &ctx,
                        at,
                        &["draft", "confirmed", "in_progress"],
                        "cancelled",
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.complete",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Complete an order in progress: its components used, its goods made, the books told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let completing: Completing = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &completing.id).await?);
                    out(&making::complete(&ctx, completing).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.unbuild",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a finished order apart: the goods off the shelf, the components back in their batches, the operations' books entry reversed once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &at.id).await?);
                    out(&making::unbuild(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.split",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Split a draft into two drafts of the same bill; the quantities add up",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let split: SplitAt = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &split.id).await?);
                    out(&making::split(&ctx, split).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.merge",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Merge two drafts of the same bill on the same shelf; the other is cancelled",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let merging: MergeWith = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &merging.id).await?);
                    out(&making::merge(&ctx, merging).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.availability",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each component an order needs, against what its shelf holds",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::availability(ctx.handle(), &at.id, &making::today(&ctx)).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.of_product",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The bills that make a product and the ones that use it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::of_product(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.start_step",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start one operation of an order; the first starts the order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let step: OnStep = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &step.id).await?);
                    out(&making::on_step(&ctx, step, "started").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.done_step",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark a started operation done, with the minutes it took",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let step: OnStep = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &step.id).await?);
                    out(&making::on_step(&ctx, step, "done").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.skip_step",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Skip an operation not started: it costs nothing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let step: OnStep = read(input)?;
                    ctx.remember(&making::order_row(ctx.handle(), &step.id).await?);
                    out(&making::on_step(&ctx, step, "skipped").await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.load",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each work centre's planned minutes by day for two weeks, beside what it has",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&making::load(&ctx).await?) }),
        },
        ActionDef {
            name: "manufacturing.lot_tree",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Both ways from one batch: what made it and what used it, ten levels deep",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&making::lot_tree(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.floors",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The work centres in use, each with its state now and the order of its open run",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": crate::floor::floors(&ctx).await? }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.floor",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One work centre's floor: its state now, its open run, today's states and its last runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&crate::floor::floor(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.running_orders",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The orders in progress, for a run's picker",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&making::orders(
                        ctx.handle(),
                        page,
                        crate::model::OrderFilter {
                            state: Some("in_progress".into()),
                        },
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.start_run",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a run of an order in progress on one of its operations' work centres; one open run a centre",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::floor::start(&ctx, read::<crate::model::Starting>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.stop_run",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop a work centre's open run with the good count and the scrap by reason; its order counts them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::floor::stop(&ctx, read::<crate::model::Stopping>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.set_state",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write a work centre's state now: running, idle, or down with a reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(
                        &crate::floor::set_state(&ctx, read::<crate::model::StateChange>(input)?)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "manufacturing.oee",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "OEE by work centre for a period: availability, performance and quality, and their product",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::Period = read(input)?;
                    out(&crate::floor::oee(&ctx, asked.from, asked.to).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.pareto",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Minutes down and units scrapped by reason for a period, largest first, with the running share",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::Period = read(input)?;
                    out(&crate::floor::pareto(&ctx, asked.from, asked.to).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.reasons",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reasons a centre is down and units are scrapped, as the owner keeps them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::ReasonFilter = read(input)?;
                    out(&serde_json::json!({
                        "rows": crate::floor::reasons(ctx.handle(), asked.kind.as_deref()).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.downtime_reasons",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reasons a centre is down, in use, for a picker",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows: Vec<_> = crate::floor::reasons(ctx.handle(), Some("downtime"))
                        .await?
                        .into_iter()
                        .filter(|reason| !reason.archived)
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.scrap_reasons",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reasons units are scrapped, in use, for a picker",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows: Vec<_> = crate::floor::reasons(ctx.handle(), Some("scrap"))
                        .await?
                        .into_iter()
                        .filter(|reason| !reason.archived)
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_reason",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new reason a centre is down or units are scrapped",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&serde_json::json!({
                        "rows": crate::floor::add_reason(ctx.handle(), read::<crate::model::NewReason>(input)?).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.archive_reason",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a reason away; what named it keeps it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::ById = read(input)?;
                    out(&serde_json::json!({
                        "rows": crate::floor::archive_reason(ctx.handle(), &asked.id).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.keep_equipment",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a piece of equipment kept at a work centre",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::floor::keep_equipment(
                        &ctx,
                        read::<crate::model::Keeping>(input)?,
                        true,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.take_equipment",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a piece of equipment off a work centre",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::floor::keep_equipment(
                        &ctx,
                        read::<crate::model::Keeping>(input)?,
                        false,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.plans",
            permission: "manufacturing.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every product with a reorder point, with its safety stock, lot multiple and whether it is made or bought",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = crate::planning::plans(&ctx)
                        .await?
                        .into_iter()
                        .filter(|plan| holds(&page, &[&plan.sku, &plan.name]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.set_plan",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a product's safety stock, lot multiple or whether it is made or bought",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&serde_json::json!({
                        "rows": crate::planning::set_plan(&ctx, read::<crate::model::PlanChange>(input)?).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.suggestions",
            permission: "manufacturing.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What to make or buy now: every product below its reorder point, with the working",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = crate::planning::suggestions(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.plan.sku, &one.plan.name]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.convert",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn a product's suggestion into a draft manufacturing order by its bill, or a material request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::ById = read(input)?;
                    out(&crate::planning::convert(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.procedures",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The batch procedures, by code",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = batch::procedures(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|row| holds(&page, &[&row.code, &row.name]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.procedure",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One batch procedure and its steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&batch::procedure_one(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_procedure",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A batch procedure, still a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&batch::add_procedure(ctx.handle(), read::<NewProcedure>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.add_procedure_step",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A step on a draft batch procedure, numbered in the order it is added",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&batch::add_step(ctx.handle(), read::<NewProcedureStep>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.release_procedure",
            permission: "manufacturing.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Release a batch procedure, after which it takes no further step",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&batch::release(ctx.handle(), read::<At>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "manufacturing.batches",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The batch records, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = batch::batches(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|row| holds(&page, &[&row.order_code, &row.procedure_code]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "manufacturing.batch",
            permission: "manufacturing.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One batch record and its steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&batch::batch_one(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "manufacturing.open_batch",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a batch record against an order, copying a released procedure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&batch::open(&ctx, read::<OpenBatch>(input)?).await?) })
            },
        },
        ActionDef {
            name: "manufacturing.record_batch_step",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Record a step's number. Whether it is outside the limits is the server's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&batch::record(&ctx, read::<RecordedStep>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "manufacturing.verify_batch_step",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Verify a step somebody else recorded",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&batch::verify(&ctx, read::<VerifiedStep>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "manufacturing.finish_batch",
            permission: "manufacturing.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Finish a batch record whose required steps are recorded",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&batch::finish(&ctx, read::<At>(input)?).await?) })
            },
        },
    ]
}
