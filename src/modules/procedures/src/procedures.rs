//! A versioned procedure. Steps are numbered as they are added, and an
//! active one takes no more. A new version is a new row.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{Filter, NewProcedure, NewStep, Procedure, ProcedureRow, StepRow};

const FIELDS: &str = "record::id(id) AS id, code, version, name, state";

const STEP: &str = "number, instruction, check_label";

const MOST: usize = 40;

fn limited(text: &str, max: usize, field: &'static str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::new("field.required").on_field(field));
    }
    if text.chars().count() > max {
        return Err(AppError::new("procedures.too_long").on_field(field));
    }
    Ok(text.to_string())
}

/// `instruction | check`, one step a line, in the order they are numbered.
pub fn steps_of(text: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((instruction, check)) = line.split_once('|') else {
            return Err(AppError::new("procedures.bad_step").on_field("steps"));
        };
        out.push((
            limited(instruction, 2000, "steps")?,
            limited(check, 200, "steps")?,
        ));
        if out.len() > MOST {
            return Err(AppError::new("procedures.too_long").on_field("steps"));
        }
    }
    if out.is_empty() {
        return Err(AppError::new("field.required").on_field("steps"));
    }
    Ok(out)
}

pub async fn row(handle: &Handle, id: &str) -> Result<ProcedureRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('procedure', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<ProcedureRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("procedures.no_such_procedure").with("id", id))
}

pub async fn steps(handle: &Handle, id: &str) -> Result<Vec<StepRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {STEP} FROM procedure_step \
             WHERE procedure = type::record('procedure', $id) ORDER BY number ASC"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Procedure> {
    let row = row(ctx.handle(), id).await?;
    let steps = steps(ctx.handle(), &row.id).await?;
    Ok(Procedure {
        draft: row.state == "draft",
        active: row.state == "active",
        row,
        steps,
    })
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<ProcedureRow>> {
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
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "procedure",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ProcedureRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

async fn versions(handle: &Handle, code: &str) -> Result<Vec<i64>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE version FROM procedure WHERE code = $code")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn draft_open(handle: &Handle, code: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM procedure \
             WHERE code = $code AND state = 'draft' ORDER BY id LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!ids.is_empty())
}

fn write_steps(body: &mut String, steps: &[(String, String)]) {
    for index in 0..steps.len() {
        body.push_str(&format!(
            "CREATE procedure_step SET procedure = type::record('procedure', $id), \
             number = $number{index}, instruction = $instruction{index}, \
             check_label = $label{index};"
        ));
    }
}

fn bind_steps<'a>(
    mut write: xlarge_platform::db::Guarded<'a>,
    steps: &[(String, String)],
) -> xlarge_platform::db::Guarded<'a> {
    for (index, (instruction, check)) in steps.iter().enumerate() {
        let number = i64::try_from(index + 1).unwrap_or(i64::MAX);
        write = write.bind(format!("number{index}"), number);
        write = write.bind(format!("instruction{index}"), instruction.clone());
        write = write.bind(format!("label{index}"), check.clone());
    }
    write
}

pub async fn open(ctx: &Ctx, input: NewProcedure) -> Result<Procedure> {
    let code = limited(&input.code, 40, "code")?;
    let name = limited(&input.name, 200, "name")?;
    let steps = steps_of(&input.steps)?;
    if !versions(ctx.handle(), &code).await?.is_empty() {
        return Err(AppError::new("procedures.code_taken").on_field("code"));
    }
    let id = ids::new_id();
    let mut body = String::from(
        "CREATE type::record('procedure', $id) SET
             code = $code, version = 1, name = $name, state = 'draft',
             created_by = type::record('app_user', $me);",
    );
    write_steps(&mut body, &steps);
    let write = ctx
        .handle()
        .guarded(body)
        .bind("id", &id)
        .bind("code", &code)
        .bind("name", &name)
        .bind("me", ctx.actor());
    bind_steps(write, &steps).run().await?;
    get(ctx, &id).await
}

pub async fn add_step(ctx: &Ctx, input: NewStep) -> Result<Procedure> {
    let instruction = limited(&input.instruction, 2000, "instruction")?;
    let check = limited(&input.check, 200, "check")?;
    let current = row(ctx.handle(), &input.id).await?;
    if current.state != "draft" {
        return Err(AppError::new("procedures.active").on_field("id"));
    }
    let have = steps(ctx.handle(), &current.id).await?;
    let number = have.len() + 1;
    if number > MOST {
        return Err(AppError::new("procedures.too_long").on_field("instruction"));
    }
    ctx.handle()
        .guarded(
            "CREATE procedure_step SET procedure = type::record('procedure', $id), \
             number = $number, instruction = $instruction, check_label = $label",
        )
        .bind("id", &current.id)
        .bind("number", i64::try_from(number).unwrap_or(i64::MAX))
        .bind("instruction", &instruction)
        .bind("label", &check)
        .run()
        .await?;
    get(ctx, &current.id).await
}

pub async fn activate(ctx: &Ctx, id: &str) -> Result<Procedure> {
    let current = row(ctx.handle(), id).await?;
    if current.state != "draft" {
        return Err(AppError::new("procedures.cannot_move").on_field("id"));
    }
    if steps(ctx.handle(), &current.id).await?.is_empty() {
        return Err(AppError::new("procedures.no_steps").on_field("id"));
    }
    ctx.handle()
        .guarded("UPDATE type::record('procedure', $id) SET state = 'active' WHERE state = 'draft'")
        .bind("id", &current.id)
        .run()
        .await?;
    get(ctx, &current.id).await
}

/// The next version, a draft, with this version's steps copied onto it.
pub async fn revise(ctx: &Ctx, id: &str) -> Result<Procedure> {
    let current = row(ctx.handle(), id).await?;
    if draft_open(ctx.handle(), &current.code).await? {
        return Err(AppError::new("procedures.draft_open").on_field("id"));
    }
    let copied = steps(ctx.handle(), &current.id).await?;
    if copied.is_empty() {
        return Err(AppError::new("procedures.no_steps").on_field("id"));
    }
    let next = versions(ctx.handle(), &current.code)
        .await?
        .into_iter()
        .max()
        .unwrap_or(0)
        + 1;
    let steps: Vec<(String, String)> = copied
        .into_iter()
        .map(|step| (step.instruction, step.check_label))
        .collect();
    let id = ids::new_id();
    let mut body = String::from(
        "CREATE type::record('procedure', $id) SET
             code = $code, version = $version, name = $name, state = 'draft',
             created_by = type::record('app_user', $me);",
    );
    write_steps(&mut body, &steps);
    let write = ctx
        .handle()
        .guarded(body)
        .bind("id", &id)
        .bind("code", &current.code)
        .bind("version", next)
        .bind("name", &current.name)
        .bind("me", ctx.actor());
    bind_steps(write, &steps).run().await?;
    get(ctx, &id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_in_order_and_a_line_without_a_check_is_refused() {
        let steps = steps_of("Weigh the sample | Weight\nRecord | Temperature").expect("steps");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].0, "Weigh the sample");
        assert_eq!(steps[1].1, "Temperature");
        assert!(steps_of("no check").is_err());
        assert!(steps_of("").is_err());
    }
}
