//! Writing to the team (spec 036): a person's conversations with yerly.tech's
//! team, from YerlyBot's bubble.
//!
//! Kept in the workspace and nowhere else. The product sends nobody anything:
//! the company console reads the conversations through the company door and
//! answers there, as the machine acting for one of its accounts
//! (`Ctx::acting_for("console", …)`), so the console keeps no copy and an
//! account deleted takes its conversations with it (`identity::delete_account`).
//! In the workspace only the person who wrote reads a conversation: not the
//! owner, not an agent.
//!
//! A conversation is a thread and its messages. The thread's row is written
//! with every message, by either side, in the same transaction, which is what
//! keeps its state — waiting for the team, or answered — true when the two
//! sides write at once (ADR 0014).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

/// The longest message taken, in characters: a page of text.
pub const LONGEST: usize = 4000;

/// How many messages of a thread are answered with it, newest kept.
const MOST_MESSAGES: usize = 200;

/// A conversation as its writer sees it in their list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
pub struct Summary {
    pub id: String,
    pub screen: Option<String>,
    pub state: String,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// The newest message's words, to recognise it by.
    pub last: Option<String>,
    /// Whose side wrote last.
    pub last_side: Option<String>,
}

/// One message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
pub struct Message {
    pub side: String,
    pub text: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// A conversation, read.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
pub struct Thread {
    pub id: String,
    pub screen: Option<String>,
    pub state: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub messages: Vec<Message>,
}

/// A conversation as the team reads it: who wrote, by name and role, and
/// never their address.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
pub struct ForTheTeam {
    pub id: String,
    pub name: String,
    /// `owner`, `manager`, …: the dictionary's word in the console's
    /// language is the console's to say.
    pub role: String,
    pub screen: Option<String>,
    pub state: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub messages: Vec<Message>,
}

/// What somebody typed, as it is kept: trimmed, and neither empty nor longer
/// than a page.
fn words(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::new("support.empty").on_field("text"));
    }
    if text.chars().count() > LONGEST {
        return Err(AppError::new("support.too_long")
            .with("most", LONGEST)
            .on_field("text"));
    }
    Ok(text.to_string())
}

/// A person writes to the team: a new conversation, or another message in one
/// of theirs, which waits for the team again. Answers the conversation's id.
///
/// The person's own, and a person's alone: an agent does not write to the
/// team for anybody, and a conversation that is not theirs is answered as one
/// that does not exist.
pub async fn write(
    ctx: &Ctx,
    text: &str,
    screen: Option<&str>,
    thread: Option<&str>,
) -> Result<String> {
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("support.person_only"));
    }
    let text = words(text)?;
    let screen = screen
        .map(str::trim)
        .filter(|screen| !screen.is_empty())
        .map(|screen| screen.chars().take(120).collect::<String>());
    let id = thread.map_or_else(crate::ids::new_id, str::to_string);
    ctx.handle()
        .guarded(
            "LET $me = type::record('app_user', $person);
             LET $t = type::record('support_thread', $id);
             IF $new {
                 CREATE type::record('support_thread', $id) SET
                     author = $me, screen = $screen ?? NONE;
             } ELSE {
                 IF $t.author != $me { THROW '{\"code\":\"support.not_found\"}' };
                 UPDATE type::record('support_thread', $id) SET
                     state = 'open', updated_at = time::now();
             };
             CREATE support_message SET thread = $t, side = 'person', by = $person, text = $text;",
        )
        .bind("person", ctx.actor())
        .bind("id", &id)
        .bind("new", thread.is_none())
        .bind("screen", screen)
        .bind("text", text)
        .run()
        .await?;
    Ok(id)
}

