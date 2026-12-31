//! The public catalogue and one course's page, as data.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::quiz::quiz_of;
use super::seats::seat_row;
use super::{CourseShown, LessonRow, LessonShown, Listed, PublicCourse, Shown, bare};

async fn listed(handle: &Handle) -> Result<Vec<Listed>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(course) AS id, course.code AS code, course.title AS title,
                    course.summary AS summary, price_kurus, course.archived AS archived,
                    course.published != NONE AS live,
                    IF course.published = NONE THEN NONE ELSE record::id(course.published) END AS published
             FROM course_offer WHERE open = true ORDER BY course.code",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn publicly(row: &Listed) -> bool {
    !row.archived && row.live
}

/// The public course with this code, when it is on the site.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<PublicCourse>> {
    let code = code.trim().to_uppercase();
    Ok(listed(handle).await?.into_iter().find_map(|row| {
        if publicly(&row) && row.code == code {
            Some(as_public(row))
        } else {
            None
        }
    }))
}

fn as_public(row: Listed) -> PublicCourse {
    PublicCourse {
        id: row.id,
        code: row.code,
        title: row.title,
        summary: row.summary,
        price_kurus: row.price_kurus,
    }
}

/// The catalogue, and one course when `focus` is its code.
pub async fn page(
    handle: &Handle,
    focus: Option<&str>,
    learner: Option<&str>,
    currency: &str,
) -> Result<Shown> {
    let rows = listed(handle).await?;
    let courses = rows
        .iter()
        .filter(|row| publicly(row))
        .map(|row| PublicCourse {
            id: row.id.clone(),
            code: row.code.clone(),
            title: row.title.clone(),
            summary: row.summary.clone(),
            price_kurus: row.price_kurus,
        })
        .collect();
    let course = match focus {
        Some(code) => {
            let code = code.trim().to_uppercase();
            match rows
                .into_iter()
                .find(|row| publicly(row) && row.code == code)
            {
                Some(row) => Some(course_page(handle, row, learner, currency).await?),
                None => None,
            }
        }
        None => None,
    };
    Ok(Shown {
        courses,
        course,
        currency: currency.trim().to_ascii_uppercase(),
        places: xlarge_module_payment::published::places_of(handle, currency).await?,
        asked: None,
    })
}

async fn course_page(
    handle: &Handle,
    row: Listed,
    learner: Option<&str>,
    currency: &str,
) -> Result<CourseShown> {
    let seat = match learner {
        Some(learner) => seat_row(handle, learner, &row.id).await?,
        None => None,
    };
    let admitted = seat.as_ref().is_some_and(|seat| seat.admitted);
    let refund = xlarge_module_payment::published::returned(
        handle,
        seat.as_ref().and_then(|s| s.payment.as_deref()),
    )
    .await?;
    let done = match learner {
        Some(learner) if admitted => done_lessons(handle, learner, &row.id).await?,
        _ => Vec::new(),
    };
    let lessons = match &row.published {
        Some(revision) => lesson_rows(handle, revision).await?,
        None => Vec::new(),
    };
    let quiz = match learner {
        Some(learner) if admitted => quiz_of(handle, learner, &row.id).await?,
        _ => None,
    };
    Ok(CourseShown {
        refund,
        id: row.id,
        code: row.code,
        title: row.title,
        summary: row.summary,
        price_kurus: row.price_kurus,
        currency: currency.trim().to_ascii_uppercase(),
        places: xlarge_module_payment::published::places_of(handle, currency).await?,
        admitted,
        signed_in: learner.is_some(),
        lessons: lessons
            .into_iter()
            .map(|lesson| {
                let done = done.iter().any(|id| id == &lesson.id);
                LessonShown {
                    id: lesson.id,
                    title: lesson.title,
                    body: lesson.body,
                    done,
                }
            })
            .collect(),
        quiz,
    })
}

async fn lesson_rows(handle: &Handle, revision: &str) -> Result<Vec<LessonRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, title, body FROM lesson
             WHERE revision = type::record('course_revision', $revision)
             ORDER BY position",
        )
        .bind(("revision", bare(revision)))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn done_lessons(handle: &Handle, learner: &str, course: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(lesson) FROM course_progress
             WHERE learner = type::record('course_learner', $learner)
               AND course = type::record('course', $course)",
        )
        .bind(("learner", bare(learner)))
        .bind(("course", bare(course)))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
