use chrono::{DateTime, Utc};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Chat, OperatorReport, Rating};

use super::conversations::row_by_token;
use super::messages::get;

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
