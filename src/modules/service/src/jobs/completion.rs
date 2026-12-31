//! Completing a service job: taking its parts off the shelf with resumable
//! progress and rolling back issued parts on a short shelf.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Completing, Job, JobRow, Used};

use super::{job_row, may_work, stale, still_open, today};

fn kinds(chargeable: bool) -> xlarge_module_stock::published::BooksKinds {
    if chargeable {
        xlarge_module_stock::published::BooksKinds {
            out: books::kind::SERVICE_COST,
            back: books::kind::SERVICE_COST_BACK,
        }
    } else {
        xlarge_module_stock::published::BooksKinds {
            out: books::kind::SERVICE_WARRANTY,
            back: books::kind::SERVICE_WARRANTY_BACK,
        }
    }
}

fn selling(job: &JobRow, line: &Used) -> xlarge_module_stock::published::Selling {
    xlarge_module_stock::published::Selling {
        sku: line.sku.clone().unwrap_or_default(),
        lot: None,
        shelf: job.shelf.clone(),
        qty: line.qty,
        reference: job.code.clone(),
    }
}

#[derive(serde::Deserialize, SurrealValue)]
struct CompletionState {
    parts_out: i64,
    undoing: bool,
    hold_code: Option<String>,
    peek_line: Option<i64>,
    peek_qty: Option<Decimal>,
}

