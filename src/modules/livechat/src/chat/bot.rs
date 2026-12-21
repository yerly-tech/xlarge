use chrono::{DateTime, Utc};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{BotAnswer, BotPrompt, Chat};

use super::conversations::{row_by_token, write_message};
use super::messages::get;
use super::settings::{an_address, settings_in};

/// One written step of the bot. The operator writes these on the chat
/// settings; there is no model and nothing predicts what to say next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepKind {
    Say,
    Choice,
    Email,
    Handover,
    End,
}

#[derive(Debug, Clone)]
pub struct BotStep {
    pub kind: StepKind,
    pub text: String,
    pub choices: Vec<String>,
}

/// Read the operator's steps. One a line: `say: words`, `choice: prompt | a |
/// b`, `email: prompt`, `handover`, `end`. A line this does not know is
/// refused rather than skipped, because a skipped step is a bot that silently
/// does something else than what was written.
pub fn parse_bot(script: &str) -> Result<Vec<BotStep>> {
    let mut steps = Vec::new();
    for line in script.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (verb, rest) = match line.split_once(':') {
            Some((verb, rest)) => (verb.trim().to_ascii_lowercase(), rest.trim()),
            None => (line.to_ascii_lowercase(), ""),
        };
        let step = match verb.as_str() {
            "say" if !rest.is_empty() => {
                // A line the visitor would not see whole is refused, not cut.
                if rest.chars().count() > 500 {
                    return Err(AppError::new("livechat.bot_script").on_field("bot"));
                }
                BotStep {
                    kind: StepKind::Say,
                    text: rest.to_string(),
                    choices: Vec::new(),
                }
            }
            "choice" => {
                let mut parts = rest.split('|').map(str::trim);
                let prompt = parts.next().unwrap_or_default();
                let mut choices = Vec::new();
                for choice in parts.filter(|choice| !choice.is_empty()) {
                    if choice.chars().count() > 80 {
                        return Err(AppError::new("livechat.bot_script").on_field("bot"));
                    }
                    choices.push(choice.to_string());
                }
                if prompt.is_empty()
                    || prompt.chars().count() > 500
                    || choices.len() < 2
                    || choices.len() > 5
                {
                    return Err(AppError::new("livechat.bot_script").on_field("bot"));
                }
                BotStep {
                    kind: StepKind::Choice,
                    text: prompt.to_string(),
                    choices,
                }
            }
            "email" => BotStep {
                kind: StepKind::Email,
                text: if rest.is_empty() {
                    "Your e-mail".to_string()
                } else {
                    rest.chars().take(500).collect()
                },
                choices: Vec::new(),
            },
            "handover" => BotStep {
                kind: StepKind::Handover,
                text: String::new(),
                choices: Vec::new(),
            },
            "end" => BotStep {
                kind: StepKind::End,
                text: String::new(),
                choices: Vec::new(),
            },
            _ => return Err(AppError::new("livechat.bot_script").on_field("bot")),
        };
        steps.push(step);
    }
    if steps.len() > 50 {
        return Err(AppError::new("livechat.bot_script").on_field("bot"));
    }
    Ok(steps)
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
pub(super) struct BotRow {
    company: String,
    bot_step: i64,
    pub(super) bot_done: bool,
}

pub(super) async fn bot_row(handle: &Handle, id: &str) -> Result<BotRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT record::id(company ?? type::record('company', 'the')) AS company, bot_step, bot_done
             FROM ONLY type::record('livechat_conversation', $id) WHERE true {READ_AND}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<BotRow> = found.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("livechat.no_such_chat"))?;
    company::write_company(handle, Some(&row.company))?;
    Ok(row)
}

pub(super) async fn script_of(handle: &Handle, company_id: &str) -> Result<Vec<BotStep>> {
    parse_bot(&settings_in(handle, company_id).await?.bot)
}

/// Run the steps that need nobody: a hand-over joins the queue, and an end
/// closes the chat. A read does this too, so a conversation opened before the
/// bot was written cannot sit on a step that does nothing.
async fn run_auto(handle: &Handle, id: &str) -> Result<()> {
    let first = bot_row(handle, id).await?;
    let script = script_of(handle, &first.company).await?;
    if script.is_empty() {
        return Ok(());
    }
    loop {
        let row = bot_row(handle, id).await?;
        if row.bot_done {
            return Ok(());
        }
        let Some(step) = script.get(row.bot_step as usize) else {
            finish_bot(handle, id, None, &row.company).await?;
            return Ok(());
        };
        match step.kind {
            StepKind::Handover => {
                let online = settings_in(handle, &row.company).await?.online;
                finish_bot(
                    handle,
                    id,
                    Some(if online { "open" } else { "offline" }),
                    &row.company,
                )
                .await?;
            }
            StepKind::End => finish_bot(handle, id, Some("closed"), &row.company).await?,
            _ => return Ok(()),
        }
    }
}

