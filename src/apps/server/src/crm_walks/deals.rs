use super::*;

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
