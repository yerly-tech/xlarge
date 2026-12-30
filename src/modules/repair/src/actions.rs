//! What this module publishes (spec 094): repair orders, their spare parts
//! and labour, repaired once and invoiced once, and a product's warranty.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::customer;
use crate::model::{
    At, ById, Cancelling, LineGone, NewLabour, NewOrder, NewPart, OrderChange, OrderFilter,
    RemovePart, WarrantyMonths,
};
use crate::orders;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "repair.open",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.update",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.confirm",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.start",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.repair",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.cancel",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.add_part",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.add_labour",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.remove_line",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.invoice",
        kind: "repair_order",
        id: "id",
    },
    SubjectDef {
        action: "repair.quote",
        kind: "repair_quote",
        id: "id",
    },
    SubjectDef {
        action: "repair.accept_quote",
        kind: "repair_quote",
        id: "id",
    },
    SubjectDef {
        action: "repair.remove_part",
        kind: "repair_removed",
        id: "id",
    },
    SubjectDef {
        action: "repair.receive",
        kind: "repair_goods",
        id: "id",
    },
    SubjectDef {
        action: "repair.return_product",
        kind: "repair_goods",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "repair.orders",
            permission: "repair.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The repair orders, newest first, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if input.get("checkShelf").and_then(|v| v.as_bool()) == Some(true) {
                        return out(&orders::default_shelf(ctx.handle()).await?.is_some());
                    }
                    let page: Page = read(input.clone())?;
                    let filter: OrderFilter = read(input)?;
                    out(&orders::orders(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "repair.order",
            permission: "repair.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One repair order, its warranty, its lines and what its parts are expected to cost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&orders::order(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "repair.labels",
            permission: "repair.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One repair order's printed label, its number carrying the QR code",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let label = orders::label(&ctx, &at.id).await?;
                    out(&serde_json::json!({ "rows": [label] }))
                })
            },
        },
        ActionDef {
            name: "repair.open",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A repair order for a product brought in, and one unit of it, a draft, numbered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let order: NewOrder = read(input)?;
                    let made = orders::open(&ctx, order).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:repair.order", "about": { "id": made.id } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "repair.update",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what an open repair order says, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: OrderChange = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &change.id).await?);
                    out(&orders::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "repair.confirm",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Confirm a draft repair order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &at.id).await?);
                    out(&orders::step(&ctx, at, &["draft"], "confirmed", None).await?)
                })
            },
        },
        ActionDef {
            name: "repair.start",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start repairing a confirmed order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &at.id).await?);
                    out(&orders::step(&ctx, at, &["confirmed"], "under_repair", None).await?)
                })
            },
        },
        ActionDef {
            name: "repair.repair",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Mark an order repaired: its parts off the shelf, the books told, kept as it was",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &at.id).await?);
                    out(&orders::repair(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "repair.cancel",
            permission: "repair.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a repair order not yet repaired, with a reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let cancelling: Cancelling = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &cancelling.id).await?);
                    out(&orders::cancel(&ctx, cancelling).await?)
                })
            },
        },
        ActionDef {
            name: "repair.add_part",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A spare part on an open repair, from its batch or serial where it is kept so",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let part: NewPart = read(input)?;
                    out(&orders::add_part(&ctx, part).await?)
                })
            },
        },
        ActionDef {
            name: "repair.add_labour",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hours of labour on an open repair, in quarters, at a rate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let labour: NewLabour = read(input)?;
                    out(&orders::add_labour(&ctx, labour).await?)
                })
            },
        },
        ActionDef {
            name: "repair.remove_line",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a line off an open repair",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&orders::remove_line(&ctx, gone).await?)
                })
            },
        },
        ActionDef {
            name: "repair.invoice",
            permission: "repair.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A repaired order's chargeable lines as an invoice draft for its customer, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&orders::order_row(&ctx, &at.id).await?);
                    let made = orders::invoice(&ctx, at).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:invoice.invoice", "about": { "id": made.invoice } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "repair.quote",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A quote for the chargeable lines, sent to the customer once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&customer::quote(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "repair.accept_quote",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The customer accepted the repair's quote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&customer::accept_quote(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "repair.remove_part",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A part taken off the product, back to a shelf or to scrap",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let part: RemovePart = read(input)?;
                    out(&customer::remove_part(&ctx, part).await?)
                })
            },
        },
        ActionDef {
            name: "repair.receive",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The product onto the repair's shelf, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&customer::receive(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "repair.return_product",
            permission: "repair.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The product back to the customer, once, after it was received",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&customer::return_product(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "repair.set_warranty_months",
            permission: "repair.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "How many months a product is under warranty from its delivery",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let months: WarrantyMonths = read(input)?;
                    orders::set_warranty_months(ctx.handle(), months).await
                })
            },
        },
        ActionDef {
            name: "repair.of_lot",
            permission: "repair.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A batch's or serial's repairs, for its screen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input.clone())?;
                    let page: Page = read(input)?;
                    orders::of_lot(ctx.handle(), &at.id, page).await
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
        current: &["repair.open", "repair.set_warranty_months"],
    };
