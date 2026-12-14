//! Leads walked through the server (spec 091): a won lead made a customer on
//! the person's yes and given a quote draft; a lead's contact erased with its
//! title kept; and the website's form through its own door, posted as a
//! plain HTML page posts it: a lead and the managers told, the eleventh post
//! of an hour from one caller and a post with the unseen field filled keeping
//! nothing, and the address answering nobody while the form is off.
#![cfg(test)]

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_platform::context::Ctx;
use xlarge_platform::entitlement;
use xlarge_platform::identity::Role;
use xlarge_scripts::Ended;

use crate::walk_helpers::{Fixture, ready, ready_noting};

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = ask(fixture, token, action, context).await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

async fn granted(fixture: &Fixture) {
    for module in ["crm", "sales"] {
        entitlement::grant(&fixture.db, fixture.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    xlarge_module_crm::seed(&handle).await.expect("sown");
}

/// One request to the form, from one caller, as a browser sends it.
async fn form(fixture: &Fixture, method: &str, body: Option<&str>, from: u8) -> (u16, String) {
    form_in(fixture, method, body, from, "en-GB,en;q=0.9", "").await
}

/// The same page, asked for in the language a browser names.
async fn form_in(
    fixture: &Fixture,
    method: &str,
    body: Option<&str>,
    from: u8,
    language: &str,
    path: &str,
) -> (u16, String) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/form/inquiry{path}"))
        .header("accept-language", language);
    // A post that does not already carry a sum gets a fresh one. A body that
    // names its own token is left as the test wrote it.
    let body = body.map(|raw| {
        if method == "POST" && !raw.contains("captcha_token=") {
            let puzzle = xlarge_module_website::captcha::issue();
            let answer = puzzle.left + puzzle.right;
            format!("{raw}&captcha={answer}&captcha_token={}", puzzle.token)
        } else {
            raw.to_string()
        }
    });
    let mut request = match body {
        Some(body) => request
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body)),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    // As the server's own listener puts it there: the connection's address.
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [203, 0, 113, from],
            40000,
        ))));
    let response = fixture.router().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// A list the action returns as itself, or as `rows` when it is a page.
fn rows_of(value: &Value) -> Vec<Value> {
    if let Some(rows) = value.as_array() {
        return rows.clone();
    }
    value["rows"].as_array().cloned().unwrap_or_default()
}

async fn website_leads(fixture: &Fixture, owner: &str) -> usize {
    let listed = call(fixture, owner, "crm.leads", json!({ "limit": 100 })).await;
    listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["source"] == "website")
        .count()
}

#[tokio::test]
async fn a_won_lead_becomes_a_customer_on_yes_and_is_given_a_quote() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let lead = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "Lab equipment", "company": "Delta Labs", "contact": "Ayse Demir",
                "email": "ayse@delta.example", "worth": "25000", "likelihood": 40 }),
    )
    .await;
    assert_eq!(lead["next"]["screen"], "screen:crm.lead");
    let id = lead["id"].as_str().expect("a lead").to_string();
    let won = call(
        &server,
        &owner,
        "crm.win",
        json!({ "id": id, "version": lead["version"] }),
    )
    .await;
    let shown = call(&server, &owner, "crm.lead", json!({ "id": id })).await;
    assert_eq!(shown["needsPartner"], true, "{shown}");
    let made = call(
        &server,
        &owner,
        "crm.make_partner",
        json!({ "id": id, "version": won["version"] }),
    )
    .await;
    let partner = made["partner"].as_str().expect("a partner").to_string();
    let customer = call(&server, &owner, "partners.get", json!({ "id": partner })).await;
    assert_eq!(customer["name"], "Delta Labs");
    assert_eq!(customer["email"], "ayse@delta.example");
    let (status, refused) = ask(
        &server,
        &owner,
        "crm.make_partner",
        json!({ "id": id, "version": made["version"] }),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("crm.has_a_partner")),
        "{refused}"
    );
    let quote = call(
        &server,
        &owner,
        "crm.quote",
        json!({ "id": id, "version": made["version"] }),
    )
    .await;
    assert_eq!(quote["next"]["screen"], "screen:sales.quote");
    let opened = call(&server, &owner, "sales.quote", json!({ "id": quote["id"] })).await;
    assert_eq!(opened["state"], "draft", "{opened}");
    assert_eq!(opened["partner"], partner.as_str());
    // The customer's screen shows their lead.
    let theirs = call(
        &server,
        &owner,
        "crm.partner_leads",
        json!({ "id": partner }),
    )
    .await;
    assert_eq!(theirs["items"][0]["title"], "Lab equipment");
}

