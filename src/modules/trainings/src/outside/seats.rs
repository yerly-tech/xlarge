//! Seats on a course: joining, paying, settling, the pay notice, and lesson
//! progress.

use surrealdb::types::SurrealValue;
use xlarge_module_payment::published::{self as pay, NoticeIn};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::learners::learner_row;
use super::{
    LessonFace, Paid, PayAsk, Progress, Seat, SeatRow, bare, course_face, currency_of, ready_offer,
};

pub(super) async fn seat_row(
    handle: &Handle,
    learner: &str,
    course: &str,
) -> Result<Option<SeatRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, admitted, payment, provider, amount_kurus
             FROM course_payment
             WHERE learner = type::record('course_learner', $learner)
               AND course = type::record('course', $course)",
        )
        .bind(("learner", bare(learner)))
        .bind(("course", bare(course)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SeatRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

fn seat_of(course: &str, row: Option<&SeatRow>) -> Seat {
    Seat {
        course: course.to_string(),
        admitted: row.is_some_and(|row| row.admitted),
        payment: row.and_then(|row| row.payment.clone()),
    }
}

async fn write_seat(
    handle: &Handle,
    id: &str,
    payment: Option<&str>,
    provider: Option<&str>,
    amount: i64,
    admitted: bool,
) -> Result<()> {
    let write = handle.guarded(
        "UPDATE type::record('course_payment', $id) SET
             payment = IF $payment = '' THEN NONE ELSE $payment END,
             provider = IF $provider = '' THEN NONE ELSE $provider END,
             amount_kurus = $amount, admitted = $admitted, version = version + 1",
    );
    let write = match payment {
        Some(payment) if admitted => pay::require_payment(write, payment, true),
        _ => write,
    };
    write
        .bind("id", id)
        .bind("payment", payment.unwrap_or(""))
        .bind("provider", provider.unwrap_or(""))
        .bind("amount", amount)
        .bind("admitted", admitted)
        .run()
        .await?;
    Ok(())
}

async fn create_seat(
    handle: &Handle,
    learner: &str,
    course: &str,
    amount: i64,
    admitted: bool,
) -> Result<SeatRow> {
    if let Some(existing) = seat_row(handle, learner, course).await? {
        return Ok(existing);
    }
    let id = xlarge_platform::ids::new_id();
    let created = handle
        .conn()
        .query(
            "CREATE type::record('course_payment', $id) SET
                 learner = type::record('course_learner', $learner),
                 course = type::record('course', $course),
                 amount_kurus = $amount, admitted = $admitted",
        )
        .bind(("id", id))
        .bind(("learner", bare(learner)))
        .bind(("course", bare(course)))
        .bind(("amount", amount))
        .bind(("admitted", admitted))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    seat_row(handle, learner, course)
        .await?
        .ok_or_else(|| AppError::new("trainings.outside.not_in").on_field("course"))
}

/// Open a free course, or say whether a priced one is already paid.
/// A priced course is not paid here.
pub async fn join(ctx: &Ctx, learner: &str, course: &str) -> Result<Seat> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let offer = ready_offer(ctx.handle(), course).await?;
    learner_row(ctx.handle(), learner).await?;
    if offer.price_kurus.is_none() {
        let row = create_seat(ctx.handle(), learner, &offer.course, 0, true).await?;
        if !row.admitted {
            write_seat(ctx.handle(), &row.id, None, None, 0, true).await?;
        }
        return Ok(Seat {
            course: offer.course,
            admitted: true,
            payment: None,
        });
    }
    Ok(seat_of(
        &offer.course,
        seat_row(ctx.handle(), learner, &offer.course)
            .await?
            .as_ref(),
    ))
}

/// Open the pay link for a priced course. Demo is collected here. A transfer
/// admits while the payment stays pending. iyzico admits from [`noted`].
pub async fn pay(ctx: &Ctx, learner: &str, course: &str, ask: PayAsk) -> Result<Paid> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    let offer = ready_offer(ctx.handle(), course).await?;
    // Paid while the seat could not be written: it is given, and nothing is
    // asked for again.
    if let Some(seat) = seat_row(ctx.handle(), learner, &offer.course).await?
        && let Some(payment) = seat.payment.as_deref().filter(|id| !id.is_empty())
        && pay::opened(ctx, payment).await?.can_finish
    {
        settle(ctx, learner, &offer.course).await?;
        return paid_of(ctx, &seat).await;
    }
    pay::ask_before_the_money(ctx, "course")?;
    let Some(amount) = offer.price_kurus else {
        return Err(AppError::new("trainings.outside.price").on_field("priceKurus"));
    };
    if !ctx.workspace_has("payment") {
        return Err(AppError::new("trainings.outside.no_payment"));
    }
    learner_row(ctx.handle(), learner).await?;
    let seat = create_seat(ctx.handle(), learner, &offer.course, amount, false).await?;
    if seat.admitted {
        return paid_of(ctx, &seat).await;
    }
    let currency = currency_of(ctx).await?;
    let document = format!("{}:{}", bare(learner), bare(&offer.course));
    let mut opened =
        ensure_attempt(ctx, &seat, &ask.provider, amount, &currency, &document).await?;
    let mut page = None;
    if opened.provider == "demo" && opened.state == "pending" {
        pay::collect(ctx, &opened.id).await?;
        opened = pay::opened(ctx, &opened.id).await?;
    } else if opened.provider == "iyzico"
        && opened.state == "pending"
        && let (Some(payer), Some(callback)) = (ask.payer, ask.callback.as_deref())
        && !callback.trim().is_empty()
    {
        let started = pay::checkout(ctx, &opened.id, payer, callback).await?;
        page = Some(started.url);
    }
    let admitted = opened.can_order();
    if admitted {
        let current = seat_row(ctx.handle(), learner, &offer.course).await?;
        if let Some(current) = current
            && !current.admitted
        {
            write_seat(
                ctx.handle(),
                &current.id,
                Some(&opened.id),
                Some(&opened.provider),
                amount,
                true,
            )
            .await?;
        }
    }
    Ok(Paid {
        payment: opened.id,
        link: opened.link,
        state: opened.state,
        provider: opened.provider,
        admitted,
        page,
    })
}

