//! A batch record against a manufacturing order (spec 144).
//!
//! A procedure is released once and then takes no further step. Opening a
//! record copies those steps and the procedure's code and version. The
//! server says whether a recorded number is outside the limits. Somebody
//! else verifies the step, and a verified step is kept.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::making;
use crate::model::{
    At, Batch, BatchRow, BatchStep, NewProcedure, NewProcedureStep, OpenBatch, Procedure,
    ProcedureRow, ProcedureStep, RecordedStep, VerifiedStep,
};

const PROCEDURE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, code, name, state, version";
const PROCEDURE_STEP_FIELDS: &str = "number, instruction, required, min_value, max_value";
const BATCH_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(of_order) AS order, \
     of_order.code AS order_code, procedure_code, procedure_version, state, version";
const BATCH_STEP_FIELDS: &str = "number, instruction, required, min_value, max_value, value, \
     out_of_spec, \
     IF recorded_by = NONE THEN NONE ELSE record::id(recorded_by) END AS recorded_by, \
     verified, \
     IF verified_by = NONE THEN NONE ELSE record::id(verified_by) END AS verified_by";

fn limited(text: &str, max: usize, code: &str, field: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(AppError::new(code).on_field(field));
    }
    Ok(text.to_string())
}

fn stale() -> AppError {
    AppError::conflict("manufacturing.stale").on_field("version")
}

async fn procedure_row(handle: &Handle, id: &str) -> Result<ProcedureRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PROCEDURE_FIELDS} FROM type::record('mfg_batch_procedure', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<ProcedureRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("manufacturing.no_such_procedure").on_field("id"))
}

async fn procedure_by_code(handle: &Handle, code: &str) -> Result<ProcedureRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PROCEDURE_FIELDS} FROM mfg_batch_procedure \
             WHERE code = string::uppercase(string::trim($code)) {READ_AND}"
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ProcedureRow> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_procedure").on_field("procedure"))
}

async fn procedure_steps(handle: &Handle, id: &str) -> Result<Vec<ProcedureStep>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PROCEDURE_STEP_FIELDS} FROM mfg_batch_procedure_step \
             WHERE procedure = type::record('mfg_batch_procedure', $id) {READ_AND} ORDER BY number"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn has_steps(steps: &[ProcedureStep]) -> Result<()> {
    if steps.is_empty() {
        return Err(AppError::new("manufacturing.no_steps").on_field("instruction"));
    }
    Ok(())
}

fn procedure(row: ProcedureRow, steps: Vec<ProcedureStep>) -> Procedure {
    let draft = row.state == "draft";
    Procedure {
        releasable: draft && has_steps(&steps).is_ok(),
        row,
        draft,
        steps,
    }
}

pub async fn procedures(handle: &Handle) -> Result<Vec<ProcedureRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PROCEDURE_FIELDS} FROM mfg_batch_procedure WHERE {READ_IN} ORDER BY code"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn procedure_one(handle: &Handle, id: &str) -> Result<Procedure> {
    let row = procedure_row(handle, id).await?;
    let steps = procedure_steps(handle, id).await?;
    Ok(procedure(row, steps))
}

pub async fn add_procedure(handle: &Handle, input: NewProcedure) -> Result<Procedure> {
    let company_id = company::write_company(handle, None)?;
    let code = limited(&input.code, 40, "manufacturing.say_code", "code")?;
    let name = limited(&input.name, 200, "manufacturing.say_procedure_name", "name")?;
    let id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM mfg_batch_procedure \
                 WHERE code = string::uppercase(string::trim($code)) AND company = type::record('company', $company)) > 0 {
                 THROW '{\"code\":\"manufacturing.procedure_taken\",\"field\":\"code\"}'
             };
             CREATE type::record('mfg_batch_procedure', $id) SET company = type::record('company', $company), code = $code, name = $name;",
        )
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("code", code)
        .bind("name", name)
        .run()
        .await?;
    procedure_one(handle, &id).await
}

