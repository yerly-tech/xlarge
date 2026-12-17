//! Dependencies, milestones, recurring tasks and templates (spec 183, the
//! second slice). A milestone carries a day and nothing else: billing by
//! milestone is out. No figure here is money.

mod definitions;
mod dependencies;
mod milestones;
mod recurrences;
mod templates;

use chrono::{Months, NaiveDate};
use serde::{Deserialize, Serialize};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

pub use definitions::definitions;
pub use dependencies::{
    Dependency, NewDependency, add_dependency, dependencies, ensure_unblocked, remove_dependency,
};
pub use milestones::{
    Milestone, NewMilestone, PlaceMilestone, ReachMilestone, add_milestone, milestones,
    place_milestone, reach_milestone,
};
pub use recurrences::{Recurrence, SetRecurrence, clear_recurrence, set_recurrence, spawn_next};
pub use templates::{
    Applied, ApplyTemplate, NewTemplate, NewTemplateLine, OfTemplate, Template, TemplateLine,
    add_template, add_template_line, apply_template, template_lines, templates,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfTask {
    pub task: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleared {
    pub id: String,
    pub removed: bool,
}

fn taken(err: AppError, code: &str, field: &str) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new(code).on_field(field)
    } else {
        err
    }
}

fn short_name(text: String, empty: &str, field: &str) -> Result<String> {
    let name = tidy(Some(text)).ok_or_else(|| AppError::new(empty).on_field(field))?;
    if name.chars().count() > 60 {
        return Err(AppError::new("project.name_too_long").on_field(field));
    }
    Ok(name)
}

fn line_name(text: String) -> Result<String> {
    let name =
        tidy(Some(text)).ok_or_else(|| AppError::new("project.line_needed").on_field("name"))?;
    if name.chars().count() > 200 {
        return Err(AppError::new("project.name_too_long").on_field("name"));
    }
    Ok(name)
}

fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(day) => NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|date| Some(date.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("project.bad_day").on_field(field)),
    }
}

fn shift(day: &str, every: &str, step: i64) -> Result<String> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| AppError::new("project.bad_day").on_field("deadline"))?;
    let next = match every {
        "day" => date.checked_add_signed(chrono::Duration::days(step)),
        "week" => date.checked_add_signed(chrono::Duration::days(step.saturating_mul(7))),
        "month" => {
            let months = u32::try_from(step).unwrap_or(0);
            date.checked_add_months(Months::new(months))
        }
        _ => return Err(AppError::new("project.bad_every").on_field("every")),
    };
    let next = next.ok_or_else(|| AppError::new("project.bad_day").on_field("deadline"))?;
    Ok(next.format("%Y-%m-%d").to_string())
}
