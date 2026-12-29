//! What this module can be asked to do (spec 129): the cafeteria and who
//! will eat, catering, and cleaning.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    At, BoardFilter, ById, CateringChange, Doing, MenuChange, MenuFilter, MonthFilter, NewArea,
    NewCatering, NewMenu, NewTask, Searching, SettingsChange, TaskChange,
};
use crate::{cafeteria, catering, cleaning};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "workplace.create_menu",
        kind: "menu_day",
        id: "id",
    },
    SubjectDef {
        action: "workplace.update_menu",
        kind: "menu_day",
        id: "id",
    },
    SubjectDef {
        action: "workplace.create_catering",
        kind: "catering",
        id: "id",
    },
    SubjectDef {
        action: "workplace.update_catering",
        kind: "catering",
        id: "id",
    },
    SubjectDef {
        action: "workplace.create_task",
        kind: "cleaning_task",
        id: "id",
    },
    SubjectDef {
        action: "workplace.update_task",
        kind: "cleaning_task",
        id: "id",
    },
    SubjectDef {
        action: "workplace.archive_task",
        kind: "cleaning_task",
        id: "id",
    },
    SubjectDef {
        action: "workplace.done",
        kind: "cleaning_task",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        // ─────────────────────── the cafeteria ───────────────────────
        ActionDef {
            name: "workplace.menus",
            permission: "workplace.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The menus of the coming days, how many will eat each and whether this person will",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: MenuFilter = read(input)?;
                    Ok(serde_json::json!({ "rows": out(&cafeteria::menus(&ctx, input).await?)? }))
                })
            },
        },
        ActionDef {
            name: "workplace.menu",
            permission: "workplace.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One day's menu for one meal, how many will eat it and, for the kitchen, who",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&cafeteria::menu(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.create_menu",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A day's menu for breakfast, lunch or dinner: its soup, main course, side and dessert",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewMenu = read(input)?;
                    let made = cafeteria::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:workplace.menu", &id)
                })
            },
        },
        ActionDef {
            name: "workplace.update_menu",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A menu's dishes or note; its day and meal stay",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: MenuChange = read(input)?;
                    out(&cafeteria::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.eat",
            permission: "workplace.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say you will eat this meal, until the day's cut-off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&cafeteria::mark(&ctx, &input.id, true).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.skip",
            permission: "workplace.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say you will not eat this meal after all, until the day's cut-off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&cafeteria::mark(&ctx, &input.id, false).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.settings",
            permission: "workplace.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The hour a day's meal marks close",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&cafeteria::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "workplace.set_settings",
            permission: "workplace.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change the hour a day's meal marks close, 0 to 23",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut input = input;
                    // The screen's detail sends the settings' id beside the hour.
                    if let Some(fields) = input.as_object_mut() {
                        fields.remove("id");
                    }
                    let input: SettingsChange = read(input)?;
                    out(&cafeteria::set_settings(&ctx, input).await?)
                })
            },
        },
        // ─────────────────────── catering ───────────────────────
        ActionDef {
            name: "workplace.catering",
            permission: "workplace.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One month's catering: what was served, how many heads and what it cost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: MonthFilter = read(input)?;
                    out(&catering::month(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.catering_record",
            permission: "workplace.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One day's catering",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&catering::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.create_catering",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "What was served a day, by which supplier, for how many and at what cost each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCatering = read(input)?;
                    let made = catering::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:workplace.catering_record", &id)
                })
            },
        },
        ActionDef {
            name: "workplace.update_catering",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Correct what was served, how many or the cost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: CateringChange = read(input)?;
                    out(&catering::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.delete_catering",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take back a catering written by mistake",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    catering::delete(&ctx, &input.id, input.version).await
                })
            },
        },
        // ─────────────────────── cleaning ───────────────────────
        ActionDef {
            name: "workplace.cleaning",
            permission: "workplace.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The cleaning board: the tasks due today and overdue, or all of them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: BoardFilter = read(input)?;
                    out(&cleaning::board(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.areas",
            permission: "workplace.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The areas cleaned, for a picker",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Searching = read(input)?;
                    Ok(serde_json::json!({
                        "rows": out(&cleaning::areas(ctx.handle(), input.query).await?)?
                    }))
                })
            },
        },
        ActionDef {
            name: "workplace.create_area",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new area to clean, such as the kitchen or the first floor",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewArea = read(input)?;
                    out(&cleaning::create_area(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.task",
            permission: "workplace.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One cleaning task: when it is due and each time it was done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&cleaning::task(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.create_task",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A cleaning task of an area: once, daily, weekly or monthly, for an employee or anybody",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTask = read(input)?;
                    let made = cleaning::create_task(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:workplace.task", &id)
                })
            },
        },
        ActionDef {
            name: "workplace.update_task",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A task's area, title, schedule or who does it; what was done stays",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TaskChange = read(input)?;
                    out(&cleaning::update_task(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.archive_task",
            permission: "workplace.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a task off the board; each time it was done is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&cleaning::archive_task(&ctx, &input.id, input.version).await?)
                })
            },
        },
        ActionDef {
            name: "workplace.done",
            permission: "workplace.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tick a cleaning task done today, with a note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Doing = read(input)?;
                    out(&cleaning::done(&ctx, input).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[
            ("workplace.create_task", "area", "cleaning_area"),
            ("workplace.delete_catering", "id", "catering"),
        ],
        current: &[
            "workplace.create_area",
            "workplace.create_catering",
            "workplace.create_menu",
            "workplace.set_settings",
        ],
    };
