use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};

use crate::model::NewTask;
use crate::work;

use super::{line_name, short_name, taken};

const TEMPLATE_FIELDS: &str =
    "record::id(id) AS id, record::id(company ?? company:the) AS company, name, version";
const LINE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(template) AS template, \
     name, place, parent_place, planned_hours, priority, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub company: String,
    pub name: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TemplateLine {
    pub id: String,
    pub company: String,
    pub template: String,
    pub name: String,
    pub place: i64,
    pub parent_place: Option<i64>,
    pub planned_hours: Decimal,
    pub priority: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplate {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplateLine {
    pub template: String,
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub place: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub parent_place: Option<i64>,
    #[serde(default)]
    pub planned_hours: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub priority: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfTemplate {
    pub template: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyTemplate {
    pub project: String,
    pub template: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub id: String,
    pub tasks: Vec<String>,
}

async fn read_template(handle: &Handle, id: &str) -> Result<Template> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TEMPLATE_FIELDS} FROM type::record('project_template', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Template> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_template").with("id", id))
}

pub async fn templates(handle: &Handle, page: &Page) -> Result<Listing<Template>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    page::read(
        handle,
        Source {
            table: "project_template",
            fields: TEMPLATE_FIELDS,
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
        |row: &Template| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn add_template(handle: &Handle, input: NewTemplate) -> Result<Template> {
    let company_id = company::write_company(handle, None)?;
    let name = short_name(input.name, "project.template_needed", "name")?;
    let id = ids::new_id();
    handle
        .guarded("CREATE type::record('project_template', $id) SET company = type::record('company', $company), name = $name")
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("name", name)
        .run()
        .await
        .map_err(|err| taken(err, "project.template_taken", "name"))?;
    read_template(handle, &id).await
}

pub async fn template_lines(handle: &Handle, template: &str) -> Result<Vec<TemplateLine>> {
    let _ = read_template(handle, template).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM project_template_line
             WHERE template = type::record('project_template', $template) {READ_AND}
             ORDER BY place"
        ))
        .bind(("template", template.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_template_line(handle: &Handle, input: NewTemplateLine) -> Result<TemplateLine> {
    let template = read_template(handle, &input.template).await?;
    company::write_company(handle, Some(&template.company))?;
    let name = line_name(input.name)?;
    if input.place < 0 {
        return Err(AppError::new("project.bad_template_line").on_field("place"));
    }
    if let Some(parent) = input.parent_place {
        if parent < 0 || parent >= input.place {
            return Err(AppError::new("project.bad_template_parent").on_field("parentPlace"));
        }
        let lines = template_lines(handle, &template.id).await?;
        let found = lines.iter().find(|line| line.place == parent);
        if found.is_none_or(|line| line.parent_place.is_some()) {
            return Err(AppError::new("project.bad_template_parent").on_field("parentPlace"));
        }
    }
    let priority = input.priority.unwrap_or(0);
    if !(0..=3).contains(&priority) {
        return Err(AppError::new("project.bad_priority").on_field("priority"));
    }
    let planned = input.planned_hours.unwrap_or(Decimal::ZERO);
    if planned < Decimal::ZERO {
        return Err(AppError::new("project.bad_hours").on_field("plannedHours"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_template_line', $id) SET
                 company = type::record('company', $company),
                 template = type::record('project_template', $template),
                 name = $name,
                 place = $place,
                 parent_place = $parent ?? NONE,
                 planned_hours = <decimal>$planned,
                 priority = $priority",
        )
        .bind("id", &id)
        .bind("company", &template.company)
        .bind("template", &template.id)
        .bind("name", name)
        .bind("place", input.place)
        .bind("parent", input.parent_place)
        .bind("planned", planned.to_string())
        .bind("priority", priority)
        .run()
        .await
        .map_err(|err| taken(err, "project.template_place_taken", "place"))?;
    let lines = template_lines(handle, &template.id).await?;
    lines
        .into_iter()
        .find(|line| line.id == id)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

pub async fn apply_template(ctx: &Ctx, input: ApplyTemplate) -> Result<Applied> {
    let handle = ctx.handle();
    let project = work::project_row(handle, &input.project).await?;
    company::write_company(handle, Some(&project.company))?;
    if project.state != "active" {
        return Err(AppError::new("project.closed").on_field("state"));
    }
    let template = read_template(handle, &input.template).await?;
    if template.company != project.company {
        return Err(AppError::forbidden("project.company_mismatch").on_field("template"));
    }
    let lines = template_lines(handle, &template.id).await?;
    if lines.is_empty() {
        return Err(AppError::new("project.template_empty").on_field("template"));
    }
    let mut made: Vec<(i64, String)> = Vec::new();
    let mut tasks = Vec::new();
    for line in &lines {
        let parent = match line.parent_place {
            None => None,
            Some(place) => Some(
                made.iter()
                    .find(|(at, _)| *at == place)
                    .map(|(_, id)| id.clone())
                    .ok_or_else(|| {
                        AppError::new("project.bad_template_parent").on_field("parentPlace")
                    })?,
            ),
        };
        let task = work::add_task(
            ctx,
            NewTask {
                id: project.id.clone(),
                name: line.name.clone(),
                assignee: None,
                parent,
                priority: Some(line.priority),
                planned_hours: Some(line.planned_hours),
                deadline: None,
                note: None,
            },
        )
        .await?;
        made.push((line.place, task.id.clone()));
        tasks.push(task.id);
    }
    Ok(Applied {
        id: project.id,
        tasks,
    })
}
