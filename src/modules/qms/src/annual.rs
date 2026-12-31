//! The annual quality report (spec 102, decision 3).
//!
//! It is read once, when it is made: the year's objectives, audits, reviews,
//! CAPA, complaints, satisfaction and trainings. That reading is frozen, the
//! quality manager signs the PDF, and the PDF is kept as a regulated file.
//! A later look returns what was frozen, not a fresh reading. Complaints are
//! quality's and trainings are that module's: each is counted through its
//! published door.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_esign::published::{self as esign, Sign};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::ids;
use xlarge_platform::report::{Column, Line, Table};

use crate::satisfaction::{self, Month};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenObjective {
    pub title: String,
    pub target: String,
    pub measure: String,
    pub results: Vec<FrozenResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenResult {
    pub period: String,
    pub value: String,
}

/// What was true in the moment the report was made.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frozen {
    pub year: i32,
    pub objectives: Vec<FrozenObjective>,
    pub audits: i64,
    pub reviews: i64,
    pub capas: i64,
    pub complaints: i64,
    /// January to December, read then and kept with the rest.
    pub satisfaction: Vec<Month>,
    pub trainings_completed: i64,
    pub trainings_hours: String,
    pub trainings_expired: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub id: String,
    pub year: i32,
    pub pdf: String,
    pub signature: String,
    pub made_by: String,
    #[serde(flatten)]
    pub frozen: Frozen,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    year: i64,
    pdf: String,
    signature: String,
    made_by: String,
    frozen: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReport {
    /// A number box sends its digits as text (the same as `wire::whole`).
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub year: i64,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub app_code: Option<String>,
}

const FIELDS: &str = "record::id(id) AS id, year, pdf, signature, \
     made_by.email AS made_by, frozen";

fn year_of(year: i64) -> Result<i32> {
    if !(2000..=2100).contains(&year) {
        return Err(AppError::new("qms.bad_year").on_field("year"));
    }
    Ok(year as i32)
}

async fn already(handle: &Handle, year: i32) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM annual_report WHERE year = $year LIMIT 1")
        .bind(("year", year))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

async fn counted(ctx: &Ctx, year: i32) -> Result<(i64, i64, i64, i64)> {
    let handle = ctx.handle();
    let start = |year| -> Result<_> {
        Ok(xlarge_platform::clock::LocalDay {
            date: chrono::NaiveDate::from_ymd_opt(year, 1, 1)
                .ok_or_else(|| AppError::new("qms.bad_year"))?,
            timezone: ctx.timezone().into(),
        }
        .starts_at())
    };
    let from = format!("{year}-01-01");
    let to = format!("{year}-12-31");
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE count() FROM internal_audit
                 WHERE planned_on >= $from AND planned_on <= $to GROUP ALL;
             SELECT VALUE count() FROM management_review
                 WHERE held_on >= $from AND held_on <= $to GROUP ALL;
             SELECT VALUE count() FROM capa
                 WHERE opened_at >= $start AND opened_at < $end GROUP ALL;",
        )
        .bind(("start", start(year)?))
        .bind(("end", start(year + 1)?))
        .bind(("from", from.clone()))
        .bind(("to", to.clone()))
        .await
        .map_err(AppError::from)?;
    let audits: Vec<i64> = response.take(0).map_err(AppError::from)?;
    let reviews: Vec<i64> = response.take(1).map_err(AppError::from)?;
    let capas: Vec<i64> = response.take(2).map_err(AppError::from)?;
    let complaints =
        xlarge_module_quality::published::complaints_received(handle, &from, &to).await?;
    Ok((
        audits.first().copied().unwrap_or(0),
        reviews.first().copied().unwrap_or(0),
        capas.first().copied().unwrap_or(0),
        complaints,
    ))
}