/// A lead that already names a customer wins into one deal, in Sales, and
/// one quote draft that has not been sent (spec 174, spec 013).
#[tokio::test]
async fn a_won_lead_that_already_has_a_customer_opens_an_unsent_quote() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await;
    let partner = partner["id"].as_str().expect("a partner").to_string();
    let lead = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "A visit", "partner": partner, "worth": "1000" }),
    )
    .await;
    let id = lead["id"].as_str().expect("a lead").to_string();
    call(
        &server,
        &owner,
        "crm.win",
        json!({ "id": id, "version": lead["version"] }),
    )
    .await;
    let deals = rows_of(&call(&server, &owner, "crm.deals", json!({ "limit": 50 })).await);
    assert_eq!(deals.len(), 1, "{deals:?}");
    assert_eq!(deals[0]["title"], "A visit");
    assert_eq!(deals[0]["lead"], id.as_str());
    assert_eq!(deals[0]["pipelineName"], "crm.pipeline.sales");
    let quote = deals[0]["quote"].as_str().expect("a draft").to_string();
    let opened = call(&server, &owner, "sales.quote", json!({ "id": quote })).await;
    assert_eq!(opened["state"], "draft", "{opened}");
    assert!(opened["sentOn"].is_null(), "the draft is unsent: {opened}");
    assert_eq!(opened["partner"], partner.as_str());
}

