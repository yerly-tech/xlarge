//! What is read without a session: the app catalog, the published prices, and a customer's link to the portal.
#![cfg(test)]

use crate::walk_helpers::*;

/// The front page and the pricing page read the app catalog before anybody
/// signs in (spec 145). It names no tenant, so it needs no session, and a
/// post does not change it.
#[tokio::test]
async fn the_app_catalog_is_read_without_a_session() {
    let server = ready().await;
    let (status, body) = server.get("/api/v1/apps", None).await;
    assert_eq!(status, 200, "{body}");
    let core = body["core"].as_array().expect("the core");
    assert!(core.iter().any(|module| module == "partners"), "{body}");
    assert!(core.iter().any(|module| module == "platform"), "{body}");
    let apps = body["apps"].as_array().expect("the apps");
    let sales = apps
        .iter()
        .find(|app| app["key"] == "sales")
        .expect("sales");
    assert_eq!(sales["edition"], "community");
    assert_eq!(sales["modules"], serde_json::json!(["sales"]));
    assert_eq!(sales["name"]["en"], "Sales");
    let screens = sales["screens"].as_array().expect("the sales screens");
    assert!(
        screens
            .iter()
            .any(|screen| screen["label"] == "sales.nav.orders"),
        "{sales}"
    );
    assert_ne!(sales["sentence"]["tr"], sales["sentence"]["en"]);
    let accreditation = apps
        .iter()
        .find(|app| app["key"] == "accreditation")
        .expect("accreditation");
    assert_eq!(accreditation["edition"], "enterprise");
    let response = server
        .router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/apps")
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 405);
}

/// The pricing page reads the published list with no session (spec 146).
/// Turkey pays in lira, a European Union country in euro, and everywhere
/// else in dollars. Amounts are the minor units of that currency.
#[tokio::test]
async fn the_public_prices_follow_the_billing_country() {
    let server = ready().await;
    let (status, empty) = server.get("/api/v1/prices?country=TR", None).await;
    assert_eq!(status, 200, "{empty}");
    assert_eq!(empty["currency"], "TRY");
    assert!(empty["list"].is_null(), "{empty}");

    let platform = server.db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let known = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    xlarge_platform::prices::save_draft(
        &platform,
        xlarge_platform::prices::ListDraft {
            currency_source: "USD".into(),
            cap_usd: 4_900,
            cap_lira: 249_000,
            cap_eur: 4_500,
            proposed_by: "agent".into(),
            sources: Some("the opening price list: one app free, each other app per month, under a monthly cap".into()),
            note: None,
            lines: vec![xlarge_platform::prices::LineDraft {
                app: Some("sales".into()),
                bundle: None,
                usd: 700,
                lira: 34_900,
                eur: 650,
                outside_cap: false,
            }],
        },
        &known,
        "test",
    )
    .await
    .expect("a draft");
    xlarge_platform::prices::publish(&platform, 1, "seed")
        .await
        .expect("published");

    let amount = |body: &serde_json::Value| body["list"]["lines"][0]["amount"].clone();
    // The country's own spelling, percent-encoded so the query is one word.
    let (status, lira) = server
        .get("/api/v1/prices?country=T%C3%BCrkiye", None)
        .await;
    assert_eq!(status, 200, "{lira}");
    assert_eq!(lira["currency"], "TRY");
    assert_eq!(lira["list"]["version"], 1);
    assert_eq!(lira["list"]["cap"], 249_000);
    assert_eq!(lira["list"]["quarter"], 622_500);
    assert_eq!(lira["list"]["year"], 2_241_000);
    assert_eq!(amount(&lira), 34_900);
    assert_eq!(lira["list"]["lines"][0]["quarter"], 87_300);
    assert_eq!(lira["list"]["lines"][0]["year"], 314_100);
    assert!(lira["list"].get("discountQuarter").is_none(), "{lira}");
    assert!(lira.get("capLira").is_none(), "{lira}");

    let (status, euro) = server.get("/api/v1/prices?country=DE", None).await;
    assert_eq!(status, 200, "{euro}");
    assert_eq!(euro["currency"], "EUR");
    assert_eq!(euro["list"]["cap"], 4_500);
    assert_eq!(amount(&euro), 650);

    let (status, dollars) = server.get("/api/v1/prices?country=US", None).await;
    assert_eq!(status, 200, "{dollars}");
    assert_eq!(dollars["currency"], "USD");
    assert_eq!(dollars["list"]["cap"], 4_900);
    assert_eq!(amount(&dollars), 700);

    let (status, britain) = server.get("/api/v1/prices?country=GB", None).await;
    assert_eq!(status, 200, "{britain}");
    assert_eq!(britain["currency"], "USD");

    let (status, blank) = server.get("/api/v1/prices", None).await;
    assert_eq!(status, 200, "{blank}");
    assert_eq!(blank["currency"], "USD");
    assert_eq!(amount(&blank), 700);
    assert!(blank.get("picked").is_none(), "{blank}");

    let response = server
        .router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/prices")
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 405);
}

