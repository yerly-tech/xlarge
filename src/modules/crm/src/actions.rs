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
