use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};

use crate::model::TaskRow;
use crate::work;

use super::{a_day, short_name, taken};

const MILESTONE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(project) AS project, \
     name, deadline, reached_on, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Milestone {
    pub id: String,
    pub company: String,
    pub project: String,
    pub name: String,
    pub deadline: Option<String>,
    pub reached_on: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMilestone {
    pub project: String,
    pub name: String,
    #[serde(default)]
    pub deadline: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReachMilestone {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub reached_on: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaceMilestone {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub milestone: Option<Option<String>>,
}

async fn read_milestone(handle: &Handle, id: &str) -> Result<Milestone> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {MILESTONE_FIELDS} FROM type::record('project_milestone', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Milestone> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_milestone").with("id", id))
}

pub async fn milestones(
    handle: &Handle,
    page: &Page,
    project: Option<&str>,
) -> Result<Listing<Milestone>> {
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
            table: "project_milestone",
            fields: MILESTONE_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &Milestone| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn add_milestone(handle: &Handle, input: NewMilestone) -> Result<Milestone> {
    let project = work::project_row(handle, &input.project).await?;
    company::write_company(handle, Some(&project.company))?;
    let name = short_name(input.name, "project.milestone_needed", "name")?;
    let deadline = a_day(input.deadline, "deadline")?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_milestone', $id) SET
                 company = type::record('company', $company),
                 project = type::record('project', $project),
                 name = $name,
                 deadline = $deadline ?? NONE",
        )
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("project", &project.id)
        .bind("name", name)
        .bind("deadline", deadline)
        .run()
        .await
        .map_err(|err| taken(err, "project.milestone_taken", "name"))?;
    read_milestone(handle, &id).await
}

pub async fn reach_milestone(handle: &Handle, input: ReachMilestone) -> Result<Milestone> {
    let before = read_milestone(handle, &input.id).await?;
    company::write_company(handle, Some(&before.company))?;
    if before.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let reached = match input.reached_on {
        Some(day) => Some(a_day(day, "reachedOn")?),
        None => None,
    };
    if reached.is_none() {
        return read_milestone(handle, &before.id).await;
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project_milestone', $id) SET
                 reached_on = IF $set THEN $reached ?? NONE ELSE reached_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &before.id)
        .bind("version", input.version)
        .bind("set", true)
        .bind("reached", reached.flatten())
        .run()
        .await?;
    read_milestone(handle, &before.id).await
}

pub async fn place_milestone(ctx: &Ctx, input: PlaceMilestone) -> Result<TaskRow> {
    let handle = ctx.handle();
    let task = work::task_row(handle, &input.id).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let milestone = match input.milestone {
        Some(Some(id)) => {
            let row = read_milestone(handle, &id).await?;
            if row.project != task.project {
                return Err(AppError::new("project.milestone_other_project").on_field("milestone"));
            }
            Some(row.id)
        }
        Some(None) => None,
        None => return Ok(task),
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project_task', $id) SET
                 milestone = IF $milestone THEN type::record('project_milestone', $milestone) ELSE NONE END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &task.id)
        .bind("version", input.version)
        .bind("milestone", milestone)
        .run()
        .await?;
    work::task_row(handle, &task.id).await
}
