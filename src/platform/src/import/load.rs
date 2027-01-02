use serde::Deserialize;
use surrealdb::types::SurrealValue;

use std::collections::BTreeMap;

use crate::approval::Standing;
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::page::{Cursor, Listing, SortKey, Source};
use crate::report::defused;

use super::job::{
    Asking, ById, Continuing, JOB_FIELDS, Job, JobRow, NOT_APPROVED, NOT_CONFIRMED, PROBLEM_FIELDS,
    Problem, SEEN, Stored, WAITS_APPROVAL, asked_for, counted, job, seen_binds, stored,
};
use super::reading::{parse, parse_with};
use super::value::row_input;
use super::{LOST_AFTER_MINUTES, MOST_PER_STEP, STEP, Target, build, registry, target};

/// One step of the load: up to `limit` waiting rows, each through its owner's
/// action as this person. Carried on by calling again.
pub async fn step(ctx: &Ctx, input: Continuing) -> Result<Job> {
    let ctx = super::prepare_load(ctx, &input.id).await?;
    prepared_step(&ctx, input).await
}

pub(super) async fn prepared_step(ctx: &Ctx, input: Continuing) -> Result<Job> {
    let handle = ctx.handle();
    let before = job(handle, &input.id).await?;
    ctx.remember(&before);
    let job_row = stored(handle, &input.id).await?;
    let target = target(&job_row.action)?;
    let registry = registry()?;
    // Once, before anything is marked: a person who may not do the target
    // leaves every row waiting rather than burning them as refused.
    registry.authorize(ctx, &target.action)?;

    abandon(ctx, &input.id).await?;
    let limit = input.limit.unwrap_or(STEP).clamp(1, MOST_PER_STEP);
    if before.waiting == 0 || job_row.cancelled {
        return finish(ctx, &input.id).await;
    }
    let Some(file) = job_row.file.clone() else {
        return finish(ctx, &input.id).await;
    };
    let bytes = match crate::files::read(handle, ctx.files(), &file).await {
        Ok((_, bytes)) => bytes,
        // Another step of this job finished while this one was on its way, or
        // somebody removed the file through its own door. If nothing is left
        // waiting there is nothing to read and the job is simply over; if rows
        // are still waiting, they cannot be loaded and the person is told so
        // rather than being handed a refusal about a file they never touched.
        Err(err) if err.code == "files.not_found" => {
            if job(handle, &input.id).await?.waiting == 0 {
                return finish(ctx, &input.id).await;
            }
            return Err(AppError::new("imports.file_removed").on_field("file"));
        }
        Err(err) => return Err(err),
    };
    let sheet = parse_with(&bytes, job_row.sheet.as_deref())?;
    let mapping: BTreeMap<usize, String> = job_row
        .mapping
        .iter()
        .filter_map(|(header, field)| {
            sheet
                .headers
                .iter()
                .position(|h| h == header)
                .map(|at| (at, field.clone()))
        })
        .collect();
    let by_number: BTreeMap<i64, &Vec<String>> =
        sheet.rows.iter().map(|(n, cells)| (*n, cells)).collect();

    let waiting: Vec<i64> = handle
        .conn()
        .query(
            "SELECT VALUE n FROM import_row
             WHERE job = type::record('import_job', $job) AND state = 'waiting'
             ORDER BY n LIMIT $limit",
        )
        .bind(("job", input.id.clone()))
        .bind(("limit", i64::from(limit)))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;

    if waiting.is_empty() {
        return finish(ctx, &input.id).await;
    }
    crate::schema::importing(handle, async {
        for n in waiting {
            // Claimed on the row's own key: a second person carrying the same job
            // on at the same moment finds it already sent and moves past it.
            if !claim(ctx, &input.id, n).await? {
                continue;
            }
            let outcome = match by_number.get(&n) {
                Some(cells) => match row_input(cells, &mapping, &target, sheet.delimiter) {
                    Ok(row) => registry.dispatch(ctx, &target.action, row).await,
                    Err(why) => Err(why),
                },
                None => Err(AppError::new("imports.row_gone")),
            };
            match outcome {
                // Asked and stored nothing: neither made nor refused, and not to
                // be sent again, or the next step would ask a second time.
                Ok(did) if did.approval.is_some() => {
                    let mut why = AppError::new(WAITS_APPROVAL);
                    why.field = did.approval;
                    settle(ctx, &input.id, n, "unknown", Some(&why), None, &target).await?;
                }
                Ok(did) => {
                    let made = did.answer["id"].as_str().map(str::to_string);
                    settle(ctx, &input.id, n, "done", None, made, &target).await?;
                }
                Err(why) if why.status >= 500 => {
                    // A server error does not prove nothing was written, so the
                    // row is not offered again, and the step stops here.
                    settle(ctx, &input.id, n, "unknown", Some(&why), None, &target).await?;
                    return Err(why);
                }
                Err(why) => settle(ctx, &input.id, n, "failed", Some(&why), None, &target).await?,
            }
        }
        Ok(())
    })
    .await?;
    finish(ctx, &input.id).await
}

