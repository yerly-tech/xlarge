//! The walks of my sessions: the device each names, and signing out everywhere else.
#![cfg(test)]

use crate::walk_helpers::*;

/// Where I am signed in (spec 037): each session shows its device in two
/// words, worked out at its first use; signing out everywhere else keeps
/// the session that asked; nobody ends a session that is not theirs; and
/// the browser's own string is kept nowhere — not on the session, in the
/// chain, in a takeout or in a log line.
#[tokio::test]
async fn my_sessions_name_their_device_and_end_everywhere_else() {
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    const MARK: &str = "Agent-Marker-7c41";
    let phone = format!(
        "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
         (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1 {MARK}"
    );
    let laptop = format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/129.0 Safari/537.36 {MARK}"
    );
    let server = ready().await;
    let owner = server.owner().await;
    server.joins(Role::Operator).await;
    let signed_in = || async {
        let (_, other) = server
            .post(
                serde_json::json!({ "surfaceId": "auth.sign-in", "action": "auth.sign_in",
                    "context": { "email": "operator@example.com",
                                 "password": "a long enough password for anyone" } }),
                None,
            )
            .await;
        other["token"].as_str().expect("a token").to_string()
    };
    let on_the_phone = signed_in().await;
    let on_the_laptop = signed_in().await;
    let from = |token: &str, agent: &str, action: &str, context: serde_json::Value| {
        Request::builder()
            .method("POST")
            .uri("/api/v1/action")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", agent)
            .body(Body::from(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                    .to_string(),
            ))
            .expect("a request")
    };
    // Each first used from its own device.
    let (status, _) = server
        .send_json(from(
            &on_the_laptop,
            &laptop,
            "shell.describe",
            serde_json::json!({}),
        ))
        .await;
    assert_eq!(status, 200);
    let (status, _) = server
        .send_json(from(
            &on_the_phone,
            &phone,
            "shell.describe",
            serde_json::json!({}),
        ))
        .await;
    assert_eq!(status, 200);
    let (status, mine) = server
        .send_json(from(
            &on_the_phone,
            &phone,
            "auth.sessions",
            serde_json::json!({}),
        ))
        .await;
    assert_eq!(status, 200, "{mine}");
    let mine = mine.as_array().expect("a list").clone();
    assert!(mine.len() >= 2, "{mine:?}");
    let here: Vec<_> = mine.iter().filter(|row| row["here"] == true).collect();
    assert_eq!(here.len(), 1, "{mine:?}");
    assert_eq!(
        (here[0]["browser"].as_str(), here[0]["system"].as_str()),
        (Some("safari"), Some("iphone"))
    );
    assert!(
        mine.iter()
            .any(|row| row["browser"] == "chrome" && row["system"] == "mac"),
        "{mine:?}"
    );

    // Nobody ends somebody else's session.
    let (status, refused) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "auth.end_session",
                                "context": { "id": here[0]["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 404, "{refused}");

    // Everywhere else, never here.
    let (status, kept) = server
        .send_json(from(
            &on_the_phone,
            &phone,
            "auth.end_other_sessions",
            serde_json::json!({}),
        ))
        .await;
    assert_eq!(status, 200, "{kept}");
    let (status, _) = server
        .post(server.action("shell.describe"), Some(&on_the_laptop))
        .await;
    assert_eq!(status, 401, "the laptop was signed out");
    let (status, mine) = server
        .post(server.action("auth.sessions"), Some(&on_the_phone))
        .await;
    assert_eq!(status, 200, "the phone was not");
    assert_eq!(mine.as_array().expect("a list").len(), 1, "{mine}");

    // The browser's own string is nowhere.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    for table in ["session", "audit"] {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(format!("SELECT * FROM {table}"))
            .await
            .expect("rows")
            .take(0)
            .expect("rows");
        let text = serde_json::to_string(&rows).expect("text");
        assert!(
            !text.contains(MARK) && !text.contains("Mozilla"),
            "{table}: {text}"
        );
    }
    let takeout =
        xlarge_platform::tenant::export(&server.db, &server.files, server.tenant.as_str())
            .await
            .expect("a takeout");
    assert!(
        !takeout.contains(MARK) && !takeout.contains("Mozilla"),
        "the takeout"
    );
    let logs = log.text();
    assert!(logs.contains("signed in"), "the log was captured: {logs}");
    assert!(!logs.contains(MARK) && !logs.contains("Mozilla"), "{logs}");
}
