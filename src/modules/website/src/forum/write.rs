//! Changing a forum: adding and editing it, asking, answering, voting,
//! accepting an answer and hiding a question or an answer.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{CastVote, Forum, ForumAnswer, ForumChange, ForumQuestion, NewForum};

use super::{
    ANSWER_FIELDS, FORUM_FIELDS, MOST_ANSWERS, MOST_BODY, MOST_NAME, MOST_QUESTIONS, MOST_TITLE,
    MOST_VOTES, QUESTION_FIELDS, address, answer, answer_ids, blank, direction_of, directions,
    find_vote, forum, free_slug, kind_of, limited, live_forum, open_question, optional_text,
    person, question, question_ids, score_of, slug_base, stale, tags_of, target_of, translate,
    visible,
};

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