/// Waiting → sent, in one write on the row's own key, or nothing if somebody
/// else took it first. Two people carrying one job on collide on the key; the
/// loser runs again, finds the row already sent, and moves past it.
async fn claim(ctx: &Ctx, job: &str, n: i64) -> Result<bool> {
    let mut committed = ctx
        .handle()
        .guarded(
            "UPDATE type::record('import_row', [$job, $n]) SET state = 'sent', sent_at = <datetime>$now
             WHERE state = 'waiting' RETURN VALUE n",
        )
        .bind("job", job)
        .bind("n", n)
        .bind("now", ctx.now())
        .attempts(8)
        .run()
        .await?;
    let claimed: Vec<i64> = committed.answer()?;
    Ok(!claimed.is_empty())
}

async fn settle(
    ctx: &Ctx,
    job: &str,
    n: i64,
    state: &str,
    why: Option<&AppError>,
    made: Option<String>,
    target: &Target,
) -> Result<()> {
    let field = why.and_then(|w| w.field.clone());
    let field_label = field.as_deref().and_then(|wire| {
        target
            .columns
            .iter()
            .find(|column| column.field == wire)
            .map(|column| column.label.clone())
    });
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('import_row', [$job, $n]) SET state = $state,
                 code = $code, field = $field, made = $made,
                 field_label = $field_label",
        )
        .bind(("job", job.to_string()))
        .bind(("n", n))
        .bind(("state", state.to_string()))
        .bind(("code", why.map(|w| w.code.clone())))
        .bind(("field", field))
        .bind(("made", made))
        .bind(("field_label", field_label))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Rows sent longer ago than the window are taken for lost: `unknown`, never
/// sent again.
async fn abandon(ctx: &Ctx, job: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE import_row SET state = 'unknown', code = 'imports.not_confirmed'
             WHERE job = type::record('import_job', $job) AND state = 'sent'
                   AND sent_at < <datetime>$before",
        )
        .bind("job", job)
        .bind(
            "before",
            ctx.now() - chrono::Duration::minutes(LOST_AFTER_MINUTES),
        )
        .attempts(8)
        .run()
        .await?;
    Ok(())
}

/// The job as it now stands; and when nothing is left to send or settle, the
/// file is removed, because the rows are in and a copy nobody needs leaks.
pub(super) async fn finish(ctx: &Ctx, id: &str) -> Result<Job> {
    let_go(ctx, id, None).await
}