pub async fn add_step(handle: &Handle, input: NewProcedureStep) -> Result<Procedure> {
    let instruction = limited(
        &input.instruction,
        2000,
        "manufacturing.say_instruction",
        "instruction",
    )?;
    if input
        .min_value
        .zip(input.max_value)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(AppError::new("manufacturing.bad_limits").on_field("minValue"));
    }
    let was = procedure_row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if was.state != "draft" {
        return Err(AppError::new("manufacturing.procedure_released").on_field("procedure"));
    }
    if was.version != input.version {
        return Err(stale());
    }
    let steps = procedure_steps(handle, &was.id).await?;
    let number = steps.len() as i64 + 1;
    if number > 40 {
        return Err(AppError::new("manufacturing.too_many_steps").on_field("instruction"));
    }
    let step = ids::new_id();
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_batch_procedure', $id) SET
                 version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };
             CREATE type::record('mfg_batch_procedure_step', $step) SET
                 company = type::record('company', $company),
                 procedure = type::record('mfg_batch_procedure', $id),
                 number = $number, instruction = $instruction, required = $required,
                 min_value = IF $has_min THEN <decimal>$min ELSE NONE END,
                 max_value = IF $has_max THEN <decimal>$max ELSE NONE END;",
        )
        .bind("id", &was.id)
        .bind("company", &was.company)
        .bind("version", input.version)
        .bind("step", &step)
        .bind("number", number)
        .bind("instruction", instruction)
        .bind("required", input.required)
        .bind("has_min", input.min_value.is_some())
        .bind(
            "min",
            input.min_value.map(|value| value.to_string()).unwrap_or_default(),
        )
        .bind("has_max", input.max_value.is_some())
        .bind(
            "max",
            input.max_value.map(|value| value.to_string()).unwrap_or_default(),
        )
        .run()
        .await?;
    procedure_one(handle, &was.id).await
}

pub async fn release(handle: &Handle, at: At) -> Result<Procedure> {
    let was = procedure_row(handle, &at.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if was.state != "draft" {
        return Err(AppError::new("manufacturing.procedure_released").on_field("state"));
    }
    if was.version != at.version {
        return Err(stale());
    }
    has_steps(&procedure_steps(handle, &was.id).await?)?;
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_batch_procedure', $id) SET
                 state = 'released', version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &was.id)
        .bind("version", at.version)
        .run()
        .await?;
    procedure_one(handle, &was.id).await
}

pub(crate) async fn order_of(handle: &Handle, typed: &str) -> Result<crate::model::OrderRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM mfg_order WHERE code = $code {READ_AND}"
        ))
        .bind(("code", typed.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    if let Some(id) = found.into_iter().next() {
        return making::order_row(handle, &id).await;
    }
    if typed.contains('-') {
        return Err(AppError::not_found("manufacturing.no_such_order").on_field("order"));
    }
    making::order_row(handle, typed.trim()).await
}

async fn batch_row(handle: &Handle, id: &str) -> Result<BatchRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {BATCH_FIELDS} FROM type::record('mfg_batch', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<BatchRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("manufacturing.no_such_batch").on_field("id"))
}

async fn batch_steps(handle: &Handle, id: &str) -> Result<Vec<BatchStep>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {BATCH_STEP_FIELDS} FROM mfg_batch_step \
             WHERE batch = type::record('mfg_batch', $id) {READ_AND} ORDER BY number"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn missing(steps: &[BatchStep]) -> usize {
    steps
        .iter()
        .filter(|step| step.required && step.value.is_none())
        .count()
}

fn batch(row: BatchRow, steps: Vec<BatchStep>) -> Batch {
    let open = row.state == "open";
    Batch {
        finishable: open && missing(&steps) == 0,
        row,
        open,
        steps,
    }
}

