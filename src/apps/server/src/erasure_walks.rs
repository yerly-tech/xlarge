//! Erasure through the product's own doors (spec 030): a person asked to be
//! forgotten, an owner asks, a second person decides, and the modules that
//! hold that person are what change.
#![cfg(test)]

use xlarge_platform::context::Ctx;
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::identity::Role;
use xlarge_platform::tenant;

use crate::walk_helpers::{Fixture, ready};

/// An action as this person, which has to succeed.
async fn call(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> serde_json::Value {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// An action as this person, which has to be refused: the status and the code.
async fn refused(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> (u16, String) {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_ne!(status, 200, "{action} was let through: {answer}");
    (
        status,
        answer["code"].as_str().unwrap_or_default().to_string(),
    )
}

/// The step of the one erasure request waiting for this person.
async fn waiting_step(fixture: &Fixture, token: &str) -> String {
    let inbox = call(fixture, token, "approvals.inbox", serde_json::json!({})).await;
    let rows: Vec<&serde_json::Value> = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .collect();
    assert_eq!(rows.len(), 1, "one erasure waiting: {inbox}");
    rows[0]["id"].as_str().expect("a step").to_string()
}

/// A person who is a customer: a sole trader, whose tax number is their
/// national identity number.
async fn a_person_as_a_customer(fixture: &Fixture, owner: &str) -> serde_json::Value {
    call(
        fixture,
        owner,
        "partners.create",
        serde_json::json!({
            "name": "Ayse Yilmaz", "kind": "customer", "taxNumber": "10000000146",
            "email": "ayse@example.com", "phone": "0532 000 00 00",
            "address": "Gul Sokak 3", "city": "Ankara"
        }),
    )
    .await
}

/// Everything the workspace holds, as text, so a test can say a value is
/// nowhere in it: the rows of every table, the chain's among them.
async fn everything(fixture: &Fixture, table: &str) -> String {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT * FROM type::table($table)")
        .bind(("table", table.to_string()))
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    serde_json::to_string(&rows).expect("text")
}

/// Erasing a partner clears their personal fields, the address their
/// invoice was mailed to with them, and their ordinary files; their issued
/// invoice keeps the copy it made, a regulated file stays, the chain's rows
/// stay and still verify, and the log names the fields and never a value. A
/// copy of the entry is kept outside the workspace.
#[tokio::test]
async fn erasing_a_partner_clears_their_fields_and_files_and_keeps_what_the_law_keeps() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    // An invoice issued to them, which keeps its copy of who they were.
    let invoice = call(
        &fixture,
        &owner,
        "invoice.create",
        serde_json::json!({ "partner": id }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "invoice.add_line",
        serde_json::json!({ "id": invoice["id"], "description": "Analysis", "qty": "1",
                            "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await;
    let now = call(
        &fixture,
        &owner,
        "invoice.invoice",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "invoice.issue",
        serde_json::json!({ "id": invoice["id"], "version": now["version"] }),
    )
    .await;
    // Two files: an ordinary one, and a report kept by law.
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let attach = |retention| NewAttachment {
        name: "kimlik.pdf",
        content_type: "application/pdf",
        bytes: b"%PDF ayse".to_vec(),
        about: Some(format!("partner:{id}")),
        retention,
    };
    let ordinary = files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        attach(Retention::Ordinary),
    )
    .await
    .expect("a file");
    let regulated = files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        attach(Retention::Regulated),
    )
    .await
    .expect("a file");
    // The invoice mailed to them (spec 178): the address it went to is
    // kept beside it, and the mail waits in the outbox.
    let sent = call(
        &fixture,
        &owner,
        "invoice.send",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    assert_eq!(sent["address"], "ayse@example.com", "{sent}");
    let mailed = sent["mail"].as_str().expect("a mail").to_string();
    let chain_before = everything(&fixture, "audit").await;

    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "partner");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let erased = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(erased["name"], "Erased #1", "{erased}");
    for field in ["email", "phone", "address", "city", "taxNumber"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_eq!(erased["code"], partner["code"], "the code is not theirs");

    let issued = call(
        &fixture,
        &owner,
        "invoice.invoice",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    assert_eq!(issued["customerName"], "Ayse Yilmaz", "{issued}");

    // Where their invoice went, and the address of the mail sent them.
    let marks = everything(&fixture, "invoice_sent").await;
    assert!(
        !marks.contains("ayse@example.com"),
        "the invoice's mark keeps the address: {marks}"
    );
    assert!(marks.contains(&mailed), "the mark itself went: {marks}");
    let mail = xlarge_platform::outgoing::get(&handle, &mailed)
        .await
        .expect("the mail stays, for the counts");
    assert_eq!(mail.address, None, "{mail:?}");

    // The chain is never rewritten: every row it had is still there, and it
    // still verifies.
    let chain_after = everything(&fixture, "audit").await;
    let before: Vec<serde_json::Value> = serde_json::from_str(&chain_before).expect("rows");
    for row in &before {
        assert!(
            chain_after.contains(row["hash"].as_str().expect("a hash")),
            "a chain row went: {row}"
        );
    }
    let verdict = xlarge_platform::audit::verify(&handle)
        .await
        .expect("a verdict");
    assert!(verdict.is_whole(), "{verdict:?}");

    // The log: which fields, never what they held.
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    let entries = log["rows"].as_array().expect("rows");
    assert_eq!(entries.len(), 1, "{log}");
    let entry = &entries[0];
    assert_eq!(entry["number"], 1);
    assert_eq!(entry["kind"], "partner");
    assert_eq!(entry["record"], id.as_str());
    assert_eq!(entry["reason"], "asked");
    assert_eq!(entry["controller"], "Acme");
    assert!(
        entry["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .any(|field| field == "invoice_sent.address"),
        "{entry}"
    );
    let logged = everything(&fixture, "erasure_log").await;
    for value in [
        "Ayse",
        "ayse@example.com",
        "10000000146",
        // The whole number: four digits alone turn up in a hash or an id
        // now and then, and failed a save on 2026-10-14.
        "0532 000 00 00",
        "Gul Sokak",
        "Ankara",
    ] {
        assert!(!logged.contains(value), "the log holds {value:?}: {logged}");
    }

    // The sweep that follows: the ordinary file is gone from the store and
    // from its rows; the regulated one stays; the entry is copied out.
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    assert!(
        fixture.files.get(&ordinary.key).await.is_err(),
        "the ordinary file's bytes are still there"
    );
    assert!(files::get(&handle, &ordinary.id).await.is_err());
    assert!(fixture.files.get(&regulated.key).await.is_ok());
    let kept = files::about(&handle, &format!("partner:{id}"))
        .await
        .expect("files");
    assert_eq!(
        kept.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        vec![regulated.id.as_str()]
    );
    let platform = fixture.db.platform().await.expect("the platform");
    let mut response = platform
        .conn()
        .query("SELECT VALUE record FROM erasure_copy WHERE tenant = 'acme'")
        .await
        .expect("a read");
    let copied: Vec<String> = response.take(0).expect("rows");
    assert_eq!(copied, vec![id.clone()]);

    // And once is enough: asking again is refused by name.
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.already_erased");
}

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

/// A partner's name, tax number and contact never reach the audit chain:
/// the chain is never rewritten, so a value written there could never be
/// erased (decided in spec 030). It records that a field was
/// set or changed, and its history still shows every write.
#[tokio::test]
async fn a_partners_personal_fields_never_reach_the_chain() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();
    call(
        &fixture,
        &owner,
        "partners.update",
        serde_json::json!({ "id": id, "version": partner["version"],
                            "name": "Ayse Kaya", "email": "ayse.kaya@example.com" }),
    )
    .await;
    let read = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "partners.archive",
        serde_json::json!({ "id": id, "version": read["version"] }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT * FROM audit WHERE string::starts_with(action, 'partners.')")
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    assert!(
        rows.len() >= 3,
        "every write is still in the chain: {rows:?}"
    );
    let chain = serde_json::to_string(&rows).expect("text");
    for value in [
        "Ayse",
        "Yilmaz",
        "Kaya",
        "10000000146",
        "example.com",
        "0532 000 00 00",
        "Gul Sokak",
        "Ankara",
    ] {
        assert!(!chain.contains(value), "the chain holds {value:?}: {chain}");
    }
    assert!(
        chain.contains(xlarge_platform::registry::PERSONAL),
        "it says a personal field was there: {chain}"
    );

    let history = call(
        &fixture,
        &owner,
        "audit.history",
        serde_json::json!({ "id": id, "kind": "partner" }),
    )
    .await;
    // Every write, and the owner's look at the card that showed the tax
    // number (spec 023); the update says which fields moved, the archive
    // that none of the personal ones did.
    let rows = history["rows"].as_array().expect("rows");
    let of = |action: &str| {
        rows.iter()
            .find(|row| row["action"] == action)
            .unwrap_or_else(|| panic!("no {action} in {history}"))["changed"]
            .clone()
    };
    assert_eq!(
        of("partners.update"),
        serde_json::json!(["partners.field.email", "partners.field.name"]),
        "{history}"
    );
    assert_eq!(
        of("partners.archive"),
        serde_json::json!(["archived"]),
        "{history}"
    );
}

/// Nothing changes without a second person's yes: a workspace with nobody
/// else to decide cannot ask at all, the one who asked cannot decide, a
/// refusal changes nothing, and an account is not erased this way.
#[tokio::test]
async fn nothing_changes_without_a_second_person_and_the_asker_never_decides() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    // Alone, the owner has nobody to say yes.
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "approvals.nobody_could_decide_this");

    let manager = fixture.joins(Role::Manager).await;
    // Only the owner asks: the company decides an erasure.
    let (_, code) = refused(
        &fixture,
        &manager,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "action.not_allowed");

    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.already_asked");
    let unchanged = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(unchanged["name"], "Ayse Yilmaz", "asked is not erased");

    // The owner sees the request, and cannot decide it.
    let step = waiting_step(&fixture, &manager).await;
    let (_, code) = refused(
        &fixture,
        &owner,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;
    assert!(code.starts_with("approvals."), "{code}");

    // Refused, nothing changes and nothing is logged.
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "rejected" }),
    )
    .await;
    let unchanged = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(unchanged["name"], "Ayse Yilmaz");
    assert_eq!(unchanged["email"], "ayse@example.com");
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    assert!(log["rows"].as_array().expect("rows").is_empty(), "{log}");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["state"], "rejected", "{requests}");

    // An account is deleted by its own person (spec 014), not here.
    let people = call(
        &fixture,
        &owner,
        "identity.list",
        serde_json::json!({ "limit": 200 }),
    )
    .await;
    let account = people["rows"][0]["id"].clone();
    let (_, code) = refused(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": account, "kind": "app_user", "reason": "asked" }),
    )
    .await;
    assert_eq!(code, "erasure.erased_another_way");
}

/// A takeout taken before an erasure comes back with the erasure put back
/// before anybody can sign in: the fields, the files and the log entry.
#[tokio::test]
async fn a_takeout_from_before_an_erasure_comes_back_with_it_reapplied() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    files::attach(
        &handle,
        &fixture.files,
        &fixture.tenant,
        "owner",
        NewAttachment {
            name: "kimlik.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF ayse".to_vec(),
            about: Some(format!("partner:{id}")),
            retention: Retention::Ordinary,
        },
    )
    .await
    .expect("a file");

    let takeout = xlarge_platform::tenant::export(&fixture.db, &fixture.files, "acme")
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
            "SELECT name, email, tax_number FROM ONLY type::record('partner', $id);
             SELECT VALUE number FROM erasure_log;
             SELECT VALUE key FROM attachment;
             SELECT VALUE last FROM ONLY erasure_counter:only;",
        )
        .bind(("id", id.clone()))
        .await
        .expect("a read");
    let row: Option<serde_json::Value> = response.take(0).expect("the partner");
    let row = row.expect("the partner came back");
    assert_eq!(row["name"], "Erased #1", "{row}");
    assert!(
        row.get("email").is_none_or(serde_json::Value::is_null),
        "{row}"
    );
    assert!(
        row.get("tax_number").is_none_or(serde_json::Value::is_null),
        "{row}"
    );
    let numbers: Vec<i64> = response.take(1).expect("the log");
    assert_eq!(numbers, vec![1], "the log entry came back with it");
    let keys: Vec<String> = response.take(2).expect("files");
    assert!(keys.is_empty(), "the file came back: {keys:?}");
    let last: Option<i64> = response.take(3).expect("the counter");
    assert_eq!(last, Some(1), "the next erasure is #2");
}

