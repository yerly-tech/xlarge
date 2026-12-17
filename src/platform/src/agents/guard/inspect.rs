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
/// there. Two headers this product generates itself pass unread, and only when
/// each holds exactly what the product generated: `content-length` equal to
/// the body's own byte count, and `x-opencode-session` equal to `session`, the
/// digest this run was given. Any other value under either name is scanned in
/// full like every other header. Every other header is asked without the
/// long-number pattern: a value or a name is looked for in all of them.
pub async fn inspect(
    run: &Run,
    _url: &str,
    headers: &[(String, String)],
    body: &[u8],
    session: Option<&str>,
) -> Result<()> {
    let byte_count = body.len().to_string();
    let body = String::from_utf8_lossy(body);
    let hit = run.hit(&body).or_else(|| {
        headers.iter().find_map(|(name, value)| {
            if auth_header(name) || own_generated_header(name, value, &byte_count, session) {
                return None;
            }
            run.hit_without_numbers(&format!("{name}: {value}"))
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

/// Whether this header is exactly one this product generated itself: a body's
/// byte count, or the session digest this run was given. Only that exact
/// value passes unread; another value under the same name is scanned like any
/// other header, so the name cannot hide anything.
fn own_generated_header(name: &str, value: &str, byte_count: &str, session: Option<&str>) -> bool {
    match name.to_ascii_lowercase().as_str() {
        "content-length" => value == byte_count,
        "x-opencode-session" => session == Some(value),
        _ => false,
    }
}
