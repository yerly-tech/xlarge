use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::approval::Standing;
use crate::company;
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::page::Page;

use super::load::{finish, let_go};
use super::reading::parse_with;
use super::value::{resolve, row_input};
use super::{registry, target};

// ─────────────────────────────── the job ─────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Starting {
    /// The attachment that holds the file.
    #[serde(default)]
    pub file: Option<String>,
    /// Or the rows themselves, pasted from a spreadsheet (spec 010): read the
    /// way a file with the same text would be, when no file is chosen.
    #[serde(default)]
    pub rows: Option<String>,
    /// A workbook's sheet to read, by name: the first when none is named.
    #[serde(default)]
    pub sheet: Option<String>,
    /// The action a row is saved through: `partners.create`.
    pub action: String,
    /// Header → field, for a header nothing else recognises.
    #[serde(default)]
    pub mapping: Option<BTreeMap<String, String>>,
    /// Hand back a file of the rows that did not go in, each with its
    /// reason, when the job is over (spec 133).
    #[serde(default)]
    pub partial: Option<bool>,
    /// The language of that file's reasons.
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Continuing {
    pub id: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ById {
    pub id: String,
}

/// Paging, and optionally one job's rows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asking {
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub query: Option<String>,
}

impl Asking {
    pub(super) fn page(&self) -> Page {
        Page {
            cursor: self.cursor.clone(),
            limit: self.limit,
            query: self.query.clone(),
        }
    }
}

/// A job as a list shows it. The counts are worked out when it is read,
/// never stored (contract rule 3).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub action: String,
    pub file_name: String,
    pub encoding: String,
    /// The workbook sheet that was read, when one was named.
    pub sheet: Option<String>,
    pub started_by: String,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub cancelled: bool,
    /// Waiting, sent included: what a step would still send or settle.
    pub waiting: i64,
    pub done: i64,
    pub failed: i64,
    pub unknown: i64,
    /// Sent, and asked for an approval instead of being made: nothing is
    /// stored until somebody decides, and the row is not sent again. Counted
    /// as done or refused once they have.
    pub awaiting_approval: i64,
    pub dropped: i64,
    /// The file's columns that fed no field, said where the job is listed: a
    /// column nobody read is a value nobody loaded.
    pub ignored_columns: String,
    /// The file of the rows that did not go in, with their reasons, once the
    /// job is over, when it was asked for (spec 133).
    pub rejected_file: Option<String>,
}

/// A job's own row, before its counts.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct JobRow {
    pub id: String,
    pub action: String,
    pub file_name: String,
    pub encoding: String,
    pub sheet: Option<String>,
    pub started_by: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub cancelled: bool,
    pub ignored_columns: String,
    pub rejected_file: Option<String>,
}

/// Whether this request may see a job: it may read every company the job
/// loads into. [`company::READ_IN`] for a row of several companies, on the same
/// binds ([`seen_binds`]).
///
/// A job keeps the companies its start resolved, none for shared records. A
/// job from before that names them in its claim while it still holds one
/// (`action:checksum:company`): that company. Any other job from before is
/// every company's when its action is not a shared one, so only somebody who
/// may read them all sees it. Cancel and finish save the company from a
/// single-company claim before they release it.
pub(super) const SEEN: &str = "($xl_open = true OR array::len(array::complement(\
     companies ?? (IF claim != NONE AND array::len(string::split(claim, ':')) = 3 \
         THEN [array::last(string::split(claim, ':'))] \
         ELSE (IF action IN $xl_shared THEN [] ELSE $xl_every END) END), \
     $xl_companies)) = 0)";

/// The binds [`SEEN`] reads: the request's companies as [`company::bound`]
/// says them, the actions whose records belong to no company, and every
/// company of the workspace.
pub(super) async fn seen_binds(handle: &Handle) -> Result<Vec<(&'static str, serde_json::Value)>> {
    let mut binds = vec![];
    company::extend_binds(handle, &mut binds);
    let (open, _) = company::bound(handle);
    let (shared, every) = if open {
        (vec![], vec![])
    } else {
        (shared_actions()?, crate::identity::companies(handle).await?)
    };
    binds.push(("xl_shared", serde_json::json!(shared)));
    binds.push(("xl_every", serde_json::json!(every)));
    Ok(binds)
}

