//! Management reviews (spec 101, decision 1).
//!
//! The inputs are read once, when the review is drafted, and kept. Customer
//! feedback and quality objectives are spec 102, so a review records them as
//! absent. Decisions and actions can be written until it is finalised, and
//! then the review is not edited. Complaints are quality's, counted through
//! its published door.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{At, Filter};

const SERIES: &str = "qms.management_review";
const CHANGED: &str = "{\"code\":\"qms.changed\",\"field\":\"version\"}";

const FIELDS: &str = "record::id(id) AS id, number, title, held_on, state, decisions, \
     audits_open, audits_closed, findings_open, findings_closed, \
     capas_open, capas_closed, complaints_open, complaints_closed, \
     customer_feedback, objectives, \
     opened_by.email AS opened_by, <string> opened_at AS opened_at, \
     IF finalised_at = NONE THEN NONE ELSE <string> finalised_at END AS finalised_at, version";

const ACTION_FIELDS: &str = "record::id(id) AS id, record::id(review) AS review, what";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    number: String,
    title: String,
    held_on: String,
    state: String,
    decisions: Option<String>,
    audits_open: i64,
    audits_closed: i64,
    findings_open: i64,
    findings_closed: i64,
    capas_open: i64,
    capas_closed: i64,
    complaints_open: i64,
    complaints_closed: i64,
    customer_feedback: Option<String>,
    objectives: Option<String>,
    opened_by: String,
    opened_at: String,
    finalised_at: Option<String>,
    version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRow {
    pub id: String,
    pub number: String,
    pub title: String,
    pub held_on: String,
    pub state: String,
    pub decisions: Option<String>,
    pub opened_by: String,
    pub opened_at: String,
    pub finalised_at: Option<String>,
    pub version: i64,
}

