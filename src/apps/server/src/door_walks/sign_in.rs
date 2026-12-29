//! Signing in and out: the printed code, a wrong password, a session ended, another tenant's token, the app's code, a key.
#![cfg(test)]

use crate::walk_helpers::*;

#[tokio::test]
async fn a_new_owner_signs_in_with_the_printed_code_and_chooses_a_password() {
    // The deployment guide's first run: a workspace, an owner with no
    // password, a code printed by the command, and a browser.
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    identity::create_user(
        &handle,
        NewUser {
            email: "new@example.com".into(),
            name: "New".into(),
            role: Role::Owner,
            password: None,
        },
    )
    .await
    .expect("an owner with no password");
    let code = identity::request_code(&handle, "new@example.com")
        .await
        .expect("a code")
        .expect("an address");

    // A stranger can draw the screen for it, from the sign-in screen.
    let (status, door) = server
        .post(server.action("screen:auth.sign-in"), None)
        .await;
    assert_eq!(status, 200, "{door}");
    assert!(
        door.to_string().contains("screen:auth.sign-in-with-code"),
        "{door}"
    );
    let (status, screen) = server
        .post(server.action("screen:auth.sign-in-with-code"), None)
        .await;
    assert_eq!(status, 200, "{screen}");
    assert!(
        screen.to_string().contains("auth.sign_in_with_code"),
        "{screen}"
    );

    let (status, grant) = server
        .post(
            serde_json::json!({ "surfaceId": "auth.sign-in-with-code", "action": "auth.sign_in_with_code",
                "context": { "email": "new@example.com", "code": code.code } }),
            None,
        )
        .await;
    assert_eq!(status, 200, "{grant}");
    let token = grant["token"].as_str().expect("a session").to_string();

    // The password screen is in their menu, and it works.
    let (_, shell) = server
        .post(server.action("shell.describe"), Some(&token))
        .await;
    assert!(
        shell["nav"].to_string().contains("screen:auth.password"),
        "{shell}"
    );
    let (status, changed) = server
        .post(
            serde_json::json!({ "surfaceId": "auth.password", "action": "auth.change_password",
                "context": { "password": "a password of my own" } }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 200, "{changed}");
    server
        .sign_in("new@example.com", "a password of my own")
        .await;
}

#[tokio::test]
async fn a_wrong_password_is_refused_and_says_nothing_useful() {
    let server = ready().await;
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "auth.sign-in",
                "action": "auth.sign_in",
                "context": { "email": "owner@example.com", "password": "wrong" }
            }),
            None,
        )
        .await;
    assert_eq!(status, 401);
    assert_eq!(body["code"], "identity.bad_credentials");
    assert!(
        body["params"].is_null(),
        "no detail travels with it: {body}"
    );
}

#[tokio::test]
async fn signing_out_ends_the_session_it_was_sent_with() {
    let server = ready().await;
    let token = server.owner().await;

    let (status, _) = server
        .post(server.action("auth.sign_out"), Some(&token))
        .await;
    assert_eq!(status, 200);

    let (status, body) = server
        .post(server.action("partners.list"), Some(&token))
        .await;
    assert_eq!(status, 401, "{body}");
    assert_eq!(body["code"], "identity.no_session");
}

#[tokio::test]
async fn a_token_from_another_tenant_is_worth_nothing_here() {
    let server = ready().await;
    let other = ready().await;
    let theirs = other.owner().await;

    let (status, body) = server
        .post(server.action("partners.list"), Some(&theirs))
        .await;
    assert_eq!(status, 401, "{body}");
}

