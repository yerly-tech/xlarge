use super::*;

use super::stages::open_stages_in;

/// Whom an applicant is shown to: those who recruit, not everybody who may
/// read the openings.
pub fn may_read_applicants(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "recruitment.write")
}

pub(super) fn labelled(mut row: ApplicantRow) -> ApplicantRow {
    row.stage_label = label(&row.stage, row.stage_name.as_deref());
    row.survey_stage_label = row
        .survey_stage
        .as_deref()
        .map(|stage| label(stage, row.survey_stage_name.as_deref()))
        .unwrap_or_default();
    row
}

pub async fn applicant_row(handle: &Handle, id: &str) -> Result<ApplicantRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {APPLICANT_FIELDS} FROM type::record('applicant', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<ApplicantRow> = found.take(0).map_err(AppError::from)?;
    row.map(labelled)
        .ok_or_else(|| AppError::not_found("recruitment.no_such_applicant").with("id", id))
}

/// Where an applicant may go from the stage they are in: the next open stage,
/// or none when it is the last.
async fn next_open(
    handle: &Handle,
    company_id: &str,
    stage: &str,
) -> Result<(bool, Option<String>)> {
    let open = open_stages_in(handle, company_id).await?;
    let Some(at) = open.iter().position(|one| one.id == stage) else {
        return Ok((false, None));
    };
    Ok((true, open.get(at + 1).map(|next| next.id.clone())))
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct MoveRead {
    from_key: Option<String>,
    from_name: Option<String>,
    to_key: String,
    to_name: Option<String>,
    by: String,
    at: chrono::DateTime<chrono::Utc>,
}

fn open_for_hiring(opening: &Opening) -> bool {
    opening.state == "open"
}

pub async fn applicant(ctx: &Ctx, id: &str) -> Result<ApplicantShown> {
    let mut shown = candidate(ctx, id).await?;
    if shown.may_hire {
        shown.may_hire = open_for_hiring(&opening_row(ctx.handle(), &shown.row.opening).await?);
    }
    Ok(shown)
}

// The write checks the stage before the opening so it can report each
// refusal separately, including when resuming an unfinished hire.
async fn candidate(ctx: &Ctx, id: &str) -> Result<ApplicantShown> {
    let handle = ctx.handle();
    let row = applicant_row(handle, id).await?;
    let (open, companies) = company::bound(handle);
    // A public application is written by the machine, which is not an
    // app_user row, so the email is absent and the id is what remains.
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT IF from_stage = NONE THEN NONE ELSE record::id(from_stage) END AS from_key,
                    from_stage.name AS from_name, record::id(to_stage) AS to_key,
                    to_stage.name AS to_name, by.email ?? record::id(by) AS by, at
                 FROM applicant_move WHERE applicant = type::record('applicant', $id)
                 {READ_AND} ORDER BY at"
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let read: Vec<MoveRead> = found.take(0).map_err(AppError::from)?;
    let moves = read
        .into_iter()
        .map(|one| Move {
            from_stage: one
                .from_key
                .as_deref()
                .map(|key| label(key, one.from_name.as_deref())),
            to_stage: label(&one.to_key, one.to_name.as_deref()),
            by: one.by,
            at: one.at,
        })
        .collect();
    let mut replies = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, body, by.email ?? record::id(by) AS by, at
                 FROM applicant_reply WHERE applicant = type::record('applicant', $id)
                 {READ_AND} ORDER BY at"
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let replies: Vec<crate::model::Reply> = replies.take(0).map_err(AppError::from)?;
    let (in_open, next) = if row.erased || row.stage_kind != "open" {
        (false, None)
    } else {
        next_open(handle, &row.company, &row.stage).await?
    };
    // A link that failed after the card was made leaves `hiring` set and the
    // card stored. That hire is not finished, so the next one may finish it.
    let hiring = still_hiring(handle, &row.id).await?;
    Ok(ApplicantShown {
        may_advance: in_open && next.is_some(),
        may_hire: in_open && next.is_none() && (row.card.is_none() || hiring),
        may_reject: row.stage_kind == "open" && !row.erased,
        pooled: row.pool_consent_on.is_some() && row.pool_withdrawn_on.is_none(),
        may_pool: !row.erased && row.pool_consent_on.is_none(),
        may_reply: !row.erased && row.email.is_some(),
        moves,
        replies,
        row,
    })
}

/// A new applicant for an open opening, in its first open stage, their CV an
/// attachment about them.
pub async fn add_applicant(ctx: &Ctx, input: NewApplicant) -> Result<ApplicantShown> {
    let handle = ctx.handle();
    let named = tidy(input.opening.clone())
        .or_else(|| tidy(input.id.clone()))
        .ok_or_else(|| AppError::new("recruitment.say_which_opening").on_field("opening"))?;
    let opening = opening_row(handle, &named).await?;
    company::write_company(handle, Some(&opening.company))?;
    if !open_for_hiring(&opening) {
        return Err(AppError::new("recruitment.opening_closed").on_field("opening"));
    }
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(AppError::new("recruitment.say_the_name").on_field("name"));
    }
    let email = tidy(input.email);
    if email.as_deref().is_some_and(|email| !email.contains('@')) {
        return Err(AppError::new("recruitment.not_an_email").on_field("email"));
    }
    let first = open_stages_in(handle, &opening.company)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("recruitment.no_open_stage"))?;
    let id = xlarge_platform::ids::new_id();
    let cv = match tidy(input.cv) {
        Some(file) => {
            let file = xlarge_platform::files::get(handle, &file).await?;
            Some(file.id)
        }
        None => None,
    };
    handle
        .guarded(
            "CREATE type::record('applicant', $id) SET
                 company = type::record('company', $company),
                 opening = type::record('job_opening', $opening), name = $name,
                 email = $email ?? NONE, phone = $phone ?? NONE, notes = $notes ?? NONE,
                 cv = $cv ?? NONE, stage = type::record('recruitment_stage', $stage),
                 created_by = type::record('app_user', $me);
             CREATE applicant_move SET company = type::record('company', $company),
                 applicant = type::record('applicant', $id),
                 to_stage = type::record('recruitment_stage', $stage),
                 by = type::record('app_user', $me);",
        )
        .bind("company", &opening.company)
        .bind("id", &id)
        .bind("opening", &opening.id)
        .bind("name", name)
        .bind("email", email)
        .bind("phone", tidy(input.phone))
        .bind("notes", tidy(input.notes))
        .bind("cv", cv.clone())
        .bind("stage", &first.id)
        .bind("me", ctx.actor())
        .run()
        .await?;
    if let Some(file) = cv {
        xlarge_platform::files::set_about(handle, &file, Some(&format!("applicant:{id}"))).await?;
    }
    applicant(ctx, &id).await
}

