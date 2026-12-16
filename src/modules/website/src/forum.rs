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
use xlarge_platform::ids;

use crate::model::{
    CastVote, Forum, ForumAnswer, ForumBoard, ForumChange, ForumLine, ForumQuestion, ForumReply,
    ForumThread, NewForum,
};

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

/// Add a forum. It stays unpublished until somebody publishes it.
pub async fn create_forum(handle: &Handle, input: NewForum) -> Result<Forum> {
    let name = limited(&input.name, "name", MOST_NAME)?;
    let slug = address(&input.slug)?;
    let description = optional_text(input.description);
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('forum', $id) SET
                 name = $name, slug = $slug, description = $description",
        )
        .bind(("id", id.clone()))
        .bind(("name", name))
        .bind(("slug", slug))
        .bind(("description", description))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    forum(handle, &id).await
}

pub async fn forum(handle: &Handle, id: &str) -> Result<Forum> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FORUM_FIELDS} FROM type::record('forum', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Forum> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_forum(handle: &Handle, id: &str, change: ForumChange) -> Result<Forum> {
    // Opening a forum on the public site leaves the workspace.
    if change.published == Some(true) {
        xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Outgoing)?;
    }
    let name = change
        .name
        .as_deref()
        .map(|name| limited(name, "name", MOST_NAME))
        .transpose()?;
    let description = change.description.map(optional_text);
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('forum', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 description = IF $set_description THEN $description ELSE description END,
                 published = IF $set_published THEN $published ELSE published END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {FORUM_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_description", description.is_some()))
        .bind(("description", description.clone().unwrap_or_default()))
        .bind(("set_published", change.published.is_some()))
        .bind(("published", change.published.unwrap_or(false)))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(translate)?;
    let rows: Vec<Forum> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

/// Ask on a published forum. The author is the portal customer.
pub async fn ask(
    handle: &Handle,
    author: &str,
    forum_id: &str,
    title: &str,
    body: &str,
    slug: Option<&str>,
    tags: &[String],
) -> Result<ForumQuestion> {
    let author = person(author)?;
    let board = live_forum(handle, forum_id).await?;
    let title = limited(title, "title", MOST_TITLE)?;
    let body = limited(body, "body", MOST_BODY)?;
    let tags = tags_of(tags)?;
    let slug = match slug.map(str::trim).filter(|text| !text.is_empty()) {
        Some(raw) => address(raw)?,
        None => free_slug(handle, &board.id, &slug_base(&title)).await?,
    };
    let held = question_ids(handle, &board.id).await?;
    if held.len() >= MOST_QUESTIONS {
        return Err(AppError::new("website.too_long").on_field("title"));
    }
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('forum_question', $id) SET
                 forum = type::record('forum', $forum),
                 title = $title,
                 slug = $slug,
                 body = $body,
                 author = $author,
                 tags = $tags",
        )
        .bind(("id", id.clone()))
        .bind(("forum", board.id))
        .bind(("title", title))
        .bind(("slug", slug))
        .bind(("body", body))
        .bind(("author", author))
        .bind(("tags", tags))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    question(handle, &id).await
}

pub async fn question(handle: &Handle, id: &str) -> Result<ForumQuestion> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUESTION_FIELDS} FROM type::record('forum_question', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ForumQuestion> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("website.not_found"))?;
    row.accepted = blank(row.accepted);
    Ok(row)
}

/// Answer a question a visitor can still read.
pub async fn reply(
    handle: &Handle,
    author: &str,
    question_id: &str,
    body: &str,
) -> Result<ForumAnswer> {
    let author = person(author)?;
    let asked = open_question(handle, question_id).await?;
    let body = limited(body, "body", MOST_BODY)?;
    let held = answer_ids(handle, &asked.id).await?;
    if held.len() >= MOST_ANSWERS {
        return Err(AppError::new("website.too_long").on_field("body"));
    }
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('forum_answer', $id) SET
                 question = type::record('forum_question', $question),
                 body = $body,
                 author = $author",
        )
        .bind(("id", id.clone()))
        .bind(("question", asked.id))
        .bind(("body", body))
        .bind(("author", author))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    answer(handle, &id).await
}

