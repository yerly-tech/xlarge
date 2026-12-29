//! What a caller may do with the lunch order (spec 178, C49).

use serde::Deserialize;
use xlarge_platform::error::Result;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::lunch;
use crate::model::{Cutoff, ItemEdit, NewItem, NewLine, NewMenu, NewSupplier, SupplierEdit, TopUp};

const PERSONAL: &[&str] = &[];

/// Nothing here waits on an approval; the list is declared all the same.
pub const SUBJECTS: &[SubjectDef] = &[];

#[derive(Deserialize)]
struct ById {
    id: String,
}

#[derive(Deserialize)]
struct ByDay {
    day: String,
}

/// The day's menu asked without a day: a screen opened from the menu.
#[derive(Deserialize)]
struct MenuDay {
    #[serde(default)]
    day: Option<String>,
}

#[derive(Deserialize)]
struct Place {
    day: String,
    #[serde(default)]
    lines: Vec<NewLine>,
}

#[derive(Deserialize)]
struct Cancel {
    id: String,
    version: i64,
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| {
        xlarge_platform::error::AppError::internal("lunch.not_json").with("error", err.to_string())
    })
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "lunch.suppliers",
            permission: "lunch.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The lunch suppliers in use",
            personal: PERSONAL,
            handler: |ctx, _| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": lunch::suppliers(ctx.handle()).await? }))
                })
            },
        },
        ActionDef {
            name: "lunch.create_supplier",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a lunch supplier, with the address its order is mailed to",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewSupplier = read(input)?;
                    out(&lunch::create_supplier(ctx.handle(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.update_supplier",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Correct a lunch supplier's name, e-mail, phone or archived flag",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SupplierEdit = read(input)?;
                    out(&lunch::update_supplier(ctx.handle(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.supplier",
            permission: "lunch.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One lunch supplier",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    let found = lunch::suppliers(ctx.handle())
                        .await?
                        .into_iter()
                        .find(|supplier| supplier.id == asked.id)
                        .ok_or_else(|| {
                            xlarge_platform::error::AppError::not_found("lunch.no_such_supplier")
                        })?;
                    out(&found)
                })
            },
        },
        ActionDef {
            name: "lunch.menus",
            permission: "lunch.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the days a menu is written for",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    xlarge_platform::page::answer(lunch::menus(ctx.handle(), &page).await?).await
                })
            },
        },
        ActionDef {
            name: "lunch.menu",
            permission: "lunch.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One day's menu, its prices, and this person's own order",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: MenuDay = read(input)?;
                    // Opened from the menu, a day's screen reads today (spec 178,
                    // C49): the day is the workspace's, never the database's.
                    let day = asked
                        .day
                        .unwrap_or_else(|| ctx.today().date.format("%Y-%m-%d").to_string());
                    out(&lunch::day_view(ctx.handle(), &day, ctx.actor(), ctx.timezone()).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.create_menu",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a menu for a day from one supplier",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewMenu = read(input)?;
                    out(&lunch::create_menu(ctx.handle(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.add_item",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Put a dish on a day's menu, with its price in whole kurus",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewItem = read(input)?;
                    out(&lunch::add_item(ctx.handle(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.update_item",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a dish's name, price or vegetarian mark",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ItemEdit = read(input)?;
                    out(&lunch::update_item(ctx.handle(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.remove_item",
            permission: "lunch.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a dish off a menu nobody has ordered",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    lunch::remove_item(ctx.handle(), &asked.id).await?;
                    Ok(serde_json::json!({ "id": asked.id, "removed": true }))
                })
            },
        },
        ActionDef {
            name: "lunch.order",
            permission: "lunch.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One's own order for a day",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ByDay = read(input)?;
                    out(&lunch::order_of(ctx.handle(), &asked.day, ctx.actor()).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.place_order",
            permission: "lunch.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Order a day's dishes before its cut-off, charging the balance",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Place = read(input)?;
                    out(&lunch::place_order(
                        ctx.handle(),
                        ctx.actor(),
                        &asked.day,
                        &asked.lines,
                        ctx.timezone(),
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "lunch.cancel_order",
            permission: "lunch.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel one's own order before the cut-off, giving the balance back",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Cancel = read(input)?;
                    out(&lunch::cancel_order(
                        ctx.handle(),
                        ctx.actor(),
                        &asked.id,
                        asked.version,
                        ctx.timezone(),
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "lunch.balance",
            permission: "lunch.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One's own lunch balance in whole kurus",
            personal: PERSONAL,
            handler: |ctx, _| {
                Box::pin(async move {
                    let balance = lunch::balance(ctx.handle(), ctx.actor()).await?;
                    Ok(serde_json::json!({ "person": ctx.actor(), "balance": balance }))
                })
            },
        },
        ActionDef {
            name: "lunch.balances",
            permission: "lunch.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of everybody's lunch balance, in whole kurus",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    xlarge_platform::page::answer(lunch::balances(ctx.handle(), &page).await?).await
                })
            },
        },
        ActionDef {
            name: "lunch.top_up",
            permission: "lunch.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put money on a person's lunch balance, in whole kurus",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: TopUp = read(input)?;
                    out(&lunch::top_up(ctx.handle(), ctx.actor(), asked).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.cutoff",
            permission: "lunch.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The local time an order closes",
            personal: &[],
            handler: |ctx, _| {
                Box::pin(async move {
                    Ok(serde_json::json!({ "cutoff": lunch::cutoff(ctx.handle()).await? }))
                })
            },
        },
        ActionDef {
            name: "lunch.set_cutoff",
            permission: "lunch.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change the local time an order closes, as HH:MM",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Cutoff = read(input)?;
                    Ok(
                        serde_json::json!({ "cutoff": lunch::set_cutoff(ctx.handle(), asked).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "lunch.day",
            permission: "lunch.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One day's orders, what they come to, and whether they were sent",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ByDay = read(input)?;
                    out(&lunch::day_orders(ctx.handle(), &asked.day, ctx.timezone()).await?)
                })
            },
        },
        ActionDef {
            name: "lunch.send",
            permission: "lunch.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send a day's placed orders to its supplier, after the cut-off",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ByDay = read(input)?;
                    out(&lunch::send(&ctx, &asked.day).await?)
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
            "lunch.add_item",
            "lunch.create_menu",
            "lunch.create_supplier",
            "lunch.remove_item",
            "lunch.send",
            "lunch.set_cutoff",
            "lunch.top_up",
            "lunch.update_item",
            "lunch.update_supplier",
        ],
    };
