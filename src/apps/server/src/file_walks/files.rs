//! Files in: uploads, attachments, their names and keys, who may remove one and how it comes back.
#![cfg(test)]

use crate::walk_helpers::*;

#[tokio::test]
async fn a_file_too_large_to_take_is_refused_with_the_limit_in_words() {
    let server = ready().await;
    let token = server.owner().await;
    let too_much = vec![b'x'; MOST_BYTES + 1];
    let (status, answer) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("x-file-name", "huge.bin")
                .body(Body::from(too_much))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 413, "{answer}");
    assert_eq!(answer["code"], "files.too_large");
    assert_eq!(answer["params"]["most"], "25");
}

#[tokio::test]
async fn a_file_goes_in_at_the_door_and_comes_back_through_the_registry() {
    let server = ready().await;
    let token = server.owner().await;

    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/pdf")
                .header("x-file-name", "report.pdf")
                .header("x-file-about", "partner:one")
                .body(Body::from("%PDF-1.7\nthe signed report"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let attached: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(attached["name"], "report.pdf");
    assert_eq!(attached["size"], 26);
    // xlarge's answer to what an upload is: the type its bytes say
    // (spec 021) and the record as it was sent (spec 012).
    assert_eq!(attached["contentType"], "application/pdf");
    assert_eq!(attached["about"], "partner:one");

    // It is in the chain, because it went through the registry like
    // everything else that changes anything.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    assert!(
        entries.iter().any(|entry| entry.action == "files.attach"),
        "a file arriving is a change somebody made"
    );

    // And it comes back byte for byte.
    let id = attached["id"].as_str().expect("an id");
    let (status, _) = server
        .get(&format!("/api/v1/files/{id}"), Some(&token))
        .await;
    assert_eq!(status, 200);
    // As the type it was stored with, which a browser is told not to
    // second-guess: a picture that is really a page is never run as one
    // (Yerly's audit, 2026-09-29).
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(
        response
            .headers()
            .get("x-content-type-options")
            .and_then(|value| value.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/pdf")
    );
    // Always a download, never shown in place (spec 021).
    assert!(
        response
            .headers()
            .get("content-disposition")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("attachment;")),
        "a file is handed over as a download"
    );

    // A page is not kept, whatever it is called or claims to be: it would
    // run on the product's own origin (the company, spec 021).
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);
    let before = server.files.keys(&prefix).await.expect("keys").len();
    for (claimed, name, bytes) in [
        (
            "text/html",
            "page.html",
            &b"<!DOCTYPE html><script>alert(1)</script>"[..],
        ),
        (
            "image/png",
            "logo.png",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>",
        ),
        (
            "application/pdf",
            "report.pdf",
            b"<html><body>not a pdf</body></html>",
        ),
    ] {
        let (status, answer) = server
            .send_json(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/files")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", claimed)
                    .header("x-file-name", name)
                    .body(Body::from(bytes.to_vec()))
                    .expect("a request"),
            )
            .await;
        assert_eq!(status, 400, "{name}: {answer}");
        assert_eq!(answer["code"], "files.type_not_allowed", "{name}");
    }
    assert_eq!(
        server.files.keys(&prefix).await.expect("keys").len(),
        before,
        "nothing of a refused page was kept"
    );
    // Text is kept as text, and still handed over as a download: a note
    // that mentions a tag is never drawn as a page.
    let (status, note) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "text/html")
                .header("x-file-name", "note.html")
                .body(Body::from("Bring the samples by noon."))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{note}");
    assert_eq!(note["contentType"], "text/plain");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/files/{}",
                    note["id"].as_str().expect("an id")
                ))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    assert_eq!(header("content-type").as_deref(), Some("text/plain"));
    assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"));
    assert!(header("content-disposition").is_some_and(|value| value.starts_with("attachment;")));

    // Anybody signed in who may read files reads it, and the list of
    // files is open: xlarge's answers to who reads a file (spec 012).
    let staff = server.joins(Role::Staff).await;
    let (status, body) = server
        .get(&format!("/api/v1/files/{id}"), Some(&staff))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.list", "context": {} }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    // A stranger gets neither end of it.
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .body(Body::from("mine now"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 401);
    let (status, _) = server.get(&format!("/api/v1/files/{id}"), None).await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn an_upload_that_is_refused_leaves_no_bytes_behind() {
    let server = ready().await;
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);

    // Refused before a byte is kept: somebody who may only look.
    let staff = server.joins(Role::Staff).await;
    let (status, answer) = server
        .send_json(an_upload(&staff, "report.pdf", None))
        .await;
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], "action.not_allowed");
    assert!(
        server.files.keys(&prefix).await.expect("keys").is_empty(),
        "nothing was kept"
    );

    // Refused after the bytes arrived: a retention the product does not know.
    let owner = server.owner().await;
    let (status, answer) = server
        .send_json(an_upload(
            &owner,
            "report.pdf",
            Some(("x-file-retention", "forever-and-a-day")),
        ))
        .await;
    assert_eq!(status, 400, "{answer}");
    assert!(
        server.files.keys(&prefix).await.expect("keys").is_empty(),
        "the bytes that came in for it went back out"
    );

    // And one that is taken keeps exactly one copy.
    let (status, answer) = server
        .send_json(an_upload(&owner, "report.pdf", None))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(server.files.keys(&prefix).await.expect("keys").len(), 1);
}

