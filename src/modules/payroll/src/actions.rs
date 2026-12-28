//! What this module can be asked to do (spec 130): the rates and their
//! acceptance, pay cards, a month's run and the payslips.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    Accepting, At, ById, LineChange, Loading, NewCard, NewParameter, NewRun, ParameterFilter,
    SettingsChange,
};
use crate::{cards, rates, runs};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn rows<T: Serialize>(rows: &[T]) -> Result<serde_json::Value> {
    Ok(serde_json::json!({ "rows": out(&rows)? }))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "payroll.add_rate",
        kind: "payroll_parameter",
        id: "id",
    },
    SubjectDef {
        action: "payroll.take_rate",
        kind: "payroll_parameter",
        id: "id",
    },
    SubjectDef {
        action: "payroll.add_card",
        kind: "payroll_card",
        id: "id",
    },
    SubjectDef {
        action: "payroll.create_run",
        kind: "payroll_run",
        id: "id",
    },
    SubjectDef {
        action: "payroll.work_out",
        kind: "payroll_run",
        id: "id",
    },
    SubjectDef {
        action: "payroll.review",
        kind: "payroll_run",
        id: "id",
    },
    SubjectDef {
        action: "payroll.reopen",
        kind: "payroll_run",
        id: "id",
    },
    SubjectDef {
        action: "payroll.close",
        kind: "payroll_run",
        id: "id",
    },
    SubjectDef {
        action: "payroll.cancel",
        kind: "payroll_run",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        // ─────────────────────── the rates ───────────────────────
        ActionDef {
            name: "payroll.rates",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The payroll rates of a year, each with its days, its source, whether the owner accepted it and what the product's file says where it differs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ParameterFilter = read(input)?;
                    rows(&rates::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.awaited",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The payroll figures nobody has published yet for a year whose rates file the product offers, and who publishes each",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { rows(&rates::awaited(&ctx).await?) }),
        },
        ActionDef {
            name: "payroll.rate",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One payroll rate: its value, its days and where it was read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&rates::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.add_rate",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A payroll rate typed, from a day until a day, waiting for the owner to accept it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewParameter = read(input)?;
                    let made = rates::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:payroll.rate", &id)
                })
            },
        },
        ActionDef {
            name: "payroll.delete_rate",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take back a payroll rate no closed run used",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    rates::delete(&ctx, &input.id).await
                })
            },
        },
        ActionDef {
            name: "payroll.take_rate",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take the value the product's rates file gives in place of a payroll rate, for the days no closed run used; it waits for the owner to accept it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let made = rates::take(&ctx, &input.id).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:payroll.rate", &id)
                })
            },
        },
        ActionDef {
            name: "payroll.accept",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "The owner accepts every payroll rate in force between two days, so runs of those days work out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Accepting = read(input)?;
                    rates::accept(&ctx, input).await
                })
            },
        },
        ActionDef {
            name: "payroll.load_file",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write a year's payroll rates from a file the product offers, each with its source, none accepted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Loading = read(input)?;
                    out(&rates::load(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.settings",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether the workspace takes the treasury's discount on the employer's share, and at the manufacturing rate",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&rates::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "payroll.set_settings",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The owner says whether the workspace takes the treasury's discount, and at the manufacturing rate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut input = input;
                    // The screen's detail sends the settings' id beside them.
                    if let Some(fields) = input.as_object_mut() {
                        fields.remove("id");
                    }
                    let input: SettingsChange = read(input)?;
                    out(&rates::set_settings(&ctx, input).await?)
                })
            },
        },
        // ─────────────────────── pay cards ───────────────────────
        ActionDef {
            name: "payroll.cards",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The pay cards: each person's gross monthly wage from a day",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { rows(&cards::list(ctx.handle(), None).await?) })
            },
        },
        ActionDef {
            name: "payroll.card",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One pay card",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&cards::get(ctx.handle(), &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.add_card",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A person's gross monthly wage from a day, with meal and travel in cash and a disability's degree",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCard = read(input)?;
                    let made = cards::create(&ctx, input).await?;
                    let id = made.id.clone();
                    leading_to(&made, "screen:payroll.card", &id)
                })
            },
        },
        // ─────────────────────── runs ───────────────────────
        ActionDef {
            name: "payroll.runs",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The payroll runs, the latest month first",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { rows(&runs::list(&ctx).await?) }),
        },
        ActionDef {
            name: "payroll.run",
            permission: "payroll.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One month's run: each person's line and the totals",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&runs::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.create_run",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A draft run of a month; a month is run once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRun = read(input)?;
                    let made = runs::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:payroll.run", &id)
                })
            },
        },
        ActionDef {
            name: "payroll.work_out",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Work a draft run out: a line for every pay card in force, on the accepted rates",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&runs::work_out(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.change_line",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "What is paid beside a person's wage in a draft run, and the days meal and travel were paid for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: LineChange = read(input)?;
                    out(&runs::change_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.review",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark a worked-out run reviewed: its lines are frozen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&runs::review(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.reopen",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a reviewed run back to a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&runs::reopen(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.close",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a reviewed run: its payslips are final and the books are told once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&runs::close(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "payroll.cancel",
            permission: "payroll.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a run that is not closed; it is kept and its month is free again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&runs::cancel(&ctx, input).await?)
                })
            },
        },
        // ─────────────────────── payslips ───────────────────────
        ActionDef {
            name: "payroll.payslips",
            permission: "payroll.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "This person's own payslips, of closed runs",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { rows(&runs::mine(&ctx).await?) }),
        },
        ActionDef {
            name: "payroll.payslip",
            permission: "payroll.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One payslip with every line of its working: one's own, or any for whoever runs payroll",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&runs::payslip(&ctx, &input.id).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[("payroll.change_line", "id", "payroll_line")],
        current: &[
            "payroll.accept",
            "payroll.add_card",
            "payroll.add_rate",
            "payroll.create_run",
            "payroll.delete_rate",
            "payroll.load_file",
            "payroll.set_settings",
        ],
    };
