//! A mail server of the workspace's own (spec 076): the owner enters it, its
//! password is sealed and never shown back nor carried by a takeout, and the
//! outbox, a test mail and a sign-in code go through it. Its own test binary,
//! because the sealing key is one per process and no mail server may be named
//! in this one's environment.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};

use chrono::{TimeDelta, Utc};
use futures::future::BoxFuture;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{self, Answer, Egress, Outgoing as Call};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::mail::xoauth2_initial;
use xlarge_platform::mail_server::{self, Through};

type Future<T> = BoxFuture<'static, Result<T>>;
use xlarge_platform::outgoing::{self, Limits, Outgoing, Post};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

mod vectors;
/// Every way into an account, held or lost as the document says. It stands
/// here for the sealing key and the mail server.
#[path = "mail_server/ways_in.rs"]
mod ways_in;

const PASSWORD: &str = "a long enough password";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

/// The mail account's password these tests enter, drawn for each run and
/// findable wherever it leaks.
static SECRET: LazyLock<String> =
    LazyLock::new(|| format!("pw-{}", xlarge_platform::ids::new_id()));

struct Ready {
    db: Db,
    handle: Handle,
    owner: Ctx,
    manager: Ctx,
    registry: Registry,
}

impl Ready {
    async fn call(
        &self,
        as_who: &Ctx,
        name: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.registry.call(as_who, name, input).await
    }
}

async fn ready() -> Result<Ready> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme Laboratory".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let files = Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("owner@acme.com", Role::Owner),
        ("manager@acme.com", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some(PASSWORD.into()),
            },
        )
        .await?;
        let grant = identity::sign_in(&handle, email, PASSWORD).await?;
        sessions.push(Ctx::open(&db, &files, "acme", &grant.token).await?);
    }
    let mut registry = Registry::new();
    registry.add(mail_server::definitions())?;
    registry.add(xlarge_platform::actions::definitions())?;
    let manager = sessions.swap_remove(1);
    let owner = sessions.swap_remove(0);
    Ok(Ready {
        db,
        handle,
        owner,
        manager,
        registry,
    })
}

/// Speaks just enough SMTP to take messages, one connection after another,
/// and keeps what it was sent.
async fn a_mail_server() -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let seen = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let kept = Arc::clone(&kept);
            tokio::spawn(async move {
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
        }
    });
    (port, seen)
}

/// The same, advertising XOAUTH2 and accepting it. A test reads the AUTH
/// line back off the log.
async fn an_oauth_mail_server() -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let seen = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let kept = Arc::clone(&kept);
            tokio::spawn(async move {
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
                        "EHLO" | "HELO" => {
                            b"250-localhost\r\n250-AUTH XOAUTH2\r\n250 SIZE 35882577\r\n"
                        }
                        "DATA" => {
                            in_data = true;
                            b"354 go on\r\n"
                        }
                        "AUTH" => b"235 signed in\r\n",
                        "QUIT" => {
                            write.write_all(b"221 bye\r\n").await.ok();
                            break;
                        }
                        _ => b"250 ok\r\n",
                    };
                    write.write_all(answer).await.ok();
                }
            });
        }
    });
    (port, seen)
}

/// Scripted token answers. Nothing here is the network.
struct Script {
    urls: Mutex<Vec<String>>,
    bodies: Mutex<Vec<String>>,
    answers: Mutex<VecDeque<(u16, String)>>,
}

impl Script {
    fn new(answers: Vec<(u16, String)>) -> Arc<Self> {
        Arc::new(Self {
            urls: Mutex::new(Vec::new()),
            bodies: Mutex::new(Vec::new()),
            answers: Mutex::new(answers.into()),
        })
    }

    fn egress(self: &Arc<Self>) -> Egress {
        let script = Arc::clone(self);
        let resolve: egress::Resolve = Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
            Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
        });
        let send: egress::Deliver = Arc::new(move |outgoing: Call| -> Future<Answer> {
            let script = Arc::clone(&script);
            Box::pin(async move {
                script.urls.lock().expect("urls").push(outgoing.url);
                script
                    .bodies
                    .lock()
                    .expect("bodies")
                    .push(String::from_utf8_lossy(&outgoing.body).into_owned());
                let next = script.answers.lock().expect("answers").pop_front();
                let (status, body) = next.expect("a scripted answer");
                Ok(Answer {
                    status,
                    body: body.into_bytes(),
                })
            })
        });
        Egress::stand_in(resolve, send)
    }

    fn calls(&self) -> usize {
        self.urls.lock().expect("urls").len()
    }

    fn push(&self, answer: (u16, String)) {
        self.answers.lock().expect("answers").push_back(answer);
    }
}

fn token_json(access: &str, expires_in: i64) -> (u16, String) {
    (
        200,
        format!(
            "{{\"access_token\":\"{access}\",\"expires_in\":{expires_in},\"token_type\":\"Bearer\"}}"
        ),
    )
}

fn code_of(err: &AppError) -> &str {
    &err.code
}

