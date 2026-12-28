//! A survey on a job opening (spec 178, C46/B38): the workshop's questions,
//! a link to each applicant, and the score kept on the applicant once they
//! answer. The link keeps the questions it was sent with, and the score uses
//! that copy. The questions may be gated on an earlier answer and may carry
//! points; only the applicant's score is kept, never their answers.

use chrono::Duration;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::outgoing::{self, Outgoing};

use crate::model::{
    AnsweringSurvey, NewOpeningSurvey, OpeningSurvey, SentSurvey, SurveyAnswer, SurveyOf,
    SurveyQuestion, SurveyResult,
};

const SURVEY_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, record::id(opening) AS opening, title, \
     questions, pass_score, IF stage = NONE THEN NONE ELSE record::id(stage) END AS stage, \
     stage.name AS stage_name, version";

/// How long an applicant's survey link lives.
pub const LINK_DAYS: i64 = 90;

fn say(language: &str, code: &str, params: &[(&str, &str)]) -> String {
    xlarge_platform::i18n::say_from(crate::dictionary, language, code, params)
}

fn a_day(token: &str) -> Result<()> {
    if token.trim().is_empty() || token.len() > 80 {
        return Err(AppError::not_found("recruitment.no_such_survey_link"));
    }
    Ok(())
}

/// One survey, by its opening.
pub async fn of_opening(handle: &Handle, opening: &str) -> Result<OpeningSurvey> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SURVEY_FIELDS} FROM opening_survey
             WHERE opening = type::record('job_opening', $opening) {READ_AND} LIMIT 1"
        ))
        .bind(("opening", opening.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<OpeningSurvey> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("recruitment.no_survey").on_field("opening"))
}

fn questions_are_fit(questions: &[SurveyQuestion]) -> Result<()> {
    if questions.is_empty() || questions.len() > 20 {
        return Err(AppError::new("recruitment.survey_questions").on_field("questions"));
    }
    let mut seen: Vec<&str> = Vec::new();
    for question in questions {
        let id = question.id.trim();
        if id.is_empty() || id.len() > 20 || seen.contains(&id) {
            return Err(AppError::new("recruitment.survey_questions").on_field("id"));
        }
        seen.push(id);
        if question.text.trim().is_empty() || question.text.chars().count() > 500 {
            return Err(AppError::new("recruitment.survey_questions").on_field("text"));
        }
        if !(0..=100).contains(&question.points) {
            return Err(AppError::new("recruitment.survey_points").on_field("points"));
        }
        match question.kind.as_str() {
            "choice" => {
                if question.options.len() < 2 {
                    return Err(AppError::new("recruitment.survey_options").on_field("options"));
                }
                if !question.correct.is_empty()
                    && !question
                        .options
                        .iter()
                        .any(|option| option == &question.correct)
                {
                    return Err(AppError::new("recruitment.survey_correct").on_field("correct"));
                }
            }
            "text" => {}
            _ => return Err(AppError::new("recruitment.survey_kind").on_field("kind")),
        }
        if question.points > 0 && question.correct.trim().is_empty() {
            return Err(AppError::new("recruitment.survey_correct").on_field("correct"));
        }
        if !question.after.trim().is_empty()
            && !questions
                .iter()
                .take_while(|earlier| earlier.id != question.id)
                .any(|earlier| earlier.id == question.after)
        {
            return Err(AppError::new("recruitment.survey_after").on_field("after"));
        }
    }
    Ok(())
}

