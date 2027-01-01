use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    KeepingBySerial, KeepingInBatches, LocationChange, Moving, NewLocation, NewLot, NewLotEvent,
};

use super::adjusting::ask_to_adjust_variant;
use super::issuing::issue;
use super::lot_life::{lot_events, record_lot_event};
use super::lot_status;
use super::lots::{
    SerialsTyped, find_or_create_lot_on, keep_by_serial, keep_in_batches, lots, product_named,
    receipt_variant, variant_asked,
};
use super::moving::{cost, move_stock, moves, on_hand};
use super::places::{
    add_location, location, locations, move_locations, shelves_for, update_location,
};

// ──────────────────────────── what it publishes ──────────────────────

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByLot {
    lot: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BySku {
    sku: String,
}

/// One product's stock, or everybody's.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnHandOf {
    #[serde(default)]
    sku: Option<String>,
}

/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "stock.add_location",
        kind: "stock_location",
        id: "id",
    },
    SubjectDef {
        action: "stock.find_or_create_lot",
        kind: "stock_lot",
        id: "id",
    },
    // Stocktakes and transfers (spec 017): each write answers the document.
    SubjectDef {
        action: "stock.open_count",
        kind: "stock_count",
        id: "id",
    },
    SubjectDef {
        action: "stock.count_line",
        kind: "stock_count",
        id: "id",
    },
    SubjectDef {
        action: "stock.close_count",
        kind: "stock_count",
        id: "id",
    },
    SubjectDef {
        action: "stock.cancel_count",
        kind: "stock_count",
        id: "id",
    },
    SubjectDef {
        action: "stock.new_transfer",
        kind: "stock_transfer",
        id: "id",
    },
    SubjectDef {
        action: "stock.transfer_line",
        kind: "stock_transfer",
        id: "id",
    },
    SubjectDef {
        action: "stock.send_transfer",
        kind: "stock_transfer",
        id: "id",
    },
    SubjectDef {
        action: "stock.receive_transfer",
        kind: "stock_transfer",
        id: "id",
    },
    SubjectDef {
        action: "stock.cancel_transfer",
        kind: "stock_transfer",
        id: "id",
    },
];

/// Keep the ledger array for callers that consume the lines. The first
/// recorded line carries the destination for the whole completed write.
pub(super) fn move_answer(rows: &[crate::model::Move]) -> Result<serde_json::Value> {
    let mut answer = out(&rows)?;
    if let Some(line) = rows.first() {
        answer[0]["next"] = if line.lot.is_some() {
            serde_json::json!({"screen": "screen:stock.list"})
        } else {
            serde_json::json!({"screen": "screen:stock.on_hand", "about": {"sku": line.sku}})
        };
    }
    Ok(answer)
}