/// The owner enters a mail server with an account; its password is sealed,
/// never answered, never in the chain or a takeout; left empty it is kept for
/// the same account and asked again for another; a write at an old version is
/// refused; a password sealed under another server's key is entered again;
/// and a manager may not touch any of it.
#[tokio::test]
async fn the_owner_enters_a_mail_server_and_its_password_is_never_shown_back() -> Result<()> {
    let ready = ready().await?;
    let shown = ready
        .call(&ready.owner, "mail.server", serde_json::json!({}))
        .await?;
    assert_eq!(shown["offered"], true, "{shown}");
    assert_eq!(shown["canKeepAPassword"], true, "{shown}");
    assert_eq!(shown["setByTheOperator"], false, "{shown}");
    assert!(shown["server"].is_null(), "{shown}");
    assert_eq!(shown["canTry"], false, "nothing to try yet: {shown}");

    let entered = serde_json::json!({
        "host": " SMTP.Acme.example ",
        "port": 587,
        "security": "starttls",
        "account": "lab@acme.com",
        "password": &*SECRET,
        "from": "lab@acme.com",
    });
    let refused = ready
        .call(&ready.manager, "mail.set_server", entered.clone())
        .await
        .expect_err("the owner's alone");
    assert_eq!(code_of(&refused), "action.not_allowed", "{refused:?}");

    let shown = ready
        .call(&ready.owner, "mail.set_server", entered.clone())
        .await?;
    assert_eq!(shown["server"]["host"], "smtp.acme.example", "{shown}");
    assert_eq!(shown["server"]["port"], 587);
    assert_eq!(shown["server"]["account"], "lab@acme.com");
    assert_eq!(shown["server"]["from"], "lab@acme.com");
    assert_eq!(shown["server"]["version"], 1);
    assert_eq!(shown["passwordKept"], true);
    assert_eq!(shown["canTry"], true);
    assert!(
        !shown.to_string().contains(&*SECRET),
        "never answered: {shown}"
    );
    assert!(matches!(
        mail_server::through(&ready.handle).await?,
        Some(Through::Own(_))
    ));

    // Left empty, the password is kept, for the same account.
    let mut again = entered.clone();
    again["password"] = serde_json::json!("");
    again["port"] = serde_json::json!("2525");
    again["version"] = serde_json::json!(1);
    let shown = ready
        .call(&ready.owner, "mail.set_server", again.clone())
        .await?;
    assert_eq!(shown["server"]["port"], 2525, "{shown}");
    assert_eq!(shown["server"]["version"], 2);
    assert_eq!(shown["passwordKept"], true);
    let stale = ready
        .call(&ready.owner, "mail.set_server", again.clone())
        .await
        .expect_err("read at version 1, now at 2");
    assert_eq!(code_of(&stale), "mail.server_stale", "{stale:?}");

    // Another account is another password.
    let mut other = again.clone();
    other["account"] = serde_json::json!("reports@acme.com");
    other["version"] = serde_json::json!(2);
    let refused = ready
        .call(&ready.owner, "mail.set_server", other)
        .await
        .expect_err("a new account's password");
    assert_eq!(code_of(&refused), "mail.server_needs_password");

    for (field, value, code) in [
        (
            "security",
            serde_json::json!("none"),
            "mail.server_in_the_clear",
        ),
        (
            "host",
            serde_json::json!("smtp://smtp.acme.example"),
            "mail.server_bad_host",
        ),
        (
            "host",
            serde_json::json!("smtp.acme.example:587"),
            "mail.server_bad_host",
        ),
        ("port", serde_json::json!(0), "mail.server_bad_port"),
        ("port", serde_json::json!(70000), "mail.server_bad_port"),
        (
            "security",
            serde_json::json!("ssl"),
            "mail.server_bad_security",
        ),
        (
            "from",
            serde_json::json!("Lab <lab@acme.com>"),
            "field.not_an_email",
        ),
    ] {
        let mut wrong = again.clone();
        wrong["version"] = serde_json::json!(2);
        wrong[field] = value;
        let refused = ready
            .call(&ready.owner, "mail.set_server", wrong)
            .await
            .expect_err(code);
        assert_eq!(code_of(&refused), code, "{field}: {refused:?}");
    }

    // Nowhere the password could be read back.
    let mut rows = ready
        .handle
        .conn()
        .query("SELECT * FROM mail_secret; SELECT * FROM mail_server; SELECT * FROM audit;")
        .await
        .map_err(AppError::from)?;
    for statement in 0..3 {
        let found: Vec<serde_json::Value> = rows.take(statement).map_err(AppError::from)?;
        let text = serde_json::to_string(&found).expect("text");
        assert!(!found.is_empty(), "statement {statement}");
        assert!(!text.contains(&*SECRET), "statement {statement}: {text}");
    }
    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(!takeout.contains(&*SECRET));
    assert!(
        !takeout.contains("mail_secret:"),
        "no takeout carries the password"
    );
    assert!(
        takeout.contains("mail_server:"),
        "the server's settings travel"
    );

    // Sealed under another server's key: a restore. The owner enters it again,
    // and until then the workspace's mail has no server.
    ready
        .handle
        .conn()
        .query("UPDATE mail_secret SET key_id = 'another00servers'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let shown = ready
        .call(&ready.owner, "mail.server", serde_json::json!({}))
        .await?;
    assert_eq!(shown["passwordKept"], false, "{shown}");
    assert!(mail_server::through(&ready.handle).await?.is_none());

    let shown = ready
        .call(&ready.owner, "mail.remove_server", serde_json::json!({}))
        .await?;
    assert!(shown["server"].is_null(), "{shown}");
    assert_eq!(shown["passwordKept"], false);
    let mut gone = ready
        .handle
        .conn()
        .query("SELECT VALUE id FROM mail_secret")
        .await
        .map_err(AppError::from)?;
    let gone: Vec<serde_json::Value> = gone.take(0).map_err(AppError::from)?;
    assert!(gone.is_empty(), "the password goes with it");
    Ok(())
}

/// A relay on the workspace's own network, without an account: the outbox
/// hands its mail there from the address entered, under the workspace's
/// name, and the owner's test mail reaches the owner.
#[tokio::test]
async fn the_workspace_s_mail_goes_through_its_own_server() -> Result<()> {
    let ready = ready().await?;
    let (port, seen) = a_mail_server().await;
    ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "from": "lab@acme.com",
            }),
        )
        .await?;

    let system = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    outgoing::queue(
        &system,
        Outgoing {
            kind: "lab_reports.report".into(),
            about: "sample:1@1".into(),
            address: "customer@example.com".into(),
            subject: "Your report".into(),
            body: "It is ready.".into(),
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    let done = outgoing::drain(&system, &Post::current(), Limits::default()).await?;
    assert_eq!(done.sent, 1, "{done:?}");
    let log = seen.lock().expect("the log").clone();
    assert!(log.contains("MAIL FROM:<lab@acme.com>"), "{log}");
    assert!(log.contains("RCPT TO:<customer@example.com>"), "{log}");
    assert!(
        log.contains("From: \"Acme Laboratory\" <lab@acme.com>"),
        "{log}"
    );

    let tried = ready
        .call(&ready.owner, "mail.try_server", serde_json::json!({}))
        .await?;
    assert_eq!(tried["code"], "mail.server_tried", "{tried}");
    assert_eq!(tried["params"]["address"], "owner@acme.com");
    let log = seen.lock().expect("the log").clone();
    assert!(log.contains("RCPT TO:<owner@acme.com>"), "{log}");

    // A sign-in code and an invitation go the same way.
    assert!(matches!(
        mail_server::through(&ready.handle).await?,
        Some(Through::Own(_))
    ));

    let invited = ready
        .call(
            &ready.owner,
            "identity.invite",
            serde_json::json!({"email": "new@acme.com"}),
        )
        .await?;
    assert!(invited.get("oneTimeCode").is_none());
    assert!(invited.get("secretLink").is_none());
    let target = serde_json::json!({"id": invited["id"]});
    let person = ready
        .call(&ready.owner, "identity.person", target.clone())
        .await?;
    assert_ne!(person["mayRenewInvitation"], true);
    assert!(
        ready
            .call(&ready.owner, "identity.renew_invitation", target)
            .await
            .is_err()
    );

    // Its mail server gone, the workspace's mail has none, and a test says so.
    ready
        .call(&ready.owner, "mail.remove_server", serde_json::json!({}))
        .await?;
    let none = ready
        .call(&ready.owner, "mail.try_server", serde_json::json!({}))
        .await
        .expect_err("nothing to try");
    assert_eq!(code_of(&none), "mail.server_none");
    Ok(())
}

/// A server nobody answers at: the test mail says it could not be reached.
#[tokio::test]
async fn a_test_mail_says_when_the_server_cannot_be_reached() -> Result<()> {
    let ready = ready().await?;
    // A port that was free a moment ago, and is closed now.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        listener.local_addr().expect("an address").port()
    };
    ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "from": "lab@acme.com",
            }),
        )
        .await?;
    let refused = ready
        .call(&ready.owner, "mail.try_server", serde_json::json!({}))
        .await
        .expect_err("nobody answers");
    assert_eq!(code_of(&refused), "mail.server_not_reached", "{refused:?}");
    Ok(())
}

