//! Staff surveys (spec 129): questions on a scale of one to five, a choice or
//! a text, open between two days, answered once by each person, the results
//! counted without names and shown only when at least five have answered.
//!
//! An answer (`survey_answer`) keeps the survey and what was answered: no
//! account, no moment, an id the database draws at random. That one person
//! answered is a row of its own (`survey_answered`), its id a digest of the
//! survey and the account keyed with the server's secret
//! (`Handle::keyed_digest`), written in the same statement as the answer:
//! a second answer meets it and is refused, and nobody holding the database
//! can try every account to see whose it is, nor tell which answer is whose.
//! The answer is sent as `feedback.answer_unnamed`, so the door and the chain
//! keep nothing of who sent it either (`suggestions.rs`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};

use crate::model::{
    Answering, Count, NewSurvey, Question, QuestionResult, Slot, Survey, SurveyRow, TextAnswer,
};

/// Results are shown only when at least this many have answered.
pub const AT_LEAST: i64 = 5;

/// The most questions a survey has: as many as its screen has boxes for.
pub const MOST_QUESTIONS: usize = 12;

/// The most answers one survey's results read.
const MOST_ANSWERS: usize = 20_000;

static ANSWER_CAP: AtomicUsize = AtomicUsize::new(MOST_ANSWERS);

/// How many answers one survey's results read. A test passes `Some` to show a
/// cut without twenty thousand rows, and `None` to put the limit back.
pub fn answers_limit_for_test(limit: Option<usize>) {
    ANSWER_CAP.store(limit.unwrap_or(MOST_ANSWERS).max(1), Ordering::SeqCst);
}

fn answer_cap() -> usize {
    ANSWER_CAP.load(Ordering::SeqCst)
}

const STALE: &str = "{\"code\":\"feedback.stale\",\"field\":\"version\"}";

const FIELDS: &str = "record::id(id) AS id, title, questions, opens_on, closes_on, \
     fn::named(created_by) AS created_by_email, \
     { LET $survey = $this.id; \
         count((SELECT VALUE id FROM survey_answer WHERE survey = $survey)) } AS answers, version";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "feedback.admin")
}

fn standing(row: &SurveyRow, today: &str) -> &'static str {
    if row.opens_on.as_str() > today {
        "coming"
    } else if row.closes_on.as_str() < today {
        "closed"
    } else {
        "open"
    }
}

/// The digest that says one account answered one survey.
fn answered_key(handle: &Handle, survey: &str, account: &str) -> String {
    handle.keyed_digest("feedback.answered", &format!("{survey}\0{account}"))
}

async fn has_answered(handle: &Handle, survey: &str, account: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query("RETURN record::exists(type::record('survey_answered', $key))")
        .bind(("key", answered_key(handle, survey, account)))
        .await
        .map_err(AppError::from)?;
    let there: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(there.unwrap_or(false))
}

async fn row(handle: &Handle, id: &str) -> Result<SurveyRow> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('survey', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<SurveyRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("feedback.no_such_survey").with("id", id))
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Given {
    answers: serde_json::Value,
}

