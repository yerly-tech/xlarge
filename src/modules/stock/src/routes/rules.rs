//! The rules as they are stored: the row, its words, and reading a route back.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::{Action, Procure, Rule};
use crate::warehouses;

/// A rule as it is stored, with the route's code.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StoredRule {
    pub id: String,
    pub route: String,
    pub sequence: i64,
    pub action: String,
    pub procure: String,
    pub operation: String,
    pub source: String,
    pub destination: String,
}

const RULE_FIELDS: &str = "record::id(id) AS id, route.code AS route, sequence, action, procure, \
     operation, source, destination";

/// The rules of one warehouse, delivery first, then each route in order. A
/// warehouse of a company this request is not in has none, as one that is not
/// there has.
pub async fn rules_of(handle: &Handle, warehouse: &str) -> Result<Vec<StoredRule>> {
    if warehouses::by_code(handle, warehouse.trim())
        .await?
        .is_none()
    {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RULE_FIELDS} FROM stock_rule
             WHERE route.warehouse.code = $code
             ORDER BY route.sequence, sequence"
        ))
        .bind(("code", warehouse.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub(super) fn rule_rows(rules: &[Rule]) -> Vec<serde_json::Value> {
    rules
        .iter()
        .map(|rule| {
            serde_json::json!({
                "sequence": rule.sequence,
                "action": action_word(rule.action),
                "procure": procure_word(rule.procure),
                "operation": rule.operation,
                "source": rule.source,
                "destination": rule.destination,
            })
        })
        .collect()
}

fn action_word(action: Action) -> &'static str {
    match action {
        Action::Pull => "pull",
        Action::Push => "push",
        Action::PullThenPush => "pull_push",
    }
}

fn procure_word(procure: Procure) -> &'static str {
    match procure {
        Procure::Stock => "stock",
        Procure::Mto => "mto",
        Procure::Mixed => "mixed",
    }
}

pub(super) fn to_rules(stored: &[StoredRule]) -> Vec<Rule> {
    stored
        .iter()
        .filter_map(|rule| {
            Some(Rule {
                sequence: rule.sequence,
                action: action_of(&rule.action)?,
                procure: procure_of(&rule.procure)?,
                operation: rule.operation.clone(),
                source: rule.source.clone(),
                destination: rule.destination.clone(),
            })
        })
        .collect()
}

fn action_of(word: &str) -> Option<Action> {
    match word {
        "pull" => Some(Action::Pull),
        "push" => Some(Action::Push),
        "pull_push" => Some(Action::PullThenPush),
        _ => None,
    }
}

fn procure_of(word: &str) -> Option<Procure> {
    match word {
        "stock" => Some(Procure::Stock),
        "mto" => Some(Procure::Mto),
        "mixed" => Some(Procure::Mixed),
        _ => None,
    }
}

pub(super) async fn route_rules(
    handle: &Handle,
    warehouse: &str,
    route: &str,
) -> Result<Vec<StoredRule>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RULE_FIELDS} FROM stock_rule
             WHERE route.warehouse = type::record('stock_warehouse', $wh) AND route.code = $route
             ORDER BY sequence"
        ))
        .bind(("wh", warehouse.to_string()))
        .bind(("route", route.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