/// [`finish`], for a load that makes way for another one. `next` is the file
/// that one is about to read: it may be this load's own, chosen again, and then
/// it is held although no job names it yet.
pub(super) async fn let_go(ctx: &Ctx, id: &str, next: Option<&str>) -> Result<Job> {
    let handle = ctx.handle();
    let now = job(handle, id).await?;
    if now.waiting > 0 {
        return Ok(now);
    }
    let kept = stored(handle, id).await?;
    let Some(file) = kept.file.clone() else {
        return Ok(now);
    };
    // A row that waits for an approval may still be refused, and its cells are
    // then handed back too: the file stays until the load is asked for again
    // after the last decision, or given up.
    if kept.partial && !kept.cancelled && now.awaiting_approval > 0 {
        return Ok(now);
    }
    // The rows that did not go in, handed back with their reasons before the
    // file they are read from goes (spec 133).
    let now = if kept.partial && kept.rejected.is_none() && now.failed + now.unknown > 0 {
        hand_back(ctx, id, &file, &kept).await?;
        job(handle, id).await?
    } else {
        now
    };
    // One upload can be loaded through two different forms. The file is not
    // this job's to remove while another job still has rows to send from it.
    let wanted = next == Some(file.as_str());
    let mut gone = false;
    if !wanted && !held_by_another(handle, &file, id).await? {
        // The bytes first, the link after: a link dropped before the file was
        // removed would leave bytes nobody points at, and nothing to try
        // again. If the removal fails the link stays and the next step tries.
        match crate::files::remove(handle, ctx.files(), &file).await {
            Ok(()) => gone = true,
            Err(err) if err.code == "files.not_found" => gone = true,
            Err(err) => {
                tracing::error!(
                    job = id,
                    code = err.code,
                    "an import's file was not removed"
                );
                return Ok(now);
            }
        }
    }
    // A job that made nothing — every row refused, none in doubt — holds the
    // file back from nobody: once the cause is fixed, the same instrument file
    // may be loaded again. One that made a row keeps its claim, as a cancelled
    // one does (the phase-3 audit).
    handle
        .guarded(
            "LET $job = type::record('import_job', $id);
             LET $made = (SELECT VALUE id FROM import_row
                          WHERE job = $job AND (state IN ['done', 'sent']
                              OR (state = 'unknown' AND !$all_refused))
                          ORDER BY id LIMIT 1);
             UPDATE $job SET file = NONE,
                 companies = IF companies = NONE AND claim != NONE
                     AND array::len(string::split(claim, ':')) = 3
                     THEN [array::last(string::split(claim, ':'))] ELSE companies END,
                 claim = IF array::len($made) = 0 THEN NONE ELSE claim END;
             DELETE type::record('import_claim', [$job.action, $job.checksum]);",
        )
        .bind("id", id)
        .bind(
            "all_refused",
            !now.cancelled && now.done + now.awaiting_approval + now.unknown == 0,
        )
        .attempts(8)
        .run()
        .await?;
    if !gone && !wanted {
        // Asked again now that this job has let go, and after that release is
        // committed. The first answer was read before it let go, which is how
        // two jobs finishing at the same moment each read the other still
        // holding the file and neither removed anything. One of the two
        // releases is committed last, and the job that wrote it reads the
        // other's here. One guarded transaction around the read and the write
        // would not do instead: a transaction answers from the snapshot it
        // began with, and an ordinary read is no part of what its commit
        // checks for a conflict, so the second job would read from before the
        // first one's release there too (surrealdb 3.2.4, in its source:
        // `kvs::mem` opens every transaction `with_snapshot_isolation`, and
        // `kv-surrealkv` validates only locked reads, which it never asks
        // for).
        if !held_by_another(handle, &file, id).await? {
            match crate::files::remove(handle, ctx.files(), &file).await {
                Ok(()) => {}
                // Both let go at once and the other job was a moment quicker.
                Err(err) if err.code == "files.not_found" => {}
                Err(err) => tracing::error!(
                    job = id,
                    code = err.code,
                    "an import's file was not removed"
                ),
            }
        }
    }
    Ok(now)
}