/// Write or replace the survey of one opening.
pub async fn save(ctx: &Ctx, input: NewOpeningSurvey) -> Result<OpeningSurvey> {
    let opening = input.opening.trim().to_string();
    let parent = crate::hiring::opening_row(ctx.handle(), &opening).await?;
    company::write_company(ctx.handle(), Some(&parent.company))?;
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("recruitment.say_the_survey").on_field("title"));
    }
    questions_are_fit(&input.questions)?;
    let possible: i64 = input.questions.iter().map(|question| question.points).sum();
    let pass_score = input.pass_score.unwrap_or(0);
    if pass_score < 0 || pass_score > possible {
        return Err(AppError::new("recruitment.survey_pass").on_field("passScore"));
    }
    let stage = match input
        .stage
        .as_deref()
        .map(str::trim)
        .filter(|stage| !stage.is_empty())
    {
        Some(stage) => {
            let (open, companies) = company::bound(ctx.handle());
            let mut found = ctx
                .handle()
                .company_read()
                .conn()
                .query(format!(
                    "SELECT VALUE record::id(id) FROM recruitment_stage
                     WHERE id = type::record('recruitment_stage', $id)
                       AND company = type::record('company', $company)
                       AND kind = 'open' AND archived = false {READ_AND}"
                ))
                .bind(("id", stage.to_string()))
                .bind(("company", parent.company.clone()))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .await
                .map_err(AppError::from)?;
            let exists: Vec<String> = found.take(0).map_err(AppError::from)?;
            if exists.is_empty() {
                return Err(AppError::new("recruitment.no_such_stage").on_field("stage"));
            }
            Some(stage.to_string())
        }
        None => None,
    };
    let existing = of_opening(ctx.handle(), &opening).await.ok();
    match existing {
        Some(survey) => {
            ctx.handle()
                .guarded(
                    "LET $done = (UPDATE type::record('opening_survey', $id) SET
                         title = $title, questions = $questions, pass_score = $pass,
                         stage = IF $stage = NONE OR $stage = NULL THEN NONE
                                 ELSE type::record('recruitment_stage', $stage) END,
                         version = version + 1
                     WHERE version = $version RETURN VALUE id);
                     IF array::len($done) = 0 {
                         THROW '{\"code\":\"recruitment.stale\",\"field\":\"version\"}'
                     };",
                )
                .bind("id", survey.id)
                .bind("version", survey.version)
                .bind("title", title)
                .bind("questions", &input.questions)
                .bind("pass", pass_score)
                .bind("stage", stage)
                .run()
                .await?;
        }
        None => {
            ctx.handle()
                .guarded(
                    "CREATE opening_survey SET
                         company = type::record('company', $company),
                         opening = type::record('job_opening', $opening),
                         title = $title, questions = $questions, pass_score = $pass,
                         stage = IF $stage = NONE OR $stage = NULL THEN NONE
                                 ELSE type::record('recruitment_stage', $stage) END,
                         created_by = type::record('app_user', $me);",
                )
                .bind("opening", opening.clone())
                .bind("company", &parent.company)
                .bind("title", title)
                .bind("questions", input.questions)
                .bind("pass", pass_score)
                .bind("stage", stage)
                .bind("me", ctx.actor())
                .run()
                .await?;
        }
    }
    of_opening(ctx.handle(), &opening).await
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Applicant {
    id: String,
    company: String,
    name: String,
    email: Option<String>,
}

