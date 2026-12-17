use chrono::{DateTime, Duration, Utc};
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::Page;
use xlarge_platform::wire::tidy;
use xlarge_platform::{published, talk};

use crate::model::{Chat, ChatMessage, Conversation, Opened, Opening};

use super::bot::parse_bot;
use super::messages::get;
use super::settings::{an_address, checked_text, company_row_id, settings_in};
use super::{MESSAGE_CAP, OPENS_A_MINUTE};

/// The statements that make a chat's team channel, in the opening's own
/// transaction (`talk::NewChannel`).
const MAKE_CHANNEL: &str = talk::NewChannel::STATEMENTS;

const CONVERSATION_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, email, state, opened_at, last_at, transcript_at, version, \
     queued_at, operator, rating, rating_note, tags ?? [] AS tags";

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

pub(super) async fn write_message(
    handle: &Handle,
    channel: &str,
    by: Option<&str>,
    text: &str,
) -> Result<()> {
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

pub(super) async fn row(handle: &Handle, id: &str) -> Result<(Conversation, String)> {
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

pub(super) async fn row_by_token(handle: &Handle, token: &str) -> Result<(Conversation, String)> {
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

pub(super) async fn messages_of(handle: &Handle, channel: &str) -> Result<Vec<ChatMessage>> {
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