async fn completion_state(handle: &Handle, id: &str) -> Result<CompletionState> {
    let mut response = handle
        .conn()
        .query(
            "SELECT parts_out ?? 0 AS parts_out, undoing ?? false AS undoing,
                 hold_code, peek_line, peek_qty
             FROM type::record('service_job', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let state: Option<CompletionState> = response.take(0).map_err(AppError::from)?;
    state.ok_or_else(|| AppError::not_found("service.no_such_job"))
}

async fn completion_write(handle: &Handle, id: &str, version: i64, set: &str) -> Result<i64> {
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('service_job', $id) SET {set},
                 version = version + 1
             WHERE version = $version AND state = 'completing' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"service.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("id", id)
        .bind("version", version)
        .run()
        .await?;
    Ok(version + 1)
}

async fn rollback_refusal(
    ctx: &Ctx,
    job: &JobRow,
    parts: &[&Used],
    mut issued: usize,
    mut version: i64,
    hold_code: &str,
    peek: (Option<i64>, Option<Decimal>),
) -> Result<AppError> {
    let (mut peek_line, mut peek_qty) = peek;
    let handle = &ctx.handle().working_in(&job.company)?;
    let by = &ctx.principal().user;
    let day = today(ctx);
    while issued > 0 {
        let line = parts[issued - 1];
        let line_number = i64::try_from(issued - 1).map_err(|_| completion_uncertain(&job.id))?;
        let at_customer = xlarge_module_stock::published::qty_of(
            handle,
            line.sku.as_deref().unwrap_or_default(),
            &xlarge_module_stock::published::customer_place(handle).await?,
            None,
        )
        .await?;
        let already_back = if peek_line == Some(line_number) {
            let before = peek_qty.ok_or_else(|| completion_uncertain(&job.id))?;
            if at_customer == before - line.qty {
                true
            } else if at_customer == before {
                false
            } else {
                return Err(completion_uncertain(&job.id));
            }
        } else {
            if peek_line.is_some() {
                return Err(completion_uncertain(&job.id));
            }
            false
        };
        if !already_back {
            if at_customer < line.qty {
                return Err(AppError::new("stock.would_go_negative").on_field("qty"));
            }
            version = completion_write(
                handle,
                &job.id,
                version,
                &format!(
                    "peek_line = {line_number}, peek_qty = <decimal>{at_customer}, peek_at = time::now()"
                ),
            )
            .await?;
            xlarge_module_stock::published::put_back(
                handle,
                by,
                selling(job, line),
                &day,
                kinds(line.chargeable),
            )
            .await?;
        }
        issued -= 1;
        version = completion_write(
            handle,
            &job.id,
            version,
            &format!("parts_out = {issued}, peek_line = NONE, peek_qty = NONE, peek_at = NONE"),
        )
        .await?;
        peek_line = None;
        peek_qty = None;
    }
    completion_write(
        handle,
        &job.id,
        version,
        "state = 'in_progress', note = NONE, parts_out = 0, undoing = false,
         hold_code = NONE, peek_line = NONE, peek_qty = NONE, peek_at = NONE,
         complete_version = NONE",
    )
    .await?;
    Ok(AppError::new(hold_code))
}

fn completion_uncertain(id: &str) -> AppError {
    AppError::new("service.completion_uncertain")
        .with("id", id)
        .on_field("state")
}

/// Completed with a note: its parts off its shelf, the books told what they
/// cost, and the job done for good. A stopped call resumes from the progress
/// kept on the job; a short shelf rolls already-issued parts back one at a time.
pub async fn complete(ctx: &Ctx, input: Completing) -> Result<Job> {
    let handle = ctx.handle();
    let job = job_row(handle, &input.id).await?;
    may_work(ctx, &job)?;
    // The parts leave in the job's company, whichever one the person has open.
    let handle = &handle.working_in(&job.company)?;
    if job.version != input.version {
        return Err(stale(&input.id));
    }
    let note = input.note.trim().to_string();
    if note.is_empty() {
        return Err(AppError::new("service.note_needed").on_field("note"));
    }
    if job.used.iter().any(|line| line.kind == "part") {
        ctx.refuse_read_only("stock", "service.complete")?;
    }
    let mut version = input.version;
    if job.state == "in_progress" {
        // Taking the job out of progress at the version read leaves one winner.
        handle
            .guarded(
                "LET $moved = (UPDATE type::record('service_job', $id) SET state = 'completing',
                     note = $note, parts_out = 0, undoing = false, hold_code = NONE,
                     peek_line = NONE, peek_qty = NONE, peek_at = NONE,
                     complete_version = version, version = version + 1
                 WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
                 IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &input.id)
            .bind("version", input.version)
            .bind("note", &note)
            .run()
            .await?;
        version += 1;
    } else if job.state != "completing" {
        still_open(&job)?;
        return Err(AppError::new("service.not_in_progress").on_field("state"));
    }

    let by = ctx.principal().user.clone();
    let day = today(ctx);
    let parts: Vec<&Used> = job.used.iter().filter(|line| line.kind == "part").collect();
    let mut state = completion_state(handle, &input.id).await?;
    let mut issued = usize::try_from(state.parts_out)
        .ok()
        .filter(|count| *count <= parts.len())
        .ok_or_else(|| completion_uncertain(&input.id))?;

    if state.undoing {
        let refusal = rollback_refusal(
            ctx,
            &job,
            &parts,
            issued,
            version,
            state
                .hold_code
                .as_deref()
                .unwrap_or("service.completion_uncertain"),
            (state.peek_line, state.peek_qty),
        )
        .await?;
        return Err(refusal);
    }

    while issued < parts.len() {
        let line = parts[issued];
        let line_number = i64::try_from(issued).map_err(|_| completion_uncertain(&input.id))?;
        let before = xlarge_module_stock::published::qty_of(
            handle,
            line.sku.as_deref().unwrap_or_default(),
            &job.shelf,
            None,
        )
        .await?;
        if state.peek_line == Some(line_number) {
            let peek = state
                .peek_qty
                .ok_or_else(|| completion_uncertain(&input.id))?;
            let now = xlarge_module_stock::published::qty_of(
                handle,
                line.sku.as_deref().unwrap_or_default(),
                &job.shelf,
                None,
            )
            .await?;
            if now == peek - line.qty {
                issued += 1;
                version = completion_write(
                    handle,
                    &input.id,
                    version,
                    &format!(
                        "parts_out = {issued}, peek_line = NONE, peek_qty = NONE, peek_at = NONE"
                    ),
                )
                .await?;
                state = completion_state(handle, &input.id).await?;
                continue;
            }
            if now != peek {
                return Err(completion_uncertain(&input.id));
            }
        } else {
            if state.peek_line.is_some() {
                return Err(completion_uncertain(&input.id));
            }
            version = completion_write(
                handle,
                &input.id,
                version,
                &format!(
                    "peek_line = {issued}, peek_qty = <decimal>{before}, peek_at = time::now()"
                ),
            )
            .await?;
        }

        if let Err(err) = xlarge_module_stock::published::issue(
            handle,
            &by,
            selling(&job, line),
            &day,
            kinds(line.chargeable),
        )
        .await
        {
            // Nobody knows whether this part left. The peek above stays, and
            // the next try reads the shelf and goes on from what it finds.
            if err.outcome_is_unknown() {
                return Err(err);
            }
            handle
                .guarded(
                    "LET $moved = (UPDATE type::record('service_job', $id) SET
                         undoing = true, hold_code = $hold, peek_line = NONE,
                         peek_qty = NONE, peek_at = NONE, version = version + 1
                     WHERE version = $version AND state = 'completing' RETURN VALUE id);
                     IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
                )
                .bind("id", &input.id)
                .bind("version", version)
                .bind("hold", &err.code)
                .run()
                .await?;
            version += 1;
            let refusal =
                rollback_refusal(ctx, &job, &parts, issued, version, &err.code, (None, None))
                    .await?;
            return Err(refusal);
        }
        issued += 1;
        version = completion_write(
            handle,
            &input.id,
            version,
            &format!("parts_out = {issued}, peek_line = NONE, peek_qty = NONE, peek_at = NONE"),
        )
        .await?;
        state = completion_state(handle, &input.id).await?;
    }

    handle
        .guarded(
            "LET $moved = (UPDATE type::record('service_job', $id) SET state = 'done',
                 done_at = time::now(), done_on = $day, parts_out = 0, undoing = false,
                 hold_code = NONE, peek_line = NONE, peek_qty = NONE, peek_at = NONE,
                 complete_version = NONE, version = version + 1
             WHERE version = $version AND state = 'completing' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", version)
        .bind("day", &day)
        .run()
        .await?;
    super::job(ctx, &input.id).await
}
