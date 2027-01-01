use serde_json::Value;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::registry::Registry;

use super::core::egress;
use super::run::{after_write, open_secret};
use super::text::{fill, strip_cards};
use super::{ActionRow, RuleRow};

/// A ready text reads its record through the modules' own doors, so it is
/// filled as `author`, who sees no more of it than a person would.
pub(super) async fn send_mail(
    ctx: &Ctx,
    author: &Ctx,
    rule: &RuleRow,
    id: &str,
    key: &str,
    record: &Value,
    action: &ActionRow,
) -> Result<()> {
    let address = action
        .address
        .clone()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AppError::new("automation.needs_address").on_field("address"))?;
    let (subject, body) = match action
        .template
        .as_deref()
        .filter(|template| !template.trim().is_empty())
    {
        Some(template) => {
            let filled = crate::mail_templates::fill(author, template, id)
                .await?
                .ok_or_else(|| AppError::new("automation.no_such_template").on_field("template"))?;
            (
                filled
                    .subject
                    .clone()
                    .unwrap_or_else(|| filled.title.clone()),
                filled.body,
            )
        }
        None => {
            let subject = action
                .subject
                .clone()
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| AppError::new("automation.needs_subject").on_field("subject"))?;
            let body = action
                .body
                .clone()
                .ok_or_else(|| AppError::new("automation.needs_body").on_field("body"))?;
            (fill(&subject, record), fill(&body, record))
        }
    };
    crate::outgoing::queue(
        ctx,
        crate::outgoing::Outgoing {
            kind: "automation".into(),
            about: format!("{}:{key}", rule.id),
            address,
            subject,
            body,
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(())
}

/// Send one SMS through the port the host wired (spec 192, spec 195). The
/// number and the text are filled from the record. A missing port is said
/// as not configured, and nothing is sent.
pub(super) async fn send_sms(ctx: &Ctx, record: &Value, action: &ActionRow) -> Result<()> {
    let address = action
        .address
        .clone()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AppError::new("automation.needs_address").on_field("address"))?;
    let body = action
        .body
        .clone()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AppError::new("automation.needs_body").on_field("body"))?;
    let number = crate::phone::kept(Some(fill(&address, record)))?
        .ok_or_else(|| AppError::new("automation.needs_address").on_field("address"))?;
    let text = fill(&body, record);
    if text.trim().is_empty() {
        return Err(AppError::new("automation.needs_body").on_field("body"));
    }
    crate::sms::deliver(
        ctx,
        crate::sms::Message {
            to: number,
            body: text,
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn add_activity(
    registry: &Registry,
    ctx: &Ctx,
    rule: &RuleRow,
    action: &ActionRow,
) -> Result<()> {
    let summary = action
        .activity_summary
        .clone()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AppError::new("automation.needs_subject").on_field("activitySummary"))?;
    let type_code = action
        .activity_type
        .clone()
        .unwrap_or_else(|| "todo".to_string());
    let made = crate::activities::schedule(
        ctx,
        crate::activities::Schedule {
            type_code,
            summary,
            note: None,
            due_on: Some(ctx.today().date.format("%Y-%m-%d").to_string()),
            assignee: Some(rule.owner.clone()),
            record_table: None,
            record_id: None,
        },
    )
    .await?;
    let after = serde_json::to_value(&made).map_err(|_| AppError::internal("action.bad_output"))?;
    Box::pin(after_write(
        registry, ctx, "activity", &made.id, None, &after,
    ))
    .await
}

pub(super) async fn call_webhook(
    ctx: &Ctx,
    rule: &RuleRow,
    id: &str,
    record: &Value,
    action: &ActionRow,
) -> Result<()> {
    let url = action
        .webhook_url
        .clone()
        .filter(|text| text.starts_with("https://"))
        .ok_or_else(|| AppError::new("automation.needs_url").on_field("url"))?;
    let secret = open_secret(ctx, &action.id).await?;
    let body = serde_json::to_vec(&serde_json::json!({
        "rule": rule.id,
        "model": rule.model,
        "id": id,
        "at": ctx.now().to_rfc3339(),
        "record": strip_cards(crate::registry::redact(record.clone())),
    }))
    .map_err(|_| AppError::internal("action.bad_output"))?;
    let at = ctx.now().timestamp();
    let signature = crate::webhooks::signature(&secret, at, &body);
    let answer = egress()
        .call(
            "POST",
            &url,
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("x-xl-signature".to_string(), signature),
            ],
            body,
        )
        .await?;
    if !(200..300).contains(&answer.status) {
        return Err(AppError::new("automation.webhook_failed")
            .with("status", answer.status)
            .on_field("url"));
    }
    Ok(())
}