pub async fn batches(handle: &Handle) -> Result<Vec<BatchRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {BATCH_FIELDS} FROM mfg_batch WHERE {READ_IN} ORDER BY created_at DESC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn batch_one(handle: &Handle, id: &str) -> Result<Batch> {
    let row = batch_row(handle, id).await?;
    let steps = batch_steps(handle, &row.id).await?;
    Ok(batch(row, steps))
}

pub async fn open(ctx: &Ctx, input: OpenBatch) -> Result<Batch> {
    let procedure = procedure_by_code(ctx.handle(), &input.procedure).await?;
    if procedure.state != "released" {
        return Err(AppError::new("manufacturing.procedure_not_released").on_field("procedure"));
    }
    let steps = procedure_steps(ctx.handle(), &procedure.id).await?;
    if steps.is_empty() {
        return Err(AppError::new("manufacturing.no_steps").on_field("procedure"));
    }
    let order = order_of(ctx.handle(), &input.order).await?;
    company::write_company(ctx.handle(), Some(&order.company))?;
    if procedure.company != order.company {
        return Err(AppError::forbidden("manufacturing.company_mismatch").on_field("procedure"));
    }
    if order.state == "cancelled" {
        return Err(AppError::new("manufacturing.order_cancelled").on_field("order"));
    }
    let id = ids::new_id();
    let copied: Vec<serde_json::Value> = steps
        .iter()
        .map(|step| {
            serde_json::json!({
                "id": ids::new_id(),
                "number": step.number,
                "instruction": step.instruction,
                "required": step.required,
                "min": step.min_value.map(|value| value.to_string()),
                "max": step.max_value.map(|value| value.to_string()),
            })
        })
        .collect();
    ctx.handle()
        .guarded(
            "LET $open = (SELECT VALUE id FROM mfg_batch \
                 WHERE of_order = type::record('mfg_order', $order) AND state = 'open');
             IF array::len($open) > 0 { THROW '{\"code\":\"manufacturing.batch_open\",\"field\":\"order\"}' };
             CREATE type::record('mfg_batch', $id) SET
                 company = type::record('company', $company),
                 of_order = type::record('mfg_order', $order),
                 procedure = type::record('mfg_batch_procedure', $procedure),
                 procedure_code = $procedure_code,
                 procedure_version = $procedure_version,
                 opened_by = type::record('app_user', $by);
             FOR $step IN $steps {
                 CREATE type::record('mfg_batch_step', $step.id) SET
                     company = type::record('company', $company),
                     batch = type::record('mfg_batch', $id),
                     number = $step.number, instruction = $step.instruction,
                     required = $step.required,
                     min_value = IF ($step.min ?? NONE) = NONE THEN NONE ELSE type::decimal($step.min) END,
                     max_value = IF ($step.max ?? NONE) = NONE THEN NONE ELSE type::decimal($step.max) END;
             };",
        )
        .bind("id", &id)
        .bind("company", &order.company)
        .bind("order", &order.id)
        .bind("procedure", &procedure.id)
        .bind("procedure_code", &procedure.code)
        .bind("procedure_version", procedure.version)
        .bind("by", &ctx.principal().user)
        .bind("steps", copied)
        .run()
        .await?;
    batch_one(ctx.handle(), &id).await
}

fn outside(value: Decimal, min: Option<Decimal>, max: Option<Decimal>) -> bool {
    min.is_some_and(|min| value < min) || max.is_some_and(|max| value > max)
}

async fn open_batch(handle: &Handle, id: &str, version: i64) -> Result<Batch> {
    let row = batch_row(handle, id).await?;
    if row.state != "open" {
        return Err(AppError::new("manufacturing.batch_done").on_field("state"));
    }
    if row.version != version {
        return Err(stale());
    }
    let steps = batch_steps(handle, id).await?;
    Ok(batch(row, steps))
}

fn recordable(step: &BatchStep) -> Result<()> {
    if step.verified {
        return Err(AppError::new("manufacturing.step_kept"));
    }
    Ok(())
}

