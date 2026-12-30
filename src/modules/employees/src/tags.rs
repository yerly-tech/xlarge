//! A catalogue of tags, and the many one employee's card carries (spec 178).
//!
//! The names live on their own table. A card keeps only the links, and the
//! employee list narrows to the people who carry one tag.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::actions::{self, PERSONAL};
use crate::model::{Employee, EmployeeTag, NewEmployeeTag, SetTags};

const TAGS: &str = "record::id(id) AS id, name, archived, version";

fn tag_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        Err(AppError::new("employees.tag_name").on_field("name"))
    } else {
        Ok(name.to_string())
    }
}

fn tag_error(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate"
        && mapped.params.get("index").map(String::as_str) == Some("employee_tag_name")
    {
        return AppError::conflict("employees.tag_taken").on_field("name");
    }
    mapped
}

/// The catalogue, the names still in use, by name.
pub async fn tags(handle: &Handle) -> Result<Vec<EmployeeTag>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TAGS} FROM employee_tag WHERE archived = false ORDER BY name"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_tag(handle: &Handle, input: NewEmployeeTag) -> Result<EmployeeTag> {
    let name = tag_name(&input.name)?;
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('employee_tag', $id) SET name = $name RETURN {TAGS}"
        ))
        .bind(("id", id))
        .bind(("name", name))
        .await
        .map_err(tag_error)?;
    let row: Option<EmployeeTag> = response.take(0).map_err(tag_error)?;
    row.ok_or_else(|| AppError::internal("employees.not_created"))
}

pub async fn tag(handle: &Handle, id: &str) -> Result<EmployeeTag> {
    let id = id.trim().trim_start_matches("employee_tag:");
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TAGS} FROM type::record('employee_tag', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<EmployeeTag> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("employees.no_such_tag").on_field("id"))
}

async fn live_tags(handle: &Handle, ids: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim().trim_start_matches("employee_tag:");
        if id.is_empty() || out.iter().any(|kept: &String| kept == id) {
            continue;
        }
        let found = tag(handle, id).await.map_err(|_| {
            AppError::not_found("employees.no_such_tag")
                .with("id", id)
                .on_field("tags")
        })?;
        if found.archived {
            return Err(AppError::new("employees.tag_archived")
                .with("id", found.id)
                .on_field("tags"));
        }
        out.push(found.id);
    }
    Ok(out)
}

/// Replace the tags on a card. The version is the one the caller read, and
/// the same tag is kept once.
pub async fn set_tags(handle: &Handle, input: SetTags) -> Result<Employee> {
    let id = input.id.trim().trim_start_matches("employees:").to_string();
    let _card = actions::get(handle, &id).await?;
    let unique = live_tags(handle, &input.tags).await?;
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('employees', $id) SET version = version + 1
                 WHERE version = $version RETURN AFTER);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"employees.stale\",\"field\":\"version\"}'
             };
             DELETE employee_tag_link WHERE employee = type::record('employees', $id);
             FOR $tag IN $tags {
                 CREATE employee_tag_link SET
                     employee = type::record('employees', $id),
                     tag = type::record('employee_tag', $tag);
             };",
        )
        .bind("id", id.clone())
        .bind("version", input.version)
        .bind("tags", unique)
        .run()
        .await?;
    actions::get(handle, &id).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "employees.tags",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tags an employee's card can carry",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = xlarge_platform::wire::read(input)?;
                    let mut rows = tags(ctx.handle()).await?;
                    if let Some(query) = page.searched() {
                        let needle = xlarge_platform::i18n::fold_key(query);
                        rows.retain(|tag| {
                            xlarge_platform::i18n::fold_key(&tag.name).contains(&needle)
                        });
                    }
                    actions::answer(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "employees.add_tag",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a tag to the catalogue",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEmployeeTag = xlarge_platform::wire::read(input)?;
                    actions::answer(add_tag(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "employees.set_tags",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the tags one employee's card carries, replacing the ones it had",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetTags = xlarge_platform::wire::read(input)?;
                    let id = input.id.trim().trim_start_matches("employees:").to_string();
                    ctx.remember(&actions::get(ctx.handle(), &id).await?);
                    actions::answer(set_tags(ctx.handle(), input).await?)
                })
            },
        },
    ]
}
