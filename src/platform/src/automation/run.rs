use chrono::{DateTime, TimeZone, Timelike, Utc};
use serde::Deserialize;
use serde_json::Value;
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::permission;
use crate::registry::Registry;

use super::actions::{add_activity, call_webhook, send_mail, send_sms};
use super::core::{armed, current_depth, current_guard};
use super::text::{clip, text_of};
use super::waits::{drain_waits, remember_wait, sweep_started};
use super::{
    ActionRow, DEPTH, GUARD, MAX_DEPTH, RuleRow, SKIPPED, date_due, record_json, write_field,
};

pub async fn after_write(
    registry: &Registry,
    ctx: &Ctx,
    model: &str,
    id: &str,
    before: Option<&Value>,
    after: &Value,
) -> Result<()> {
    if id.is_empty() || SKIPPED.contains(&model) || registry.rule_table(model).is_none() {
        return Ok(());
    }
    if !armed(ctx).await {
        return Ok(());
    }
    // The cap is after the arming check: a workspace whose schema is not
    // ready does not store a wait it will never run.
    if current_depth() >= MAX_DEPTH {
        return remember_wait(ctx, model, id, before, after).await;
    }
    let rules = load_rules(ctx, Some(model), &["created", "field"]).await?;
    for rule in rules {
        let Some(record) = seen_record(registry, ctx, &rule, model, id, after).await? else {
            continue;
        };
        let Some(key) = event_of(&rule, id, before, &record) else {
            continue;
        };
        let _ran = apply(registry, ctx, &rule, id, key, &record).await?;
    }
    Ok(())
}

/// Date rules whose day is today, and schedule rules whose slot is due.
/// Nothing due is `unchanged`, so a quiet pass does not fill the chain.
pub async fn due(registry: &Registry, ctx: &Ctx) -> Result<Value> {
    if !armed(ctx).await {
        return Ok(crate::registry::unchanged(serde_json::json!({ "ran": 0 })));
    }
    // Waits first, and only this once: a wait that itself hits the cap stays
    // for the next pass, so this pass cannot loop.
    drain_waits(registry, ctx).await?;
    sweep_started(ctx).await?;
    let mut ran = 0_i64;
    let rules = load_rules(ctx, None, &["date", "schedule"]).await?;
    let today = ctx.today();
    for rule in rules {
        if rule.trigger == "date" {
            ran += date_due(registry, ctx, &rule, &today).await?;
        } else if rule.trigger == "schedule" {
            ran += schedule_due(registry, ctx, &rule).await?;
        }
    }
    if ran == 0 {
        Ok(crate::registry::unchanged(serde_json::json!({ "ran": 0 })))
    } else {
        Ok(serde_json::json!({ "ran": ran }))
    }
}
pub(super) async fn apply(
    registry: &Registry,
    ctx: &Ctx,
    rule: &RuleRow,
    id: &str,
    key: String,
    record: &Value,
) -> Result<bool> {
    let mut stack = current_guard();
    if stack.iter().any(|one| one == &rule.id) {
        return Ok(false);
    }
    let depth = current_depth();
    if depth >= MAX_DEPTH {
        tracing::warn!(
            rule = rule.id.as_str(),
            "an automation rule stopped at the depth cap"
        );
        return Ok(false);
    }
    stack.push(rule.id.clone());
    let registry = registry.clone();
    let ctx = ctx.clone();
    let rule = rule.clone();
    let record = record.clone();
    // A rule is its author's standing word, not the agent's: what it sends
    // after an agent's write is sent as after anybody's (`gate::unfenced`).
    crate::gate::unfenced(GUARD.scope(
        stack,
        DEPTH.scope(
            depth + 1,
            apply_inside(registry, ctx, rule, id.to_string(), key, record),
        ),
    ))
    .await
}