/// What was true when the review was drafted. Feedback and objectives are
/// absent until spec 102.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inputs {
    pub audits_open: i64,
    pub audits_closed: i64,
    pub findings_open: i64,
    pub findings_closed: i64,
    pub capas_open: i64,
    pub capas_closed: i64,
    pub complaints_open: i64,
    pub complaints_closed: i64,
    pub customer_feedback: Option<String>,
    pub objectives: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ReviewActionRow {
    pub id: String,
    pub review: String,
    pub what: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    #[serde(flatten)]
    pub row: ReviewRow,
    pub inputs: Inputs,
    pub actions: Vec<ReviewActionRow>,
    /// Still a draft, so decisions and actions can be written.
    pub draft: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReview {
    pub title: String,
    pub held_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decisions {
    pub id: String,
    pub version: i64,
    pub decisions: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReviewAction {
    pub id: String,
    pub version: i64,
    pub what: String,
}

fn title_of(text: &str, max: usize, code: &'static str, field: &'static str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(AppError::new(code).on_field(field));
    }
    Ok(text.to_string())
}

fn day(text: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("qms.bad_day").on_field("heldOn"))
}

fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn stale(version: i64, read: i64) -> Result<()> {
    if version != read {
        return Err(AppError::conflict("qms.changed").on_field("version"));
    }
    Ok(())
}

fn present(stored: Stored, actions: Vec<ReviewActionRow>) -> Review {
    let draft = stored.state == "draft";
    Review {
        inputs: Inputs {
            audits_open: stored.audits_open,
            audits_closed: stored.audits_closed,
            findings_open: stored.findings_open,
            findings_closed: stored.findings_closed,
            capas_open: stored.capas_open,
            capas_closed: stored.capas_closed,
            complaints_open: stored.complaints_open,
            complaints_closed: stored.complaints_closed,
            customer_feedback: stored.customer_feedback,
            objectives: stored.objectives,
        },
        row: ReviewRow {
            id: stored.id,
            number: stored.number,
            title: stored.title,
            held_on: stored.held_on,
            state: stored.state,
            decisions: stored.decisions,
            opened_by: stored.opened_by,
            opened_at: stored.opened_at,
            finalised_at: stored.finalised_at,
            version: stored.version,
        },
        actions,
        draft,
    }
}

async fn numbered(ctx: &Ctx, day: &str) -> Result<String> {
    series::ensure(
        ctx.handle(),
        series::NewSeries {
            key: SERIES.into(),
            prefix: "MR-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    let period = day[..4].to_owned();
    series::taking(SERIES, &period, "number")
}

async fn stored(handle: &Handle, id: &str) -> Result<Stored> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('management_review', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Stored> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("qms.no_such_review").on_field("id"))
}

async fn actions_of(handle: &Handle, review: &str) -> Result<Vec<ReviewActionRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ACTION_FIELDS} FROM management_review_action \
             WHERE review = type::record('management_review', $review) ORDER BY id ASC"
        ))
        .bind(("review", review.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Review> {
    let stored = stored(ctx.handle(), id).await?;
    let actions = actions_of(ctx.handle(), &stored.id).await?;
    Ok(present(stored, actions))
}

async fn draft_at(ctx: &Ctx, id: &str, version: i64) -> Result<Review> {
    let found = get(ctx, id).await?;
    if !found.draft {
        return Err(AppError::new("qms.review_final").on_field("state"));
    }
    stale(found.row.version, version)?;
    Ok(found)
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<ReviewRow>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut conditions: Vec<&str> = Vec::new();
    match tidy(filter.state).as_deref() {
        None => conditions.push("state != 'final'"),
        Some("all") => {}
        Some("draft") => conditions.push("state = 'draft'"),
        Some("final") => conditions.push("state = 'final'"),
        Some(_) => return Err(AppError::new("qms.no_such_state").on_field("state")),
    }
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    let rows = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "management_review",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Stored| Cursor::by_id(row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: rows
            .rows
            .into_iter()
            .map(|row| present(row, Vec::new()).row)
            .collect(),
        next_cursor: rows.next_cursor,
    })
}

/// Draft one review. The inputs are whatever is true now, including the two
/// spec 102 gaps, which are absent. Complaints are counted by quality just
/// before the write; this module's own counts are read inside it.
pub async fn draft(ctx: &Ctx, input: NewReview) -> Result<Review> {
    let title = title_of(&input.title, 200, "qms.say_title", "title")?;
    let held_on = day(&input.held_on)?;
    let complaints = xlarge_module_quality::published::complaints_now(ctx.handle()).await?;
    let id = ids::new_id();
    let take = numbered(ctx, &held_on).await?;
    let _one_at_a_time = series::hold(ctx.handle()).await;
    series::resume(ctx.handle(), SERIES, &held_on[..4], async {
        ctx.handle()
            .conn()
            .query("SELECT VALUE number FROM management_review")
            .await?
            .check()
    })
    .await?;
    ctx.handle()
        .guarded(format!(
            "LET $audits_open = array::len(SELECT VALUE id FROM internal_audit WHERE state != 'closed');
             LET $audits_closed = array::len(SELECT VALUE id FROM internal_audit WHERE state = 'closed');
             LET $findings_open = array::len(SELECT VALUE id FROM audit_finding WHERE state != 'closed');
             LET $findings_closed = array::len(SELECT VALUE id FROM audit_finding WHERE state = 'closed');
             LET $capas_open = array::len(SELECT VALUE id FROM capa WHERE state != 'closed');
             LET $capas_closed = array::len(SELECT VALUE id FROM capa WHERE state = 'closed');
             {take}
             CREATE type::record('management_review', $id) SET number = $number, title = $title,
                 held_on = $held, opened_by = type::record('app_user', $by),
                 audits_open = $audits_open, audits_closed = $audits_closed,
                 findings_open = $findings_open, findings_closed = $findings_closed,
                 capas_open = $capas_open, capas_closed = $capas_closed,
                 complaints_open = $complaints_open, complaints_closed = $complaints_closed,
                 customer_feedback = NONE, objectives = NONE;"
        ))
        .bind("id", &id)
        .bind("title", &title)
        .bind("held", &held_on)
        .bind("by", ctx.actor())
        .bind("complaints_open", complaints.open)
        .bind("complaints_closed", complaints.closed)
        .run()
        .await?;
    get(ctx, &id).await
}

pub async fn write_decisions(ctx: &Ctx, input: Decisions) -> Result<Review> {
    let found = draft_at(ctx, &input.id, input.version).await?;
    let decisions = title_of(&input.decisions, 4000, "qms.say_decisions", "decisions")?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('management_review', $id) SET
                 decisions = $decisions, version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("decisions", &decisions)
        .bind("version", input.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn add_action(ctx: &Ctx, input: NewReviewAction) -> Result<Review> {
    let found = draft_at(ctx, &input.id, input.version).await?;
    let what = title_of(&input.what, 2000, "qms.say_what", "what")?;
    let action = ids::new_id();
    ctx.handle()
        .guarded(format!(
            "CREATE type::record('management_review_action', $action) SET
                 review = type::record('management_review', $id), what = $what;
             LET $changed = (UPDATE type::record('management_review', $id) SET version = version + 1
                 WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("action", &action)
        .bind("id", &found.row.id)
        .bind("what", &what)
        .bind("version", input.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn finalise(ctx: &Ctx, at: At) -> Result<Review> {
    let found = draft_at(ctx, &at.id, at.version).await?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('management_review', $id) SET state = 'final',
                 finalised_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}
