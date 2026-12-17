//! A site visitor's chat (spec 178, B42). Every conversation is a group
//! channel, so the staff side is the talk screen (spec 178, B41). A visitor
//! writes with no account, an operator with theirs; a transcript is mailed on
//! request, once a minute.

use chrono::{DateTime, Duration, Utc};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::page::Page;
use xlarge_platform::wire::tidy;
use xlarge_platform::{published, talk};

use crate::model::{
    BotAnswer, BotPrompt, Chat, ChatMessage, Conversation, Opened, Opening, OperatorReport, Rating,
    Said, Settings, SettingsChange,
};

/// How many visitor messages one conversation may send in a minute.
pub const PER_MINUTE: i64 = 20;
/// How many new conversations one company may open in a minute.
pub const OPENS_A_MINUTE: i64 = 20;
/// How long between two transcripts of one conversation, in seconds.
pub const TRANSCRIPT_WAIT: i64 = 60;
/// The statements that make a chat's team channel, in the opening's own
/// transaction (`talk::NewChannel`).
const MAKE_CHANNEL: &str = talk::NewChannel::STATEMENTS;

/// How long one address waits between two mails asking it to prove itself,
/// and how long such a link holds, in seconds: a day.
pub const PROOF_WAIT: i64 = 24 * 60 * 60;
/// How many messages one chat will read. Past this the caller is told.
pub const MESSAGE_CAP: usize = 500;

const CONVERSATION_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, email, state, opened_at, last_at, transcript_at, version, \
     queued_at, operator, rating, rating_note, tags ?? [] AS tags";

pub fn settings_default() -> Settings {
    Settings {
        online: false,
        welcome: String::new(),
        offline_text: String::new(),
        bot: String::new(),
        version: 0,
    }
}

fn company_row_id(company_id: &str) -> &str {
    company_id
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let company_id = company::write_company(handle, None)?;
    settings_in(handle, &company_id).await
}

async fn settings_in(handle: &Handle, company_id: &str) -> Result<Settings> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT online, welcome, offline_text, bot, version
             FROM type::record('livechat_setting', $id)
             WHERE company = type::record('company', $company) {READ_AND}"
        ))
        .bind(("id", company_row_id(company_id)))
        .bind(("company", company_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or_else(settings_default))
}

pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    let company_id = company::write_company(ctx.handle(), None)?;
    let id = company_row_id(&company_id);
    let current = settings_in(ctx.handle(), &company_id).await?;
    // A box that did not send a field keeps the stored words. An empty string
    // is a clear: the caller sent the field.
    let online = change.online.unwrap_or(current.online);
    let welcome = match change.welcome {
        Some(text) => words(Some(text), 500, "welcome")?,
        None => current.welcome,
    };
    let offline = match change.offline_text {
        Some(text) => words(Some(text), 1000, "offlineText")?,
        None => current.offline_text,
    };
    let bot = match change.bot {
        Some(text) => {
            let text = words(Some(text), 4000, "bot")?;
            parse_bot(&text)?;
            text
        }
        None => current.bot,
    };
    if change.version == 0 {
        ctx.handle()
            .guarded(
                "IF record::exists(type::record('livechat_setting', $id)) {
                     THROW '{\"code\":\"livechat.stale\",\"field\":\"version\"}'
                 };
                 CREATE type::record('livechat_setting', $id) SET
                     company = type::record('company', $company),
                     online = $online, welcome = $welcome, offline_text = $offline,
                     bot = $bot;",
            )
            .bind("id", id)
            .bind("company", &company_id)
            .bind("online", online)
            .bind("welcome", welcome)
            .bind("offline", offline)
            .bind("bot", bot)
            .run()
            .await?;
    } else {
        ctx.handle()
            .guarded(
                "LET $done = (UPDATE type::record('livechat_setting', $id)
                     SET online = $online, welcome = $welcome, offline_text = $offline,
                         bot = $bot, version = version + 1
                     WHERE version = $version AND company = type::record('company', $company)
                     RETURN VALUE record::id(id));
                 IF array::len($done) = 0 {
                     THROW '{\"code\":\"livechat.stale\",\"field\":\"version\"}'
                 };",
            )
            .bind("id", id)
            .bind("company", &company_id)
            .bind("online", online)
            .bind("welcome", welcome)
            .bind("offline", offline)
            .bind("bot", bot)
            .bind("version", change.version)
            .run()
            .await?;
    }
    settings_in(ctx.handle(), &company_id).await
}

