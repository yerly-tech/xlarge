use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

use super::{Family, Mine, SAID, Said};

/// How many messages with words each channel holds, in one read for a whole
/// list. A list that draws the number beside each conversation would otherwise
/// read every conversation's words one at a time: that is a read per row, and
/// inside a list answer the door is still writing, the row allowance is held
/// until it is written, so the second read waits on the first (found in
/// livechat's list, 2026-11-15). A message taken back has no words and is not
/// counted.
pub async fn message_counts(
    handle: &Handle,
    channels: &[String],
) -> Result<std::collections::HashMap<String, i64>> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Count {
        channel: String,
        messages: i64,
    }
    if channels.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $records = array::map($channels, |$id| type::record('channel', $id));
             SELECT record::id(channel) AS channel, count() AS messages
             FROM channel_message
             WHERE channel IN $records
               AND text IS NOT NONE
             GROUP BY channel",
        )
        .bind(("channels", channels.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<Count> = response.take(1).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|count| (count.channel, count.messages))
        .collect())
}

// A page of a conversation's messages, newest first.
pub async fn page(
    handle: &Handle,
    talk: &str,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Said>> {
    let source = match Family::of(talk)? {
        Family::Record => crate::page::Source {
            table: "talk_message",
            fields: SAID,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &["talk = type::record('talk', $talk)"],
        },
        Family::Pair => crate::page::Source {
            table: "chat_message",
            fields: SAID,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &["talk = type::record('chat', $talk)"],
        },
        Family::Channel => crate::page::Source {
            table: "channel_message",
            fields: SAID,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &["channel = type::record('channel', $talk)"],
        },
    };
    crate::page::read(
        handle,
        source,
        page,
        vec![("talk", serde_json::Value::String(talk.to_string()))],
        |said: &Said| crate::page::Cursor::by_id(said.id.clone()),
    )
    .await
}

// A person's conversations with others, the one moved last first.
pub async fn mine(handle: &Handle, person: &str) -> Result<Vec<Mine>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id,
                 { id: IF one = $person { other } ELSE { one },
                   name: type::record('app_user', IF one = $person { other } ELSE { one }).name } AS other,
                 type::record('app_user', IF one = $person { other } ELSE { one }).state
                     IN ['active', 'invited'] AS open,
                 { LET $talk = $this.id;
                     (SELECT VALUE text FROM chat_message WHERE talk = $talk
                         ORDER BY id DESC LIMIT 1)[0] } AS last,
                 last_at,
                 type::record('chat_reader', [record::id(id), $person]).read_at IS NONE
                     OR type::record('chat_reader', [record::id(id), $person]).read_at < last_at
                     AS unread
             FROM chat WHERE one = $person OR other = $person
             ORDER BY last_at DESC LIMIT 100",
        )
.bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