async fn apply_inside(
    registry: Registry,
    ctx: Ctx,
    rule: RuleRow,
    id: String,
    key: String,
    record: Value,
) -> Result<bool> {
    let actions = load_actions(&ctx, &rule.id).await?;
    let author = author_of(&registry, &ctx, &rule, &record, &actions).await;
    // Claimed as started. `done` is written only after the actions finish,
    // so a crash in between is not a success. A later pass marks an old
    // `started` row refused.
    let outcome = if author.is_some() {
        "started"
    } else {
        "refused"
    };
    if !claim(&ctx, &rule, &id, &key, outcome, None).await? {
        return Ok(false);
    }
    let Some(author) = author else {
        audit(&ctx, &rule, &id, &key, "refused").await?;
        return Ok(true);
    };
    let ran = run_actions(
        &registry, &ctx, &author, &rule, &id, &key, &record, &actions,
    )
    .await;
    let waits = match ran {
        Ok(waits) => waits,
        Err(err) => {
            let detail = clip(&err.code, 200);
            let _ = set_outcome(&ctx, &rule.id, &key, "refused", Some(&detail)).await;
            audit(&ctx, &rule, &id, &key, "refused").await?;
            return Ok(true);
        }
    };
    // The rule has done its part and is not run again for this event. A write
    // of it that waits for an approval is said to wait, not to be made.
    let detail = waits.then_some("approvals.write_waiting");
    set_outcome(&ctx, &rule.id, &key, "done", detail).await?;
    let said = if waits { "waiting" } else { "done" };
    audit(&ctx, &rule, &id, &key, said).await?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn run_actions(
    registry: &Registry,
    ctx: &Ctx,
    author: &Ctx,
    rule: &RuleRow,
    id: &str,
    key: &str,
    record: &Value,
    actions: &[ActionRow],
) -> Result<bool> {
    let mut waits = false;
    for action in actions {
        match action.kind.as_str() {
            "write" => waits |= write_field(registry, ctx, author, rule, id, action).await?,
            "mail" => send_mail(ctx, author, rule, id, key, record, action).await?,
            "activity" => add_activity(registry, author, rule, action).await?,
            "webhook" => call_webhook(ctx, rule, id, record, action).await?,
            "sms" => send_sms(ctx, record, action).await?,
            _ => {}
        }
    }
    Ok(waits)
}
async fn schedule_due(registry: &Registry, ctx: &Ctx, rule: &RuleRow) -> Result<i64> {
    if registry.rule_table(&rule.model).is_none() {
        return Ok(0);
    }
    let now = ctx.now();
    let Some((slot, next)) = next_slot(rule, now, ctx.timezone()) else {
        return Ok(0);
    };
    let record = serde_json::json!({
        "id": "schedule",
        "at": now.to_rfc3339(),
    });
    let fresh = apply(registry, ctx, rule, "schedule", slot, &record).await?;
    advance(ctx, rule, next).await?;
    Ok(i64::from(fresh))
}

fn next_slot(
    rule: &RuleRow,
    now: DateTime<Utc>,
    timezone: &str,
) -> Option<(String, DateTime<Utc>)> {
    if let Some(every) = rule.every_seconds {
        if !(60..=31_622_400).contains(&every) {
            return None;
        }
        let due_at = rule.next_at.unwrap_or(now);
        if due_at > now {
            return None;
        }
        let step = chrono::TimeDelta::seconds(every);
        let mut next = due_at + step;
        if next <= now {
            next = now + step;
        }
        return Some((due_at.to_rfc3339(), next));
    }
    let hour = rule.at_hour?;
    if !(0..=23).contains(&hour) {
        return None;
    }
    let zone: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::UTC);
    let local = now.with_timezone(&zone);
    if local.hour() != hour as u32 {
        return None;
    }
    if rule.next_at.is_some_and(|next| next > now) {
        return None;
    }
    let slot = format!("{}T{hour:02}", local.format("%Y-%m-%d"));
    let next = next_day_at(zone, local.date_naive(), hour as u32)?;
    Some((slot, next))
}