const GRANT: &str = "refresh-gmail-token";
const CLIENT_SECRET: &str = "client-secret-gmail";

/// Gmail: the refresh token and the client secret are sealed and never shown
/// or exported; a still-valid access token is not asked for again; one that
/// is about to expire is, once; a revoked grant is a clear error and sends
/// no mail. The token endpoint is a script, the mail server is on this
/// machine.
#[tokio::test]
async fn gmail_signs_in_with_a_sealed_grant_and_a_revoked_one_is_a_clear_error() -> Result<()> {
    let ready = ready().await?;
    let (port, seen) = an_oauth_mail_server().await;
    let clear = ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "smtp.gmail.com",
                "port": 587,
                "security": "none",
                "auth": "xoauth2",
                "provider": "gmail",
                "clientId": "client.id.gmail",
                "clientSecret": CLIENT_SECRET,
                "refreshToken": GRANT,
                "account": "lab@acme.com",
                "from": "lab@acme.com",
            }),
        )
        .await
        .expect_err("a token does not cross in the clear");
    assert_eq!(code_of(&clear), "mail.server_in_the_clear");

    let shown = ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "provider": "Gmail",
                "clientId": "client.id.gmail",
                "clientSecret": CLIENT_SECRET,
                "refreshToken": GRANT,
                "account": "lab@acme.com",
                "from": "lab@acme.com",
            }),
        )
        .await?;
    assert_eq!(shown["server"]["auth"], "xoauth2", "{shown}");
    assert_eq!(shown["server"]["provider"], "gmail", "{shown}");
    assert_eq!(shown["server"]["clientId"], "client.id.gmail");
    assert_eq!(shown["grantKept"], true, "{shown}");
    assert_eq!(shown["passwordKept"], false, "{shown}");
    let text = shown.to_string();
    assert!(!text.contains(GRANT), "{text}");
    assert!(!text.contains(CLIENT_SECRET), "{text}");

    let mut rows = ready
        .handle
        .conn()
        .query("SELECT * FROM mail_oauth; SELECT * FROM mail_secret")
        .await
        .map_err(AppError::from)?;
    let grant_rows: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    let secret_rows: Vec<serde_json::Value> = rows.take(1).map_err(AppError::from)?;
    assert_eq!(grant_rows.len(), 1, "{grant_rows:?}");
    assert!(secret_rows.is_empty(), "a grant keeps no password");
    let stored = serde_json::to_string(&grant_rows).expect("text");
    assert!(!stored.contains(GRANT), "{stored}");
    assert!(!stored.contains(CLIENT_SECRET), "{stored}");
    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(!takeout.contains(GRANT));
    assert!(!takeout.contains(CLIENT_SECRET));
    assert!(
        !takeout.contains("mail_oauth:"),
        "no takeout carries the grant"
    );

    let script = Script::new(vec![token_json("token-a", 3600)]);
    let egress = script.egress();
    let t0 = Utc::now();
    let token = mail_server::refresh_grant(&ready.handle, &egress, t0).await?;
    assert_eq!(token, "token-a");
    assert_eq!(script.calls(), 1);
    let url = script.urls.lock().expect("urls")[0].clone();
    assert!(url.contains("oauth2.googleapis.com/token"), "{url}");
    let body = script.bodies.lock().expect("bodies")[0].clone();
    assert!(body.contains("grant_type=refresh_token"), "{body}");
    assert!(body.contains(GRANT), "{body}");
    assert!(body.contains(CLIENT_SECRET), "{body}");

    let again =
        mail_server::refresh_grant(&ready.handle, &egress, t0 + TimeDelta::seconds(1000)).await?;
    assert_eq!(again, "token-a");
    assert_eq!(script.calls(), 1, "a fresh token is not asked for again");

    let tried = mail_server::try_with(&ready.owner, &egress, t0 + TimeDelta::seconds(1000)).await?;
    assert_eq!(tried.code, "mail.server_tried", "{tried:?}");
    let log = seen.lock().expect("the log").clone();
    let line = xoauth2_initial("lab@acme.com", "token-a");
    assert!(log.contains(&format!("AUTH XOAUTH2 {line}")), "{log}");
    assert!(
        !log.contains(GRANT) && !log.contains(CLIENT_SECRET),
        "{log}"
    );

    script.push(token_json("token-b", 3600));
    let renewed =
        mail_server::refresh_grant(&ready.handle, &egress, t0 + TimeDelta::seconds(3540)).await?;
    assert_eq!(renewed, "token-b");
    assert_eq!(script.calls(), 2);
    let held =
        mail_server::refresh_grant(&ready.handle, &egress, t0 + TimeDelta::seconds(4000)).await?;
    assert_eq!(held, "token-b");
    assert_eq!(
        script.calls(),
        2,
        "inside the new hour it is not asked again"
    );

    let tried = mail_server::try_with(&ready.owner, &egress, t0 + TimeDelta::seconds(4000)).await?;
    assert_eq!(tried.code, "mail.server_tried", "{tried:?}");
    let log = seen.lock().expect("the log").clone();
    let line = xoauth2_initial("lab@acme.com", "token-b");
    assert!(log.contains(&format!("AUTH XOAUTH2 {line}")), "{log}");
    let before = log.len();

    script.push((400, "{\"error\":\"invalid_grant\"}".into()));
    let revoked = mail_server::try_with(&ready.owner, &egress, t0 + TimeDelta::seconds(7140))
        .await
        .expect_err("the grant was revoked");
    assert_eq!(code_of(&revoked), "mail.oauth_revoked", "{revoked:?}");
    assert_eq!(seen.lock().expect("the log").len(), before, "no mail went");
    let still =
        mail_server::refresh_grant(&ready.handle, &egress, t0 + TimeDelta::seconds(4000)).await?;
    assert_eq!(still, "token-b", "the sealed refresh token stays");

    let kept = ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "provider": "gmail",
                "clientId": "client.id.gmail",
                "clientSecret": "",
                "refreshToken": "",
                "account": "lab@acme.com",
                "from": "lab@acme.com",
                "version": 1,
            }),
        )
        .await?;
    assert_eq!(kept["grantKept"], true, "{kept}");
    let half = ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "provider": "gmail",
                "clientId": "client.id.gmail",
                "refreshToken": GRANT,
                "account": "lab@acme.com",
                "from": "lab@acme.com",
                "version": 2,
            }),
        )
        .await
        .expect_err("half a grant");
    assert_eq!(code_of(&half), "mail.oauth_needs_grant");

    ready
        .call(&ready.owner, "mail.remove_server", serde_json::json!({}))
        .await?;
    let mut gone = ready
        .handle
        .conn()
        .query("SELECT VALUE id FROM mail_oauth")
        .await
        .map_err(AppError::from)?;
    let gone: Vec<serde_json::Value> = gone.take(0).map_err(AppError::from)?;
    assert!(gone.is_empty(), "the grant goes with the server");
    Ok(())
}

