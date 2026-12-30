//! Recruitment depth (spec 178, C46): interviewers on an opening, an interview
//! on the calendar, one rating from each interviewer, a source, tags, a degree,
//! the expected and offered salary in whole minor currency units, and the talent pool of
//! refused applicants who consented to be kept.

use chrono::{DateTime, Utc};
use xlarge_platform::clock::LocalDay;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::tidy;

use crate::actions::{self, PERSONAL};
use crate::hiring::{self, APPLICANT_FIELDS};
use crate::model::{
    ApplicantRow, ApplicantShown, ApplicantTags, CatalogueRow, Interview, Interviewers,
    NewCatalogue, NewInterview, NewRating, Particulars, Rating, SetInterviewers,
};

const ROW: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, archived, version";
const STALE: &str = "{\"code\":\"recruitment.stale\",\"field\":\"version\"}";

#[derive(Clone, Copy)]
enum Kind {
    Source,
    Tag,
    Degree,
}

impl Kind {
    fn table(self) -> &'static str {
        match self {
            Self::Source => "applicant_source",
            Self::Tag => "applicant_tag",
            Self::Degree => "applicant_degree",
        }
    }

    fn missing(self) -> &'static str {
        match self {
            Self::Source => "recruitment.no_such_source",
            Self::Tag => "recruitment.no_such_tag",
            Self::Degree => "recruitment.no_such_degree",
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Tag => "tags",
            Self::Degree => "degree",
        }
    }
}

fn catalogue_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        Err(AppError::new("recruitment.catalogue_name").on_field("name"))
    } else {
        Ok(name.to_string())
    }
}

fn mapped(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code != "db.duplicate" {
        return mapped;
    }
    match mapped.params.get("index").map(String::as_str) {
        Some("applicant_source_name" | "applicant_tag_name" | "applicant_degree_name") => {
            AppError::conflict("recruitment.catalogue_taken").on_field("name")
        }
        Some("interview_rating_once") => {
            AppError::conflict("recruitment.rated_already").on_field("employee")
        }
        _ => mapped,
    }
}

fn bare(id: &str, table: &str) -> String {
    id.trim()
        .trim_start_matches(&format!("{table}:"))
        .to_string()
}

fn kurus(value: Option<i64>, field: &str) -> Result<Option<i64>> {
    if value.is_some_and(|amount| amount < 0) {
        return Err(AppError::new("recruitment.bad_pay").on_field(field));
    }
    Ok(value)
}