/// Each question's results, from every answer: worked out when read.
async fn results(handle: &Handle, row: &SurveyRow) -> Result<Vec<QuestionResult>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT answers FROM survey_answer WHERE survey = type::record('survey', $id)
                 ORDER BY id LIMIT $most",
        )
        .bind(("id", row.id.clone()))
        .bind(("most", answer_cap() as i64))
        .await
        .map_err(AppError::from)?;
    let given: Vec<Given> = found.take(0).map_err(AppError::from)?;
    // A mean of the rows that fit in the cap is not the survey's mean.
    let cut = row.answers > given.len() as i64;
    let mut out = Vec::with_capacity(row.questions.len());
    for question in &row.questions {
        let answered: Vec<&serde_json::Value> = given
            .iter()
            .filter_map(|one| one.answers.get(&question.id))
            .filter(|value| !value.is_null())
            .collect();
        let mut result = QuestionResult {
            id: question.id.clone(),
            text: question.text.clone(),
            kind: question.kind.clone(),
            answered: answered.len() as i64,
            mean: None,
            counts: Vec::new(),
            spread: String::new(),
            texts: Vec::new(),
        };
        match question.kind.as_str() {
            "scale" => {
                let mut by_step: BTreeMap<i64, i64> = (1..=5).map(|step| (step, 0)).collect();
                let mut sum = 0i64;
                let mut many = 0i64;
                for value in &answered {
                    if let Some(step) = value.as_i64().filter(|step| (1..=5).contains(step)) {
                        *by_step.entry(step).or_default() += 1;
                        sum += step;
                        many += 1;
                    }
                }
                if many > 0 && !cut {
                    result.mean = Some(
                        xlarge_platform::money::Rounding::HalfUp
                            .apply(Decimal::from(sum) / Decimal::from(many), 2),
                    );
                }
                result.counts = by_step
                    .into_iter()
                    .map(|(step, value)| Count {
                        label: step.to_string(),
                        value,
                    })
                    .collect();
            }
            "choice" => {
                result.counts = question
                    .options
                    .iter()
                    .map(|option| Count {
                        label: option.clone(),
                        value: answered
                            .iter()
                            .filter(|value| value.as_str() == Some(option.as_str()))
                            .count() as i64,
                    })
                    .collect();
            }
            _ => {
                result.texts = answered
                    .iter()
                    .filter_map(|value| value.as_str())
                    .map(str::to_string)
                    .collect();
                result.texts.sort();
            }
        }
        result.spread = result
            .counts
            .iter()
            .map(|count| format!("{}: {}", count.label, count.value))
            .collect::<Vec<_>>()
            .join(" \u{b7} ");
        out.push(result);
    }
    Ok(out)
}

fn slots(questions: &[Question]) -> Vec<Slot> {
    questions
        .iter()
        .take(MOST_QUESTIONS)
        .map(|question| Slot {
            id: question.id.clone(),
            text: question.text.clone(),
            picks: question.kind != "text",
            writes: question.kind == "text",
            options: if question.kind == "scale" {
                (1..=5).map(|step| step.to_string()).collect()
            } else {
                question.options.clone()
            },
        })
        .collect()
}

async fn shown(ctx: &Ctx, row: SurveyRow) -> Result<Survey> {
    let handle = ctx.handle();
    let answered = has_answered(handle, &row.id, ctx.actor()).await?;
    let standing = standing(&row, &today(ctx));
    let results_shown = is_admin(ctx) && row.answers >= AT_LEAST;
    let results = if results_shown {
        results(handle, &row).await?
    } else {
        Vec::new()
    };
    let texts = results
        .iter()
        .flat_map(|result| {
            result.texts.iter().map(|text| TextAnswer {
                question: result.text.clone(),
                text: text.clone(),
            })
        })
        .collect();
    let may_answer = standing == "open" && !answered;
    Ok(Survey {
        standing: standing.into(),
        answered,
        may_answer,
        may_close: is_admin(ctx) && standing != "closed",
        results_shown,
        results,
        texts,
        slots: if may_answer {
            slots(&row.questions)
        } else {
            Vec::new()
        },
        row,
    })
}

/// The surveys: an admin's every one, anybody else's those open today.
pub async fn list(ctx: &Ctx, page: Page) -> Result<Listing<Survey>> {
    let admin = is_admin(ctx);
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        Source {
            table: "survey",
            fields: FIELDS,
            order_by: "opens_on",
            sort_key: SortKey::Text,
            newest_first: true,
            filter: &["$admin OR (opens_on <= $today AND closes_on >= $today)"],
        },
        &page,
        vec![("admin", admin.into()), ("today", today(ctx).into())],
        |row: &SurveyRow| Cursor::at(row.opens_on.clone(), row.id.clone()),
    )
    .await?;
    let mut out = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        // The list counts and never reads the answers.
        let answered = has_answered(ctx.handle(), &row.id, ctx.actor()).await?;
        let standing = standing(&row, &today(ctx));
        out.push(Survey {
            standing: standing.into(),
            answered,
            may_answer: standing == "open" && !answered,
            may_close: admin && standing != "closed",
            results_shown: false,
            results: Vec::new(),
            texts: Vec::new(),
            slots: Vec::new(),
            row,
        });
    }
    Ok(Listing {
        rows: out,
        next_cursor: listing.next_cursor,
    })
}

