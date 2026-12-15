use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::work;

use super::{Cleared, taken};

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Dependency {
    pub id: String,
    pub waits_on: String,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewDependency {
    pub task: String,
    pub waits_on: String,
}

async fn edges(handle: &Handle, project: &str) -> Result<Vec<(String, String)>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(task) AS task, record::id(waits_on) AS waits_on
             FROM project_task_dependency
             WHERE task.project = type::record('project', $project) {READ_AND}"
        ))
        .bind(("project", project.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let task = row["task"].as_str()?.to_string();
            let waits = row["waits_on"].as_str()?.to_string();
            Some((task, waits))
        })
        .collect())
}

/// `from` already waits, through any chain, on `target`.
fn reaches(edges: &[(String, String)], from: &str, target: &str) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from.to_string()];
    while let Some(at) = stack.pop() {
        if at == target {
            return true;
        }
        if !seen.insert(at.clone()) {
            continue;
        }
        for (task, waits) in edges {
            if task == &at {
                stack.push(waits.clone());
            }
        }
    }
    false
}

/// A task is not marked done while one it waits on is still open.
pub async fn ensure_unblocked(handle: &Handle, task: &str) -> Result<()> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE id FROM project_task_dependency
             WHERE task = type::record('project_task', $task) AND waits_on.state != 'done' {READ_AND}"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let open: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if open.is_empty() {
        Ok(())
    } else {
        Err(AppError::new("project.blocked").on_field("state"))
    }
}

pub async fn dependencies(handle: &Handle, task: &str) -> Result<Vec<Dependency>> {
    let _ = work::task_row(handle, task).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(waits_on) AS waits_on,
                    waits_on.name AS name, waits_on.state AS state
             FROM project_task_dependency
             WHERE task = type::record('project_task', $task) {READ_AND}
             ORDER BY waits_on.name"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_dependency(handle: &Handle, input: NewDependency) -> Result<Dependency> {
    let task = work::task_row(handle, &input.task).await?;
    let waits = work::task_row(handle, &input.waits_on).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.id == waits.id || task.project != waits.project {
        return Err(AppError::new("project.bad_dependency").on_field("waitsOn"));
    }
    let known = edges(handle, &task.project).await?;
    if reaches(&known, &waits.id, &task.id) {
        return Err(AppError::new("project.dependency_cycle").on_field("waitsOn"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "UPSERT project_dependency_lock:only SET at = time::now();
             CREATE type::record('project_task_dependency', $id) SET
                 company = type::record('company', $company),
                 task = type::record('project_task', $task),
                 waits_on = type::record('project_task', $waits)",
        )
        .bind("id", &id)
        .bind("company", &task.company)
        .bind("task", &task.id)
        .bind("waits", &waits.id)
        .run()
        .await
        .map_err(|err| taken(err, "project.dependency_already", "waitsOn"))?;
    let rows = dependencies(handle, &task.id).await?;
    rows.into_iter()
        .find(|row| row.id == id)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

pub async fn remove_dependency(handle: &Handle, input: NewDependency) -> Result<Cleared> {
    let task = work::task_row(handle, &input.task).await?;
    company::write_company(handle, Some(&task.company))?;
    let waits = work::task_row(handle, &input.waits_on).await?;
    let before = dependencies(handle, &task.id).await?;
    let had = before.iter().any(|row| row.waits_on == waits.id);
    handle
        .guarded(
            "DELETE project_task_dependency
             WHERE task = type::record('project_task', $task)
               AND waits_on = type::record('project_task', $waits)",
        )
        .bind("task", &task.id)
        .bind("waits", &waits.id)
        .run()
        .await?;
    Ok(Cleared {
        id: task.id,
        removed: had,
    })
}
