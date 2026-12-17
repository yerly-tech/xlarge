//! The course quiz, and the certificate a pass issues.

use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::learners::learner_row;
use super::seats::seat_row;
use super::{
    CertificateShown, Quiz, QuizOutcome, QuizQuestion, bare, course_face, ready_offer, word,
};
use crate::learning;

/// Questions of one revision with the correct index, for the quiz engine.
#[derive(Debug, serde::Deserialize, SurrealValue)]
struct MarkedQuestion {
    id: String,
    position: i64,
    prompt: String,
    choices: Vec<String>,
    correct: i64,
}

async fn quiz_questions(handle: &Handle, revision: &str) -> Result<Vec<MarkedQuestion>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position, prompt, choices, correct FROM question
             WHERE revision = type::record('course_revision', $revision)
             ORDER BY position",
        )
        .bind(("revision", bare(revision)))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct AttemptRow {
    id: String,
    revision: String,
    score: i64,
    passed: bool,
}

async fn attempt_by_id(handle: &Handle, id: &str) -> Result<AttemptRow> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(revision) AS revision, score, passed
             FROM ONLY type::record('course_attempt', $id)",
        )
        .bind(("id", bare(id)))
        .await
        .map_err(AppError::from)?;
    let found: Option<AttemptRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("trainings.outside.quiz_error"))
}

async fn attempt_of(handle: &Handle, learner: &str, revision: &str) -> Result<Option<AttemptRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(revision) AS revision, score, passed
             FROM course_attempt
             WHERE learner = type::record('course_learner', $learner)
               AND revision = type::record('course_revision', $revision)
             ORDER BY taken_at DESC, id DESC LIMIT 1",
        )
        .bind(("learner", bare(learner)))
        .bind(("revision", bare(revision)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<AttemptRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn certificate_code_for_attempt(handle: &Handle, attempt: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM course_certificate
             WHERE attempt = type::record('course_attempt', $attempt) LIMIT 1",
        )
        .bind(("attempt", bare(attempt)))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(codes.into_iter().next())
}

/// The quiz of the course, when the learner is admitted and the course is
/// published. A stranger who is not admitted is shown the sign-up form only.
pub async fn quiz_of(handle: &Handle, learner: &str, course: &str) -> Result<Option<Quiz>> {
    let face = course_face(handle, course).await?;
    let Some(revision) = face.published.clone() else {
        return Ok(None);
    };
    let admitted = seat_row(handle, learner, &face.id)
        .await?
        .is_some_and(|row| row.admitted);
    if !admitted {
        return Ok(None);
    }
    let named = learner_row(handle, learner).await?.name.is_some();
    let questions = quiz_questions(handle, &revision)
        .await?
        .into_iter()
        .map(|row| QuizQuestion {
            id: row.id,
            position: row.position,
            prompt: row.prompt,
            choices: row.choices,
        })
        .collect();
    let attempt = attempt_of(handle, learner, &revision).await?;
    // A failed sitting has no certificate. An older pass of this course must
    // not be shown beside the later score.
    let certificate = match &attempt {
        Some(row) if row.passed => certificate_code_for_attempt(handle, &row.id).await?,
        Some(_) => None,
        None => certificate_for(handle, learner, &face.id)
            .await?
            .map(|view| view.code),
    };
    Ok(Some(Quiz {
        revision,
        pass_mark: face.pass_mark,
        questions,
        score: attempt.as_ref().map(|row| row.score),
        passed: attempt.as_ref().is_some_and(|row| row.passed),
        certificate,
        named,
    }))
}

pub(super) fn name_of(raw: &str) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > 120 {
        return Err(AppError::new("trainings.outside.name").on_field("name"));
    }
    Ok(text.to_string())
}

/// Keep the name the certificate prints. A later one changes the next
/// certificate, never one already issued.
pub async fn rename(ctx: &Ctx, learner: &str, name: &str) -> Result<()> {
    let name = name_of(name)?;
    learner_row(ctx.handle(), learner).await?;
    ctx.handle()
        .conn()
        .query("UPDATE type::record('course_learner', $id) SET name = $name")
        .bind(("id", bare(learner)))
        .bind(("name", name))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from))?;
    Ok(())
}

