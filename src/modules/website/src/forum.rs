//! A forum (spec 179, gap B25). A portal customer asks, answers, votes once
//! and accepts one answer. A moderator hides a question or an answer. The
//! public page shows plain text. A question carries up to five tags, and the
//! board filters by one. Karma is a number this module works out from
//! accepted answers and votes; it grants nothing by itself.
//! The author is the portal session's customer and is not drawn.

use std::collections::HashMap;

use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Forum, ForumAnswer, ForumQuestion};

mod read;
mod write;

pub use read::{
    answer, board, board_with_tag, boards, forum, karma_of, public_paths, question, thread,
};
pub use write::{accept, ask, create_forum, hide_answer, hide_question, reply, update_forum, vote};

const MOST_QUESTIONS: usize = 200;
const MOST_ANSWERS: usize = 100;
const MOST_VOTES: usize = 1000;
const MOST_NAME: usize = 200;
const MOST_TITLE: usize = 300;
const MOST_BODY: usize = 4_000;
const MOST_TAGS: usize = 5;
const MOST_TAG: usize = 40;
/// What one accepted answer adds to its author's karma (gap B25). A vote
/// adds its own direction, so an upvote is one and a downvote takes one.
const ACCEPTED: i64 = 5;

const FORUM_FIELDS: &str =
    "record::id(id) AS id, name, slug, description, published, archived, version";

const QUESTION_FIELDS: &str = "record::id(id) AS id, record::id(forum) AS forum, title, slug, \
     body, author, tags, IF accepted = NONE THEN NONE ELSE record::id(accepted) END AS accepted, \
     hidden, version";

const ANSWER_FIELDS: &str =
    "record::id(id) AS id, record::id(question) AS question, body, author, hidden, version";

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct VoteRow {
    id: String,
    direction: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct DirectionOnly {
    direction: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CountOnly {
    n: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Mark {
    target: String,
    direction: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct QuestionRef {
    question: String,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct QuestionPath {
    forum_slug: String,
    slug: String,
}

async fn live_forum(handle: &Handle, id: &str) -> Result<Forum> {
    let forum = forum(handle, id).await?;
    if forum.published && !forum.archived {
        Ok(forum)
    } else {
        Err(AppError::not_found("website.not_found"))
    }
}

async fn open_question(handle: &Handle, id: &str) -> Result<ForumQuestion> {
    let asked = question(handle, id).await?;
    if asked.hidden {
        return Err(AppError::not_found("website.not_found"));
    }
    live_forum(handle, &asked.forum).await?;
    Ok(asked)
}

async fn visible(handle: &Handle, kind: &str, target: &str) -> Result<()> {
    if kind == "question" {
        open_question(handle, target).await?;
        return Ok(());
    }
    let reply = answer(handle, target).await?;
    if reply.hidden {
        return Err(AppError::not_found("website.not_found"));
    }
    open_question(handle, &reply.question).await?;
    Ok(())
}

async fn forum_by_slug(handle: &Handle, slug: &str) -> Result<Option<Forum>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FORUM_FIELDS} FROM forum
             WHERE slug_key = fn::fold_key($slug)
               AND published = true AND archived = false
             LIMIT 1"
        ))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Forum> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn question_by_slug(
    handle: &Handle,
    forum_id: &str,
    slug: &str,
) -> Result<Option<ForumQuestion>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUESTION_FIELDS} FROM forum_question
             WHERE forum = type::record('forum', $forum) AND slug_key = fn::fold_key($slug)
             LIMIT 1"
        ))
        .bind(("forum", forum_id.to_string()))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ForumQuestion> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|mut row| {
        row.accepted = blank(row.accepted);
        row
    }))
}

async fn open_questions(
    handle: &Handle,
    forum_id: &str,
    tag: Option<&str>,
) -> Result<Vec<ForumQuestion>> {
    let mut response = match tag {
        Some(tag) => {
            handle
                .conn()
                .query(format!(
                    "SELECT {QUESTION_FIELDS} FROM forum_question
                     WHERE forum = type::record('forum', $forum) AND hidden = false
                       AND $tag IN tags
                     ORDER BY created_at
                     LIMIT 200"
                ))
                .bind(("forum", forum_id.to_string()))
                .bind(("tag", tag.to_string()))
                .await
        }
        None => {
            handle
                .conn()
                .query(format!(
                    "SELECT {QUESTION_FIELDS} FROM forum_question
                     WHERE forum = type::record('forum', $forum) AND hidden = false
                     ORDER BY created_at
                     LIMIT 200"
                ))
                .bind(("forum", forum_id.to_string()))
                .await
        }
    }
    .map_err(AppError::from)?;
    let rows: Vec<ForumQuestion> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|mut row| {
            row.accepted = blank(row.accepted);
            row
        })
        .collect())
}

