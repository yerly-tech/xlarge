//! Leads in the workspace's own pipeline (spec 091): stages in its order,
//! leads moved between them, won, lost with a reason and reopened; their
//! activities and the bell on the day one is due; a won lead made a partner
//! and given a quote; the pipeline's figures; and the website's form.
//!
//! Nothing derivable is stored: a stage's count and worth, and which stage is
//! first, are read from the leads and the stages' order each time
//! (docs/invariants.md 342, 343, 347, 348).

mod activities;
mod figures;
mod form;
mod leads;
mod reasons;
mod stages;

use rust_decimal::Decimal;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Activity, LeadRow};

pub use activities::{add_activity, done_activity, due_today};
pub(crate) use activities::{mirror_deal, mirror_lead, mirror_saved, say_activity};
pub use figures::pipeline;
pub use form::{form, inquiry, people, set_form};
pub(crate) use leads::lead_company;
#[cfg(test)]
use leads::predicted_score;
pub use leads::{
    create, create_under, lead, lead_row, leads, lose, make_partner, move_to, of_partner, quote,
    reopen, update, win,
};
pub(crate) use reasons::reason_company;
pub use reasons::{add_reason, archive_reason, open_reasons, reasons};
pub(crate) use stages::stage_company;
pub use stages::{
    add_stage, archive_stage, first_stage, first_stage_in, open_stages, remove_stage, rename_stage,
    stage, stages,
};

const STAGE_FIELDS: &str = "record::id(id) AS id, name, position, archived, version, \
     IF pipeline = NONE THEN NONE ELSE record::id(pipeline) END AS pipeline, \
     IF pipeline = NONE THEN NONE ELSE pipeline.name END AS pipeline_name, \
     days, robot";
const REASON_FIELDS: &str = "record::id(id) AS id, name, archived, version";
const LEAD_FIELDS: &str = "record::id(id) AS id, title, company, contact, email, phone, message, \
     source, IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     worth, likelihood, priority, referred_by, closes_on, note, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     record::id(stage) AS stage, stage.name AS stage_name, state, \
     IF lost_reason = NONE THEN NONE ELSE record::id(lost_reason) END AS lost_reason, \
     IF lost_reason = NONE THEN NONE ELSE lost_reason.name END AS lost_reason_name, \
     lost_note, decided_on, merged_into, version";
pub(crate) const ACTIVITY_FIELDS: &str = "record::id(id) AS id, \
     IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead, \
     IF deal = NONE THEN NONE ELSE record::id(deal) END AS deal, \
     kind, text, by_robot, due_on, IF person = NONE THEN NONE ELSE record::id(person) END AS person, done, version";

const SOURCES: [&str; 9] = [
    "manual", "website", "referral", "event", "phone", "other", "whatsapp", "mined", "revealed",
];
const PRIORITIES: [&str; 4] = ["low", "medium", "high", "very_high"];
const KINDS: [&str; 5] = ["call", "meeting", "email", "note", "todo"];

/// The four stages a pipeline starts with and the reasons a lead is lost,
/// as dictionary codes every reader reads in their own language.
pub const SOWN_STAGES: [&str; 4] = [
    "crm.stage.new",
    "crm.stage.qualified",
    "crm.stage.proposal",
    "crm.stage.negotiation",
];
/// The default pipeline. A dictionary code, read in the reader's language.
pub const SALES: &str = "crm.pipeline.sales";

pub const SOWN_REASONS: [&str; 4] = [
    "crm.reason.price",
    "crm.reason.competitor",
    "crm.reason.timing",
    "crm.reason.no_need",
];

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn current_company(handle: &Handle) -> String {
    handle
        .company_scope()
        .current
        .unwrap_or_else(|| "the".to_string())
}

fn form_id(company: &str) -> String {
    if company == "the" {
        "form".to_string()
    } else {
        company.to_string()
    }
}

fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(day) => chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|date| Some(date.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("crm.bad_day").on_field(field)),
    }
}

fn a_likelihood(given: Option<i64>) -> Result<Option<i64>> {
    match given {
        Some(n) if !(0..=100).contains(&n) => {
            Err(AppError::new("crm.bad_likelihood").on_field("likelihood"))
        }
        other => Ok(other),
    }
}

fn a_worth(given: Option<Decimal>) -> Result<Option<Decimal>> {
    match given {
        Some(n) if n < Decimal::ZERO => Err(AppError::new("crm.bad_worth").on_field("worth")),
        other => Ok(other),
    }
}

