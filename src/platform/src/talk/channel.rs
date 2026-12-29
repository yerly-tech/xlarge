use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

use super::{
    CHANNEL_FIELDS, Family, LONGEST_CHANNEL, LONGEST_TOPIC, Written, one_said, plain_key, rule_for,
    words,
};

/// The public name of a channel in a link: `c_<its key>`.
pub fn channel_ref(key: &str) -> String {
    format!("c_{key}")
}

/// A channel's key from what a screen or a notice calls it.
pub fn channel_key(id: &str) -> Option<String> {
    let id = id.strip_prefix("channel:").unwrap_or(id);
    let key = id.strip_prefix("c_").unwrap_or(id);
    plain_key(key).then(|| key.to_string())
}

/// A channel, as its screen reads it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub topic: Option<String>,
    pub kind: String,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
}

/// One channel in a person's list, with what they have not read.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMine {
    pub id: String,
    pub name: String,
    pub topic: Option<String>,
    pub kind: String,
    pub members: i64,
    pub joined: bool,
    pub last: Option<String>,
    pub last_at: DateTime<Utc>,
    /// Messages written after this member last read it; nought for somebody
    /// who has not joined a team channel.
    pub unread: i64,
    /// The unread messages that name this person.
    pub mentions: i64,
}

/// A member, as the channel's screen lists them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: String,
    pub name: Option<String>,
}

fn channel_words(name: &str, topic: Option<&str>, kind: &str) -> Result<(String, Option<String>)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::new("talk.channel_name_needed").on_field("name"));
    }
    if name.chars().count() > LONGEST_CHANNEL {
        return Err(AppError::new("talk.channel_name_long")
            .with("most", LONGEST_CHANNEL)
            .on_field("name"));
    }
    if !matches!(kind, "team" | "topic") {
        return Err(AppError::new("talk.channel_kind").on_field("kind"));
    }
    let topic = topic.map(str::trim).filter(|topic| !topic.is_empty());
    if topic.is_some_and(|topic| topic.chars().count() > LONGEST_TOPIC) {
        return Err(AppError::new("talk.channel_topic_long")
            .with("most", LONGEST_TOPIC)
            .on_field("topic"));
    }
    Ok((name.to_string(), topic.map(str::to_string)))
}

/// A channel checked and named, to be made inside a writer's own
/// transaction: a write that is refused then leaves no channel behind. Put
/// `NewChannel::STATEMENTS` in the body and give them their values with
/// `bound`.
pub struct NewChannel {
    key: String,
    name: String,
    topic: Option<String>,
    kind: String,
    creator: String,
}

impl NewChannel {
    /// The channel and its creator as its first member. The values are the
    /// `$new_channel*` parameters `bound` gives.
    pub const STATEMENTS: &'static str = "CREATE type::record('channel', $new_channel)
             SET name = $new_channel_name, topic = $new_channel_topic ?? NONE,
                 kind = $new_channel_kind,
                 created_by = type::record('app_user', $new_channel_creator);
         CREATE type::record('channel_member', [$new_channel, $new_channel_creator])
             SET channel = type::record('channel', $new_channel),
                 person = type::record('app_user', $new_channel_creator),
                 read_at = time::now();";

    pub fn new(creator: &str, name: &str, topic: Option<&str>, kind: &str) -> Result<Self> {
        let (name, topic) = channel_words(name, topic, kind)?;
        Ok(Self {
            key: crate::ids::new_id(),
            name,
            topic,
            kind: kind.to_string(),
            creator: creator.to_string(),
        })
    }

    /// The key the channel will have.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The values `STATEMENTS` names, on this write.
    pub fn bound<'a>(&self, write: crate::db::Guarded<'a>) -> crate::db::Guarded<'a> {
        write
            .bind("new_channel", &self.key)
            .bind("new_channel_name", &self.name)
            .bind("new_channel_topic", &self.topic)
            .bind("new_channel_kind", &self.kind)
            .bind("new_channel_creator", &self.creator)
    }
}

/// Make a channel with its creator as its first member.
pub async fn create_channel(
    handle: &Handle,
    creator: &str,
    name: &str,
    topic: Option<&str>,
    kind: &str,
) -> Result<Channel> {
    let made = NewChannel::new(creator, name, topic, kind)?;
    made.bound(handle.guarded(NewChannel::STATEMENTS))
        .run()
        .await?;
    channel(handle, made.key())
        .await
        .map_err(|_| AppError::internal("talk.channel_not_kept"))
}

/// One channel, by its key or its `c_` name.
pub async fn channel(handle: &Handle, id: &str) -> Result<Channel> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CHANNEL_FIELDS} FROM ONLY type::record('channel', $id)"
        ))
        .bind(("id", key))
        .await
        .map_err(AppError::from)?;
    let row: Option<Channel> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("talk.no_such_channel"))
}

/// Whether this person takes part in the channel.
pub async fn is_member(handle: &Handle, id: &str, person: &str) -> Result<bool> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    let mut response = handle
        .conn()
        .query("RETURN record::exists(type::record('channel_member', [$id, $person]))")
        .bind(("id", key))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let there: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(there == Some(true))
}

