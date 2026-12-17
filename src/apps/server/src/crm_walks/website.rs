use super::*;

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