fn verifiable(ctx: &Ctx, step: &BatchStep) -> Result<()> {
    if step.value.is_none() {
        return Err(AppError::new("manufacturing.step_not_recorded").on_field("number"));
    }
    if step.recorded_by.as_deref() == Some(ctx.principal().user.as_str()) {
        return Err(AppError::new("manufacturing.own_step").on_field("step"));
    }
    recordable(step)
}

pub(crate) async fn screen(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let current = batch_one(ctx.handle(), id).await?;
    let mut data = crate::actions::out(&current)?;
    let choices = |verify: bool| {
        current
            .steps
            .iter()
            .filter(|step| {
                current.open
                    && if verify {
                        verifiable(ctx, step)
                    } else {
                        recordable(step)
                    }
                    .is_ok()
            })
            .map(|step| serde_json::json!({"number":step.number,"label":format!("#{} {}",step.number,step.instruction)}))
            .collect::<Vec<_>>()
    };
    data["recordable"] = serde_json::json!(choices(false));
    data["verifiable"] = serde_json::json!(choices(true));
    Ok(data)
}

pub async fn record(ctx: &Ctx, input: RecordedStep) -> Result<Batch> {
    let current = open_batch(ctx.handle(), &input.id, input.version).await?;
    company::write_company(ctx.handle(), Some(&current.row.company))?;
    let step = current
        .steps
        .iter()
        .find(|step| step.number == input.number)
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_step").on_field("number"))?;
    recordable(step)?;
    let out = outside(input.value, step.min_value, step.max_value);
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_batch', $id) SET version = version + 1
                 WHERE version = $version AND state = 'open' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };
             LET $found = (SELECT VALUE id FROM mfg_batch_step
                 WHERE batch = type::record('mfg_batch', $id) AND number = $number);
             IF array::len($found) = 0 { THROW '{\"code\":\"manufacturing.no_such_step\",\"field\":\"number\"}' };
             UPDATE mfg_batch_step SET value = <decimal>$value, out_of_spec = $oos,
                 recorded_by = type::record('app_user', $by)
             WHERE batch = type::record('mfg_batch', $id) AND number = $number;",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("number", input.number)
        .bind("value", input.value.to_string())
        .bind("oos", out)
        .bind("by", &ctx.principal().user)
        .run()
        .await?;
    batch_one(ctx.handle(), &input.id).await
}

pub async fn verify(ctx: &Ctx, input: VerifiedStep) -> Result<Batch> {
    let current = open_batch(ctx.handle(), &input.id, input.version).await?;
    company::write_company(ctx.handle(), Some(&current.row.company))?;
    let step = current
        .steps
        .iter()
        .find(|step| step.number == input.number)
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_step").on_field("number"))?;
    verifiable(ctx, step)?;
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_batch', $id) SET version = version + 1
                 WHERE version = $version AND state = 'open' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };
             LET $found = (SELECT VALUE id FROM mfg_batch_step
                 WHERE batch = type::record('mfg_batch', $id) AND number = $number);
             IF array::len($found) = 0 { THROW '{\"code\":\"manufacturing.no_such_step\",\"field\":\"number\"}' };
             UPDATE mfg_batch_step SET verified = true, verified_by = type::record('app_user', $by)
             WHERE batch = type::record('mfg_batch', $id) AND number = $number;",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("number", input.number)
        .bind("by", &ctx.principal().user)
        .run()
        .await?;
    batch_one(ctx.handle(), &input.id).await
}

pub async fn finish(ctx: &Ctx, at: At) -> Result<Batch> {
    let current = open_batch(ctx.handle(), &at.id, at.version).await?;
    company::write_company(ctx.handle(), Some(&current.row.company))?;
    let left = missing(&current.steps);
    if left > 0 {
        return Err(AppError::new("manufacturing.steps_open")
            .on_field("step")
            .with("left", left.to_string()));
    }
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_batch', $id) SET
                 state = 'done', version = version + 1
             WHERE version = $version AND state = 'open' RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    batch_one(ctx.handle(), &at.id).await
}