/// The night does one of the three actions for each overdue deal, then the
/// next night is quiet. Sending a quote, writing a customer and posting to
/// the books are not among the robot's grants (spec 174, spec 135).
#[tokio::test]
async fn the_stage_robot_acts_once_and_refuses_send_write_and_post() {
    let server = ready().await;
    for module in ["crm", "sales", "partners", "accounting"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    xlarge_module_crm::seed(&handle).await.expect("sown");
    let owner = server.owner().await;
    let mut stages = rows_of(&call(&server, &owner, "crm.stages", json!({})).await);
    stages.sort_by_key(|stage| stage["position"].as_i64().unwrap_or(0));
    assert!(stages.len() >= 4, "{stages:?}");
    let robots = ["remind", "todo", "quote", "remind"];
    let days = [0, 0, 0, 2];
    for (stage, (robot, days)) in stages.iter().take(4).zip(robots.into_iter().zip(days)) {
        call(
            &server,
            &owner,
            "crm.set_stage_robot",
            json!({
                "id": stage["id"], "version": stage["version"],
                "days": days, "robot": robot,
            }),
        )
        .await;
    }
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let mut opened = Vec::new();
    for (n, title) in ["Remind me", "A to-do", "Draft it", "Not yet"]
        .iter()
        .enumerate()
    {
        let deal = call(
            &server,
            &owner,
            "crm.open_deal",
            json!({ "title": title, "partner": partner, "amount": "100" }),
        )
        .await;
        if n > 0 {
            let moved = call(
                &server,
                &owner,
                "crm.move_deal",
                json!({
                    "id": deal["id"], "version": deal["version"],
                    "stage": stages[n]["id"],
                }),
            )
            .await;
            opened.push(moved);
        } else {
            opened.push(deal);
        }
    }
    let ran = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(ran["acted"], 3, "{ran}");
    let bell = rows_of(&call(&server, &owner, "notify.list", json!({})).await);
    let reminders = bell
        .iter()
        .filter(|row| row["code"] == "crm.told.deal_due")
        .count();
    assert_eq!(reminders, 1, "{bell:?}");
    let todo = call(
        &server,
        &owner,
        "crm.deal",
        json!({ "id": opened[1]["id"] }),
    )
    .await;
    assert_eq!(todo["items"][0]["text"], "Move this deal on", "{todo}");
    assert_eq!(todo["items"][0]["kind"], "todo");
    let drafted = call(
        &server,
        &owner,
        "crm.deal",
        json!({ "id": opened[2]["id"] }),
    )
    .await;
    let quote = drafted["quote"].as_str().expect("a draft").to_string();
    let opened_quote = call(&server, &owner, "sales.quote", json!({ "id": quote })).await;
    assert_eq!(opened_quote["state"], "draft", "{opened_quote}");
    assert!(opened_quote["sentOn"].is_null(), "{opened_quote}");
    let waiting = call(
        &server,
        &owner,
        "crm.deal",
        json!({ "id": opened[3]["id"] }),
    )
    .await;
    assert!(waiting["robotOn"].is_null(), "not due yet: {waiting}");
    let again = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(again["acted"], 0, "the next night is quiet: {again}");

    let ctx = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .expect("a context");
    let grants: Vec<String> = xlarge_module_crm::deals::ROBOT_GRANTS
        .iter()
        .map(|grant| (*grant).to_string())
        .collect();
    for action in ["sales.send", "partners.update", "accounting.post"] {
        let outcome = xlarge_scripts::run_narrow(
            &ctx,
            xlarge_module_crm::deals::ROBOT_NAME,
            grants.clone(),
            "call(input.action, #{});",
            json!({ "action": action }),
        )
        .await
        .expect("the door answered");
        assert_eq!(outcome.ended, Ended::Refused, "{action}: {outcome:?}");
        assert_eq!(outcome.answer["code"], "scripts.not_granted");
    }
}

/// One stay is one deal and the day it entered the stage. The to-do and the
/// quote are each safe to run twice for that stay, and the quote stays one
/// draft when the night dies after the draft and before the deal remembers
/// it. Moving away and back on a later day is a new stay and acts again.
#[tokio::test]
async fn one_stay_is_one_to_do_and_one_draft_even_when_the_remember_is_lost() {
    let server = ready().await;
    for module in ["crm", "sales", "partners"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    xlarge_module_crm::seed(&handle).await.expect("sown");
    let owner = server.owner().await;
    let stages = rows_of(&call(&server, &owner, "crm.stages", json!({})).await);
    assert!(stages.len() >= 2, "{stages:?}");
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let deal = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({ "title": "Draft it twice", "partner": partner, "amount": "100" }),
    )
    .await;
    let id = deal["id"].as_str().expect("a deal").to_string();
    let asked = json!({ "deal": id });
    call(&server, &owner, "crm.robot_todo", asked.clone()).await;
    call(&server, &owner, "crm.robot_todo", asked.clone()).await;
    let shown = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(shown["items"].as_array().map(Vec::len), Some(1), "{shown}");
    assert_eq!(shown["items"][0]["text"], "Move this deal on", "{shown}");
    assert!(shown["robotOn"].is_null(), "no mark: {shown}");

    call(&server, &owner, "crm.robot_quote", asked.clone()).await;
    // The draft is written and then the deal is told. A crash between the
    // two leaves the draft and forgets the telling. The next run must find
    // that draft, not write another.
    let forgotten = handle
        .conn()
        .query("UPDATE type::record('crm_deal', $id) SET quote = NONE, version = version + 1")
        .bind(("id", id.clone()))
        .await
        .and_then(|response| response.check());
    assert!(forgotten.is_ok(), "the remember is lost: {forgotten:?}");
    call(&server, &owner, "crm.robot_quote", asked.clone()).await;
    let quotes = rows_of(&call(&server, &owner, "sales.quotes", json!({ "limit": 50 })).await);
    assert_eq!(quotes.len(), 1, "one stay, one draft: {quotes:?}");
    let remembered = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert!(
        remembered["quote"].is_string(),
        "the draft is remembered: {remembered}"
    );

    let home = deal["stage"].as_str().expect("its stage").to_string();
    let other = stages
        .iter()
        .find(|stage| stage["id"] != home)
        .expect("another stage");
    server.db.advance_days(1);
    let away = call(
        &server,
        &owner,
        "crm.move_deal",
        json!({
            "id": id,
            "version": remembered["version"],
            "stage": other["id"],
        }),
    )
    .await;
    server.db.advance_days(1);
    let back = call(
        &server,
        &owner,
        "crm.move_deal",
        json!({
            "id": id,
            "version": away["version"],
            "stage": home,
        }),
    )
    .await;
    assert_ne!(
        back["enteredOn"], deal["enteredOn"],
        "a later day is a new stay"
    );
    call(&server, &owner, "crm.robot_todo", asked.clone()).await;
    call(&server, &owner, "crm.robot_quote", asked).await;
    let later = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(later["items"].as_array().map(Vec::len), Some(2), "{later}");
    let drafts = rows_of(&call(&server, &owner, "sales.quotes", json!({ "limit": 50 })).await);
    assert_eq!(drafts.len(), 2, "the new stay drafts again: {drafts:?}");
}

/// A deal won the day it is due is skipped that night. A crash that wrote
/// the to-do and never the mark is still skipped once the deal is lost, and
/// the to-do stays. Reopening on a later day is a new stay: the robot acts
/// once, then is quiet.
#[tokio::test]
async fn a_closed_deal_is_quiet_the_night_it_closes_and_after_a_crash() {
    let server = ready().await;
    for module in ["crm", "sales", "partners"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    xlarge_module_crm::seed(&handle).await.expect("sown");
    let owner = server.owner().await;
    let mut stages = rows_of(&call(&server, &owner, "crm.stages", json!({})).await);
    stages.sort_by_key(|stage| stage["position"].as_i64().unwrap_or(0));
    let first = &stages[0];
    call(
        &server,
        &owner,
        "crm.set_stage_robot",
        json!({
            "id": first["id"], "version": first["version"],
            "days": 0, "robot": "todo",
        }),
    )
    .await;
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let won = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({ "title": "Won tonight", "partner": partner, "amount": "10" }),
    )
    .await;
    call(
        &server,
        &owner,
        "crm.win_deal",
        json!({ "id": won["id"], "version": won["version"] }),
    )
    .await;
    let night = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(night["acted"], 0, "the night it closes is quiet: {night}");

    let lost = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({ "title": "Lost after a crash", "partner": partner, "amount": "20" }),
    )
    .await;
    let id = lost["id"].as_str().expect("a deal").to_string();
    let stage = lost["stage"].as_str().expect("its stage").to_string();
    let entered = lost["enteredOn"].as_str().expect("the day").to_string();
    call(&server, &owner, "crm.robot_todo", json!({ "deal": id })).await;
    let reasons = rows_of(&call(&server, &owner, "crm.reasons", json!({})).await);
    let reason = reasons[0]["id"].as_str().expect("a reason");
    let closed = call(
        &server,
        &owner,
        "crm.lose_deal",
        json!({
            "id": id, "version": lost["version"],
            "reason": reason, "note": "Too dear",
        }),
    )
    .await;
    assert_eq!(closed["state"], "lost");
    assert_eq!(closed["stage"], stage);
    let shown = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(shown["items"].as_array().map(Vec::len), Some(1), "{shown}");
    let skipped = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(
        skipped["acted"], 0,
        "a crash then a loss stays quiet: {skipped}"
    );
    let still = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(still["items"].as_array().map(Vec::len), Some(1), "{still}");

    server.db.advance_days(1);
    let back = call(
        &server,
        &owner,
        "crm.reopen_deal",
        json!({ "id": id, "version": closed["version"] }),
    )
    .await;
    assert_eq!(back["state"], "active");
    assert_eq!(back["stage"], stage, "back where it was");
    assert_ne!(back["enteredOn"], entered, "a later day is a new stay");
    assert!(back["robotOn"].is_null(), "the mark is clear: {back}");
    let acted = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(acted["acted"], 1, "the new stay may act once: {acted}");
    let quiet = call(&server, &owner, "crm.stage_robot", json!({})).await;
    assert_eq!(quiet["acted"], 0, "the next night is quiet: {quiet}");
    let later = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(later["items"].as_array().map(Vec::len), Some(2), "{later}");
}

