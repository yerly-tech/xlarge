//! What this module can be asked to do (spec 113): claims written line by
//! line, submitted, approved by another or sent back, and paid; a receipt
//! read by the workspace's model; the categories and their accounts.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    AdvanceFilter, At, ById, CardOnClaim, CategoryChange, ClaimChange, ClaimFilter, LineChange,
    NewAdvance, NewCard, NewCategory, NewClaim, NewLine, Paying, ReInvoicing, Reading, Refusing,
    Settling,
};
use crate::{advances, cards, categories, claims, receipts};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn page<T: Serialize>(rows: &[T]) -> Result<serde_json::Value> {
    Ok(serde_json::json!({ "rows": out(&rows)?, "next": null }))
}

/// An answer that opens its claim's own screen next.
fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": "screen:expense.claim", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "expense.create",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.update",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.add_line",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.read_receipt",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.update_line",
        kind: "expense_line",
        id: "id",
    },
    SubjectDef {
        action: "expense.remove_line",
        kind: "expense_line",
        id: "id",
    },
    SubjectDef {
        action: "expense.submit",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.approve",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.refuse",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.pay",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.add_category",
        kind: "expense_category",
        id: "id",
    },
    SubjectDef {
        action: "expense.update_category",
        kind: "expense_category",
        id: "id",
    },
    SubjectDef {
        action: "expense.archive_category",
        kind: "expense_category",
        id: "id",
    },
    SubjectDef {
        action: "expense.restore_category",
        kind: "expense_category",
        id: "id",
    },
    SubjectDef {
        action: "expense.set_card",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.reinvoice",
        kind: "expense_claim",
        id: "id",
    },
    SubjectDef {
        action: "expense.grant_advance",
        kind: "expense_advance",
        id: "id",
    },
    SubjectDef {
        action: "expense.settle_advance",
        kind: "expense_advance",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "expense.list",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One's own expense claims, newest first, by state, searched by number and title",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut filter: ClaimFilter = read(input)?;
                    filter.whose = None;
                    out(&claims::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "expense.everybody",
            permission: "expense.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody's expense claims, newest first, by state, searched by number, title and person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut filter: ClaimFilter = read(input)?;
                    filter.whose = Some("all".into());
                    out(&claims::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "expense.get",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One expense claim: its lines, its totals by category and what may be done with it now",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&claims::claim(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "expense.create",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new expense claim of one's own for a month, a draft, numbered",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = claims::create(&ctx, read::<NewClaim>(input)?).await?;
                    let id = made.listed.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "expense.update",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a draft claim's title or month",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&claims::update(&ctx, read::<ClaimChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "expense.add_line",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One more expense on a draft claim: its day, category, amount with its VAT, a note and the receipt",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&claims::add_line(&ctx, read::<NewLine>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "expense.read_receipt",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read a receipt's picture with the workspace's model into a new line of a draft claim, for its person to check",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&receipts::read(&ctx, read::<Reading>(input)?).await?) })
            },
        },
        ActionDef {
            name: "expense.line",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of an expense claim, with its claim",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&claims::line(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "expense.receipt",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The receipt of a line of an expense claim, for its download",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    claims::receipt_of(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "expense.update_line",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a line of a draft claim; its VAT is worked out again",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&claims::update_line(&ctx, read::<LineChange>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "expense.remove_line",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a draft claim",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    let claim = claims::remove_line(&ctx, &asked.id).await?;
                    let id = claim.listed.row.id.clone();
                    leading_to(&claim, &id)
                })
            },
        },
        ActionDef {
            name: "expense.submit",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Submit a draft claim with its lines for approval; its lines no longer change",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&claims::submit(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "expense.approve",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve a submitted claim, never one's own; its expenses are due to the books",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&claims::approve(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "expense.refuse",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a submitted claim back to its person as a draft, with the reason",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&claims::refuse(&ctx, read::<Refusing>(input)?).await?) })
            },
        },
        ActionDef {
            name: "expense.pay",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record an approved claim as paid to its person, from the cash or a bank account",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&claims::pay(&ctx, read::<Paying>(input)?).await?) })
            },
        },
        // ── company cards, re-invoicing and advances (spec 178) ──
        ActionDef {
            name: "expense.cards",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The company cards the workspace pays with",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { page(&cards::list(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "expense.add_card",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A company card: its name, its account and its last four digits",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&cards::add(&ctx, read::<NewCard>(input)?).await?) })
            },
        },
        ActionDef {
            name: "expense.set_card",
            permission: "expense.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say that a draft claim was paid by a company card, or take it off one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&cards::set_on_claim(&ctx, read::<CardOnClaim>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "expense.reinvoice",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Re-invoice an approved or paid claim onto the customer's open sales order, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::reinvoice::reinvoice(&ctx, read::<ReInvoicing>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "expense.advances",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Advances: one's own, or everybody's for a manager, and what is left of each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&advances::list(&ctx, read::<AdvanceFilter>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "expense.grant_advance",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a person money before they spend it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&advances::grant(&ctx, read::<NewAdvance>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "expense.settle_advance",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Settle an approved claim against an open advance, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&advances::settle(&ctx, read::<Settling>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "expense.categories",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The expense categories and the accounts they post to, those in use first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": categories::all(ctx.handle()).await? }))
                })
            },
        },
        ActionDef {
            name: "expense.category",
            permission: "expense.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One expense category and the account it posts to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&categories::get(ctx.handle(), &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "expense.category_choices",
            permission: "expense.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The expense categories in use, for a line's picker",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&categories::choices(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "expense.add_category",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new expense category, posting to the account given (770 where none is)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&categories::add(ctx.handle(), read::<NewCategory>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "expense.update_category",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename an expense category, send it to another account, or set its re-invoice product",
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
            name: "expense.archive_category",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an expense category away; lines already naming it keep it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&categories::set_archived(ctx.handle(), &asked.id, true).await?)
                })
            },
        },
        ActionDef {
            name: "expense.restore_category",
            permission: "expense.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a put-away expense category back into use",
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
        lookups: &[xlarge_platform::registry::WriteCompany {
            action: "expense.settle_advance",
            fields: &["advance"],
            resolve: |ctx, input| Box::pin(advances::company_named(ctx.handle(), input)),
        }],
        records: &[],
        current: &[
            "expense.add_card",
            "expense.add_category",
            "expense.grant_advance",
        ],
    };
