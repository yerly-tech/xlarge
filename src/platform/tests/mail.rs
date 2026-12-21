//! A message really leaves: a small SMTP server on this machine takes it, and
//! what it took is the code in both languages. Its own test binary, because
//! the mailer reads its settings once per process.

use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Speaks just enough SMTP to take one message, and keeps what it was sent.
async fn a_mail_server() -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let seen = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("a connection");
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 localhost ready\r\n").await.ok();
        let mut in_data = false;
        while let Ok(Some(line)) = lines.next_line().await {
            kept.lock().expect("the log").push_str(&format!("{line}\n"));
            if in_data {
                if line == "." {
                    in_data = false;
                    write.write_all(b"250 taken\r\n").await.ok();
                }
                continue;
            }
            let answer: &[u8] = match line.split_whitespace().next().unwrap_or("") {
                "EHLO" | "HELO" => b"250 localhost\r\n",
                "DATA" => {
                    in_data = true;
                    b"354 go on\r\n"
                }
                "QUIT" => {
                    write.write_all(b"221 bye\r\n").await.ok();
                    break;
                }
                _ => b"250 ok\r\n",
            };
            write.write_all(answer).await.ok();
        }
    });
    (port, seen)
}

#[tokio::test]
// unsafe_code: the mailer reads the environment; env::set_var is unsafe in Rust 2024.
#[allow(unsafe_code)]
async fn a_code_is_mailed_to_its_address_in_both_languages() {
    let (port, seen) = a_mail_server().await;
    // SAFETY: the only test in this binary, set before anything reads it.
    unsafe {
        std::env::set_var(
            xlarge_platform::mail::SMTP_URL,
            format!("smtp://127.0.0.1:{port}"),
        );
        std::env::set_var(xlarge_platform::mail::FROM, "Laboratory <lab@example.com>");
    }
    assert!(xlarge_platform::mail::configured());
    let body = xlarge_platform::i18n::in_every_language(
        "mail.code.body",
        &[("code", "482913"), ("minutes", "10")],
    );
    xlarge_platform::mail::send("analyst@example.com", "Your sign-in code", body)
        .await
        .expect("sent");
    let log = seen.lock().expect("the log").clone();
    assert!(log.contains("RCPT TO:<analyst@example.com>"), "{log}");
    assert!(log.contains("MAIL FROM:<lab@example.com>"), "{log}");
    assert!(log.contains("482913"), "{log}");
    // turkish-on-purpose: the Turkish half of the message is what is measured.
    assert!(
        log.contains("Giri") && log.contains("Your sign-in code is"),
        "{log}"
    );
    assert!(!log.contains("{code}"), "a hole was left unfilled: {log}");

    // The operator's mail server comes first: a workspace's owner enters none
    // of their own, and the screen says why (spec 076).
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
    .expect("a workspace");
    let handle = db
        .tenant(&xlarge_platform::db::TenantId::parse("acme").expect("a key"))
        .await
        .expect("its database");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("migrated");
    let shown = xlarge_platform::mail_server::shown(&handle)
        .await
        .expect("shown");
    assert!(shown.set_by_the_operator && !shown.offered && shown.can_try);
    let refused = xlarge_platform::mail_server::set(
        &handle,
        serde_json::from_value(serde_json::json!({
            "host": "smtp.acme.example", "port": 587, "security": "starttls",
            "from": "lab@acme.example",
        }))
        .expect("a setting"),
    )
    .await
    .expect_err("the operator's word");
    assert_eq!(refused.code, "mail.server_by_the_operator");
    assert!(matches!(
        xlarge_platform::mail_server::through(&handle)
            .await
            .expect("read"),
        Some(xlarge_platform::mail_server::Through::Operator)
    ));
}