/// A deal's contact is personal (spec 030): erased, the title stays.
#[tokio::test]
async fn an_erased_deal_loses_its_contact_and_keeps_its_title() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let deal = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({
            "title": "Lab equipment", "partner": partner,
            "contact": "Ayse Demir", "email": "ayse@delta.example",
            "phone": "+90 232 000 00 00",
        }),
    )
    .await;
    let id = deal["id"].as_str().expect("a deal").to_string();
    let asking = call(
        &server,
        &owner,
        "erasure.ask",
        json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_deal", "{asking}");
    let inbox = call(&server, &manager, "approvals.inbox", json!({})).await;
    let step = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .and_then(|row| row["id"].as_str())
        .expect("a step")
        .to_string();
    call(
        &server,
        &manager,
        "approvals.decide",
        json!({ "step": step, "decision": "approved" }),
    )
    .await;
    let erased = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(erased["title"], "Lab equipment", "{erased}");
    for field in ["email", "phone"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_ne!(erased["contact"], "Ayse Demir", "{erased}");
}

#[tokio::test]
async fn an_erased_lead_loses_its_contact_and_keeps_its_title() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let lead = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "Lab equipment", "contact": "Ayse Demir",
                "email": "ayse@delta.example", "phone": "+90 232 000 00 00",
                "referredBy": "Kemal Yilmaz" }),
    )
    .await;
    let id = lead["id"].as_str().expect("a lead").to_string();
    let asking = call(
        &server,
        &owner,
        "erasure.ask",
        json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_lead", "{asking}");
    let inbox = call(&server, &manager, "approvals.inbox", json!({})).await;
    let step = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .and_then(|row| row["id"].as_str())
        .expect("a step")
        .to_string();
    call(
        &server,
        &manager,
        "approvals.decide",
        json!({ "step": step, "decision": "approved" }),
    )
    .await;
    let erased = call(&server, &owner, "crm.lead", json!({ "id": id })).await;
    assert_eq!(erased["title"], "Lab equipment", "{erased}");
    for field in ["email", "phone", "referredBy"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_ne!(erased["contact"], "Ayse Demir", "{erased}");
}

#[tokio::test]
async fn the_website_s_form_keeps_a_lead_within_its_limits_and_only_when_on() {
    let server = ready_noting(Some("https://legal.example".into())).await;
    granted(&server).await;
    let owner = server.owner().await;
    let (status, _) = form(&server, "GET", None, 7).await;
    assert_eq!(status, 404, "switched off, nobody is served");
    let settings = call(&server, &owner, "crm.form", json!({})).await;
    call(
        &server,
        &owner,
        "crm.set_form",
        json!({ "version": settings["version"], "open": true,
                "sentence": "We answer <within> a working day." }),
    )
    .await;
    let (status, page) = form(&server, "GET", None, 7).await;
    assert_eq!(status, 200);
    assert!(
        page.contains("<html lang=\"en\">"),
        "the page says the language its words are in: {page}"
    );
    assert!(page.contains("name=\"email\""), "{page}");
    assert!(
        page.contains(
            "<div class=\"send\"><button type=\"submit\">Send</button><a href=\"https://legal.example/privacy/\" target=\"_blank\" rel=\"noopener\">Privacy</a></div>"
        ),
        "{page}"
    );
    assert!(!page.contains("type=\"checkbox\""), "{page}");
    assert!(!page.contains("<script"), "no script");
    assert!(page.contains("name=\"captcha\""), "{page}");
    assert!(page.contains("name=\"captcha_token\""), "{page}");
    assert!(!page.contains("recaptcha"), "{page}");
    assert!(
        page.contains("We answer &lt;within&gt; a working day."),
        "the owner's words, escaped"
    );
    let (status, page) = form(
        &server,
        "POST",
        Some("name=A+visitor&email=visitor%40example.com&captcha=0&captcha_token=missing"),
        7,
    )
    .await;
    assert_eq!(status, 400, "{page}");
    assert!(page.contains("That answer is not right."), "{page}");
    assert_eq!(website_leads(&server, &owner).await, 0);

    // A reader whose browser asks for German hears German words in a page
    // that says they are German.
    let (status, page) = form_in(&server, "GET", None, 11, "de-DE,de;q=0.9", "").await;
    assert_eq!(status, 200);
    assert!(
        page.contains("<html lang=\"de\">"),
        "the German page says so: {page}"
    );

    let (status, page) = form(
        &server,
        "POST",
        Some("name=A+visitor&email=visitor%40example.com&company=Delta+Labs&message=A+quote+please&website="),
        7,
    )
    .await;
    assert_eq!(status, 200, "{page}");
    assert!(page.contains("Thank you"), "{page}");
    assert_eq!(website_leads(&server, &owner).await, 1);
    let told = call(&server, &owner, "notify.list", json!({})).await;
    assert!(told.to_string().contains("crm.told.inquiry"), "{told}");

    // The unseen field filled: the same page, nothing kept.
    let (status, _) = form(
        &server,
        "POST",
        Some("name=A+program&email=bot%40example.com&website=http%3A%2F%2Fspam"),
        8,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        website_leads(&server, &owner).await,
        1,
        "a program keeps nothing"
    );

    // Ten an hour from one caller: the eleventh keeps nothing.
    for _ in 0..9 {
        let (status, _) = form(
            &server,
            "POST",
            Some("name=Again&email=again%40example.com"),
            7,
        )
        .await;
        assert_eq!(status, 200);
    }
    let (status, _) = form(
        &server,
        "POST",
        Some("name=Again&email=again%40example.com"),
        7,
    )
    .await;
    assert_eq!(status, 429, "the eleventh");
    assert_eq!(website_leads(&server, &owner).await, 10);
    // Another caller is counted apart.
    let (status, _) = form(
        &server,
        "POST",
        Some("name=Other&email=other%40example.com"),
        9,
    )
    .await;
    assert_eq!(status, 200);

    let settings = call(&server, &owner, "crm.form", json!({})).await;
    call(
        &server,
        &owner,
        "crm.set_form",
        json!({ "version": settings["version"], "open": false }),
    )
    .await;
    let (status, _) = form(
        &server,
        "POST",
        Some("name=Late&email=late%40example.com"),
        10,
    )
    .await;
    assert_eq!(status, 404);
}

/// A trial that left CRM read-only closes the public form to writes too: the
/// page is still drawn, a post keeps nothing, and the visitor is asked back.
#[tokio::test]
async fn the_website_s_form_keeps_nothing_where_crm_is_read_only() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let settings = call(&server, &owner, "crm.form", json!({})).await;
    call(
        &server,
        &owner,
        "crm.set_form",
        json!({ "version": settings["version"], "open": true }),
    )
    .await;
    let platform = server.db.platform().await.expect("the platform");
    entitlement::mark_read_only(&platform, server.tenant.as_str(), &["crm".to_string()])
        .await
        .expect("read-only");

    let (status, page) = form(&server, "GET", None, 11).await;
    assert_eq!(status, 200, "a read-only form is still drawn: {page}");
    let (status, page) = form(
        &server,
        "POST",
        Some("name=A+visitor&email=readonly%40example.com"),
        11,
    )
    .await;
    assert_eq!(status, 503, "{page}");
    assert!(page.contains("try again later"), "{page}");
    assert_eq!(
        website_leads(&server, &owner).await,
        0,
        "a read-only form keeps nothing"
    );
}