async fn paid_of(ctx: &Ctx, seat: &SeatRow) -> Result<Paid> {
    let opened = match &seat.payment {
        Some(payment) if !payment.is_empty() => Some(pay::opened(ctx, payment).await?),
        _ => None,
    };
    Ok(Paid {
        payment: seat.payment.clone().unwrap_or_default(),
        link: opened
            .as_ref()
            .map(|row| row.link.clone())
            .unwrap_or_default(),
        state: opened
            .as_ref()
            .map(|row| row.state.clone())
            .unwrap_or_else(|| "done".to_string()),
        provider: seat.provider.clone().unwrap_or_default(),
        admitted: true,
        page: None,
    })
}

async fn ensure_attempt(
    ctx: &Ctx,
    seat: &SeatRow,
    provider: &str,
    amount: i64,
    currency: &str,
    document: &str,
) -> Result<pay::Opened> {
    if let Some(payment) = &seat.payment {
        let opened = pay::opened(ctx, payment).await?;
        if opened.state == "failed" {
            pay::release_failed(ctx, payment).await?;
            write_seat(ctx.handle(), &seat.id, None, None, amount, false).await?;
        } else if pay::returned(ctx.handle(), Some(payment))
            .await?
            .is_none_or(|refund| !refund.taken)
        {
            return Ok(opened);
        }
    }
    let attempt = pay::begin(ctx, provider, "course", document, amount, currency).await?;
    write_seat(
        ctx.handle(),
        &seat.id,
        Some(&attempt.id),
        Some(provider),
        amount,
        false,
    )
    .await?;
    pay::opened(ctx, &attempt.id).await
}

/// Collect a pending demo, then admit when the payment is done.
/// A transfer that already admitted returns that seat.
///
/// This stays open while trainings or payment is read-only: it admits a
/// payment the learner already made.
pub async fn settle(ctx: &Ctx, learner: &str, course: &str) -> Result<Seat> {
    let offer = ready_offer(ctx.handle(), course).await?;
    let Some(seat) = seat_row(ctx.handle(), learner, &offer.course).await? else {
        return Err(AppError::new("trainings.outside.not_in").on_field("course"));
    };
    if seat.admitted {
        return Ok(seat_of(&offer.course, Some(&seat)));
    }
    let Some(payment) = seat.payment.clone() else {
        return Err(AppError::new("trainings.outside.not_in").on_field("course"));
    };
    let opened = pay::opened(ctx, &payment).await?;
    if opened.provider == "demo" && opened.state == "pending" {
        pay::collect(ctx, &opened.id).await?;
    }
    let opened = pay::opened(ctx, &payment).await?;
    if !opened.can_order() {
        return Err(AppError::new("trainings.outside.not_in").on_field("course"));
    }
    write_seat(
        ctx.handle(),
        &seat.id,
        Some(&opened.id),
        Some(&opened.provider),
        seat.amount_kurus,
        true,
    )
    .await?;
    Ok(Seat {
        course: offer.course,
        admitted: true,
        payment: Some(opened.id),
    })
}

