use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::registry::Registry;
use xlarge_platform::wire::tidy;

use crate::engine::version_digest;

use super::{here, owner, registry};

const FIELDS: &str = "record::id(id) AS id, name, created_by, version";
const VERSION_FIELDS: &str = "record::id(id) AS id, script, n, text, digest, grants, status, \
     operations, wall_ms, calls, approved_by, authors";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub(super) struct Script {
    pub id: String,
    pub name: String,
    pub created_by: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub(super) struct Version {
    pub id: String,
    pub script: String,
    pub n: i64,
    pub text: String,
    pub digest: String,
    pub grants: Vec<String>,
    pub status: String,
    pub operations: i64,
    pub wall_ms: i64,
    pub calls: i64,
    pub approved_by: Option<String>,
    #[serde(skip)]
    pub authors: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NewScript {
    name: String,
    text: String,
    #[serde(default)]
    grants: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Edit {
    pub(super) id: String,
    text: String,
    #[serde(default)]
    grants: Option<String>,
    #[serde(default)]
    version: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ById {
    pub(super) id: String,
}

/// What the owner approves: the draft, and the digest the screen showed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Approving {
    id: String,
    digest: String,
}

/// A script may be granted only an action this build marks `script_safe`.
/// A name this build does not have is not safe. The call refuses a stored
/// grant of anything else the same way, apart from a confirm, which is
/// answered `scripts.needs_the_person`.
pub(super) fn grants_of(registry: &Registry, raw: &str) -> Result<Vec<String>> {
    let mut grants = Vec::new();
    for part in raw.split([',', ' ', '\n']) {
        let name = part.trim();
        if name.is_empty() {
            continue;
        }
        if !name.contains('.')
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_')
        {
            return Err(AppError::new("scripts.grant_not_an_action")
                .with("action", name)
                .on_field("grants"));
        }
        let safe = registry.get(name).is_ok_and(|def| def.script_safe);
        if !safe {
            return Err(AppError::new("scripts.not_for_a_script")
                .with("action", name)
                .on_field("grants"));
        }
        grants.push(name.to_string());
    }
    Ok(grants)
}

pub(super) async fn get(handle: &Handle, id: &str) -> Result<Script> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('script', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Script> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("scripts.no_such_script").on_field("id"))
}

async fn versions(handle: &Handle, script: &str) -> Result<Vec<Version>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {VERSION_FIELDS} FROM script_version WHERE script = $script ORDER BY n DESC"
        ))
        .bind(("script", script.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub(super) async fn approved(handle: &Handle, script: &str) -> Result<Version> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {VERSION_FIELDS} FROM script_version
             WHERE script = $script AND status = 'approved' ORDER BY n DESC LIMIT 1"
        ))
        .bind(("script", script.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Version> = found.take(0).map_err(AppError::from)?;
    let mut version = row.ok_or_else(|| AppError::new("scripts.not_approved").on_field("id"))?;
    if version.authors.is_none() {
        // A version saved before setup was recorded still has these links.
        let mut authors = vec![get(handle, script).await?.created_by];
        authors.extend(version.approved_by.clone());
        version.authors = Some(authors);
    }
    Ok(version)
}

async fn latest_draft(handle: &Handle, script: &str) -> Result<Option<Version>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {VERSION_FIELDS} FROM script_version
             WHERE script = $script AND status = 'draft' ORDER BY n DESC LIMIT 1"
        ))
        .bind(("script", script.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub(super) async fn create(ctx: &Ctx, new: NewScript) -> Result<serde_json::Value> {
    here()?;
    let name = tidy(Some(new.name))
        .ok_or_else(|| AppError::new("scripts.name_required").on_field("name"))?;
    let text = new.text.trim();
    if text.is_empty() {
        return Err(AppError::new("scripts.text_required").on_field("text"));
    }
    let grants = grants_of(&registry()?, &new.grants)?;
    let id = xlarge_platform::ids::new_id();
    let digest = version_digest(text, &grants);
    ctx.handle()
        .guarded(
            "CREATE type::record('script', $id) SET
                 name = $name, created_by = $who, version = 1;
             CREATE type::record('script_version', $vid) SET
                 script = $id, n = 1, text = $text, digest = $digest,
                 grants = $grants, authors = $authors, status = 'draft',
                 operations = 100000, wall_ms = 2000, calls = 50;",
        )
        .bind("id", &id)
        .bind("vid", xlarge_platform::ids::new_id())
        .bind("name", &name)
        .bind("who", ctx.actor())
        .bind("text", text)
        .bind("digest", &digest)
        .bind("grants", &grants)
        .bind("authors", ctx.set_going_by())
        .run()
        .await?;
    shown(ctx.handle(), &id).await
}

pub(super) async fn edit(ctx: &Ctx, change: Edit) -> Result<serde_json::Value> {
    here()?;
    let script = get(ctx.handle(), &change.id).await?;
    let version = if change.version == 0 {
        script.version
    } else {
        change.version
    };
    let text = change.text.trim();
    if text.is_empty() {
        return Err(AppError::new("scripts.text_required").on_field("text"));
    }
    let base = match latest_draft(ctx.handle(), &script.id).await? {
        Some(draft) => draft,
        None => approved(ctx.handle(), &script.id).await?,
    };
    let grants = match change.grants {
        Some(raw) => grants_of(&registry()?, &raw)?,
        None => base.grants,
    };
    // Older drafts only recorded the creator. An approved base already
    // includes its approver, even when recovered from the legacy fields.
    let earlier = base.authors.unwrap_or_else(|| vec![script.created_by]);
    let authors = Ctx::asking_accounts(earlier.into_iter().chain(ctx.set_going_by()));
    if base.status == "draft" {
        ctx.handle()
            .guarded(
                "UPDATE type::record('script_version', $id) SET
                     text = $text, digest = $digest, grants = $grants, authors = $authors
                 WHERE status = 'draft';
                 LET $x = (UPDATE type::record('script', $script) SET version = version + 1
                     WHERE version = $version RETURN VALUE id);
                 IF array::len($x) = 0 { THROW '{\"code\":\"scripts.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &base.id)
            .bind("script", &script.id)
            .bind("version", version)
            .bind("text", text)
            .bind("digest", version_digest(text, &grants))
            .bind("grants", &grants)
            .bind("authors", authors)
            .run()
            .await?;
    } else {
        ctx.handle()
            .guarded(
                "LET $n = (SELECT VALUE n FROM script_version WHERE script = $script
                     ORDER BY n DESC LIMIT 1)[0] ?? 0;
                 CREATE type::record('script_version', $vid) SET
                     script = $script, n = $n + 1, text = $text, digest = $digest,
                     grants = $grants, authors = $authors, status = 'draft',
                     operations = 100000, wall_ms = 2000, calls = 50;
                 LET $x = (UPDATE type::record('script', $script) SET version = version + 1
                     WHERE version = $version RETURN VALUE id);
                 IF array::len($x) = 0 { THROW '{\"code\":\"scripts.stale\",\"field\":\"version\"}' };",
            )
            .bind("script", &script.id)
            .bind("vid", xlarge_platform::ids::new_id())
            .bind("version", version)
            .bind("text", text)
            .bind("digest", version_digest(text, &grants))
            .bind("grants", &grants)
            .bind("authors", authors)
            .run()
            .await?;
    }
    shown(ctx.handle(), &script.id).await
}

pub(super) async fn approve(ctx: &Ctx, asked: Approving) -> Result<serde_json::Value> {
    here()?;
    owner(ctx)?;
    let draft = latest_draft(ctx.handle(), &asked.id)
        .await?
        .ok_or_else(|| AppError::new("scripts.no_draft").on_field("id"))?;
    if version_digest(&draft.text, &draft.grants) != draft.digest {
        return Err(AppError::new("scripts.digest_mismatch"));
    }
    // The screen sends the digest it showed. A draft edited after that is a
    // different version, and the update repeats the check so the two cannot
    // pass each other.
    if asked.digest != draft.digest {
        return Err(AppError::new("scripts.stale").on_field("digest"));
    }
    ctx.handle()
        .guarded(
            "LET $x = (UPDATE type::record('script_version', $id) SET
                 status = 'approved', approved_by = $who, approved_at = time::now(),
                 authors = array::distinct(array::concat(authors ?? [$creator], $approvers))
             WHERE status = 'draft' AND digest = $digest RETURN VALUE id);
             IF array::len($x) = 0 { THROW '{\"code\":\"scripts.stale\",\"field\":\"digest\"}' };
             UPDATE script_version SET status = 'retired'
             WHERE script = $script AND status = 'approved'
                 AND id != type::record('script_version', $id);",
        )
        .bind("script", &asked.id)
        .bind("id", &draft.id)
        .bind("creator", get(ctx.handle(), &asked.id).await?.created_by)
        .bind("approvers", ctx.set_going_by())
        .bind("digest", &asked.digest)
        .bind("who", ctx.actor())
        .run()
        .await?;
    shown(ctx.handle(), &asked.id).await
}

pub(super) async fn list(handle: &Handle, page: &Page) -> Result<Listing<Script>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM script ORDER BY name LIMIT 500"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Script> = found.take(0).map_err(AppError::from)?;
    Ok(Listing::of_all(rows, page))
}

pub(super) async fn shown(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let script = get(handle, id).await?;
    let versions = versions(handle, id).await?;
    let approved = versions.iter().find(|v| v.status == "approved");
    let draft = versions.iter().find(|v| v.status == "draft");
    let mut runs = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, n, who, at, ended, elapsed_ms FROM script_run
             WHERE script = $script ORDER BY at DESC LIMIT 50",
        )
        .bind(("script", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut runs: Vec<serde_json::Value> = runs.take(0).map_err(AppError::from)?;
    // A claim that never grew a run is a crash, or a run that stopped before
    // the row was written. Ten minutes is long enough that a live run, whose
    // wall is two seconds, is not listed while it is still going.
    let mut lost = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, at FROM script_claim
             WHERE script = $script AND run = NONE AND at < time::now() - 10m
             ORDER BY at DESC LIMIT 50",
        )
        .bind(("script", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let lost: Vec<serde_json::Value> = lost.take(0).map_err(AppError::from)?;
    for claim in lost {
        runs.push(serde_json::json!({
            "id": claim["id"],
            "at": claim["at"],
            "ended": "unfinished",
            "who": "",
            "elapsed_ms": 0,
        }));
    }
    let mut subs = handle
        .conn()
        .query("SELECT record::id(id) AS id, event FROM script_subscription WHERE script = $script")
        .bind(("script", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let subscriptions: Vec<serde_json::Value> = subs.take(0).map_err(AppError::from)?;
    let diff = match (approved, draft) {
        (Some(a), Some(d)) if a.text != d.text => Some(serde_json::json!({
            "approved": a.text,
            "draft": d.text,
        })),
        _ => None,
    };
    let current = draft.or(approved);
    let text = current.map(|v| v.text.clone()).unwrap_or_default();
    let grants = current.map(|v| v.grants.join(", ")).unwrap_or_default();
    Ok(serde_json::json!({
        "id": script.id,
        "name": script.name,
        "text": text,
        "grants": grants,
        "version": script.version,
        "digest": current.map(|v| v.digest.clone()).unwrap_or_default(),
        "script": script,
        "versions": versions,
        "runs": runs,
        "subscriptions": subscriptions,
        "diff": diff,
    }))
}