/// Outlook uses the same sealed grant and Microsoft's token address.
#[tokio::test]
async fn outlook_signs_in_with_the_same_sealed_grant() -> Result<()> {
    let ready = ready().await?;
    let (port, seen) = an_oauth_mail_server().await;
    ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "provider": "outlook",
                "clientId": "client.id.outlook",
                "clientSecret": "client-secret-outlook",
                "refreshToken": "refresh-outlook-token",
                "account": "lab@acme.com",
                "from": "lab@acme.com",
            }),
        )
        .await?;
    let script = Script::new(vec![token_json("token-outlook", 3600)]);
    let egress = script.egress();
    let token = mail_server::refresh_grant(&ready.handle, &egress, Utc::now()).await?;
    assert_eq!(token, "token-outlook");
    let url = script.urls.lock().expect("urls")[0].clone();
    assert!(
        url.contains("login.microsoftonline.com/common/oauth2/v2.0/token"),
        "{url}"
    );
    let tried = mail_server::try_with(&ready.owner, &egress, Utc::now()).await?;
    assert_eq!(tried.code, "mail.server_tried", "{tried:?}");
    let log = seen.lock().expect("the log").clone();
    let line = xoauth2_initial("lab@acme.com", "token-outlook");
    assert!(log.contains(&format!("AUTH XOAUTH2 {line}")), "{log}");
    assert!(!log.contains("refresh-outlook-token"), "{log}");
    assert_eq!(script.calls(), 1, "the send uses the token just stored");
    Ok(())
}

