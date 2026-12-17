//! A list's saved filter (spec 178): one person's own, or one a manager has
//! shared with the workspace. The spec is the search, the equals and the
//! grouping. It is not a query.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;
use crate::registry::{ActionDef, ActionKind};

const FIELDS: &str = "record::id(id) AS id, user, surface, name, shared, spec, version";

/// What is kept: the words in the box, up to eight equals, and the fields a
/// grouping uses. `pivot` is kept for the pivot view and is not a query.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue, Default)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub equals: Vec<Equal>,
    #[serde(default)]
    pub by: Vec<String>,
    #[serde(default)]
    pub pivot: Option<Pivot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Equal {
    pub field: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Pivot {
    pub row: String,
    pub column: String,
    /// `count`, or `sum:` and a field.
    pub measure: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub user: String,
    pub surface: String,
    pub name: String,
    pub shared: bool,
    pub spec: Spec,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OnSurface {
    pub surface: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Saving {
    pub surface: String,
    pub name: String,
    pub spec: Spec,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "filters.read",
            permission: "filters.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "This person's saved filters for one screen, and the shared ones",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OnSurface = crate::wire::read(input)?;
                    out(&list(&ctx, &asked.surface).await?)
                })
            },
        },
        ActionDef {
            name: "filters.save",
            permission: "filters.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a filter for this person on one screen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Saving = crate::wire::read(input)?;
                    out(&save(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "filters.drop",
            permission: "filters.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Remove a filter this person saved",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: At = crate::wire::read(input)?;
                    out(&remove(&ctx, &asked).await?)
                })
            },
        },
        ActionDef {
            name: "filters.publish",
            permission: "filters.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A manager shares one of their filters with the workspace",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: At = crate::wire::read(input)?;
                    out(&publish(&ctx, &asked).await?)
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// Own filters for this screen, and every shared one. A shared filter this
/// person wrote is listed once.
pub async fn list(ctx: &Ctx, surface: &str) -> Result<serde_json::Value> {
    let surface = surface_ok(surface)?;
    let rows: Vec<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM saved_filter
             WHERE surface = $surface AND (user = $user OR shared = true)
             ORDER BY name"
        ))
        .bind(("surface", surface))
        .bind(("user", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let me = ctx.principal().user.as_str();
    let filters: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|row| {
            let mine = row.user == me;
            let mut value =
                serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))?;
            if let Some(object) = value.as_object_mut() {
                object.insert("mine".into(), serde_json::Value::Bool(mine));
            }
            Ok(value)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({ "filters": filters }))
}

pub async fn save(ctx: &Ctx, asked: Saving) -> Result<Saved> {
    let surface = surface_ok(&asked.surface)?;
    let name = name_ok(&asked.name)?;
    spec_ok(&asked.spec)?;
    let id = crate::ids::new_id();
    let saved: Option<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('saved_filter', $id) SET
                 user = $user, surface = $surface, name = $name,
                 shared = false, spec = $spec, version = 1
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("user", ctx.principal().user.clone()))
        .bind(("surface", surface))
        .bind(("name", name))
        .bind(("spec", asked.spec))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    saved.ok_or_else(|| AppError::internal("filters.not_made"))
}

pub async fn remove(ctx: &Ctx, at: &At) -> Result<Saved> {
    let found = one(ctx.handle(), &at.id).await?;
    if found.user != ctx.principal().user {
        return Err(AppError::forbidden("filters.not_yours"));
    }
    if found.version != at.version {
        return Err(AppError::conflict("db.conflict"));
    }
    ctx.handle()
        .conn()
        .query(
            "LET $gone = (DELETE type::record('saved_filter', $id)
                 WHERE user = $user AND version = $version RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"filters.no_such\"}' };",
        )
        .bind(("id", at.id.clone()))
        .bind(("user", ctx.principal().user.clone()))
        .bind(("version", at.version))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(found)
}

/// A manager shares a filter they saved. An added permission is not enough:
/// the role itself has to be a manager's or the owner's.
pub async fn publish(ctx: &Ctx, at: &At) -> Result<Saved> {
    if ctx.principal().role.rank() < Role::Manager.rank() {
        return Err(AppError::forbidden("filters.not_a_manager"));
    }
    let found = one(ctx.handle(), &at.id).await?;
    if found.user != ctx.principal().user {
        return Err(AppError::forbidden("filters.not_yours"));
    }
    if found.version != at.version {
        return Err(AppError::conflict("db.conflict"));
    }
    let saved: Option<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('saved_filter', $id) SET shared = true, version += 1
             WHERE user = $user AND version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", at.id.clone()))
        .bind(("user", ctx.principal().user.clone()))
        .bind(("version", at.version))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    saved.ok_or_else(|| AppError::not_found("filters.no_such"))
}

async fn one(handle: &Handle, id: &str) -> Result<Saved> {
    let saved: Option<Saved> = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('saved_filter', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    saved.ok_or_else(|| AppError::not_found("filters.no_such"))
}

fn surface_ok(surface: &str) -> Result<String> {
    let ok = surface.contains('.') && surface.split('.').all(crate::arrange::field_name);
    if ok {
        Ok(surface.to_string())
    } else {
        Err(AppError::new("filters.bad_name").on_field("surface"))
    }
}

fn name_ok(name: &str) -> Result<String> {
    let name = name.trim();
    let length = name.chars().count();
    if (1..=80).contains(&length) {
        Ok(name.to_string())
    } else {
        Err(AppError::new("filters.bad_name").on_field("name"))
    }
}

fn spec_ok(spec: &Spec) -> Result<()> {
    if spec
        .query
        .as_ref()
        .is_some_and(|query| query.chars().count() > 200)
    {
        return Err(AppError::new("filters.bad_name").on_field("query"));
    }
    if spec.equals.len() > 8 {
        return Err(AppError::new("views.too_many").on_field("equals"));
    }
    for equal in &spec.equals {
        if !crate::arrange::field_name(&equal.field) || equal.value.chars().count() > 200 {
            return Err(AppError::new("views.bad_field").on_field("equals"));
        }
    }
    crate::arrange::fields_ok(&spec.by, 0, 2)?;
    if let Some(pivot) = &spec.pivot
        && (!crate::arrange::field_name(&pivot.row)
            || !crate::arrange::field_name(&pivot.column)
            || !measure_ok(&pivot.measure))
    {
        return Err(AppError::new("views.bad_field").on_field("pivot"));
    }
    Ok(())
}

fn measure_ok(measure: &str) -> bool {
    measure == "count"
        || measure
            .strip_prefix("sum:")
            .is_some_and(crate::arrange::field_name)
}
