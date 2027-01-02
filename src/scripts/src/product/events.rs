use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event::{Event, SubscriberDef};

use super::drafts::{approved, shown};
use super::run::{Recorded, as_object, ended_name, execute, write_run};
use super::{here, offered, owner, registry};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Subscribing {
    id: String,
    event: String,
}

pub(super) async fn subscribe(ctx: &Ctx, asked: Subscribing) -> Result<serde_json::Value> {
    here()?;
    owner(ctx)?;
    let _ = approved(ctx.handle(), &asked.id).await?;
    let event = asked.event.trim();
    // A dotted name is not enough. Only an event this build raises is one a
    // script may listen for; anything else would be a subscription that never
    // runs, or a name a later raise could start by accident.
    if !registry()?.event_declared(event) {
        return Err(AppError::new("scripts.no_such_event").on_field("event"));
    }
    ctx.handle()
        .guarded(
            "CREATE type::record('script_subscription', $id) SET
                 script = $script, event = $event, asked_by = $askers;",
        )
        .bind("id", xlarge_platform::ids::new_id())
        .bind("script", &asked.id)
        .bind("askers", ctx.set_going_by())
        .bind("event", event)
        .run()
        .await?;
    shown(ctx.handle(), &asked.id).await
}

/// The claim is the run. Inserted before the script starts, under a unique
/// index on `(script, event)`, so two deliveries cannot both pass this and
/// a retry that finds the row does not run the side effects again.
async fn claim(handle: &Handle, script: &str, event: &str) -> Result<bool> {
    let inserted = handle
        .guarded("CREATE type::record('script_claim', $id) SET script = $script, event = $event;")
        .bind("id", xlarge_platform::ids::new_id())
        .bind("script", script)
        .bind("event", event)
        .run()
        .await;
    match inserted {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

async fn fill_claim(
    handle: &Handle,
    script: &str,
    event: &str,
    run: &str,
    ended: &str,
) -> Result<()> {
    handle
        .guarded(
            "UPDATE script_claim SET
                 run = IF $run = '' THEN NONE ELSE $run END,
                 ended = $ended
             WHERE script = $script AND event = $event;",
        )
        .bind("script", script)
        .bind("event", event)
        .bind("run", run)
        .bind("ended", ended)
        .run()
        .await?;
    Ok(())
}

async fn deliver(ctx: &Ctx, event: Event) -> Result<()> {
    if !offered() {
        return Ok(());
    }
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT script, asked_by FROM script_subscription WHERE event = $event")
        .bind(("event", event.name.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let too_deep = event.script_depth >= 3;
    if too_deep {
        tracing::warn!(
            event = event.name.as_str(),
            depth = event.script_depth,
            "a script run past depth three was refused"
        );
    }
    let depth = u32::try_from(event.script_depth + 1).unwrap_or(3);
    for row in rows {
        let Some(script) = row.get("script").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Ok(mut version) = approved(ctx.handle(), script).await else {
            continue;
        };
        if !claim(ctx.handle(), script, &event.id).await? {
            continue;
        }
        if too_deep {
            let run_id = xlarge_platform::ids::new_id();
            write_run(
                ctx,
                &Recorded {
                    id: &run_id,
                    script,
                    n: version.n,
                    input: as_object(event.payload.clone()),
                    answer: serde_json::json!({}),
                    log: &[],
                    elapsed: 0,
                    ended: "depth",
                    event: &event.id,
                },
            )
            .await?;
            fill_claim(ctx.handle(), script, &event.id, &run_id, "depth").await?;
            continue;
        }
        if let Some(people) = row["asked_by"].as_array() {
            version.authors.get_or_insert_default().extend(
                people
                    .iter()
                    .filter_map(|id| id.as_str().map(str::to_owned)),
            );
        }
        let origin = ctx
            .clone()
            .with_missing_history(!row["asked_by"].is_array() || version.authors.is_none());
        match execute(
            &origin,
            script,
            &version,
            event.payload.clone(),
            depth,
            Some(&event.id),
        )
        .await
        {
            Ok((outcome, run_id)) => {
                fill_claim(
                    ctx.handle(),
                    script,
                    &event.id,
                    &run_id,
                    ended_name(outcome.ended),
                )
                .await?;
            }
            Err(_) => {
                fill_claim(ctx.handle(), script, &event.id, "", "error").await?;
            }
        }
    }
    Ok(())
}

pub fn subscriber() -> SubscriberDef {
    SubscriberDef {
        name: "scripts.on_event",
        event: "*",
        summary: "Run an approved script subscribed to this event, once, as the script",
        handler: |ctx, event| Box::pin(async move { deliver(&ctx, event).await }),
    }
}