/// One applicant moved from the stage read to another, at the version read,
/// the move kept.
async fn move_to(
    ctx: &Ctx,
    row: &ApplicantRow,
    version: i64,
    to: &str,
    reason: Option<String>,
) -> Result<()> {
    company::write_company(ctx.handle(), Some(&row.company))?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('applicant', $id)
                 SET stage = type::record('recruitment_stage', $to), reason = $reason ?? reason,
                     rejected_on = IF $to = 'rejected' THEN $today ELSE rejected_on END,
                     version = version + 1
                 WHERE version = $version AND hiring = false AND erased = false
                   AND company = type::record('company', $company)
                   AND stage = type::record('recruitment_stage', $from) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};
             CREATE applicant_move SET company = type::record('company', $company),
                 applicant = type::record('applicant', $id),
                 from_stage = type::record('recruitment_stage', $from),
                 to_stage = type::record('recruitment_stage', $to),
                 by = type::record('app_user', $me);"
        ))
        .bind("company", &row.company)
        .bind("id", &row.id)
        .bind("version", version)
        .bind("from", &row.stage)
        .bind("to", to)
        .bind("reason", reason)
        .bind("today", today(ctx))
        .bind("me", ctx.actor())
        .run()
        .await
        .map(|_| ())
}

/// To the next open stage, one at a time; from the last, hiring is next.
pub async fn advance(ctx: &Ctx, at: At) -> Result<ApplicantShown> {
    let row = applicant_row(ctx.handle(), &at.id).await?;
    if row.version != at.version {
        return Err(stale(&row.id));
    }
    let shown = applicant(ctx, &row.id).await?;
    if !shown.may_advance {
        return Err(AppError::new("recruitment.cannot_advance").on_field("stage"));
    }
    let (_, next) = next_open(ctx.handle(), &row.company, &row.stage).await?;
    let next = next.ok_or_else(|| AppError::new("recruitment.cannot_advance").on_field("stage"))?;
    move_to(ctx, &row, at.version, &next, None).await?;
    // The survey tied to this stage goes to the applicant as they enter it;
    // a mail that could not be queued does not undo the move.
    let _ = crate::survey::entered(ctx, &row.opening, &next, &row.id).await;
    applicant(ctx, &row.id).await
}

