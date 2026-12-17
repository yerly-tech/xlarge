use super::*;

/// The most days an applicant is kept once the process is over without
/// their consent (decided 2026-10-14: the Board's
/// decision 2021/670 ends the purpose with the rejection).
pub const KEEP_AT_MOST: i64 = 30;

fn settings_id(company_id: &str) -> &str {
    company_id
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let company_id = company::write_company(handle, None)?;
    settings_in(handle, &company_id).await
}

async fn settings_in(handle: &Handle, company_id: &str) -> Result<Settings> {
    company::write_company(handle, Some(company_id))?;
    let mut found = handle
        .company_read()
        .conn()
        .query(
            "SELECT keep_days, version FROM type::record('recruitment_settings', $id)
             WHERE company = type::record('company', $company)",
        )
        .bind(("id", settings_id(company_id)))
        .bind(("company", company_id))
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row
        .map(|kept| Settings {
            keep_days: kept.keep_days.clamp(1, KEEP_AT_MOST),
            ..kept
        })
        .unwrap_or(Settings {
            keep_days: KEEP_AT_MOST,
            version: 0,
        }))
}

/// How long an applicant is kept once rejected or once their opening
/// closed: 30 days unless the owner says fewer, never more; longer only by
/// the applicant's own consent to the pool.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if ctx.role() != xlarge_platform::identity::Role::Owner {
        return Err(AppError::forbidden("recruitment.owner_sets_this"));
    }
    if !(1..=KEEP_AT_MOST).contains(&change.keep_days) {
        return Err(AppError::new("recruitment.bad_keep_days").on_field("keepDays"));
    }
    let company_id = company::write_company(ctx.handle(), None)?;
    let id = settings_id(&company_id);
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('recruitment_settings', $id)) {{ THROW '{STALE}' }};
             CREATE type::record('recruitment_settings', $id)
                 SET company = type::record('company', $company), keep_days = $days;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('recruitment_settings', $id)
                 SET keep_days = $days, version = version + 1
                 WHERE version = $version AND company = type::record('company', $company)
                 RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("id", id)
        .bind("company", company_id)
        .bind("days", change.keep_days)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

/// The nightly sweep: every applicant rejected, or whose opening closed,
/// more than the keeping period ago, and not in the pool by their own
/// consent (or one who withdrew it that long ago, the process over), erased
/// inside its company. Contact details, notes, survey responses, reply bodies,
/// the address and words of their mails in the outbox, and attachments go;
/// the applicant, survey and reply rows stay for anonymous counts. Replacing
/// the survey link digest retires the old link. A takeout
/// restored from before puts the data back, and the next night erases it again.
/// Answers how many applicants it erased.
pub async fn sweep(ctx: &Ctx) -> Result<usize> {
    let handle = ctx.handle();
    let days = settings(handle).await?.keep_days;
    let cutoff = (ctx.today().date - chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string();
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    record::id(company ?? type::record('company', 'the')) AS company, cv
                 FROM applicant
                 WHERE erased = false
                   AND (pool_consent_on = NONE
                        OR (pool_withdrawn_on != NONE AND pool_withdrawn_on < $cutoff))
                   AND ((rejected_on != NONE AND rejected_on < $cutoff)
                        OR (opening.state = 'closed' AND opening.closed_on != NONE
                            AND opening.closed_on < $cutoff))
                   {READ_AND}"
        ))
        .bind(("cutoff", cutoff))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let mut erased = 0;
    for row in rows {
        let (Some(id), Some(company)) = (row["id"].as_str(), row["company"].as_str()) else {
            continue;
        };
        if let Some(cv) = row["cv"].as_str()
            && let Err(err) = xlarge_platform::files::remove(handle, ctx.files(), cv).await
            && err.status != 404
        {
            return Err(err);
        }
        let about = format!("applicant:{id}");
        for file in xlarge_platform::files::about(handle, &about).await? {
            if let Err(err) = xlarge_platform::files::remove(handle, ctx.files(), &file.id).await
                && err.status != 404
            {
                return Err(err);
            }
        }
        xlarge_platform::outgoing::forget_person(handle, &about).await?;
        handle
            .guarded(
                "UPDATE type::record('applicant', $id) SET name = 'Erased', email = NONE,
                     phone = NONE, notes = NONE, reason = NONE, cv = NONE,
                     pool_consent_how = NONE, source = NONE, degree = NONE,
                     expected_kurus = NONE, offered_kurus = NONE,
                     survey_score = NONE, survey_passed = NONE, survey_answered_at = NONE,
                     erased = true, version = version + 1
                     WHERE company = type::record('company', $company);
                 DELETE applicant_tag_link
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company);
                 UPDATE applicant_survey SET sent_to = NONE,
                     link_hash = 'erased:' + record::id(id), answered_at = NONE,
                     score = NONE, passed = NONE, version = version + 1
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company);
                 UPDATE applicant_reply SET body = NONE
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company);
                 UPDATE applicant_skill SET note = NONE, version = version + 1
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company) AND note != NONE;
                 UPDATE interview SET note = NONE, version = version + 1
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company) AND note != NONE;
                 LET $talks = SELECT VALUE id FROM interview
                     WHERE applicant = type::record('applicant', $id)
                       AND company = type::record('company', $company);
                 UPDATE interview_rating SET note = NONE, version = version + 1
                     WHERE interview IN $talks AND note != NONE
                       AND company = type::record('company', $company);",
            )
            .bind("id", id)
            .bind("company", company)
            .run()
            .await?;
        erased += 1;
    }
    Ok(erased)
}

/// The applicant's own consent to be kept for later openings, past the
/// keeping: the day it was given, not one to come, and how, at the version
/// read. Without it nobody is in the pool.
pub async fn pool_consent(ctx: &Ctx, input: Pooling) -> Result<ApplicantShown> {
    let row = applicant_row(ctx.handle(), &input.id).await?;
    company::write_company(ctx.handle(), Some(&row.company))?;
    if row.version != input.version {
        return Err(stale(&row.id));
    }
    if row.erased || row.pool_consent_on.is_some() {
        return Err(AppError::new("recruitment.cannot_pool").on_field("givenOn"));
    }
    let given = chrono::NaiveDate::parse_from_str(input.given_on.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("recruitment.bad_day").on_field("givenOn"))?;
    if given > ctx.today().date {
        return Err(AppError::new("recruitment.not_yet").on_field("givenOn"));
    }
    let how = input.how.trim();
    if how.is_empty() || how.chars().count() > 500 {
        return Err(AppError::new("recruitment.say_how").on_field("how"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('applicant', $id)
                 SET pool_consent_on = $given, pool_consent_how = $how, version = version + 1
                 WHERE version = $version AND erased = false AND pool_consent_on = NONE
                 RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &row.id)
        .bind("version", input.version)
        .bind("given", given.format("%Y-%m-%d").to_string())
        .bind("how", how)
        .run()
        .await?;
    applicant(ctx, &row.id).await
}

/// The consent to the pool withdrawn, from today: the keeping counts again
/// from then, once the process is over.
pub async fn pool_withdraw(ctx: &Ctx, at: At) -> Result<ApplicantShown> {
    let row = applicant_row(ctx.handle(), &at.id).await?;
    company::write_company(ctx.handle(), Some(&row.company))?;
    if row.version != at.version {
        return Err(stale(&row.id));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('applicant', $id)
                 SET pool_withdrawn_on = $today, version = version + 1
                 WHERE version = $version AND pool_consent_on != NONE AND pool_withdrawn_on = NONE
                 RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &row.id)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .run()
        .await?;
    applicant(ctx, &row.id).await
}
