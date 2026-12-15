//! The orders' actions, as the registry declares them.

use xlarge_platform::context::Ctx;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::actions::out;
use crate::model::{At, ById, Filter, LineChange, NewLine};

use super::model::{NewOrder, OrderChange};
use super::read::{get, list, row};
use super::state::{cancel, confirm};
use super::write::{
    add_line, create, from_quote, leading_to, line, line_row, remove_line, shown, shown_line,
    update, update_line,
};

/// The partner a YerlyBot open bound, and confirmed when the open did not
/// name another state. A posted partner id is not read: no token, no filter
/// (spec 150). The menu's list is about nothing and keeps the state it sent.
fn opened_orders(ctx: &Ctx, input: &serde_json::Value, mut filter: Filter) -> Filter {
    filter.partner = input
        .get("open")
        .and_then(serde_json::Value::as_str)
        .and_then(|token| {
            xlarge_platform::agents::open::bound(token, ctx.actor(), "sales.orders", "partner")
                .map(|(id, _)| id)
        });
    if filter.partner.is_some() {
        let state = filter.state.as_deref().map(str::trim).unwrap_or("");
        if state.is_empty() || state == "all" {
            filter.state = Some("confirmed".to_string());
        }
    }
    filter
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.orders",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of sales orders, newest first, each with what it comes to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input.clone())?;
                    out(list(ctx.handle(), page, opened_orders(&ctx, &input, filter)).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One sales order, its lines and its totals",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, get(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order_line",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of a sales order, what it comes to, and its order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.create_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Start a sales order for a customer, numbered from the workspace's series",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewOrder = xlarge_platform::wire::read(input)?;
                    leading_to(&shown(&ctx, create(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order_from_quote",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the sales order for an accepted quote, its lines copied, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let quote: ById = xlarge_platform::wire::read(input)?;
                    leading_to(&shown(&ctx, from_quote(&ctx, quote).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a draft sales order's customer, currency or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: OrderChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update(&ctx, change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a draft sales order: a test panel, a product or words",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, add_line(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a line of a draft sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: LineChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update_line(ctx.handle(), change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.remove_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a draft sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &at.id).await?);
                    leading_to(&shown(&ctx, remove_line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.confirm_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Confirm a draft sales order; stock reserves what its shelves have for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, confirm(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.cancel_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a sales order that has shipped nothing; its reservations go back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, cancel(&ctx, at).await?).await?)
                })
            },
        },
    ]
}