/// The next instant at `hour` where the workspace is, on a later day than
/// `from`: a day that skips that hour is skipped, and one that repeats it
/// takes the first.
fn next_day_at(zone: chrono_tz::Tz, from: chrono::NaiveDate, hour: u32) -> Option<DateTime<Utc>> {
    let mut day = from.succ_opt()?;
    loop {
        let local = day.and_hms_opt(hour, 0, 0)?;
        match zone.from_local_datetime(&local) {
            chrono::LocalResult::Single(at) | chrono::LocalResult::Ambiguous(at, _) => {
                return Some(at.with_timezone(&Utc));
            }
            chrono::LocalResult::None => day = day.succ_opt()?,
        }
    }
}

async fn advance(ctx: &Ctx, rule: &RuleRow, next: DateTime<Utc>) -> Result<()> {
    // At the version this pass read: a row moved meanwhile is refused as
    // stale rather than answered as written (spec 072).
    ctx.handle()
        .conn()
        .query(
            "LET $moved = (UPDATE type::record('automation_rule', $id) SET
                 next_at = $next, version = $version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"automation.stale\",\"field\":\"version\"}'
             };
             RETURN $moved;",
        )
        .bind(("id", rule.id.clone()))
        .bind(("next", next))
        .bind(("version", rule.version))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

fn event_of(rule: &RuleRow, id: &str, before: Option<&Value>, after: &Value) -> Option<String> {
    if !rule.enabled || !filter_ok(rule, after) {
        return None;
    }
    match rule.trigger.as_str() {
        "created" if before.is_none() => Some(id.to_string()),
        "field" => {
            let field = rule.field.as_deref()?;
            let to = rule.to_value.as_deref()?;
            let now = text_of(after, field)?;
            if now != to {
                return None;
            }
            let earlier = before
                .and_then(|value| text_of(value, field))
                .unwrap_or_default();
            if earlier == to {
                return None;
            }
            Some(format!("{id}:{field}:{earlier}->{to}"))
        }
        _ => None,
    }
}

pub(super) fn filter_ok(rule: &RuleRow, record: &Value) -> bool {
    let Some(field) = rule.filter_field.as_deref() else {
        return true;
    };
    text_of(record, field).as_deref() == Some(rule.filter_equals.as_deref().unwrap_or(""))
}

/// The rule's author as they are now, when they may read what the rule is
/// about and do everything it does. None is a refused run.
async fn author_of(
    registry: &Registry,
    ctx: &Ctx,
    rule: &RuleRow,
    record: &Value,
    actions: &[ActionRow],
) -> Option<Ctx> {
    let author = ctx
        .as_rules_author(&rule.owner)
        .await
        .ok()?
        .also_asked_by(rule.asked_before.clone().unwrap_or_default())
        .with_missing_history(rule.asked_before.is_none());
    let holds = |permission: &str| permission::allows_for(author.principal(), permission);
    let reads = |table: &str| {
        registry
            .rule_table(table)
            .is_some_and(|open| author.may_use(&open.read) && holds(&open.read))
    };
    // What an activity is about is read with it.
    let about = (rule.model == "activity")
        .then(|| text_of(record, "record_table"))
        .flatten();
    let may = reads(&rule.model)
        && about.is_none_or(|table| reads(&table))
        && actions.iter().all(|action| match action.kind.as_str() {
            "mail" => holds("mail.write"),
            "activity" => holds("activities.write"),
            "webhook" => holds("webhooks.write"),
            "sms" => holds("communication.write"),
            "write" => writer(registry, rule, action)
                .is_some_and(|name| registry.authorize(&author, name).is_ok()),
            _ => holds("automation.write"),
        });
    may.then_some(author)
}

/// The action that owns the field this action of a rule writes.
pub(super) fn writer(
    registry: &Registry,
    rule: &RuleRow,
    action: &ActionRow,
) -> Option<&'static str> {
    registry
        .rule_table(&rule.model)?
        .writer(action.field.as_deref()?)
}

