use serde::Deserialize;
use serde_json::Value;
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::registry::Registry;

use super::run::after_write;
use super::{INTERRUPT_AFTER_MINUTES, WAIT_BYTES};

pub(super) async fn remember_wait(
    ctx: &Ctx,
    model: &str,
    id: &str,
    before: Option<&Value>,
    after: &Value,
) -> Result<()> {
    let after_json = serde_json::to_string(after).unwrap_or_default();
    let before_json = before.and_then(|value| serde_json::to_string(value).ok());
    let too_big = after_json.len() > WAIT_BYTES
        || after_json.is_empty()
        || before_json
            .as_ref()
            .is_some_and(|text| text.len() > WAIT_BYTES);
    if too_big {
        tracing::warn!(
            model,
            id,
            "an automation chain past the depth cap was too large to keep"
        );
        return Ok(());
    }
    tracing::warn!(
        model,
        id,
        "an automation chain stopped at the depth cap; the write waits for the next pass"
    );
    ctx.handle()
        .conn()
        .query(
            "CREATE automation_wait SET
                 model = $model, record_id = $id, before_json = $before,
                 after_json = $after, at = $at, asked_by = $asked_by, approval_chain = $chain, triggered_by = $trigger ?? NONE, unknown_origin = $unknown_origin",
        )
        .bind(("model", model.to_string()))
        .bind(("id", id.to_string()))
        .bind(("before", before_json))
        .bind(("after", after_json))
        .bind(("at", ctx.now()))
        .bind(("chain",ctx.handle().conn().approval_chain.as_ref().clone()))
        .bind(("trigger", ctx.handle().conn().triggered_by.clone()))
        .bind(("asked_by", ctx.set_going_by())).bind(("unknown_origin",ctx.handle().conn().unknown_origin))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

pub(super) async fn drain_waits(registry: &Registry, ctx: &Ctx) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct WaitRow {
        id: String,
        model: String,
        record_id: String,
        before_json: Option<String>,
        after_json: String,
        asked_by: Vec<String>,
        approval_chain: Option<Vec<String>>,
        triggered_by: Option<String>,
        unknown_origin: bool,
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, model, record_id, before_json, after_json,
                    asked_by ?? [] AS asked_by, approval_chain, triggered_by, unknown_origin ?? (asked_by = NONE) AS unknown_origin
             FROM automation_wait ORDER BY at ASC LIMIT 50",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<WaitRow> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        let after = serde_json::from_str::<Value>(&row.after_json);
        let before = match &row.before_json {
            Some(text) => match serde_json::from_str::<Value>(text) {
                Ok(value) => Some(value),
                Err(err) => {
                    tracing::warn!(error = %err, id = row.id.as_str(), "a waiting write could not be read");
                    delete_wait(ctx, &row.id).await?;
                    continue;
                }
            },
            None => None,
        };
        let Ok(after) = after else {
            tracing::warn!(id = row.id.as_str(), "a waiting write could not be read");
            delete_wait(ctx, &row.id).await?;
            continue;
        };
        // The pass is the machine's; the write it finishes was not.
        let ctx = &ctx
            .for_delivery(row.asked_by, row.triggered_by)
            .with_approval_chain(row.approval_chain.unwrap_or_default())
            .with_missing_history(row.unknown_origin);
        if let Err(err) = Box::pin(after_write(
            registry,
            ctx,
            &row.model,
            &row.record_id,
            before.as_ref(),
            &after,
        ))
        .await
        {
            tracing::error!(
                error = %err,
                id = row.id.as_str(),
                "a waiting automation write could not be run"
            );
            continue;
        }
        delete_wait(ctx, &row.id).await?;
    }
    Ok(())
}

async fn delete_wait(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("DELETE type::record('automation_wait', $id)")
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

pub(super) async fn sweep_started(ctx: &Ctx) -> Result<()> {
    let cutoff = ctx.now() - chrono::TimeDelta::minutes(INTERRUPT_AFTER_MINUTES);
    ctx.handle()
        .conn()
        .query(
            "UPDATE automation_run SET outcome = 'refused', detail = 'automation.interrupted'
             WHERE outcome = 'started' AND at < $cutoff",
        )
        .bind(("cutoff", cutoff))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}