async fn objectives(handle: &Handle, year: i32) -> Result<Vec<FrozenObjective>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, title, target, measure
                 FROM quality_objective ORDER BY title;
             SELECT record::id(objective) AS objective, period, value
                 FROM quality_objective_result ORDER BY period;",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let results: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    let prefix = year.to_string();
    Ok(rows
        .into_iter()
        .map(|row| {
            let id = row["id"].as_str().unwrap_or("").to_string();
            let results = results
                .iter()
                .filter(|result| result["objective"].as_str() == Some(id.as_str()))
                .filter(|result| {
                    result["period"]
                        .as_str()
                        .is_some_and(|period| period.starts_with(&prefix))
                })
                .map(|result| FrozenResult {
                    period: result["period"].as_str().unwrap_or("").to_string(),
                    value: result["value"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            FrozenObjective {
                title: row["title"].as_str().unwrap_or("").to_string(),
                target: row["target"].as_str().unwrap_or("").to_string(),
                measure: row["measure"].as_str().unwrap_or("").to_string(),
                results,
            }
        })
        .collect())
}

async fn trainings(ctx: &Ctx, year: i32) -> Result<(i64, String, i64)> {
    if !ctx.workspace_has("trainings") {
        return Ok((0, "0".into(), 0));
    }
    let figures = xlarge_module_trainings::published::figures(ctx.handle(), year).await?;
    Ok((
        figures.completed as i64,
        figures.hours.normalize().to_string(),
        figures.expired as i64,
    ))
}

async fn assemble(ctx: &Ctx, year: i32) -> Result<Frozen> {
    let (audits, reviews, capas, complaints) = counted(ctx, year).await?;
    let objectives = objectives(ctx.handle(), year).await?;
    let satisfaction = satisfaction::of_year(ctx.handle(), year).await?.months;
    let (completed, hours, expired) = trainings(ctx, year).await?;
    Ok(Frozen {
        year,
        objectives,
        audits,
        reviews,
        capas,
        complaints,
        satisfaction,
        trainings_completed: completed,
        trainings_hours: hours,
        trainings_expired: expired,
    })
}

fn page(frozen: &Frozen) -> Result<Vec<u8>> {
    let rows = vec![
        serde_json::json!({"item": "Audits", "count": frozen.audits}),
        serde_json::json!({"item": "Reviews", "count": frozen.reviews}),
        serde_json::json!({"item": "CAPA", "count": frozen.capas}),
        serde_json::json!({"item": "Complaints", "count": frozen.complaints}),
        serde_json::json!({"item": "Trainings completed", "count": frozen.trainings_completed}),
        serde_json::json!({"item": "Trainings expired", "count": frozen.trainings_expired}),
    ];
    let table = Table::new(
        "Annual quality report",
        vec![
            Column::new("item", "Item"),
            Column::new("count", "Count").numeric(),
        ],
        rows,
    )
    .with_heading(vec![Line {
        label: "Year".into(),
        value: frozen.year.to_string(),
    }]);
    xlarge_platform::report::to_pdf(&table)
}

fn shown(stored: Stored) -> Result<Report> {
    let frozen: Frozen = serde_json::from_str(&stored.frozen)
        .map_err(|_| AppError::internal("qms.no_such_report"))?;
    Ok(Report {
        id: stored.id,
        year: stored.year as i32,
        pdf: stored.pdf,
        signature: stored.signature,
        made_by: stored.made_by,
        frozen,
    })
}

async fn row(handle: &Handle, id: &str) -> Result<Report> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('annual_report', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Stored> = response.take(0).map_err(AppError::from)?;
    shown(found.ok_or_else(|| AppError::not_found("qms.no_such_report").on_field("id"))?)
}

pub async fn list(handle: &Handle) -> Result<Vec<Report>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM annual_report ORDER BY year DESC"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Stored> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().map(shown).collect()
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Report> {
    row(ctx.handle(), id).await
}

/// Make the year's report, sign its PDF, and keep both. A second one for
/// the same year is refused, and the first is not edited.
pub async fn make(ctx: &Ctx, input: NewReport) -> Result<Report> {
    let year = year_of(input.year)?;
    if already(ctx.handle(), year).await? {
        return Err(AppError::conflict("qms.report_made").on_field("year"));
    }
    let frozen = assemble(ctx, year).await?;
    let text = serde_json::to_string(&frozen).map_err(|_| AppError::internal("qms.report_made"))?;
    let pdf_bytes = page(&frozen)?;
    let id = ids::new_id();
    let signed = esign::sign_bytes(
        ctx,
        Sign {
            document_kind: "review".into(),
            document_id: id.clone(),
            meaning: "approved".into(),
            password: input.password,
            app_code: input.app_code,
        },
        &pdf_bytes,
    )
    .await?;
    let pdf = files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        ctx.actor(),
        NewAttachment {
            name: &format!("annual-quality-{year}.pdf"),
            content_type: "application/pdf",
            bytes: pdf_bytes,
            about: Some(format!("annual_report:{id}")),
            retention: Retention::Regulated,
        },
    )
    .await?;
    ctx.handle()
        .guarded(
            "CREATE type::record('annual_report', $id) SET
                 year = $year, frozen = $frozen, pdf = $pdf, signature = $signature,
                 made_by = type::record('app_user', $by)",
        )
        .bind("id", &id)
        .bind("year", year)
        .bind("frozen", &text)
        .bind("pdf", &pdf.id)
        .bind("signature", &signed.id)
        .bind("by", ctx.actor())
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("annual_report_year") => AppError::conflict("qms.report_made").on_field("year"),
            _ => err,
        })?;
    row(ctx.handle(), &id).await
}
