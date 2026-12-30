//! The org chart and four eyes before somebody leaves (spec 118).
//!
//! The chart is read from the manager links, never kept: a line that loops
//! cannot be written (the schema's reporting-line event refuses one), so the
//! walk from everybody with no manager reaches every card once.
//!
//! Four eyes is a workspace setting, off unless the owner turns it on: then
//! recording that somebody has left is a request a second person decides,
//! the asker never (the platform's approvals, spec 037).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Leaving;

/// The subject a leaving is approved under, and the one effect it runs.
pub const LEAVING: &str = "employees.leaving";

const STALE: &str = "{\"code\":\"employees.stale\",\"field\":\"version\"}";

/// One card on the chart, in the order the tree is read: each person after
/// their manager, those at the same level by name.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartRow {
    pub id: String,
    pub name: String,
    /// The name set in by its depth, for a list that is the tree.
    pub label: String,
    pub depth: usize,
    pub position: Option<String>,
    pub department: Option<String>,
    pub reports: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Chart {
    pub any: bool,
    /// Not `rows`: an answer with rows is read as a list.
    pub items: Vec<ChartRow>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Card {
    id: String,
    name: String,
    position: Option<String>,
    department: Option<String>,
    manager: Option<String>,
}

/// Everybody still here, as a tree from those with no manager here.
pub async fn org_chart(handle: &Handle) -> Result<Chart> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, position.name AS position,
                    department.name AS department,
                    IF manager = NONE OR manager.archived = true THEN NONE
                        ELSE record::id(manager) END AS manager
                 FROM employees WHERE archived = false ORDER BY name",
        )
        .await
        .map_err(AppError::from)?;
    let cards: Vec<Card> = found.take(0).map_err(AppError::from)?;
    let here: BTreeSet<String> = cards.iter().map(|card| card.id.clone()).collect();
    let mut under: BTreeMap<Option<String>, Vec<&Card>> = BTreeMap::new();
    for card in &cards {
        let manager = card
            .manager
            .clone()
            .filter(|manager| here.contains(manager));
        under.entry(manager).or_default().push(card);
    }
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    // Depth first, iteratively: a deep line must not be a deep stack.
    let mut todo: Vec<(&Card, usize)> = under
        .get(&None)
        .map(|roots| roots.iter().rev().map(|card| (*card, 0)).collect())
        .unwrap_or_default();
    while let Some((card, depth)) = todo.pop() {
        if !seen.insert(card.id.clone()) {
            continue;
        }
        let reports = under.get(&Some(card.id.clone())).map_or(0, Vec::len);
        items.push(ChartRow {
            id: card.id.clone(),
            name: card.name.clone(),
            label: format!("{}{}", "· ".repeat(depth), card.name),
            depth,
            position: card.position.clone(),
            department: card.department.clone(),
            reports,
        });
        if let Some(children) = under.get(&Some(card.id.clone())) {
            todo.extend(children.iter().rev().map(|child| (*child, depth + 1)));
        }
    }
    Ok(Chart {
        any: !items.is_empty(),
        items,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub leaving_needs_two: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    /// What a card corrected in place sends beside the value; the settings
    /// are one row, so nothing is read from it.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: i64,
    pub leaving_needs_two: bool,
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let mut found = handle
        .conn()
        .query("SELECT leaving_needs_two, version FROM type::record('employees_settings', 'the')")
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Settings {
        leaving_needs_two: false,
        version: 0,
    }))
}

/// Four eyes before leaving turned on or off, by the owner alone: a gate
/// that keeps managers to a second yes is not one they may lift.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("employees.owner_sets_this"));
    }
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('employees_settings', 'the')) {{ THROW '{STALE}' }};
             CREATE type::record('employees_settings', 'the') SET leaving_needs_two = $two;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('employees_settings', 'the')
                 SET leaving_needs_two = $two, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("two", change.leaving_needs_two)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

/// Somebody leaving, asked for rather than written where the workspace wants
/// four eyes: the day checked now, the card written by the effect in
/// `approvals.rs` when another person says yes. Answers the request.
pub async fn ask_to_leave(ctx: &Ctx, leaving: &Leaving, left_at: String) -> Result<String> {
    let card = crate::actions::get(ctx.handle(), &leaving.id).await?;
    if card.archived {
        return Err(AppError::new("employees.already_left")
            .with("id", &leaving.id)
            .on_field("leftAt"));
    }
    approval::ask(
        ctx,
        Asking {
            subject: "employees.leaving",
            transition: None,
            about: Some(&leaving.id),
            amount: None,
            action: "employees.leave",
            input: serde_json::json!({
                "id": leaving.id,
                "left_at": left_at,
                "reason": leaving.leaving_reason,
            }),
        },
    )
    .await
}
