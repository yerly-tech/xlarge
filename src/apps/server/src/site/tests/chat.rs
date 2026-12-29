//! The site's live chat as a stranger reaches it.

use super::*;

/// A chat-enabled site, its workspace and the app in front of it.
async fn chat_site() -> (Router, xlarge_platform::db::Handle) {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    chat_site_in(db).await
}

async fn chat_site_in(db: xlarge_platform::db::Db) -> (Router, xlarge_platform::db::Handle) {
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
    xlarge_platform::entitlement::grant(&db, "acme", "livechat", None, None)
        .await
        .expect("live chat");
    let handle = db
        .tenant(&TenantId::parse("acme").expect("a key"))
        .await
        .expect("the handle");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_livechat::migrate(&handle)
        .await
        .expect("the chat schema");
    session_for(
        &handle,
        "olga@example.com",
        xlarge_platform::identity::Role::Owner,
    )
    .await;
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    (app, handle)
}

/// A form posted to the chat, with the visitor's token when there is one.
/// The status, the token the answer carries, and the page.
async fn chat_post(
    app: &Router,
    path: &str,
    token: Option<&str>,
    form: &str,
) -> (u16, Option<String>, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "acme.sites.test")
        .header("accept-language", "en")
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some(token) = token {
        request = request.header("x-livechat-token", token);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(Body::from(form.to_string()))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let token = response
        .headers()
        .get("x-livechat-token")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, token, String::from_utf8_lossy(&bytes).to_string())
}

async fn mails(handle: &xlarge_platform::db::Handle, kind: &str) -> Vec<String> {
    let mut found = handle
        .conn()
        .query("SELECT body, created_at FROM mail WHERE kind = $kind ORDER BY created_at")
        .bind(("kind", kind.to_string()))
        .await
        .expect("the mail");
    let rows: Vec<serde_json::Value> = found.take(0).expect("rows");
    rows.iter()
        .filter_map(|row| row["body"].as_str().map(str::to_string))
        .collect()
}

/// `/chat/transcript` mails nothing a visitor wrote to an address nobody
/// proved: the address is mailed a link first, and the words go only once
/// the link is posted from the page it opens.
#[tokio::test]
async fn a_stranger_s_transcript_goes_only_to_a_proved_address() {
    let (app, handle) = chat_site().await;
    let (status, token, body) = chat_post(
        &app,
        "/chat/open",
        None,
        "email=someone%40example.com&text=Cheap+pills+at+spam.example",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let token = token.expect("the visitor's token");
    let (status, _, body) = chat_post(&app, "/chat/transcript", Some(&token), "").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("We mailed you a link"), "{body}");
    assert!(
        mails(&handle, "livechat_transcript").await.is_empty(),
        "the words went to an address nobody proved"
    );
    let proofs = mails(&handle, "livechat_proof").await;
    assert_eq!(proofs.len(), 1, "{proofs:?}");
    assert!(!proofs[0].contains("spam.example"), "{proofs:?}");
    let mark = "https://acme.sites.test/chat/transcript/confirm?t=";
    let secret = proofs[0]
        .split(mark)
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a link")
        .to_string();

    // Opening the link is a page with a button: a mail scanner that follows
    // links sends nothing.
    let (status, _, page) = send(
        &app,
        "GET",
        "acme.sites.test",
        &format!("/chat/transcript/confirm?t={secret}"),
        "en",
    )
    .await;
    assert_eq!(status, 200, "{page}");
    assert!(page.contains(&format!("value=\"{secret}\"")), "{page}");
    assert!(mails(&handle, "livechat_transcript").await.is_empty());

    let (status, _, body) = chat_post(
        &app,
        "/chat/transcript/confirm",
        None,
        &format!("t={secret}"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("The transcript is on its way."), "{body}");
    let words = mails(&handle, "livechat_transcript").await;
    assert_eq!(words.len(), 1, "{words:?}");
    let (status, _, _) = chat_post(
        &app,
        "/chat/transcript/confirm",
        None,
        &format!("t={secret}"),
    )
    .await;
    assert_eq!(status, 404, "a link is spent once");
}

/// A stranger's chat is live chat's own table, and the page they write it on
/// calls no action. While live chat is read-only nothing of it is stored.
#[tokio::test]
async fn a_stranger_opens_no_chat_while_live_chat_is_read_only() {
    crate::modules::install();
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    let (app, handle) = chat_site_in(db.clone()).await;
    let platform = db.platform().await.expect("the platform");
    let chat = ["livechat".to_string()];
    let kept = async || -> i64 {
        let mut found = handle
            .conn()
            .query("RETURN count(SELECT id FROM livechat_conversation)")
            .await
            .expect("a question");
        let count: Option<i64> = found.take(0).expect("a number");
        count.unwrap_or(0)
    };

    xlarge_platform::entitlement::mark_read_only(&platform, "acme", &chat)
        .await
        .expect("read-only");
    let (status, token, body) = chat_post(&app, "/chat/open", None, "text=Hello").await;
    assert_eq!(status, 400, "{body}");
    assert!(token.is_none(), "a token of nothing");
    assert_eq!(kept().await, 0);

    xlarge_platform::entitlement::clear_read_only_in(&platform, "acme", &chat)
        .await
        .expect("open again");
    let (status, _, body) = chat_post(&app, "/chat/open", None, "text=Hello").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(kept().await, 1);
}