/// The forms whose records belong to no company: a partner, a product.
fn shared_actions() -> Result<Vec<String>> {
    let mut shared = vec![];
    for target in (super::build()?.targets)()? {
        if !loads_into_a_company(&target.action)? {
            shared.push(target.action);
        }
    }
    Ok(shared)
}

/// Whether what this action writes belongs to one company: a statement line.
fn loads_into_a_company(action: &str) -> Result<bool> {
    Ok(registry()?
        .subject_of(action)
        .is_some_and(|subject| company::places(subject.kind)))
}

/// Whether this request may see the job: an id it may not is one that is not
/// there.
pub(super) async fn sees(handle: &Handle, id: &str) -> Result<bool> {
    let mut query = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM type::record('import_job', $id) WHERE {SEEN}"
        ))
        .bind(("id", id.to_string()));
    for bind in seen_binds(handle).await? {
        query = query.bind(bind);
    }
    let mut response = query.await.map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// The same file through the same form, refused. The job that holds it is
/// named only to somebody who may see that job: to anybody else its id is
/// another company's.
async fn already_loaded(handle: &Handle, holder: &str) -> Result<AppError> {
    let refused = AppError::conflict("imports.already_loaded").on_field("file");
    Ok(if sees(handle, holder).await? {
        refused.with("job", holder)
    } else {
        refused
    })
}

// A shared job can be visible outside the source company. The refused
// rows still contain the original cells, so apply the attachment's company
// check (company::READ_IN) before offering its file.
pub(super) const JOB_FIELDS: &str = "record::id(id) AS id, action, file_name, encoding, sheet, \
     started_by.email AS started_by, created_at, cancelled, \
     array::join(ignored ?? [], ', ') AS ignored_columns, \
     IF rejected != NONE AND ($xl_open = true OR \
         record::id(rejected.company ?? type::record('company', 'the')) IN $xl_companies) \
     THEN record::id(rejected) ELSE NONE END AS rejected_file";

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Tally {
    job: String,
    state: String,
    n: i64,
}

/// The counts of these jobs' rows by state, in one query rather than one per
/// job: a correlated sub-select is not something this database does per row
/// (the inbox in `approval.rs` measured it).
pub(super) async fn counted(handle: &Handle, rows: Vec<JobRow>) -> Result<Vec<Job>> {
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let tallies: Vec<Tally> = handle
        .conn()
        .query(
            "SELECT record::id(job) AS job, state, count() AS n FROM import_row
             WHERE record::id(job) IN $jobs
             GROUP BY job, state",
        )
        .bind(("jobs", ids))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let asked = asked_for(
        handle,
        &rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut job = Job {
                id: row.id,
                action: row.action,
                file_name: row.file_name,
                encoding: row.encoding,
                sheet: row.sheet,
                started_by: row.started_by,
                created_at: Some(row.created_at),
                cancelled: row.cancelled,
                ignored_columns: row.ignored_columns,
                rejected_file: row.rejected_file,
                ..Job::default()
            };
            for tally in tallies.iter().filter(|t| t.job == job.id) {
                match tally.state.as_str() {
                    "waiting" | "sent" => job.waiting += tally.n,
                    "done" => job.done += tally.n,
                    "failed" => job.failed += tally.n,
                    "unknown" => job.unknown += tally.n,
                    _ => job.dropped += tally.n,
                }
            }
            for (_, _, standing) in asked.iter().filter(|(of, ..)| *of == job.id) {
                job.unknown -= 1;
                match standing {
                    Standing::Waiting => job.awaiting_approval += 1,
                    Standing::Done(_) => job.done += 1,
                    Standing::Refused => job.failed += 1,
                    Standing::Unknown => job.unknown += 1,
                }
            }
            // The file is made once nothing waits. While something still waits
            // for this reader, it is in another company and the file says what
            // became of it there.
            if job.awaiting_approval > 0 {
                job.rejected_file = None;
            }
            job
        })
        .collect())
}

