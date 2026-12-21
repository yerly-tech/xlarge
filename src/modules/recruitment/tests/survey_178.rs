//! A survey on a job opening, sent to an applicant, its score kept on them
//! (spec 178, C46/B38).

use serde_json::json;
use xlarge_module_recruitment::model::{
    At, NewApplicant, NewOpening, NewOpeningSurvey, SurveyAnswer, SurveyOf, SurveyQuestion,
};
use xlarge_module_recruitment::{hiring, survey};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["recruitment", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_employees::seed(&handle).await?;
    xlarge_module_recruitment::migrate(&handle).await?;
    xlarge_module_recruitment::seed(&handle).await?;
    Ok(handle)
}

async fn manager(db: &Db, handle: &Handle) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: "mia@example.com".into(),
            name: "Mia".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, "mia@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn question(id: &str, text: &str, kind: &str, correct: &str, points: i64) -> SurveyQuestion {
    SurveyQuestion {
        id: id.into(),
        text: text.into(),
        kind: kind.into(),
        options: if kind == "choice" {
            vec!["yes".into(), "no".into()]
        } else {
            Vec::new()
        },
        after: String::new(),
        when: String::new(),
        points,
        correct: correct.into(),
    }
}

async fn refused<T>(outcome: Result<T>) -> AppError {
    match outcome {
        Ok(_) => panic!("it went through"),
        Err(err) => err,
    }
}

#[tokio::test]
async fn an_opening_s_survey_is_sent_and_its_score_stays_on_the_applicant() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let applicant = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Ada".into(),
            email: Some("ada@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;

    let written = survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(10),
            stage: None,
            questions: vec![
                question("q1", "Can you start now?", "choice", "yes", 10),
                SurveyQuestion {
                    id: "q2".into(),
                    text: "Why?".into(),
                    kind: "text".into(),
                    options: Vec::new(),
                    after: "q1".into(),
                    when: "yes".into(),
                    points: 5,
                    correct: "because".into(),
                },
            ],
        },
    )
    .await?;
    assert_eq!(written.pass_score, 10);

    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(sent.len(), 1, "the one applicant with an address");
    assert_eq!(sent[0].sent_to.as_deref(), Some("ada@example.com"));

    let shown = survey::open(&handle, &sent[0].secret).await?;
    assert_eq!(shown.questions.len(), 2);
    assert!(
        shown
            .questions
            .iter()
            .all(|question| question.correct.is_empty()),
        "the answers never leave the workshop"
    );

    let result = survey::answer(
        &handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: json!({ "q1": "yes", "q2": "because" })
                .as_object()
                .expect("answers")
                .clone(),
        },
    )
    .await?;
    assert_eq!(result.score, 15);
    assert!(result.passed);

    let kept = hiring::applicant_row(&handle, &applicant.row.id).await?;
    assert_eq!(kept.survey_score, Some(15));
    assert_eq!(kept.survey_passed, Some(true));
    assert!(kept.survey_answered_at.is_some());

    // Answered once: the same link opens nothing again.
    assert_eq!(
        refused(survey::open(&handle, &sent[0].secret).await)
            .await
            .code,
        "recruitment.no_such_survey_link"
    );

    // A later send must not clear the score the answer just stored.
    let again = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert!(
        again.is_empty(),
        "an answered applicant is not sent a new link"
    );
    let kept = hiring::applicant_row(&handle, &applicant.row.id).await?;
    assert_eq!(kept.survey_score, Some(15));
    assert!(kept.survey_answered_at.is_some());
    let mut stored = handle
        .conn()
        .query("SELECT score, answered_at FROM type::record('applicant_survey', $applicant)")
        .bind(("applicant", applicant.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let stored: Option<serde_json::Value> = stored.take(0).map_err(AppError::from)?;
    let stored = stored.expect("the survey row");
    assert_eq!(stored["score"], json!(15));
    assert!(!stored["answered_at"].is_null());
    Ok(())
}

/// A send that has already seen "not answered" must not clear an answer that
/// lands before its write. The write itself refuses a row that is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_send_overlapping_an_answer_keeps_the_score() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let applicant = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Ada".into(),
            email: Some("ada@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;
    survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(10),
            stage: None,
            questions: vec![question("q1", "Can you start now?", "choice", "yes", 10)],
        },
    )
    .await?;
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    let secret = sent[0].secret.clone();
    let answers = json!({ "q1": "yes" }).as_object().expect("answers").clone();
    let mut work = Vec::new();
    for _ in 0..24 {
        let mia = mia.clone();
        let opening_id = opening.row.id.clone();
        work.push(tokio::spawn(async move {
            survey::send(
                &mia,
                SurveyOf {
                    opening: opening_id,
                },
            )
            .await
        }));
    }
    let handle_for_answer = handle.clone();
    let answering = tokio::spawn(async move {
        survey::answer(
            &handle_for_answer,
            SurveyAnswer {
                token: secret,
                answers,
            },
        )
        .await
    });
    let answered = answering.await.expect("the task ran");
    for task in work {
        task.await.expect("the task ran")?;
    }
    if answered.is_ok() {
        let kept = hiring::applicant_row(&handle, &applicant.row.id).await?;
        assert_eq!(kept.survey_score, Some(10));
        assert!(kept.survey_answered_at.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn a_hidden_question_is_not_asked_and_scores_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let first = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Ada".into(),
            email: Some("ada@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;

    // Ada can start now, and then a second question waits for that answer.
    // When she cannot, a third one waits instead; the one not shown is never
    // asked and scores nothing.
    survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(7),
            stage: None,
            questions: vec![
                question("q1", "Can you start now?", "choice", "yes", 10),
                SurveyQuestion {
                    id: "q2".into(),
                    text: "Why can you start now?".into(),
                    kind: "text".into(),
                    options: Vec::new(),
                    after: "q1".into(),
                    when: "yes".into(),
                    points: 5,
                    correct: "because".into(),
                },
                SurveyQuestion {
                    id: "q3".into(),
                    text: "When can you start?".into(),
                    kind: "text".into(),
                    options: Vec::new(),
                    after: "q1".into(),
                    when: "no".into(),
                    points: 7,
                    correct: "next month".into(),
                },
            ],
        },
    )
    .await?;
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(sent.len(), 1);
    let result = survey::answer(
        &handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: json!({ "q1": "no", "q3": "next month" })
                .as_object()
                .expect("answers")
                .clone(),
        },
    )
    .await?;
    assert_eq!(result.score, 7, "the hidden question scored nothing");
    assert!(result.passed);

    // A visible question left unanswered is refused, and the link stays open.
    let second = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Bea".into(),
            email: Some("bea@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;
    assert_ne!(second.row.id, first.row.id);
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(sent.len(), 1, "the one who answered is not asked again");
    assert_eq!(
        refused(
            survey::answer(
                &handle,
                SurveyAnswer {
                    token: sent[0].secret.clone(),
                    answers: json!({ "q1": "yes" }).as_object().expect("answers").clone(),
                },
            )
            .await
        )
        .await
        .code,
        "recruitment.survey_unfinished"
    );
    Ok(())
}