/// A signed iyzico notice. A done course payment admits once.
///
/// This stays open while trainings or payment is read-only: it admits a
/// payment the learner already made.
pub async fn noted(ctx: &Ctx, notice: NoticeIn) -> Result<Option<String>> {
    let attempt = pay::webhook(ctx, notice).await?;
    admit_paid(ctx, &attempt.id).await
}

/// Give the seat a done payment paid for, once: the course, or none when the
/// payment is of something else, cannot be used, or has no seat to give.
///
/// This stays open while payment is read-only, as [`noted`] does.
pub async fn admit_paid(ctx: &Ctx, payment: &str) -> Result<Option<String>> {
    let opened = pay::opened(ctx, payment).await?;
    if opened.document_kind != "course" || !opened.can_finish {
        return Ok(None);
    }
    let (learner, course) = opened
        .document_id
        .split_once(':')
        .ok_or_else(|| AppError::new("trainings.outside.not_in").on_field("course"))?;
    let Some(seat) = seat_row(ctx.handle(), learner, course).await? else {
        return Ok(None);
    };
    if !seat.admitted {
        write_seat(
            ctx.handle(),
            &seat.id,
            Some(&opened.id),
            Some(&opened.provider),
            opened.amount_kurus,
            true,
        )
        .await?;
    }
    Ok(Some(course.to_string()))
}

/// Mark a lesson done. The course is free or already paid, and the lesson
/// belongs to the revision published now. A second mark changes nothing.
pub async fn mark(ctx: &Ctx, learner: &str, lesson: &str) -> Result<Progress> {
    ctx.refuse_read_only("trainings", "trainings.outside")?;
    learner_row(ctx.handle(), learner).await?;
    let lesson = lesson_face(ctx.handle(), lesson).await?;
    let face = course_face(ctx.handle(), &lesson.course).await?;
    if face.published.as_deref() != Some(lesson.revision.as_str()) {
        return Err(AppError::new("trainings.outside.not_in").on_field("lesson"));
    }
    ready_offer(ctx.handle(), &lesson.course).await?;
    let seat = seat_row(ctx.handle(), learner, &lesson.course).await?;
    if !seat.is_some_and(|row| row.admitted) {
        return Err(AppError::new("trainings.outside.not_in").on_field("lesson"));
    }
    if let Some(existing) = progress_row(ctx.handle(), learner, &lesson.id).await? {
        return Ok(existing);
    }
    let id = xlarge_platform::ids::new_id();
    let created = ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('course_progress', $id) SET
                 learner = type::record('course_learner', $learner),
                 lesson = type::record('lesson', $lesson),
                 course = type::record('course', $course)",
        )
        .bind(("id", id))
        .bind(("learner", bare(learner)))
        .bind(("lesson", lesson.id.clone()))
        .bind(("course", lesson.course.clone()))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    progress_row(ctx.handle(), learner, &lesson.id)
        .await?
        .ok_or_else(|| AppError::not_found("trainings.no_such_lesson").on_field("lesson"))
}
async fn lesson_face(handle: &Handle, lesson: &str) -> Result<LessonFace> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(revision) AS revision,
                    record::id(revision.course) AS course
             FROM ONLY type::record('lesson', $id)",
        )
        .bind(("id", bare(lesson)))
        .await
        .map_err(AppError::from)?;
    let found: Option<LessonFace> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("trainings.no_such_lesson").on_field("lesson"))
}

async fn progress_row(handle: &Handle, learner: &str, lesson: &str) -> Result<Option<Progress>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(lesson) AS lesson FROM course_progress
             WHERE learner = type::record('course_learner', $learner)
               AND lesson = type::record('lesson', $lesson)",
        )
        .bind(("learner", bare(learner)))
        .bind(("lesson", bare(lesson)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ProgressRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| Progress {
        id: row.id,
        lesson: row.lesson,
    }))
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct ProgressRow {
    id: String,
    lesson: String,
}
