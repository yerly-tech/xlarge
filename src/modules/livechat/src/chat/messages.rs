use chrono::{DateTime, Utc};
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::talk;

use crate::model::{BotPrompt, Chat, ChatMessage, Conversation, Opened, Opening, Said};

use super::PER_MINUTE;
use super::bot::{bot_row, prompt_of, script_of};
use super::conversations::{messages_of, open, row, row_by_token, write_message};
use super::settings::{checked_text, settings};

/// The conversation a visitor's token names, with its words.
fn as_chat(conversation: Conversation, items: Vec<ChatMessage>, bot: Option<BotPrompt>) -> Chat {
    let open = conversation.state != "closed";
    Chat {
        may_mail: open && super::transcript::address(&conversation).is_ok(),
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
