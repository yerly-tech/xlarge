//! Erasing a recruitment applicant, and keeping a request inside the caller
//! companies.

use super::*;

/// Recruitment erasure clears the applicant's survey response, reply bodies
/// and files through the request door. Rows stay for anonymous counts, a repeat
/// is refused, and a takeout from before the request comes back erased.
#[tokio::test]
async fn recruitment_erasure_covers_replies_answers_files_and_a_restored_takeout() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let opening = call(
        &fixture,
        &owner,
        "recruitment.create_opening",
        serde_json::json!({ "title": "Technician", "sought": 1 }),
    )
    .await;
    let opening_id = opening["id"].as_str().expect("an opening").to_string();
    call(
        &fixture,
        &owner,
        "recruitment.set_survey",
        serde_json::json!({
            "opening": opening_id,
            "title": "A few questions",
            "passScore": 5,
            "questions": [{
                "id": "q1", "text": "Can you start now?", "kind": "choice",
                "options": ["yes", "no"], "after": "", "when": "",
                "points": 5, "correct": "yes"
            }]
        }),
    )
    .await;
    let applicant = call(
        &fixture,
        &owner,
        "recruitment.add_applicant",
        serde_json::json!({
            "opening": opening_id,
            "name": "Ada Lovelace",
            "email": "ada@example.com"
        }),
    )
    .await;
    let id = applicant["id"].as_str().expect("an applicant").to_string();
    let sent = call(
        &fixture,
        &owner,
        "recruitment.send_survey",
        serde_json::json!({ "opening": opening_id }),
    )
    .await;
    let secret = sent["rows"][0]["secret"].as_str().expect("a survey link");
    let answered = call(
        &fixture,
        &owner,
        "recruitment.survey_answer",
        serde_json::json!({ "token": secret, "answers": { "q1": "yes" } }),
    )
    .await;
    assert_eq!(answered["score"], 5);
    call(
        &fixture,
        &owner,
        "recruitment.reply",
        serde_json::json!({ "id": id, "body": "Private reply" }),
    )
    .await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let file = files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        NewAttachment {
            name: "cv.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF private CV".to_vec(),
            about: Some(format!("applicant:{id}")),
            retention: Retention::Ordinary,
        },
    )
    .await
    .expect("a CV");
    let takeout = tenant::export(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a takeout");

    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;

    let erased = call(
        &fixture,
        &owner,
        "recruitment.applicant",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(erased["name"], "Erased #1");
    for field in ["surveyScore", "surveyPassed", "surveyAnsweredAt"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_eq!(erased["replies"].as_array().expect("replies").len(), 1);
    assert!(erased["replies"][0]["body"].is_null(), "{erased}");
    let mails = everything(&fixture, "mail").await;
    let mail_rows: Vec<serde_json::Value> = serde_json::from_str(&mails).expect("mails");
    let about = format!("applicant:{id}");
    let ours: Vec<_> = mail_rows
        .iter()
        .filter(|mail| mail["for_whom"].as_str() == Some(about.as_str()))
        .collect();
    assert_eq!(ours.len(), 2, "the reply and the survey mail: {mails}");
    for mail in ours {
        assert_eq!(mail["body"], "", "the outbox still holds the words: {mail}");
        assert!(
            mail["address"].is_null(),
            "the outbox still holds the address: {mail}"
        );
    }
    let surveys = everything(&fixture, "applicant_survey").await;
    let survey_rows: Vec<serde_json::Value> = serde_json::from_str(&surveys).expect("surveys");
    assert_eq!(survey_rows.len(), 1, "the anonymous survey count survives");
    for field in ["sent_to", "answered_at", "score", "passed"] {
        assert!(survey_rows[0][field].is_null(), "{field}: {surveys}");
    }
    assert_eq!(survey_rows[0]["link_hash"], "Erased #1");
    assert!(fixture.files.get(&file.key).await.is_err());
    assert!(files::get(&handle, &file.id).await.is_err());
    let (_, code) = refused(
        &fixture,
        &owner,
        "recruitment.survey_open",
        serde_json::json!({ "token": secret }),
    )
    .await;
    assert_eq!(code, "recruitment.no_such_survey_link");
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.already_erased");

    let (restored, _) = crate::restore(
        &fixture.db,
        &fixture.files,
        "acme_back",
        "Acme (back)",
        &takeout,
        "a test",
    )
    .await
    .expect("a restore");
    assert_eq!(restored.state, "active");
    let back = fixture
        .db
        .tenant(&xlarge_platform::db::TenantId::parse("acme_back").expect("a key"))
        .await
        .expect("a handle");
    let mut response = back
        .conn()
        .query(
            "SELECT survey_score, survey_passed, survey_answered_at
                 FROM ONLY type::record('applicant', $id);
             SELECT sent_to, link_hash, answered_at, score, passed
                 FROM ONLY type::record('applicant_survey', $id);
             SELECT VALUE body FROM applicant_reply
                 WHERE applicant = type::record('applicant', $id);
             SELECT VALUE key FROM attachment;",
        )
        .bind(("id", id.clone()))
        .await
        .expect("a read");
    let restored_applicant: Option<serde_json::Value> = response.take(0).expect("the applicant");
    for field in ["survey_score", "survey_passed", "survey_answered_at"] {
        assert!(
            restored_applicant
                .as_ref()
                .expect("the applicant came back")[field]
                .is_null(),
            "{field}: {restored_applicant:?}"
        );
    }
    let restored_survey: Option<serde_json::Value> = response.take(1).expect("the survey");
    let restored_survey = restored_survey.expect("the survey came back");
    for field in ["sent_to", "answered_at", "score", "passed"] {
        assert!(
            restored_survey[field].is_null(),
            "{field}: {restored_survey}"
        );
    }
    assert_eq!(restored_survey["link_hash"], "Erased #1");
    let bodies: Vec<Option<String>> = response.take(2).expect("the replies");
    assert_eq!(bodies, vec![None], "the restored reply has no body");
    let keys: Vec<String> = response.take(3).expect("the files");
    assert!(keys.is_empty(), "the restored CV came back: {keys:?}");
}

/// A company-scoped caller cannot ask to erase an applicant only another
/// company can see, even when they know the record id.
#[tokio::test]
async fn recruitment_erasure_request_stays_inside_the_callers_companies() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let other_owner = fixture.joins_as("the-owner@example.com", Role::Owner).await;
    call(
        &fixture,
        &owner,
        "identity.add_company",
        serde_json::json!({ "id": "north", "name": "North" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "shell.set_company",
        serde_json::json!({ "company": "north" }),
    )
    .await;
    let north = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .expect("the north company context");
    xlarge_module_recruitment::hiring::sow(north.handle())
        .await
        .expect("north recruitment stages");
    let opening = call(
        &fixture,
        &owner,
        "recruitment.create_opening",
        serde_json::json!({ "title": "North technician", "sought": 1 }),
    )
    .await;
    let applicant = call(
        &fixture,
        &owner,
        "recruitment.add_applicant",
        serde_json::json!({
            "opening": opening["id"], "name": "North Applicant"
        }),
    )
    .await;
    let id = applicant["id"].as_str().expect("an applicant").to_string();
    call(
        &fixture,
        &owner,
        "shell.set_company",
        serde_json::json!({ "company": "the" }),
    )
    .await;

    let (status, code) = refused(
        &fixture,
        &other_owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(code, "erasure.no_such_record");
    call(
        &fixture,
        &owner,
        "shell.set_company",
        serde_json::json!({ "company": "north" }),
    )
    .await;
    let kept = call(
        &fixture,
        &owner,
        "recruitment.applicant",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(kept["name"], "North Applicant");
}