/// One survey: its results when an admin asks and five have answered.
pub async fn get(ctx: &Ctx, id: &str) -> Result<Survey> {
    let row = row(ctx.handle(), id).await?;
    if !is_admin(ctx) && standing(&row, &today(ctx)) != "open" {
        return Err(AppError::not_found("feedback.no_such_survey").with("id", id));
    }
    shown(ctx, row).await
}

fn a_day(text: &str, field: &str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("feedback.bad_day").on_field(field))
}

/// A question's kind as a line names it, in the product's three languages.
fn kind_named(word: &str) -> Option<&'static str> {
    // turkish-on-purpose: the kind words a Turkish line is written with.
    match word.trim().to_lowercase().as_str() {
        "scale" | "ölçek" | "olcek" | "skala" => Some("scale"),
        "choice" | "seçim" | "secim" | "seçmeli" | "auswahl" => Some("choice"),
        "text" | "metin" | "yazı" | "freitext" => Some("text"),
        _ => None,
    }
}

/// The questions, one a line: `scale: ...`, `choice: ... | one | two`,
/// `text: ...` (or the same words in Turkish or German); a line with no kind
/// is a scale.
pub fn questions_of(text: &str) -> Result<Vec<Question>> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (kind, rest) = match line.split_once(':') {
            Some((kind, rest)) if kind_named(kind).is_some() => {
                (kind_named(kind).unwrap_or("scale").to_string(), rest.trim())
            }
            _ => ("scale".to_string(), line),
        };
        let mut parts = rest.split('|').map(str::trim);
        let question = parts.next().unwrap_or("").to_string();
        let options: Vec<String> = parts
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        if question.is_empty() || question.chars().count() > 500 {
            return Err(AppError::new("feedback.bad_question")
                .on_field("questions")
                .with("line", line));
        }
        if kind == "choice" && (options.len() < 2 || options.len() > crate::open::MOST_OPTIONS) {
            return Err(AppError::new("feedback.choice_needs_options")
                .on_field("questions")
                .with("line", line));
        }
        if kind == "choice"
            && options
                .iter()
                .any(|option| option.chars().count() > crate::open::OPTION_LETTERS)
        {
            return Err(AppError::new("feedback.bad_question")
                .on_field("questions")
                .with("line", line));
        }
        out.push(Question {
            id: format!("q{}", out.len() + 1),
            kind,
            text: question,
            options,
        });
    }
    if out.is_empty() || out.len() > MOST_QUESTIONS {
        return Err(AppError::new("feedback.no_questions").on_field("questions"));
    }
    Ok(out)
}

/// A new survey: its questions, open from a day until a day.
pub async fn create(ctx: &Ctx, input: NewSurvey) -> Result<Survey> {
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("feedback.say_it").on_field("title"));
    }
    let questions = questions_of(&input.questions)?;
    let opens = a_day(&input.opens_on, "opensOn")?;
    let closes = a_day(&input.closes_on, "closesOn")?;
    if closes < opens {
        return Err(AppError::new("feedback.closes_before_it_opens").on_field("closesOn"));
    }
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('survey', $id) SET title = $title, questions = $questions,
                 opens_on = $opens, closes_on = $closes,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("title", title)
        .bind("questions", &questions)
        .bind("opens", opens)
        .bind("closes", closes)
        .bind("me", ctx.actor())
        .run()
        .await?;
    get(ctx, &id).await
}