/// A person turns a code from an app on from their account, and their
/// next sign-in by password waits for it: the door draws the code's
/// screen, takes the code and opens a session (spec 035). Their account
/// then offers to turn it off rather than on.
#[tokio::test]
async fn a_person_who_turned_the_app_on_signs_in_with_its_code() {
    use xlarge_platform::second_step;
    let server = ready().await;
    let email = "ayse@example.com";
    let password = "a long enough password for anyone";
    let token = server.joins_as(email, Role::Accountant).await;
    let account = |token: String| {
        let server = &server;
        async move {
            let (status, drawn) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": "screen:auth.account", "context": {} }),
                    Some(&token),
                )
                .await;
            assert_eq!(status, 200, "{drawn}");
            drawn.to_string()
        }
    };
    let drawn = account(token.clone()).await;
    assert!(drawn.contains("\"offered\":true"), "{drawn}");
    assert!(drawn.contains("\"on\":false"), "{drawn}");

    let (status, drawn) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "screen:auth.own-second-step", "context": {} }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 200, "{drawn}");
    let link = drawn
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|message| {
            message["updateDataModel"]["value"]["setup"]["link"]
                .as_str()
                .map(str::to_string)
        })
        .expect("the link in the data model");
    let secret = {
        let encoded = link
            .split("secret=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .expect("a secret");
        let (mut bits, mut count, mut out) = (0u64, 0, Vec::new());
        for c in encoded.chars() {
            bits = (bits << 5) | "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".find(c).expect("base32") as u64;
            count += 5;
            if count >= 8 {
                count -= 8;
                out.push((bits >> count) as u8);
            }
        }
        out
    };
    let now = second_step::step_of(chrono::Utc::now());
    let (status, kept) = server
        .post(
            serde_json::json!({ "surfaceId": "auth.own-second-step", "action": "auth.second_step_on",
                                "context": { "appCode": format!("{:06}", second_step::code_at(&secret, now)) } }),
            Some(&token),
        )
        .await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(kept["on"], true, "{kept}");

    // The password alone opens nothing now: it waits for the app's code.
    let (status, held) = server
        .post(
            serde_json::json!({ "surfaceId": "auth.sign-in", "action": "auth.sign_in",
                                "context": { "email": email, "password": password } }),
            None,
        )
        .await;
    assert_eq!(status, 200, "{held}");
    assert_eq!(held["next"], second_step::ENTER, "{held}");
    let waiting = held["token"].as_str().expect("a token").to_string();
    let (status, refused) = server
        .post(server.action("identity.list"), Some(&waiting))
        .await;
    assert_eq!(status, 401, "{refused}");
    let (status, granted) = server
        .post(
            serde_json::json!({ "surfaceId": second_step::ENTER, "action": "auth.second_step",
                                "context": { "code": format!("{:06}", second_step::code_at(&secret, now + 1)) } }),
            Some(&waiting),
        )
        .await;
    assert_eq!(status, 200, "{granted}");
    let session = granted["token"].as_str().expect("a session").to_string();
    let drawn = account(session).await;
    assert!(drawn.contains("\"on\":true"), "{drawn}");
    assert!(drawn.contains("screen:auth.own-second-step-off"), "{drawn}");
}

/// A key reads through the same action API as the screens, as its person:
/// the invoice read spec 020 placed here (spec 023). Revoked, it is
/// nobody at the next request.
#[tokio::test]
async fn a_key_reads_the_invoices_through_the_action_api() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, made) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "apikeys.add", "context": {
                "name": "Accounting", "person": "owner@example.com"
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let key = made["secret"].as_str().expect("a secret").to_string();
    let (status, read) = server
        .post(server.action("invoice.invoices"), Some(&key))
        .await;
    assert_eq!(status, 200, "{read}");
    assert!(read["rows"].is_array(), "{read}");
    // The list of keys never shows a secret again.
    let (_, keys) = server
        .post(server.action("apikeys.keys"), Some(&owner))
        .await;
    assert!(!keys.to_string().contains(&key), "{keys}");

    let (status, revoked) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "apikeys.revoke",
                                "context": { "id": made["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{revoked}");
    let (status, refused) = server
        .post(server.action("invoice.invoices"), Some(&key))
        .await;
    assert_eq!(status, 401, "{refused}");
    assert_eq!(refused["code"], "apikeys.not_live");
}

#[tokio::test]
async fn without_mail_password_help_is_the_same_for_every_address() {
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("workspace");
    let previous = xlarge_platform::reset::ask(&handle, "owner@example.com", "first", handle.now())
        .await
        .expect("previous reset")
        .mail
        .expect("owner");
    for configured in [false, true] {
        if configured {
            handle.conn().query("CREATE mail_server:the SET host = 'smtp.example.com', port = 465, security = 'tls', account = 'sender', from_address = 'sender@example.com', set_at = time::now();
                CREATE mail_secret:the SET key_id = '0000000000000000', sealed = 'unreadable', set_at = time::now()")
                .await.expect("server with an unreadable secret").check().expect("saved");
        }
        for email in ["owner@example.com", "unknown@example.com"] {
            let answer = auth::call(
                &server.db,
                server.tenant.as_str(),
                "auth.request_password_reset",
                serde_json::json!({"email": email}),
                None,
                "test",
            )
            .await
            .expect("password help");
            assert_eq!(
                answer,
                serde_json::json!({"sent": false, "said": {"code": "auth.reset_no_mail"}})
            );
        }
    }
    let entries = xlarge_platform::audit::all(&handle).await.expect("chain");
    assert!(
        !entries
            .iter()
            .any(|entry| entry.action == "auth.reset_asked")
    );
    let rows: Vec<String> = handle
        .conn()
        .query("SELECT VALUE token_hash FROM password_reset")
        .await
        .expect("tokens")
        .take(0)
        .expect("hashes");
    assert_eq!(rows.len(), 1);
    xlarge_platform::reset::reset(
        &handle,
        &previous.token,
        "a replacement password for the owner",
    )
    .await
    .expect("the earlier token remains usable");
}
