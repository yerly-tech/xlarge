//! Internal audits and their findings (spec 101, decisions 1 and 2).
//!
//! The bank starts as the ISO 9001:2015 clause headings, the quality
//! management standard any business audits against. In the commercial tier
//! it was ISO/IEC 17025's, one vertical's standard; in the core a vertical
//! adds its own standard's clauses with `qms.add_question` (spec 207 step
//! 3.C). The workspace may change a title and add a clause; a second sow does
//! not put a heading back. A finding opens one CAPA through spec 100's bridge.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{At, Filter};

/// Clause headings only: the number and the title, never the clause text.
pub const BANK: &[(&str, &str)] = &[
    ("4", "Context of the organization"),
    ("4.1", "Understanding the organization and its context"),
    (
        "4.2",
        "Understanding the needs and expectations of interested parties",
    ),
    (
        "4.3",
        "Determining the scope of the quality management system",
    ),
    ("4.4", "Quality management system and its processes"),
    ("5", "Leadership"),
    ("5.1", "Leadership and commitment"),
    ("5.2", "Policy"),
    (
        "5.3",
        "Organizational roles, responsibilities and authorities",
    ),
    ("6", "Planning"),
    ("6.1", "Actions to address risks and opportunities"),
    ("6.2", "Quality objectives and planning to achieve them"),
    ("6.3", "Planning of changes"),
    ("7", "Support"),
    ("7.1", "Resources"),
    ("7.2", "Competence"),
    ("7.3", "Awareness"),
    ("7.4", "Communication"),
    ("7.5", "Documented information"),
    ("8", "Operation"),
    ("8.1", "Operational planning and control"),
    ("8.2", "Requirements for products and services"),
    ("8.3", "Design and development of products and services"),
    (
        "8.4",
        "Control of externally provided processes, products and services",
    ),
    ("8.5", "Production and service provision"),
    ("8.6", "Release of products and services"),
    ("8.7", "Control of nonconforming outputs"),
    ("9", "Performance evaluation"),
    ("9.1", "Monitoring, measurement, analysis and evaluation"),
    ("9.2", "Internal audit"),
    ("9.3", "Management review"),
    ("10", "Improvement"),
    ("10.1", "General"),
    ("10.2", "Nonconformity and corrective action"),
    ("10.3", "Continual improvement"),
];

pub const RESULTS: [&str; 3] = ["conforming", "nonconforming", "not_applicable"];

const SERIES: &str = "qms.audit";
const CHANGED: &str = "{\"code\":\"qms.changed\",\"field\":\"version\"}";

const AUDIT_FIELDS: &str = "record::id(id) AS id, number, title, planned_on, state, \
     opened_by.email AS opened_by, <string> opened_at AS opened_at, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, version";

const QUESTION_FIELDS: &str = "record::id(id) AS id, clause, title, position";

const ANSWER_FIELDS: &str = "record::id(id) AS id, record::id(audit) AS audit, \
     record::id(question) AS question, question.clause AS clause, \
     question.title AS question_title, result, note, answered_by.email AS answered_by, \
     <string> answered_at AS answered_at";