#[tokio::test]
async fn the_website_s_form_keeps_the_campaign_from_the_link() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let settings = call(&server, &owner, "crm.form", json!({})).await;
    call(
        &server,
        &owner,
        "crm.set_form",
        json!({ "version": settings["version"], "open": true }),
    )
    .await;
    let (status, page) = form_in(
        &server,
        "GET",
        None,
        21,
        "en",
        "?utm_source=newsletter&utm_medium=email&utm_campaign=spring",
    )
    .await;
    assert_eq!(status, 200, "{page}");
    assert!(
        page.contains("name=\"utm_source\" value=\"newsletter\""),
        "{page}"
    );
    assert!(
        page.contains("name=\"utm_campaign\" value=\"spring\""),
        "{page}"
    );
    let (status, page) = form(
        &server,
        "POST",
        Some(
            "name=A+visitor&email=campaign%40example.com&utm_source=newsletter&utm_medium=email&utm_campaign=spring&website=",
        ),
        21,
    )
    .await;
    assert_eq!(status, 200, "{page}");
    let listed = call(&server, &owner, "crm.leads", json!({ "limit": 50 })).await;
    let id = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["email"] == "campaign@example.com")
        .and_then(|row| row["id"].as_str())
        .expect("the lead");
    let handle = server
        .db
        .tenant(&server.tenant)
        .await
        .expect("the workspace");
    let kept = xlarge_platform::utm::of(&handle, "lead", id)
        .await
        .expect("read")
        .expect("the campaign");
    assert_eq!(kept.source.as_deref(), Some("newsletter"));
    assert_eq!(kept.medium.as_deref(), Some("email"));
    assert_eq!(kept.campaign.as_deref(), Some("spring"));
}