pub async fn answer(handle: &Handle, id: &str) -> Result<ForumAnswer> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ANSWER_FIELDS} FROM type::record('forum_answer', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ForumAnswer> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

/// One vote per person and target. Voting again replaces the direction.
pub async fn vote(
    handle: &Handle,
    subject: &str,
    kind: &str,
    target: &str,
    direction: i64,
) -> Result<CastVote> {
    let subject = person(subject)?;
    let kind = kind_of(kind)?;
    let target = target_of(target)?;
    let direction = direction_of(direction)?;
    visible(handle, &kind, &target).await?;
    let existing = find_vote(handle, &subject, &kind, &target).await?;
    let marks = directions(handle, &kind, &target).await?;
    if existing.is_none() && marks.len() >= MOST_VOTES {
        return Err(AppError::new("website.too_long").on_field("target"));
    }
    let id = if let Some(row) = existing {
        if row.direction != direction {
            handle
                .conn()
                .query("UPDATE type::record('forum_vote', $id) SET direction = $direction")
                .bind(("id", row.id.clone()))
                .bind(("direction", direction))
                .await
                .map_err(translate)?
                .check()
                .map_err(translate)?;
        }
        row.id
    } else {
        let id = ids::new_id();
        let written = handle
            .conn()
            .query(
                "CREATE type::record('forum_vote', $id) SET
                     subject = $subject,
                     target_kind = $kind,
                     target = $target,
                     direction = $direction",
            )
            .bind(("id", id.clone()))
            .bind(("subject", subject.clone()))
            .bind(("kind", kind.clone()))
            .bind(("target", target.clone()))
            .bind(("direction", direction))
            .await
            .map_err(translate)?
            .check();
        if let Err(err) = written {
            let mapped = translate(err);
            if mapped.code != "db.duplicate" {
                return Err(mapped);
            }
            let row = find_vote(handle, &subject, &kind, &target)
                .await?
                .ok_or_else(|| AppError::not_found("website.not_found"))?;
            handle
                .conn()
                .query("UPDATE type::record('forum_vote', $id) SET direction = $direction")
                .bind(("id", row.id.clone()))
                .bind(("direction", direction))
                .await
                .map_err(translate)?
                .check()
                .map_err(translate)?;
            row.id
        } else {
            id
        }
    };
    let score = score_of(handle, &kind, &target).await?;
    Ok(CastVote {
        id,
        kind,
        target,
        direction,
        score,
    })
}

/// The question's author accepts one visible answer of that question.
pub async fn accept(
    handle: &Handle,
    subject: &str,
    question_id: &str,
    answer_id: &str,
    version: i64,
) -> Result<ForumQuestion> {
    let subject = person(subject)?;
    let asked = open_question(handle, question_id).await?;
    if asked.author != subject {
        return Err(AppError::new("website.forum.not_yours").on_field("question"));
    }
    let reply = answer(handle, answer_id).await?;
    if reply.hidden || reply.question != asked.id {
        return Err(AppError::not_found("website.not_found"));
    }
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('forum_question', $id)
             SET accepted = type::record('forum_answer', $answer), version = version + 1
             WHERE author = $author AND version = $version
             RETURN {QUESTION_FIELDS}"
        ))
        .bind(("id", asked.id.clone()))
        .bind(("answer", reply.id))
        .bind(("author", subject))
        .bind(("version", version))
        .await
        .map_err(translate)?;
    let rows: Vec<ForumQuestion> = response.take(0).map_err(translate)?;
    let mut row = rows.into_iter().next().ok_or_else(|| stale(&asked.id))?;
    row.accepted = blank(row.accepted);
    Ok(row)
}

/// Hide or show a question. A hidden question is not on the public page.
pub async fn hide_question(
    handle: &Handle,
    id: &str,
    version: i64,
    hidden: bool,
) -> Result<ForumQuestion> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('forum_question', $id)
             SET hidden = $hidden, version = version + 1
             WHERE version = $version
             RETURN {QUESTION_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("hidden", hidden))
        .await
        .map_err(translate)?;
    let rows: Vec<ForumQuestion> = response.take(0).map_err(translate)?;
    let mut row = rows.into_iter().next().ok_or_else(|| stale(id))?;
    row.accepted = blank(row.accepted);
    Ok(row)
}

/// Hide or show an answer. A hidden answer is not on the public page.
pub async fn hide_answer(
    handle: &Handle,
    id: &str,
    version: i64,
    hidden: bool,
) -> Result<ForumAnswer> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('forum_answer', $id)
             SET hidden = $hidden, version = version + 1
             WHERE version = $version
             RETURN {ANSWER_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("hidden", hidden))
        .await
        .map_err(translate)?;
    let rows: Vec<ForumAnswer> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

/// Forums a visitor may open, in address order.
pub async fn boards(handle: &Handle) -> Result<Vec<Forum>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FORUM_FIELDS} FROM forum
             WHERE published = true AND archived = false
             ORDER BY slug
             LIMIT 200"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One published forum and the questions a visitor may read.
pub async fn board(handle: &Handle, slug: &str) -> Result<Option<ForumBoard>> {
    board_with_tag(handle, slug, None).await
}

