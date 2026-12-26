use std::collections::BTreeMap;

use serde::Serialize;
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

use super::{Id, channel, is_member, on_record};

/// How many people put each emoji on a message, and which ones this person put.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReactionView {
    pub counts: Vec<ReactionCount>,
    /// This person's emojis, in order.
    pub mine: Vec<String>,
}

/// One emoji and how many people put it.
#[derive(Debug, Clone, Serialize)]
pub struct ReactionCount {
    pub emoji: String,
    pub count: i64,
}

#[derive(Debug, SurrealValue)]
struct ReactionRow {
    message: String,
    person: String,
    emoji: String,
}

fn an_emoji(raw: &str) -> Result<String> {
    let emoji = raw.trim();
    let count = emoji.chars().count();
    if count == 0 || count > 32 || emoji.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AppError::new("talk.bad_emoji").on_field("emoji"));
    }
    Ok(emoji.to_string())
}

async fn message_channel(handle: &Handle, message: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(channel) FROM ONLY type::record('channel_message', $message)",
        )
        .bind(("message", message.to_string()))
        .await
        .map_err(AppError::from)?;
    let channel: Option<String> = response.take(0).map_err(AppError::from)?;
    channel.ok_or_else(|| AppError::not_found("talk.no_such_message"))
}

/// The two reaction tables this code writes. A name from anywhere else is
/// refused, and the query binds the name rather than writing it in.
fn reaction_home(table: &str, message_table: &str) -> Result<(&'static str, &'static str)> {
    match (table, message_table) {
        ("channel_reaction", "channel_message") => Ok(("channel_reaction", "channel_message")),
        ("talk_reaction", "talk_message") => Ok(("talk_reaction", "talk_message")),
        _ => Err(AppError::internal("talk.bad_home")),
    }
}

