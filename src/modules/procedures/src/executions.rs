//! One run of an active procedure. The steps are a copy. The operator
//! records each check and completes; somebody else reviews and approves.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;

use crate::model::{Execution, ExecutionRow, ExecutionStepRow, Filter, Recording};
use crate::procedures;

const FIELDS: &str = "record::id(id) AS id, code, record::id(procedure) AS procedure, \
     procedure_code, procedure_version, state, record::id(operator) AS operator";

const STEP: &str = "number, instruction, check_label, check_text AS text, \
     IF recorded_by = NONE THEN NONE ELSE record::id(recorded_by) END AS recorded_by";

pub async fn row(handle: &Handle, id: &str) -> Result<ExecutionRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('procedure_execution', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<ExecutionRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("procedures.no_such_execution").with("id", id))
}

async fn steps(handle: &Handle, id: &str) -> Result<Vec<ExecutionStepRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {STEP} FROM procedure_execution_step \
             WHERE execution = type::record('procedure_execution', $id) ORDER BY number ASC"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn another_person(ctx: &Ctx, execution: &ExecutionRow) -> bool {
    execution.operator != ctx.actor()
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Execution> {
    let row = row(ctx.handle(), id).await?;
    let steps = steps(ctx.handle(), &row.id).await?;
    let completed = row.state == "completed";
    let reviewed = row.state == "reviewed";
    let other = another_person(ctx, &row);
    Ok(Execution {
        can_review: completed && other,
        can_approve: reviewed && other,
        open: row.state == "in_progress",
        completed,
        reviewed,
        row,
        steps,
    })
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<ExecutionRow>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut conditions: Vec<&str> = Vec::new();
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(procedure_code) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "procedure_execution",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ExecutionRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn start(ctx: &Ctx, procedure: &str) -> Result<Execution> {
    let template = procedures::row(ctx.handle(), procedure).await?;
    if template.state != "active" {
        return Err(AppError::new("procedures.not_active").on_field("id"));
    }
    let copied = procedures::steps(ctx.handle(), &template.id).await?;
    if copied.is_empty() {
        return Err(AppError::new("procedures.no_steps").on_field("id"));
    }
    let id = ids::new_id();
    let period = series::period_now(ctx.handle(), "procedures.execution", ctx.timezone()).await?;
    let take = series::taking("procedures.execution", &period, "code")?;
    let mut body = format!(
        "{take}
         CREATE type::record('procedure_execution', $id) SET
             code = $code, procedure = type::record('procedure', $procedure),
             procedure_code = $procedure_code, procedure_version = $procedure_version,
             state = 'in_progress', operator = type::record('app_user', $me);"
    );
    for index in 0..copied.len() {
        body.push_str(&format!(
            "CREATE procedure_execution_step SET
                 execution = type::record('procedure_execution', $id),
                 number = $number{index}, instruction = $instruction{index},
                 check_label = $label{index}, check_text = NONE, recorded_by = NONE;"
        ));
    }
    let mut write = ctx
        .handle()
        .guarded(body)
        .bind("id", &id)
        .bind("procedure", &template.id)
        .bind("procedure_code", &template.code)
        .bind("procedure_version", template.version)
        .bind("me", ctx.actor());
    for (index, step) in copied.iter().enumerate() {
        write = write.bind(format!("number{index}"), step.number);
        write = write.bind(format!("instruction{index}"), step.instruction.clone());
        write = write.bind(format!("label{index}"), step.check_label.clone());
    }
    write.run().await?;
    get(ctx, &id).await
}

pub async fn record(ctx: &Ctx, input: Recording) -> Result<Execution> {
    let text = input.text.trim();
    if text.is_empty() {
        return Err(AppError::new("field.required").on_field("text"));
    }
    if text.chars().count() > 2000 {
        return Err(AppError::new("procedures.too_long").on_field("text"));
    }
    let current = get(ctx, &input.id).await?;
    if current.row.state != "in_progress" {
        return Err(AppError::new("procedures.not_open").on_field("id"));
    }
    if another_person(ctx, &current.row) {
        return Err(AppError::new("procedures.not_the_operator").on_field("id"));
    }
    let Some(step) = current
        .steps
        .iter()
        .find(|step| step.number == input.number)
    else {
        return Err(AppError::new("procedures.no_such_step").on_field("number"));
    };
    if step.text.is_some() {
        return Err(AppError::new("procedures.already_checked").on_field("number"));
    }
    ctx.handle()
        .guarded(
            "UPDATE procedure_execution_step SET
                 check_text = $text, recorded_by = type::record('app_user', $me)
             WHERE execution = type::record('procedure_execution', $id) AND number = $number",
        )
        .bind("id", &current.row.id)
        .bind("number", input.number)
        .bind("text", text.to_string())
        .bind("me", ctx.actor())
        .run()
        .await?;
    get(ctx, &current.row.id).await
}

async fn move_to(ctx: &Ctx, id: &str, from: &str, to: &str, by: &str) -> Result<Execution> {
    let current = row(ctx.handle(), id).await?;
    if current.state != from {
        return Err(AppError::new("procedures.cannot_move").on_field("id"));
    }
    // The states are bound. The field is a name, which cannot be: it is one
    // of the three this file's callers write as literals.
    ctx.handle()
        .guarded(format!(
            "UPDATE type::record('procedure_execution', $id) SET
                 state = $to, {by} = type::record('app_user', $me)
             WHERE state = $from"
        ))
        .bind("id", &current.id)
        .bind("me", ctx.actor())
        .bind("to", to)
        .bind("from", from)
        .run()
        .await?;
    get(ctx, &current.id).await
}

pub async fn complete(ctx: &Ctx, id: &str) -> Result<Execution> {
    let current = get(ctx, id).await?;
    if another_person(ctx, &current.row) {
        return Err(AppError::new("procedures.not_the_operator").on_field("id"));
    }
    if current.steps.iter().any(|step| step.text.is_none()) {
        return Err(AppError::new("procedures.unchecked").on_field("id"));
    }
    move_to(ctx, id, "in_progress", "completed", "completed_by").await
}

pub async fn review(ctx: &Ctx, id: &str) -> Result<Execution> {
    let current = row(ctx.handle(), id).await?;
    if !another_person(ctx, &current) {
        return Err(AppError::new("procedures.four_eyes").on_field("id"));
    }
    move_to(ctx, id, "completed", "reviewed", "reviewed_by").await
}

pub async fn approve(ctx: &Ctx, id: &str) -> Result<Execution> {
    let current = row(ctx.handle(), id).await?;
    if !another_person(ctx, &current) {
        return Err(AppError::new("procedures.four_eyes").on_field("id"));
    }
    move_to(ctx, id, "reviewed", "approved", "approved_by").await
}
