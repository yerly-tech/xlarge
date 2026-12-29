//! The block editor.

use super::*;

/// The editor is a form on the site host. A writer sees it. A stranger,
/// a reader, a portal session and an owner who is only looking get the
/// same 404. Saving writes the blocks the public page is drawn from.
#[tokio::test]
async fn the_editor_is_a_form_for_someone_who_may_write() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    // A workspace the door opens, with the website granted: a save is the
    // registry's, as the person.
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
    grant_with_needs(&db, "website").await;
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    let page = xlarge_module_website::actions::create(
        &handle,
        xlarge_module_website::model::NewPage {
            slug: "about".into(),
            title: "About".into(),
        },
    )
    .await
    .expect("a page");
    let writer = session_for(
        &handle,
        "editor@acme.test",
        xlarge_platform::identity::Role::Operator,
    )
    .await;
    let reader = session_for(
        &handle,
        "reader@acme.test",
        xlarge_platform::identity::Role::Staff,
    )
    .await;
    let owner = xlarge_platform::identity::create_user(
        &handle,
        xlarge_platform::identity::NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: xlarge_platform::identity::Role::Owner,
            password: None,
        },
    )
    .await
    .expect("an owner");
    let looking = match xlarge_platform::identity::sign_in_vouched_for(&handle, &owner)
        .await
        .expect("the owner's session")
    {
        xlarge_platform::identity::Opened::Session(grant) => grant.token,
        xlarge_platform::identity::Opened::Waiting(_) => panic!("no second step is asked"),
    };
    handle
        .conn()
        .query("UPDATE session SET view_only = true WHERE user = type::record('app_user', $id)")
        .bind(("id", owner.id.clone()))
        .await
        .expect("marked")
        .check()
        .expect("the session is view only");
    let (portal, _) = xlarge_platform::identity::open_portal_session(&handle, "partner:ada")
        .await
        .expect("a portal session");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let path = format!("/edit/{}", page.id);

    let (status, content_type, body) = send_editor(&app, "GET", &path, Some(&writer), None).await;
    assert_eq!(status, 200, "{body}");
    assert!(content_type.starts_with("text/html"), "{content_type}");
    assert!(body.contains("Add a block"), "{body}");
    assert!(body.contains("About"), "{body}");
    assert_eq!(body.matches("<script").count(), 1, "{body}");
    assert!(body.contains(&writer), "the editor hands the session back");
    let lower = body.to_ascii_lowercase();
    for banned in ["sortable", "draggable", "dragula", "react", "vue"] {
        assert!(!lower.contains(banned), "{banned}");
    }

    for token in [
        None,
        Some(reader.as_str()),
        Some(looking.as_str()),
        Some(portal.as_str()),
    ] {
        let (status, content_type, body) = send_editor(&app, "GET", &path, token, None).await;
        assert_eq!(status, 404, "{body}");
        site_page(&body, &content_type);
        assert!(!body.contains("Add a block"), "{body}");
        if let Some(token) = token {
            assert!(!body.contains(token), "a refusal does not echo the session");
        }
    }

    let (status, _, body) = send_editor(&app, "GET", "/about", None, None).await;
    assert_eq!(status, 404, "{body}");

    let form = format!(
        "version={}&intent=save&kind_0=heading&text_0=Welcome&level_0=1",
        page.version
    );
    let (status, _, body) = send_editor(&app, "POST", &path, Some(&writer), Some(&form)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("value=\"Welcome\""), "{body}");
    let stored = xlarge_module_website::actions::blocks_of(&handle, &page.id)
        .await
        .expect("blocks");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].body["text"], "Welcome");
    assert!(!stored[0].body.to_string().contains(&writer));

    let saved = xlarge_module_website::actions::get(&handle, &page.id)
        .await
        .expect("the page");
    let preview = format!(
        "version={}&intent=preview&kind_0=heading&text_0=Welcome&level_0=1",
        saved.version
    );
    let (status, content_type, body) =
        send_editor(&app, "POST", &path, Some(&writer), Some(&preview)).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Welcome"), "{body}");
    assert!(
        !body.contains(&writer),
        "the preview does not carry the session"
    );
    assert!(!body.contains("id=\"editor\""), "{body}");

    let stale = format!(
        "version={}&intent=save&kind_0=heading&text_0=Other&level_0=1",
        page.version
    );
    let (status, content_type, body) =
        send_editor(&app, "POST", &path, Some(&writer), Some(&stale)).await;
    assert_eq!(status, 409, "{body}");
    site_page(&body, &content_type);
    assert!(
        body.contains("Someone else changed this while you were editing it."),
        "{body}"
    );

    let encoded = form_escape(&writer);
    let again = format!(
        "version={}&intent=save&session={encoded}&kind_0=heading&text_0=Hello&level_0=1",
        saved.version
    );
    let (status, _, body) = send_editor(&app, "POST", &path, None, Some(&again)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("value=\"Hello\""), "{body}");
    let stored = xlarge_module_website::actions::blocks_of(&handle, &page.id)
        .await
        .expect("blocks");
    assert_eq!(stored[0].body["text"], "Hello");
    assert!(!stored[0].body.to_string().contains(&writer));

    let fresh = xlarge_module_website::actions::get(&handle, &page.id)
        .await
        .expect("the page");
    xlarge_module_website::actions::update(
        &handle,
        &page.id,
        xlarge_module_website::model::PageChange {
            version: fresh.version,
            published: Some(true),
            ..xlarge_module_website::model::PageChange::default()
        },
    )
    .await
    .expect("published");
    let (status, location) = located(&app, "acme.sites.test", "/about").await;
    assert_eq!(status, 301);
    assert_eq!(location, "/en/about");
    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/en/about", "en").await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Hello"), "{body}");
    assert!(body.contains("<html lang=\"en\""), "{body}");
}