/// The code of a row whose write asked for an approval. The schema lets a row
/// that was sent end as done, failed or unknown, and it is not known yet
/// whether this one goes in: it is kept `unknown` under this code, with the
/// request in `field`, and what became of it is read from the request.
pub(super) const WAITS_APPROVAL: &str = "imports.waits_approval";
/// The approval was refused, or the write was when it ran.
pub(super) const NOT_APPROVED: &str = "imports.not_approved";
/// Nobody knows whether the row went in, before an approval or after one.
pub(super) const NOT_CONFIRMED: &str = "imports.not_confirmed";

/// The rows of these jobs that asked for an approval: the job, the row's
/// number and where its request stands. One this reader may not see waits.
pub(super) async fn asked_for(
    handle: &Handle,
    jobs: &[String],
) -> Result<Vec<(String, i64, Standing)>> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Asked {
        job: String,
        n: i64,
        field: Option<String>,
    }
    let rows: Vec<Asked> = handle
        .conn()
        .query(
            "SELECT record::id(job) AS job, n, field FROM import_row
             WHERE record::id(job) IN $jobs AND state = 'unknown' AND code = $code",
        )
        .bind(("jobs", jobs.to_vec()))
        .bind(("code", WAITS_APPROVAL))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let requests: Vec<String> = rows
        .iter()
        .map(|row| row.field.clone().unwrap_or_default())
        .collect();
    let standings = crate::approval::standings(handle, &requests).await?;
    Ok(rows
        .into_iter()
        .zip(standings)
        .map(|(row, standing)| (row.job, row.n, standing.unwrap_or(Standing::Waiting)))
        .collect())
}

/// One row that did not go in, and why.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub id: String,
    pub job: String,
    pub n: i64,
    pub state: String,
    pub code: Option<String>,
    pub field: Option<String>,
    /// The box it was about, as the form labels it: a dictionary code.
    #[serde(default)]
    pub field_label: Option<String>,
}

/// A row's id as text: its job and its number, which together are its key.
pub(super) const PROBLEM_FIELDS: &str = "record::id(job) + ':' + <string>n AS id, \
     record::id(job) AS job, n, state, code, field, \
     field_label ?? field AS field_label";