/// Out of the pipeline, with the reason, from any open stage.
pub async fn reject(ctx: &Ctx, input: Rejecting) -> Result<ApplicantShown> {
    let row = applicant_row(ctx.handle(), &input.id).await?;
    if row.version != input.version {
        return Err(stale(&row.id));
    }
    if row.stage_kind != "open" || row.erased {
        return Err(AppError::new("recruitment.cannot_reject").on_field("stage"));
    }
    let reason = input.reason.trim();
    if reason.is_empty() || reason.chars().count() > 2000 {
        return Err(AppError::new("recruitment.say_why").on_field("reason"));
    }
    move_to(
        ctx,
        &row,
        input.version,
        &stage_id(&row.company, "rejected"),
        Some(reason.to_string()),
    )
    .await?;
    applicant(ctx, &row.id).await
}

/// Whether a hire has taken the seat and not yet linked the card.
async fn still_hiring(handle: &Handle, id: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE hiring FROM type::record('applicant', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let hiring: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(hiring.unwrap_or(false))
}

/// Link the card, keep the move and close the opening once it is filled.
/// One hire finishes this. A second call finds `hiring` already false.
async fn link_hired(
    ctx: &Ctx,
    id: &str,
    card: &str,
    from: &str,
    opening: &str,
    company_id: &str,
) -> Result<()> {
    company::write_company(ctx.handle(), Some(company_id))?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('applicant', $id) SET card = $card,
                 stage = type::record('recruitment_stage', $hired), hiring = false,
                 version = version + 1
                 WHERE hiring = true AND (card = NONE OR card = $card)
                   AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};
             CREATE applicant_move SET company = type::record('company', $company),
                 applicant = type::record('applicant', $id),
                 from_stage = type::record('recruitment_stage', $from),
                 to_stage = type::record('recruitment_stage', $hired),
                 by = type::record('app_user', $me);
             UPDATE type::record('job_opening', $opening)
                 SET state = 'closed', closed_on = $today, version = version + 1
                 WHERE state = 'open' AND hired >= sought
                   AND company = type::record('company', $company);"
        ))
        .bind("company", company_id)
        .bind("hired", stage_id(company_id, "hired"))
        .bind("id", id.to_string())
        .bind("card", card.to_string())
        .bind("from", from.to_string())
        .bind("opening", opening.to_string())
        .bind("today", today(ctx))
        .bind("me", ctx.actor())
        .run()
        .await?;
    Ok(())
}