pub fn definitions() -> Vec<ActionDef> {
    let moving = |name: &'static str, reason: &'static str, summary: &'static str| ActionDef {
        name,
        permission: "stock.write",
        kind: ActionKind::Write,
        confirm: false,
        // A receipt is a plain goods record. Issuing, transferring and
        // scrapping are not: those stay with a person.
        script_safe: name == "stock.receive",
        summary,
        personal: &[],
        handler: match reason {
            "receipt" => |ctx, mut input| {
                Box::pin(async move {
                    let (day, check_count) =
                        crate::published::movement_day(&ctx, &mut input).await?;
                    let serials: SerialsTyped = read(input.clone())?;
                    let asked = variant_asked(&input);
                    let moving: Moving = read(input)?;
                    let sku = moving.sku.clone();
                    let product = product_named(ctx.handle(), &sku).await?;
                    let variant =
                        receipt_variant(ctx.handle(), &product.id, asked.as_deref()).await?;
                    let rows = super::lots::receive_checked(
                        ctx.handle(),
                        &ctx.principal().user,
                        moving,
                        serials.serials,
                        &day,
                        variant,
                        check_count,
                    )
                    .await?;
                    xlarge_platform::event::announce(
                        ctx.handle(),
                        "stock.received",
                        serde_json::json!({ "sku": sku }),
                    )
                    .await;
                    move_answer(&rows)
                })
            },
            "issue" => |ctx, input| {
                Box::pin(async move {
                    let moving: Moving = read(input)?;
                    issue(&ctx, moving).await
                })
            },
            "scrap" => |ctx, input| {
                Box::pin(async move {
                    let moving: Moving = read(input)?;
                    let rows = move_stock(
                        ctx.handle(),
                        &ctx.principal().user,
                        "scrap",
                        moving,
                        &ctx.today().to_string(),
                    )
                    .await?;
                    out(&rows)
                })
            },
            _ => |ctx, input| {
                Box::pin(async move {
                    if input.get("movedOn").is_some() {
                        return Err(AppError::new("stock.transfer_day").on_field("movedOn"));
                    }
                    let moving: Moving = read(input)?;
                    let rows = move_stock(
                        ctx.handle(),
                        &ctx.principal().user,
                        "transfer",
                        moving,
                        &ctx.today().to_string(),
                    )
                    .await?;
                    move_answer(&rows)
                })
            },
        },
    };

    vec![
        ActionDef {
            name: "stock.add_location",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a place stock can be",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLocation = read(input)?;
                    out(&add_location(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.shelves",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The internal places, which another place may be inside",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let count=input.get("count").and_then(|v|v.as_str());
                    super::places::choices(ctx.language(), shelves_for(ctx.handle(),page,count).await?)
                })
            },
        },
        ActionDef {
            name: "stock.location",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One place stock can be, with its path",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::delivery::ById = read(input)?;
                    let mut row = location(ctx.handle(), &at.id).await?;
                    super::places::display(ctx.language(), &mut row);
                    super::places::with_places(&ctx, out(&row)?).await
                })
            },
        },
        ActionDef {
            name: "stock.update_location",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a place or put it inside another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut change: LocationChange = read(input)?;
                    let mut before = location(ctx.handle(), &change.id).await?;
                    ctx.remember(&before);
                    // A form can send back the translated seed name with a
                    // parent edit. Only an actual rename belongs in storage.
                    super::places::display(ctx.language(), &mut before);
                    if change.name.as_ref() == Some(&before.name) {
                        change.name = None;
                    }
                    let mut saved = update_location(ctx.handle(), change).await?;
                    super::places::display(ctx.language(), &mut saved);
                    out(&saved)
                })
            },
        },
        ActionDef {
            name: "stock.keep_in_batches",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a product in batches, or stop, before any of it has moved",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: KeepingInBatches = read(input)?;
                    let (before, now) = keep_in_batches(ctx.handle(), input).await?;
                    ctx.remember(&before);
                    out(&now)
                })
            },
        },
        ActionDef {
            name: "stock.keep_by_serial",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a product by serial number, each unit its own, or stop",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: KeepingBySerial = read(input)?;
                    out(&keep_by_serial(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.locations",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of places",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    super::places::choices(ctx.language(), locations(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.move_locations",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the places an ordinary move may touch",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    super::places::choices(ctx.language(), move_locations(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.find_or_create_lot",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The batch with this code on this product, made if it is new",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLot = read(input)?;
                    let today = ctx.today().to_string();
                    out(&find_or_create_lot_on(ctx.handle(), input, Some(&today)).await?)
                })
            },
        },
        ActionDef {
            name: "stock.list",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of batches",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&lots(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.lot_status",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether a batch may be used, and when it expires",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ByLot = read(input)?;
                    out(&lot_status(ctx.handle(), &args.lot, &ctx.today().to_string()).await?)
                })
            },
        },
        moving("stock.receive", "receipt", "Take stock in from outside"),
        moving("stock.issue", "issue", "Give stock out to work"),
        moving(
            "stock.transfer",
            "transfer",
            "Move stock between two places",
        ),
        moving("stock.scrap", "scrap", "Throw stock away"),
        ActionDef {
            name: "stock.ask_to_adjust",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ask for a stocktake difference to be posted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let variant = variant_asked(&input);
                    let mut moving: Moving = read(input)?;
                    moving.lot = xlarge_platform::wire::tidy(moving.lot);
                    // What was asked for, said back as it was typed, so the
                    // screen can show the person what is now waiting.
                    let asked = serde_json::json!({
                        "sku": moving.sku.trim(),
                        "variant": variant,
                        "lot": moving.lot,
                        "from": moving.from,
                        "to": moving.to,
                        "qty": moving.qty.to_string(),
                        "unit": moving.unit,
                    });
                    let request = ask_to_adjust_variant(&ctx, moving, variant).await?;
                    let mut answer = asked;
                    answer["request"] = serde_json::json!(request);
                    Ok(answer)
                })
            },
        },
        // The work itself, which nobody calls. It exists so that the request
        // can name it, so that a permission can be attached to it, and so that
        // `approvals.decide` can refuse a request naming work this build does
        // not have. Its handler is never reached: the effect runs inside the
        // deciding transaction, and a caller who gets here has gone round the
        // approval rather than through it.
        ActionDef {
            name: "stock.adjust",
            permission: "stock.approve_adjustment",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post an approved stocktake difference",
            personal: &[],
            handler: |_ctx, _input| {
                Box::pin(async move { Err(AppError::forbidden("stock.adjustment_needs_approval")) })
            },
        },
        ActionDef {
            name: "stock.moves",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the ledger, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&moves(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.trace",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every move of a lot or serial, with its document and customer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::published::TraceAsked = read(input)?;
                    out(&crate::published::trace(ctx.handle(), &asked.code).await?)
                })
            },
        },
        ActionDef {
            name: "stock.on_hand",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What is where, a page at a time; one product's with `sku`",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let of: OnHandOf = read(input)?;
                    crate::actions::with_places(&ctx, out(&on_hand(ctx.handle(), page, of.sku.as_deref()).await?)?).await
                })
            },
        },
        ActionDef {
            name: "stock.cost",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What a product's stock has cost on average, derived from the ledger",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: BySku = read(input)?;
                    out(&cost(ctx.handle(), &args.sku).await?)
                })
            },
        },
        ActionDef {
            name: "stock.value",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every product in stock on a day, with its value at the moving average and FIFO beside it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let day = crate::worth::day_of(input.get("period"), ctx.today().date);
                    let page: Page = read(input)?;
                    out(&crate::worth::page(ctx.handle(), day, ctx.timezone(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.value_total",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What all stock is worth on a day, at the moving average and FIFO",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let day = crate::worth::day_of(input.get("period"), ctx.today().date);
                    out(&crate::worth::totals(ctx.handle(), day, ctx.timezone()).await?)
                })
            },
        },
        ActionDef {
            name: "stock.overview",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Stock on the management overview: what it was worth at the end of a period, against the end of the period before",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let today = ctx.today().date;
                    let period =
                        xlarge_platform::clock::Period::handed(&input, "this_month", today)?;
                    crate::worth::overview(ctx.handle(), &period, today, ctx.timezone()).await
                })
            },
        },
        ActionDef {
            name: "stock.record_lot_event",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write down something that happened to a batch",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLotEvent = read(input)?;
                    out(&record_lot_event(ctx.handle(), &ctx.principal().user, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.lot_events",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What happened to a batch, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let args: ByLot = read(input)?;
                    out(&lot_events(ctx.handle(), &args.lot, page).await?)
                })
            },
        },
    ]
    .into_iter()
    // Reservations, the pick list and delivery notes (spec 015).
    .chain(crate::delivery::definitions())
    // The note's file (spec 163). The note and its PDF are not this.
    .chain(crate::despatch::definitions())
    // Stocktakes and transfers between shelves (spec 017).
    .chain(crate::counts::definitions())
    .chain(crate::transfers::definitions())
    // What is on hand per product (spec 016).
    .chain(crate::levels::definitions())
    // A batch's screen and label, and what expires soon (spec 016).
    .chain(crate::batches::definitions())
    .chain(crate::warehouses::definitions())
    // Routes, procurement and pickings (spec 181).
    .chain(crate::routes::definitions())
    // Putaway and storage categories (spec 181, slice 4).
    .chain(crate::putaway::definitions())
    // Removal strategies (spec 181, slice 5).
    .chain(crate::removal::definitions())
    // Packages, their types and SSCC labels (spec 181, slice 6).
    .chain(crate::packages::definitions())
    // Min and max reorder rules (gap list C, task 11).
    .chain(crate::reorder::definitions())
    // Batch and wave picking (gap list C, task 16).
    .chain(crate::picking_batch::definitions())
    // Carriers and the shipping line (gap list C, task 19).
    .chain(crate::carriers::definitions())
    // Landed costs (gap list C, task 15).
    .chain(crate::landed::definitions())
    .collect()
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
