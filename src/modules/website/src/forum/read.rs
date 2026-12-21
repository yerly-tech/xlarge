//! Reading a forum: one forum, question or answer by id, the boards a
//! visitor may open, one thread, karma and the public paths.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{
    Forum, ForumAnswer, ForumBoard, ForumLine, ForumQuestion, ForumReply, ForumThread,
};

use super::{
    ACCEPTED, ANSWER_FIELDS, CountOnly, DirectionOnly, FORUM_FIELDS, QUESTION_FIELDS, QuestionPath,
    blank, forum_by_slug, open_answers, open_questions, person, question_by_slug, reply_counts,
    score_of, scores, tag_of,
};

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
