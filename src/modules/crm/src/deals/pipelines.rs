use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{NewPipeline, PipelineRow, Stage};
use crate::pipeline::{self, SALES};

const PIPELINE_FIELDS: &str = "record::id(id) AS id, name, position, version";

pub(super) fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

/// Sales, created once. A second call finds the same row.
pub async fn sales_id(handle: &Handle) -> Result<String> {
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM crm_pipeline
                 WHERE name = $name AND company_ref = type::record('company', $company) LIMIT 1) = 0 {
                 CREATE crm_pipeline SET company_ref = type::record('company', $company),
                     name = $name, position = 1;
             };",
        )
        .bind("company", company.clone())
        .bind("name", SALES)
        .run()
        .await?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_pipeline
             WHERE name = $name AND company_ref = type::record('company', $company) ORDER BY id LIMIT 1",
        )
        .bind(("name", SALES.to_string()))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("crm.no_pipeline"))
}

/// Attach every stage that has no pipeline to Sales. Writes no deal.
/// Running it again changes nothing.
pub async fn carry(handle: &Handle) -> Result<()> {
    let company = company::write_company(handle, None)?;
    let sales = sales_id(handle).await?;
    handle
        .guarded(
            "UPDATE crm_stage SET pipeline = type::record('crm_pipeline', $sales),
                 version = version + 1
             WHERE pipeline = NONE AND company_ref = type::record('company', $company);",
        )
        .bind("company", company)
        .bind("sales", sales)
        .run()
        .await?;
    Ok(())
}

pub async fn require_pipeline(handle: &Handle, id: &str) -> Result<PipelineRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PIPELINE_FIELDS} FROM type::record('crm_pipeline', $id)
             WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<PipelineRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_such_pipeline").on_field("pipeline"))
}

pub(crate) async fn pipeline_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_pipeline', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_pipeline").on_field("pipeline"))
}

pub async fn pipelines(handle: &Handle) -> Result<Vec<PipelineRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PIPELINE_FIELDS} FROM crm_pipeline WHERE {READ_IN_REF} ORDER BY position"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_pipeline(handle: &Handle, input: NewPipeline) -> Result<PipelineRow> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("crm.no_pipeline").on_field("name"));
    }
    let position = pipelines(handle)
        .await?
        .iter()
        .map(|pipeline| pipeline.position)
        .max()
        .unwrap_or(0)
        + 1;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('crm_pipeline', $id) SET
                 company_ref = type::record('company', $company), name = $name, position = $position;",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("name", name)
        .bind("position", position)
        .run()
        .await?;
    require_pipeline(handle, &id).await
}

/// The open stages of one pipeline, lowest first. Sales for a lead.
pub async fn open_of(handle: &Handle, pipeline: &str) -> Result<Vec<Stage>> {
    Ok(pipeline::stages(handle)
        .await?
        .into_iter()
        .filter(|stage| !stage.archived && stage.pipeline.as_deref() == Some(pipeline))
        .collect())
}

pub async fn first_of(handle: &Handle, pipeline: &str) -> Result<Option<String>> {
    Ok(open_of(handle, pipeline)
        .await?
        .into_iter()
        .next()
        .map(|stage| stage.id))
}