/// Hand the course's quiz in. The score is the trainings quiz engine's, on the
/// revision published now. A pass issues one certificate for this sitting, with
/// the learner's name, the course and the day.
pub async fn take_quiz(
    ctx: &Ctx,
    learner: &str,
    course: &str,
    answers: Vec<i64>,
    name: Option<&str>,
) -> Result<QuizOutcome> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let offer = ready_offer(ctx.handle(), course).await?;
    if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
        rename(ctx, learner, name).await?;
    }
    let person = learner_row(ctx.handle(), learner).await?;
    let face = course_face(ctx.handle(), &offer.course).await?;
    if !seat_row(ctx.handle(), learner, &face.id)
        .await?
        .is_some_and(|row| row.admitted)
    {
        return Err(AppError::new("trainings.outside.not_in").on_field("course"));
    }
    let Some(revision) = face.published.clone() else {
        return Err(AppError::new("trainings.course_not_published").on_field("course"));
    };
    let Some(name) = person.name.clone() else {
        return Err(AppError::new("trainings.outside.name").on_field("name"));
    };
    // Handed in once. A retake is a new revision, so a second call returns
    // the outcome already stored and writes nothing.
    if let Some(existing) = attempt_of(ctx.handle(), learner, &revision).await? {
        let certificate = if existing.passed {
            certificate_code_for_attempt(ctx.handle(), &existing.id).await?
        } else {
            None
        };
        return Ok(QuizOutcome {
            score: existing.score,
            passed: existing.passed,
            certificate,
        });
    }
    let questions = quiz_questions(ctx.handle(), &revision).await?;
    let marked = learning::mark(
        &as_questions(&questions, &revision),
        &answers,
        face.pass_mark,
    )?;
    let id = xlarge_platform::ids::new_id();
    let created = ctx
        .handle()
        .guarded(
            "CREATE type::record('course_attempt', $id) SET
                 learner = type::record('course_learner', $learner),
                 revision = type::record('course_revision', $revision),
                 course = type::record('course', $course),
                 answers = $answers, score = $score, passed = $passed;",
        )
        .bind("id", id.clone())
        .bind("learner", bare(learner))
        .bind("revision", revision.clone())
        .bind("course", face.id.clone())
        .bind("answers", answers)
        .bind("score", marked.score)
        .bind("passed", marked.passed)
        .run()
        .await;
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    let attempt = attempt_by_id(ctx.handle(), &id).await?;
    let code = if marked.passed {
        let code = certificate_code_for_attempt(ctx.handle(), &attempt.id).await?;
        match code {
            Some(code) => Some(code),
            None => Some(
                issue_certificate(
                    ctx,
                    &attempt.id,
                    learner,
                    &face.id,
                    &name,
                    &offer_title(ctx.handle(), &face.id).await?,
                )
                .await?,
            ),
        }
    } else {
        None
    };
    Ok(QuizOutcome {
        score: attempt.score,
        passed: attempt.passed,
        certificate: code,
    })
}

fn as_questions(rows: &[MarkedQuestion], revision: &str) -> Vec<crate::model::Question> {
    rows.iter()
        .map(|row| crate::model::Question {
            id: row.id.clone(),
            revision: revision.to_string(),
            position: row.position,
            prompt: row.prompt.clone(),
            choices: row.choices.clone(),
            correct: row.correct,
        })
        .collect()
}

async fn offer_title(handle: &Handle, course: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE title FROM ONLY type::record('course', $id)")
        .bind(("id", bare(course)))
        .await
        .map_err(AppError::from)?;
    let title: Option<String> = response.take(0).map_err(AppError::from)?;
    title.ok_or_else(|| AppError::not_found("trainings.no_such_course").on_field("course"))
}