async fn claim(
    ctx: &Ctx,
    rule: &RuleRow,
    record_id: &str,
    key: &str,
    outcome: &str,
    detail: Option<&str>,
) -> Result<bool> {
    let response = ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('automation_run', $id) SET
                 rule = type::record('automation_rule', $rule),
                 event_key = $key, model = $model, record_id = $record,
                 outcome = $outcome, detail = $detail, at = $at",
        )
        .bind(("id", crate::ids::new_id()))
        .bind(("rule", rule.id.clone()))
        .bind(("key", key.to_string()))
        .bind(("model", rule.model.clone()))
        .bind(("record", record_id.to_string()))
        .bind(("outcome", outcome.to_string()))
        .bind(("detail", detail.map(str::to_string)))
        .bind(("at", ctx.now()))
        .await;
    let taken = match response {
        Ok(response) => response.check().map_err(AppError::from),
        Err(err) => Err(AppError::from(err)),
    };
    match taken {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

async fn set_outcome(
    ctx: &Ctx,
    rule: &str,
    key: &str,
    outcome: &str,
    detail: Option<&str>,
) -> Result<()> {
    ctx.handle()
        .conn()
        .query(
            "UPDATE automation_run SET outcome = $outcome, detail = $detail
             WHERE rule = type::record('automation_rule', $rule) AND event_key = $key",
        )
        .bind(("rule", rule.to_string()))
        .bind(("key", key.to_string()))
        .bind(("outcome", outcome.to_string()))
        .bind(("detail", detail.map(str::to_string)))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

async fn audit(ctx: &Ctx, rule: &RuleRow, record_id: &str, key: &str, outcome: &str) -> Result<()> {
    crate::audit::write(
        ctx.handle(),
        crate::audit::Record {
            tenant: ctx.tenant().as_str(),
            action: "automation.run",
            principal: ctx.principal(),
            input: Some(serde_json::json!({
                "rule": rule.id,
                "event": key,
                "owner": rule.owner,
            })),
            before: None,
            after: Some(serde_json::json!({ "outcome": outcome })),
            subject: Some(crate::audit::Subject {
                kind: rule.model.clone(),
                id: record_id.to_string(),
            }),
        },
    )
    .await?;
    Ok(())
}

async fn load_rules(ctx: &Ctx, model: Option<&str>, triggers: &[&str]) -> Result<Vec<RuleRow>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(owner) AS owner, asked_before, model, trigger,
                    field, to_value, filter_field, filter_equals, enabled,
                    next_at, every_seconds, at_hour, version
             FROM automation_rule
             WHERE enabled = true
               AND ($model = NONE OR model = $model)
               AND (array::len($triggers) = 0 OR trigger IN $triggers)",
        )
        .bind(("model", model.map(str::to_string)))
        .bind((
            "triggers",
            triggers
                .iter()
                .map(|one| (*one).to_string())
                .collect::<Vec<_>>(),
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn load_actions(ctx: &Ctx, rule: &str) -> Result<Vec<ActionRow>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, kind, field, written, address, template, subject, body,
                    activity_type, activity_summary, webhook_url
             FROM automation_action
             WHERE rule = type::record('automation_rule', $rule)
             ORDER BY position",
        )
        .bind(("rule", rule.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One action ready to store, with its secret already sealed. Nothing here
/// touches the database: `save` writes the rule, the actions and the secrets
pub(super) async fn open_secret(ctx: &Ctx, action: &str) -> Result<String> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT sealed FROM automation_secret WHERE action = $action LIMIT 1")
        .bind(("action", action.to_string()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Sealed {
        sealed: String,
    }
    let rows: Vec<Sealed> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Err(AppError::new("automation.unreadable"));
    };
    let key = crate::second_step::key().ok_or_else(|| AppError::new("automation.no_key"))?;
    let bytes = key.open(&row.sealed)?;
    String::from_utf8(bytes).map_err(|_| AppError::new("automation.unreadable"))
}
/// The record a rule may see, or none. An activity is the value the write
/// returned, once its author may see it; anything else is read again.
async fn seen_record(
    registry: &Registry,
    ctx: &Ctx,
    rule: &RuleRow,
    model: &str,
    id: &str,
    after: &Value,
) -> Result<Option<Value>> {
    let seen = record_json(registry, ctx, &rule.owner, model, id).await?;
    Ok(if model == "activity" {
        seen.map(|_| after.clone())
    } else {
        seen
    })
}
