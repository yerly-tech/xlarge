//! What this module runs around another module's actions.
//!
//! A hook is the only way a module reaches into another module's work, and it
//! is deliberately narrow: it may refuse, and it may do something of its own,
//! and it may not change what the caller is answered with.
//!
//! A **before** hook runs first and its refusal is the caller's answer — that
//! is where a module stops another module's write, while there is still nothing
//! to undo. An **after** hook is shown what the action answered and cannot
//! refuse: the write has already happened, and saying it failed would be a lie
//! about the row.
//!
//! Every name here must also be listed in `module.toml` under
//! `[extends] hooks`, and must name an action this build has. Both are checked.
//!
//! ```ignore
//! HookDef {
//!     name: "stock.keeps_the_ledger",
//!     action: "stock.receive",
//!     when: When::After,
//!     summary: "Write the receipt into the ledger",
//!     handler: |ctx, input, answer| Box::pin(async move { Ok(()) }),
//! }
//! ```

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::notify::{self, Level, Message, To};
use xlarge_platform::registry::{HookDef, When};

pub fn definitions() -> Vec<HookDef> {
    vec![
        HookDef {
            name: "stock.reserves_a_confirmed_order",
            action: "sales.confirm_order",
            // After: confirming never fails for want of stock. What the
            // shelves have free is held; the rest waits (spec 015).
            when: When::After,
            summary: "A confirmed order holds what the shelves have free for it",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    // What the demand asks for is stored before anything that
                    // could fail afterwards: a make-to-order sale's request is
                    // the point, and a reservation that refuses must not take
                    // it with it.
                    let asked = crate::routes::after_confirm(ctx.handle(), &id).await?;
                    let today = ctx.today().to_string();
                    crate::delivery::reserve_order(ctx.handle(), &id, &today).await?;
                    // One step, from stock, adds nothing: the delivery note is
                    // that step. Two or three steps, or a make-to-order line,
                    // are the route (spec 181). Confirming still does not fail
                    // for want of stock.
                    // The supplier-to-customer trace. No value, so 153 is not
                    // touched (spec 178, C18).
                    crate::routes::trace_dropship(ctx.handle(), &today, &id).await?;
                    // The request stays in stock. Purchase or manufacturing
                    // takes it only through the port the host wired (spec 178,
                    // ADR 0050). Unwired, or not taken, it stays open.
                    crate::fulfil::open(&ctx, &id).await?;
                    // Last, so a notice that cannot be written holds back
                    // nothing of the above.
                    if asked {
                        Ok(())
                    } else {
                        tell_no_warehouse(&ctx, &id).await
                    }
                })
            },
        },
        HookDef {
            name: "stock.reserves_a_line_added_to_a_confirmed_order",
            action: "sales.add_order_line",
            // After: the line is already written. A draft waits for its
            // confirmation; a confirmed order holds what this line needs now.
            when: When::After,
            summary: "A stocked line added to a confirmed order holds what the shelves have free",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    let Some(order) =
                        xlarge_module_sales::published::order_to_deliver(ctx.handle(), &id).await?
                    else {
                        return Ok(());
                    };
                    if order.state != "confirmed" {
                        return Ok(());
                    }
                    crate::delivery::reserve_order(ctx.handle(), &id, &ctx.today().to_string())
                        .await?;
                    Ok(())
                })
            },
        },
        HookDef {
            name: "stock.a_shipped_order_stays",
            action: "sales.cancel_order",
            // A guard: the delivery notes are this module's rows, and the goods
            // have left whether or not the module is still granted.
            when: When::Guard,
            summary: "An order with goods shipped is not cancelled",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    if !ctx.workspace_keeps_records("stock").await? {
                        return Ok(());
                    }
                    crate::delivery::refuse_if_shipped(ctx.handle(), &id).await
                })
            },
        },
        HookDef {
            name: "stock.releases_a_cancelled_order",
            action: "sales.cancel_order",
            when: When::After,
            summary: "What was held for a cancelled order goes back to the shelves",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    crate::delivery::release_order(ctx.handle(), &id).await
                })
            },
        },
        HookDef {
            name: "stock.a_product_with_stock_is_no_service",
            action: "products.update",
            // A guard: the moves are this module's rows, and they are still there
            // if the module is taken away.
            when: When::Guard,
            summary: "A product that has been on a shelf does not become a service",
            handler: |ctx, input, _| {
                Box::pin(async move {
                    if input["kind"].as_str() != Some("service")
                        || !ctx.workspace_keeps_records("stock").await?
                    {
                        return Ok(());
                    }
                    let id = input["id"].as_str().unwrap_or_default().to_string();
                    refuse_if_it_moved(ctx.handle(), &id).await
                })
            },
        },
    ]
}

/// Whoever confirmed an order reads that its company has no warehouse to ask
/// for the goods from. The order is confirmed all the same.
async fn tell_no_warehouse(ctx: &xlarge_platform::context::Ctx, order: &str) -> Result<()> {
    let handle = ctx.handle();
    let Some(order) = xlarge_module_sales::published::order_to_deliver(handle, order).await? else {
        return Ok(());
    };
    let person = To::Person(ctx.principal().user.clone());
    let message = Message::to(person, "stock.told.no_warehouse")
        .at(Level::Warning)
        .with(serde_json::json!({ "code": order.code }))
        .pointing_at("screen:sales.order")
        .once_about("stock.no_warehouse", order.id);
    notify::raise(handle, message).await.map(|_| ())
}

/// A service never touches a shelf (spec 015), so a product with a move behind
/// it stays what it was: its moves would otherwise be stock of a thing that
/// cannot have any.
pub async fn refuse_if_it_moved(handle: &xlarge_platform::db::Handle, product: &str) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE count() FROM stock_move
             WHERE product = type::record('product', $product) ORDER BY id LIMIT 1",
        )
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let moved: Vec<i64> = response.take(0).map_err(AppError::from)?;
    if moved.first().copied().unwrap_or(0) > 0 {
        return Err(AppError::new("stock.product_has_stock").on_field("kind"));
    }
    Ok(())
}
