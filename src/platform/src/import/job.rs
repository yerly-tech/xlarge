use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::company;
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::page::Page;

use super::load::finish;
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

pub(super) const JOB_FIELDS: &str = "record::id(id) AS id, action, file_name, encoding, sheet, \
     started_by.email AS started_by, created_at, cancelled, \
     array::join(ignored ?? [], ', ') AS ignored_columns, \
     IF rejected = NONE THEN NONE ELSE record::id(rejected) END AS rejected_file";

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
            job
        })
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

/// What a load of this file writes as its claim, and every claim that already
/// holds the file back from it.
///
/// A record every company shares goes in once in the workspace, and so does
/// its file: `action:checksum`. A record behind the company wall goes in once
/// in each company, so the claim of somebody in one company ends in that
/// company. Somebody in several may put a row in any of them — a statement
/// line goes to the company of the account it names, whichever they are
/// working in — so their claim names none and holds the file everywhere, and
/// a claim of any company they reach holds it back from them. A claim written
/// before claims named a company reads the same way: nobody can say where its
/// rows went.
fn walled(action: &str) -> Result<bool> {
    Ok(registry()?
        .subject_of(action)
        .is_some_and(|subject| company::places(subject.kind)))
}

/// A person who reaches no company cannot write a row behind the wall, so a
/// walled import is refused the way that write is refused, before the file is
/// read or any claim is decided.
fn refuse_no_company(handle: &Handle, action: &str) -> Result<()> {
    if !walled(action)? {
        return Ok(());
    }
    let (open, mine) = company::bound(handle);
    if !open && mine.is_empty() {
        company::write_company(handle, None)?;
    }
    Ok(())
}

async fn claims(handle: &Handle, action: &str, checksum: &str) -> Result<(String, Vec<String>)> {
    let everywhere = format!("{action}:{checksum}");
    if !walled(action)? {
        return Ok((everywhere.clone(), vec![everywhere]));
    }
    let (open, mine) = company::bound(handle);
    let reached = if open {
        crate::identity::companies(handle).await?
    } else {
        mine
    };
    if reached.is_empty() {
        // A person who belongs to no company of a workspace with several
        // cannot write a row behind the wall. Say what that write says rather
        // than keeping a workspace-wide claim that holds the file from all.
        company::write_company(handle, None)?;
    }
    let mut held: Vec<String> = reached
        .iter()
        .map(|company| format!("{everywhere}:{company}"))
        .collect();
    let claim = match held.as_slice() {
        [only] => only.clone(),
        _ => everywhere.clone(),
    };
    held.push(everywhere);
    Ok((claim, held))
}

/// The check: read the file, match its columns, and write the job with every
/// row waiting or failed. Nothing is written for the target.
pub async fn start(ctx: &Ctx, input: Starting) -> Result<serde_json::Value> {
    let target = target(&input.action)?;
    // The target's own refusal, before anything is read or written: a person
    // who may not make a partner may not load a file of them.
    registry()?.authorize(ctx, &target.action)?;
    let handle = ctx.handle();
    refuse_no_company(handle, &target.action)?;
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
    // What the database is about to refuse on its own, said in words and with
    // the job that holds the file, which an index cannot say.
    let (claim, held) = claims(handle, &target.action, &file.checksum).await?;
    let already: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_job WHERE claim IN $held LIMIT 1")
        .bind(("held", held.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if let Some(job) = already.into_iter().next() {
        return Err(AppError::conflict("imports.already_loaded")
            .on_field("file")
            .with("job", job));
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
    handle
        .guarded(
            "LET $already = (SELECT VALUE record::id(id) FROM import_job
                              WHERE claim IN $held LIMIT 1);
             IF array::len($already) > 0 {
                 THROW string::concat(
                     '{\"code\":\"imports.already_loaded\",\"field\":\"file\",\"params\":{\"job\":\"',
                     fn::json_text(<string> $already[0]),
                     '\"}}');
             };
             UPSERT type::record('import_claim', [$action, $checksum]) SET at = time::now();
             LET $job = type::record('import_job', $id);
             CREATE $job SET action = $action, file = type::record('attachment', $file),
                 file_name = $file_name, checksum = $checksum, mapping = $mapping,
                 encoding = $encoding, sheet = $sheet ?? NONE,
                 started_by = type::record('app_user', $by),
                 claim = $claim, ignored = $ignored, partial = $partial,
                 language = $language;
             FOR $row IN $rows {
                 CREATE type::record('import_row', [$id, $row.n]) SET
                     job = $job, n = $row.n, state = $row.state,
                     code = $row.code ?? NONE, field = $row.field ?? NONE;
             };",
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
        .bind("claim", &claim)
        .bind("held", &held)
        .bind("rows", &rows)
        .bind("partial", input.partial.unwrap_or(false))
        .bind("language", &language)
        .run()
        .await
        .map_err(|err| {
            // Two people pressed the button on the same file at the same
            // moment: the transaction let one through, and the other is told
            // what the read above would have told it.
            if err.code == "imports.already_loaded" {
                let mut conflict = AppError::conflict("imports.already_loaded").on_field("file");
                if let Some(job) = err.params.get("job") {
                    conflict = conflict.with("job", job);
                }
                conflict
            } else if err.code == "db.duplicate" {
                AppError::conflict("imports.already_loaded").on_field("file")
            } else {
                err
            }
        })?;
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

async fn previous_mapping(
    handle: &Handle,
    action: &str,
) -> Result<Option<BTreeMap<String, String>>> {
    let found: Vec<BTreeMap<String, String>> = handle
        .conn()
        .query(
            "SELECT VALUE mapping FROM import_job WHERE action = $action
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(("action", action.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

pub async fn job(handle: &Handle, id: &str) -> Result<Job> {
    let found: Vec<JobRow> = handle
        .conn()
        .query(format!(
            "SELECT {JOB_FIELDS} FROM type::record('import_job', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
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

#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub(super) struct Stored {
    pub(super) action: String,
    pub(super) checksum: String,
    pub(super) file: Option<String>,
    pub(super) sheet: Option<String>,
    pub(super) mapping: BTreeMap<String, String>,
    pub(super) cancelled: bool,
    pub(super) partial: bool,
    pub(super) language: Option<String>,
    pub(super) rejected: Option<String>,
}

pub(super) async fn stored(handle: &Handle, id: &str) -> Result<Stored> {
    let found: Vec<Stored> = handle
        .conn()
        .query(
            "SELECT action, checksum,
                    IF file = NONE THEN NONE ELSE record::id(file) END AS file,
                    sheet, mapping, cancelled, partial ?? false AS partial, language,
                    IF rejected = NONE THEN NONE ELSE record::id(rejected) END AS rejected
             FROM type::record('import_job', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("imports.not_found").on_field("id"))
}
