//! The owner's note on a module's screens (spec 131): one a module, a
//! reminder rather than a record, shown at the top of every screen of that
//! module to everybody, the managers, or only the owner. The door puts it
//! there (`xlarge_door::http::drawn`); a module writes nothing for it.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;

/// Who a note is shown to.
pub const AUDIENCES: &[&str] = &["everybody", "managers", "owner"];

const STALE: &str = "{\"code\":\"module_notes.stale\",\"field\":\"version\"}";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// The module's key, which is the note's id.
    pub id: String,
    /// The same, as the form names it.
    pub module: String,
    pub text: String,
    pub audience: String,
    pub written_by_email: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Writing {
    /// The module's key; on the note's own screen, its id.
    #[serde(default)]
    pub module: String,
    /// The note's id, which a form on the note's own screen sends beside it:
    /// the same key.
    #[serde(default)]
    pub id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub audience: Option<String>,
    /// 0 for a module with no note yet.
    #[serde(default)]
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Removing {
    pub id: String,
    pub version: i64,
}

const FIELDS: &str = "record::id(id) AS id, record::id(id) AS module, text, audience, \
     fn::named(written_by) AS written_by_email, version";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paging {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub query: Option<String>,
}

pub async fn list(handle: &Handle) -> Result<Vec<Note>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM module_note ORDER BY id LIMIT 500"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The notes a page at a time, by module, searched by module or words.
pub async fn page(handle: &Handle, paging: Paging) -> Result<crate::page::Listing<Note>> {
    let from: usize = paging
        .cursor
        .as_deref()
        .and_then(|cursor| cursor.parse().ok())
        .unwrap_or(0);
    let size = paging
        .limit
        .and_then(|limit| usize::try_from(limit).ok())
        .filter(|limit| (1..=200).contains(limit))
        .unwrap_or(100);
    let typed = crate::wire::tidy(paging.query).map(|query| crate::import::fold(&query));
    let all: Vec<Note> = list(handle)
        .await?
        .into_iter()
        .filter(|note| {
            typed.as_ref().is_none_or(|typed| {
                crate::import::fold(&note.id).contains(typed.as_str())
                    || crate::import::fold(&note.text).contains(typed.as_str())
            })
        })
        .collect();
    let next_cursor = (all.len() > from + size).then(|| (from + size).to_string());
    Ok(crate::page::Listing {
        rows: all.into_iter().skip(from).take(size).collect(),
        next_cursor,
    })
}

pub async fn get(handle: &Handle, module: &str) -> Result<Option<Note>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('module_note', $module)"
        ))
        .bind(("module", module.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Whether this person is in a note's audience.
pub fn reaches(role: Role, audience: &str) -> bool {
    match audience {
        "everybody" => true,
        "managers" => matches!(role, Role::Owner | Role::Manager),
        _ => role == Role::Owner,
    }
}

/// The note this person is shown on a module's screens, if there is one for
/// them: never to a customer following a link, a guest or an agent from
/// outside.
pub async fn shown(ctx: &Ctx, module: &str) -> Result<Option<Note>> {
    let principal = ctx.principal();
    if principal.portal.is_some()
        || principal.guest.is_some()
        || principal.connector.is_some()
        || principal.is_stranger()
    {
        return Ok(None);
    }
    Ok(get(ctx.handle(), module)
        .await?
        .filter(|note| reaches(ctx.role(), &note.audience)))
}

/// A module's note written, or rewritten at the version read: the owner's.
pub async fn write(ctx: &Ctx, writing: Writing) -> Result<Note> {
    if ctx.role() != Role::Owner {
        return Err(AppError::forbidden("module_notes.owner_writes"));
    }
    let module = match writing.module.trim() {
        "" => writing.id.clone().unwrap_or_default().trim().to_string(),
        named => named.to_string(),
    };
    if !ctx.entitled().contains(&module) {
        return Err(AppError::not_found("module_notes.no_such_module").on_field("module"));
    }
    let text = writing.text.trim().to_string();
    if text.is_empty() || text.chars().count() > 2000 {
        return Err(AppError::new("module_notes.say_it").on_field("text"));
    }
    let audience = crate::wire::tidy(writing.audience).unwrap_or_else(|| "everybody".into());
    if !AUDIENCES.contains(&audience.as_str()) {
        return Err(AppError::new("module_notes.no_such_audience").on_field("audience"));
    }
    let guarded = if writing.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('module_note', $module)) {{ THROW '{STALE}' }};
             CREATE type::record('module_note', $module) SET text = $text, audience = $audience,
                 written_by = type::record('app_user', $me);"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('module_note', $module) SET text = $text,
                 audience = $audience, written_by = type::record('app_user', $me),
                 version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("module", &module)
        .bind("text", text)
        .bind("audience", audience)
        .bind("me", ctx.actor())
        .bind("version", writing.version)
        .run()
        .await?;
    get(ctx.handle(), &module)
        .await?
        .ok_or_else(|| AppError::internal("module_notes.not_written"))
}

/// A module's note taken away, at the version read: the owner's.
pub async fn remove(ctx: &Ctx, removing: Removing) -> Result<serde_json::Value> {
    if ctx.role() != Role::Owner {
        return Err(AppError::forbidden("module_notes.owner_writes"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $gone = (DELETE type::record('module_note', $module) WHERE version = $version RETURN BEFORE);
             IF array::len($gone) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("module", removing.id.trim())
        .bind("version", removing.version)
        .run()
        .await?;
    Ok(
        serde_json::json!({ "removed": removing.id, "next": { "screen": "screen:module_notes.list" } }),
    )
}

/// The owner switches to looking without changing, or back, on this very
/// session (spec 131).
pub async fn view_only(ctx: &Ctx, on: bool) -> Result<serde_json::Value> {
    if ctx.role() != Role::Owner {
        return Err(AppError::forbidden("identity.owner_looks"));
    }
    let session = ctx
        .principal()
        .session
        .clone()
        .ok_or_else(|| AppError::forbidden("identity.no_session"))?;
    ctx.handle()
        .guarded("UPDATE type::record('session', $sid) SET view_only = $on;")
        .bind("sid", session)
        .bind("on", on)
        .run()
        .await?;
    Ok(serde_json::json!({ "viewOnly": on }))
}