/// The file of the rows that did not go in (spec 133): the file's own
/// header and cells, the rows that failed or are in doubt, each with the
/// refusal's words and its box in the language the job was started with,
/// kept as an attachment of the job. Written in the delimiter the file came
/// in, as UTF-8 with its mark, so the same Excel opens it and it can be
/// corrected and loaded again: the two columns added are ignored then.
async fn hand_back(ctx: &Ctx, id: &str, file: &str, kept: &Stored) -> Result<()> {
    let handle = ctx.handle();
    let (attachment, bytes) = crate::files::read(handle, ctx.files(), file).await?;
    let sheet = parse(&bytes)?;
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Refused {
        n: i64,
        code: Option<String>,
        field_label: Option<String>,
    }
    let mut refused: Vec<Refused> = handle
        .conn()
        .query(
            "SELECT n, code, field_label ?? field AS field_label FROM import_row
             WHERE job = type::record('import_job', $job) AND state IN ['failed', 'unknown']
                   AND code != $asked
             ORDER BY n",
        )
        .bind(("job", id.to_string()))
        // What a decision made of these is read below.
        .bind(("asked", WAITS_APPROVAL))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    for (_, n, standing) in asked_for(handle, &[id.to_string()]).await? {
        let code = match standing {
            Standing::Refused => NOT_APPROVED,
            Standing::Unknown => NOT_CONFIRMED,
            Standing::Waiting | Standing::Done(_) => continue,
        };
        refused.push(Refused {
            n,
            code: Some(code.into()),
            field_label: None,
        });
    }
    refused.sort_by_key(|row| row.n);
    let language = kept.language.clone().unwrap_or_else(|| "tr".into());
    let words = (build()?.words)(&language)?;
    let say = |code: &str| {
        words
            .get(code)
            .and_then(|value| value.as_str())
            .unwrap_or(code)
            .to_string()
    };
    let by_number: BTreeMap<i64, &Vec<String>> =
        sheet.rows.iter().map(|(n, cells)| (*n, cells)).collect();
    let mut writer = csv::WriterBuilder::new()
        .delimiter(sheet.delimiter)
        .from_writer(b"\xEF\xBB\xBF".to_vec());
    let mut header = sheet.headers.clone();
    header.push(say("imports.field.why"));
    header.push(say("imports.field.which_box"));
    let failed = |_| AppError::internal("imports.rejected_not_written");
    writer
        .write_record(header.iter().map(|cell| defused(cell)))
        .map_err(failed)?;
    for row in &refused {
        let mut cells: Vec<String> = by_number
            .get(&row.n)
            .map(|cells| cells.to_vec())
            .unwrap_or_default();
        cells.resize(sheet.headers.len(), String::new());
        cells.push(row.code.as_deref().map(say).unwrap_or_default());
        cells.push(row.field_label.as_deref().map(say).unwrap_or_default());
        writer
            .write_record(cells.iter().map(|cell| defused(cell)))
            .map_err(failed)?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|_| AppError::internal("imports.rejected_not_written"))?;
    // Kept where the file it is cut from was kept, so the same people see
    // it: not the company the person who finished the job is working in.
    let source_company: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM type::record('attachment', $file)
             WHERE company != NONE",
        )
        .bind(("file", file.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let company = source_company
        .first()
        .map(String::as_str)
        .unwrap_or(crate::identity::DEFAULT_COMPANY);
    let stem = attachment
        .name
        .rsplit_once('.')
        .map_or(attachment.name.as_str(), |(stem, _)| stem);
    let rejected = crate::files::attach_walled(
        handle,
        ctx.files(),
        ctx.tenant(),
        &ctx.principal().user,
        crate::files::NewAttachment {
            name: &format!("{stem}-{}.csv", say("imports.rejected_name")),
            content_type: "text/csv",
            bytes,
            about: None,
            retention: crate::files::Retention::Scratch,
        },
        Some(crate::files::Wall {
            company,
            read_permission: "imports.read",
        }),
    )
    .await?;
    handle
        .guarded(
            "UPDATE type::record('import_job', $id) SET
                 rejected = type::record('attachment', $rejected)
             WHERE rejected = NONE;",
        )
        .bind("id", id)
        .bind("rejected", rejected.id.as_str())
        .run()
        .await?;
    Ok(())
}

/// Is any job other than this one still holding the file?
async fn held_by_another(handle: &Handle, file: &str, job: &str) -> Result<bool> {
    let others: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM import_job
             WHERE file = type::record('attachment', $file)
                   AND record::id(id) != $id ORDER BY id LIMIT 1",
        )
        .bind(("file", file.to_string()))
        .bind(("id", job.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(!others.is_empty())
}

/// Give a job up: every waiting row is dropped and the file removed. What was
/// already made stays made.
pub async fn cancel(ctx: &Ctx, input: ById) -> Result<Job> {
    let handle = ctx.handle();
    let before = job(handle, &input.id).await?;
    ctx.remember(&before);
    let stored = stored(handle, &input.id).await?;
    registry()?.authorize(ctx, &stored.action)?;
    handle
        .guarded(
            // A job given up with nothing made, nothing in flight and nothing
            // unaccounted for holds nothing back: the same file may be loaded
            // again. One that made a row keeps its claim, or the second load
            // would make it twice — and a row that went `unknown` counts, since
            // that state says the row may have been made and nobody can tell.
            // Counted inside the write, not before it: a row sent a moment ago
            // may be arriving as this is decided.
            "LET $job = type::record('import_job', $id);
             LET $made = (SELECT VALUE id FROM import_row
                          WHERE job = $job AND state IN ['done', 'sent', 'unknown']
                          ORDER BY id LIMIT 1);
             UPDATE $job SET cancelled = true,
                 companies = IF companies = NONE AND claim != NONE
                     AND array::len(string::split(claim, ':')) = 3
                     THEN [array::last(string::split(claim, ':'))] ELSE companies END,
                 claim = IF array::len($made) = 0 THEN NONE ELSE claim END;
             UPDATE import_row SET state = 'dropped', code = 'imports.cancelled'
             WHERE job = $job AND state = 'waiting';
             UPDATE import_row SET state = 'unknown', code = 'imports.not_confirmed'
             WHERE job = $job AND state = 'sent';",
        )
        .bind("id", &input.id)
        .run()
        .await?;
    finish(ctx, &input.id).await
}

pub async fn list(handle: &Handle, asking: &Asking) -> Result<serde_json::Value> {
    let page = asking.page();
    // By the file's name or by what it loaded, `partners`: the history is
    // searched like every other list (spec 010).
    // A job this request may not see is left out of the page, of the pages
    // after it, and of the search.
    let filter: &[&str] = if page.searched().is_some() {
        &[
            "fn::fold_key(file_name) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(action) CONTAINS fn::fold_key($query)",
            SEEN,
        ]
    } else {
        &[SEEN]
    };
    let mut binds = page.query_binds();
    binds.extend(seen_binds(handle).await?);
    // On the editor connection: the row names who started it, and a company
    // session does not read people.
    let page: Listing<JobRow> = crate::page::read_editor(
        handle,
        Source {
            table: "import_job",
            fields: JOB_FIELDS,
            order_by: "id",
            sort_key: SortKey::Id,
            newest_first: true,
            filter,
        },
        &page,
        binds,
        |job: &JobRow| Cursor::by_id(job.id.clone()),
    )
    .await?;
    let mut answer =
        serde_json::to_value(&page).map_err(|_| AppError::internal("action.bad_output"))?;
    answer["rows"] = serde_json::to_value(counted(handle, page.rows).await?)
        .map_err(|_| AppError::internal("action.bad_output"))?;
    Ok(answer)
}

/// One job's rows that did not go in, in spreadsheet order, a page at a time.
///
/// Always one job's: a row's number means nothing without its file. Paged by
/// the row number itself — a row's key is `[job, n]`, which the list's generic
/// cursor cannot carry, and the number is already the order and unique within
/// the job.
pub async fn problems(handle: &Handle, asking: &Asking) -> Result<Listing<Problem>> {
    let job = asking
        .job
        .clone()
        .ok_or_else(|| AppError::new("field.required").on_field("job"))?;
    super::job::job(handle, &job).await?;
    let asked: BTreeMap<i64, Standing> = asked_for(handle, std::slice::from_ref(&job))
        .await?
        .into_iter()
        .map(|(_, n, standing)| (n, standing))
        .collect();
    let page = asking.page();
    let after: i64 = match page.cursor.as_deref() {
        None => 0,
        Some(cursor) => Cursor::decode(cursor)?
            .sort
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| AppError::new("page.bad_cursor").on_field("cursor"))?,
    };
    // Asked for one of these and got it: it went in, so it takes no place on a
    // page either.
    let went_in: Vec<i64> = asked
        .iter()
        .filter(|(_, standing)| matches!(standing, Standing::Done(_)))
        .map(|(n, _)| *n)
        .collect();
    let rows: Vec<Problem> = handle
        .conn()
        .query(format!(
            "SELECT {PROBLEM_FIELDS} FROM import_row
             WHERE job = type::record('import_job', $job) AND state IN ['failed', 'unknown']
                   AND n > $after AND n NOT IN $went_in
             ORDER BY n LIMIT $probe"
        ))
        .bind(("job", job))
        .bind(("after", after))
        .bind(("went_in", went_in))
        .bind(("probe", i64::from(page.limit()) + 1))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let mut listing = Listing::from_probe(rows, &page, |row: &Problem| {
        Cursor::at(row.n.to_string(), row.id.clone())
    });
    // A row that asked for an approval is what the decision made of it.
    for row in &mut listing.rows {
        let (state, code) = match asked.get(&row.n) {
            None | Some(Standing::Done(_)) => continue,
            Some(Standing::Waiting) => ("approval", WAITS_APPROVAL),
            Some(Standing::Refused) => ("failed", NOT_APPROVED),
            Some(Standing::Unknown) => ("unknown", NOT_CONFIRMED),
        };
        row.state = state.into();
        row.code = Some(code.into());
        row.field = None;
        row.field_label = None;
    }
    Ok(listing)
}
