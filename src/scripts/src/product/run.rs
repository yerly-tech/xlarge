use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;

use crate::engine::{
    Ended, Limits, MOST_CALLS, MOST_OPERATIONS, Outcome, WALL_SECS, run, version_digest,
};
use crate::runs::admit;

use super::drafts::{Version, approved};
use super::{Door, build, here, out, registry};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Running {
    id: String,
    #[serde(default)]
    input: serde_json::Value,
}

fn limits_of(row: &Version) -> Limits {
    Limits {
        operations: u64::try_from(row.operations).unwrap_or(MOST_OPERATIONS),
        wall: Duration::from_millis(u64::try_from(row.wall_ms).unwrap_or(WALL_SECS * 1000)),
        calls: u32::try_from(row.calls).unwrap_or(MOST_CALLS),
        ..Limits::default()
    }
}

pub(super) fn ended_name(ended: Ended) -> &'static str {
    match ended {
        Ended::Ok => "ok",
        Ended::Operations => "operations",
        Ended::Time => "time",
        Ended::Memory => "memory",
        Ended::Depth => "depth",
        Ended::Calls => "calls",
        Ended::Refused => "refused",
        Ended::Error => "error",
    }
}

pub(super) async fn execute(
    ctx: &Ctx,
    script_id: &str,
    version: &Version,
    input: serde_json::Value,
    depth: u32,
    event: Option<&str>,
) -> Result<(Outcome, String)> {
    if version_digest(&version.text, &version.grants) != version.digest {
        return Err(AppError::new("scripts.digest_mismatch"));
    }
    let registry = registry()?;
    let setup = version.authors.clone().unwrap_or_default();
    let script_ctx = ctx.as_configured_script(script_id, version.grants.clone(), setup);
    let handle = tokio::runtime::Handle::current();
    let door = Door {
        handle: handle.clone(),
        ctx: script_ctx,
        registry,
        depth,
    };
    let asked = ctx.asked().len();
    let text = version.text.clone();
    let limits = limits_of(version);
    let now = build()?.now;
    let given = input.clone();
    // Two seats a workspace, eight in the process. Past that, this run waits.
    // The seat is held for the whole evaluation, then returned.
    let _seat = admit(ctx.tenant().as_str()).await;
    // The row is written for a run that stops, not only for one that returns
    // an answer. A crash before this still leaves the claim, which the screen
    // lists once it is old.
    let started = std::time::Instant::now();
    let mut outcome =
        match tokio::task::spawn_blocking(move || run(limits, now, &text, given, Arc::new(door)))
            .await
        {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(err)) => Outcome {
                answer: serde_json::json!({ "code": err.code }),
                log: vec![err.code],
                ended: Ended::Error,
                elapsed: started.elapsed(),
                waits: 0,
            },
            Err(_) => Outcome {
                answer: serde_json::json!({ "code": "scripts.stopped" }),
                log: vec!["scripts.stopped".to_string()],
                ended: Ended::Error,
                elapsed: started.elapsed(),
                waits: 0,
            },
        };
    say_what_waits(&mut outcome, ctx.asked().len() - asked);
    let run_id = xlarge_platform::ids::new_id();
    let event_id = event.unwrap_or("");
    write_run(
        ctx,
        &Recorded {
            id: &run_id,
            script: script_id,
            n: version.n,
            input: as_object(input),
            answer: as_object(outcome.answer.clone()),
            log: &outcome.log,
            elapsed: i64::try_from(outcome.elapsed.as_millis()).unwrap_or(0),
            ended: ended_name(outcome.ended),
            event: event_id,
        },
    )
    .await?;
    Ok((outcome, run_id))
}

/// The calls of a run that asked for an approval stored nothing. The run ended
/// as it ended, and what waits is said on it and in its log. The call that ran
/// the script waits for the same requests (`Ctx::as_script`).
fn say_what_waits(outcome: &mut Outcome, waits: usize) {
    outcome.waits = waits;
    if waits > 0 {
        outcome.log.push("approvals.write_waiting".to_string());
    }
}

pub(super) struct Recorded<'a> {
    pub(super) id: &'a str,
    pub(super) script: &'a str,
    pub(super) n: i64,
    pub(super) input: serde_json::Value,
    pub(super) answer: serde_json::Value,
    pub(super) log: &'a [String],
    pub(super) elapsed: i64,
    pub(super) ended: &'a str,
    pub(super) event: &'a str,
}