#[tokio::test]
async fn a_meeting_planned_from_a_deal_is_that_deal_s_next_and_its_attendees_are_kept() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    call(
        &server,
        &owner,
        "identity.invite",
        json!({ "email": "ada@example.com", "name": "Ada", "role": "staff" }),
    )
    .await;
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Meeting customer", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let deal = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({ "title": "Meet the customer", "partner": partner, "amount": "100" }),
    )
    .await;
    let id = deal["id"].as_str().expect("a deal").to_string();

    let meeting = call(
        &server,
        &owner,
        "crm.schedule_meeting",
        json!({
            "deal": id,
            "title": "Kick-off",
            "startsAt": "2030-03-10T09:30",
            "endsAt": "2030-03-10T11:00",
            "attendees": "ada@example.com, owner@example.com",
        }),
    )
    .await;
    assert_eq!(meeting["title"], "Kick-off", "{meeting}");
    assert_eq!(
        meeting["deal"],
        format!("crm_deal:{id}"),
        "the meeting knows its deal: {meeting}"
    );
    let attendees = meeting["attendees"].as_array().expect("attendees");
    assert!(
        attendees.iter().any(|email| email == "ada@example.com"),
        "{meeting}"
    );
    assert!(
        attendees.iter().any(|email| email == "owner@example.com"),
        "{meeting}"
    );
    assert!(
        meeting["when"]
            .as_str()
            .is_some_and(|when| when.contains("2030")),
        "{meeting}"
    );

    // The deal lists it, and its card carries the next one.
    let shown = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(
        shown["meetings"].as_array().map(Vec::len),
        Some(1),
        "{shown}"
    );
    let next = shown["nextMeeting"].as_str().expect("a next meeting");
    assert!(next.contains("Kick-off"), "{shown}");

    // The deals list (the pipeline) carries it too.
    let listed = call(&server, &owner, "crm.deals", json!({ "limit": 50 })).await;
    let row = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == id.as_str())
        .expect("the deal");
    assert!(
        row["nextMeeting"]
            .as_str()
            .is_some_and(|next| next.contains("Kick-off")),
        "{row}"
    );

    // The meeting is the meetings module's own row and names the deal.
    let kept = call(
        &server,
        &owner,
        "meetings.get",
        json!({ "id": meeting["id"] }),
    )
    .await;
    assert_eq!(kept["deal"], format!("crm_deal:{id}"), "{kept}");
}