async fn names(handle: &Handle, kind: Kind, page: &Page) -> Result<Vec<CatalogueRow>> {
    // The table is written out three times. A name filled in later is invisible
    // to the boundary scan, which then cannot tell the table is this module's.
    let (open, companies) = company::bound(handle);
    let searched = if page.searched().is_some() {
        "AND fn::fold_key(name) CONTAINS fn::fold_key($query)"
    } else {
        ""
    };
    let scoped = handle.company_read();
    let mut asked = match kind {
        Kind::Source => scoped.conn().query(format!(
            "SELECT {ROW} FROM applicant_source WHERE archived = false {READ_AND} {searched} ORDER BY name"
        )),
        Kind::Tag => scoped.conn().query(format!(
            "SELECT {ROW} FROM applicant_tag WHERE archived = false {READ_AND} {searched} ORDER BY name"
        )),
        Kind::Degree => scoped.conn().query(format!(
            "SELECT {ROW} FROM applicant_degree WHERE archived = false {READ_AND} {searched} ORDER BY name"
        )),
    }
    .bind(("xl_open", open))
    .bind(("xl_companies", companies));
    for bind in page.query_binds() {
        asked = asked.bind(bind);
    }
    let mut response = asked.await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn add_name(handle: &Handle, kind: Kind, input: NewCatalogue) -> Result<CatalogueRow> {
    let name = catalogue_name(&input.name)?;
    let id = ids::new_id();
    let company_id = company::write_company(handle, None)?;
    let mut response = match kind {
        Kind::Source => handle
            .conn()
            .query(format!(
                "CREATE type::record('applicant_source', $id) SET company = type::record('company', $company), name = $name RETURN {ROW}"
            ))
            .bind(("id", id))
            .bind(("company", company_id))
            .bind(("name", name))
            .await
            .map_err(mapped)?,
        Kind::Tag => handle
            .conn()
            .query(format!(
                "CREATE type::record('applicant_tag', $id) SET company = type::record('company', $company), name = $name RETURN {ROW}"
            ))
            .bind(("id", id))
            .bind(("company", company_id))
            .bind(("name", name))
            .await
            .map_err(mapped)?,
        Kind::Degree => handle
            .conn()
            .query(format!(
                "CREATE type::record('applicant_degree', $id) SET company = type::record('company', $company), name = $name RETURN {ROW}"
            ))
            .bind(("id", id))
            .bind(("company", company_id))
            .bind(("name", name))
            .await
            .map_err(mapped)?,
    };
    let row: Option<CatalogueRow> = response.take(0).map_err(mapped)?;
    row.ok_or_else(|| AppError::internal("recruitment.not_created"))
}

async fn one(handle: &Handle, kind: Kind, id: &str) -> Result<CatalogueRow> {
    let id = id.to_string();
    let (open, companies) = company::bound(handle);
    let mut response = match kind {
        Kind::Source => handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {ROW} FROM type::record('applicant_source', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?,
        Kind::Tag => handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {ROW} FROM type::record('applicant_tag', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?,
        Kind::Degree => handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {ROW} FROM type::record('applicant_degree', $id) WHERE {READ_IN}"
            ))
            .bind(("id", id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?,
    };
    let row: Option<CatalogueRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found(kind.missing()).on_field(kind.field()))
}

async fn live(handle: &Handle, kind: Kind, id: &str, company_id: &str) -> Result<String> {
    let id = bare(id, kind.table());
    if id.is_empty() {
        return Err(AppError::not_found(kind.missing()).on_field(kind.field()));
    }
    let row = one(handle, kind, &id).await?;
    if row.company != company_id {
        return Err(AppError::not_found(kind.missing()).on_field(kind.field()));
    }
    if row.archived {
        return Err(AppError::new("recruitment.catalogue_archived").on_field(kind.field()));
    }
    Ok(row.id)
}

async fn live_many(
    handle: &Handle,
    kind: Kind,
    ids: &[String],
    company_id: &str,
) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for id in ids {
        let id = live(handle, kind, id, company_id).await?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

fn labelled(mut row: ApplicantRow) -> ApplicantRow {
    row.stage_label = hiring::label(&row.stage, row.stage_name.as_deref());
    row.survey_stage_label = row
        .survey_stage
        .as_deref()
        .map(|stage| hiring::label(stage, row.survey_stage_name.as_deref()))
        .unwrap_or_default();
    row
}

/// The people who interview for an opening, by employee id.
pub async fn interviewers(handle: &Handle, opening: &str) -> Result<Vec<String>> {
    let opening = bare(opening, "job_opening");
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(employee) FROM job_interviewer
                 WHERE opening = type::record('job_opening', $opening) {READ_AND} ORDER BY employee"
        ))
        .bind(("opening", opening))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Replace the interviewers of an opening. The version is the one read.
pub async fn set_interviewers(ctx: &Ctx, input: SetInterviewers) -> Result<Interviewers> {
    let id = bare(&input.id, "job_opening");
    let shown = hiring::opening(ctx, &id, None).await?;
    ctx.remember(&shown);
    if shown.row.version != input.version {
        return Err(hiring_stale(&id));
    }
    company::write_company(ctx.handle(), Some(&shown.row.company))?;
    let mut people = Vec::new();
    for employee in &input.interviewers {
        let employee = bare(employee, "employees");
        if employee.is_empty() || people.contains(&employee) {
            continue;
        }
        if xlarge_module_employees::published::card(ctx.handle(), &employee)
            .await?
            .is_none()
        {
            return Err(AppError::not_found("recruitment.no_such_interviewer")
                .with("id", &employee)
                .on_field("interviewers"));
        }
        people.push(employee);
    }
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('job_opening', $id) SET version = version + 1
                 WHERE version = $version AND company = type::record('company', $company)
                 RETURN AFTER);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             DELETE job_interviewer WHERE opening = type::record('job_opening', $id)
                 AND company = type::record('company', $company);
             FOR $who IN $people {{
                 CREATE job_interviewer SET company = type::record('company', $company),
                     opening = type::record('job_opening', $id),
                     employee = type::record('employees', $who);
             }};"
        ))
        .bind("id", id.clone())
        .bind("company", shown.row.company.clone())
        .bind("version", input.version)
        .bind("people", people)
        .run()
        .await?;
    let shown = hiring::opening(ctx, &id, None).await?;
    Ok(Interviewers {
        interviewers: interviewers(ctx.handle(), &id).await?,
        version: shown.row.version,
        id,
    })
}

