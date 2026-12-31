//! Stages, tags, one level of subtask, and several assignees (spec 183).
//!
//! A stage is a name for a state the task already has: to do, doing, or
//! done. The first assignee is also the task's `assignee`, which the screens
//! already read. Nothing here is a cost.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{self, tidy};

use crate::work;

const FOLDS: &[&str] = &["todo", "doing", "done"];

const STAGE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(project) AS project, \
     name, fold, sequence, version";
const TAG_FIELDS: &str =
    "record::id(id) AS id, record::id(company ?? company:the) AS company, name, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    pub id: String,
    pub company: String,
    pub project: String,
    pub name: String,
    pub fold: String,
    pub sequence: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: String,
    pub company: String,
    pub name: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStage {
    pub project: String,
    pub name: String,
    pub fold: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveTask {
    pub id: String,
    pub version: i64,
    pub stage: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTag {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagOnTask {
    pub task: String,
    pub tag: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAssignees {
    pub id: String,
    pub version: i64,
    pub assignees: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageQuery {
    #[serde(flatten)]
    page: Page,
    #[serde(default)]
    project: Option<String>,
}

fn named(text: String, empty: &str, field: &str) -> Result<String> {
    let name = tidy(Some(text)).ok_or_else(|| AppError::new(empty).on_field(field))?;
    if name.chars().count() > 60 {
        return Err(AppError::new("project.name_too_long").on_field(field));
    }
    Ok(name)
}

fn taken(err: AppError, code: &str, field: &str) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new(code).on_field(field)
    } else {
        err
    }
}

/// The three stages a new project starts with. Again is the same three.
pub async fn seed_stages(handle: &Handle, project: &str) -> Result<()> {
    let parent = work::project_row(handle, project).await?;
    company::write_company(handle, Some(&parent.company))?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM project_stage
                 WHERE project = type::record('project', $project)) = 0 {
                 CREATE type::record('project_stage', string::concat($project, '_todo')) SET
                     company = type::record('company', $company),
                     project = type::record('project', $project),
                     name = 'To do', fold = 'todo', sequence = 0;
                 CREATE type::record('project_stage', string::concat($project, '_doing')) SET
                     company = type::record('company', $company),
                     project = type::record('project', $project),
                     name = 'Doing', fold = 'doing', sequence = 1;
                 CREATE type::record('project_stage', string::concat($project, '_done')) SET
                     company = type::record('company', $company),
                     project = type::record('project', $project),
                     name = 'Done', fold = 'done', sequence = 2;
             };",
        )
        .bind("project", project)
        .bind("company", &parent.company)
        .run()
        .await?;
    Ok(())
}

/// The earliest stage of a fold, after the three exist.
pub async fn stage_for(handle: &Handle, project: &str, fold: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id FROM project_stage
             WHERE project = type::record('project', $project) AND fold = $fold {READ_AND}
             ORDER BY sequence LIMIT 1"
        ))
        .bind(("project", project.to_string()))
        .bind(("fold", fold.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    rows.first()
        .and_then(|row| row["id"].as_str().map(str::to_string))
        .ok_or_else(|| AppError::not_found("project.no_such_stage").on_field("stage"))
}

async fn read_stage(handle: &Handle, id: &str) -> Result<Stage> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {STAGE_FIELDS} FROM type::record('project_stage', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Stage> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_stage").with("id", id))
}

pub async fn stages(handle: &Handle, page: &Page, project: Option<&str>) -> Result<Listing<Stage>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    if project.is_some() {
        filter.push("project = type::record('project', $project)");
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(project) = project {
        binds.push(("project", serde_json::json!(project)));
    }
    page::read(
        handle,
        Source {
            table: "project_stage",
            fields: STAGE_FIELDS,
            order_by: "sequence",
            sort_key: SortKey::Number,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &Stage| Cursor::at(row.sequence.to_string(), row.id.clone()),
    )
    .await
}

pub async fn add_stage(handle: &Handle, input: NewStage) -> Result<Stage> {
    let project = work::project_row(handle, &input.project).await?;
    company::write_company(handle, Some(&project.company))?;
    if !FOLDS.contains(&input.fold.as_str()) {
        return Err(AppError::new("project.bad_fold").on_field("fold"));
    }
    let name = named(input.name, "project.stage_needed", "name")?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN array::max(SELECT VALUE sequence FROM project_stage
                 WHERE project = type::record('project', $project) {READ_AND})"
        ))
        .bind(("project", project.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let top: Option<i64> = found.take(0).map_err(AppError::from)?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_stage', $id) SET
                 company = type::record('company', $company),
                 project = type::record('project', $project),
                 name = $name, fold = $fold, sequence = $sequence",
        )
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("project", &project.id)
        .bind("name", name)
        .bind("fold", &input.fold)
        .bind("sequence", top.unwrap_or(0) + 1)
        .run()
        .await
        .map_err(|err| taken(err, "project.stage_taken", "name"))?;
    read_stage(handle, &id).await
}

/// Move a task into a stage of its own project, and into that stage's state.
pub async fn move_task(
    ctx: &xlarge_platform::context::Ctx,
    input: MoveTask,
) -> Result<crate::model::TaskRow> {
    let handle = ctx.handle();
    let task = work::task_row(handle, &input.id).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let stage = read_stage(handle, &input.stage).await?;
    if stage.project != task.project {
        return Err(AppError::new("project.stage_other_project").on_field("stage"));
    }
    if stage.fold == "done" && task.state != "done" {
        crate::slice::ensure_unblocked(handle, &task.id).await?;
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('project_task', $id) SET
                 stage = type::record('project_stage', $stage),
                 state = $fold,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &task.id)
        .bind("version", input.version)
        .bind("stage", &stage.id)
        .bind("fold", &stage.fold)
        .run()
        .await?;
    let row = work::task_row(handle, &task.id).await?;
    if task.state != "done" && row.state == "done" {
        crate::slice::spawn_next(ctx, &row.id).await?;
    }
    Ok(row)
}

/// A parent in the same project, itself at the root. The new task is not
/// written yet, so it cannot be its own parent.
pub async fn check_parent(handle: &Handle, project: &str, parent: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(project) AS project,
                    IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent
             FROM project_task WHERE id = type::record('project_task', $id) {READ_AND}"
        ))
        .bind(("id", parent.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = rows
        .first()
        .ok_or_else(|| AppError::not_found("project.no_such_task").on_field("parent"))?;
    let same = row["project"].as_str() == Some(project);
    let root = row.get("parent").and_then(|value| value.as_str()).is_none();
    if !same || !root {
        return Err(AppError::new("project.bad_parent").on_field("parent"));
    }
    Ok(parent.to_string())
}

pub async fn tags(handle: &Handle, page: &Page) -> Result<Listing<Tag>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    page::read(
        handle,
        Source {
            table: "project_tag",
            fields: TAG_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        {
            let mut binds = page.query_binds();
            company::extend_binds(handle, &mut binds);
            binds
        },
        |row: &Tag| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

async fn read_tag(handle: &Handle, id: &str) -> Result<Tag> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TAG_FIELDS} FROM type::record('project_tag', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Tag> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_tag").with("id", id))
}

pub async fn add_tag(handle: &Handle, input: NewTag) -> Result<Tag> {
    let company_id = company::write_company(handle, None)?;
    let name = named(input.name, "project.tag_needed", "name")?;
    let id = ids::new_id();
    handle
        .guarded("CREATE type::record('project_tag', $id) SET company = type::record('company', $company), name = $name")
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("name", name)
        .run()
        .await
        .map_err(|err| taken(err, "project.tag_taken", "name"))?;
    read_tag(handle, &id).await
}

pub async fn tag_task(handle: &Handle, input: TagOnTask) -> Result<Tag> {
    let task = work::task_row(handle, &input.task).await?;
    company::write_company(handle, Some(&task.company))?;
    let tag = read_tag(handle, &input.tag).await?;
    if tag.company != task.company {
        return Err(AppError::forbidden("project.company_mismatch").on_field("tag"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_task_tag', $id) SET
                 company = type::record('company', $company),
                 task = type::record('project_task', $task),
                 tag = type::record('project_tag', $tag)",
        )
        .bind("id", &id)
        .bind("company", &task.company)
        .bind("task", &task.id)
        .bind("tag", &tag.id)
        .run()
        .await
        .map_err(|err| taken(err, "project.tag_already", "tag"))?;
    Ok(tag)
}

pub async fn untag_task(handle: &Handle, input: TagOnTask) -> Result<()> {
    let task = work::task_row(handle, &input.task).await?;
    company::write_company(handle, Some(&task.company))?;
    let tag = read_tag(handle, &input.tag).await?;
    handle
        .guarded(
            "DELETE project_task_tag
             WHERE task = type::record('project_task', $task)
               AND tag = type::record('project_tag', $tag)",
        )
        .bind("task", &task.id)
        .bind("tag", &tag.id)
        .run()
        .await?;
    Ok(())
}

pub async fn tags_of(handle: &Handle, task: &str) -> Result<Vec<Tag>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(tag) AS id, record::id(company ?? company:the) AS company, tag.name AS name, tag.version AS version
             FROM project_task_tag
             WHERE task = type::record('project_task', $task) {READ_AND}
             ORDER BY tag.name"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Replace who a task is given to. The first address is the task's assignee.
pub async fn set_assignees(
    ctx: &xlarge_platform::context::Ctx,
    input: SetAssignees,
) -> Result<crate::model::TaskRow> {
    let handle = ctx.handle();
    let task = work::task_row(handle, &input.id).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let mut people = Vec::new();
    for email in input.assignees {
        let id = work::a_worker(handle, &email, "assignees", &task.company).await?;
        if !people.contains(&id) {
            people.push(id);
        }
    }
    let rows: Vec<serde_json::Value> = people
        .iter()
        .enumerate()
        .map(|(place, person)| serde_json::json!({ "person": person, "place": place }))
        .collect();
    let first = people.first().cloned();
    handle
        .guarded(
            "DELETE project_task_assignee WHERE task = type::record('project_task', $task);
             FOR $row IN $people {
                 CREATE project_task_assignee SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $task),
                     person = type::record('app_user', $row.person),
                     place = $row.place;
             };
             LET $changed = (UPDATE type::record('project_task', $task) SET
                 assignee = IF $first THEN type::record('app_user', $first) ELSE NONE END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("task", &task.id)
        .bind("company", &task.company)
        .bind("people", rows)
        .bind("first", first)
        .bind("version", input.version)
        .run()
        .await?;
    work::task_row(handle, &task.id).await
}

pub async fn assignees_of(handle: &Handle, task: &str) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT person.email AS email FROM project_task_assignee
             WHERE task = type::record('project_task', $task) {READ_AND}
             ORDER BY place"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| row["email"].as_str().map(str::to_string))
        .collect())
}

/// One assignee row for the person a task was given to through the old field.
pub async fn note_assignee(handle: &Handle, task: &str, person: &str) -> Result<()> {
    let parent = work::task_row(handle, task).await?;
    company::write_company(handle, Some(&parent.company))?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM project_task_assignee
                 WHERE task = type::record('project_task', $task)
                   AND person = type::record('app_user', $person)) = 0 {
                 CREATE project_task_assignee SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $task),
                     person = type::record('app_user', $person),
                     place = 0;
             };",
        )
        .bind("task", task)
        .bind("company", &parent.company)
        .bind("person", person)
        .run()
        .await?;
    Ok(())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "project.stages",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A project's stages in their order, or every stage, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: StageQuery = wire::read(input)?;
                    crate::actions::out(
                        &stages(ctx.handle(), &asked.page, asked.project.as_deref()).await?,
                    )
                })
            },
        },
        ActionDef {
            name: "project.add_stage",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A stage on a project, folded into to do, doing or done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewStage = wire::read(input)?;
                    crate::actions::out(&add_stage(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.move_task",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a task into a stage of its project, and into that stage's state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: MoveTask = wire::read(input)?;
                    ctx.remember(&work::task_row(ctx.handle(), &input.id).await?);
                    crate::actions::out(&move_task(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "project.tags",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tags a task can carry, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = wire::read(input)?;
                    crate::actions::out(&tags(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_tag",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A tag, by its name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTag = wire::read(input)?;
                    crate::actions::out(&add_tag(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.tag_task",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a tag on a task",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TagOnTask = wire::read(input)?;
                    crate::actions::out(&tag_task(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.untag_task",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a tag off a task",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TagOnTask = wire::read(input)?;
                    untag_task(ctx.handle(), input).await?;
                    Ok(serde_json::json!({ "removed": true }))
                })
            },
        },
        ActionDef {
            name: "project.set_assignees",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Who a task is given to; the first is its assignee",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetAssignees = wire::read(input)?;
                    ctx.remember(&work::task_row(ctx.handle(), &input.id).await?);
                    crate::actions::out(&set_assignees(&ctx, input).await?)
                })
            },
        },
    ]
}