/// The try form reads each ticked app's published month, and the month of
/// the set after the cap. A price, a currency or a version on the query is
/// not a price: the country still picks the currency (spec 173).
#[tokio::test]
async fn the_picked_apps_show_the_published_month() {
    let server = ready().await;
    let platform = server.db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let known = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    xlarge_platform::prices::save_draft(
        &platform,
        xlarge_platform::prices::ListDraft {
            currency_source: "USD".into(),
            cap_usd: 4_900,
            cap_lira: 249_000,
            cap_eur: 4_500,
            proposed_by: "agent".into(),
            sources: Some("the opening price list: one app free, each other app per month, under a monthly cap".into()),
            note: None,
            lines: vec![
                xlarge_platform::prices::LineDraft {
                    app: Some("sales".into()),
                    bundle: None,
                    usd: 3_000,
                    lira: 150_000,
                    eur: 2_800,
                    outside_cap: false,
                },
                xlarge_platform::prices::LineDraft {
                    app: Some("pos".into()),
                    bundle: None,
                    usd: 3_000,
                    lira: 150_000,
                    eur: 2_800,
                    outside_cap: false,
                },
                xlarge_platform::prices::LineDraft {
                    app: Some("accreditation".into()),
                    bundle: None,
                    usd: 5_900,
                    lira: 299_000,
                    eur: 5_500,
                    outside_cap: true,
                },
            ],
        },
        &known,
        "test",
    )
    .await
    .expect("a draft");
    xlarge_platform::prices::publish(&platform, 1, "seed")
        .await
        .expect("published");

    let (status, body) = server
        .get(
            "/api/v1/prices?country=US&apps=sales,pos&price=1&currency=EUR&version=99",
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["currency"], "USD");
    assert_eq!(body["picked"]["month"], 4_900);
    assert_eq!(body["picked"]["lines"][0]["app"], "sales");
    assert_eq!(body["picked"]["lines"][0]["amount"], 3_000);
    assert_eq!(body["picked"]["lines"][1]["app"], "pos");
    assert_eq!(body["picked"]["lines"][1]["amount"], 3_000);
    assert!(body["picked"].get("price").is_none(), "{body}");
    assert_ne!(body["picked"]["month"], 1);

    let (status, with_outside) = server
        .get(
            "/api/v1/prices?country=US&apps=sales,pos,accreditation",
            None,
        )
        .await;
    assert_eq!(status, 200, "{with_outside}");
    assert_eq!(with_outside["picked"]["month"], 4_900 + 5_900);
    assert_eq!(with_outside["picked"]["lines"][2]["app"], "accreditation");
    assert_eq!(with_outside["picked"]["lines"][2]["outsideCap"], true);

    let (status, lira) = server
        .get("/api/v1/prices?country=TR&apps=sales", None)
        .await;
    assert_eq!(status, 200, "{lira}");
    assert_eq!(lira["currency"], "TRY");
    assert_eq!(lira["picked"]["month"], 150_000);
    assert_eq!(lira["picked"]["lines"][0]["amount"], 150_000);
}

/// A customer's link (spec 018): the door lets it in with no session, the
/// session it gives draws a menu with the portal in it and nothing else, and
/// the workspace's own people are not shown the customer's page.
#[tokio::test]
async fn a_customer_link_opens_the_portal_and_nothing_else() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, partner) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                "context": { "name": "Acme Kimya" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{partner}");
    let (status, issued) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.issue",
                                "context": { "partner": partner["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{issued}");
    let (status, opened) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.open",
                                "context": { "link": issued["secretLink"] } }),
            None,
        )
        .await;
    assert_eq!(status, 200, "{opened}");
    let customer = opened["token"]
        .as_str()
        .expect("a portal session")
        .to_string();
    // The browser is told the session and nothing else; the chain is told
    // which link was used and whose it was (the phase-3 audit).
    assert!(opened.get("link").is_none(), "{opened}");
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let entry = entries
        .iter()
        .rfind(|e| e.action == "customer_portal.opened")
        .expect("the opening is in the chain");
    let said = entry.input.clone().unwrap_or_default();
    assert_eq!(said["link"], issued["link"], "{said}");
    assert_eq!(said["partner"], partner["id"], "{said}");

    // The workspace's bell is not the customer's: the stream, a door of its
    // own outside the registry, refuses a portal session.
    let bell = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .header("authorization", format!("Bearer {customer}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(
        bell.status().as_u16(),
        403,
        "a customer opened the workspace's bell"
    );

    let menu = |described: &serde_json::Value| -> Vec<String> {
        described["nav"]
            .as_array()
            .expect("a menu")
            .iter()
            .map(|entry| entry["screen"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    let (status, theirs) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "shell.describe", "context": {} }),
            Some(&customer),
        )
        .await;
    assert_eq!(status, 200, "{theirs}");
    assert_eq!(theirs["person"]["role"], "customer");
    assert_eq!(theirs["person"]["email"], "");
    // Their home, their quotes (spec 018), their invoices (spec 020), their
    // account (spec 178, B14), and their requests for help and the help
    // articles (spec 121).
    assert_eq!(
        menu(&theirs),
        vec![
            "screen:customer_portal.home".to_string(),
            "screen:customer_portal.quotes".to_string(),
            "screen:customer_portal.invoices".to_string(),
            "screen:customer_portal.account".to_string(),
            "screen:helpdesk.portal_tickets".to_string(),
            "screen:helpdesk.portal_articles".to_string(),
            "screen:appointment.portal_appointments".to_string(),
            "screen:appointment.portal_book".to_string(),
        ]
    );
    let (status, ours) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "shell.describe", "context": {} }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{ours}");
    assert_eq!(ours["person"]["name"], "Owner");
    assert!(!menu(&ours).contains(&"screen:customer_portal.home".to_string()));

    // Their screen opens for them; the workspace's own list does not.
    let (status, _) = server
        .post(
            server.action("screen:customer_portal.home"),
            Some(&customer),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = server
        .post(server.action("screen:partners.list"), Some(&customer))
        .await;
    assert_eq!(status, 403);

    // A link that opens nothing says so, with no session asked for.
    let (status, refused) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.open",
                                "context": { "link": "0000" } }),
            None,
        )
        .await;
    assert_eq!(status, 400, "{refused}");
}