#[tokio::test]
async fn the_website_s_form_keeps_a_phone_as_e164_and_refuses_a_bad_one() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let settings = call(&server, &owner, "crm.form", json!({})).await;
    call(
        &server,
        &owner,
        "crm.set_form",
        json!({ "version": settings["version"], "open": true }),
    )
    .await;
    let (status, page) = form(
        &server,
        "POST",
        Some("name=A+visitor&email=bad%40example.com&phone=123&website="),
        22,
    )
    .await;
    assert_eq!(status, 400, "{page}");
    assert!(page.contains("not a phone number"), "{page}");
    assert_eq!(website_leads(&server, &owner).await, 0);
    let (status, page) = form(
        &server,
        "POST",
        Some("name=A+visitor&email=phone%40example.com&phone=0212+555+00+00&website="),
        22,
    )
    .await;
    assert_eq!(status, 200, "{page}");
    let listed = call(&server, &owner, "crm.leads", json!({ "limit": 50 })).await;
    let phone = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["email"] == "phone@example.com")
        .and_then(|row| row["phone"].as_str());
    assert_eq!(phone, Some("+902125550000"));
}

fn whatsapp_signature(secret: &str, body: &[u8]) -> String {
    let mac = xlarge_platform::egress::hmac_sha256(secret.as_bytes(), body);
    let mut out = String::from("sha256=");
    for byte in mac {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn whatsapp_http(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    body: Option<&str>,
    signature: Option<&str>,
) -> (u16, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(sig) = signature {
        builder = builder.header("x-hub-signature-256", sig);
    }
    let mut request = match body {
        Some(raw) => builder
            .header("content-type", "application/json")
            .body(Body::from(raw.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("a request");
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [203, 0, 113, 77],
            40000,
        ))));
    let response = fixture.router().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn whatsapp_door_routes_a_second_company_and_keeps_newer_status() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;

    call(
        &server,
        &owner,
        "identity.add_company",
        json!({ "id": "south", "name": "South" }),
    )
    .await;

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    for email in ["the-owner@acme.com", "south-owner@acme.com"] {
        xlarge_platform::identity::create_user(
            &handle,
            xlarge_platform::identity::NewUser {
                email: email.into(),
                name: email.into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("user");
    }
    let the_first =
        xlarge_platform::identity::sign_in(&handle, "the-owner@acme.com", "a long enough password")
            .await
            .expect("the user");
    let south_first = xlarge_platform::identity::sign_in(
        &handle,
        "south-owner@acme.com",
        "a long enough password",
    )
    .await
    .expect("south user");
    xlarge_platform::identity::add_company_member(&handle, "the", &the_first.user.id)
        .await
        .expect("the member");
    xlarge_platform::identity::add_company_member(&handle, "south", &south_first.user.id)
        .await
        .expect("south member");
    let the_token =
        xlarge_platform::identity::sign_in(&handle, "the-owner@acme.com", "a long enough password")
            .await
            .expect("the sign-in")
            .token;
    let south_token = xlarge_platform::identity::sign_in(
        &handle,
        "south-owner@acme.com",
        "a long enough password",
    )
    .await
    .expect("south sign-in")
    .token;
    let south_ctx = Ctx::open(
        &server.db,
        &server.files,
        server.tenant.as_str(),
        &south_token,
    )
    .await
    .expect("south ctx");
    xlarge_module_crm::pipeline::sow(south_ctx.handle())
        .await
        .expect("south sown");

    let south_phone = "222222222222222";
    let south_secret = "south-door-app-secret";
    let south_verify = "south-door-verify-token";
    call(
        &server,
        &south_token,
        "crm.set_whatsapp",
        json!({
            "open": true,
            "publicUrl": "https://south.acme.example",
            "phoneNumberId": south_phone,
            "accessToken": "south-door-access-token",
            "appSecret": south_secret,
            "verifyToken": south_verify,
        }),
    )
    .await;

    let (status, challenge) = whatsapp_http(
        &server,
        "GET",
        &format!(
            "/api/v1/whatsapp?hub.mode=subscribe&hub.verify_token={south_verify}&hub.challenge=hello-south"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(challenge, "hello-south");

    let inbound = format!(
        r#"{{"object":"whatsapp_business_account","entry":[{{"id":"WABA","changes":[{{"field":"messages","value":{{"messaging_product":"whatsapp","metadata":{{"display_phone_number":"15550783881","phone_number_id":"{south_phone}"}},"contacts":[{{"profile":{{"name":"South Visitor"}},"wa_id":"905551234567","user_id":"US.south"}}],"messages":[{{"from":"905551234567","from_user_id":"US.south","id":"wamid.door.south","timestamp":"1749413343","type":"text","text":{{"body":"Hello South"}}}}],"statuses":[]}}}}]}}]}}"#
    );
    let sig = whatsapp_signature(south_secret, inbound.as_bytes());
    let (status, _) = whatsapp_http(
        &server,
        "POST",
        "/api/v1/whatsapp",
        Some(&inbound),
        Some(&sig),
    )
    .await;
    assert_eq!(status, 200);

    let the_leads = call(&server, &the_token, "crm.leads", json!({ "limit": 50 })).await;
    let south_leads = call(&server, &south_token, "crm.leads", json!({ "limit": 50 })).await;
    assert_eq!(the_leads["rows"].as_array().map(Vec::len), Some(0));
    assert_eq!(south_leads["rows"].as_array().map(Vec::len), Some(1));

    // A `read` receipt followed by a late `delivered` stays `read`.
    for (state, ts) in [("read", "1718039200"), ("delivered", "1718039100")] {
        let body = format!(
            r#"{{"object":"whatsapp_business_account","entry":[{{"id":"WABA","changes":[{{"field":"messages","value":{{"messaging_product":"whatsapp","metadata":{{"display_phone_number":"15550783881","phone_number_id":"{south_phone}"}},"contacts":[],"messages":[],"statuses":[{{"id":"wamid.door.OUT","status":"{state}","timestamp":"{ts}"}}]}}}}]}}]}}"#
        );
        let sig = whatsapp_signature(south_secret, body.as_bytes());
        let (status, _) =
            whatsapp_http(&server, "POST", "/api/v1/whatsapp", Some(&body), Some(&sig)).await;
        assert_eq!(status, 200);
    }

    let kept: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM crm_whatsapp_receipt WHERE reply = 'wamid.door.OUT'")
        .await
        .expect("receipt query")
        .take(0)
        .expect("receipt rows");
    assert_eq!(kept, vec!["read".to_string()]);
}
