//! What this module publishes (spec 091, spec 175): leads and their pipeline,
//! their activities, won to a partner and a quote, the figures, the form's
//! settings, and the owner's WhatsApp switch. The form itself is the server's
//! door (`inquiry_form.rs`).

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::deals;
use crate::merge;
use crate::model::{
    At, ById, DealFilter, DealRef, FormChange, LeadChange, LeadFilter, Losing, MergePair, Moving,
    MovingDeal, Naming, NewActivity, NewDeal, NewLead, NewPipeline, NewReason, NewStage, NewTag,
    StageRobot, Winning,
};
use crate::pipeline;
use crate::whatsapp;

mod defs_deals;
mod defs_insight;
mod defs_leads;
mod defs_mine;
mod defs_pipeline;
mod defs_stages;
mod defs_whatsapp;
mod subjects;

pub use subjects::SUBJECTS;

fn with_unfinished<T: Serialize>(
    card: &T,
    items: &[crate::model::Activity],
) -> Result<serde_json::Value> {
    let mut answer = out(card)?;
    let choices: Vec<_> = items
        .iter()
        .filter(|a| !a.done)
        .map(|a| {
            serde_json::json!({
                "id": a.id,
                "text": a.text,
                "selection": format!("{}:{}", a.id, a.version),
            })
        })
        .collect();
    answer["unfinished"] = choices.into();
    Ok(answer)
}

// A card sends the activity as one choice. Direct callers send both fields.
fn selected_activity(input: serde_json::Value) -> Result<At> {
    read(activity_named(input))
}

fn activity_named(mut input: serde_json::Value) -> serde_json::Value {
    if input.get("version").is_none()
        && let Some((id, version)) = input["id"].as_str().and_then(|v| v.rsplit_once(':'))
        && let Ok(version) = version.parse::<i64>()
    {
        input["id"] = id.to_owned().into();
        input["version"] = version.into();
    }
    input
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// A lead's personal fields (module.toml's [[personal]]): their values never
/// reach the chain.
const PERSONAL: &[&str] = &["contact", "email", "phone", "message", "referredBy"];

fn to_the_lead(mut answer: serde_json::Value) -> serde_json::Value {
    let id = answer["id"].clone();
    answer["next"] = serde_json::json!({ "screen": "screen:crm.lead", "about": { "id": id } });
    answer
}

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = Vec::new();
    actions.extend(defs_leads::definitions());
    actions.extend(defs_stages::definitions());
    actions.extend(defs_pipeline::definitions());
    actions.extend(defs_deals::definitions());
    actions.extend(defs_whatsapp::definitions());
    actions.extend(defs_mine::definitions());
    actions.extend(defs_insight::definitions());
    actions.extend(crate::depth::definitions());
    actions.extend(crate::plans::definitions());
    actions
}

use xlarge_platform::registry::{WriteCompany, record_company};

const WRITE_COMPANIES: &[WriteCompany] = &[
    // The choice of a card is taken apart before the record is looked for.
    WriteCompany {
        action: "crm.done_activity",
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let input = activity_named(input);
                match named(&input, &[("id", "crm_activity")]) {
                    Some((field, kind, id)) => record_company(ctx.handle(), kind, id, field).await,
                    None => Ok(None),
                }
            })
        },
    },
    // After another stage, or at the end of a pipeline; the first pipeline of
    // the current company when neither is named.
    WriteCompany {
        action: "crm.add_stage",
        fields: &["after", "pipeline"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match named(
                    &input,
                    &[("after", "crm_stage"), ("pipeline", "crm_pipeline")],
                ) {
                    Some((field, kind, id)) => record_company(ctx.handle(), kind, id, field).await,
                    None => Ok(None),
                }
            })
        },
    },
    WriteCompany {
        action: "crm.add_plan_step",
        fields: &["plan", "id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let plans = [("plan", "crm_activity_plan"), ("id", "crm_activity_plan")];
                match named(&input, &plans) {
                    Some((field, kind, id)) => record_company(ctx.handle(), kind, id, field).await,
                    None => Ok(None),
                }
            })
        },
    },
    WriteCompany {
        action: "crm.send_whatsapp",
        fields: &["record", "lead", "deal", "id"],
        resolve: |ctx, input| Box::pin(crate::thread::company_named(ctx.handle(), input)),
    },
];

/// The first of these fields that is filled in, in the order the write reads
/// them, with the kind of record it names.
fn named<'a>(
    input: &'a serde_json::Value,
    fields: &[(&'static str, &'static str)],
) -> Option<(&'static str, &'static str, &'a str)> {
    fields.iter().find_map(|&(field, kind)| {
        input[field]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .map(|id| (field, kind, id))
    })
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("crm.add_activity", "id", "crm_lead"),
            ("crm.apply_activity_plan", "lead", "crm_lead"),
            ("crm.archive_reason", "id", "crm_reason"),
            ("crm.archive_reveal_rule", "id", "crm_reveal_rule"),
            ("crm.archive_stage", "id", "crm_stage"),
            ("crm.create", "stage", "crm_stage"),
            ("crm.merge", "id", "crm_lead"),
            ("crm.open_deal", "pipeline", "crm_pipeline"),
            ("crm.quote", "id", "crm_lead"),
            ("crm.remove_stage", "id", "crm_stage"),
            ("crm.rename_stage", "id", "crm_stage"),
            ("crm.restore_stage", "id", "crm_stage"),
            ("crm.robot_quote", "deal", "crm_deal"),
            ("crm.robot_remind", "deal", "crm_deal"),
            ("crm.robot_todo", "deal", "crm_deal"),
            ("crm.schedule_meeting", "deal|id", "crm_deal"),
            ("crm.set_assign_rule", "team", "crm_team"),
            ("crm.tag", "id", "crm_lead"),
        ],
        current: &[
            "crm.activities_due",
            "crm.add_activity_plan",
            "crm.add_pipeline",
            "crm.add_reason",
            "crm.add_recurring_plan",
            "crm.add_reveal_rule",
            "crm.mine",
            "crm.receive_whatsapp",
            "crm.reveal_visitor",
            "crm.set_form",
            "crm.set_reveal",
            "crm.set_team",
            "crm.set_whatsapp",
            "crm.stage_robot",
        ],
    };
