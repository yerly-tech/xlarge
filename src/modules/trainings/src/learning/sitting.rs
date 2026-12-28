use super::quiz::{ATTEMPT_FIELDS, FINISHED, my_card, percent, questions_of};
use super::*;

async fn one_attempt(handle: &Handle, id: &str) -> Result<Attempt> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {ATTEMPT_FIELDS} FROM type::record('attempt', $id)"
        ))
        .bind(("id", bare(id, "attempt")))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Attempt> = found.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("trainings.no_such_attempt").on_field("id"))
}

async fn open_attempt(handle: &Handle, revision: &str, card: &str) -> Result<Option<Attempt>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {ATTEMPT_FIELDS} FROM attempt
             WHERE revision = type::record('course_revision', $revision)
               AND employee = type::record('employees', $card)
               AND finished_at = NONE
             ORDER BY id LIMIT 1"
        ))
        .bind(("revision", revision.to_string()))
        .bind(("card", card.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Attempt> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The published revision a person may sit, or why not.
async fn sittable(ctx: &Ctx, course_id: &str) -> Result<(Course, Revision)> {
    let id = bare(course_id, "course");
    let found = course(ctx.handle(), &id).await?;
    if found.archived {
        return Err(AppError::new("trainings.course_archived").on_field("course"));
    }
    let Some(published) = found.published.clone() else {
        return Err(AppError::new("trainings.course_not_published").on_field("course"));
    };
    let open = revision(ctx.handle(), &published).await?;
    if open.published_at.is_none() {
        return Err(AppError::new("trainings.course_not_published").on_field("course"));
    }
    Ok((found, open))
}

/// Open a sitting, or return the one already open. A second click is the
/// same paper. The card is the caller's, so this cannot open somebody else's.
pub async fn start(ctx: &Ctx, input: AttemptStart) -> Result<Attempt> {
    let card = my_card(ctx).await?;
    let (_, open) = sittable(ctx, &input.course).await?;
    if let Some(existing) = open_attempt(ctx.handle(), &open.id, &card).await? {
        return Ok(existing);
    }
    let id = xlarge_platform::ids::new_id();
    let created = ctx
        .handle()
        .guarded(
            "CREATE type::record('attempt', $id) SET
                 revision = type::record('course_revision', $revision),
                 employee = type::record('employees', $card);",
        )
        .bind("id", &id)
        .bind("revision", &open.id)
        .bind("card", &card)
        .run()
        .await;
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    open_attempt(ctx.handle(), &open.id, &card)
        .await?
        .ok_or_else(|| AppError::internal("trainings.score"))
}

/// One attempt. An administrator reads any. Anyone else reads only the
/// sitting on their own card.
pub async fn attempt(ctx: &Ctx, at: AttemptAt) -> Result<Attempt> {
    let row = one_attempt(ctx.handle(), &at.id).await?;
    if is_admin(ctx) {
        return Ok(row);
    }
    let card = my_card(ctx).await?;
    if row.employee == card {
        Ok(row)
    } else {
        Err(AppError::forbidden("trainings.not_your_score").on_field("id"))
    }
}

/// Hand the open sitting in. The score is worked out here. A pass writes at
/// most one training record and, where the course names a method, one
/// competence row, in the same transaction as the attempt. A second pass of
/// the same revision keeps the attempt and writes nothing else. A failed
/// attempt writes nothing else.
pub async fn finish(ctx: &Ctx, input: Finish) -> Result<Attempt> {
    let card = my_card(ctx).await?;
    let (found, open) = sittable(ctx, &input.course).await?;
    let questions = questions_of(ctx.handle(), &open.id).await?;
    let marked = mark(&questions, &input.answers, found.pass_mark)?;
    let sitting = open_attempt(ctx.handle(), &open.id, &card)
        .await?
        .ok_or_else(|| AppError::new("trainings.not_started").on_field("course"))?;
    let day = ctx.today().date;
    let (training, title, expires) = completion_of(ctx, &found, day).await?;
    let write = FinishWrite {
        attempt: sitting.id.clone(),
        card,
        revision: open.id,
        answers: input.answers,
        score: marked.score,
        passed: marked.passed,
        training,
        title,
        expires,
        method: found.method,
        iso: found.iso,
        assessor: open.published_by.unwrap_or_else(|| ctx.actor().to_string()),
        day: day.format("%Y-%m-%d").to_string(),
    };
    // A pass is written on the person's card too, after the sitting is closed.
    if write.passed {
        ctx.refuse_read_only("employees", "trainings.attempt_finish")?;
    }
    // Two writers can pass the same revision together. The unique key keeps
    // one record; the loser is rolled back and run once more, and then sees
    // the record and writes only the attempt.
    if let Err(err) = commit_finish(ctx, &write).await {
        if err.code != "db.duplicate" {
            return Err(err);
        }
        commit_finish(ctx, &write).await?;
    }
    // A passed course lands on the person's résumé (spec 178). The revision
    // is the source, so the same course passed twice writes one line.
    if write.passed
        && let Err(err) = xlarge_module_employees::published::record_training(
            ctx.handle(),
            &write.card,
            &found.title,
            &write.day,
            &format!("course_revision:{}", write.revision),
        )
        .await
    {
        eprintln!("the finished course did not reach the résumé: {err}");
    }
    one_attempt(ctx.handle(), &write.attempt).await
}

pub(crate) struct Marked {
    pub(crate) score: i64,
    pub(crate) passed: bool,
}

/// Every question answered, each answer one of that question's choices.
/// The percent truncates toward zero, so four of five is 80.
pub(crate) fn mark(questions: &[Question], answers: &[i64], pass_mark: i64) -> Result<Marked> {
    if answers.len() != questions.len() {
        return Err(AppError::new("trainings.bad_answer").on_field("answers"));
    }
    let mut correct = 0usize;
    for (answer, question) in answers.iter().zip(questions.iter()) {
        let len = i64::try_from(question.choices.len())
            .map_err(|_| AppError::new("trainings.bad_answer").on_field("answers"))?;
        if *answer < 0 || *answer >= len {
            return Err(AppError::new("trainings.bad_answer").on_field("answers"));
        }
        if *answer == question.correct {
            correct += 1;
        }
    }
    let score = percent(correct, questions.len())?;
    Ok(Marked {
        score,
        passed: score >= pass_mark,
    })
}

/// What a pass writes beside the attempt: the course's training, or its
/// title when it names none, and the expiry the training's validity gives.
async fn completion_of(
    ctx: &Ctx,
    found: &Course,
    day: NaiveDate,
) -> Result<(Option<String>, Option<String>, Option<String>)> {
    match found.training.clone() {
        Some(id) => {
            let one = courses::training(ctx.handle(), &id).await?;
            let expires = match one.validity_months {
                Some(months) => {
                    let months = u32::try_from(months)
                        .map_err(|_| AppError::internal("trainings.bad_validity"))?;
                    let expires = day
                        .checked_add_months(Months::new(months))
                        .ok_or_else(|| AppError::internal("trainings.bad_validity"))?;
                    Some(expires.format("%Y-%m-%d").to_string())
                }
                None => None,
            };
            Ok((Some(one.id), None, expires))
        }
        None => Ok((None, Some(found.title.clone()), None)),
    }
}

struct FinishWrite {
    attempt: String,
    card: String,
    revision: String,
    answers: Vec<i64>,
    score: i64,
    passed: bool,
    training: Option<String>,
    title: Option<String>,
    expires: Option<String>,
    method: Option<String>,
    iso: Option<String>,
    assessor: String,
    day: String,
}

/// The attempt, and on a pass the one record and the one competence row,
/// or nothing of those when they already stand. One transaction: a failure
/// keeps the sitting open.
async fn commit_finish(ctx: &Ctx, write: &FinishWrite) -> Result<()> {
    let record = xlarge_platform::ids::new_id();
    let competence = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('attempt', $attempt) SET
                 finished_at = time::now(), answers = $answers,
                 score = <int> $score, passed = $passed
                 WHERE finished_at = NONE RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{FINISHED}' }};
             IF $passed = true {{
                 LET $already = (SELECT VALUE id FROM training_record
                     WHERE employee = type::record('employees', $card)
                       AND course_revision = type::record('course_revision', $revision)
                       AND replaced_by = NONE
                     ORDER BY id LIMIT 1);
                 IF array::len($already) = 0 {{
                     CREATE type::record('training_record', $record) SET
                         employee = type::record('employees', $card),
                         training = IF ($training ?? NONE) = NONE THEN NONE
                             ELSE type::record('training', $training) END,
                         title = $title ?? NONE,
                         completed_on = $day, expires_on = $expires ?? NONE,
                         course_revision = type::record('course_revision', $revision),
                         attempt = type::record('attempt', $attempt),
                         created_by = type::record('app_user', $me);
                 }};
                 IF ($method ?? NONE) != NONE {{
                     LET $held = (SELECT VALUE id FROM competence_record
                         WHERE employee = type::record('employees', $card)
                           AND method = type::record('test_method', $method)
                           AND replaced_by = NONE
                         ORDER BY id LIMIT 1);
                     IF array::len($held) = 0 {{
                         CREATE type::record('competence_record', $competence) SET
                             employee = type::record('employees', $card),
                             method = type::record('test_method', $method),
                             title = NONE,
                             course_revision = type::record('course_revision', $revision),
                             attempt = type::record('attempt', $attempt),
                             assessor = type::record('app_user', $assessor),
                             assessed_on = $day, expires_on = $expires ?? NONE,
                             iso = $iso ?? NONE,
                             created_by = type::record('app_user', $me);
                     }};
                 }};
             }};"
        ))
        .bind("attempt", &write.attempt)
        .bind("card", &write.card)
        .bind("revision", &write.revision)
        .bind("answers", &write.answers)
        .bind("score", write.score)
        .bind("passed", write.passed)
        .bind("training", write.training.clone())
        .bind("title", write.title.clone())
        .bind("expires", write.expires.clone())
        .bind("method", write.method.clone())
        .bind("iso", write.iso.clone())
        .bind("assessor", &write.assessor)
        .bind("day", &write.day)
        .bind("record", &record)
        .bind("competence", &competence)
        .bind("me", ctx.actor())
        .run()
        .await?;
    Ok(())
}
