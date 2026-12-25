use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

use super::landing::may_land;
use super::settings::aliases;

/// Whether a record is already written under this id: an earlier read wrote
/// it and stopped before it said so. A table this workspace does not have
/// yet holds no record.
pub(crate) async fn written_before(handle: &Handle, table: &str, id: &str) -> Result<bool> {
    if id.is_empty() {
        return Ok(false);
    }
    let found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record($table, $id)")
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
        .and_then(|mut response| response.take::<Vec<String>>(0));
    match found {
        Ok(rows) => Ok(!rows.is_empty()),
        Err(err) if crate::activities::missing_table(&err.to_string()) => Ok(false),
        Err(err) => Err(AppError::from(err)),
    }
}

/// The ids among these that are done. A letter still waiting is fetched again.
pub(super) async fn already_among(handle: &Handle, ids: Vec<String>) -> Result<HashSet<String>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE (listing ?? message_id) FROM mail_fetched
             WHERE (listing ?? message_id) IN $ids AND (done ?? true) = true",
        )
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().collect())
}

/// The letters that wait for the owner's word, as `review` says. A reader
/// never takes one on its own.
fn held_states() -> Vec<String> {
    ["unsure", "moved", "gone", "refused"]
        .map(str::to_string)
        .to_vec()
}

/// The ids among these that wait for the owner's word. They are not fetched:
/// nothing a read could do with them is right until the owner says.
pub(super) async fn held_among(handle: &Handle, ids: Vec<String>) -> Result<HashSet<String>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE (listing ?? message_id) FROM mail_fetched
             WHERE (listing ?? message_id) IN $ids AND done = false AND review IN $held",
        )
        .bind(("ids", ids))
        .bind(("held", held_states()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().collect())
}

#[derive(Debug, SurrealValue)]
struct WaitingRow {
    message_id: String,
    alias: String,
}

/// The ids among these that an earlier read gave back because their app is
/// closed, and whose alias still names a closed app. They are not fetched
/// again: they are the oldest letters, and would take every night's limit
/// before the letters after them.
pub(super) async fn waiting_for_an_app(ctx: &Ctx, ids: Vec<String>) -> Result<HashSet<String>> {
    let closed: Vec<String> = aliases(ctx.handle())
        .await?
        .into_iter()
        .filter(|alias| may_land(ctx, &alias.target).is_err())
        .map(|alias| alias.local)
        .collect();
    if ids.is_empty() || closed.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT message_id, alias FROM mail_fetched
             WHERE message_id IN $ids AND done = false AND landed = NONE
                 AND claimed_at = NONE AND alias != NONE",
        )
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<WaitingRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| closed.contains(&row.alias))
        .map(|row| row.message_id)
        .collect())
}

/// After UIDVALIDITY changes the digest still finds the same letter.
/// Remember its new UID without disturbing a review or a concurrent claim.
pub(super) async fn refresh_listing(
    handle: &Handle,
    message_id: &str,
    listing: &str,
) -> Result<()> {
    handle
        .guarded(
            "UPDATE mail_fetched SET listing = $listing WHERE message_id = $id
             AND ((done ?? true) = true OR review IN $held);",
        )
        .bind("id", message_id)
        .bind("listing", listing)
        .bind("held", held_states())
        .run()
        .await?;
    Ok(())
}

/// Whether this message is done: landed, filed nowhere, or unreadable. A
/// letter still waiting is not: the claim decides who takes it.
pub(super) async fn already(handle: &Handle, message_id: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM mail_fetched
             WHERE message_id = $id AND (done ?? true) = true LIMIT 1",
        )
        .bind(("id", message_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// `Ok(false)` when this message was already remembered. What is remembered
/// here is done: a letter filed nowhere, or one that cannot be read.
pub(crate) async fn remember(
    handle: &Handle,
    message_id: &str,
    alias: Option<&str>,
    landed: Option<&str>,
    target: &str,
) -> Result<bool> {
    match handle
        .guarded(
            "CREATE mail_fetched SET message_id = $message_id, alias = $alias ?? NONE,
                 landed = $landed ?? NONE, target = $target, done = true;",
        )
        .bind("message_id", message_id.to_string())
        .bind("alias", alias.map(str::to_string))
        .bind("landed", landed.map(str::to_string))
        .bind("target", target.to_string())
        .run()
        .await
    {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

/// A letter not landed yet, as the owner sees it: what it is remembered by,
/// the address it came to, where that address landed it when it was read,
/// and, when it waits for the owner's word, why.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct WaitingLetter {
    pub message_id: String,
    pub alias: Option<String>,
    pub target: String,
    pub review: Option<String>,
    pub refusal: Option<String>,
    pub at: DateTime<Utc>,
}

/// How many waiting letters `mail.waiting` lists, oldest first.
const WAITING_LISTED: i64 = 500;

/// The letters not landed yet, oldest first: the ones that wait for the
/// owner's word, and the ones a later read takes. A read lists only the
/// newest messages of the mailbox ([`ReadLimits::listed`]), so a letter
/// older than those is found here by its `Message-ID`.
pub async fn waiting(handle: &Handle) -> Result<Vec<WaitingLetter>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT message_id, alias, target, review, refusal, at FROM mail_fetched
             WHERE done = false ORDER BY at, message_id LIMIT $most",
        )
        .bind(("most", WAITING_LISTED))
        .await
        .map_err(AppError::from)?;
    let mut letters: Vec<WaitingLetter> = found.take(0).map_err(AppError::from)?;
    if letters.iter().any(|letter| letter.refusal.is_some()) {
        let language = crate::language::of_workspace(handle).await?;
        let mut sentences = std::collections::HashMap::new();
        for code in letters
            .iter_mut()
            .filter_map(|letter| letter.refusal.as_mut())
        {
            let sentence = sentences
                .entry(code.clone())
                .or_insert_with(|| super::port::refusal_sentence(language.as_deref(), code));
            code.clone_from(sentence);
        }
    }
    Ok(letters)
}

/// `land` lets the next read finish the letter. `leave` marks it done,
/// even if the owner approved it but no read has reached it since.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub message_id: String,
    pub decision: String,
}

