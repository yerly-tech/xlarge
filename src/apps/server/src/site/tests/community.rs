//! The blog and the forum.

use super::*;

/// `/blog` is HTML. A draft stays off it. The feeds name only a published
/// post. A comment appears after it is approved, and the form asks our sum.
#[tokio::test]
async fn the_blog_serves_a_published_post_its_feed_and_a_moderated_comment() {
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
    let blog = xlarge_module_website::blog::create_blog(
        &handle,
        xlarge_module_website::model::NewBlog {
            name: "Notes".into(),
            slug: "Notes".into(),
            description: Some("Bench notes.".into()),
        },
    )
    .await
    .expect("a blog");
    let shown = xlarge_module_website::blog::create_post(
        &handle,
        xlarge_module_website::model::NewPost {
            blog: blog.id.clone(),
            title: "Hello".into(),
            slug: "hello".into(),
            body: "<p>Hello</p>".into(),
            tags: vec![],
            published_at: Some("2020-01-02T03:04:05Z".into()),
        },
    )
    .await
    .expect("a post");
    xlarge_module_website::blog::create_post(
        &handle,
        xlarge_module_website::model::NewPost {
            blog: blog.id,
            title: "Secret draft".into(),
            slug: "secret".into(),
            body: "<p>Secret</p>".into(),
            tags: vec![],
            published_at: None,
        },
    )
    .await
    .expect("a draft");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/blog", "en").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("Notes"), "{body}");
    assert!(body.contains("href=\"/blog/notes\""), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes", "en").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("Hello"), "{body}");
    assert!(body.contains("href=\"/blog/notes/hello\""), "{body}");
    assert!(body.contains("href=\"/blog/notes/feed\""), "{body}");
    assert!(body.contains("href=\"/blog/notes/atom\""), "{body}");
    assert!(!body.contains("Secret draft"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes/hello", "tr").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("lang=\"tr\""), "{body}");
    assert!(body.contains("Yorumlar"), "{body}");
    assert!(
        body.contains("action=\"/blog/notes/hello/comment\""),
        "{body}"
    );
    assert!(body.contains("name=\"captcha\""), "{body}");
    assert!(body.contains("name=\"captcha_token\""), "{body}");
    // turkish-on-purpose: the sum is asked in the Turkish reader's words ("plus"), the thing being measured.
    assert!(body.contains("artı"), "{body}");
    assert!(!body.contains("recaptcha"), "{body}");
    assert!(!body.contains("google.com"), "{body}");
    assert!(!body.contains("Secret"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes/secret", "en").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes/feed", "en").await;
    assert_eq!(status, 200);
    assert!(
        content_type.starts_with("application/rss+xml"),
        "{content_type}"
    );
    assert!(body.contains("<item>"), "{body}");
    assert!(body.contains("Hello"), "{body}");
    assert!(body.contains("02 Jan 2020 03:04:05 GMT"), "{body}");
    assert!(!body.contains("Secret"), "{body}");
    assert!(!body.contains("<script"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes/atom", "en").await;
    assert_eq!(status, 200);
    assert!(
        content_type.starts_with("application/atom+xml"),
        "{content_type}"
    );
    assert!(body.contains("<entry>"), "{body}");
    assert!(body.contains("Hello"), "{body}");
    assert!(!body.contains("Secret"), "{body}");

    let (status, content_type, body) = post_form(
        &app,
        "acme.sites.test",
        "/blog/notes/hello/comment",
        "en",
        "author=Ada&body=Waiting&captcha=0&captcha_token=missing",
    )
    .await;
    assert_eq!(status, 400);
    site_page(&body, &content_type);
    assert!(body.contains("That answer is not right."), "{body}");
    assert!(!body.contains("Waiting"), "{body}");

    let puzzle = xlarge_module_website::captcha::issue();
    let form = format!(
        "author=Ada&body=Waiting&captcha={}&captcha_token={}",
        puzzle.left + puzzle.right,
        puzzle.token
    );
    let (status, content_type, body) = post_form(
        &app,
        "acme.sites.test",
        "/blog/notes/hello/comment",
        "en",
        &form,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(
        body.contains("Your comment is waiting to be read."),
        "{body}"
    );
    assert!(!body.contains("Waiting"), "{body}");
    assert!(!body.contains("recaptcha"), "{body}");

    let pending = xlarge_module_website::blog::awaiting(&handle, &shown.id)
        .await
        .expect("pending");
    assert_eq!(pending.len(), 1);
    xlarge_module_website::blog::moderate(&handle, &pending[0].id, pending[0].version, "approved")
        .await
        .expect("approved");
    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/blog/notes/hello", "en").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("Ada"), "{body}");
    assert!(body.contains("Waiting"), "{body}");

    let (status, _, body) = send(&app, "GET", "acme.sites.test", "/sitemap.xml", "en").await;
    assert_eq!(status, 200);
    assert!(body.contains("<loc>/blog</loc>"), "{body}");
    assert!(body.contains("<loc>/blog/notes</loc>"), "{body}");
    assert!(body.contains("<loc>/blog/notes/hello</loc>"), "{body}");
    assert!(body.contains("<loc>/blog/notes/feed</loc>"), "{body}");
    assert!(!body.contains("secret"), "{body}");
}

/// A published forum is a page. A portal customer asks, answers and accepts.
/// A stranger and a staff session cannot post. A hidden answer leaves the page.
#[tokio::test]
async fn the_forum_is_a_page_a_customer_can_post_on() {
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
    let kiln = xlarge_module_website::forum::create_forum(
        &handle,
        xlarge_module_website::model::NewForum {
            name: "Kiln".into(),
            slug: "kiln".into(),
            description: None,
        },
    )
    .await
    .expect("a draft forum");
    let _ = kiln;
    let glass = xlarge_module_website::forum::create_forum(
        &handle,
        xlarge_module_website::model::NewForum {
            name: "Glass".into(),
            slug: "glass".into(),
            description: None,
        },
    )
    .await
    .expect("a forum");
    xlarge_module_website::forum::update_forum(
        &handle,
        &glass.id,
        xlarge_module_website::model::ForumChange {
            version: glass.version,
            published: Some(true),
            ..xlarge_module_website::model::ForumChange::default()
        },
    )
    .await
    .expect("published");
    let (ada, _) = xlarge_platform::identity::open_portal_session(&handle, "partner:ada")
        .await
        .expect("ada");
    let (bert, _) = xlarge_platform::identity::open_portal_session(&handle, "partner:bert")
        .await
        .expect("bert");
    let staff = session_for(
        &handle,
        "reader@acme.test",
        xlarge_platform::identity::Role::Staff,
    )
    .await;
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) = send_editor(&app, "GET", "/forum", None, None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Glass"), "{body}");
    assert!(!body.contains("Kiln"), "{body}");
    let (status, _, _) = send_editor(&app, "GET", "/forum/kiln", None, None).await;
    assert_eq!(status, 404);

    let (status, content_type, body) = send_editor(&app, "GET", "/forum/glass", None, None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(!body.contains("name=\"intent\""), "{body}");
    let (status, _, _) = send_editor(
        &app,
        "POST",
        "/forum/glass",
        None,
        Some("intent=ask&title=Hi&body=There"),
    )
    .await;
    assert_eq!(status, 404);
    let (status, _, _) = send_editor(
        &app,
        "POST",
        "/forum/glass",
        Some(&staff),
        Some("intent=ask&title=Hi&body=There"),
    )
    .await;
    assert_eq!(status, 404);

    let title = form_escape("How to hold it");
    let text = form_escape("Carefully <script>alert(1)</script>");
    let form = format!("intent=ask&title={title}&body={text}");
    let (status, content_type, body) =
        send_editor(&app, "POST", "/forum/glass", Some(&ada), Some(&form)).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("How to hold it"), "{body}");
    assert!(body.contains("name=\"session\""), "{body}");
    assert!(!body.contains("partner:ada"), "{body}");
    let board = xlarge_module_website::forum::board(&handle, "glass")
        .await
        .expect("the board")
        .expect("published");
    let slug = board.questions[0].slug.clone();
    let path = format!("/forum/glass/{slug}");

    let reply = form_escape("With two hands");
    let (status, _, body) = send_editor(
        &app,
        "POST",
        &path,
        Some(&bert),
        Some(&format!("intent=reply&body={reply}")),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("With two hands"), "{body}");
    assert!(!body.contains("Accept"), "{body}");

    let (status, content_type, body) = send_editor(&app, "GET", &path, Some(&ada), None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("&lt;script&gt;"), "{body}");
    assert!(body.contains("Accept"), "{body}");
    let open = xlarge_module_website::forum::thread(&handle, "glass", &slug, Some("partner:ada"))
        .await
        .expect("the thread")
        .expect("open");
    let answer = open.answers[0].id.clone();
    let form = format!("intent=accept&answer={answer}&version={}", open.version);
    let (status, _, body) = send_editor(&app, "POST", &path, Some(&ada), Some(&form)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Accepted answer"), "{body}");

    let (status, _, body) = send(&app, "GET", "acme.sites.test", "/sitemap.xml", "en").await;
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains(&format!("<loc>/forum/glass/{slug}</loc>")),
        "{body}"
    );

    xlarge_module_website::forum::hide_answer(&handle, &answer, 1, true)
        .await
        .expect("hidden");
    let (status, content_type, body) = send_editor(&app, "GET", &path, None, None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(!body.contains("With two hands"), "{body}");
    assert!(!body.contains("Accepted answer"), "{body}");
}
