//! What another module may ask of this one, without reading its table
//! (contract rule 10): a job opened for another module's record, and where
//! its jobs stand (spec 115: an incident's actions).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};

/// A job, as much of it as another module shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct JobRef {
    pub id: String,
    pub code: String,
    pub title: String,
    pub state: String,
}

/// The jobs with these ids, in the order asked, those that exist.
pub async fn jobs(handle: &Handle, ids: &[String]) -> Result<Vec<JobRef>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $jobs = $ids.map(|$id| type::record('work_order', $id));
             SELECT record::id(id) AS id, code, title, state FROM work_order
                 WHERE id INSIDE $jobs {READ_AND}"
        ))
        .bind(("ids", ids.to_vec()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Vec<JobRef> = response.take(1).map_err(AppError::from)?;
    Ok(ids
        .iter()
        .filter_map(|id| found.iter().find(|job| &job.id == id).cloned())
        .collect())
}

/// Whether a job is done with: closed or cancelled.
pub fn is_done(job: &JobRef) -> bool {
    matches!(job.state.as_str(), "closed" | "cancelled")
}

/// What another module asks a job to be.
#[derive(Debug, Clone)]
pub struct Opening {
    pub title: String,
    /// `general` or `inspection`.
    pub kind: String,
    pub due_on: Option<String>,
    pub description: Option<String>,
    /// The person it is given to, by address or account id.
    pub person: Option<String>,
}

/// A job opened by this module's own write, numbered and given as any job
/// is, its person told: its id.
pub async fn open(ctx: &Ctx, opening: Opening) -> Result<String> {
    let made = crate::jobs::create(ctx, new_job(opening)).await?;
    Ok(made.listed.row.id)
}

/// Open a job and compose another module's write into its transaction. The
/// callback owns that write and receives the job id before anything commits.
pub async fn open_with<'a, F>(ctx: &'a Ctx, opening: Opening, with_job: F) -> Result<String>
where
    F: FnOnce(Guarded<'a>, &str) -> Guarded<'a>,
{
    let made = crate::jobs::create_with(ctx, new_job(opening), with_job).await?;
    Ok(made.listed.row.id)
}

fn new_job(opening: Opening) -> crate::model::NewJob {
    crate::model::NewJob {
        title: opening.title,
        kind: opening.kind,
        priority: None,
        due_on: opening.due_on,
        description: opening.description,
        person: opening.person,
        people: Vec::new(),
        instrument: None,
    }
}