fn hiring_stale(id: &str) -> AppError {
    AppError::new("recruitment.stale")
        .with("id", id)
        .on_field("version")
}

fn when(text: &str, field: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text.trim())
        .map(|at| at.with_timezone(&Utc))
        .map_err(|_| AppError::new("recruitment.bad_when").on_field(field))
}

/// Arrange an interview. Its calendar day is the day it starts, where the
/// workspace is.
pub async fn add_interview(ctx: &Ctx, input: NewInterview) -> Result<Interview> {
    let applicant = bare(&input.applicant, "applicant");
    let shown = hiring::applicant(ctx, &applicant).await?;
    company::write_company(ctx.handle(), Some(&shown.row.company))?;
    if shown.row.erased {
        return Err(AppError::new("recruitment.applicant_erased").on_field("applicant"));
    }
    let starts = when(&input.starts, "starts")?;
    let ends = when(&input.ends, "ends")?;
    if ends <= starts {
        return Err(AppError::new("recruitment.interview_span").on_field("ends"));
    }
    let note = tidy(input.note);
    if note
        .as_deref()
        .is_some_and(|note| note.chars().count() > 2000)
    {
        return Err(AppError::new("recruitment.interview_note").on_field("note"));
    }
    let day = LocalDay::of(starts, ctx.timezone())
        .date
        .format("%Y-%m-%d")
        .to_string();
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('interview', $id) SET
                 company = type::record('company', $company),
                 applicant = type::record('applicant', $applicant),
                 opening = type::record('job_opening', $opening),
                 day = $day, starts_at = type::datetime($starts), ends_at = type::datetime($ends),
                 note = $note ?? NONE;",
        )
        .bind("id", &id)
        .bind("company", &shown.row.company)
        .bind("applicant", &applicant)
        .bind("opening", &shown.row.opening)
        .bind("day", &day)
        .bind("starts", starts.to_rfc3339())
        .bind("ends", ends.to_rfc3339())
        .bind("note", note)
        .run()
        .await?;
    interview(ctx.handle(), &id).await
}

async fn interview(handle: &Handle, id: &str) -> Result<Interview> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(applicant) AS applicant,
                    record::id(opening) AS opening, day, starts_at, ends_at, note, version
                 FROM type::record('interview', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Interview> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("recruitment.no_such_interview").on_field("interview"))
}

/// The interviews between two days, for the month (spec 111). Each opens the
/// applicant. The title is their name, so this is for those who recruit.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, day, starts_at AS start, ends_at AS end,
                    applicant.name AS title, 'screen:recruitment.applicant' AS screen,
                    'info' AS tone
                 FROM interview
                 WHERE day >= $from AND day <= $to {READ_AND}
                 ORDER BY starts_at"
        ))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

/// The ratings already given for one interview.
pub async fn ratings(handle: &Handle, interview: &str) -> Result<Vec<Rating>> {
    let interview = bare(interview, "interview");
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(interview) AS interview,
                    record::id(employee) AS employee, rating, note, version
                 FROM interview_rating WHERE interview = type::record('interview', $interview)
                 {READ_AND} ORDER BY employee"
        ))
        .bind(("interview", interview))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One interviewer rates one interview once, from 1 to 5. Somebody who does
