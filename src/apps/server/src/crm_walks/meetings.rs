use super::*;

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