/// A person joins a team channel. A topic channel is joined only when a
/// member adds them.
pub async fn join(handle: &Handle, id: &str, person: &str) -> Result<()> {
    let row = channel(handle, id).await?;
    if row.kind != "team" {
        return Err(AppError::forbidden("talk.channel_invite_only"));
    }
    add_member(handle, &row.id, person).await
}

/// Put a person in a channel. Joining twice changes nothing.
pub async fn add_member(handle: &Handle, id: &str, person: &str) -> Result<()> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    handle
        .guarded(
            "LET $c = type::record('channel', $id);
             IF record::exists($c) {
                 UPSERT type::record('channel_member', [$id, $person])
                     SET channel = $c, person = type::record('app_user', $person);
             };",
        )
        .bind("id", key)
        .bind("person", person.to_string())
        .run()
        .await?;
    Ok(())
}

/// Take one's own membership away. A channel left with nobody stays, with its
/// messages, until an admin removes it; a retention may empty it.
pub async fn leave(handle: &Handle, id: &str, person: &str) -> Result<()> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    handle
        .guarded("DELETE type::record('channel_member', [$id, $person]);")
        .bind("id", key)
        .bind("person", person.to_string())
        .run()
        .await?;
    Ok(())
}

/// The channel's members, by name.
pub async fn members(handle: &Handle, id: &str) -> Result<Vec<Member>> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(person) AS id, person.name AS name FROM channel_member
             WHERE channel = type::record('channel', $id)
             ORDER BY name",
        )
        .bind(("id", key))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Write in a channel. The writer must be a member; every mentioned account
/// must be one too. The message is kept, the channel's last moment moves, and
/// the writer has read up to it. Answers the message and the people to tell.
pub async fn write_channel(
    handle: &Handle,
    writer: &str,
    id: &str,
    text: &str,
    mentions: &[String],
) -> Result<Written> {
    let text = words(text)?;
    let row = channel(handle, id).await?;
    if !is_member(handle, &row.id, writer).await? {
        return Err(AppError::forbidden("talk.channel_not_a_member"));
    }
    let mut named: Vec<String> = mentions
        .iter()
        .map(|person| person.trim().to_string())
        .filter(|person| !person.is_empty() && person != writer)
        .collect();
    named.sort();
    named.dedup();
    for person in &named {
        if !is_member(handle, &row.id, person).await? {
            return Err(AppError::new("talk.mention_not_member")
                .with("person", person)
                .on_field("mentions"));
        }
    }
    let message = crate::ids::new_id();
    handle
        .guarded(
            "LET $c = type::record('channel', $id);
             CREATE type::record('channel_message', $message)
                 SET channel = $c, by = $writer, text = $text,
                     mentions = array::map($mentions, |$p| type::record('app_user', $p)),
                     at = <datetime>$now;
             UPDATE $c SET last_at = <datetime>$now;
             UPSERT type::record('channel_member', [$id, $writer])
                 SET channel = $c, person = type::record('app_user', $writer),
                     read_at = <datetime>$now;",
        )
        .bind("id", row.id.clone())
        .bind("message", &message)
        .bind("writer", writer.to_string())
        .bind("text", text)
        .bind("mentions", named.clone())
        .bind("now", handle.now())
        .run()
        .await?;
    let said = one_said(handle, Family::Channel, &message).await?;
    Ok(Written { said, told: named })
}

/// A message from somebody with no account, in a channel made for them
/// (spec 178, B42): a site visitor's chat. It is kept as a channel message
/// with no writer, so the staff side reads it in the same screen. The words
/// are the caller's to have checked.
pub async fn write_channel_as_visitor(handle: &Handle, id: &str, text: &str) -> Result<()> {
    let text = words(text)?;
    let row = channel(handle, id).await?;
    handle
        .guarded(
            "LET $c = type::record('channel', $id);
             CREATE type::record('channel_message', $message)
                 SET channel = $c, by = NONE, text = $text, mentions = [],
                     at = <datetime> $now;
             UPDATE $c SET last_at = <datetime> $now;",
        )
        .bind("id", row.id.clone())
        .bind("message", crate::ids::new_id())
        .bind("text", text)
        .bind("now", handle.now())
        .run()
        .await?;
    Ok(())
}

// A person has read a channel up to now, and its mention notice with it.
pub async fn channel_seen(handle: &Handle, id: &str, person: &str) -> Result<()> {
    let key = channel_key(id).ok_or_else(|| AppError::not_found("talk.no_such_channel"))?;
    handle
        .guarded(
            "LET $r = type::record('channel_member', [$id, $person]);
             IF $r.person IS NOT NONE {
                 UPDATE type::record('channel_member', [$id, $person]) SET read_at = <datetime>$now;
                 UPDATE notification SET read_at = read_at ?? time::now(), rule = NONE
                     WHERE user = $person AND rule = $rule AND about = $id;
             };",
        )
        .bind("id", key)
        .bind("person", person.to_string())
        .bind("now", handle.now())
        .bind("rule", rule_for(person))
        .run()
        .await?;
    Ok(())
}