/// Closed now, at the version read: its last day yesterday, so answered no
/// more, and a coming one never opens. Its answers are kept.
pub async fn close(ctx: &Ctx, id: &str, version: i64) -> Result<Survey> {
    let was = row(ctx.handle(), id).await?;
    let yesterday = (ctx.today().date - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    ctx.handle()
        .guarded(format!(
            "LET $closed = (UPDATE type::record('survey', $id) SET
                 closes_on = IF closes_on > $yesterday THEN $yesterday ELSE closes_on END,
                 opens_on = IF opens_on > $yesterday THEN $yesterday ELSE opens_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($closed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", version)
        .bind("yesterday", yesterday)
        .run()
        .await?;
    get(ctx, &was.id).await
}

/// Each answer checked against its question: a scale's a whole number one to
/// five, a choice's one of its options, a text's at most 2000 letters; a
/// question left out is left unanswered, an answer to no question refused.
fn checked(
    questions: &[Question],
    given: &serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let mut out = serde_json::Map::new();
    for (key, value) in given {
        let question = questions
            .iter()
            .find(|question| question.id == *key)
            .ok_or_else(|| {
                AppError::new("feedback.no_such_question")
                    .on_field("answers")
                    .with("question", key)
            })?;
        if value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()) {
            continue;
        }
        // A scale's step as a number, or as the text a form's box sends.
        let value = &match (question.kind.as_str(), value.as_str()) {
            ("scale", Some(text)) => text
                .trim()
                .parse::<i64>()
                .map_or_else(|_| value.clone(), serde_json::Value::from),
            _ => value.clone(),
        };
        let fits = match question.kind.as_str() {
            "scale" => value.as_i64().is_some_and(|step| (1..=5).contains(&step)),
            "choice" => value
                .as_str()
                .is_some_and(|picked| question.options.iter().any(|option| option == picked)),
            _ => value
                .as_str()
                .is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 2000),
        };
        if !fits {
            return Err(AppError::new("feedback.bad_answer")
                .on_field("answers")
                .with("question", key));
        }
        let value = match value.as_str() {
            Some(text) if question.kind == "text" => {
                serde_json::Value::String(text.trim().to_string())
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), value);
    }
    if out.is_empty() {
        return Err(AppError::new("feedback.nothing_answered").on_field("answers"));
    }
    Ok(out)
}

/// An answer, without a name, once by each person and while it is open:
/// that this person answered and what was answered are two rows written in
/// one statement and linked by nothing.
pub async fn answer(ctx: &Ctx, input: Answering) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let survey = row(handle, &input.id).await?;
    if standing(&survey, &today(ctx)) != "open" {
        return Err(AppError::new("feedback.not_open").on_field("id"));
    }
    // The answers as an object, or as the form's boxes `q1`, `q2` beside
    // whatever else it carries.
    let given = input.answers.unwrap_or_else(|| {
        input
            .given
            .into_iter()
            .filter(|(key, _)| {
                key.strip_prefix('q').is_some_and(|rest| {
                    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                })
            })
            .collect()
    });
    let answers = checked(&survey.questions, &given)?;
    handle
        .guarded(
            "IF record::exists(type::record('survey_answered', $key)) {
                 THROW '{\"code\":\"feedback.answered\"}'
             };
             LET $open = (SELECT VALUE id FROM type::record('survey', $survey)
                 WHERE opens_on <= $today AND closes_on >= $today);
             IF array::len($open) = 0 { THROW '{\"code\":\"feedback.not_open\",\"field\":\"id\"}' };
             CREATE type::record('survey_answered', $key) SET survey = type::record('survey', $survey);
             CREATE survey_answer SET survey = type::record('survey', $survey), answers = $answers;",
        )
        .bind("key", answered_key(handle, &survey.id, ctx.actor()))
        .bind("survey", &survey.id)
        .bind("today", today(ctx))
        .bind("answers", serde_json::Value::Object(answers))
        .run()
        .await?;
    Ok(serde_json::json!({ "received": true }))
}
