//! Job applications.

use super::*;

/// A published posting is a page. Applying writes an applicant on the
/// opening it names. A draft, a bad email and a closed opening are the
/// same 404, and none of them adds an applicant. No file is asked.
#[tokio::test]
async fn an_application_becomes_an_applicant() {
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
    xlarge_module_departments::migrate(&handle)
        .await
        .expect("departments");
    xlarge_module_employees::migrate(&handle)
        .await
        .expect("employees");
    xlarge_module_recruitment::migrate(&handle)
        .await
        .expect("recruitment");
    xlarge_module_recruitment::hiring::sow(&handle)
        .await
        .expect("stages");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    for module in ["website", "recruitment"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None)
            .await
            .expect("a grant");
    }
    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await
    .expect("the machine");
    let opening = xlarge_module_recruitment::hiring::create_opening(
        &ctx,
        xlarge_module_recruitment::model::NewOpening {
            title: "Glass blower".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await
    .expect("an opening");
    let kiln = xlarge_module_website::jobs::create_posting(
        &handle,
        xlarge_module_website::model::NewPosting {
            position: "Kiln hand".into(),
            slug: "kiln".into(),
            description: None,
            opening: opening.row.id.clone(),
        },
    )
    .await
    .expect("a draft");
    let _ = kiln;
    let glass = xlarge_module_website::jobs::create_posting(
        &handle,
        xlarge_module_website::model::NewPosting {
            position: "Glass blower".into(),
            slug: "glass-blower".into(),
            description: Some("Hold the pipe".into()),
            opening: opening.row.id.clone(),
        },
    )
    .await
    .expect("a posting");
    xlarge_module_website::jobs::update_posting(
        &handle,
        &glass.id,
        xlarge_module_website::model::PostingChange {
            version: glass.version,
            published: Some(true),
            ..xlarge_module_website::model::PostingChange::default()
        },
    )
    .await
    .expect("published");
    let platform = db.platform().await.expect("the platform");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) = send_editor(&app, "GET", "/jobs", None, None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Glass blower"), "{body}");
    assert!(!body.contains("Kiln hand"), "{body}");
    let (status, _, _) = send_editor(&app, "GET", "/jobs/kiln", None, None).await;
    assert_eq!(status, 404);
    let (status, content_type, body) =
        send_editor(&app, "GET", "/jobs/glass-blower", None, None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Hold the pipe"), "{body}");
    assert!(body.contains("name=\"name\""), "{body}");
    assert!(body.contains("name=\"email\""), "{body}");
    assert!(body.contains("name=\"phone\""), "{body}");
    assert!(body.contains("name=\"notes\""), "{body}");
    assert!(body.contains("enctype=\"multipart/form-data\""), "{body}");
    assert!(body.contains("name=\"cv\""), "{body}");
    assert!(body.contains("type=\"file\""), "{body}");
    assert!(body.contains("/jobs/glass-blower/apply"), "{body}");

    let bad = "intent=apply&name=Ada%20Glass&email=not-an-email";
    let (status, _, _) = send_editor(&app, "POST", "/jobs/glass-blower", None, Some(bad)).await;
    assert_eq!(status, 404);
    let (status, _, _) = send_editor(
        &app,
        "POST",
        "/jobs/kiln",
        None,
        Some("intent=apply&name=Ada%20Glass&email=ada@example.com"),
    )
    .await;
    assert_eq!(status, 404);

    let form = format!(
        "intent=apply&name={}&email={}&phone={}&notes={}",
        form_escape("Ada Glass"),
        form_escape("ada@example.com"),
        form_escape("0555 000 00 00"),
        form_escape("Weekdays"),
    );
    let (status, content_type, body) =
        send_editor(&app, "POST", "/jobs/glass-blower", None, Some(&form)).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Application received."), "{body}");
    assert!(!body.contains("ada@example.com"), "{body}");
    let rows = applicants(&handle).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], "Ada Glass");
    assert_eq!(rows[0]["email"], "ada@example.com");
    assert_eq!(rows[0]["phone"], "0555 000 00 00");
    assert_eq!(rows[0]["notes"], "Weekdays");
    assert!(rows[0]["cv"].is_null(), "{rows:?}");
    let chain = xlarge_platform::audit::all(&handle)
        .await
        .expect("the chain");
    assert!(
        chain
            .iter()
            .any(|entry| entry.action == "recruitment.add_applicant"),
        "{chain:?}"
    );

    // A CV arrives in a multipart body and is kept about the applicant.
    let (content_type, body) = multipart(
        &[
            ("intent", "apply"),
            ("name", "Ada Two"),
            ("email", "ada2@example.com"),
        ],
        Some((
            "cv",
            "cv.pdf",
            "application/pdf",
            b"%PDF-1.7\nAda Two's curriculum vitae\n%%EOF",
        )),
    );
    let (status, page_type, page) =
        send_multipart(&app, "/jobs/glass-blower/apply", &content_type, body).await;
    assert_eq!(status, 200, "{page}");
    site_page(&page, &page_type);
    assert!(page.contains("Application received."), "{page}");
    let rows = applicants(&handle).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    let with_cv = rows
        .iter()
        .find(|row| !row["cv"].is_null())
        .expect("the applicant with a CV");
    let cv_id = with_cv["cv"].as_str().expect("an attachment id");
    let mut kept = handle
        .conn()
        .query("SELECT name, content_type, size, about FROM type::record('attachment', $id)")
        .bind(("id", cv_id.to_string()))
        .await
        .expect("the attachment");
    let kept: Option<serde_json::Value> = kept.take(0).expect("the row");
    let kept = kept.expect("the attachment row");
    assert_eq!(kept["name"], "cv.pdf");
    assert_eq!(kept["content_type"], "application/pdf");
    assert_eq!(
        kept["about"],
        format!("applicant:{}", with_cv["id"].as_str().expect("an id"))
    );

    // A file that is not a PDF or DOCX, and one over the limit, are the
    // same 404 as a missing page and add no applicant.
    let (content_type, body) = multipart(
        &[("intent", "apply"), ("name", "Script Kiddie")],
        Some(("cv", "cv.html", "text/html", b"<html>not a cv</html>")),
    );
    let (status, _, _) =
        send_multipart(&app, "/jobs/glass-blower/apply", &content_type, body).await;
    assert_eq!(status, 404);
    assert_eq!(applicants(&handle).await.len(), 2);

    let mut over = b"%PDF-1.7\n".to_vec();
    over.resize(2 * 1024 * 1024 + 1, b'x');
    let (content_type, body) = multipart(
        &[("intent", "apply"), ("name", "Heavy File")],
        Some(("cv", "cv.pdf", "application/pdf", &over)),
    );
    let (status, _, _) =
        send_multipart(&app, "/jobs/glass-blower/apply", &content_type, body).await;
    assert_eq!(status, 404);
    assert_eq!(applicants(&handle).await.len(), 2);

    // A recruitment module that is read-only, as the end of a trial leaves
    // it, and one that is switched off keep no application.
    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &["recruitment".to_string()])
        .await
        .expect("read-only");
    let (status, _, _) = send_editor(&app, "POST", "/jobs/glass-blower", None, Some(&form)).await;
    assert_eq!(status, 404);
    assert_eq!(applicants(&handle).await.len(), 2);
    xlarge_platform::entitlement::clear_read_only_in(
        &platform,
        "acme",
        &["recruitment".to_string()],
    )
    .await
    .expect("open again");
    xlarge_platform::entitlement::revoke_in(&platform, "acme", "recruitment")
        .await
        .expect("off");
    let (status, _, _) = send_editor(&app, "POST", "/jobs/glass-blower", None, Some(&form)).await;
    assert_eq!(status, 404);
    assert_eq!(applicants(&handle).await.len(), 2);

    xlarge_module_recruitment::hiring::close_opening(
        &ctx,
        xlarge_module_recruitment::model::At {
            id: opening.row.id.clone(),
            version: opening.row.version,
        },
    )
    .await
    .expect("closed");
    let (status, _, _) = send_editor(&app, "POST", "/jobs/glass-blower", None, Some(&form)).await;
    assert_eq!(status, 404);
    assert_eq!(applicants(&handle).await.len(), 2);

    let (status, _, body) = send(&app, "GET", "acme.sites.test", "/sitemap.xml", "en").await;
    assert_eq!(status, 200);
    assert!(body.contains("<loc>/jobs</loc>"), "{body}");
    assert!(body.contains("<loc>/jobs/glass-blower</loc>"), "{body}");
    assert!(!body.contains("kiln"), "{body}");
}

async fn applicants(handle: &xlarge_platform::db::Handle) -> Vec<serde_json::Value> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, name, email, phone, notes, cv FROM applicant")
        .await
        .expect("applicants")
        .check()
        .expect("the rows");
    response.take(0).expect("decoded")
}