/// Write the owner's word on a letter that waits for it.
pub async fn decide_waiting(handle: &Handle, asked: Decision) -> Result<WaitingLetter> {
    let (done, review) = match asked.decision.as_str() {
        "land" => (false, "approved"),
        "leave" => (true, "left"),
        _ => {
            return Err(AppError::new("mail.waiting_bad_decision").on_field("decision"));
        }
    };
    let mut committed = handle
        .guarded(
            "UPDATE mail_fetched SET done = $done, review = $review, refusal = NONE, claim = NONE,
                 claimed_at = NONE
                 WHERE message_id = $message_id AND done = false
                     AND (review IN $held OR ($done AND review = 'approved'))
                 RETURN message_id, alias, target, review, refusal, at;",
        )
        .bind("message_id", asked.message_id.trim().to_string())
        .bind("done", done)
        .bind("review", review.to_string())
        .bind("held", held_states())
        .run()
        .await?;
    let rows: Vec<WaitingLetter> = committed.answer()?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::not_found("mail.waiting_no_such").with("messageId", asked.message_id.trim())
    })
}

/// How long a reader holds a letter it claimed. Landing one letter takes
/// seconds; a claim older than this belongs to a reader that stopped, and the
/// next read takes the letter over.
pub(super) const CLAIM_FOR: chrono::TimeDelta = chrono::TimeDelta::minutes(10);

/// A letter this reader holds: the id its record is written under, and the
/// record an earlier read already landed it on.
#[derive(Debug, Clone)]
pub(crate) struct Claimed {
    token: String,
    pub(crate) record: String,
    pub(crate) target: String,
    pub(crate) landed: Option<String>,
}