#[tokio::test]
async fn entering_the_interview_stage_sends_its_survey_and_the_card_names_the_stage() -> Result<()>
{
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let applicant = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Ada".into(),
            email: Some("ada@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;

    // The survey belongs to the interview stage.
    let written = survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(10),
            stage: Some("interview".into()),
            questions: vec![question("q1", "Can you start now?", "choice", "yes", 10)],
        },
    )
    .await?;
    assert_eq!(written.stage.as_deref(), Some("interview"));

    // Entering screening sends nothing: the survey waits for the interview.
    let moved = hiring::advance(
        &mia,
        At {
            id: applicant.row.id.clone(),
            version: applicant.row.version,
        },
    )
    .await?;
    assert_eq!(moved.row.stage, "screening");
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM applicant_survey WHERE applicant = type::record('applicant', $id)")
        .bind(("id", applicant.row.id.clone()))
        .await?;
    let links: Vec<String> = found.take(0)?;
    assert!(links.is_empty(), "no survey before the stage it belongs to");

    // Entering the interview sends it, tied to that stage.
    let moved = hiring::advance(
        &mia,
        At {
            id: applicant.row.id.clone(),
            version: moved.row.version,
        },
    )
    .await?;
    assert_eq!(moved.row.stage, "interview");
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(stage) AS stage FROM applicant_survey
             WHERE applicant = type::record('applicant', $id) ORDER BY id LIMIT 1",
        )
        .bind(("id", applicant.row.id.clone()))
        .await?;
    let links: Vec<serde_json::Value> = found.take(0)?;
    assert_eq!(links.len(), 1, "the stage sent the survey");
    assert_eq!(links[0]["stage"], "interview");

    // Answering scores it, and the card shows the score beside its stage.
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(sent.len(), 1);
    let result = survey::answer(
        &handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: json!({ "q1": "yes" }).as_object().expect("answers").clone(),
        },
    )
    .await?;
    assert_eq!(result.score, 10);
    let card = hiring::applicant(&mia, &applicant.row.id).await?;
    assert_eq!(card.row.survey_score, Some(10));
    assert_eq!(card.row.survey_stage.as_deref(), Some("interview"));
    assert_eq!(card.row.survey_stage_label, "recruitment.stage.interview");
    Ok(())
}

/// `recruitment.read` may see the questions. It may not see which answer scores.
/// The editor's write still returns the key it just stored.
#[tokio::test]
async fn a_reader_is_not_shown_the_answer_key() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_recruitment::actions::definitions())?;
    let written = registry
        .call(
            &mia,
            "recruitment.set_survey",
            json!({
                "opening": opening.row.id,
                "title": "A few questions",
                "passScore": 10,
                "questions": [{
                    "id": "q1",
                    "text": "Can you start now?",
                    "kind": "choice",
                    "options": ["yes", "no"],
                    "points": 10,
                    "correct": "yes"
                }]
            }),
        )
        .await?;
    assert_eq!(written["questions"][0]["correct"], json!("yes"));
    let shown = registry
        .call(
            &mia,
            "recruitment.opening_survey",
            json!({ "opening": opening.row.id }),
        )
        .await?;
    assert_eq!(shown["questions"][0]["text"], json!("Can you start now?"));
    assert_eq!(shown["questions"][0]["correct"], json!(""));
    Ok(())
}

/// A link is scored from the questions it was sent with. An edit of the
/// opening's survey after the mail went out does not change the score.
#[tokio::test]
async fn an_answer_is_scored_from_the_questions_the_link_was_sent_with() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let applicant = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Ada".into(),
            email: Some("ada@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;
    survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(10),
            stage: None,
            questions: vec![question("q1", "Can you start now?", "choice", "yes", 10)],
        },
    )
    .await?;
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(sent[0].applicant, applicant.row.id);
    survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(10),
            stage: None,
            questions: vec![question("q1", "Can you start later?", "choice", "no", 10)],
        },
    )
    .await?;
    let shown = survey::open(&handle, &sent[0].secret).await?;
    assert_eq!(shown.questions[0].text, "Can you start now?");
    let result = survey::answer(
        &handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: json!({ "q1": "yes" }).as_object().expect("answers").clone(),
        },
    )
    .await?;
    assert_eq!(result.score, 10);
    assert!(result.passed);
    Ok(())
}