async fn issue_certificate(
    ctx: &Ctx,
    attempt: &str,
    learner: &str,
    course: &str,
    name: &str,
    title: &str,
) -> Result<String> {
    if let Some(code) = certificate_code_for_attempt(ctx.handle(), attempt).await? {
        return Ok(code);
    }
    let code = new_certificate_code();
    let created = ctx
        .handle()
        .guarded(
            "CREATE type::record('course_certificate', $id) SET
                 attempt = type::record('course_attempt', $attempt),
                 learner = type::record('course_learner', $learner),
                 course = type::record('course', $course),
                 name = $name, course_title = $title, code = $code;",
        )
        .bind("id", xlarge_platform::ids::new_id())
        .bind("attempt", bare(attempt))
        .bind("learner", bare(learner))
        .bind("course", bare(course))
        .bind("name", name.to_string())
        .bind("title", title.to_string())
        .bind("code", code.clone())
        .run()
        .await;
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    certificate_code_for_attempt(ctx.handle(), attempt)
        .await?
        .ok_or_else(|| AppError::internal("trainings.outside.certificate_error"))
}

/// The code a stranger checks a certificate by. A random secret, never an id:
/// an id runs in sequence inside one millisecond and carries the day it was
/// made, so the next code could be guessed from the last. Hex from the
/// platform's own secret source is URL-safe.
fn new_certificate_code() -> String {
    xlarge_platform::identity::new_link_secret().0
}

/// A code that may reach the lookup: hex or an old ULID, never a query value.
fn code_ok(value: &str) -> bool {
    let bytes = value.as_bytes();
    (16..=64).contains(&bytes.len()) && bytes.iter().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CertificateRow {
    name: String,
    course_title: String,
    code: String,
    issued_at: chrono::DateTime<chrono::Utc>,
}

/// What the public page says about a code: the name, the course and the day,
/// and nothing else about the learner.
pub async fn certificate_by_code(handle: &Handle, code: &str) -> Result<Option<CertificateShown>> {
    if !code_ok(code.trim()) {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT name, course_title, code, issued_at FROM course_certificate
             WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CertificateRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| CertificateShown {
        name: row.name,
        course: row.course_title,
        date: row.issued_at.format("%Y-%m-%d").to_string(),
        code: row.code,
    }))
}

/// The certificate the learner holds for this course, when a pass issued one.
pub async fn certificate_for(
    handle: &Handle,
    learner: &str,
    course: &str,
) -> Result<Option<CertificateShown>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT name, course_title, code, issued_at FROM course_certificate
             WHERE learner = type::record('course_learner', $learner)
               AND course = type::record('course', $course)
             ORDER BY issued_at DESC, id DESC LIMIT 1",
        )
        .bind(("learner", bare(learner)))
        .bind(("course", bare(course)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CertificateRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| CertificateShown {
        name: row.name,
        course: row.course_title,
        date: row.issued_at.format("%Y-%m-%d").to_string(),
        code: row.code,
    }))
}

/// The certificate as a PDF, printed by the platform's own typesetter. It says
/// the learner's name, the course, the day and the code a stranger checks it by.
pub fn certificate_pdf(language: &str, view: &CertificateShown) -> Result<Vec<u8>> {
    use xlarge_platform::report::{Block, Column, Line, Table};
    let block = Block::Lines {
        lines: vec![
            Line {
                label: word(language, "trainings.outside.certificate.name"),
                value: view.name.clone(),
            },
            Line {
                label: word(language, "trainings.outside.certificate.course"),
                value: view.course.clone(),
            },
            Line {
                label: word(language, "trainings.outside.certificate.date"),
                value: view.date.clone(),
            },
            Line {
                label: word(language, "trainings.outside.certificate.code"),
                value: view.code.clone(),
            },
        ],
    };
    let table = Table::new(
        word(language, "trainings.outside.certificate.title"),
        vec![Column::new("name", "")],
        Vec::new(),
    )
    .with_blocks(vec![block])
    .with_footer(word(language, "trainings.outside.certificate.check"));
    xlarge_platform::report::to_pdf(&table)
}