/// Whether this person already put this emoji on this message.
async fn holding(
    handle: &Handle,
    table: &str,
    message_table: &str,
    message: &str,
    person: &str,
    emoji: &str,
) -> Result<bool> {
    let (table, message_table) = reaction_home(table, message_table)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE emoji FROM type::table($table)
             WHERE message = type::record($message_table, $message)
               AND person = type::record('app_user', $person)
               AND emoji = $emoji
             ORDER BY id LIMIT 1",
        )
        .bind(("table", table.to_string()))
        .bind(("message_table", message_table.to_string()))
        .bind(("message", message.to_string()))
        .bind(("person", person.to_string()))
        .bind(("emoji", emoji.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// Put this emoji on, or take the same one off. A second emoji is its own row,
/// so the database's unique key on message, person and emoji is what stops a
/// double. Looked up by those fields, so a row written under the older id
/// (message and person alone) still toggles.
async fn toggle(
    handle: &Handle,
    table: &str,
    message_table: &str,
    message: &str,
    person: &str,
    emoji: &str,
) -> Result<()> {
    let (table, message_table) = reaction_home(table, message_table)?;
    if holding(handle, table, message_table, message, person, emoji).await? {
        handle
            .guarded(
                "DELETE type::table($table)
                 WHERE message = type::record($message_table, $message)
                   AND person = type::record('app_user', $person)
                   AND emoji = $emoji;",
            )
            .bind("table", table.to_string())
            .bind("message_table", message_table.to_string())
            .bind("message", message.to_string())
            .bind("person", person.to_string())
            .bind("emoji", emoji.to_string())
            .run()
            .await?;
    } else {
        handle
            .guarded(
                "CREATE type::table($table) SET
                     message = type::record($message_table, $message),
                     person = type::record('app_user', $person),
                     emoji = $emoji;",
            )
            .bind("table", table.to_string())
            .bind("message_table", message_table.to_string())
            .bind("message", message.to_string())
            .bind("person", person.to_string())
            .bind("emoji", emoji.to_string())
            .run()
            .await?;
    }
    Ok(())
}

async fn message_talk(handle: &Handle, message: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(talk) FROM ONLY type::record('talk_message', $message)")
        .bind(("message", message.to_string()))
        .await
        .map_err(AppError::from)?;
    let talk: Option<String> = response.take(0).map_err(AppError::from)?;
    talk.ok_or_else(|| AppError::not_found("talk.no_such_message"))
}

/// The emojis on these messages, counted, and the ones `me` put on each.
async fn reactions_in(
    handle: &Handle,
    table: &str,
    message_table: &str,
    messages: &[String],
    me: &str,
) -> Result<BTreeMap<String, ReactionView>> {
    let mut out: BTreeMap<String, ReactionView> = BTreeMap::new();
    if messages.is_empty() {
        return Ok(out);
    }
    let (table, message_table) = reaction_home(table, message_table)?;
    let mut response = handle
        .conn()
        .query(
            "LET $messages = array::map($ids, |$id| type::record($message_table, $id));
             SELECT record::id(message) AS message, record::id(person) AS person, emoji
             FROM type::table($table)
             WHERE message IN $messages",
        )
        .bind(("table", table.to_string()))
        .bind(("message_table", message_table.to_string()))
        .bind(("ids", messages.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<ReactionRow> = response.take(1).map_err(AppError::from)?;
    let mut grouped: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    for row in rows {
        *grouped
            .entry(row.message.clone())
            .or_default()
            .entry(row.emoji.clone())
            .or_default() += 1;
        if row.person == me {
            let mine = &mut out.entry(row.message).or_default().mine;
            if !mine.contains(&row.emoji) {
                mine.push(row.emoji);
            }
        }
    }
    for view in out.values_mut() {
        view.mine.sort();
    }
    for (message, counts) in grouped {
        let mut counts: Vec<ReactionCount> = counts
            .into_iter()
            .map(|(emoji, count)| ReactionCount { emoji, count })
            .collect();
        counts.sort_by(|one, other| one.emoji.cmp(&other.emoji));
        out.entry(message).or_default().counts = counts;
    }
    Ok(out)
}

/// The emojis on these channel messages, counted, and the ones `me` put.
pub async fn reactions(
    handle: &Handle,
    messages: &[String],
    me: &str,
) -> Result<BTreeMap<String, ReactionView>> {
    reactions_in(handle, "channel_reaction", "channel_message", messages, me).await
}

/// The emojis on these record messages, counted, and the ones `me` put.
pub async fn record_reactions(
    handle: &Handle,
    messages: &[String],
    me: &str,
) -> Result<BTreeMap<String, ReactionView>> {
    reactions_in(handle, "talk_reaction", "talk_message", messages, me).await
}

/// Set this person's emoji on a channel message. The same emoji again clears
/// that one. Another stays. The person must be a member.
pub async fn react(
    handle: &Handle,
    channel_id: &str,
    message: &str,
    person: &str,
    emoji: &str,
) -> Result<ReactionView> {
    let channel = channel(handle, channel_id).await?;
    if !is_member(handle, &channel.id, person).await? {
        return Err(AppError::forbidden("talk.channel_not_a_member"));
    }
    let emoji = an_emoji(emoji)?;
    let home = message_channel(handle, message).await?;
    if home != channel.id {
        return Err(AppError::not_found("talk.no_such_message"));
    }
    toggle(
        handle,
        "channel_reaction",
        "channel_message",
        message,
        person,
        &emoji,
    )
    .await?;
    let view = reactions(handle, &[message.to_string()], person).await?;
    Ok(view.get(message).cloned().unwrap_or_default())
}

/// Set this person's emoji on a record's message. The same emoji again clears
/// that one. Whether the person may read the record is the caller's to have
/// checked: the server does, before it calls this.
pub async fn react_on(
    handle: &Handle,
    kind: &str,
    record: &str,
    message: &str,
    person: &str,
    emoji: &str,
) -> Result<ReactionView> {
    let emoji = an_emoji(emoji)?;
    let expected = on_record(kind, record);
    if !matches!(Id::parse(&expected), Some(Id::Record { .. })) {
        return Err(AppError::not_found("talk.no_such_message"));
    }
    let home = message_talk(handle, message).await?;
    if home != expected {
        return Err(AppError::not_found("talk.no_such_message"));
    }
    toggle(
        handle,
        "talk_reaction",
        "talk_message",
        message,
        person,
        &emoji,
    )
    .await?;
    let view = record_reactions(handle, &[message.to_string()], person).await?;
    Ok(view.get(message).cloned().unwrap_or_default())
}