/// not interview for that opening cannot.
pub async fn rate(ctx: &Ctx, input: NewRating) -> Result<Rating> {
    if !(1..=5).contains(&input.rating) {
        return Err(AppError::new("recruitment.bad_rating").on_field("rating"));
    }
    let note = tidy(input.note);
    if note
        .as_deref()
        .is_some_and(|note| note.chars().count() > 1000)
    {
        return Err(AppError::new("recruitment.interview_note").on_field("note"));
    }
    let interview_id = bare(&input.interview, "interview");
    let employee = bare(&input.employee, "employees");
    let row = interview(ctx.handle(), &interview_id).await?;
    let applicant = hiring::applicant_row(ctx.handle(), &row.applicant).await?;
    company::write_company(ctx.handle(), Some(&applicant.company))?;
    let people = interviewers(ctx.handle(), &row.opening).await?;
    if !people.iter().any(|one| one == &employee) {
        return Err(AppError::new("recruitment.not_an_interviewer").on_field("employee"));
    }
    let already = ratings(ctx.handle(), &interview_id).await?;
    if already.iter().any(|one| one.employee == employee) {
        return Err(AppError::conflict("recruitment.rated_already").on_field("employee"));
    }
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('interview_rating', $id) SET
                 company = type::record('company', $company),
                 interview = type::record('interview', $interview),
                 employee = type::record('employees', $employee),
                 rating = $rating, note = $note ?? NONE;",
        )
        .bind("id", &id)
        .bind("company", &applicant.company)
        .bind("interview", &interview_id)
        .bind("employee", &employee)
        .bind("rating", input.rating)
        .bind("note", note)
        .run()
        .await?;
    let found = ratings(ctx.handle(), &interview_id).await?;
    found
        .into_iter()
        .find(|one| one.id == id)
        .ok_or_else(|| AppError::internal("recruitment.not_created"))
}

/// Replace the tags on an applicant. The same tag is kept once.
pub async fn set_tags(ctx: &Ctx, input: ApplicantTags) -> Result<ApplicantShown> {
    let id = bare(&input.id, "applicant");
    let shown = hiring::applicant(ctx, &id).await?;
    ctx.remember(&shown);
    company::write_company(ctx.handle(), Some(&shown.row.company))?;
    if shown.row.erased {
        return Err(AppError::new("recruitment.applicant_erased").on_field("id"));
    }
    if shown.row.version != input.version {
        return Err(hiring_stale(&id));
    }
    let tags = live_many(ctx.handle(), Kind::Tag, &input.tags, &shown.row.company).await?;
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('applicant', $id) SET version = version + 1
                 WHERE version = $version AND erased = false RETURN AFTER);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             DELETE applicant_tag_link WHERE applicant = type::record('applicant', $id)
                 AND company = type::record('company', $company);
             FOR $tag IN $tags {{
                 CREATE applicant_tag_link SET company = type::record('company', $company),
                     applicant = type::record('applicant', $id),
                     tag = type::record('applicant_tag', $tag);
             }};"
        ))
        .bind("id", id.clone())
        .bind("company", shown.row.company.clone())
        .bind("version", input.version)
        .bind("tags", tags)
        .run()
        .await?;
    hiring::applicant(ctx, &id).await
}

/// Set the source, the degree and the two salaries, at the version read.
pub async fn set_particulars(ctx: &Ctx, input: Particulars) -> Result<ApplicantShown> {
    let id = bare(&input.id, "applicant");
    let shown = hiring::applicant(ctx, &id).await?;
    ctx.remember(&shown);
    company::write_company(ctx.handle(), Some(&shown.row.company))?;
    if shown.row.erased {
        return Err(AppError::new("recruitment.applicant_erased").on_field("id"));
    }
    if shown.row.version != input.version {
        return Err(hiring_stale(&id));
    }
    let expected = kurus(input.expected_kurus, "expectedKurus")?;
    let offered = kurus(input.offered_kurus, "offeredKurus")?;
    let source = match tidy(input.source) {
        Some(source) => Some(live(ctx.handle(), Kind::Source, &source, &shown.row.company).await?),
        None => None,
    };
    let degree = match tidy(input.degree) {
        Some(degree) => Some(live(ctx.handle(), Kind::Degree, &degree, &shown.row.company).await?),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('applicant', $id) SET
                 source = IF $source = NONE THEN NONE ELSE type::record('applicant_source', $source) END,
                 degree = IF $degree = NONE THEN NONE ELSE type::record('applicant_degree', $degree) END,
                 expected_kurus = $expected, offered_kurus = $offered, version = version + 1
                 WHERE version = $version AND erased = false RETURN AFTER);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", id.clone())
        .bind("version", input.version)
        .bind("source", source)
        .bind("degree", degree)
        .bind("expected", expected)
        .bind("offered", offered)
        .run()
        .await?;
    hiring::applicant(ctx, &id).await
}