async fn answered(handle: &Handle, applicant: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT answered_at FROM type::record('applicant_survey', $applicant) WHERE {READ_IN}"
        ))
        .bind(("applicant", applicant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let answered: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(answered
        .as_ref()
        .and_then(|row| row.get("answered_at"))
        .is_some_and(|day| !day.is_null()))
}

/// True when this send's write is the one on the row, and it is still unanswered.
async fn claimed(handle: &Handle, applicant: &str, hash: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT link_hash, answered_at FROM type::record('applicant_survey', $applicant) WHERE {READ_IN}"
        ))
        .bind(("applicant", applicant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(row
        .as_ref()
        .is_some_and(|row| row.get("link_hash").and_then(|value| value.as_str()) == Some(hash))
        && !answered(handle, applicant).await?)
}

/// Send one applicant the survey: a link, and the mail where an address is
/// known. One already answered is not asked again.
async fn send_one(
    ctx: &Ctx,
    survey: &OpeningSurvey,
    applicant: &Applicant,
) -> Result<Option<SentSurvey>> {
    company::write_company(ctx.handle(), Some(&applicant.company))?;
    if answered(ctx.handle(), &applicant.id).await? {
        return Ok(None);
    }
    let (secret, kept) = identity::new_link_secret();
    let expires_at = chrono::Utc::now() + Duration::days(LINK_DAYS);
    // The "not answered" check above is a read. The write repeats it, so a
    // retry after an answer has committed does not clear that answer.
    ctx.handle()
        .guarded(
            "LET $open = (SELECT VALUE answered_at
                 FROM type::record('applicant_survey', $applicant));
             IF array::len($open) = 0 OR $open[0] = NONE {
                 UPSERT type::record('applicant_survey', $applicant) SET
                     company = type::record('company', $company),
                     applicant = type::record('applicant', $applicant),
                     survey = type::record('opening_survey', $survey),
                     stage = IF $stage = NONE OR $stage = NULL THEN NONE
                             ELSE type::record('recruitment_stage', $stage) END,
                     link_hash = $hash, sent_at = time::now(),
                     expires_at = <datetime> $expires, sent_to = $email,
                     asked = $asked, pass_asked = $pass,
                     answered_at = NONE, score = NONE, passed = NONE,
                     version = (version ?? 0) + 1;
             };",
        )
        .bind("applicant", applicant.id.clone())
        .bind("company", applicant.company.clone())
        .bind("survey", survey.id.clone())
        .bind("stage", survey.stage.clone())
        .bind("hash", kept.clone())
        .bind("expires", expires_at.to_rfc3339())
        .bind("email", applicant.email.clone())
        .bind("asked", survey.questions.clone())
        .bind("pass", survey.pass_score)
        .run()
        .await?;
    if !claimed(ctx.handle(), &applicant.id, &kept).await? {
        return Ok(None);
    }
    let link = format!("/#survey={secret}");
    if let Some(email) = applicant.email.clone() {
        let _ = outgoing::queue(
            ctx,
            Outgoing {
                kind: "recruitment.survey".into(),
                about: format!("applicant_survey:{}", applicant.id),
                address: email.clone(),
                subject: say("en", "recruitment.mail.survey_subject", &[]),
                body: say("en", "recruitment.mail.survey_body", &[("link", &link)]),
                files: Vec::new(),
                draft: false,
                for_whom: Some(format!("applicant:{}", applicant.id)),
            },
        )
        .await;
    }
    Ok(Some(SentSurvey {
        applicant: applicant.id.clone(),
        name: applicant.name.clone(),
        link,
        secret,
        sent_to: applicant.email.clone(),
    }))
}

