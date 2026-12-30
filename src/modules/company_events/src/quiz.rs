//! A session's quiz, after the session (spec 190, ADR 0050).
//!
//! The questions live in trainings. This module owns the question it asks
//! ("what does that course's published quiz say, without the answers?") and
//! the attendance it counts. The host wires the reader. A second `wire` is
//! ignored. Nothing here writes a course, an attempt or a score.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::sessions;

/// One question as a visitor sees it. The correct choice is not here.
#[derive(Debug, Clone)]
pub struct QuizAsk {
    pub prompt: String,
    pub choices: Vec<String>,
}

/// The published quiz of one course, without the answers.
#[derive(Debug, Clone)]
pub struct QuizSheet {
    pub questions: Vec<QuizAsk>,
}

/// What counting one person answered.
#[derive(Debug, Clone)]
pub struct Counted {
    pub total: i64,
    pub already: bool,
    pub questions: Vec<QuizAsk>,
}

/// The reader the host wires. Trainings answers; this crate does not import it.
pub trait TrackQuiz: Send + Sync {
    fn sheet<'a>(
        &'a self,
        handle: &'a Handle,
        code: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<QuizSheet>>> + Send + 'a>>;
}

/// The one reader the host wired. Empty until `wire`.
static PORT: OnceLock<&'static dyn TrackQuiz> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn TrackQuiz) {
    let _ = PORT.set(port);
}

/// Whether the host has wired a reader. A product that mounts events alone
/// has not, and a session keeps only the link to the course.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

fn quizzes(ctx: &Ctx) -> Option<&'static dyn TrackQuiz> {
    PORT.get()
        .copied()
        .filter(|_| ctx.workspace_has("trainings"))
}

/// The wired quiz, or nothing when the host wired none or the course has
/// no published quiz. This does not write.
pub async fn sheet(ctx: &Ctx, code: &str) -> Result<Option<QuizSheet>> {
    match quizzes(ctx) {
        Some(port) => port.sheet(ctx.handle(), code).await,
        None => Ok(None),
    }
}

/// How many people are counted for this session.
pub async fn attendance_of(handle: &Handle, session: &str) -> Result<i64> {
    #[derive(Deserialize, SurrealValue)]
    struct Figure {
        n: i64,
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT count() AS n FROM event_session_attendance
             WHERE session = type::record('event_session', $talk) GROUP ALL",
        )
        .bind(("talk", bare(session).to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Figure> = found.take(0).map_err(AppError::from)?;
    Ok(row.map_or(0, |row| row.n))
}

/// Count one person, reading the quiz through the host's port.
pub async fn attend_wired(
    ctx: &Ctx,
    event: &str,
    session: &str,
    name: &str,
    email: &str,
    now: DateTime<Utc>,
) -> Result<Counted> {
    let Some(port) = quizzes(ctx) else {
        return Err(AppError::new("company_events.quiz_missing").on_field("quiz"));
    };
    attend(ctx.handle(), event, session, name, email, now, port).await
}

/// Count one person after the session, through `quiz`. The same e-mail on
/// the same session counts once. Before the session ends, nothing is read
/// and nothing is written.
pub async fn attend(
    handle: &Handle,
    event: &str,
    session: &str,
    name: &str,
    email: &str,
    now: DateTime<Utc>,
    quiz: &dyn TrackQuiz,
) -> Result<Counted> {
    let row = sessions::one(handle, bare(session)).await?;
    if bare(&row.event) != bare(event) {
        return Err(AppError::not_found("company_events.no_such_session").with("id", session));
    }
    if now < row.ends_at {
        return Err(AppError::new("company_events.quiz_after"));
    }
    let Some(code) = row.quiz.as_deref() else {
        return Err(AppError::new("company_events.no_quiz").on_field("quiz"));
    };
    let name = tidy(Some(name.to_string()))
        .ok_or_else(|| AppError::new("company_events.attendance_name").on_field("name"))?;
    if name.chars().count() > 120 {
        return Err(AppError::new("company_events.attendance_name").on_field("name"));
    }
    let email = tidy(Some(email.to_string()))
        .map(|text| text.to_lowercase())
        .filter(|text| email_ok(text))
        .ok_or_else(|| AppError::new("company_events.bad_email").on_field("email"))?;
    let Some(sheet) = quiz.sheet(handle, code).await? else {
        return Err(AppError::new("company_events.quiz_missing").on_field("quiz"));
    };
    if sheet.questions.is_empty() {
        return Err(AppError::new("company_events.quiz_missing").on_field("quiz"));
    }
    let id = ids::new_id();
    let created = handle
        .guarded(
            "CREATE type::record('event_session_attendance', $id) SET
                 session = type::record('event_session', $talk),
                 name = $name, email = $email;",
        )
        .bind("id", &id)
        .bind("talk", bare(session).to_string())
        .bind("name", name)
        .bind("email", email)
        .run()
        .await;
    let already = match created {
        Ok(_) => false,
        Err(err) if err.code == "db.duplicate" => true,
        Err(err) => return Err(err),
    };
    Ok(Counted {
        total: attendance_of(handle, session).await?,
        already,
        questions: sheet.questions,
    })
}

fn bare(id: &str) -> &str {
    let id = id.trim();
    id.rsplit(':').next().unwrap_or(id)
}

fn email_ok(email: &str) -> bool {
    email.len() <= 200
        && !email.chars().any(char::is_whitespace)
        && matches!(email.find('@'), Some(at) if at > 0 && at + 1 < email.len())
}
