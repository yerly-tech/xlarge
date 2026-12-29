//! What this module can be asked to do (spec 129): the suggestion box and
//! staff surveys.
//!
//! The two that end in `_unnamed` keep nothing of who sent them
//! (`xlarge_platform::registry::UNNAMED`): their handler writes no account
//! and they answer only that they came.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    Answering, At, ById, Deciding, NewSuggestion, NewSurvey, Reviewing, SuggestionFilter,
};
use crate::{open, suggestions, surveys};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// What each write is about, for the chain (spec 008). Never one sent
/// without a name.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "feedback.suggest",
        kind: "suggestion",
        id: "id",
    },
    SubjectDef {
        action: "feedback.take_up",
        kind: "suggestion",
        id: "id",
    },
    SubjectDef {
        action: "feedback.accept",
        kind: "suggestion",
        id: "id",
    },
    SubjectDef {
        action: "feedback.decline",
        kind: "suggestion",
        id: "id",
    },
    SubjectDef {
        action: "feedback.create_survey",
        kind: "survey",
        id: "id",
    },
    SubjectDef {
        action: "feedback.close_survey",
        kind: "survey",
        id: "id",
    },
    SubjectDef {
        action: "feedback.create_open",
        kind: "open_survey",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "feedback.suggestions",
            permission: "feedback.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The suggestions: a reviewer's every one, anybody else's those they sent with their name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let input: SuggestionFilter = read(input)?;
                    out(&suggestions::list(&ctx, input, page).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.suggestion",
            permission: "feedback.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One suggestion: a reviewer's any, anybody else's their own named one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&suggestions::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.suggest",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A suggestion with the sender's name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSuggestion = read(input)?;
                    out(&suggestions::suggest(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.suggest_unnamed",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A suggestion without a name: nothing of who sent it is kept anywhere",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSuggestion = read(input)?;
                    suggestions::suggest_unnamed(&ctx, input).await
                })
            },
        },
        ActionDef {
            name: "feedback.take_up",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A reviewer takes a received suggestion up for review",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Deciding = read(input)?;
                    out(&suggestions::take_up(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.accept",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A reviewer accepts a suggestion; its writer, when named, is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Deciding = read(input)?;
                    out(&suggestions::accept(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.decline",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A reviewer declines a suggestion with the reason; its writer, when named, is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Deciding = read(input)?;
                    out(&suggestions::decline(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.settings",
            permission: "feedback.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who reviews suggestions besides the owner",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let settings = suggestions::settings(ctx.handle()).await?;
                    let mut people = Vec::with_capacity(settings.reviewers.len());
                    for id in &settings.reviewers {
                        if let Ok(user) =
                            xlarge_platform::identity::get_by_id(ctx.handle(), id).await
                        {
                            people.push(serde_json::json!({ "id": id, "name": user.name, "email": user.email }));
                        }
                    }
                    // Not `rows`: an answer with rows is read as a list.
                    Ok(serde_json::json!({
                        "items": people,
                        "version": settings.version,
                        "mayChange": ctx.role() == xlarge_platform::identity::Role::Owner,
                    }))
                })
            },
        },
        ActionDef {
            name: "feedback.set_reviewer",
            permission: "feedback.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The owner names a reviewer of suggestions, or no longer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reviewing = read(input)?;
                    out(&suggestions::set_reviewer(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.surveys",
            permission: "feedback.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The surveys: those open today, and a manager's every one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&surveys::list(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.survey",
            permission: "feedback.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One survey, and its results counted without names once five have answered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&surveys::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.create_survey",
            permission: "feedback.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new survey of questions, open from a day until a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSurvey = read(input)?;
                    let made = surveys::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:feedback.survey", "about": { "id": id } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "feedback.close_survey",
            permission: "feedback.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a survey today; its answers are kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&surveys::close(&ctx, &input.id, input.version).await?)
                })
            },
        },
        ActionDef {
            name: "feedback.answer_unnamed",
            permission: "feedback.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Answer a survey once, without a name: no answer is ever linked to anybody",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Answering = read(input)?;
                    surveys::answer(&ctx, input).await
                })
            },
        },
        ActionDef {
            name: "feedback.create_open",
            permission: "feedback.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An open survey: a link anybody answers without an account",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: open::NewOpen = read(input)?;
                    out(&open::create(&ctx, input).await?)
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
            "feedback.create_open",
            "feedback.create_survey",
            "feedback.set_reviewer",
        ],
    };