fn words(text: Option<String>, most: usize, field: &str) -> Result<String> {
    let text = tidy(text).unwrap_or_default();
    if text.chars().count() > most {
        return Err(AppError::new("livechat.too_long").on_field(field));
    }
    Ok(text)
}

fn an_address(text: &str) -> bool {
    let text = text.trim();
    text.len() <= 254
        && text.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        })
        && !text.contains(char::is_whitespace)
}

fn checked_text(raw: &str, most: usize) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > most {
        return Err(AppError::new("livechat.say_something").on_field("text"));
    }
    Ok(text.to_string())
}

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
struct BotRow {
    company: String,
    bot_step: i64,
    bot_done: bool,
}

async fn bot_row(handle: &Handle, id: &str) -> Result<BotRow> {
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

async fn script_of(handle: &Handle, company_id: &str) -> Result<Vec<BotStep>> {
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
async fn prompt_of(handle: &Handle, id: &str) -> Result<Option<BotPrompt>> {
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

/// The visitor's rating at the end. One per conversation; the first kept is
/// the answer. The optional line is theirs and is not required.
pub async fn rate(
    handle: &Handle,
    token: &str,
    rating: Rating,
    now: DateTime<Utc>,
) -> Result<Chat> {
    let (conversation, _) = row_by_token(handle, token).await?;
    company::write_company(handle, Some(&conversation.company))?;
    let value = rating.rating.trim().to_ascii_lowercase();
    if !matches!(value.as_str(), "good" | "fine" | "bad") {
        return Err(AppError::new("livechat.bad_rating").on_field("rating"));
    }
    let note = match tidy(rating.note) {
        Some(note) if note.chars().count() > 500 => {
            return Err(AppError::new("livechat.too_long").on_field("note"));
        }
        note => note,
    };
    if conversation.state != "closed" {
        return Err(AppError::new("livechat.not_closed").on_field("state"));
    }
    // The first rating wins inside the update. A second one matches nothing
    // and is answered with the row that is already stored.
    handle
        .guarded(
            "LET $done = (UPDATE type::record('livechat_conversation', $id) SET
                 rating = $rating, rating_note = $note ?? NONE,
                 rating_at = <datetime> $now, version = version + 1
                 WHERE rating = NONE AND state = 'closed'
                   AND company = type::record('company', $company)
                 RETURN VALUE record::id(id));
             IF array::len($done) = 0 {
                 LET $rating = (SELECT VALUE rating FROM ONLY type::record('livechat_conversation', $id));
                 IF $rating = NONE {
                     THROW '{\"code\":\"livechat.not_closed\",\"field\":\"state\"}';
                 };
             };",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("rating", value)
        .bind("note", note)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    get(handle, &conversation.id).await
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Rated {
    operator: String,
    rating: Option<String>,
    channel: String,
}

/// Chats and ratings per operator, for the small report beside the list. A
/// chat with no rating yet counts in `chats` and in none of the three.
pub async fn operator_report(handle: &Handle) -> Result<Vec<OperatorReport>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT operator, rating, record::id(channel) AS channel
             FROM livechat_conversation WHERE operator != NONE {READ_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Rated> = found.take(0).map_err(AppError::from)?;
    let mut by_operator: std::collections::BTreeMap<String, (String, i64, i64, i64, i64)> =
        std::collections::BTreeMap::new();
    for row in rows {
        let entry = by_operator
            .entry(row.operator)
            .or_insert((row.channel, 0, 0, 0, 0));
        entry.1 += 1;
        match row.rating.as_deref() {
            Some("good") => entry.2 += 1,
            Some("fine") => entry.3 += 1,
            Some("bad") => entry.4 += 1,
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (operator, (channel, chats, good, fine, bad)) in by_operator {
        let name = xlarge_platform::talk::members(handle, &channel)
            .await?
            .into_iter()
            .find(|member| member.id == operator)
            .and_then(|member| member.name)
            .unwrap_or_default();
        out.push(OperatorReport {
            operator,
            name,
            chats,
            good,
            fine,
            bad,
        });
    }
    out.sort_by_key(|one| std::cmp::Reverse(one.chats));
    Ok(out)
}

/// A conversation opened by a visitor. The channel is created with the first
/// account this workspace has, because a channel needs a writer.
pub async fn open(handle: &Handle, input: Opening, now: DateTime<Utc>) -> Result<Opened> {
    let company_id = company::write_company(handle, None)?;
    let setting = settings_in(handle, &company_id).await?;
    let name = tidy(input.name).map(|name| {
        if name.chars().count() > 120 {
            name.chars().take(120).collect()
        } else {
            name
        }
    });
    let email = tidy(input.email);
    if let Some(email) = &email
        && !an_address(email)
    {
        return Err(AppError::new("livechat.not_an_address").on_field("email"));
    }
    let since = (now - Duration::seconds(60)).to_rfc3339();
    if opens_since(handle, &since, &company_id).await? >= OPENS_A_MINUTE {
        return Err(AppError::new("livechat.too_fast"));
    }
    let accounts = published::accounts_that_can_sign_in(
        handle,
        &Page {
            cursor: None,
            limit: Some(1),
            query: None,
        },
        Vec::new(),
    )
    .await?;
    let Some(person) = accounts.rows.first() else {
        return Err(AppError::new("livechat.not_ready"));
    };
    let title = match &name {
        Some(name) if !name.is_empty() => format!("Chat: {name}"),
        _ => "Chat: a site visitor".to_string(),
    };
    let title: String = title.chars().take(120).collect();
    let made = talk::NewChannel::new(&person.id, &title, None, "team")?;
    let channel = made.key().to_string();

    let (token, kept) = xlarge_platform::identity::new_link_secret();
    let id = ids::new_id();
    let state = if setting.online { "open" } else { "offline" };
    let script = parse_bot(&setting.bot)?;
    let bot_done = script.is_empty();
    // The count above is a fast no. The gate below is the yes: it moves in
    // the same transaction as the channel and the conversation, and a throw
    // rolls all three back, so a refused open leaves no channel.
    made.bound(handle.guarded(format!(
        "UPSERT type::record('livechat_open_gate', $gate) SET
                 company = type::record('company', $company),
                 opened = IF window_at = NONE OR window_at <= <datetime> $now - 1m THEN 1
                          ELSE (opened ?? 0) + 1 END,
                 window_at = IF window_at = NONE OR window_at <= <datetime> $now - 1m
                             THEN <datetime> $now ELSE window_at END;
             LET $opened = (SELECT VALUE opened FROM ONLY type::record('livechat_open_gate', $gate));
             IF $opened > $cap {{
                 THROW '{{\"code\":\"livechat.too_fast\"}}';
             }};
             {MAKE_CHANNEL}
             CREATE type::record('livechat_conversation', $id) SET
                 company = type::record('company', $company),
                 channel = type::record('channel', $channel), token_hash = $kept,
                 name = $name ?? NONE, email = $email ?? NONE, state = $state,
                 opened_at = <datetime> $now, last_at = <datetime> $now,
                 window_at = <datetime> $now, bot_done = $bot_done,
                 queued_at = IF $bot_done THEN <datetime> $now ELSE NONE END,
                 tags = [], routed = NONE;"
    )))
    .bind("id", id.clone())
        .bind("gate", company_row_id(&company_id))
        .bind("company", &company_id)
        .bind("channel", channel.clone())
        .bind("kept", kept)
        .bind("name", name.clone())
        .bind("email", email.clone())
        .bind("state", state)
        .bind("bot_done", bot_done)
        .bind("now", now.to_rfc3339())
        .bind("cap", OPENS_A_MINUTE)
        .run()
        .await?;
    if let Some(text) = tidy(input.text) {
        let text = checked_text(&text, 2000)?;
        write_message(handle, &channel, None, &text).await?;
        bump(handle, &id, &now, &company_id).await?;
    }
    Ok(Opened {
        id,
        token,
        online: setting.online,
        state: state.to_string(),
        welcome: setting.welcome,
        offline_text: setting.offline_text,
    })
}

/// `open`, then the operator whose expertise matches and who has the fewest
/// open chats. No expertise, or nobody who holds it, leaves the chat as
/// `open` left it.
pub async fn open_for(
    handle: &Handle,
    input: Opening,
    expertise: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Opened> {
    let company_id = company::write_company(handle, None)?;
    let opened = open(handle, input, now).await?;
    let Some(name) = expertise.map(str::trim).filter(|name| !name.is_empty()) else {
        return Ok(opened);
    };
    let Some(operator) = crate::parity::route_in(handle, name, &company_id).await? else {
        return Ok(opened);
    };
    let (_conversation, channel) = row(handle, &opened.id).await?;
    talk::add_member(handle, &channel, &operator).await?;
    handle
        .guarded(
            "UPDATE type::record('livechat_conversation', $id)
             SET routed = $operator, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", opened.id.clone())
        .bind("company", &company_id)
        .bind("operator", operator)
        .run()
        .await?;
    Ok(opened)
}

/// Put a tag on a conversation. The name joins the catalog the first time
/// it is used, and a second time does not add it again.
pub async fn tag(handle: &Handle, id: &str, name: &str) -> Result<Chat> {
    let (conversation, _channel) = row(handle, id).await?;
    company::write_company(handle, Some(&conversation.company))?;
    let name = crate::parity::ensure_tag_in(handle, name, &conversation.company).await?;
    handle
        .guarded(
            "UPDATE type::record('livechat_conversation', $id)
             SET tags = array::union(tags ?? [], [$name]), version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", id.to_string())
        .bind("company", &conversation.company)
        .bind("name", name)
        .run()
        .await?;
    get(handle, id).await
}

async fn opens_since(handle: &Handle, since: &str, company_id: &str) -> Result<i64> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let found: Vec<i64> = handle
        .conn()
        .query(format!(
            "RETURN array::len(SELECT VALUE id FROM livechat_conversation
             WHERE opened_at > <datetime> $since
               AND company = type::record('company', $company) {READ_AND})"
        ))
        .bind(("since", since.to_string()))
        .bind(("company", company_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found.into_iter().next().unwrap_or(0))
}

async fn bump(handle: &Handle, id: &str, now: &DateTime<Utc>, company_id: &str) -> Result<()> {
    company::write_company(handle, Some(company_id))?;
    handle
        .guarded(
            "UPDATE type::record('livechat_conversation', $id)
                 SET last_at = <datetime> $now
             WHERE company = type::record('company', $company);",
        )
        .bind("id", id.to_string())
        .bind("company", company_id)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    Ok(())
}

async fn write_message(handle: &Handle, channel: &str, by: Option<&str>, text: &str) -> Result<()> {
    match by {
        Some(person) => talk::write_channel(handle, person, channel, text, &[])
            .await
            .map(|_| ()),
        None => talk::write_channel_as_visitor(handle, channel, text).await,
    }
}

fn strings_of(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn conversation_of(row: &serde_json::Value) -> Result<Conversation> {
    let tags = strings_of(&row["tags"]);
    let tag_line = tags.join(", ");
    Ok(Conversation {
        id: row["id"]
            .as_str()
            .ok_or_else(|| AppError::internal("livechat.bad_row"))?
            .to_string(),
        company: row["company"].as_str().unwrap_or("the").to_string(),
        name: row["name"].as_str().map(str::to_string),
        email: row["email"].as_str().map(str::to_string),
        state: row["state"].as_str().unwrap_or("open").to_string(),
        opened_at: row["opened_at"]
            .as_str()
            .and_then(|at| at.parse().ok())
            .unwrap_or_else(Utc::now),
        last_at: row["last_at"]
            .as_str()
            .and_then(|at| at.parse().ok())
            .unwrap_or_else(Utc::now),
        transcript_at: row["transcript_at"].as_str().and_then(|at| at.parse().ok()),
        version: row["version"].as_i64().unwrap_or(0),
        messages: 0,
        queued_at: row["queued_at"].as_str().and_then(|at| at.parse().ok()),
        operator: row["operator"].as_str().map(str::to_string),
        rating: row["rating"].as_str().map(str::to_string),
        rating_note: row["rating_note"].as_str().map(str::to_string),
        tags,
        tag_line,
    })
}

async fn row(handle: &Handle, id: &str) -> Result<(Conversation, String)> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {CONVERSATION_FIELDS}, record::id(channel) AS channel
             FROM type::record('livechat_conversation', $id) WHERE true {READ_AND}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("livechat.no_such_chat"))?;
    let channel = row["channel"].as_str().unwrap_or_default().to_string();
    let mut conversation = conversation_of(&row)?;
    company::write_company(handle, Some(&conversation.company))?;
    conversation.messages = talk::message_counts(handle, std::slice::from_ref(&channel))
        .await?
        .get(&channel)
        .copied()
        .unwrap_or(0);
    Ok((conversation, channel))
}

async fn row_by_token(handle: &Handle, token: &str) -> Result<(Conversation, String)> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM livechat_conversation
             WHERE token_hash = $digest {READ_AND} LIMIT 1"
        ))
        .bind(("digest", digest))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    let id = ids
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("livechat.no_such_chat"))?;
    let found = row(handle, &id).await?;
    company::write_company(handle, Some(&found.0.company))?;
    Ok(found)
}

async fn messages_of(handle: &Handle, channel: &str) -> Result<Vec<ChatMessage>> {
    let mut cursor = None;
    let mut messages = Vec::new();
    loop {
        let listing = talk::page(
            handle,
            channel,
            &Page {
                cursor,
                limit: Some(xlarge_platform::page::MAX_LIMIT),
                query: None,
            },
        )
        .await?;
        let more = listing.next_cursor;
        for said in listing.rows {
            let Some(text) = said.text else {
                continue;
            };
            messages.push(ChatMessage {
                id: said.id,
                text,
                at: said.at,
                from: if said.by.is_none() {
                    "visitor".to_string()
                } else {
                    "operator".to_string()
                },
            });
        }
        // A chat past the cap is refused, not cut off in silence.
        if messages.len() > MESSAGE_CAP || (more.is_some() && messages.len() == MESSAGE_CAP) {
            return Err(AppError::new("livechat.too_many").on_field("messages"));
        }
        let Some(next) = more else {
            break;
        };
        cursor = Some(next);
    }
    messages.sort_by_key(|message| (message.at, message.id.clone()));
    Ok(messages)
}

pub async fn conversations(
    handle: &Handle,
    state: Option<String>,
    query: Option<String>,
) -> Result<Vec<Conversation>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {CONVERSATION_FIELDS}, record::id(channel) AS channel
             FROM livechat_conversation WHERE true {READ_AND} ORDER BY last_at DESC LIMIT 500"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let state = tidy(state);
    let typed = tidy(query).map(|query| query.to_lowercase());
    let mut out = Vec::new();
    let mut channels = Vec::new();
    for row in rows {
        let channel = row["channel"].as_str().unwrap_or_default().to_string();
        let conversation = conversation_of(&row)?;
        if state
            .as_deref()
            .is_some_and(|state| state != "all" && conversation.state != state)
        {
            continue;
        }
        if typed.as_ref().is_some_and(|typed| {
            !conversation
                .name
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains(typed)
                && !conversation
                    .email
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(typed)
        }) {
            continue;
        }
        out.push(conversation);
        channels.push(channel);
    }
    // The page's counts, in one read: one per conversation would be a list
    // read inside the list, and the answer's own row allowance is still held.
    let counts = talk::message_counts(handle, &channels).await?;
    for (conversation, channel) in out.iter_mut().zip(&channels) {
        conversation.messages = counts.get(channel).copied().unwrap_or(0);
    }
    Ok(out)
}

/// The conversation a visitor's token names, with its words.
fn as_chat(conversation: Conversation, items: Vec<ChatMessage>, bot: Option<BotPrompt>) -> Chat {
    let open = conversation.state != "closed";
    Chat {
        conversation,
        open,
        items,
        bot,
    }
}

pub async fn chat_for_token(handle: &Handle, token: &str) -> Result<Chat> {
    let (conversation, _) = row_by_token(handle, token).await?;
    let bot = prompt_of(handle, &conversation.id).await?;
    let (conversation, channel) = row(handle, &conversation.id).await?;
    Ok(as_chat(
        conversation,
        messages_of(handle, &channel).await?,
        bot,
    ))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Chat> {
    let bot = prompt_of(handle, id).await?;
    let (conversation, channel) = row(handle, id).await?;
    Ok(as_chat(
        conversation,
        messages_of(handle, &channel).await?,
        bot,
    ))
}

/// A visitor's message. Writing after close starts a new conversation; more
/// than twenty messages in a minute is refused.
pub async fn say(handle: &Handle, token: &str, text: &str, now: DateTime<Utc>) -> Result<Opened> {
    let (conversation, channel) = row_by_token(handle, token).await?;
    company::write_company(handle, Some(&conversation.company))?;
    if conversation.state == "closed" {
        return open(
            handle,
            Opening {
                name: conversation.name,
                email: conversation.email,
                text: Some(text.to_string()),
            },
            now,
        )
        .await;
    }
    if !bot_row(handle, &conversation.id).await?.bot_done
        && !script_of(handle, &conversation.company).await?.is_empty()
    {
        return Err(AppError::new("livechat.bot_waiting").on_field("text"));
    }
    let text = checked_text(text, 2000)?;
    // The count moves inside the update. A close that lands first starts a new
    // conversation below; a twentieth message writes nothing.
    let written = handle
        .guarded(
            "LET $done = (UPDATE type::record('livechat_conversation', $id) SET
                 sent = IF window_at <= <datetime> $now - 1m THEN 1 ELSE sent + 1 END,
                 window_at = IF window_at <= <datetime> $now - 1m THEN <datetime> $now ELSE window_at END,
                 last_at = <datetime> $now, version = version + 1
                 WHERE state != 'closed'
                   AND company = type::record('company', $company)
                   AND (window_at <= <datetime> $now - 1m OR sent < $cap)
                 RETURN VALUE record::id(id));
             IF array::len($done) = 0 {
                 LET $state = (SELECT VALUE state FROM ONLY type::record('livechat_conversation', $id));
                 IF $state = 'closed' {
                     THROW '{\"code\":\"livechat.closed\",\"field\":\"text\"}';
                 };
                 THROW '{\"code\":\"livechat.too_fast\",\"field\":\"text\"}';
             };",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("now", now.to_rfc3339())
        .bind("cap", PER_MINUTE)
        .run()
        .await;
    if let Err(err) = written {
        if err.code == "livechat.closed" {
            return open(
                handle,
                Opening {
                    name: conversation.name,
                    email: conversation.email,
                    text: Some(text),
                },
                now,
            )
            .await;
        }
        return Err(err);
    }
    write_message(handle, &channel, None, &text).await?;
    let chat = get(handle, &conversation.id).await?;
    let setting = settings(handle).await?;
    Ok(Opened {
        id: chat.conversation.id,
        token: token.to_string(),
        online: setting.online,
        state: chat.conversation.state,
        welcome: setting.welcome,
        offline_text: setting.offline_text,
    })
}

/// An operator's answer, written as their account so the channel knows who.
pub async fn reply(ctx: &Ctx, said: Said) -> Result<Chat> {
    let (conversation, channel) = row(ctx.handle(), &said.id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    if conversation.state == "closed" {
        return Err(AppError::new("livechat.closed").on_field("state"));
    }
    let text = checked_text(&said.text, 2000)?;
    talk::join(ctx.handle(), &channel, ctx.actor()).await?;
    write_message(ctx.handle(), &channel, Some(ctx.actor()), &text).await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('livechat_conversation', $id) SET
                 state = 'open', last_at = time::now(),
                 bot_done = true, queued_at = queued_at ?? time::now(),
                 operator = operator ?? $operator,
                 version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("operator", ctx.actor().to_string())
        .run()
        .await?;
    get(ctx.handle(), &conversation.id).await
}

pub async fn close(ctx: &Ctx, id: &str, version: i64) -> Result<Chat> {
    let (conversation, _) = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    ctx.handle()
        .guarded(
            "LET $done = (UPDATE type::record('livechat_conversation', $id)
                 SET state = 'closed', last_at = time::now(), version = version + 1
                 WHERE version = $version AND company = type::record('company', $company)
                 RETURN VALUE record::id(id));
             IF array::len($done) = 0 {
                 THROW '{\"code\":\"livechat.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", id.to_string())
        .bind("company", &conversation.company)
        .bind("version", version)
        .run()
        .await?;
    get(ctx.handle(), id).await
}

/// The transcript mailed to the address the visitor gave, once a minute. It
/// carries the words of both sides and nothing else.
pub async fn transcript(ctx: &Ctx, id: &str, now: DateTime<Utc>, language: &str) -> Result<bool> {
    let (conversation, channel) = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    let Some(address) = conversation.email.clone() else {
        return Err(AppError::new("livechat.no_address").on_field("email"));
    };
    if conversation
        .transcript_at
        .is_some_and(|at| now - at < Duration::seconds(TRANSCRIPT_WAIT))
    {
        return Err(AppError::new("livechat.too_fast").on_field("transcript"));
    }
    let messages = messages_of(ctx.handle(), &channel).await?;
    let mut body = String::new();
    for message in messages {
        let who = if message.from == "visitor" {
            word(language, "livechat.transcript.visitor")
        } else {
            word(language, "livechat.transcript.operator")
        };
        body.push_str(&format!("{who}: {}\n", message.text));
    }
    if body.is_empty() {
        body.push_str(&word(language, "livechat.transcript.empty"));
    }
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "livechat_transcript".into(),
            about: format!(
                "livechat:{}:{}",
                conversation.id,
                now.timestamp().div_euclid(60)
            ),
            address,
            subject: word(language, "livechat.transcript.subject"),
            body,
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('livechat_conversation', $id)
                 SET transcript_at = <datetime> $now, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("company", &conversation.company)
        .bind("id", conversation.id)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    Ok(true)
}

/// A visitor's ask for the transcript. The words go only to an
/// address its owner proved. Until then the address is mailed a fixed text
/// with a link, one a day whichever chat of this workspace asks, and the
/// words follow when the link is posted (`transcript_proved`). `base` is the
/// site's origin, which the link opens. `true` when the words were queued,
/// `false` when the link was.
pub async fn visitor_transcript(
    ctx: &Ctx,
    id: &str,
    now: DateTime<Utc>,
    language: &str,
    base: &str,
) -> Result<bool> {
    let (conversation, _channel) = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    let Some(address) = conversation.email.clone() else {
        return Err(AppError::new("livechat.no_address").on_field("email"));
    };
    if email_proved(ctx.handle(), id).await? {
        return transcript(ctx, id, now, language).await;
    }
    let base = base.trim().trim_end_matches('/');
    let origin = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"));
    if origin.is_none_or(|host| host.is_empty() || host.contains(['/', '?', '#', '@', ' '])) {
        return Err(AppError::new("livechat.not_sent"));
    }
    let (secret, kept) = xlarge_platform::identity::new_link_secret();
    let mailed_to = xlarge_platform::identity::digest_of(&address.trim().to_lowercase());
    let since = (now - Duration::seconds(PROOF_WAIT)).to_rfc3339();
    ctx.handle()
        .guarded(
            "DELETE livechat_proof_mailed WHERE at <= <datetime> $since;
             LET $last = (SELECT VALUE at FROM type::record('livechat_proof_mailed', [$company, $mailed_to]))[0];
             IF $last != NONE AND $last > <datetime> $since {
                 THROW '{\"code\":\"livechat.too_fast\"}';
             };
             UPSERT type::record('livechat_proof_mailed', [$company, $mailed_to]) SET
                 company = type::record('company', $company), at = <datetime> $now;
             UPDATE type::record('livechat_conversation', $id) SET
                 proof_kept = $kept, proof_at = <datetime> $now, version = version + 1
             WHERE company = type::record('company', $company);",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("mailed_to", mailed_to)
        .bind("kept", kept)
        .bind("since", since)
        .bind("now", now.to_rfc3339())
        .run()
        .await?;
    let link = format!("{base}/chat/transcript/confirm?t={secret}");
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "livechat_proof".into(),
            about: format!("livechat-proof:{}:{}", conversation.id, now.timestamp()),
            address,
            subject: word(language, "livechat.proof.subject"),
            body: word(language, "livechat.proof.line").replace("{link}", &link),
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(false)
}

/// The link a visitor's address was mailed, posted within a day: the address
/// is proved for this chat, the link is spent, and the words are mailed.
pub async fn transcript_proved(
    ctx: &Ctx,
    token: &str,
    now: DateTime<Utc>,
    language: &str,
) -> Result<()> {
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::not_found("livechat.no_such_chat"));
    }
    let kept = xlarge_platform::identity::digest_of(token);
    let since = (now - Duration::seconds(PROOF_WAIT)).to_rfc3339();
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM livechat_conversation
             WHERE proof_kept = $kept AND proof_at > <datetime> $since {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("kept", kept.clone()))
        .bind(("since", since))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    let id = ids
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("livechat.no_such_chat"))?;
    let (conversation, _channel) = row(ctx.handle(), &id).await?;
    company::write_company(ctx.handle(), Some(&conversation.company))?;
    ctx.handle()
        .guarded(
            "LET $done = (UPDATE type::record('livechat_conversation', $id) SET
                 email_proved = true, proof_kept = NONE, version = version + 1
             WHERE proof_kept = $kept AND company = type::record('company', $company)
             RETURN VALUE record::id(id));
             IF array::len($done) = 0 {
                 THROW '{\"code\":\"livechat.no_such_chat\"}';
             };",
        )
        .bind("id", conversation.id.clone())
        .bind("company", &conversation.company)
        .bind("kept", kept)
        .run()
        .await?;
    transcript(ctx, &conversation.id, now, language).await?;
    Ok(())
}

/// Whether the owner of this chat's address posted the link it was mailed.
async fn email_proved(handle: &Handle, id: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE email_proved FROM ONLY type::record('livechat_conversation', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let proved: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(proved == Some(true))
}

/// One word of this module's dictionary, for the plain HTML the site draws.
pub fn word(language: &str, code: &str) -> String {
    let text = crate::dictionary(language);
    let needle = format!("\"{code}\"");
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix(&needle) else {
            continue;
        };
        let rest = rest.trim().trim_start_matches('=').trim();
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let rest = rest.strip_suffix('"').unwrap_or(rest);
        return rest.to_string();
    }
    code.to_string()
}

/// The site button. The label is this module's word for the reader's language,
/// written as a JavaScript string so a quote in the word cannot leave the script.
pub fn widget_script(language: &str) -> String {
    let label = js_string(&word(language, "livechat.page.button"));
    format!(
        "(function () {{\n\
  if (window.__xlargeChat) {{ return; }}\n\
  window.__xlargeChat = true;\n\
  if (document.body.hasAttribute('data-livechat')) {{ return; }}\n\
  var a = document.createElement('a');\n\
  a.href = '/chat';\n\
  a.textContent = {label};\n\
  a.setAttribute('style', 'position:fixed;right:16px;bottom:16px;z-index:9999;' +\n\
    'padding:12px 18px;border-radius:999px;background:#1d4ed8;color:#fff;' +\n\
    'font:16px/1.2 system-ui,sans-serif;text-decoration:none;box-shadow:0 4px 16px #0003');\n\
  document.body.appendChild(a);\n\
}})();\n"
    )
}

fn js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003c"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}