const FINDING_FIELDS: &str = "record::id(id) AS id, record::id(audit) AS audit, title, \
     IF question = NONE THEN NONE ELSE record::id(question) END AS question, \
     IF question = NONE THEN NONE ELSE question.clause END AS clause, state, \
     opened_by.email AS opened_by, <string> opened_at AS opened_at, \
     IF resolved_at = NONE THEN NONE ELSE <string> resolved_at END AS resolved_at, \
     IF verified_at = NONE THEN NONE ELSE <string> verified_at END AS verified_at, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRow {
    pub id: String,
    pub clause: String,
    pub title: String,
    pub position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AuditRow {
    pub id: String,
    pub number: String,
    pub title: String,
    pub planned_on: String,
    pub state: String,
    pub opened_by: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AnswerRow {
    pub id: String,
    pub audit: String,
    pub question: String,
    pub clause: String,
    pub question_title: String,
    pub result: String,
    pub note: Option<String>,
    pub answered_by: String,
    pub answered_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct FindingRow {
    pub id: String,
    pub audit: String,
    pub title: String,
    pub question: Option<String>,
    pub clause: Option<String>,
    pub state: String,
    pub opened_by: String,
    pub opened_at: String,
    pub resolved_at: Option<String>,
    pub verified_at: Option<String>,
    pub closed_at: Option<String>,
    pub version: i64,
}

/// One finding, with which step can be taken next. The flags are read.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    #[serde(flatten)]
    pub row: FindingRow,
    pub can_resolve: bool,
    pub can_verify: bool,
    pub can_close: bool,
}

/// An audit with the answers and findings written on it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Audit {
    #[serde(flatten)]
    pub row: AuditRow,
    pub answers: Vec<AnswerRow>,
    pub findings: Vec<Finding>,
    /// Not closed.
    pub open: bool,
    /// Still planned, so it can be started.
    pub can_start: bool,
    /// In progress, so an answer or a finding can be written.
    pub underway: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bank {
    pub questions: Vec<QuestionRow>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAudit {
    pub title: String,
    pub planned_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewQuestion {
    pub clause: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionChange {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAnswer {
    pub id: String,
    pub version: i64,
    pub question: String,
    pub result: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewFinding {
    pub id: String,
    pub version: i64,
    pub title: String,
    #[serde(default)]
    pub question: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct OnlyId {
    id: String,
}

fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn title_of(text: &str, max: usize, field: &'static str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(AppError::new("qms.say_title").on_field(field));
    }
    Ok(text.to_string())
}

fn day(text: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("qms.bad_day").on_field("plannedOn"))
}

fn clause_of(text: &str) -> Result<String> {
    let text = text.trim();
    let mut chars = text.chars();
    let ok = text.chars().count() <= 40
        && chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-');
    if !ok {
        return Err(AppError::new("qms.bad_clause").on_field("clause"));
    }
    Ok(text.to_string())
}

fn duplicate(err: &AppError, index: &str) -> bool {
    err.code == "db.duplicate" && err.params.get("index").map(String::as_str) == Some(index)
}

fn stale(version: i64, read: i64) -> Result<()> {
    if version != read {
        return Err(AppError::conflict("qms.changed").on_field("version"));
    }
    Ok(())
}

fn seed_id(clause: &str) -> String {
    format!("c{}", clause.replace('.', "_"))
}

fn present(row: FindingRow) -> Finding {
    Finding {
        can_resolve: row.state == "open",
        can_verify: row.state == "resolved",
        can_close: row.state == "verified",
        row,
    }
}

/// The headings, once. A clause already there is left, including a title the
/// workspace has changed. Returns how many rows this call wrote.
pub async fn sow_bank(handle: &Handle) -> Result<usize> {
    let mut wrote = 0usize;
    for (index, (clause, title)) in BANK.iter().enumerate() {
        if clause_exists(handle, clause).await? {
            continue;
        }
        let created = handle
            .conn()
            .query(
                "CREATE type::record('audit_question', $id) SET \
                 clause = $clause, title = $title, position = $position",
            )
            .bind(("id", seed_id(clause)))
            .bind(("clause", (*clause).to_string()))
            .bind(("title", (*title).to_string()))
            .bind(("position", (index as i64) + 1))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from);
        if let Err(err) = created {
            if duplicate(&err, "audit_question_clause") {
                continue;
            }
            return Err(err);
        }
        wrote += 1;
    }
    Ok(wrote)
}

async fn clause_exists(handle: &Handle, clause: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id FROM audit_question \
             WHERE clause = $clause LIMIT 1",
        )
        .bind(("clause", clause.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<OnlyId> = response.take(0).map_err(AppError::from)?;
    Ok(found.is_some())
}

async fn numbered(ctx: &Ctx, day: &str) -> Result<String> {
    series::ensure(
        ctx.handle(),
        series::NewSeries {
            key: SERIES.into(),
            prefix: "AUD-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    let period = day[..4].to_owned();
    series::taking(SERIES, &period, "number")
}

/// The whole bank, in its order.
pub async fn questions(ctx: &Ctx) -> Result<Bank> {
    questions_matching(ctx, None).await
}

/// The bank, or the questions whose clause or title holds what was typed,
/// in any case: what a picker asks (the bank's own screen asks for all).
pub async fn questions_matching(ctx: &Ctx, query: Option<&str>) -> Result<Bank> {
    let query = query.map(str::trim).filter(|query| !query.is_empty());
    let body = match query {
        Some(_) => format!(
            "SELECT {QUESTION_FIELDS} FROM audit_question \
             WHERE fn::fold_key(clause) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(title) CONTAINS fn::fold_key($query) \
             ORDER BY position ASC, clause ASC"
        ),
        None => format!(
            "SELECT {QUESTION_FIELDS} FROM audit_question ORDER BY position ASC, clause ASC"
        ),
    };
    let mut response = ctx
        .handle()
        .conn()
        .query(body)
        .bind(("query", query.unwrap_or_default().to_string()))
        .await
        .map_err(AppError::from)?;
    let questions: Vec<QuestionRow> = response.take(0).map_err(AppError::from)?;
    Ok(Bank { questions })
}

async fn question(handle: &Handle, id: &str) -> Result<QuestionRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUESTION_FIELDS} FROM type::record('audit_question', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<QuestionRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("qms.no_such_question").on_field("id"))
}

pub async fn add_question(ctx: &Ctx, input: NewQuestion) -> Result<QuestionRow> {
    let clause = clause_of(&input.clause)?;
    let title = title_of(&input.title, 200, "title")?;
    if clause_exists(ctx.handle(), &clause).await? {
        return Err(AppError::conflict("qms.clause_kept").on_field("clause"));
    }
    let position = next_position(ctx.handle()).await?;
    let id = ids::new_id();
    let wrote = ctx
        .handle()
        .guarded(
            "CREATE type::record('audit_question', $id) SET \
             clause = $clause, title = $title, position = $position",
        )
        .bind("id", &id)
        .bind("clause", &clause)
        .bind("title", &title)
        .bind("position", position)
        .run()
        .await;
    if let Err(err) = wrote {
        if duplicate(&err, "audit_question_clause") {
            return Err(AppError::conflict("qms.clause_kept").on_field("clause"));
        }
        return Err(err);
    }
    question(ctx.handle(), &id).await
}

async fn next_position(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE position FROM audit_question ORDER BY position DESC LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let found: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(0) + 1)
}

pub async fn change_question(ctx: &Ctx, input: QuestionChange) -> Result<QuestionRow> {
    let title = title_of(&input.title, 200, "title")?;
    let id = input.id.trim();
    if id.is_empty() {
        return Err(AppError::not_found("qms.no_such_question").on_field("id"));
    }
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('audit_question', $id) SET title = $title \
             RETURN VALUE record::id(id));
             IF array::len($changed) = 0 { THROW '{\"code\":\"qms.no_such_question\",\"field\":\"id\"}' };",
        )
        .bind("id", id.to_string())
        .bind("title", &title)
        .run()
        .await?;
    question(ctx.handle(), id).await
}

async fn audit_row(handle: &Handle, id: &str) -> Result<AuditRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {AUDIT_FIELDS} FROM type::record('internal_audit', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<AuditRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("qms.no_such_audit").on_field("id"))
}

async fn answers_of(handle: &Handle, audit: &str) -> Result<Vec<AnswerRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ANSWER_FIELDS} FROM audit_answer \
             WHERE audit = type::record('internal_audit', $audit) ORDER BY question.position ASC"
        ))
        .bind(("audit", audit.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn findings_of(handle: &Handle, audit: &str) -> Result<Vec<Finding>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FINDING_FIELDS} FROM audit_finding \
             WHERE audit = type::record('internal_audit', $audit) ORDER BY id ASC"
        ))
        .bind(("audit", audit.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<FindingRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(present).collect())
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Audit> {
    let row = audit_row(ctx.handle(), id).await?;
    let answers = answers_of(ctx.handle(), &row.id).await?;
    let findings = findings_of(ctx.handle(), &row.id).await?;
    Ok(assemble(row, answers, findings))
}

fn assemble(row: AuditRow, answers: Vec<AnswerRow>, findings: Vec<Finding>) -> Audit {
    let open = row.state != "closed";
    let can_start = row.state == "planned";
    let underway = row.state == "in_progress";
    Audit {
        row,
        answers,
        findings,
        open,
        can_start,
        underway,
    }
}

/// One finding, for its own screen.
pub async fn get_finding(ctx: &Ctx, id: &str) -> Result<Finding> {
    finding(ctx.handle(), id).await
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<AuditRow>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut conditions: Vec<&str> = Vec::new();
    match tidy(filter.state).as_deref() {
        None => conditions.push("state != 'closed'"),
        Some("all") => {}
        Some("planned") => conditions.push("state = 'planned'"),
        Some("in_progress") => conditions.push("state = 'in_progress'"),
        Some("closed") => conditions.push("state = 'closed'"),
        Some(_) => return Err(AppError::new("qms.no_such_state").on_field("state")),
    }
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "internal_audit",
            fields: AUDIT_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &AuditRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn plan(ctx: &Ctx, input: NewAudit) -> Result<Audit> {
    let title = title_of(&input.title, 500, "title")?;
    let planned_on = day(&input.planned_on)?;
    let id = ids::new_id();
    let take = numbered(ctx, &planned_on).await?;
    let _one_at_a_time = series::hold(ctx.handle()).await;
    series::resume(ctx.handle(), SERIES, &planned_on[..4], async {
        ctx.handle()
            .conn()
            .query("SELECT VALUE number FROM internal_audit")
            .await?
            .check()
    })
    .await?;
    ctx.handle()
        .guarded(format!(
            "{take}
             CREATE type::record('internal_audit', $id) SET number = $number, title = $title,
                 planned_on = $planned, opened_by = type::record('app_user', $by);"
        ))
        .bind("id", &id)
        .bind("title", &title)
        .bind("planned", &planned_on)
        .bind("by", ctx.actor())
        .run()
        .await?;
    get(ctx, &id).await
}

async fn at_version(ctx: &Ctx, id: &str, version: i64) -> Result<Audit> {
    let found = get(ctx, id).await?;
    if !found.open {
        return Err(AppError::new("qms.audit_closed").on_field("state"));
    }
    stale(found.row.version, version)?;
    Ok(found)
}

pub async fn start(ctx: &Ctx, at: At) -> Result<Audit> {
    let found = at_version(ctx, &at.id, at.version).await?;
    if found.row.state != "planned" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('internal_audit', $id) SET state = 'in_progress',
                 version = version + 1
             WHERE version = $version AND state = 'planned' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn close(ctx: &Ctx, at: At) -> Result<Audit> {
    let found = at_version(ctx, &at.id, at.version).await?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('internal_audit', $id) SET state = 'closed',
                 closed_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn answer(ctx: &Ctx, input: NewAnswer) -> Result<Audit> {
    let found = at_version(ctx, &input.id, input.version).await?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    let asked = question(ctx.handle(), &input.question).await?;
    let result = input.result.trim();
    if !RESULTS.contains(&result) {
        return Err(AppError::new("qms.no_such_result").on_field("result"));
    }
    let note = match tidy(input.note) {
        Some(note) if note.chars().count() > 2000 => {
            return Err(AppError::new("qms.say_what").on_field("note"));
        }
        other => other,
    };
    let fresh = ids::new_id();
    ctx.handle()
        .guarded(format!(
            "LET $have = (SELECT VALUE record::id(id) FROM audit_answer
                 WHERE audit = type::record('internal_audit', $audit)
                 AND question = type::record('audit_question', $question) LIMIT 1);
             IF array::len($have) = 0 {{
                 CREATE type::record('audit_answer', $fresh) SET
                     audit = type::record('internal_audit', $audit),
                     question = type::record('audit_question', $question),
                     result = $result, note = $note ?? NONE,
                     answered_by = type::record('app_user', $by);
             }} ELSE {{
                 UPDATE type::record('audit_answer', $have[0]) SET
                     result = $result, note = $note ?? NONE,
                     answered_by = type::record('app_user', $by),
                     answered_at = time::now();
             }};
             LET $changed = (UPDATE type::record('internal_audit', $audit) SET version = version + 1
                 WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("audit", &found.row.id)
        .bind("question", &asked.id)
        .bind("fresh", &fresh)
        .bind("result", result.to_string())
        .bind("note", note)
        .bind("by", ctx.actor())
        .bind("version", input.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn add_finding(ctx: &Ctx, input: NewFinding) -> Result<Finding> {
    let found = at_version(ctx, &input.id, input.version).await?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    let title = title_of(&input.title, 500, "title")?;
    let linked = match tidy(input.question) {
        Some(id) => Some(question(ctx.handle(), &id).await?.id),
        None => None,
    };
    let id = ids::new_id();
    ctx.handle()
        .guarded(format!(
            "LET $linked = $question ?? NONE;
             CREATE type::record('audit_finding', $id) SET
                 audit = type::record('internal_audit', $audit), title = $title,
                 question = IF $linked = NONE THEN NONE
                     ELSE type::record('audit_question', $linked) END,
                 opened_by = type::record('app_user', $by);
             LET $changed = (UPDATE type::record('internal_audit', $audit) SET version = version + 1
                 WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &id)
        .bind("audit", &found.row.id)
        .bind("title", &title)
        .bind("question", linked)
        .bind("by", ctx.actor())
        .bind("version", input.version)
        .run()
        .await?;
    finding(ctx.handle(), &id).await
}

async fn finding(handle: &Handle, id: &str) -> Result<Finding> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FINDING_FIELDS} FROM type::record('audit_finding', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<FindingRow> = response.take(0).map_err(AppError::from)?;
    found
        .map(present)
        .ok_or_else(|| AppError::not_found("qms.no_such_finding").on_field("id"))
}

enum Step {
    Resolve,
    Verify,
    Close,
}

impl Step {
    fn from(&self) -> &'static str {
        match self {
            Step::Resolve => "open",
            Step::Verify => "resolved",
            Step::Close => "verified",
        }
    }

    fn to(&self) -> &'static str {
        match self {
            Step::Resolve => "resolved",
            Step::Verify => "verified",
            Step::Close => "closed",
        }
    }

    fn stamp(&self) -> &'static str {
        match self {
            Step::Resolve => "resolved_at",
            Step::Verify => "verified_at",
            Step::Close => "closed_at",
        }
    }
}

async fn step(ctx: &Ctx, at: At, step: Step) -> Result<Finding> {
    let found = finding(ctx.handle(), &at.id).await?;
    if found.row.state == "closed" {
        return Err(AppError::new("qms.finding_closed").on_field("state"));
    }
    stale(found.row.version, at.version)?;
    if found.row.state != step.from() {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    let stamp = step.stamp();
    let to = step.to();
    let from = step.from();
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('audit_finding', $id) SET state = $to,
                 {stamp} = time::now(), version = version + 1
             WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{CHANGED}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("to", to.to_string())
        .bind("from", from.to_string())
        .bind("version", at.version)
        .run()
        .await?;
    finding(ctx.handle(), &found.row.id).await
}

pub async fn resolve(ctx: &Ctx, at: At) -> Result<Finding> {
    step(ctx, at, Step::Resolve).await
}

pub async fn verify(ctx: &Ctx, at: At) -> Result<Finding> {
    step(ctx, at, Step::Verify).await
}

pub async fn close_finding(ctx: &Ctx, at: At) -> Result<Finding> {
    step(ctx, at, Step::Close).await
}