fn a_source(given: Option<String>) -> Result<Option<String>> {
    match tidy(given) {
        Some(source) if !SOURCES.contains(&source.as_str()) => {
            Err(AppError::new("crm.bad_source").on_field("source"))
        }
        other => Ok(other),
    }
}

fn a_priority(given: Option<String>) -> Result<Option<String>> {
    match tidy(given) {
        Some(priority) if !PRIORITIES.contains(&priority.as_str()) => {
            Err(AppError::new("crm.bad_priority").on_field("priority"))
        }
        other => Ok(other),
    }
}

fn a_referred(given: Option<String>) -> Result<Option<String>> {
    match tidy(given) {
        Some(name) if name.chars().count() > 200 => {
            Err(AppError::new("crm.referred_by_long").on_field("referredBy"))
        }
        other => Ok(other),
    }
}

pub(crate) async fn person(handle: &Handle, email: &str, field: &str) -> Result<String> {
    xlarge_platform::identity::get_user(handle, email.trim())
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("crm.no_such_person")
                .with("email", email)
                .on_field(field)
        })
}

/// Somebody who may be given work of this company: a lead, a deal, a to-do.
pub(crate) async fn a_worker(
    handle: &Handle,
    named: &str,
    field: &str,
    company: &str,
) -> Result<String> {
    xlarge_platform::identity::person_for_work(handle, named, company)
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("crm.no_such_person")
                .with("email", named)
                .on_field(field)
        })
}

pub(crate) async fn email_of(handle: &Handle, id: &str) -> Result<String> {
    Ok(xlarge_platform::identity::get_by_id(handle, id)
        .await?
        .email)
}

pub(crate) async fn lead_people(handle: &Handle, rows: &mut [LeadRow]) -> Result<()> {
    for row in rows {
        if let Some(id) = row.salesperson.clone() {
            row.salesperson = Some(email_of(handle, &id).await?);
        }
    }
    Ok(())
}

pub(crate) async fn activity_people(handle: &Handle, rows: &mut [Activity]) -> Result<()> {
    for row in rows {
        if let Some(id) = row.person.clone() {
            row.person = Some(email_of(handle, &id).await?);
        }
    }
    Ok(())
}

async fn a_partner(handle: &Handle, partner: &str) -> Result<()> {
    match xlarge_module_partners::published::kind_of(handle, partner).await? {
        Some(_) => Ok(()),
        None => Err(AppError::not_found("crm.no_such_partner").on_field("partner")),
    }
}

// ─────────────────────────── what is sown ────────────────────────────

/// The four stages, the reasons and the form, switched off: each only where
/// none is there yet, so sowing again makes nothing more, once-marker or not.
pub async fn sow(handle: &Handle) -> Result<usize> {
    let stages: Vec<serde_json::Value> = SOWN_STAGES
        .iter()
        .enumerate()
        .map(|(at, name)| serde_json::json!({ "name": name, "position": at + 1 }))
        .collect();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM crm_pipeline
                 WHERE name = $sales AND company_ref = type::record('company', $company) LIMIT 1) = 0 {
                 CREATE crm_pipeline SET company_ref = type::record('company', $company),
                     name = $sales, position = 1;
             };
             LET $pipeline = (SELECT VALUE id FROM crm_pipeline
                 WHERE name = $sales AND company_ref = type::record('company', $company) ORDER BY id LIMIT 1)[0];
             IF array::len(SELECT VALUE id FROM crm_stage
                 WHERE company_ref = type::record('company', $company) LIMIT 1) = 0 {
                 FOR $stage IN $stages {
                     CREATE crm_stage SET company_ref = type::record('company', $company),
                         name = $stage.name, position = $stage.position, pipeline = $pipeline;
                 };
             };
             IF array::len(SELECT VALUE id FROM crm_reason
                 WHERE company_ref = type::record('company', $company) LIMIT 1) = 0 {
                 FOR $reason IN $reasons {
                     CREATE crm_reason SET company_ref = type::record('company', $company), name = $reason;
                 };
             };
             IF array::len(SELECT VALUE id FROM crm_form:form) = 0 {
                 CREATE crm_form:form SET company_ref = type::record('company', $company);
             };",
        )
        .bind("company", company)
        .bind("sales", SALES)
        .bind("stages", stages)
        .bind("reasons", SOWN_REASONS.to_vec())
        .run()
        .await?;
    Ok(SOWN_STAGES.len() + SOWN_REASONS.len())
}

#[cfg(test)]
mod score_tests;