/// An ordinary attachment is the uploader's: another operator cannot delete
/// it just because they hold `files.write`. A manager or the owner still can.
#[tokio::test]
async fn an_operator_cannot_remove_another_persons_file() {
    let server = ready().await;
    let first = server.joins_as("first@example.com", Role::Operator).await;
    let second = server.joins_as("second@example.com", Role::Operator).await;
    let manager = server.joins_as("manager@example.com", Role::Manager).await;
    let (status, attached) = server
        .send_json(an_upload(&first, "receipt.pdf", None))
        .await;
    assert_eq!(status, 200, "{attached}");
    let id = attached["id"].as_str().expect("an id").to_string();

    let (status, refused) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.remove",
                                "context": { "id": id } }),
            Some(&second),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "files.not_the_uploader", "{refused}");
    let (status, row) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.get",
                                "context": { "id": id } }),
            Some(&second),
        )
        .await;
    assert_eq!(status, 200, "the file is still there: {row}");

    let (status, removed) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.remove",
                                "context": { "id": id } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{removed}");
    assert_eq!(removed["removed"], true, "{removed}");
}

#[tokio::test]
async fn a_file_keeps_a_turkish_name_there_and_back() {
    let server = ready().await;
    let owner = server.owner().await;
    // What a browser sends for "rapor-\u{e7}\u{131}kt\u{131}.pdf", written as escapes
    // here because source is English: a header cannot carry it raw.
    let (status, attached) = server
        .send_json(an_upload(&owner, "rapor-%C3%A7%C4%B1kt%C4%B1.pdf", None))
        .await;
    assert_eq!(status, 200, "{attached}");
    assert_eq!(attached["name"], "rapor-\u{e7}\u{131}kt\u{131}.pdf");

    let id = attached["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let named = response
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .expect("a name that is plain text")
        .to_string();
    assert!(
        named.contains("filename*=UTF-8''rapor-%C3%A7%C4%B1kt%C4%B1.pdf"),
        "{named}"
    );
    assert!(named.contains("filename=\"rapor-__kt_.pdf\""), "{named}");
}

#[tokio::test]
async fn a_file_name_cannot_write_a_header_of_its_own() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, attached) = server
        .send_json(an_upload(
            &owner,
            "a.pdf%0D%0ASet-Cookie:%20session=theirs",
            None,
        ))
        .await;
    assert_eq!(status, 200, "{attached}");

    let id = attached["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200, "the file still downloads");
    assert!(response.headers().get("set-cookie").is_none());
    let named = response.headers()["content-disposition"]
        .to_str()
        .expect("text");
    assert!(!named.contains('\r') && !named.contains('\n'), "{named}");
}

#[tokio::test]
async fn one_file_is_asked_for_by_its_id() {
    let server = ready().await;
    let owner = server.owner().await;
    let (_, attached) = server
        .send_json(an_upload(&owner, "report.pdf", None))
        .await;
    let id = attached["id"].as_str().expect("an id");

    let (status, row) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "files.get", "context": { "id": id } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{row}");
    assert_eq!(row["name"], "report.pdf");

    let (status, answer) = server
        .get("/api/v1/files/01M2KZZZZZZZZZZZZZZZZZZZZZ", Some(&owner))
        .await;
    assert_eq!(status, 404, "{answer}");
    assert_eq!(answer["code"], "files.not_found");
}

#[tokio::test]
async fn a_file_key_belonging_to_another_tenant_is_refused() {
    let server = ready().await;
    let token = server.owner().await;

    // The action is what records a file, and it checks that the key is in
    // this tenant's own space rather than trusting whoever called it.
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "files.attach",
                "context": {
                    "key": "tenants/globex/a-file-of-theirs",
                    "name": "theirs.pdf"
                }
            }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "files.not_yours");
}

#[tokio::test]
async fn a_kept_files_own_key_is_refused_and_the_file_stays() {
    let server = ready().await;
    let token = server.owner().await;
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/pdf")
                .header("x-file-name", "report.pdf")
                .body(Body::from("%PDF-1.7\nthe signed report"))
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let kept: serde_json::Value = serde_json::from_slice(&bytes).expect("json");

    // Its own key, in this workspace's space, named to the action that
    // sweeps up the key it is handed (Yerly's audit, 2026-10-05), with the
    // type its bytes say, so that the door's rule lets it through.
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "files.attach",
                "context": { "key": kept["key"], "name": "again.pdf",
                    "contentType": "application/pdf" }
            }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "files.already_attached");

    // And the file is still there, byte for byte.
    let id = kept["id"].as_str().expect("an id");
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/files/{id}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    assert_eq!(&bytes[..], b"%PDF-1.7\nthe signed report");
}