/// Send the opening's survey to its applicants who have not answered it.
/// Answers a link for each, and queues the mail where an address is known.
pub async fn send(ctx: &Ctx, input: SurveyOf) -> Result<Vec<SentSurvey>> {
    let survey = of_opening(ctx.handle(), &input.opening).await?;
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    record::id(company ?? type::record('company', 'the')) AS company, name, email
             FROM applicant
             WHERE opening = type::record('job_opening', $opening) AND erased = false
               AND email != NONE {READ_AND}
             ORDER BY name"
        ))
        .bind(("opening", input.opening.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let applicants: Vec<Applicant> = found.take(0).map_err(AppError::from)?;
    let mut sent = Vec::new();
    for applicant in applicants {
        if let Some(one) = send_one(ctx, &survey, &applicant).await? {
            sent.push(one);
        }
    }
    Ok(sent)
}

/// An applicant entering a stage: when the opening's survey is tied to that
/// stage, it is sent now (spec 178, C46).
pub async fn entered(
    ctx: &Ctx,
    opening: &str,
    stage: &str,
    applicant: &str,
) -> Result<Option<SentSurvey>> {
    let Ok(survey) = of_opening(ctx.handle(), opening).await else {
        return Ok(None);
    };
    if survey.stage.as_deref() != Some(stage) {
        return Ok(None);
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    record::id(company ?? type::record('company', 'the')) AS company, name, email
             FROM type::record('applicant', $applicant)
             WHERE erased = false {READ_AND}"
        ))
        .bind(("applicant", applicant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<Applicant> = found.take(0).map_err(AppError::from)?;
    let Some(applicant) = one else {
        return Ok(None);
    };
    send_one(ctx, &survey, &applicant).await
}

/// The survey a link opens, without the answers. A link already answered, or
/// one issued no longer, opens nothing.
pub async fn open(handle: &Handle, token: &str) -> Result<AnsweringSurvey> {
    let token = token.trim().trim_start_matches("/#survey=");
    a_day(token)?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT survey.title AS title,
                    IF asked = NONE THEN survey.questions ELSE asked END AS questions,
                    IF pass_asked = NONE THEN survey.pass_score ELSE pass_asked END AS pass_score
             FROM applicant_survey
             WHERE link_hash = $hash AND answered_at = NONE AND expires_at > time::now()
               {READ_AND} LIMIT 1"
        ))
        .bind(("hash", identity::digest_of(token)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    #[serde(rename_all = "camelCase")]
    struct Link {
        title: String,
        #[serde(default)]
        questions: Vec<SurveyQuestion>,
        pass_score: i64,
    }
    let one: Option<Link> = found.take(0).map_err(AppError::from)?;
    let mut one = one.ok_or_else(|| AppError::not_found("recruitment.no_such_survey_link"))?;
    for question in &mut one.questions {
        question.correct.clear();
        question.points = 0;
    }
    Ok(AnsweringSurvey {
        title: one.title,
        questions: one.questions,
        pass_score: one.pass_score,
    })
}

fn shown(
    question: &SurveyQuestion,
    questions: &[SurveyQuestion],
    answers: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    let after = question.after.trim();
    if after.is_empty() {
        return true;
    }
    let Some(parent) = questions.iter().find(|other| other.id == after) else {
        return false;
    };
    shown(parent, questions, answers)
        && answers.get(after).and_then(|value| value.as_str()) == Some(question.when.trim())
}

#[derive(Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Link {
    id: String,
    applicant: String,
    company: String,
    #[serde(default)]
    questions: Vec<SurveyQuestion>,
    pass_score: i64,
}

/// The survey an unused link opens.
async fn link_of(handle: &Handle, token: &str) -> Result<Link> {
    let token = token.trim().trim_start_matches("/#survey=");
    a_day(token)?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(applicant) AS applicant,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    IF asked = NONE THEN survey.questions ELSE asked END AS questions,
                    IF pass_asked = NONE THEN survey.pass_score ELSE pass_asked END AS pass_score
             FROM applicant_survey
             WHERE link_hash = $hash AND answered_at = NONE AND expires_at > time::now()
               {READ_AND} LIMIT 1"
        ))
        .bind(("hash", identity::digest_of(token)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<Link> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("recruitment.no_such_survey_link"))
}

/// The company of the applicant whose survey a link opens.
pub(crate) async fn company_of(handle: &Handle, token: &str) -> Result<String> {
    Ok(link_of(handle, token).await?.company)
}

/// Answer a survey: the score is kept on the applicant, the answers are not.
pub async fn answer(handle: &Handle, input: SurveyAnswer) -> Result<SurveyResult> {
    let one = link_of(handle, &input.token).await?;
    let questions = one.questions;
    let visible: Vec<&SurveyQuestion> = questions
        .iter()
        .filter(|question| shown(question, &questions, &input.answers))
        .collect();
    if visible
        .iter()
        .any(|question| !input.answers.contains_key(&question.id))
    {
        return Err(AppError::new("recruitment.survey_unfinished").on_field("answers"));
    }
    let score: i64 = visible
        .iter()
        .filter(|question| !question.correct.trim().is_empty())
        .filter(|question| {
            input
                .answers
                .get(&question.id)
                .and_then(|value| value.as_str())
                == Some(question.correct.as_str())
        })
        .map(|question| question.points)
        .sum();
    let pass_score = one.pass_score;
    let passed = score >= pass_score;
    let id = one.id;
    let applicant = one.applicant;
    company::write_company(handle, Some(&one.company))?;
    handle
        .guarded(
            "LET $done = (UPDATE type::record('applicant_survey', $id) SET
                 answered_at = time::now(), score = $score, passed = $passed,
                 version = version + 1
                 WHERE answered_at = NONE RETURN VALUE id);
             IF array::len($done) = 0 {
                 THROW '{\"code\":\"recruitment.survey_answered\",\"field\":\"answers\"}'
             };
             UPDATE type::record('applicant', $applicant) SET
                 survey_score = $score, survey_passed = $passed,
                 survey_answered_at = time::now(), version = version + 1
                 WHERE erased = false;",
        )
        .bind("id", id)
        .bind("applicant", applicant)
        .bind("score", score)
        .bind("passed", passed)
        .run()
        .await?;
    Ok(SurveyResult { score, passed })
}
