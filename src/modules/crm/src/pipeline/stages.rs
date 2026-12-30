// ───────────────────────────── stages ────────────────────────────────

use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{At, Naming, NewStage, Stage};

use super::{SALES, STAGE_FIELDS, current_company};

pub async fn stages(handle: &Handle) -> Result<Vec<Stage>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {STAGE_FIELDS} FROM crm_stage WHERE {READ_IN_REF}
             ORDER BY archived, position"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The stages a lead may go into, in their order: for a picker.
pub async fn open_stages(handle: &Handle, page: &Page) -> Result<Listing<Stage>> {
    let rows: Vec<Stage> = stages(handle)
        .await?
        .into_iter()
        .filter(|stage| !stage.archived && stage.pipeline_name.as_deref() == Some(SALES))
        .filter(|stage| {
            page.searched().is_none_or(|query| {
                xlarge_platform::i18n::fold_key(&stage.name)
                    .contains(&xlarge_platform::i18n::fold_key(query))
            })
        })
        .collect();
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}

/// The pipeline's first stage: the open one lowest in its order, read rather
/// than kept (343, 348). None before any stage is sown (368).
pub async fn first_stage(handle: &Handle) -> Result<Option<String>> {
    first_stage_in(handle, &current_company(handle)).await
}

pub async fn first_stage_in(handle: &Handle, company_ref: &str) -> Result<Option<String>> {
    company::write_company(handle, Some(company_ref))?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM crm_stage
             WHERE archived = false AND pipeline.name = $sales AND {READ_IN_REF}
               AND record::id(company_ref ?? type::record('company', 'the')) = $current
             ORDER BY position LIMIT 1"
        ))
        .bind(("sales", SALES.to_string()))
        .bind(("current", company_ref.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

// Evaluate the delete event's own occupancy test for this stage. The
// event still decides at deletion time, including after a concurrent move.
fn occupied() -> String {
    let (_, event) = crate::SCHEMA
        .split_once("EVENT OVERWRITE crm_stage_with_leads_stays ")
        .expect("stage deletion event");
    let (condition, _) = event.split_once("THEN").expect("stage deletion condition");
    let (_, occupied) = condition.split_once("AND").expect("stage occupancy test");
    occupied.replace("$before.id", "type::record('crm_stage', $id)")
}

pub async fn stage(handle: &Handle, id: &str) -> Result<Stage> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {STAGE_FIELDS}, !{} AS removable FROM type::record('crm_stage', $id)
             WHERE {READ_IN_REF}",
            occupied()
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Stage> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("crm.no_such_stage").on_field("stage"))
}

pub(crate) async fn stage_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company_ref ?? type::record('company', 'the'))
             FROM type::record('crm_stage', $id) WHERE {READ_IN_REF}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("crm.no_such_stage").on_field("stage"))
}

/// A stage after another, or last; the ones after it move down by one.
pub async fn add_stage(handle: &Handle, input: NewStage) -> Result<Stage> {
    let (pipeline, position) = match tidy(input.after) {
        Some(after) => {
            let after = stage(handle, &after).await?;
            let pipeline = after
                .pipeline
                .clone()
                .ok_or_else(|| AppError::new("crm.no_pipeline").on_field("pipeline"))?;
            (pipeline, after.position + 1)
        }
        None => {
            let pipeline = match tidy(input.pipeline) {
                Some(id) => {
                    crate::deals::require_pipeline(handle, &id).await?;
                    id
                }
                None => crate::deals::sales_id(handle).await?,
            };
            let position = stages(handle)
                .await?
                .iter()
                .filter(|stage| stage.pipeline.as_deref() == Some(pipeline.as_str()))
                .map(|stage| stage.position)
                .max()
                .unwrap_or(0)
                + 1;
            (pipeline, position)
        }
    };
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "IF type::record('crm_pipeline', $pipeline).company_ref != type::record('company', $company) {
                 THROW '{\"code\":\"crm.no_such_pipeline\",\"field\":\"pipeline\"}'
             };
             UPDATE crm_stage SET position = position + 1, version = version + 1
                 WHERE position >= $position AND pipeline = type::record('crm_pipeline', $pipeline)
                   AND company_ref = type::record('company', $company);
             CREATE type::record('crm_stage', $id) SET
                 company_ref = type::record('company', $company), name = $name, position = $position,
                 pipeline = type::record('crm_pipeline', $pipeline);",
        )
        .bind("company", company)
        .bind("id", &id)
        .bind("name", input.name.trim())
        .bind("position", position)
        .bind("pipeline", &pipeline)
        .run()
        .await?;
    stage(handle, &id).await
}

pub async fn rename_stage(handle: &Handle, input: Naming) -> Result<Stage> {
    let company = stage_company(handle, &input.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $named = (UPDATE type::record('crm_stage', $id) SET name = $name,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($named) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("name", input.name.trim())
        .run()
        .await?;
    stage(handle, &input.id).await
}

/// Archived, a stage takes no new lead; restored, it does again.
pub async fn archive_stage(handle: &Handle, at: At, archived: bool) -> Result<Stage> {
    let company = stage_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $put = (UPDATE type::record('crm_stage', $id) SET archived = $archived,
                 version = version + 1
             WHERE version = $version AND company_ref = type::record('company', $company)
             RETURN VALUE id);
             IF array::len($put) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("archived", archived)
        .run()
        .await?;
    stage(handle, &at.id).await
}

/// A stage no lead and no deal is in, removed. One that either is in stays
/// (the schema). A lead that has already moved does not keep the old stage.
pub async fn remove_stage(handle: &Handle, at: At) -> Result<()> {
    let company = stage_company(handle, &at.id).await?;
    company::write_company(handle, Some(&company))?;
    handle
        .guarded(
            "LET $gone = (DELETE type::record('crm_stage', $id)
                 WHERE version = $version AND company_ref = type::record('company', $company)
                 RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"crm.stale\",\"field\":\"version\"}' };",
        )
        .bind("company", company)
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    Ok(())
}
