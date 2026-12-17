//! Published pages, the sitemap, the read API and open surveys.

use super::*;

/// An open survey is a public page. The first question is shown, the one
/// that waits for an answer is not, and a passing score is a certificate.
/// A posted name and e-mail are not on the page and not in the answer.
#[tokio::test]
async fn an_open_survey_is_answered_without_an_account() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_feedback::migrate(&handle)
        .await
        .expect("feedback");
    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await
    .expect("the machine");
    let input: xlarge_module_feedback::open::NewOpen = serde_json::from_value(serde_json::json!({
        "title": "Glaze",
        "passScore": 10,
        "questions": [
            {"id": "q1", "text": "Do you glaze?", "kind": "choice", "options": ["yes", "no"]},
            {
                "id": "q2", "text": "Which glaze", "kind": "choice",
                "options": ["ash", "salt"], "after": "q1", "when": "yes",
                "points": 10, "correct": "ash"
            }
        ]
    }))
    .expect("a survey");
    let made = xlarge_module_feedback::open::create(&ctx, input)
        .await
        .expect("made");
    let app = app_router(api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let path = format!("/survey/{}", made.id);

    let (status, _, _) = send(&app, "GET", "acme.sites.test", "/survey/missing", "en").await;
    assert_eq!(status, 404);

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", &path, "tr").await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Do you glaze?"), "{body}");
    // turkish-on-purpose: a Turkish reader is shown the Turkish dictionary's button, the thing being measured.
    assert!(body.contains("Yanıtları gönder"), "{body}");
    assert!(!body.contains("Which glaze"), "{body}");
    assert!(!body.contains("type=\"email\""), "{body}");
    assert!(!body.contains("name=\"email\""), "{body}");
    assert!(!body.contains("name=\"name\""), "{body}");
    assert!(!body.contains("name=\"phone\""), "{body}");

    let (status, content_type, body) =
        post_form(&app, "acme.sites.test", &path, "en", "a_q1=yes").await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Which glaze"), "{body}");
    assert!(!body.contains("data:application/pdf"), "{body}");

    let (status, content_type, body) = post_form(
        &app,
        "acme.sites.test",
        &path,
        "en",
        "a_q1=yes&a_q2=ash&email=ada%40secret.test&name=Ada",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("You passed."), "{body}");
    assert!(body.contains("data:application/pdf;base64,"), "{body}");
    assert!(body.contains("JVBER"), "{body}");
    assert!(!body.contains("ada@secret.test"), "{body}");
    assert!(!body.contains("secret.test"), "{body}");

    let handle = db.tenant(&tenant).await.expect("the workspace");
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT * FROM open_answer")
        .await
        .map_err(xlarge_platform::error::AppError::from)
        .expect("the query")
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
        .expect("the rows");
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("ash"), "{text}");
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("Ada"), "{text}");
    assert!(!text.contains("email"), "{text}");
}

