use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::{REFUSED, Run};
use crate::db::Handle;
use crate::error::{AppError, Result};

/// One refused call's shape, counted by day for the company console.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Incidents {
    pub day: String,
    pub total: i64,
    /// By `tool_value`, `name` and `pattern:<kind>`.
    pub by_kind: BTreeMap<String, i64>,
    /// By the tool a value came from, for the tool-value hits.
    pub by_tool: BTreeMap<String, i64>,
}

#[derive(Debug, SurrealValue)]
struct Counted {
    kind: String,
    tool: Option<String>,
    n: i64,
}

/// How many calls the guard refused in a workspace on one day, and of what
/// shape. Read from the workspace's own database.
pub async fn incidents(handle: &Handle, day: &str) -> Result<Incidents> {
    let mut found = handle
        .conn()
        .query(
            "SELECT kind, tool, count() AS n FROM agent_incident
                 WHERE day = $day GROUP BY kind, tool;",
        )
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Counted> = found.take(0).map_err(AppError::from)?;
    let mut counted = Incidents {
        day: day.to_string(),
        ..Incidents::default()
    };
    for row in rows {
        counted.total += row.n;
        *counted.by_kind.entry(row.kind).or_default() += row.n;
        if let Some(tool) = row.tool {
            *counted.by_tool.entry(tool).or_default() += row.n;
        }
    }
    Ok(counted)
}

/// The one function every provider call goes through: ask the run about the
/// body and the headers, and refuse before anything is sent.
///
/// The `Authorization` (or provider key) header is not scanned: it is the
/// provider's key, not a workspace value, and no person's data is ever put
/// there. The two headers this product generates itself — a byte count and a
/// session digest — are asked only for values and names, never for patterns.
/// Every other header is asked for every pattern: a value or a name is looked
/// for in all of them.
pub async fn inspect(
    run: &Run,
    _url: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<()> {
    let body = String::from_utf8_lossy(body);
    let hit = run.hit(&body).or_else(|| {
        headers.iter().find_map(|(name, value)| {
            if auth_header(name) {
                return None;
            }
            if generated_header(name) {
                // The name is our own word (`x-opencode-session` holds a
                // product named `Pen` if it is scanned); only the value is
                // asked, and only for values and names.
                run.hit_plain(value)
            } else {
                run.hit_without_numbers(&format!("{name}: {value}"))
            }
        })
    });
    if let Some(hit) = hit {
        run.refused.store(true, Ordering::SeqCst);
        if let Ok(mut last) = run.last_hit.lock() {
            *last = Some(hit.clone());
        }
        run.refuse(&hit).await;
        let mut refused = AppError::new(REFUSED)
            .with("incident", hit.kind())
            .with("class", hit.class());
        if let Some(tool) = hit.tool() {
            refused = refused.with("tool", tool);
        }
        if let Some(source) = hit.source() {
            refused = refused.with("source", source);
        }
        return Err(refused);
    }
    Ok(())
}

/// A header that carries a provider's key, and nothing of the workspace.
fn auth_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "x-api-key" | "api-key"
    )
}

/// A header this product generates itself: a body's byte count, and the
/// workspace's stable session (a digest). Neither can carry a record's value,
/// and a pattern found in either is a coincidence of digits, not a leak.
fn generated_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "content-length" | "x-opencode-session"
    )
}