async fn after_hire(ctx: &Ctx, opening: &str, id: &str) -> Result<ApplicantShown> {
    let closed = opening_row(ctx.handle(), opening).await?;
    if closed.state == "closed" {
        crate::mail::withdraw_alias(ctx.handle(), opening).await?;
    }
    applicant(ctx, id).await
}

/// Hired, from the last open stage, once: the applicant marked hiring and a
/// seat of the opening taken at the version read before anything else, so
/// two hires at once leave one card and an opening is never more than
/// filled; the staff card made through employees' door; then the card
/// linked, the move kept and the opening closed once it is filled. A card
/// refused puts back the mark and the seat. A link that fails after the
/// card exists keeps that card on the applicant and the seat taken, and the
/// next hire finishes without a second card.
pub async fn hire(ctx: &Ctx, at: At) -> Result<ApplicantShown> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("recruitment.admin_only"));
    }
    let handle = ctx.handle();
    let row = applicant_row(handle, &at.id).await?;
    if row.version != at.version {
        return Err(stale(&row.id));
    }
    let shown = candidate(ctx, &row.id).await?;
    if !shown.may_hire {
        return Err(AppError::new("recruitment.cannot_hire").on_field("stage"));
    }
    let opening = opening_row(handle, &row.opening).await?;
    company::write_company(handle, Some(&row.company))?;
    if !open_for_hiring(&opening) {
        return Err(AppError::new("recruitment.opening_closed").on_field("opening"));
    }
    if still_hiring(handle, &row.id).await?
        && let Some(card) = row.card.clone()
    {
        link_hired(ctx, &row.id, &card, &row.stage, &opening.id, &row.company).await?;
        return after_hire(ctx, &opening.id, &row.id).await;
    }
    ctx.refuse_read_only("employees", "recruitment.hire")?;
    handle
        .guarded(format!(
            "LET $marked = (UPDATE type::record('applicant', $id)
                 SET hiring = true, version = version + 1
                 WHERE version = $version AND hiring = false AND card = NONE AND erased = false
                   AND company = type::record('company', $company)
                   AND stage = type::record('recruitment_stage', $from) RETURN VALUE id);
             IF array::len($marked) = 0 {{ THROW '{STALE}' }};
             LET $seat = (UPDATE type::record('job_opening', $opening)
                 SET hired = hired + 1, version = version + 1
                 WHERE state = 'open' AND hired < sought
                   AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($seat) = 0 {{ THROW '{FILLED}' }};"
        ))
        .bind("company", &row.company)
        .bind("id", &row.id)
        .bind("version", at.version)
        .bind("from", &row.stage)
        .bind("opening", &opening.id)
        .run()
        .await?;
    let made = xlarge_module_employees::published::create_card(
        handle,
        ctx.actor(),
        xlarge_module_employees::published::NewCard {
            name: row.name.clone(),
            department: opening.department.clone(),
            position: opening.position.clone(),
            hired_at: Some(today(ctx)),
        },
    )
    .await;
    let card = match made {
        Ok(card) => card,
        Err(err) => {
            handle
                .guarded(
                    "UPDATE type::record('applicant', $id) SET hiring = false, version = version + 1;
                     UPDATE type::record('job_opening', $opening)
                         SET hired = hired - 1, version = version + 1;",
                )
                .bind("id", &row.id)
                .bind("opening", &opening.id)
                .run()
                .await?;
            return Err(err);
        }
    };
    if let Err(err) = link_hired(
        ctx,
        &row.id,
        &card.id,
        &row.stage,
        &opening.id,
        &row.company,
    )
    .await
    {
        // The card is another module's row and already exists. Name it here
        // so the next hire finishes this one instead of making a second.
        handle
            .guarded(
                "UPDATE type::record('applicant', $id) SET card = $card, version = version + 1
                 WHERE hiring = true AND card = NONE;",
            )
            .bind("id", &row.id)
            .bind("card", &card.id)
            .run()
            .await?;
        return Err(err);
    }
    after_hire(ctx, &opening.id, &row.id).await
}