/// The monthly job opens one request for what is past its time, and nothing
/// when nothing is. It erases nothing itself.
#[tokio::test]
async fn the_monthly_job_asks_once_for_what_is_past_its_time() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    let catalog = crate::modules::personal().expect("the catalog");
    let job = |days_ahead: i64| {
        let db = fixture
            .db
            .clone()
            .with_clock(xlarge_platform::clock::Clock::days_ahead(days_ahead));
        let files = fixture.files.clone();
        async move {
            let ctx = xlarge_platform::context::Ctx::system(&db, &files, "acme")
                .await
                .expect("the machine");
            xlarge_platform::erasure::due(&ctx, catalog)
                .await
                .expect("a run")
        }
    };

    // Somebody who left three years ago, somebody who left last month, and a
    // partner nobody has touched since today.
    let left = async |name: &str, on: String| {
        let card = call(
            &fixture,
            &owner,
            "employees.create",
            serde_json::json!({ "name": name, "hiredAt": "2015-01-05" }),
        )
        .await;
        call(
            &fixture,
            &owner,
            "employees.leave",
            serde_json::json!({ "id": card["id"], "version": card["version"], "leftAt": on }),
        )
        .await;
        card["id"].as_str().expect("a card").to_string()
    };
    let today = chrono::Utc::now().date_naive();
    let ago = |months: u32| {
        (today - chrono::Months::new(months))
            .format("%Y-%m-%d")
            .to_string()
    };
    let gone = left("Mehmet Kaya", ago(36)).await;
    left("Zeynep Demir", ago(1)).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;

    // At ten years, nobody is past their time.
    let nothing = job(0).await;
    assert_eq!(nothing.request, None, "{nothing:?}");
    assert_eq!(nothing.records, 0);

    // At two years for those who left, the one who left three years ago is.
    call(
        &fixture,
        &owner,
        "erasure.set_retention",
        serde_json::json!({ "kind": "employees", "years": 2 }),
    )
    .await;
    let found = job(0).await;
    assert_eq!(found.records, 1, "{found:?}");
    let request = found.request.expect("a request");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["id"], request.as_str(), "{requests}");
    assert_eq!(requests["rows"][0]["reason"], "retention");
    assert_eq!(
        requests["rows"][0]["about"],
        format!("employees:{gone}").as_str()
    );

    // Asked once: the next month asks nothing more, and erased nothing.
    let again = job(0).await;
    assert_eq!(again.request, None, "{again:?}");
    let card = call(
        &fixture,
        &owner,
        "employees.get",
        serde_json::json!({ "id": gone }),
    )
    .await;
    assert_eq!(
        card["name"], "Mehmet Kaya",
        "the job erases nothing by itself"
    );

    // Eleven years on: the customer has had no movement for ten, the one who
    // left last month has been gone for two, and the company's own partner
    // (spec 189) has not changed since it was written. One request, for all
    // three, and nothing for whoever is already asked for.
    let later = job(11 * 366).await;
    assert_eq!(later.records, 3, "{later:?}");
    let requests = call(&fixture, &owner, "erasure.requests", serde_json::json!({})).await;
    assert_eq!(requests["rows"][0]["records"], 3, "{requests}");
    assert!(requests["rows"][0]["about"].is_null(), "{requests}");
    let _ = partner;
}