/// A refresh saves only while the sealed row is still the one it opened.
/// Another worker that stored a grant in between keeps that seal: the later
/// save must not put the older refresh back.
#[tokio::test]
async fn a_grant_refresh_does_not_overwrite_a_seal_that_moved() -> Result<()> {
    let ready = ready().await?;
    let (port, _seen) = an_oauth_mail_server().await;
    ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "provider": "gmail",
                "clientId": "client.id.gmail",
                "clientSecret": CLIENT_SECRET,
                "refreshToken": GRANT,
                "account": "lab@acme.com",
                "from": "lab@acme.com",
            }),
        )
        .await?;

    let handle = ready.handle.clone();
    let resolve: egress::Resolve = Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
        Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
    });
    let send: egress::Deliver = Arc::new(move |_outgoing: Call| -> Future<Answer> {
        let handle = handle.clone();
        Box::pin(async move {
            handle
                .conn()
                .query("UPDATE type::record('mail_oauth', 'the') SET sealed = 'other-worker'")
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
            Ok(Answer {
                status: 200,
                body: br#"{"access_token":"token-late","expires_in":3600,"refresh_token":"refresh-late","token_type":"Bearer"}"#
                    .to_vec(),
            })
        })
    });
    let egress = Egress::stand_in(resolve, send);
    let token = mail_server::refresh_grant(&ready.handle, &egress, Utc::now()).await?;
    assert_eq!(token, "token-late");

    let sealed: Option<String> = ready
        .handle
        .conn()
        .query("SELECT VALUE sealed FROM ONLY type::record('mail_oauth', 'the')")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        sealed.as_deref(),
        Some("other-worker"),
        "the grant saved while this refresh was out stays"
    );
    Ok(())
}

/// Cleartext to a host that is not this machine is refused, with or without
/// an account. A mailbox already refuses that. A relay on this machine, with
/// no account, stays allowed.
#[tokio::test]
async fn cleartext_off_this_machine_is_refused_with_no_account() -> Result<()> {
    let ready = ready().await?;
    let refused = ready
        .call(
            &ready.owner,
            "mail.set_server",
            serde_json::json!({
                "host": "smtp.example.com",
                "port": 25,
                "security": "none",
                "from": "lab@acme.com",
            }),
        )
        .await
        .expect_err("cleartext off this machine");
    assert_eq!(code_of(&refused), "mail.server_in_the_clear");
    let shown = ready
        .call(&ready.owner, "mail.server", serde_json::json!({}))
        .await?;
    assert!(shown["server"].is_null(), "{shown}");
    Ok(())
}