/// Published pages are the only ones named in the sitemap and robots.txt.
/// A redirect moves, and an unpublished address stays the 404 page.
#[tokio::test]
async fn published_pages_are_on_the_sitemap_and_a_redirect_moves() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "hidden".into(),
            title: "Hidden".into(),
        },
    )
    .await
    .expect("a hidden page");
    let shown = xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "shown".into(),
            title: "Shown".into(),
        },
    )
    .await
    .expect("a shown page");
    xlarge_module_website::actions::update(
        &handle,
        &shown.id,
        xlarge_module_website::model::PageChange {
            version: shown.version,
            published: Some(true),
            ..xlarge_module_website::model::PageChange::default()
        },
    )
    .await
    .expect("published");
    xlarge_module_website::actions::save_redirects(
        &handle,
        xlarge_module_website::model::RedirectSave {
            items: vec![
                xlarge_module_website::model::Redirect {
                    from_path: "/old".into(),
                    to_path: "/shown".into(),
                    permanent: true,
                    status: 0,
                },
                xlarge_module_website::model::Redirect {
                    from_path: "/soon".into(),
                    to_path: "/shown".into(),
                    permanent: false,
                    status: 0,
                },
            ],
        },
    )
    .await
    .expect("redirects");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/sitemap.xml", "en").await;
    assert_eq!(status, 200);
    assert!(
        content_type.starts_with("application/xml"),
        "{content_type}"
    );
    assert!(body.contains("<loc>/shown</loc>"), "{body}");
    assert!(!body.contains("hidden"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/robots.txt", "en").await;
    assert_eq!(status, 200);
    assert!(content_type.starts_with("text/plain"), "{content_type}");
    assert!(body.contains("Allow: /shown\n"), "{body}");
    assert!(body.contains("Sitemap: /sitemap.xml\n"), "{body}");
    assert!(!body.contains("hidden"), "{body}");

    let (status, location) = located(&app, "acme.sites.test", "/old").await;
    assert_eq!(status, 301);
    assert_eq!(location, "/shown");
    let (status, location) = located(&app, "acme.sites.test", "/soon").await;
    assert_eq!(status, 302);
    assert_eq!(location, "/shown");

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/hidden", "en").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);
}

/// A published page on the site host is HTML, with its theme and its
/// blocks. The home page is the empty slug. A draft stays the 404 page.
#[tokio::test]
async fn a_published_page_is_served_as_html() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    xlarge_module_website::actions::save_site(
        &xlarge_platform::site_host::Hosts::on(&db, &tenant)
            .await
            .expect("the hosts"),
        &handle,
        xlarge_module_website::model::SiteChange {
            title: "Acme".into(),
            theme: Some("paper".into()),
            ..xlarge_module_website::model::SiteChange::default()
        },
    )
    .await
    .expect("the site");
    let home = xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: String::new(),
            title: "Home".into(),
        },
    )
    .await
    .expect("the home page");
    let with_blocks = xlarge_module_website::actions::save_blocks(
        &handle,
        xlarge_module_website::model::BlocksSave {
            id: home.id.clone(),
            version: home.version,
            blocks: vec![
                xlarge_module_website::model::BlockInput {
                    kind: "heading".into(),
                    body: serde_json::json!({ "text": "Welcome", "level": 1 }),
                },
                xlarge_module_website::model::BlockInput {
                    kind: "form".into(),
                    body: serde_json::json!({}),
                },
            ],
        },
    )
    .await
    .expect("blocks");
    xlarge_module_website::actions::update(
        &handle,
        &home.id,
        xlarge_module_website::model::PageChange {
            version: with_blocks.version,
            published: Some(true),
            ..xlarge_module_website::model::PageChange::default()
        },
    )
    .await
    .expect("published");
    let draft = xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "draft".into(),
            title: "Draft".into(),
        },
    )
    .await
    .expect("a draft");
    assert!(!draft.published);
    let api = api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    );
    let app = app_router(api.clone());

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/", "en").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(
        !body.contains("href=\"/chat\""),
        "a site without live chat draws no button: {body}"
    );
    let (status, _, widget) = send(&app, "GET", "acme.sites.test", "/chat/widget.js", "en").await;
    assert_eq!(status, 404, "{widget}");

    xlarge_platform::tenant::create(
        &api.db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    xlarge_platform::entitlement::grant(&api.db, "acme", "livechat", None, None)
        .await
        .expect("live chat");
    xlarge_module_livechat::migrate(&handle)
        .await
        .expect("the chat schema");
    let (status, _, body) = send(&app, "GET", "acme.sites.test", "/", "en").await;
    assert_eq!(status, 200);
    assert!(body.contains("href=\"/chat\""), "{body}");
    let (status, content_type, widget) =
        send(&app, "GET", "acme.sites.test", "/chat/widget.js", "en").await;
    assert_eq!(status, 200, "{widget}");
    assert!(
        content_type.starts_with("application/javascript"),
        "{content_type}"
    );
    assert!(widget.contains("a.href = '/chat'"), "{widget}");
    assert!(body.contains("data-theme=\"paper\""), "{body}");
    assert!(body.contains("#3f2e22"), "{body}");
    assert!(body.contains("<h1>Welcome</h1>"), "{body}");
    assert!(body.contains("<title>Home</title>"), "{body}");
    assert!(body.contains("action=\"/form/inquiry\""), "{body}");
    assert!(body.contains("name=\"captcha\""), "{body}");
    assert!(body.contains("name=\"captcha_token\""), "{body}");
    assert!(body.contains("plus"), "{body}");
    assert!(!body.contains("recaptcha"), "{body}");
    assert!(!body.contains("google.com"), "{body}");
    assert!(body.contains("/fonts/site.woff2"), "{body}");
    assert!(!body.contains("fonts.googleapis.com"), "{body}");
    assert!(!body.contains("fonts.gstatic.com"), "{body}");

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/draft", "tr").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);
    // turkish-on-purpose: a draft is the Turkish reader's 404, in the Turkish dictionary's words.
    assert!(body.contains("Sayfa bulunamadı"), "{body}");
}

/// The read API is JSON on the site host. It names published pages and the
/// menu, and one published page. A draft is absent from both.
#[tokio::test]
async fn the_read_api_serves_published_pages_and_the_menu() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    let about = xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "about".into(),
            title: "About".into(),
        },
    )
    .await
    .expect("about");
    let saved = xlarge_module_website::actions::save_blocks(
        &handle,
        xlarge_module_website::model::BlocksSave {
            id: about.id.clone(),
            version: about.version,
            blocks: vec![xlarge_module_website::model::BlockInput {
                kind: "heading".into(),
                body: serde_json::json!({ "text": "Welcome", "level": 1 }),
            }],
        },
    )
    .await
    .expect("blocks");
    xlarge_module_website::actions::update(
        &handle,
        &about.id,
        xlarge_module_website::model::PageChange {
            version: saved.version,
            published: Some(true),
            ..xlarge_module_website::model::PageChange::default()
        },
    )
    .await
    .expect("published");
    xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "draft".into(),
            title: "Draft".into(),
        },
    )
    .await
    .expect("a draft");
    xlarge_module_website::actions::save_menu(
        &handle,
        xlarge_module_website::model::MenuSave {
            items: vec![xlarge_module_website::model::MenuItem {
                label: "About".into(),
                path: "/about".into(),
                new_window: false,
                mega: false,
            }],
        },
    )
    .await
    .expect("the menu");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/api/site", "en").await;
    assert_eq!(status, 200);
    assert!(
        content_type.starts_with("application/json"),
        "{content_type}"
    );
    assert!(body.contains("\"slug\":\"about\""), "{body}");
    assert!(body.contains("\"path\":\"/about\""), "{body}");
    assert!(body.contains("\"label\":\"About\""), "{body}");
    assert!(!body.contains("draft"), "{body}");
    assert!(!body.contains("Draft"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/api/page/about", "en").await;
    assert_eq!(status, 200);
    assert!(
        content_type.starts_with("application/json"),
        "{content_type}"
    );
    assert!(body.contains("\"title\":\"About\""), "{body}");
    assert!(body.contains("\"text\":\"Welcome\""), "{body}");
    assert!(!body.contains("<script"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/api/page/draft", "en").await;
    assert_eq!(status, 404);
    assert!(
        content_type.starts_with("application/json"),
        "{content_type}"
    );
    assert!(body.contains("website.not_found"), "{body}");
    assert!(!body.contains("Draft"), "{body}");
}