/// Erasing a lead clears the WhatsApp thread's number, user id and profile
/// name, and the words of its messages and replies; the title stays. The
/// takeout taken before the erasure carries them, and the chain records that
/// a message arrived, never what it said (spec 030, spec 175 task 4).
#[tokio::test]
async fn erasing_a_lead_clears_its_whatsapp_thread_and_keeps_the_title() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    for module in ["crm", "sales"] {
        xlarge_platform::entitlement::grant(&fixture.db, "acme", module, None, None)
            .await
            .expect("granted");
    }
    xlarge_module_crm::seed(&handle).await.expect("sown");

    let lead = call(
        &fixture,
        &owner,
        "crm.create",
        serde_json::json!({ "title": "WhatsApp lead", "phone": "+1 631-555-1234" }),
    )
    .await;
    let id = lead["id"].as_str().expect("a lead").to_string();

    // The message arrives through the one registry, as the door writes it.
    const BODY: &str = "erase these words";
    const REPLY: &str = "our answer goes too";
    const NAME: &str = "Ada Erasure";
    const FROM: &str = "16315551234";
    const USER: &str = "US.erase";
    let system = Ctx::system(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a system");
    let registry = crate::modules::registry().expect("a registry");
    registry
        .call(
            &system,
            "crm.receive_whatsapp",
            serde_json::json!({ "messages": [{
                "metaId": "wamid.erase",
                "userId": USER,
                "phone": FROM,
                "profileName": NAME,
                "kind": "text",
                "body": BODY,
                "arrived": "2026-11-10T09:00:00Z",
            }], "statuses": [] }),
        )
        .await
        .expect("the message is kept");

    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, record::id(lead) AS lead FROM crm_whatsapp_thread ORDER BY id LIMIT 1")
        .await
        .expect("a read");
    let threads: Vec<serde_json::Value> = response.take(0).expect("rows");
    let thread = threads[0]["id"].as_str().expect("a thread").to_string();
    let linked = threads[0]["lead"].as_str().expect("its lead");
    assert_eq!(linked, id, "the message landed on the lead it wrote to");

    handle
        .conn()
        .query(
            "CREATE crm_whatsapp_reply SET
                 meta_id = 'wamid.erase.reply',
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 body = $body,
                 sent_at = time::now(),
                 by = 'owner@example.com';",
        )
        .bind(("thread", thread.clone()))
        .bind(("lead", id.clone()))
        .bind(("body", REPLY))
        .await
        .expect("a reply")
        .check()
        .expect("kept");

    // A takeout carries the person's words while the lead is there.
    let takeout = tenant::export(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a takeout");
    for value in [BODY, REPLY, NAME, FROM, USER] {
        assert!(takeout.contains(value), "the takeout carries {value:?}");
    }

    // The chain keeps the marker and never the words.
    let mut response = handle
        .conn()
        .query("SELECT * FROM audit WHERE action = 'crm.receive_whatsapp'")
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    assert!(!rows.is_empty(), "the arrival is in the chain");
    let chain = serde_json::to_string(&rows).expect("text");
    assert!(
        chain.contains(xlarge_platform::registry::PERSONAL),
        "it says a personal field was there: {chain}"
    );
    for value in [BODY, NAME, FROM, USER] {
        assert!(!chain.contains(value), "the chain holds {value:?}: {chain}");
    }

    // The owner asks, a second person decides.
    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_lead", "{asking}");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let kept = call(
        &fixture,
        &owner,
        "crm.lead",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(kept["title"], "WhatsApp lead", "{kept}");
    assert!(kept["contact"].is_null(), "{kept}");
    assert!(kept["phone"].is_null(), "{kept}");

    let thread = everything(&fixture, "crm_whatsapp_thread").await;
    for value in [NAME, FROM, USER] {
        assert!(
            !thread.contains(value),
            "the thread holds {value:?}: {thread}"
        );
    }
    let message = everything(&fixture, "crm_whatsapp_message").await;
    assert!(
        !message.contains(BODY),
        "the message holds its words: {message}"
    );
    let reply = everything(&fixture, "crm_whatsapp_reply").await;
    assert!(!reply.contains(REPLY), "the reply holds its words: {reply}");
}

/// Erasing a customer clears the copy a campaign and a mailing list kept of
/// them: the address, the name and the partner go, while their rows stay for
/// the counts.
#[tokio::test]
async fn erasing_a_customer_clears_the_campaign_and_mailing_list_copies_of_them() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    async fn rows(fixture: &Fixture, table: &str) -> Vec<serde_json::Value> {
        let text = everything(fixture, table).await;
        serde_json::from_str(&text).expect("rows")
    }

    let campaign = call(
        &fixture,
        &owner,
        "campaigns.create",
        serde_json::json!({
            "title": "Autumn", "subject": "Our new prices",
            "body": "Dear customer, our new prices.",
            "purpose": "Product news for consenting customers",
            "retentionUntil": "2030-01-01T00:00"
        }),
    )
    .await;
    let campaign_id = campaign["id"].as_str().expect("a campaign").to_string();
    call(
        &fixture,
        &owner,
        "campaigns.add_recipients",
        serde_json::json!({ "id": campaign_id, "kind": "customer" }),
    )
    .await;
    let list = call(
        &fixture,
        &owner,
        "campaigns.create_list",
        serde_json::json!({ "name": "News" }),
    )
    .await;
    let list_id = list["id"].as_str().expect("a list").to_string();
    call(
        &fixture,
        &owner,
        "campaigns.add_list_members",
        serde_json::json!({ "list": list_id, "kind": "customer" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "campaigns.record_consent",
        serde_json::json!({
            "address": "ayse@example.com", "partner": id,
            "givenOn": "2026-01-01", "how": "Ticked on the order form"
        }),
    )
    .await;

    let recipients = rows(&fixture, "campaign_recipient").await;
    assert_eq!(recipients.len(), 1, "{recipients:?}");
    assert_eq!(
        recipients[0]["address"], "ayse@example.com",
        "{recipients:?}"
    );
    assert_eq!(recipients[0]["name"], "Ayse Yilmaz", "{recipients:?}");
    assert!(!recipients[0]["partner"].is_null(), "{recipients:?}");
    let members = rows(&fixture, "mailing_list_member").await;
    assert_eq!(members.len(), 1, "{members:?}");
    assert_eq!(members[0]["address"], "ayse@example.com", "{members:?}");
    assert_eq!(members[0]["name"], "Ayse Yilmaz", "{members:?}");
    assert!(!members[0]["partner"].is_null(), "{members:?}");

    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "partner");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let recipients = rows(&fixture, "campaign_recipient").await;
    assert_eq!(recipients.len(), 1, "the count row stays: {recipients:?}");
    assert!(recipients[0]["address"].is_null(), "{recipients:?}");
    assert!(recipients[0]["name"].is_null(), "{recipients:?}");
    assert!(recipients[0]["partner"].is_null(), "{recipients:?}");
    let members = rows(&fixture, "mailing_list_member").await;
    assert_eq!(members.len(), 1, "the list keeps its count: {members:?}");
    assert!(members[0]["address"].is_null(), "{members:?}");
    assert!(members[0]["name"].is_null(), "{members:?}");
    assert!(members[0]["partner"].is_null(), "{members:?}");
    let consent = rows(&fixture, "contact_consent").await;
    assert_eq!(consent.len(), 1, "{consent:?}");
    assert!(consent[0]["address"].is_null(), "{consent:?}");
    assert!(consent[0]["partner"].is_null(), "{consent:?}");
    assert!(consent[0]["withdrawn_on"].is_string(), "{consent:?}");
}