/// End the script at this point and put the visitor where the step says. The
/// version moves, as every write on a conversation does.
async fn finish_bot(
    handle: &Handle,
    id: &str,
    state: Option<&str>,
    company_id: &str,
) -> Result<()> {
    company::write_company(handle, Some(company_id))?;
    handle
        .guarded(
            "UPDATE type::record('livechat_conversation', $id) SET
                 bot_done = true, bot_step = bot_step + 1,
                 state = $state ?? state,
                 queued_at = IF $state = 'closed' THEN queued_at ELSE queued_at ?? time::now() END,
                 version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", id.to_string())
        .bind("company", company_id)
        .bind("state", state.map(str::to_string))
        .run()
        .await?;
    Ok(())
}

/// The step the visitor is on, after the ones that need nobody have run.
pub(super) async fn prompt_of(handle: &Handle, id: &str) -> Result<Option<BotPrompt>> {
    run_auto(handle, id).await?;
    let row = bot_row(handle, id).await?;
    if row.bot_done {
        return Ok(None);
    }
    let script = script_of(handle, &row.company).await?;
    let Some(step) = script.get(row.bot_step as usize) else {
        return Ok(None);
    };
    let kind = match step.kind {
        StepKind::Say => "message",
        StepKind::Choice => "choice",
        StepKind::Email => "email",
        StepKind::Handover | StepKind::End => return Ok(None),
    };
    Ok(Some(BotPrompt {
        kind: kind.to_string(),
        text: step.text.clone(),
        choices: step.choices.clone(),
    }))
}

async fn step_on(handle: &Handle, id: &str, company_id: &str) -> Result<()> {
    company::write_company(handle, Some(company_id))?;
    handle
        .guarded(
            "UPDATE type::record('livechat_conversation', $id) SET
                 bot_step = bot_step + 1, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", id.to_string())
        .bind("company", company_id)
        .run()
        .await?;
    Ok(())
}

/// What the visitor answers the bot: a choice's place, an e-mail, or a
/// continue on a message. The visitor's words are the transcript the operator
/// finds when the bot hands over.
pub async fn bot_answer(
    handle: &Handle,
    token: &str,
    answer: BotAnswer,
    now: DateTime<Utc>,
) -> Result<Chat> {
    let (conversation, channel) = row_by_token(handle, token).await?;
    company::write_company(handle, Some(&conversation.company))?;
    run_auto(handle, &conversation.id).await?;
    let row = bot_row(handle, &conversation.id).await?;
    if row.bot_done {
        return Err(AppError::new("livechat.bot_none").on_field("token"));
    }
    let script = script_of(handle, &row.company).await?;
    let step = script
        .get(row.bot_step as usize)
        .ok_or_else(|| AppError::new("livechat.bot_none").on_field("token"))?;
    match step.kind {
        StepKind::Say => step_on(handle, &conversation.id, &conversation.company).await?,
        StepKind::Choice => {
            let Some(choice) = answer.choice else {
                return Err(AppError::new("livechat.bot_choice").on_field("choice"));
            };
            let Some(label) = usize::try_from(choice)
                .ok()
                .and_then(|choice| step.choices.get(choice))
            else {
                return Err(AppError::new("livechat.bot_choice").on_field("choice"));
            };
            write_message(handle, &channel, None, label).await?;
            step_on(handle, &conversation.id, &conversation.company).await?;
        }
        StepKind::Email => {
            let text = answer.text.unwrap_or_default();
            let email = text.trim();
            if !an_address(email) {
                return Err(AppError::new("livechat.not_an_address").on_field("email"));
            }
            handle
                .guarded(
                    "UPDATE type::record('livechat_conversation', $id) SET
                         proof_kept = IF email = $email THEN proof_kept ELSE NONE END,
                         email_proved = IF email = $email THEN email_proved ELSE false END,
                         email = $email, last_at = <datetime> $now, version = version + 1
                     WHERE company = type::record('company', $company);",
                )
                .bind("id", conversation.id.clone())
                .bind("company", &conversation.company)
                .bind("email", email.to_string())
                .bind("now", now.to_rfc3339())
                .run()
                .await?;
            write_message(handle, &channel, None, email).await?;
            step_on(handle, &conversation.id, &conversation.company).await?;
        }
        StepKind::Handover | StepKind::End => {
            run_auto(handle, &conversation.id).await?;
        }
    }
    get(handle, &conversation.id).await
}