async fn open_answers(handle: &Handle, question_id: &str) -> Result<Vec<ForumAnswer>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ANSWER_FIELDS} FROM forum_answer
             WHERE question = type::record('forum_question', $question) AND hidden = false
             ORDER BY created_at
             LIMIT 100"
        ))
        .bind(("question", question_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn question_ids(handle: &Handle, forum_id: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM forum_question
             WHERE forum = type::record('forum', $forum)
             ORDER BY id LIMIT 200",
        )
        .bind(("forum", forum_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn answer_ids(handle: &Handle, question_id: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM forum_answer
             WHERE question = type::record('forum_question', $question)
             ORDER BY id LIMIT 100",
        )
        .bind(("question", question_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn reply_counts(handle: &Handle, ids: &[String]) -> Result<HashMap<String, i64>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(question) AS question FROM forum_answer
             WHERE hidden = false AND record::id(question) IN $ids
             ORDER BY id LIMIT 20000",
        )
        .bind(("ids", ids.to_vec()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<QuestionRef> = response.take(0).map_err(AppError::from)?;
    let mut counts = HashMap::new();
    for row in rows {
        *counts.entry(row.question).or_insert(0) += 1;
    }
    Ok(counts)
}

async fn scores(handle: &Handle, kind: &str, ids: &[String]) -> Result<HashMap<String, i64>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT target, direction FROM forum_vote
             WHERE target_kind = $kind AND target IN $ids
             ORDER BY id LIMIT 20000",
        )
        .bind(("kind", kind.to_string()))
        .bind(("ids", ids.to_vec()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Mark> = response.take(0).map_err(AppError::from)?;
    let mut totals = HashMap::new();
    for row in rows {
        *totals.entry(row.target).or_insert(0) += row.direction;
    }
    Ok(totals)
}

async fn directions(handle: &Handle, kind: &str, target: &str) -> Result<Vec<i64>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT direction FROM forum_vote
             WHERE target_kind = $kind AND target = $target
             ORDER BY id LIMIT 1000",
        )
        .bind(("kind", kind.to_string()))
        .bind(("target", target.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DirectionOnly> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(|row| row.direction).collect())
}

async fn score_of(handle: &Handle, kind: &str, target: &str) -> Result<i64> {
    Ok(directions(handle, kind, target).await?.into_iter().sum())
}

async fn find_vote(
    handle: &Handle,
    subject: &str,
    kind: &str,
    target: &str,
) -> Result<Option<VoteRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, direction FROM forum_vote
             WHERE subject = $subject AND target_kind = $kind AND target = $target
             LIMIT 1",
        )
        .bind(("subject", subject.to_string()))
        .bind(("kind", kind.to_string()))
        .bind(("target", target.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<VoteRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn free_slug(handle: &Handle, forum_id: &str, base: &str) -> Result<String> {
    if !slug_taken(handle, forum_id, base).await? {
        return Ok(base.to_string());
    }
    for n in 2..30 {
        let candidate = format!("{base}-{n}");
        if !slug_taken(handle, forum_id, &candidate).await? {
            return Ok(candidate);
        }
    }
    Err(AppError::conflict("website.address_taken").on_field("slug"))
}

async fn slug_taken(handle: &Handle, forum_id: &str, slug: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM forum_question
             WHERE forum = type::record('forum', $forum) AND slug_key = fn::fold_key($slug)
             LIMIT 1",
        )
        .bind(("forum", forum_id.to_string()))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

fn slug_base(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= 60 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "question".to_string()
    } else {
        out
    }
}

fn kind_of(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if matches!(text.as_str(), "question" | "answer") {
        Ok(text)
    } else {
        Err(AppError::new("website.forum.bad_kind").on_field("kind"))
    }
}

fn direction_of(value: i64) -> Result<i64> {
    if value == 1 || value == -1 {
        Ok(value)
    } else {
        Err(AppError::new("website.forum.bad_vote").on_field("direction"))
    }
}

fn target_of(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field("target"));
    }
    if text.chars().count() > 40 || text.len() > 40 {
        return Err(AppError::new("website.too_long").on_field("target"));
    }
    Ok(text)
}

/// Tags as they are kept: trimmed, lowercased, no duplicates, at most five.
fn tags_of(raw: &[String]) -> Result<Vec<String>> {
    let mut kept: Vec<String> = Vec::new();
    for tag in raw {
        let text = tag.trim();
        if text.is_empty() {
            continue;
        }
        let tag = tag_of(text)?;
        if !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    if kept.len() > MOST_TAGS {
        return Err(AppError::new("website.forum.too_many_tags").on_field("tags"));
    }
    Ok(kept)
}

/// One tag, as the board filter and the question check it.
fn tag_of(raw: &str) -> Result<String> {
    let tag = raw.trim().to_ascii_lowercase();
    let ok = !tag.is_empty()
        && tag.len() <= MOST_TAG
        && !tag.starts_with('-')
        && !tag.ends_with('-')
        && !tag.contains("--")
        && tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(tag)
    } else {
        Err(AppError::new("website.forum.bad_tag").on_field("tags"))
    }
}

fn person(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field("subject"));
    }
    if text.chars().count() > MOST_NAME || text.len() > MOST_NAME {
        return Err(AppError::new("website.too_long").on_field("subject"));
    }
    Ok(text)
}

fn limited(raw: &str, field: &str, max: usize) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field(field));
    }
    if text.chars().count() > max || text.len() > max {
        return Err(AppError::new("website.too_long").on_field(field));
    }
    Ok(text)
}

fn optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let text = text.trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    })
}

fn address(raw: &str) -> Result<String> {
    let slug = raw.trim().to_ascii_lowercase();
    let ok = !slug.is_empty()
        && slug.len() <= 80
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(slug)
    } else {
        Err(AppError::new("website.bad_slug").on_field("slug"))
    }
}

fn blank(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let text = text.trim().to_string();
        if text.is_empty() || text.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(text)
        }
    })
}

fn stale(id: &str) -> AppError {
    AppError::new("website.stale")
        .with("id", id)
        .on_field("version")
}

fn translate(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate" {
        let index = mapped.params.get("index").map(String::as_str);
        if matches!(
            index,
            Some("forum_slug" | "forum_question_address" | "forum_vote_once")
        ) {
            return if index == Some("forum_vote_once") {
                mapped
            } else {
                AppError::conflict("website.address_taken").on_field("slug")
            };
        }
    }
    mapped
}