/// Refused applicants who consented to be kept, and have not withdrawn.
/// This is the talent pool: the sweep leaves them until they withdraw.
/// One page at a time, by name, so a long pool is not read whole.
pub async fn pool(ctx: &Ctx, page: &Page) -> Result<Listing<ApplicantRow>> {
    let mut filter = vec![
        "erased = false",
        "rejected_on != NONE",
        "pool_consent_on != NONE",
        "pool_withdrawn_on = NONE",
        READ_IN,
    ];
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(name) CONTAINS fn::fold_key($query)
              OR fn::fold_key(opening.title) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "applicant",
            fields: APPLICANT_FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &ApplicantRow| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing.rows.into_iter().map(labelled).collect(),
        next_cursor: listing.next_cursor,
    })
}

/// Add a source to the catalogue.
pub async fn add_source(handle: &Handle, input: NewCatalogue) -> Result<CatalogueRow> {
    add_name(handle, Kind::Source, input).await
}

/// Add a tag to the catalogue.
pub async fn add_tag(handle: &Handle, input: NewCatalogue) -> Result<CatalogueRow> {
    add_name(handle, Kind::Tag, input).await
}

/// Add a degree to the catalogue.
pub async fn add_degree(handle: &Handle, input: NewCatalogue) -> Result<CatalogueRow> {
    add_name(handle, Kind::Degree, input).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "recruitment.set_interviewers",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the people who interview for an opening, replacing the ones it had",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetInterviewers = xlarge_platform::wire::read(input)?;
                    actions::out(&set_interviewers(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.add_interview",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Arrange an interview, which lands on the calendar on the day it starts",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewInterview = xlarge_platform::wire::read(input)?;
                    actions::out(&add_interview(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.calendar",
            permission: "recruitment.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The interviews between two days, for the month",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(
                    async move { calendar(&ctx, xlarge_platform::calendar::range(input)?).await },
                )
            },
        },
        ActionDef {
            name: "recruitment.rate",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record one interviewer's rating of an interview, from 1 to 5, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRating = xlarge_platform::wire::read(input)?;
                    actions::out(&rate(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.sources",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The catalogue of sources an applicant can be recorded under",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let rows = names(ctx.handle(), Kind::Source, &page).await?;
                    actions::out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "recruitment.add_source",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a source to the catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCatalogue = xlarge_platform::wire::read(input)?;
                    actions::out(&add_source(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.tags",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tags an applicant can carry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let rows = names(ctx.handle(), Kind::Tag, &page).await?;
                    actions::out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "recruitment.add_tag",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a tag to the catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCatalogue = xlarge_platform::wire::read(input)?;
                    actions::out(&add_tag(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.set_tags",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the tags one applicant carries, replacing the ones they had",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplicantTags = xlarge_platform::wire::read(input)?;
                    actions::out(&set_tags(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.degrees",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The degrees an applicant can hold",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let rows = names(ctx.handle(), Kind::Degree, &page).await?;
                    actions::out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "recruitment.add_degree",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a degree to the catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCatalogue = xlarge_platform::wire::read(input)?;
                    actions::out(&add_degree(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.set_particulars",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set an applicant's source, degree and expected and offered salary in whole minor currency units",
            personal: &["expected_kurus", "offered_kurus"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Particulars = xlarge_platform::wire::read(input)?;
                    actions::out(&set_particulars(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.pool",
            permission: "recruitment.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Refused applicants who consented to be kept for a later opening",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = if input.is_null() {
                        Page::default()
                    } else {
                        xlarge_platform::wire::read(input)?
                    };
                    actions::out(&pool(&ctx, &page).await?)
                })
            },
        },
    ]
}