/// A statement line belongs to the company of its account. The current
/// company alone cannot tell us where a person in several may write rows.
/// The job keeps these: who may read every one of them sees it.
async fn claim_companies(handle: &Handle, action: &str) -> Result<Vec<String>> {
    if !loads_into_a_company(action)? {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    if open {
        return crate::identity::companies(handle).await;
    }
    if companies.is_empty() {
        company::write_company(handle, None)?;
    }
    Ok(companies)
}

/// The check: read the file, match its columns, and write the job with every
/// row waiting or failed. Nothing is written for the target.
pub async fn start(ctx: &Ctx, input: Starting) -> Result<serde_json::Value> {
    let target = target(&input.action)?;
    // The target's own refusal, before anything is read or written: a person
    // who may not make a partner may not load a file of them.
    registry()?.authorize(ctx, &target.action)?;
    let handle = ctx.handle();
    let companies = claim_companies(handle, &target.action).await?;
    let chosen = input
        .file
        .as_deref()
        .map(str::trim)
        .filter(|file| !file.is_empty());
    let pasted = input
        .rows
        .as_deref()
        .map(str::trim)
        .filter(|rows| !rows.is_empty());
    let file_id = match (chosen, pasted) {
        // A file chosen is the file read. The rows are pasted on a screen of
        // their own, which sends no file.
        (Some(file), _) => file.to_string(),
        // Pasted rows are a file nobody saved. Kept as one, and thrown away
        // with the job, so they are read, checked, claimed and loaded exactly
        // as the same text in a file would be — and the same rows pasted twice
        // are refused as the same file chosen twice is.
        (None, Some(rows)) => {
            crate::files::attach(
                handle,
                ctx.files(),
                ctx.tenant(),
                &ctx.principal().user,
                crate::files::NewAttachment {
                    name: &format!("pasted-{}.tsv", ctx.now().format("%Y%m%d-%H%M%S")),
                    content_type: "text/tab-separated-values",
                    bytes: format!("{rows}\n").into_bytes(),
                    about: None,
                    retention: crate::files::Retention::Scratch,
                },
            )
            .await?
            .id
        }
        (None, None) => return Err(AppError::new("field.required").on_field("file")),
    };
    let (file, bytes) = crate::files::read(handle, ctx.files(), &file_id)
        .await
        .map_err(|err| {
            if err.code == "files.not_found" {
                err.on_field("file")
            } else {
                err
            }
        })?;
    // A file kept by law is a record, not working material. The import removes
    // its file when the job ends, so it will not take one it may not remove.
    if file.retention == crate::files::Retention::Regulated.as_str() {
        return Err(AppError::new("imports.file_kept_by_law").on_field("file"));
    }
    // Shared records, multi-company loads and legacy jobs hold the file
    // everywhere. A single company also checks that unsuffixed claim.
    let everywhere = format!("{}:{}", target.action, file.checksum);
    let mut held = vec![everywhere.clone()];
    held.extend(
        companies
            .iter()
            .map(|company| format!("{everywhere}:{company}")),
    );
    let claim = match companies.as_slice() {
        [only] => format!("{everywhere}:{only}"),
        _ => everywhere,
    };
    // Avoid parsing an entire file again for an ordinary duplicate.
    let already: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM import_job WHERE claim IN $held ORDER BY id LIMIT 1",
        )
        .bind(("held", held.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if let Some(holder) = already.into_iter().next() {
        // Decisions may have settled since the last load. A refused row
        // still says unknown on disk. Follow its whole approval chain first.
        if !sees(handle, &holder).await? {
            return Err(already_loaded(handle, &holder).await?);
        }
        let previous = job(handle, &holder).await?;
        // Given up or not: a load every row of which was refused or withdrawn
        // made nothing, whichever came first.
        if previous.waiting + previous.done + previous.unknown + previous.awaiting_approval > 0
            || previous.failed == 0
        {
            return Err(already_loaded(handle, &holder).await?);
        }
        let_go(ctx, &holder, Some(&file.id)).await?;
        // A non-partial load may already have removed the original file.
        handle
            .guarded(
                "UPDATE type::record('import_job', $holder) SET claim = NONE
            WHERE file = NONE AND claim IN $held",
            )
            .bind("holder", holder)
            .bind("held", held.clone())
            .run()
            .await?;
    }
    let chosen_sheet = input
        .sheet
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let sheet = parse_with(&bytes, chosen_sheet.as_deref())?;
    if sheet.rows.is_empty() {
        return Err(AppError::new("imports.no_rows").on_field("file"));
    }
    let language = crate::wire::tidy(input.language.clone()).unwrap_or_else(|| "tr".into());
    if !crate::i18n::LANGUAGES.contains(&language.as_str()) {
        return Err(AppError::new("imports.unknown_language").on_field("language"));
    }
    let previous = previous_mapping(handle, &target.action).await?;
    let (mapping, ignored) = resolve(
        &sheet.headers,
        &target,
        input.mapping.as_ref(),
        previous.as_ref(),
    )?;
    // Kept by header, so the next file of the same kind is recognised by its
    // headers whatever order its columns are in.
    let by_header: BTreeMap<String, String> = mapping
        .iter()
        .map(|(at, field)| (sheet.headers[*at].clone(), field.clone()))
        .collect();

    let mut rows = vec![];
    for (n, cells) in &sheet.rows {
        rows.push(match row_input(cells, &mapping, &target, sheet.delimiter) {
            Ok(_) => serde_json::json!({ "n": n, "state": "waiting" }),
            Err(why) => serde_json::json!({
                "n": n, "state": "failed", "code": why.code, "field": why.field,
            }),
        });
    }
    let id = crate::ids::new_id();
    // Recheck on every transaction retry. The shared write forces a retry
    // even when one start names a company and the other names none.
    let mut committed = handle
        .guarded(
            "LET $already = SELECT VALUE record::id(id) FROM import_job
                            WHERE claim IN $held ORDER BY id LIMIT 1;
             IF array::len($already) > 0 { RETURN $already[0] };
             UPSERT type::record('import_claim', [$action, $checksum]) SET at = time::now();
             LET $job = type::record('import_job', $id);
             CREATE type::record('import_job', $id) SET
                 action = $action, file = type::record('attachment', $file),
                 file_name = $file_name, checksum = $checksum, mapping = $mapping,
                 encoding = $encoding, sheet = $sheet ?? NONE,
                 started_by = type::record('app_user', $by),
                 claim = $claim, companies = $companies, ignored = $ignored,
                 ancestry_after = -1, partial = $partial, language = $language, on_delivery = $on_delivery, unknown_origin = $unknown_origin,
                 approval_chain = $participants,
                asked_before = IF array::len($asked_before) = 0 THEN NONE
                     ELSE $asked_before.map(|$one| type::record('app_user', $one)) END;
             FOR $row IN $rows {
                 CREATE type::record('import_row', [$id, $row.n]) SET
                     job = $job, n = $row.n, state = $row.state,
                     code = $row.code ?? NONE, field = $row.field ?? NONE;
             };
             RETURN $id;",
        )
        .bind("id", &id)
        .bind("action", &target.action)
        .bind("file", &file.id)
        .bind("file_name", &file.name)
        .bind("checksum", &file.checksum)
        .bind("mapping", &by_header)
        .bind("ignored", &ignored)
        .bind("encoding", sheet.encoding)
        .bind("sheet", chosen_sheet.clone())
        .bind("by", &ctx.principal().user)
        .bind("participants", ctx.handle().conn().approval_chain.as_ref())
        .bind("asked_before", ctx.askers())
        .bind("on_delivery", ctx.on_delivery()).bind("unknown_origin",ctx.handle().conn().unknown_origin)
        .bind("claim", &claim)
        .bind("companies", &companies)
        .bind("held", &held)
        .bind("rows", &rows)
        .bind("partial", input.partial.unwrap_or(false))
        .bind("language", &language)
        .run_block()
        .await
        .map_err(|err| {
            // Two people pressed the button on the same file at the same
            // moment: the index let one through, and the other is told what
            // the read above would have told it.
            if err.code == "db.duplicate" {
                AppError::conflict("imports.already_loaded").on_field("file")
            } else {
                err
            }
        })?;
    let jobs: Vec<String> = committed.answer()?;
    if let Some(holder) = jobs.first().filter(|holder| **holder != id) {
        return Err(already_loaded(handle, holder).await?);
    }
    let job = job(handle, &id).await?;
    // Every row refused by the check: the job is over before it began, and its
    // file goes now rather than staying for ever.
    let job = if job.waiting == 0 {
        finish(ctx, &id).await?
    } else {
        job
    };
    Ok(serde_json::json!({
        "id": id,
        // What was checked, and against which form. The answer said neither,
        // so a screen that had just sent both had nothing to show back and no
        // way to tell one check from another; a job's own row has carried them
        // all along.
        "action": job.action,
        "file": input.file,
        // The rows pasted, as they came, when they were what was read.
        "rows": input.rows.filter(|_| chosen.is_none()),
        "fileName": job.file_name,
        "waiting": job.waiting,
        "failed": job.failed,
        "ignored": ignored,
        "mapping": by_header,
        "encoding": sheet.encoding,
        "sheet": chosen_sheet,
        "rejectedFile": job.rejected_file,
        // Whether the rows that do not go in are handed back, and in which
        // language (spec 133).
        "partial": input.partial.unwrap_or(false),
        "language": language,
    }))
}

/// The newest job of the same action this request may see: another
/// company's headers are another company's.
async fn previous_mapping(
    handle: &Handle,
    action: &str,
) -> Result<Option<BTreeMap<String, String>>> {
    let mut query = handle
        .conn()
        .query(format!(
            "SELECT VALUE mapping FROM import_job WHERE action = $action AND {SEEN}
             ORDER BY created_at DESC LIMIT 1"
        ))
        .bind(("action", action.to_string()));
    for bind in seen_binds(handle).await? {
        query = query.bind(bind);
    }
    let mut response = query.await.map_err(AppError::from)?;
    let found: Vec<BTreeMap<String, String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

// An empty key cannot be converted to a record id. The registry reads
// the starter before the load handler reads the job's counts.
fn check_id(id: &str) -> Result<()> {
    if id.is_empty() {
        return Err(AppError::not_found("imports.not_found").on_field("id"));
    }
    Ok(())
}

/// One job, with its counts, when this request may see it. A job of a
/// company it may not read is `imports.not_found`, the same answer as no job.
pub async fn job(handle: &Handle, id: &str) -> Result<Job> {
    check_id(id)?;
    let mut query = handle
        .conn()
        .query(format!(
            "SELECT {JOB_FIELDS} FROM type::record('import_job', $id) WHERE {SEEN}"
        ))
        .bind(("id", id.to_string()));
    for bind in seen_binds(handle).await? {
        query = query.bind(bind);
    }
    let mut response = query.await.map_err(AppError::from)?;
    let found: Vec<JobRow> = response.take(0).map_err(AppError::from)?;
    let row = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("imports.not_found").on_field("id"))?;
    counted(handle, vec![row])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("imports.not_found").on_field("id"))
}

/// The company a job is of: the one its file is kept in, which is the one it
/// was started in. A file that is gone leaves the only company the job may
/// write to, where it has one. None in a workspace with one company.
pub(crate) async fn job_company(handle: &Handle, id: &str) -> Result<Option<String>> {
    if !crate::registry::tells_companies_apart(handle).await? {
        return Ok(None);
    }
    if let Some(file) = stored(handle, id).await?.file
        && let Some(company) = company::reads_record(handle, "attachment", &file)
            .await?
            .flatten()
    {
        return Ok(Some(company));
    }
    let companies: Vec<Vec<String>> = handle
        .conn()
        .query("SELECT VALUE companies ?? [] FROM type::record('import_job', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(match companies.concat().as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    })
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub(super) struct Stored {
    pub(super) action: String,
    pub(super) file: Option<String>,
    pub(super) sheet: Option<String>,
    pub(super) mapping: BTreeMap<String, String>,
    pub(super) cancelled: bool,
    pub(super) partial: bool,
    pub(super) language: Option<String>,
    pub(super) rejected: Option<String>,
    /// Who had a hand in starting it, the first to ask first and whoever it
    /// was started as last: they asked for every row of it.
    pub(super) asked_by: Vec<String>,
    pub(super) participants: Vec<String>,
    pub(super) unknown_origin: Option<bool>,
}

pub(super) async fn stored(handle: &Handle, id: &str) -> Result<Stored> {
    check_id(id)?;
    let mut query = handle
        .conn()
        .query(format!(
            "SELECT action, IF file = NONE THEN NONE ELSE record::id(file) END AS file,
                    sheet, mapping, cancelled, partial ?? false AS partial, language, unknown_origin,
                    array::union(approval_chain ?? [], IF on_delivery = true THEN [] ELSE [record::id(started_by)] END) AS participants,
                    array::distinct(array::concat(asked_before ?? recovered_askers ?? [], IF on_delivery = true THEN [] ELSE [started_by] END))
                        .map(|$one| record::id($one)) AS asked_by,
                    IF rejected = NONE THEN NONE ELSE record::id(rejected) END AS rejected
             FROM type::record('import_job', $id) WHERE {SEEN}"
        ))
        .bind(("id", id.to_string()));
    for bind in seen_binds(handle).await? {
        query = query.bind(bind);
    }
    let mut response = query.await.map_err(AppError::from)?;
    let found: Vec<Stored> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("imports.not_found").on_field("id"))
}