/// What a claim found.
pub(crate) enum Claim {
    /// This reader holds the letter now.
    Mine(Claimed),
    /// Another reader holds it, and its claim is fresh.
    Held,
    /// Its work is written.
    Done,
    /// It waits for the owner's word, and no reader takes it.
    Review,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ClaimRow {
    record: Option<String>,
    target: String,
    landed: Option<String>,
    done: bool,
    mine: bool,
    held: bool,
}

/// Claim one letter, in one guarded write: a new letter is remembered as
/// waiting and held by this reader; a waiting letter whose claim is old or
/// was given back is taken over, with the record id it already had. A
/// letter that waits for the owner's word is never taken; one the owner said
/// to land is, and the owner's word is spent. A waiting letter whose address
/// now lands somewhere else than when it was claimed (another alias, target
/// or channel or opening) is not taken: it waits for the owner (`moved`),
/// because a read must not land old mail where an address happens to point
/// now. Compare the route with the last claim's `alias_target` (before
/// version 107, `target`) and, since version 105, its `alias_record`.
/// Once a record exists, `target` still names its table even if the owner
/// approves a move. The unique index on `message_id` and the write's retry
/// on a conflict let one reader through.
pub(crate) async fn claim(
    handle: &Handle,
    now: DateTime<Utc>,
    message_id: &str,
    alias: Option<&str>,
    target: &str,
    alias_record: Option<&str>,
) -> Result<Claim> {
    let token = crate::ids::new_id();
    let committed = handle
        .guarded(
            "LET $alias_now = $alias ?? NONE;
             LET $record_now = $alias_record ?? NONE;
             LET $row = (SELECT done, claimed_at, review, alias, target, alias_target, alias_record
                         FROM mail_fetched WHERE message_id = $message_id LIMIT 1)[0];
             LET $free = $row != NONE AND ($row.done ?? true) = false
                 AND $row.review NOT IN $held
                 AND ($row.claimed_at = NONE OR $row.claimed_at < <datetime> $stale);
             LET $moved = $row.review != 'approved'
                 AND ($row.alias != $alias_now OR ($row.alias_target ?? $row.target) != $target
                     OR ($row.alias_record != NONE AND $row.alias_record != $record_now));
             IF $row = NONE {
                 CREATE mail_fetched SET message_id = $message_id, alias = $alias_now,
                     target = $target, alias_target = $target, alias_record = $record_now,
                     done = false, record = $record, claim = $claim, claimed_at = <datetime> $now;
             } ELSE IF $free AND $moved {
                 UPDATE mail_fetched SET review = 'moved'
                     WHERE message_id = $message_id AND done = false;
             } ELSE IF $free {
                 UPDATE mail_fetched SET claim = $claim, claimed_at = <datetime> $now,
                     record = record ?? $record, alias = $alias_now,
                     target = IF landed = NONE THEN $target ELSE target END,
                     alias_target = $target, alias_record = $record_now, review = NONE
                     WHERE message_id = $message_id AND done = false;
             };
             RETURN (SELECT record, target, landed, done ?? true AS done, (claim ?? '') = $claim AS mine,
                         review IN $held AS held
                     FROM mail_fetched WHERE message_id = $message_id);",
        )
        .bind("message_id", message_id.to_string())
        .bind("alias", alias.map(str::to_string))
        .bind("target", target.to_string())
        .bind("alias_record", alias_record.map(str::to_string))
        .bind("record", crate::ids::new_id())
        .bind("claim", &token)
        .bind("now", now)
        .bind("stale", now - CLAIM_FOR)
        .bind("held", held_states())
        .run()
        .await;
    let rows: Vec<ClaimRow> = match committed {
        Ok(mut committed) => committed.answer()?,
        // Another reader created the row first and holds it.
        Err(err) if err.code == "db.duplicate" => return Ok(Claim::Held),
        Err(err) => return Err(err),
    };
    let Some(row) = rows.into_iter().next() else {
        return Ok(Claim::Held);
    };
    Ok(if row.done {
        Claim::Done
    } else if row.held {
        Claim::Review
    } else if row.mine {
        Claim::Mine(Claimed {
            token,
            record: row.record.unwrap_or_default(),
            target: row.target,
            landed: row.landed,
        })
    } else {
        Claim::Held
    })
}

/// Say which record a claimed letter landed on, before its files are kept.
pub(crate) async fn stamp(handle: &Handle, message_id: &str, landed: &str) -> Result<()> {
    handle
        .guarded("UPDATE mail_fetched SET landed = $landed WHERE message_id = $message_id;")
        .bind("message_id", message_id.to_string())
        .bind("landed", landed.to_string())
        .run()
        .await?;
    Ok(())
}

/// A claimed letter's work is written: it is never landed again.
pub(crate) async fn finish(handle: &Handle, message_id: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE mail_fetched SET done = true, claim = NONE, claimed_at = NONE,
                     review = NONE
                 WHERE message_id = $message_id;",
        )
        .bind("message_id", message_id.to_string())
        .run()
        .await?;
    Ok(())
}

/// Give up only our own claim and hold the letter in the same write.
/// Without a Message-ID the list cannot know the digest of the body.
/// Remember its mailbox key as well, including after the owner leaves it.
pub(super) async fn refuse(
    handle: &Handle,
    message_id: &str,
    claimed: &Claimed,
    code: &str,
    listing: Option<&str>,
) -> Result<()> {
    let mut committed = handle
        .guarded(
            "UPDATE mail_fetched SET review = 'refused', refusal = $code,
             listing = $listing ?? NONE, claim = NONE, claimed_at = NONE
         WHERE message_id = $message_id AND claim = $claim AND done = false
         RETURN VALUE message_id;",
        )
        .bind("message_id", message_id)
        .bind("claim", &claimed.token)
        .bind("code", code)
        .bind("listing", listing)
        .run()
        .await?;
    let changed: Vec<String> = committed.answer()?;
    if changed.is_empty() {
        return Err(AppError::conflict("db.conflict"));
    }
    Ok(())
}

/// Give back a claim whose work failed, so the next read takes the letter
/// again at once, with the record id and the landing it already has.
pub(crate) async fn release(handle: &Handle, message_id: &str, claimed: &Claimed) -> Result<()> {
    handle
        .guarded(
            "UPDATE mail_fetched SET claim = NONE, claimed_at = NONE
                 WHERE message_id = $message_id AND claim = $claim AND done = false;",
        )
        .bind("message_id", message_id)
        .bind("claim", &claimed.token)
        .run()
        .await?;
    Ok(())
}
