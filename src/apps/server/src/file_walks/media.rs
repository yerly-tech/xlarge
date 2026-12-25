//! Media played in place: a video by byte range, a PDF inline, and HTML refused even when it claims to be a video.
#![cfg(test)]

use crate::walk_helpers::*;

async fn taken(server: &Fixture, request: Request<Body>) -> (u16, axum::http::HeaderMap, Vec<u8>) {
    let response = server
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body")
        .to_vec();
    (status, headers, bytes)
}

fn header<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

/// An MP4 plays with one byte range and a PDF opens in place. HTML that
/// claims to be a video is refused and not stored. The ordinary route still
/// hands a file over as a download (spec 168).
#[tokio::test]
async fn a_video_lesson_plays_in_place_and_html_is_still_refused() {
    let server = ready().await;
    let token = server.owner().await;
    let prefix = xlarge_platform::files::prefix_of(&server.tenant);
    let mp4: &[u8] = b"\x00\x00\x00\x18ftypisom\x00\x00";

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/media")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "video/mp4")
            .header("x-file-name", "drill.mp4")
            .body(Body::from(mp4))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let attached: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(attached["contentType"], "video/mp4");
    let id = attached["id"].as_str().expect("an id");

    let (status, headers, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{id}"))
            .header("authorization", format!("Bearer {token}"))
            .header("range", "bytes=4-7")
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 206, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(bytes, b"ftyp");
    assert_eq!(header(&headers, "content-type"), "video/mp4");
    assert_eq!(
        header(&headers, "content-range"),
        format!("bytes 4-7/{}", mp4.len())
    );
    assert!(header(&headers, "content-disposition").starts_with("inline;"));
    assert_eq!(header(&headers, "x-content-type-options"), "nosniff");
    assert_eq!(header(&headers, "accept-ranges"), "bytes");

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/files")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/pdf")
            .header("x-file-name", "notes.pdf")
            .body(Body::from("%PDF-1.7\nnotes"))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let pdf: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    let pdf_id = pdf["id"].as_str().expect("an id");
    let (status, headers, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{pdf_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(&bytes[..], b"%PDF-1.7\nnotes");
    assert_eq!(header(&headers, "content-type"), "application/pdf");
    assert!(header(&headers, "content-disposition").starts_with("inline;"));
    assert_eq!(header(&headers, "x-content-type-options"), "nosniff");
    let (status, headers, _) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/files/{pdf_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(header(&headers, "content-disposition").starts_with("attachment;"));

    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .method("POST")
            .uri("/api/v1/files")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "text/plain")
            .header("x-file-name", "note.txt")
            .body(Body::from("just words"))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let note: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    let note_id = note["id"].as_str().expect("an id");
    let (status, _, bytes) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/media/{note_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 404);
    let refused: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(refused["code"], "files.not_played");
    let (status, headers, _) = taken(
        &server,
        Request::builder()
            .uri(format!("/api/v1/files/{note_id}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(header(&headers, "content-disposition").starts_with("attachment;"));

    let before = server.files.keys(&prefix).await.expect("keys").len();
    for (name, claimed, body) in [
        (
            "page.mp4",
            "video/mp4",
            &b"<!DOCTYPE html><script>alert(1)</script>"[..],
        ),
        ("notes.mp4", "video/mp4", b"%PDF-1.7\nnot a video"),
    ] {
        let (status, _, bytes) = taken(
            &server,
            Request::builder()
                .method("POST")
                .uri("/api/v1/media")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", claimed)
                .header("x-file-name", name)
                .body(Body::from(body))
                .expect("a request"),
        )
        .await;
        assert_eq!(status, 400, "{name}: {}", String::from_utf8_lossy(&bytes));
        let refused: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(refused["code"], "files.type_not_allowed", "{name}");
    }
    let after = server.files.keys(&prefix).await.expect("keys").len();
    assert_eq!(before, after, "a refused video left its bytes behind");
}