#[tokio::test]
async fn a_manager_can_replace_an_invitation_without_storing_the_answer() -> Result<()> {
    let ready = ready().await?;
    let email = "invited@acme.com";
    let invited = ready
        .call(
            &ready.manager,
            "identity.invite",
            serde_json::json!({"email":email}),
        )
        .await?;
    let target = serde_json::json!({"id": invited["id"]});
    let person = ready
        .call(&ready.manager, "identity.person", target.clone())
        .await?;
    assert_eq!(person["mayRenewInvitation"], true);
    // The original ten minutes have elapsed.
    ready
        .handle
        .conn()
        .query("UPDATE login_code SET expires_at = time::now() - 1m")
        .await
        .and_then(|reply| reply.check())
        .map_err(AppError::from)?;
    let renew = || {
        xlarge_platform::once::call(
            &ready.registry,
            &ready.manager,
            "identity.renew_invitation",
            target.clone(),
            Some("renew-invitation-once"),
        )
    };
    let answer = renew().await?;
    let code = answer["oneTimeCode"].as_str().expect("a fresh code");
    assert_eq!(code.len(), 6);
    assert_eq!(answer["minutes"], identity::CODE_MINUTES);
    assert_eq!(answer["secretLink"], "/#sign-in-with-code");
    let repeat = renew().await?;
    assert_eq!(repeat["repeated"], true);
    assert!(repeat.get("oneTimeCode").is_none());
    let audit = xlarge_platform::audit::all(&ready.handle).await?;
    let event = audit
        .iter()
        .find(|e| e.action == "identity.renew_invitation")
        .expect("audited");
    assert_eq!(event.after.as_ref().unwrap()["oneTimeCode"], "[redacted]");
    let old = invited["oneTimeCode"].as_str().unwrap();
    assert!(
        identity::sign_in_with_code(&ready.handle, email, old)
            .await
            .is_err()
    );
    identity::sign_in_with_code(&ready.handle, email, code).await?;
    assert!(
        ready
            .call(&ready.manager, "identity.renew_invitation", target)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_fresh_invitation_never_opens_an_active_account_or_a_managers_owner() -> Result<()> {
    let ready = ready().await?;
    let invited = ready
        .call(
            &ready.owner,
            "identity.invite",
            serde_json::json!({"email":"other@acme.com","role":"owner"}),
        )
        .await?;
    let target = serde_json::json!({"id":invited["id"]});
    let denied = ready
        .call(&ready.manager, "identity.renew_invitation", target.clone())
        .await
        .unwrap_err();
    assert_eq!(code_of(&denied), "action.not_allowed");
    let first = invited["oneTimeCode"].as_str().unwrap();
    // A different sign-in accepts the invitation. The inviter's unused
    // code must not open the account afterwards.
    let own = identity::request_code(&ready.handle, "other@acme.com")
        .await?
        .unwrap();
    identity::sign_in_with_code(&ready.handle, "other@acme.com", &own.code).await?;
    assert!(
        identity::sign_in_with_code(&ready.handle, "other@acme.com", first)
            .await
            .is_err()
    );
    let person = ready
        .call(&ready.owner, "identity.person", target.clone())
        .await?;
    assert_ne!(person["mayRenewInvitation"], true);
    let denied = ready
        .call(&ready.owner, "identity.renew_invitation", target)
        .await
        .unwrap_err();
    assert_eq!(code_of(&denied), "identity.invitation_unavailable");
    Ok(())
}

/// Somebody invited as staff: how the screens name them, and the code shown.
async fn invited(ready: &Ready, by: &Ctx, email: &str) -> Result<(serde_json::Value, String)> {
    let made = ready
        .call(
            by,
            "identity.invite",
            serde_json::json!({"email": email, "role": "staff"}),
        )
        .await?;
    let code = made["oneTimeCode"].as_str().expect("a code").to_string();
    Ok((serde_json::json!({"id": made["id"]}), code))
}

async fn role_becomes(ready: &Ready, by: &Ctx, email: &str, role: &str) -> Result<()> {
    ready
        .call(
            by,
            "identity.set_role",
            serde_json::json!({"email": email, "role": role}),
        )
        .await?;
    Ok(())
}

async fn given_a_password(ready: &Ready, by: &Ctx, email: &str) -> Result<()> {
    ready
        .call(
            by,
            "identity.set_password",
            serde_json::json!({"email": email, "password": PASSWORD}),
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_managers_code_for_staff_does_not_open_the_owner_they_became() -> Result<()> {
    let ready = ready().await?;
    let (target, code) = invited(&ready, &ready.manager, "rise@acme.com").await?;
    role_becomes(&ready, &ready.owner, "rise@acme.com", "owner").await?;
    // The manager may not renew it now, nor set a password for it.
    let grant = identity::sign_in_with_code(&ready.handle, "rise@acme.com", &code).await;
    let role = match &grant {
        Ok(grant) => format!(
            "{:?}",
            identity::authenticate(&ready.handle, &grant.token)
                .await?
                .role
        ),
        Err(err) => err.code.to_string(),
    };
    assert!(
        grant.is_err(),
        "the manager's old code opened the account as {role}"
    );
    // The owner's page says what is left to do, and the owner can do it.
    let shown = ready
        .call(&ready.owner, "identity.person", target.clone())
        .await?;
    assert_eq!(shown["needsFreshCode"], true, "{shown}");
    let fresh = ready
        .call(&ready.owner, "identity.renew_invitation", target.clone())
        .await?;
    let shown = ready
        .call(&ready.owner, "identity.person", target.clone())
        .await?;
    assert_ne!(shown["needsFreshCode"], true, "{shown}");
    let grant = identity::sign_in_with_code(
        &ready.handle,
        "rise@acme.com",
        fresh["oneTimeCode"].as_str().expect("a code"),
    )
    .await?;
    assert_eq!(
        identity::authenticate(&ready.handle, &grant.token)
            .await?
            .role,
        Role::Owner
    );
    Ok(())
}

#[tokio::test]
async fn a_renewed_code_does_not_open_a_higher_role_either() -> Result<()> {
    let ready = ready().await?;
    let (target, _) = invited(&ready, &ready.owner, "rise2@acme.com").await?;
    let code = ready
        .call(&ready.manager, "identity.renew_invitation", target)
        .await?["oneTimeCode"]
        .as_str()
        .expect("a code")
        .to_string();
    role_becomes(&ready, &ready.owner, "rise2@acme.com", "owner").await?;
    assert!(
        identity::sign_in_with_code(&ready.handle, "rise2@acme.com", &code)
            .await
            .is_err()
    );
    Ok(())
}

/// The code is bound to the role it was made for, whatever wrote the role: a
/// write that forgets to end the codes still opens nothing more with them.
#[tokio::test]
async fn an_invitations_code_is_good_for_its_own_role_only() -> Result<()> {
    let ready = ready().await?;
    let (_, code) = invited(&ready, &ready.manager, "bound@acme.com").await?;
    ready
        .handle
        .conn()
        .query("UPDATE app_user SET role = 'owner' WHERE email = 'bound@acme.com'")
        .await
        .and_then(|reply| reply.check())
        .map_err(AppError::from)?;
    assert!(
        identity::sign_in_with_code(&ready.handle, "bound@acme.com", &code)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_change_of_role_ends_a_mailed_code_and_a_reset_link() -> Result<()> {
    let ready = ready().await?;
    let email = "mailed@acme.com";
    invited(&ready, &ready.manager, email).await?;
    let mailed = identity::request_code(&ready.handle, email)
        .await?
        .expect("a code");
    let reset = xlarge_platform::reset::ask(&ready.handle, email, "caller", Utc::now())
        .await?
        .mail
        .expect("a link");
    // Down as well as up: the rule is every living code, not only a raise's.
    role_becomes(&ready, &ready.owner, email, "operator").await?;
    assert!(
        identity::sign_in_with_code(&ready.handle, email, &mailed.code)
            .await
            .is_err()
    );
    assert!(
        xlarge_platform::reset::reset(&ready.handle, &reset.token, PASSWORD)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_password_somebody_else_set_does_not_survive_a_raise() -> Result<()> {
    let ready = ready().await?;
    for (email, used) in [("pw@acme.com", false), ("pw-used@acme.com", true)] {
        let (target, _) = invited(&ready, &ready.manager, email).await?;
        given_a_password(&ready, &ready.manager, email).await?;
        if used {
            // Nobody can say who typed it: whoever set it could have.
            identity::sign_in(&ready.handle, email, PASSWORD).await?;
        }
        role_becomes(&ready, &ready.owner, email, "owner").await?;
        assert!(
            identity::sign_in(&ready.handle, email, PASSWORD)
                .await
                .is_err(),
            "{email}"
        );
        // Nobody is left outside: a fresh code opens it, made by an owner.
        let shown = ready
            .call(&ready.owner, "identity.person", target.clone())
            .await?;
        assert_eq!(shown["needsFreshCode"], true, "{shown}");
        assert!(
            ready
                .call(&ready.manager, "identity.renew_invitation", target.clone())
                .await
                .is_err()
        );
        let fresh = ready
            .call(&ready.owner, "identity.renew_invitation", target)
            .await?;
        identity::sign_in_with_code(
            &ready.handle,
            email,
            fresh["oneTimeCode"].as_str().expect("a code"),
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_password_of_their_own_survives_a_raise_and_a_given_one_a_lower_role() -> Result<()> {
    let ready = ready().await?;
    let email = "own@acme.com";
    invited(&ready, &ready.manager, email).await?;
    given_a_password(&ready, &ready.manager, email).await?;
    // A code sent to their address: nobody else could have used it.
    let mailed = identity::request_code(&ready.handle, email)
        .await?
        .expect("a code");
    let grant = identity::sign_in_with_code(&ready.handle, email, &mailed.code).await?;
    let files = Store::in_memory();
    let me = Ctx::open(&ready.db, &files, "acme", &grant.token).await?;
    let own = "one I chose myself";
    ready
        .call(
            &me,
            "auth.change_password",
            serde_json::json!({"password": own}),
        )
        .await?;
    role_becomes(&ready, &ready.owner, email, "owner").await?;
    identity::sign_in(&ready.handle, email, own).await?;

    // Lowered: what the password opens is less than it was given for.
    let email = "lower@acme.com";
    ready
        .call(
            &ready.owner,
            "identity.invite",
            serde_json::json!({"email": email, "role": "manager"}),
        )
        .await?;
    given_a_password(&ready, &ready.owner, email).await?;
    role_becomes(&ready, &ready.owner, email, "staff").await?;
    identity::sign_in(&ready.handle, email, PASSWORD).await?;
    Ok(())
}

/// A delegation lends an owner's whole authority, and an added permission a
/// part of it: neither is what the code or the password was given for.
#[tokio::test]
async fn a_delegation_and_an_added_permission_end_the_ways_in_somebody_else_holds() -> Result<()> {
    let ready = ready().await?;
    for (email, role, action, permission) in [
        ("lent@acme.com", "manager", "identity.delegate", None),
        (
            "added@acme.com",
            "staff",
            "identity.give",
            Some("identity.read"),
        ),
    ] {
        let made = ready
            .call(
                &ready.manager,
                "identity.invite",
                serde_json::json!({"email": email, "role": role}),
            )
            .await?;
        let code = made["oneTimeCode"].as_str().expect("a code").to_string();
        let mut asked = serde_json::json!({"id": made["id"]});
        if let Some(permission) = permission {
            asked["permission"] = permission.into();
        }
        ready.call(&ready.owner, action, asked).await?;
        assert!(
            identity::sign_in_with_code(&ready.handle, email, &code)
                .await
                .is_err(),
            "{action} left the code"
        );
        // And the manager cannot make themselves another way in.
        for (action, input) in [
            (
                "identity.renew_invitation",
                serde_json::json!({"id": made["id"]}),
            ),
            (
                "identity.set_password",
                serde_json::json!({"email": email, "password": PASSWORD}),
            ),
        ] {
            let refused = ready
                .call(&ready.manager, action, input)
                .await
                .expect_err(action);
            assert_eq!(code_of(&refused), "action.not_allowed", "{action}");
        }
    }
    Ok(())
}

/// An owner who set a password gains nothing from what an owner then gives the
/// account, so its person is not locked out. A manager who set it does.
#[tokio::test]
async fn a_delegation_ends_a_managers_password_and_keeps_an_owners() -> Result<()> {
    let ready = ready().await?;
    for (email, setter, stays) in [
        ("ownerset@acme.com", &ready.owner, true),
        ("managerset@acme.com", &ready.manager, false),
    ] {
        let made = ready
            .call(
                &ready.owner,
                "identity.invite",
                serde_json::json!({"email": email, "role": "manager"}),
            )
            .await?;
        given_a_password(&ready, setter, email).await?;
        ready
            .call(
                &ready.owner,
                "identity.delegate",
                serde_json::json!({"id": made["id"]}),
            )
            .await?;
        assert_eq!(
            identity::sign_in(&ready.handle, email, PASSWORD)
                .await
                .is_ok(),
            stays,
            "{email}"
        );
    }
    Ok(())
}

/// Offered is taken: every role the page offers, the action accepts.
#[tokio::test]
async fn every_role_offered_is_a_role_the_action_takes() -> Result<()> {
    let ready = ready().await?;
    let owner = identity::get_user(&ready.handle, "owner@acme.com").await?;
    let shown = ready
        .call(
            &ready.owner,
            "identity.person",
            serde_json::json!({"id": owner.id}),
        )
        .await?;
    let offered = shown["roles"].as_array().cloned().unwrap_or_default();
    let mut refused = Vec::new();
    for role in &offered {
        let set = ready
            .call(
                &ready.owner,
                "identity.set_role",
                serde_json::json!({"email": "owner@acme.com", "role": role}),
            )
            .await;
        if let Err(err) = set {
            refused.push(format!("{role} {}", err.code));
        }
    }
    assert!(refused.is_empty(), "offered and refused: {refused:?}");
    // With a second owner who can sign in, the first is offered every role again.
    invited(&ready, &ready.owner, "second@acme.com").await?;
    role_becomes(&ready, &ready.owner, "second@acme.com", "owner").await?;
    ready
        .handle
        .conn()
        .query("UPDATE app_user SET state = 'active', password_hash = 'x' WHERE email = 'second@acme.com'")
        .await
        .and_then(|reply| reply.check())
        .map_err(AppError::from)?;
    let shown = ready
        .call(
            &ready.owner,
            "identity.person",
            serde_json::json!({"id": owner.id}),
        )
        .await?;
    assert_eq!(shown["roles"].as_array().map(Vec::len), Some(5), "{shown}");
    Ok(())
}

/// An API key reads its person's role at each use. One an owner made is the
/// owner's to give; one a manager made, on an owner's lent authority, does not
/// become an owner's when its person does.
#[tokio::test]
async fn a_key_a_manager_made_does_not_rise_with_its_person() -> Result<()> {
    let ready = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(xlarge_platform::apikeys::definitions())?;
    let email = "keyed@acme.com";
    invited(&ready, &ready.owner, email).await?;
    let manager = identity::get_user(&ready.handle, "manager@acme.com").await?;
    ready
        .call(
            &ready.owner,
            "identity.delegate",
            serde_json::json!({"id": manager.id}),
        )
        .await?;
    let grant = identity::sign_in(&ready.handle, "manager@acme.com", PASSWORD).await?;
    let files = Store::in_memory();
    let lent = Ctx::open(&ready.db, &files, "acme", &grant.token).await?;
    let mut secrets = Vec::new();
    for by in [&lent, &ready.owner] {
        let made = registry
            .call(
                by,
                "apikeys.add",
                serde_json::json!({"name": "reader", "person": email}),
            )
            .await?;
        secrets.push(made["secret"].as_str().expect("a secret").to_string());
    }
    role_becomes(&ready, &ready.owner, email, "owner").await?;
    let managers = identity::authenticate(&ready.handle, &secrets[0]).await;
    assert_eq!(managers.expect_err("ended").code, "apikeys.not_live");
    let owners = identity::authenticate(&ready.handle, &secrets[1]).await?;
    assert_eq!(owners.role, Role::Owner);
    Ok(())
}

/// The change an approver lets through ends the same ways in as the one an
/// owner makes at once.
#[tokio::test]
async fn an_approved_change_of_role_ends_the_same_ways_in() -> Result<()> {
    let ready = ready().await?;
    let effect = xlarge_platform::actions::sensitive_effects()
        .into_iter()
        .find(|effect| effect.action == "identity.set_role")
        .expect("the role change can wait for a yes");
    for (email, given) in [("asked@acme.com", false), ("asked-pw@acme.com", true)] {
        let (target, code) = invited(&ready, &ready.manager, email).await?;
        if given {
            given_a_password(&ready, &ready.manager, email).await?;
        }
        ready
            .handle
            .guarded(effect.body)
            .bind("about", target["id"].clone())
            .bind(
                "input",
                serde_json::json!({"email": email, "role": "owner"}),
            )
            .run()
            .await?;
        assert_eq!(
            identity::get_user(&ready.handle, email).await?.role()?,
            Role::Owner
        );
        assert!(
            identity::sign_in_with_code(&ready.handle, email, &code)
                .await
                .is_err()
        );
        assert!(
            identity::sign_in(&ready.handle, email, PASSWORD)
                .await
                .is_err()
        );
    }
    Ok(())
}
