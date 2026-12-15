//! Recruitment (spec 119): job openings numbered ILN-2026-0001; applicants
//! for them moved through the company's stages one at a time, rejected with
//! a reason or hired once into a staff card; and an applicant kept 30 days at
//! most once rejected or once their opening closed, then erased by the
//! nightly sweep, longer only by their own consent to the pool.

use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    ApplicantRow, ApplicantShown, At, Move, NewApplicant, NewOpening, NewStage, Opening,
    OpeningFilter, OpeningShown, Pooling, Rejecting, Settings, SettingsChange, Stage, StageChange,
};

/// The series an opening is numbered from: ILN-2026-0001.
pub const SERIES: &str = "recruitment.opening";

/// How many applicants one opening screen shows. The platform page stops at
/// 200. This screen already shows 500, and a smaller page would hide people
/// it shows today. The next page is the same size, asked with the cursor.
const APPLICANT_PAGE: usize = 500;

const OPENING_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, code, title, department, position, \
     sought, hired, description, alias, state, closed_on, created_at, version";

const STAGE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, kind, name, '' AS label, position, archived, version";

pub(crate) const APPLICANT_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, record::id(opening) AS opening, \
     opening.code AS opening_code, opening.title AS opening_title, name, email, phone, notes, \
     cv, record::id(stage) AS stage, stage.kind AS stage_kind, stage.name AS stage_name, \
     '' AS stage_label, reason, card, erased, rejected_on, pool_consent_on, pool_consent_how, \
     pool_withdrawn_on, created_at, version, \
     IF source = NONE THEN NONE ELSE record::id(source) END AS source, \
     IF degree = NONE THEN NONE ELSE record::id(degree) END AS degree, \
     expected_kurus, offered_kurus, survey_score, survey_passed, survey_answered_at, \
     { LET $who = id; (SELECT VALUE IF stage = NONE THEN NONE ELSE record::id(stage) END FROM applicant_survey WHERE applicant = $who ORDER BY sent_at DESC LIMIT 1)[0] } AS survey_stage, \
     { LET $who = id; (SELECT VALUE IF stage = NONE THEN NONE ELSE stage.name END FROM applicant_survey WHERE applicant = $who ORDER BY sent_at DESC LIMIT 1)[0] } AS survey_stage_name, \
     '' AS survey_stage_label, \
     { LET $who = id; (SELECT VALUE record::id(tag) FROM applicant_tag_link WHERE applicant = $who) } AS tags";

/// A sown stage is named by the dictionary's word for its key until the owner
/// renames it; a stage of the owner's by the name it was given.
pub fn label(key: &str, name: Option<&str>) -> String {
    let key = key.rsplit(':').next().unwrap_or(key);
    name.map_or_else(|| format!("recruitment.stage.{key}"), str::to_string)
}

pub(crate) fn stage_id(company: &str, key: &str) -> String {
    if company == "the" {
        key.to_string()
    } else {
        format!("{company}:{key}")
    }
}

const STALE: &str = "{\"code\":\"recruitment.stale\",\"field\":\"version\"}";
const FILLED: &str = "{\"code\":\"recruitment.filled\",\"field\":\"sought\"}";

/// The stages a company is given: four open ones in their order, hired and
/// rejected; the owner renames, reorders and adds open ones.
const SOWN: [(&str, &str, i64); 6] = [
    ("applied", "open", 10),
    ("screening", "open", 20),
    ("interview", "open", 30),
    ("offer", "open", 40),
    ("hired", "hired", 900),
    ("rejected", "rejected", 990),
];

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("recruitment.stale")
        .with("id", id)
        .on_field("version")
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "recruitment.admin")
}

mod applicants;
mod keeping;
mod openings;
mod stages;

pub use applicants::{
    add_applicant, advance, applicant, applicant_row, hire, may_read_applicants, reject,
};
pub use keeping::{KEEP_AT_MOST, pool_consent, pool_withdraw, set_settings, settings, sweep};
pub use openings::{close_opening, create_opening, opening, opening_row, openings};
pub(crate) use stages::first_open_stage;
pub use stages::{add_stage, archive_stage, sow, stages, update_stage};
