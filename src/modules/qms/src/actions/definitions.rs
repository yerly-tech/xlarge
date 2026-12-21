// file-size: definitions is one action table function of about 856 lines; cutting it would change code, not move it.

use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::alerts;
use crate::annual;
use crate::audits;
use crate::capa;
use crate::model::{
    At, ById, EscalationDays, Filter, NewAction, NewCause, NewEffectiveness, OpenCapa, SourceAt,
};
use crate::objectives;
use crate::reviews;
use crate::risks;
use crate::satisfaction;

use super::{back, onto, out, pointed};

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "qms.capas",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The CAPAs, not the closed ones unless a state is asked for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&capa::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.capa",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One CAPA with its actions, causes and effectiveness",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&capa::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.open",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a CAPA for a nonconformity, an incident, a complaint or an audit finding, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OpenCapa = read(input)?;
                    pointed(&capa::open_for(&ctx, &input.kind, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.for_source",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether a source already has a CAPA, without opening one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SourceAt = read(input)?;
                    out(&capa::for_source(&ctx, &input.kind, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.start",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a CAPA from open to in progress",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    back(&capa::start(&ctx, input).await?, &id)
                })
            },
        },
        ActionDef {
            name: "qms.close",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a CAPA once its actions are done and its effectiveness is recorded",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    back(&capa::close(&ctx, input).await?, &id)
                })
            },
        },
        ActionDef {
            name: "qms.add_action",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a corrective or preventive action, with a person and a due day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAction = read(input)?;
                    let id = input.id.clone();
                    back(&capa::add_action(&ctx, input).await?, &id)
                })
            },
        },
        ActionDef {
            name: "qms.finish_action",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an action done, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let done = capa::finish_action(&ctx, &input.id).await?;
                    let id = done.row.id.clone();
                    back(&done, &id)
                })
            },
        },
        ActionDef {
            name: "qms.add_cause",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write one 6M cause category on a CAPA, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCause = read(input)?;
                    let id = input.id.clone();
                    back(&capa::add_cause(&ctx, input).await?, &id)
                })
            },
        },
        ActionDef {
            name: "qms.record_effectiveness",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record whether the CAPA worked, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEffectiveness = read(input)?;
                    let id = input.id.clone();
                    back(&capa::record_effectiveness(&ctx, input).await?, &id)
                })
            },
        },
        ActionDef {
            name: "qms.open_from_nonconformity",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the one CAPA for this nonconformity, or go to the one it has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    pointed(&capa::open_for(&ctx, "nonconformity", &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.open_from_incident",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the one CAPA for this incident, or go to the one it has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    pointed(&capa::open_for(&ctx, "incident", &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.open_from_complaint",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the one CAPA for this complaint, or go to the one it has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    pointed(&capa::open_for(&ctx, "complaint", &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.audits",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The internal audits, not the closed ones unless a state is asked for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&audits::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.audit",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One internal audit with its answers and findings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&audits::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.finding",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One audit finding, and which step it can take",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&audits::get_finding(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.questions",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The question bank, clause headings and any the workspace added, or those matching what was typed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    let bank = audits::questions_matching(&ctx, input.query.as_deref()).await?;
                    let mut value = out(&bank)?;
                    // A screen's table and a record picker both read `rows`.
                    value["rows"] = value
                        .get("questions")
                        .cloned()
                        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "qms.plan_audit",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Plan an internal audit",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: audits::NewAudit = read(input)?;
                    let planned = audits::plan(&ctx, input).await?;
                    let id = planned.row.id.clone();
                    onto(&planned, "screen:qms.audit", &id)
                })
            },
        },
        ActionDef {
            name: "qms.start_audit",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a planned audit so it can be carried out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    onto(&audits::start(&ctx, input).await?, "screen:qms.audit", &id)
                })
            },
        },
        ActionDef {
            name: "qms.close_audit",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close an audit that is being carried out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    onto(&audits::close(&ctx, input).await?, "screen:qms.audit", &id)
                })
            },
        },
        ActionDef {
            name: "qms.add_question",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a clause to the question bank",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: audits::NewQuestion = read(input)?;
                    out(&audits::add_question(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.change_question",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a question's title. The clause stays.",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: audits::QuestionChange = read(input)?;
                    out(&audits::change_question(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.answer",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record one answer for a question on an audit being carried out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: audits::NewAnswer = read(input)?;
                    let id = input.id.clone();
                    onto(&audits::answer(&ctx, input).await?, "screen:qms.audit", &id)
                })
            },
        },
        ActionDef {
            name: "qms.add_finding",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write a finding on an audit being carried out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: audits::NewFinding = read(input)?;
                    let finding = audits::add_finding(&ctx, input).await?;
                    onto(&finding, "screen:qms.audit", &finding.row.audit)
                })
            },
        },
        ActionDef {
            name: "qms.resolve_finding",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a finding from open to resolved",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let finding = audits::resolve(&ctx, input).await?;
                    let id = finding.row.id.clone();
                    onto(&finding, "screen:qms.finding", &id)
                })
            },
        },
        ActionDef {
            name: "qms.verify_finding",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a finding from resolved to verified",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let finding = audits::verify(&ctx, input).await?;
                    let id = finding.row.id.clone();
                    onto(&finding, "screen:qms.finding", &id)
                })
            },
        },
        ActionDef {
            name: "qms.close_finding",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a verified finding",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let finding = audits::close_finding(&ctx, input).await?;
                    let id = finding.row.id.clone();
                    onto(&finding, "screen:qms.finding", &id)
                })
            },
        },
        ActionDef {
            name: "qms.reviews",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The management reviews, not the finalised ones unless a state is asked for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&reviews::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.review",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One management review with the inputs copied when it was drafted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&reviews::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.draft_review",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Draft a management review and copy the inputs as they are now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: reviews::NewReview = read(input)?;
                    let drafted = reviews::draft(&ctx, input).await?;
                    let id = drafted.row.id.clone();
                    onto(&drafted, "screen:qms.review", &id)
                })
            },
        },
        ActionDef {
            name: "qms.write_decisions",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the decisions of a draft management review",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: reviews::Decisions = read(input)?;
                    let id = input.id.clone();
                    onto(
                        &reviews::write_decisions(&ctx, input).await?,
                        "screen:qms.review",
                        &id,
                    )
                })
            },
        },
        ActionDef {
            name: "qms.add_review_action",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add an action to a draft management review",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: reviews::NewReviewAction = read(input)?;
                    let id = input.id.clone();
                    onto(
                        &reviews::add_action(&ctx, input).await?,
                        "screen:qms.review",
                        &id,
                    )
                })
            },
        },
        ActionDef {
            name: "qms.finalise_review",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Finalise a management review so it is never edited",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    onto(
                        &reviews::finalise(&ctx, input).await?,
                        "screen:qms.review",
                        &id,
                    )
                })
            },
        },
        ActionDef {
            name: "qms.risks",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The risk register, not the closed ones unless a state is asked for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&risks::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.risk",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One risk with its score, its band and its reviews",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&risks::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.add_risk",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a risk or an opportunity, with a likelihood, an impact and a review day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: risks::NewRisk = read(input)?;
                    let added = risks::add(&ctx, input).await?;
                    let id = added.row.id.clone();
                    onto(&added, "screen:qms.risk", &id)
                })
            },
        },
        ActionDef {
            name: "qms.rescore",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a risk's likelihood and impact again. The score is read from them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: risks::Rescore = read(input)?;
                    let id = input.id.clone();
                    onto(&risks::rescore(&ctx, input).await?, "screen:qms.risk", &id)
                })
            },
        },
        ActionDef {
            name: "qms.review_risk",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a review of a risk and set its next review day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: risks::NewRiskReview = read(input)?;
                    let id = input.id.clone();
                    onto(&risks::review(&ctx, input).await?, "screen:qms.risk", &id)
                })
            },
        },
        ActionDef {
            name: "qms.close_risk",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a risk so its review day no longer rings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    let id = input.id.clone();
                    onto(&risks::close(&ctx, input).await?, "screen:qms.risk", &id)
                })
            },
        },
        ActionDef {
            name: "qms.set_bands",
            permission: "qms.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the scores where a risk becomes medium and high",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: risks::NewBands = read(input)?;
                    out(&risks::set_bands(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.set_escalation",
            permission: "qms.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set how many days an overdue action waits before the manager is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: EscalationDays = read(input)?;
                    out(&alerts::set_escalation(&ctx, input.days).await?)
                })
            },
        },
        ActionDef {
            name: "qms.objectives",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The quality objectives, each active from the day it was created",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&objectives::list(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "qms.objective",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One quality objective and its results, oldest period first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&objectives::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.add_objective",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Create a quality objective, active, with a target and a measure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: objectives::NewObjective = read(input)?;
                    let added = objectives::add(&ctx, input).await?;
                    let id = added.row.id.clone();
                    onto(&added, "screen:qms.objective", &id)
                })
            },
        },
        ActionDef {
            name: "qms.record_result",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a quality objective's result for one period, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: objectives::NewResult = read(input)?;
                    let recorded = objectives::record(&ctx, input).await?;
                    let id = recorded.row.id.clone();
                    onto(&recorded, "screen:qms.objective", &id)
                })
            },
        },
        ActionDef {
            name: "qms.surveys",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The satisfaction surveys, newest day first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&satisfaction::list(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "qms.survey",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One satisfaction survey and its answers",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&satisfaction::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.add_survey",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask a satisfaction survey on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: satisfaction::NewSurvey = read(input)?;
                    let added = satisfaction::add(&ctx, input).await?;
                    let id = added.row.id.clone();
                    onto(&added, "screen:qms.survey", &id)
                })
            },
        },
        ActionDef {
            name: "qms.answer_survey",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record one answer to a satisfaction survey",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: satisfaction::NewAnswer = read(input)?;
                    let answered = satisfaction::answer(&ctx, input).await?;
                    let id = answered.row.id.clone();
                    onto(&answered, "screen:qms.survey", &id)
                })
            },
        },
        ActionDef {
            name: "qms.satisfaction",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The satisfaction trend for the last twelve months, read and never kept",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&satisfaction::trend(&ctx).await?) }),
        },
        ActionDef {
            name: "qms.rate_report",
            permission: "qms.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A customer rates their own report once, from the portal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: satisfaction::NewRating = read(input)?;
                    out(&satisfaction::rate(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "qms.annual_reports",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The annual quality reports, newest year first",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&annual::list(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "qms.annual_report",
            permission: "qms.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One annual quality report, as it was frozen when it was signed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&annual::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "qms.make_annual_report",
            permission: "qms.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Make the year's quality report, sign it and freeze it",
            personal: &["password", "appCode"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: annual::NewReport = read(input)?;
                    let made = annual::make(&ctx, input).await?;
                    let id = made.id.clone();
                    onto(&made, "screen:qms.annual_report", &id)
                })
            },
        },
    ]
}