pub(super) async fn write_run(ctx: &Ctx, row: &Recorded<'_>) -> Result<()> {
    ctx.handle()
        .guarded(
            "CREATE type::record('script_run', $id) SET
                 script = $script, n = $n, who = $who, input = $input,
                 answer = $answer, log = $log, elapsed_ms = $elapsed,
                 ended = $ended,
                 event = IF $event = '' THEN NONE ELSE $event END;",
        )
        .bind("id", row.id)
        .bind("script", row.script)
        .bind("n", row.n)
        .bind(
            "who",
            if row.event.is_empty() {
                ctx.actor()
            } else {
                "system"
            },
        )
        .bind("input", &row.input)
        .bind("answer", &row.answer)
        .bind("log", row.log)
        .bind("elapsed", row.elapsed)
        .bind("ended", row.ended)
        .bind("event", row.event)
        .run()
        .await?;
    Ok(())
}

pub(super) fn as_object(value: serde_json::Value) -> serde_json::Value {
    if value.is_object() {
        value
    } else {
        serde_json::json!({ "value": value })
    }
}

/// Run `source` as `script:<name>`, granted exactly `grants`, through the
/// same door an owner's script uses. Does not ask that scripts be switched
/// on, and does not ask for an approved version: this is the product's own
/// robot, not a program the owner wrote (spec 174). A grant that is not
/// script-safe, or that waits on a person, is refused before it runs.
pub async fn run_narrow(
    ctx: &Ctx,
    name: &str,
    grants: Vec<String>,
    source: &str,
    input: serde_json::Value,
) -> Result<Outcome> {
    let registry = registry()?;
    for grant in &grants {
        let def = registry.get(grant)?;
        if !def.script_safe || def.confirm {
            return Err(AppError::new("scripts.not_for_a_script").with("action", grant.as_str()));
        }
    }
    let current = event::script_depth();
    if current >= 3 {
        return Err(AppError::new("scripts.too_deep"));
    }
    let script_ctx = ctx.as_script(name, grants);
    let handle = tokio::runtime::Handle::current();
    let door = Door {
        handle,
        ctx: script_ctx,
        registry,
        depth: current + 1,
    };
    let asked = ctx.asked().len();
    let text = source.to_string();
    let given = input.clone();
    let limits = Limits::default();
    let now = build()?.now;
    let _seat = admit(ctx.tenant().as_str()).await;
    let started = std::time::Instant::now();
    let mut outcome =
        match tokio::task::spawn_blocking(move || run(limits, now, &text, given, Arc::new(door)))
            .await
        {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(err)) => Outcome {
                answer: serde_json::json!({ "code": err.code }),
                log: vec![err.code],
                ended: Ended::Error,
                elapsed: started.elapsed(),
                waits: 0,
            },
            Err(_) => Outcome {
                answer: serde_json::json!({ "code": "scripts.stopped" }),
                log: vec!["scripts.stopped".to_string()],
                ended: Ended::Error,
                elapsed: started.elapsed(),
                waits: 0,
            },
        };
    say_what_waits(&mut outcome, ctx.asked().len() - asked);
    let run_id = xlarge_platform::ids::new_id();
    write_run(
        ctx,
        &Recorded {
            id: &run_id,
            script: name,
            n: 0,
            input: as_object(input),
            answer: as_object(outcome.answer.clone()),
            log: &outcome.log,
            elapsed: i64::try_from(outcome.elapsed.as_millis()).unwrap_or(0),
            ended: ended_name(outcome.ended),
            event: "",
        },
    )
    .await?;
    Ok(outcome)
}

pub(super) async fn run_now(ctx: &Ctx, asked: Running) -> Result<serde_json::Value> {
    here()?;
    let version = approved(ctx.handle(), &asked.id).await?;
    let input = if asked.input.is_null() {
        serde_json::json!({})
    } else {
        asked.input
    };
    // A person is at depth 0 and this run is 1. A script that got here is
    // already at some depth, and the next one is one deeper. Three is the
    // last that runs; a fourth is refused before it takes a thread.
    let current = event::script_depth();
    if current >= 3 {
        return Err(AppError::new("scripts.too_deep"));
    }
    let (outcome, _) = execute(ctx, &asked.id, &version, input.clone(), current + 1, None).await?;
    out(serde_json::json!({
        "ended": format!("{:?}", outcome.ended).to_lowercase(),
        "answer": outcome.answer,
        "log": outcome.log,
        "elapsedMs": outcome.elapsed.as_millis(),
        "waiting": outcome.waits,
    }))
}