/// The same board, narrowed to the questions that carry one tag (gap B25).
/// A blank tag is the whole board.
pub async fn board_with_tag(
    handle: &Handle,
    slug: &str,
    tag: Option<&str>,
) -> Result<Option<ForumBoard>> {
    let Some(forum) = forum_by_slug(handle, slug).await? else {
        return Ok(None);
    };
    let tag = tag.map(tag_of).transpose()?;
    let questions = open_questions(handle, &forum.id, tag.as_deref()).await?;
    let ids: Vec<String> = questions.iter().map(|row| row.id.clone()).collect();
    let scores = scores(handle, "question", &ids).await?;
    let replies = reply_counts(handle, &ids).await?;
    let lines = questions
        .into_iter()
        .map(|row| ForumLine {
            score: scores.get(&row.id).copied().unwrap_or(0),
            replies: replies.get(&row.id).copied().unwrap_or(0),
            id: row.id,
            slug: row.slug,
            title: row.title,
            tags: row.tags,
        })
        .collect();
    Ok(Some(ForumBoard {
        forum,
        questions: lines,
    }))
}

/// What accepted answers and votes earned this person (gap B25). Five for
/// each answer of theirs that a question accepted, then one per net upvote on
/// a question or an answer they wrote, less one per net downvote.
pub async fn karma_of(handle: &Handle, subject: &str) -> Result<i64> {
    let subject = person(subject)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT count() AS n FROM forum_answer
             WHERE author = $subject AND question.accepted = id
             GROUP ALL;
             SELECT direction FROM forum_vote
             WHERE (target_kind = 'question'
                    AND target IN (SELECT VALUE record::id(id) FROM forum_question
                                   WHERE author = $subject))
                OR (target_kind = 'answer'
                    AND target IN (SELECT VALUE record::id(id) FROM forum_answer
                                   WHERE author = $subject))
             ORDER BY id LIMIT 10000",
        )
        .bind(("subject", subject))
        .await
        .map_err(AppError::from)?;
    let accepted: Vec<CountOnly> = response.take(0).map_err(AppError::from)?;
    let votes: Vec<DirectionOnly> = response.take(1).map_err(AppError::from)?;
    let answers = accepted.first().map_or(0, |row| row.n);
    Ok(answers * ACCEPTED + votes.into_iter().map(|row| row.direction).sum::<i64>())
}

/// One question a visitor may read, and its visible answers. `viewer` is the
/// portal customer, when the request already showed one, and only decides
/// whether that person is the asker.
pub async fn thread(
    handle: &Handle,
    forum_slug: &str,
    question_slug: &str,
    viewer: Option<&str>,
) -> Result<Option<ForumThread>> {
    let Some(forum) = forum_by_slug(handle, forum_slug).await? else {
        return Ok(None);
    };
    let Some(asked) = question_by_slug(handle, &forum.id, question_slug).await? else {
        return Ok(None);
    };
    if asked.hidden {
        return Ok(None);
    }
    let answers = open_answers(handle, &asked.id).await?;
    let ids: Vec<String> = answers.iter().map(|row| row.id.clone()).collect();
    let scores = scores(handle, "answer", &ids).await?;
    let mut shown: Vec<ForumReply> = answers
        .into_iter()
        .map(|row| ForumReply {
            accepted: asked.accepted.as_deref() == Some(row.id.as_str()),
            score: scores.get(&row.id).copied().unwrap_or(0),
            id: row.id,
            body: row.body,
        })
        .collect();
    shown.sort_by_key(|row| !row.accepted);
    let mine = viewer
        .map(str::trim)
        .is_some_and(|person| person == asked.author);
    let score = score_of(handle, "question", &asked.id).await?;
    Ok(Some(ForumThread {
        forum_name: forum.name,
        forum_slug: forum.slug,
        question_id: asked.id,
        question_slug: asked.slug,
        title: asked.title,
        body: asked.body,
        tags: asked.tags,
        score,
        version: asked.version,
        mine,
        answers: shown,
    }))
}

/// `/forum`, each published forum, and each question a visitor may read.
pub async fn public_paths(handle: &Handle) -> Result<Vec<String>> {
    let mut paths = vec!["/forum".to_string()];
    for forum in boards(handle).await? {
        paths.push(format!("/forum/{}", forum.slug));
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT forum.slug AS forum_slug, slug FROM forum_question
             WHERE hidden = false AND forum.published = true AND forum.archived = false
             ORDER BY slug
             LIMIT 2000",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<QuestionPath> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        paths.push(format!("/forum/{}/{}", row.forum_slug, row.slug));
    }
    Ok(paths)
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