/// The team answers (spec 036): only the console, acting through the company
/// door; a person in the workspace, the owner included, is refused, so nobody
/// can put words in the team's mouth. The conversation is answered, and its
/// writer's bell rings.
pub async fn reply(ctx: &Ctx, thread: &str, text: &str) -> Result<()> {
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("support.team_only"));
    }
    let text = words(text)?;
    let mut answered = ctx
        .handle()
        .guarded(
            "LET $t = type::record('support_thread', $id);
             IF $t.author = NONE { THROW '{\"code\":\"support.not_found\"}' };
             UPDATE type::record('support_thread', $id) SET
                 state = 'answered', updated_at = time::now();
             CREATE support_message SET thread = $t, side = 'team', by = $by, text = $text;
             RETURN record::id($t.author);",
        )
        .bind("id", thread)
        .bind("by", ctx.actor())
        .bind("text", text)
        .run()
        .await?;
    let author: Option<String> = answered.take(4)?;
    if let Some(author) = author {
        let told = crate::notify::raise(
            ctx.handle(),
            crate::notify::Message::to(crate::notify::To::Person(author), "support.replied"),
        )
        .await;
        // The answer is kept whether or not the bell rang: the person finds
        // it in their messages either way.
        if let Err(err) = told {
            tracing::warn!(code = %err.code, "the team's answer rang no bell");
        }
    }
    Ok(())
}

/// A person's conversations, the one moved last first.
pub async fn mine(handle: &Handle, person: &str) -> Result<Vec<Summary>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, screen, state, updated_at,
                 { LET $thread = $this.id;
                     (SELECT VALUE text FROM support_message WHERE thread = $thread
                         ORDER BY at DESC LIMIT 1)[0] } AS last,
                 { LET $thread = $this.id;
                     (SELECT VALUE side FROM support_message WHERE thread = $thread
                         ORDER BY at DESC LIMIT 1)[0] } AS last_side
             FROM support_thread WHERE author = type::record('app_user', $person)
             ORDER BY updated_at DESC LIMIT 100",
        )
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One of a person's conversations, with its messages; another's is answered
/// as one that does not exist.
pub async fn one(handle: &Handle, person: &str, id: &str) -> Result<Thread> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, screen, state, created_at, updated_at,
                 {{ LET $thread = $this.id;
                     (SELECT side, text, at FROM support_message WHERE thread = $thread
                         ORDER BY at DESC LIMIT {MOST_MESSAGES}) }} AS messages
             FROM ONLY type::record('support_thread', $id)
             WHERE author = type::record('app_user', $person)"
        ))
        .bind(("id", id.to_string()))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Thread> = response.take(0).map_err(AppError::from)?;
    let mut thread = found.ok_or_else(|| AppError::not_found("support.not_found"))?;
    thread.messages.reverse();
    Ok(thread)
}

/// The conversations as the team reads them, waiting or answered, the one
/// moved last first; a hundred at most.
pub async fn for_the_team(handle: &Handle, state: Option<&str>) -> Result<Vec<ForTheTeam>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, author.name AS name, author.role AS role,
                 screen, state, created_at, updated_at,
                 {{ LET $thread = $this.id;
                     (SELECT side, text, at FROM support_message WHERE thread = $thread
                         ORDER BY at DESC LIMIT {MOST_MESSAGES}) }} AS messages
             FROM support_thread WHERE $state = NONE OR state = $state
             ORDER BY updated_at DESC LIMIT 100"
        ))
        .bind(("state", state.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let mut threads: Vec<ForTheTeam> = response.take(0).map_err(AppError::from)?;
    for thread in &mut threads {
        thread.messages.reverse();
    }
    Ok(threads)
}

/// What the workspace's people asked the team for and still wait on (spec
/// 085): the screens of the open conversations that ask about something, as
/// `workspace.module:<key>` asks for a paid module. The console reads which,
/// never who.
pub async fn waiting_about(handle: &Handle, prefix: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE screen FROM support_thread
             WHERE state = 'open' AND screen != NONE AND string::starts_with(screen, $prefix)",
        )
        .bind(("prefix", prefix.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut screens: Vec<String> = response.take(0).map_err(AppError::from)?;
    screens.sort();
    screens.dedup();
    Ok(screens)
}

/// How many conversations wait for the team.
pub async fn waiting(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("RETURN count(SELECT VALUE id FROM support_thread WHERE state = 'open')")
        .await
        .map_err(AppError::from)?;
    let counted: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(counted.unwrap_or(0))
}
