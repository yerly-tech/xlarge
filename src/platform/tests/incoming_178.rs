//! Incoming mail (spec 178): a mailbox read over IMAP, its password sealed
//! and never shown, and a mail to an alias landed once — a reply on a
//! channel, a new lead, a new ticket — with its attachment kept. Its own
//! test binary, because the sealing key is one per process.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};

use futures::future::BoxFuture;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::incoming::{self, Arrived};
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::talk;
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);
static SECRET: LazyLock<String> =
    LazyLock::new(|| format!("pw-{}", xlarge_platform::ids::new_id()));

/// What the token endpoint answers, in order, and the addresses it was
/// called at. Only the XOAUTH2 test fills it.
static TOKENS: LazyLock<Mutex<VecDeque<(u16, String)>>> = LazyLock::new(Mutex::default);
static TOKEN_CALLS: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Mutex::default);

/// One egress for every test of this binary, set before any of them reaches
/// out: names resolved here, never by the network.
fn no_network() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let resolve: xlarge_platform::egress::Resolve = Arc::new(
            |host: String| -> BoxFuture<'static, Result<Vec<std::net::IpAddr>>> {
                let found: &[&str] = match host.as_str() {
                    "inside.example" => &["10.0.0.5"],
                    "mixed.example" => &["93.184.216.34", "127.0.0.1"],
                    "localhost" => &["127.0.0.1", "::1"],
                    _ => &["93.184.216.34"],
                };
                let found = found
                    .iter()
                    .map(|ip| ip.parse().expect("an address"))
                    .collect();
                Box::pin(async move { Ok(found) })
            },
        );
        let send: xlarge_platform::egress::Deliver = Arc::new(
            move |outgoing: xlarge_platform::egress::Outgoing| -> BoxFuture<
                'static,
                Result<xlarge_platform::egress::Answer>,
            > {
                Box::pin(async move {
                    TOKEN_CALLS.lock().expect("calls").push(outgoing.url);
                    let (status, body) = TOKENS.lock().expect("answers").pop_front().expect("a token");
                    Ok(xlarge_platform::egress::Answer {
                        status,
                        body: body.into_bytes(),
                    })
                })
            },
        );
        assert!(
            xlarge_platform::egress::stand_in_for_this_process(
                xlarge_platform::egress::Egress::stand_in(resolve, send)
            ),
            "the stand-in has to be first"
        );
    });
}

/// The subjects of the leads and tickets the landers were handed in one test.
#[derive(Debug, Default)]
struct Handed {
    leads: Vec<String>,
    tickets: Vec<String>,
}

tokio::task_local! {
    /// The test a lander runs for. A lander is said once per process and the
    /// tests of this binary run at once, so each test that lands mail runs
    /// in its own scope ([`landing`]) and asserts every letter handed over in
    /// it, never only the ones it expected.
    static HANDED: Arc<Mutex<Handed>>;
}

/// Run one test's body in its own scope of what the landers were handed.
async fn landing(body: impl std::future::Future<Output = Result<()>>) -> Result<()> {
    landers();
    HANDED.scope(Arc::default(), body).await
}

/// The leads and the tickets handed over so far in this test.
fn handed() -> (Vec<String>, Vec<String>) {
    let handed = HANDED.with(Arc::clone);
    let handed = handed.lock().expect("handed");
    (handed.leads.clone(), handed.tickets.clone())
}

fn this_test() -> Arc<Mutex<Handed>> {
    HANDED
        .try_with(Arc::clone)
        .expect("a lander ran outside the scope of a test")
}

fn landers() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        incoming::land_leads_with(Arc::new(|_ctx, arrived: Arrived| {
            Box::pin(async move {
                assert_eq!(arrived.from_address, "ada@example.com");
                this_test()
                    .lock()
                    .expect("leads")
                    .leads
                    .push(arrived.subject);
                Ok("L1".to_string())
            })
        }));
        // A ticket is a real row, under the letter's own id as the helpdesk
        // writes it, so a test counts the tickets the workspace holds.
        incoming::land_tickets_with(Arc::new(|ctx: Ctx, arrived: Arrived| {
            Box::pin(async move {
                // A letter the helpdesk refuses for what it says.
                if arrived.subject == "Cannot be a ticket" {
                    return Err(AppError::new("mail.incoming_no_lander"));
                }
                if arrived.subject == "Other company" {
                    return Err(AppError::forbidden("identity.not_in_company"));
                }
                if arrived.subject == "Taken" {
                    return Err(AppError::conflict("partners.code_taken"));
                }
                if arrived.subject == "Unknown" {
                    return Err(AppError::new("unknown"));
                }
                if arrived.subject == "Stale" {
                    return Err(AppError::conflict("partners.stale"));
                }
                this_test()
                    .lock()
                    .expect("tickets")
                    .tickets
                    .push(arrived.subject.clone());
                let id = if arrived.record.is_empty() {
                    xlarge_platform::ids::new_id()
                } else {
                    arrived.record.clone()
                };
                ctx.handle()
                    .conn()
                    .query("CREATE type::record('ticket', $id) SET title = $title")
                    .bind(("id", id.clone()))
                    .bind(("title", arrived.subject))
                    .await
                    .map_err(AppError::from)?
                    .check()
                    .map_err(AppError::from)?;
                Ok(id)
            })
        }));
    });
}

struct Ready {
    handle: xlarge_platform::db::Handle,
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
    ready_with(Store::in_memory()).await
}

/// The same workspace, its files kept in the store given.
async fn ready_with(files: Store) -> Result<Ready> {
    no_network();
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
    // Not recruitment: one test mails an app this workspace does not have.
    for module in ["crm", "partners", "helpdesk"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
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
    registry.add(incoming::definitions())?;
    let manager = sessions.swap_remove(1);
    let owner = sessions.swap_remove(0);
    Ok(Ready {
        handle,
        owner,
        manager,
        registry,
    })
}

fn letter(from: &str, to: &str, id: &str, subject: &str, body: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
    )
}

fn with_a_file(from: &str, to: &str, id: &str, subject: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=bound\r\n\r\n--bound\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPlease call.\r\n--bound\r\nContent-Type: text/plain; name=\"note.txt\"\r\nContent-Disposition: attachment; filename=\"note.txt\"\r\n\r\nhello file\r\n--bound--\r\n"
    )
}

/// One message the fake mailbox holds, and the size it says the message
/// has, when that is not the truth.
#[derive(Clone)]
struct Held {
    text: String,
    claimed: Option<usize>,
}

impl Held {
    fn plain(text: String) -> Self {
        Self {
            text,
            claimed: None,
        }
    }
}

/// What the fake mailbox heard: the XOAUTH2 lines, every command, and how
/// many connections were made to it.
#[derive(Clone, Default)]
struct Heard {
    auth: Arc<Mutex<Vec<String>>>,
    commands: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    uid_validity: Arc<AtomicUsize>,
    expunged: Arc<AtomicUsize>,
}

impl Heard {
    /// The messages whose whole body was asked for, by number.
    fn bodies_asked(&self) -> Vec<String> {
        self.commands
            .lock()
            .expect("the commands")
            .iter()
            .filter(|line| line.to_ascii_uppercase().contains("BODY.PEEK[]"))
            .filter_map(|line| line.split_whitespace().nth(2).map(str::to_string))
            .collect()
    }

    fn forget(&self) {
        self.commands.lock().expect("the commands").clear();
    }
}

/// Speaks just enough IMAP to hand over the messages it was given, once per
/// connection, for as many connections as the test opens.
async fn a_mailbox(messages: Vec<String>) -> u16 {
    a_mailbox_holding(
        messages.into_iter().map(Held::plain).collect(),
        Heard::default(),
    )
    .await
}

async fn a_mailbox_holding(held: Vec<Held>, heard: Heard) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            heard.connections.fetch_add(1, Ordering::SeqCst);
            let held = held.clone();
            let heard = heard.clone();
            tokio::spawn(async move {
                speak(
                    socket,
                    &held[heard.expunged.load(Ordering::SeqCst)..],
                    &heard,
                )
                .await;
            });
        }
    });
    port
}

/// The numbers a sequence set names: `3`, `2:5` or `2:*`.
fn numbers(set: &str, count: usize) -> Vec<usize> {
    let mut numbers = Vec::new();
    for part in set.split(',') {
        let (from, to) = part.split_once(':').unwrap_or((part, part));
        let read = |end: &str| {
            if end == "*" {
                count
            } else {
                end.parse().expect("a message number")
            }
        };
        numbers.extend(read(from).max(1)..=read(to).min(count));
    }
    numbers
}

fn message_id_in(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("Message-ID: "))
        .map(str::trim)
}

async fn speak(mut socket: tokio::net::TcpStream, held: &[Held], heard: &Heard) {
    let _ = socket.write_all(b"* OK IMAP4rev1 Service Ready\r\n").await;
    let mut carry = String::new();
    let mut waiting = false;
    let mut auth_tag = String::new();
    // A real client sends a handful of commands and one fetch a message,
    // then logs out. Past that the socket should already have closed.
    for _ in 0..(32 + 4 * held.len()) {
        let mut chunk = [0_u8; 1024];
        let Ok(n) = socket.read(&mut chunk).await else {
            return;
        };
        if n == 0 {
            return;
        }
        carry.push_str(&String::from_utf8_lossy(&chunk[..n]));
        while let Some(end) = carry.find("\r\n") {
            let line = carry[..end].to_string();
            carry = carry[end + 2..].to_string();
            let upper = line.to_ascii_uppercase();
            let tag = line.split_whitespace().next().unwrap_or("A");
            if waiting {
                waiting = false;
                heard.auth.lock().expect("the auth line").push(line);
                let _ = socket
                    .write_all(format!("{auth_tag} OK AUTHENTICATE completed\r\n").as_bytes())
                    .await;
                continue;
            }
            heard
                .commands
                .lock()
                .expect("the commands")
                .push(line.clone());
            if upper.contains(" AUTHENTICATE ") {
                auth_tag = tag.to_string();
                waiting = true;
                let _ = socket.write_all(b"+\r\n").await;
            } else if upper.contains(" LOGIN ") {
                let _ = socket
                    .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                    .await;
            } else if upper.contains(" SELECT ") {
                let count = held.len();
                let validity = heard.uid_validity.load(Ordering::SeqCst).max(1);
                let body = format!(
                    "* FLAGS (\\Seen)\r\n* {count} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY {validity}] UIDs valid\r\n* OK [UIDNEXT {}] Predicted next UID\r\n{tag} OK [READ-WRITE] SELECT completed\r\n",
                    count + 1
                );
                let _ = socket.write_all(body.as_bytes()).await;
            } else if upper.contains(" FETCH ") {
                let set = line.split_whitespace().nth(2).unwrap_or("1:*");
                for id in numbers(set, held.len()) {
                    let one = &held[id - 1];
                    let len = one.text.len();
                    let uid = if heard.uid_validity.load(Ordering::SeqCst) > 0 {
                        format!("UID {id} ")
                    } else {
                        String::new()
                    };
                    let response = if upper.contains("RFC822.SIZE") {
                        let header = match message_id_in(&one.text) {
                            Some(found) => format!("Message-ID: {found}\r\n\r\n"),
                            None => "\r\n".to_string(),
                        };
                        format!(
                            "* {id} FETCH ({uid}RFC822.SIZE {} INTERNALDATE \"14-Nov-2026 08:00:00 +0000\" BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header})\r\n",
                            one.claimed.unwrap_or(len),
                            header.len()
                        )
                    } else {
                        format!(
                            "* {id} FETCH (BODY[] {{{len}}}\r\n{} FLAGS (\\Seen))\r\n",
                            one.text
                        )
                    };
                    let _ = socket.write_all(response.as_bytes()).await;
                }
                let _ = socket
                    .write_all(format!("{tag} OK FETCH completed\r\n").as_bytes())
                    .await;
            } else if upper.contains(" LOGOUT ") {
                let _ = socket
                    .write_all(format!("* BYE\r\n{tag} OK LOGOUT completed\r\n").as_bytes())
                    .await;
                return;
            } else {
                let _ = socket.write_all(format!("{tag} OK\r\n").as_bytes()).await;
            }
        }
    }
    panic!("the fake mailbox was still talking after the reads it allows");
}

#[tokio::test]
async fn a_mail_to_an_alias_lands_once_and_the_password_stays_sealed() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let channel =
            talk::create_channel(&ready.handle, ready.owner.actor(), "Sales", None, "team").await?;

        let messages = vec![
            letter(
                "Sam <sam@example.com>",
                "desk@acme.test",
                "channel-1@example.com",
                "About the desk",
                "The channel should hear this.",
            ),
            with_a_file(
                "Ada <ada@example.com>",
                "sales@acme.test",
                "lead-1@example.com",
                "A new press",
            ),
            letter(
                "Bea <bea@example.com>",
                "support@acme.test",
                "ticket-1@example.com",
                "The door sticks",
                "It will not close.",
            ),
            letter(
                "Nobody <nobody@example.com>",
                "elsewhere@acme.test",
                "none-1@example.com",
                "Not for us",
                "No alias.",
            ),
        ];
        let port = a_mailbox(messages).await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        let entered = serde_json::json!({
            "host": "127.0.0.1",
            "port": port,
            "security": "none",
            "account": "inbox@acme.test",
            "password": &*SECRET,
            "folder": "INBOX",
        });
        let refused = ready
            .call(&ready.manager, "mail.set_box", entered.clone())
            .await
            .expect_err("the owner's alone");
        assert_eq!(refused.code, "action.not_allowed");

        let shown = ready.call(&ready.owner, "mail.set_box", entered).await?;
        assert_eq!(shown["mailbox"]["host"], "127.0.0.1");
        assert_eq!(shown["passwordKept"], true);
        assert!(
            !shown.to_string().contains(SECRET.as_str()),
            "the password came back: {shown}"
        );

        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({
                    "local": "Desk",
                    "target": "channel",
                    "record": channel.id,
                }),
            )
            .await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "sales", "target": "lead" }),
            )
            .await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "support", "target": "ticket" }),
            )
            .await?;

        let fetched = ready
            .call(&ready.owner, "mail.fetch", serde_json::json!({}))
            .await?;
        assert_eq!(fetched["landed"], 3, "{fetched}");
        assert_eq!(fetched["unmatched"], 1, "{fetched}");
        assert_eq!(fetched["skipped"], 0, "{fetched}");

        let mut messages = ready
            .handle
            .conn()
            .query("SELECT text FROM channel_message")
            .await
            .map_err(AppError::from)?;
        let texts: Vec<serde_json::Value> = messages.take(0).map_err(AppError::from)?;
        assert_eq!(texts.len(), 1, "{texts:?}");
        let text = texts[0]["text"].as_str().unwrap_or("");
        assert!(text.contains("About the desk"), "{text}");
        assert!(text.contains("sam@example.com"), "{text}");

        assert_eq!(
            handed(),
            (
                vec!["A new press".to_string()],
                vec!["The door sticks".to_string()]
            )
        );

        let mut files = ready
            .handle
            .conn()
            .query("SELECT name, about FROM attachment")
            .await
            .map_err(AppError::from)?;
        let files: Vec<serde_json::Value> = files.take(0).map_err(AppError::from)?;
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0]["name"], "note.txt");
        assert_eq!(files[0]["about"], "crm_lead:L1");

        let again = ready
            .call(&ready.owner, "mail.fetch", serde_json::json!({}))
            .await?;
        assert_eq!(again["landed"], 0, "{again}");
        assert_eq!(again["skipped"], 4, "{again}");
        assert_eq!(
            handed(),
            (
                vec!["A new press".to_string()],
                vec!["The door sticks".to_string()]
            )
        );

        let mut secret = ready
            .handle
            .conn()
            .query("SELECT sealed FROM mail_box_secret")
            .await
            .map_err(AppError::from)?;
        let secret: Vec<serde_json::Value> = secret.take(0).map_err(AppError::from)?;
        let sealed = secret[0]["sealed"].as_str().unwrap_or("");
        assert!(!sealed.is_empty());
        assert!(!sealed.contains(SECRET.as_str()), "{sealed}");

        let mut audit = ready
            .handle
            .conn()
            .query("SELECT * FROM audit")
            .await
            .map_err(AppError::from)?;
        let audit: Vec<serde_json::Value> = audit.take(0).map_err(AppError::from)?;
        let audit = serde_json::to_string(&audit).unwrap_or_default();
        assert!(
            !audit.contains(SECRET.as_str()),
            "the password is in the chain"
        );
        Ok(())
    })
    .await
}

/// Incoming IMAP signs in with XOAUTH2 from the workspace grant. A token still
/// valid is not renewed; one within a minute of expiring is.
#[tokio::test]
async fn incoming_imap_signs_in_with_xoauth2_and_renews_before_the_token_expires() -> Result<()> {
    let ready = ready().await?;
    let heard = Heard::default();
    let port = a_mailbox_holding(Vec::new(), heard.clone()).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    TOKENS.lock().expect("answers").extend([
        (
            200_u16,
            r#"{"access_token":"access-1","expires_in":100,"token_type":"Bearer"}"#.to_string(),
        ),
        (
            200_u16,
            r#"{"access_token":"access-2","expires_in":100,"token_type":"Bearer"}"#.to_string(),
        ),
    ]);
    let asked: xlarge_platform::mail_server::Setting = serde_json::from_value(serde_json::json!({
        "host": "127.0.0.1",
        "port": 2525,
        "security": "none",
        "auth": "xoauth2",
        "provider": "gmail",
        "clientId": "client.inbox",
        "clientSecret": "secret-inbox",
        "refreshToken": "refresh-inbox",
        "account": "inbox@acme.test",
        "from": "inbox@acme.test",
    }))
    .expect("the server form");
    xlarge_platform::mail_server::set(&ready.handle, asked).await?;
    let shown = ready
        .call(
            &ready.owner,
            "mail.set_box",
            serde_json::json!({
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "xoauth2",
                "account": "inbox@acme.test",
                "folder": "INBOX",
            }),
        )
        .await?;
    assert_eq!(shown["mailbox"]["auth"], "xoauth2");
    assert_eq!(shown["passwordKept"], false, "{shown}");

    ready
        .owner
        .db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-11-14T08:00:00Z").expect("a time"));
    ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await?;
    ready
        .owner
        .db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-11-14T08:00:30Z").expect("a time"));
    ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await?;
    assert_eq!(
        TOKEN_CALLS.lock().expect("calls").len(),
        1,
        "a fresh token was bought again too soon"
    );
    ready
        .owner
        .db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-11-14T08:00:50Z").expect("a time"));
    ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await?;
    assert_eq!(
        TOKEN_CALLS.lock().expect("calls").len(),
        2,
        "the token was not renewed"
    );

    let lines = heard.auth.lock().expect("the auth line").clone();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        lines[0],
        xlarge_platform::mail::xoauth2_initial("inbox@acme.test", "access-1")
    );
    assert_eq!(lines[1], lines[0]);
    assert_eq!(
        lines[2],
        xlarge_platform::mail::xoauth2_initial("inbox@acme.test", "access-2")
    );
    Ok(())
}

/// A message of about `size` bytes, to no alias.
fn padded(id: &str, size: usize) -> String {
    let text = letter(
        "Sam <sam@example.com>",
        "nobody@acme.test",
        id,
        "Padded",
        "",
    );
    let pad = size.saturating_sub(text.len());
    letter(
        "Sam <sam@example.com>",
        "nobody@acme.test",
        id,
        "Padded",
        &"x".repeat(pad),
    )
}

fn a_box(host: &str, port: u16, security: &str) -> serde_json::Value {
    serde_json::json!({
        "host": host,
        "port": port,
        "security": security,
        "account": "inbox@acme.test",
        "password": &*SECRET,
        "folder": "INBOX",
    })
}

/// A mailbox a workspace names is a place this server connects to: one inside
/// its own network is refused when it is entered and again when it is read,
/// a name that resolves inside included, unless the server's operator allowed
/// that very place.
#[tokio::test]
async fn a_mailbox_inside_the_network_is_refused_unless_the_operator_allowed_that_place()
-> Result<()> {
    let ready = ready().await?;
    let heard = Heard::default();
    let port = a_mailbox_holding(
        vec![Held::plain(letter(
            "Sam <sam@example.com>",
            "nobody@acme.test",
            "inside-1@example.com",
            "Hello",
            "Hi.",
        ))],
        heard.clone(),
    )
    .await;

    for (host, port, security) in [
        ("127.0.0.1", port, "none"),
        ("localhost", port, "none"),
        ("inside.example", 993, "tls"),
        ("mixed.example", 993, "tls"),
        ("169.254.169.254", 143, "starttls"),
        ("10.1.2.3", 993, "tls"),
    ] {
        let refused = ready
            .call(&ready.owner, "mail.set_box", a_box(host, port, security))
            .await
            .expect_err("a place inside");
        assert_eq!(refused.code, "mail.box_address_refused", "{host}");
        assert_eq!(refused.field.as_deref(), Some("host"), "{host}");
    }

    // Another port on the same machine is not the place the operator named.
    incoming::allow_inside("127.0.0.1:1")?;
    let refused = ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await
        .expect_err("another port");
    assert_eq!(refused.code, "mail.box_address_refused");

    // A row entered before the check is held to it when it is read.
    ready
        .handle
        .conn()
        .query(
            "UPSERT type::record('mail_box', 'the') SET host = '127.0.0.1', port = $port,
                 security = 'none', account = 'inbox@acme.test', auth = 'password',
                 folder = 'INBOX', set_at = time::now(), version = 1;",
        )
        .bind(("port", i64::from(port)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let refused = ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await
        .expect_err("a row inside");
    assert_eq!(refused.code, "mail.box_address_refused");
    assert_eq!(
        heard.connections.load(Ordering::SeqCst),
        0,
        "the server connected to a place inside"
    );

    assert!(incoming::allow_inside("no port here").is_err());
    assert!(incoming::allow_inside("127.0.0.1:0").is_err());
    incoming::allow_inside(&format!(" 127.0.0.1:{port} "))?;
    let mut entered = a_box("127.0.0.1", port, "none");
    entered["version"] = 1.into();
    ready.call(&ready.owner, "mail.set_box", entered).await?;
    let fetched = ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await?;
    assert_eq!(fetched["unmatched"], 1, "{fetched}");
    assert_eq!(heard.connections.load(Ordering::SeqCst), 1);
    Ok(())
}

/// A read takes one message at a time. A message larger than the limit by
/// its own size is never fetched; one that says it is small and is not is cut
/// off where the limit ends; past so many messages the rest waits for the
/// next read; one already read is not fetched again.
#[tokio::test]
async fn a_mailbox_is_read_one_message_at_a_time_within_its_limits() -> Result<()> {
    let ready = ready().await?;
    let heard = Heard::default();
    let liar = padded("liar-5@example.com", 200_000);
    let held = vec![
        Held::plain(padded("one-1@example.com", 400)),
        Held {
            text: padded("large-2@example.com", 400),
            claimed: Some(9_000),
        },
        Held::plain(padded("three-3@example.com", 400)),
        Held::plain(padded("four-4@example.com", 400)),
        Held {
            text: liar,
            claimed: Some(400),
        },
        Held::plain(padded("six-6@example.com", 400)),
    ];
    let port = a_mailbox_holding(held, heard.clone()).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await?;
    let limits = incoming::ReadLimits {
        largest: 2_000,
        messages: 2,
        bytes: 1_000_000,
        listed: 100,
    };

    let first = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!(
        (first.landed, first.skipped, first.unmatched, first.waiting),
        (0, 0, 3, 3),
        "{first:?}"
    );
    assert_eq!(heard.bodies_asked(), ["1", "3"]);

    heard.forget();
    let second = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!(
        (
            second.landed,
            second.skipped,
            second.unmatched,
            second.waiting
        ),
        (0, 3, 2, 1),
        "{second:?}"
    );
    assert_eq!(heard.bodies_asked(), ["4", "5"]);

    heard.forget();
    let third = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!(
        (third.landed, third.skipped, third.unmatched, third.waiting),
        (0, 5, 1, 0),
        "{third:?}"
    );
    assert_eq!(heard.bodies_asked(), ["6"]);

    heard.forget();
    let fourth = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!(
        (fourth.skipped, fourth.unmatched, fourth.waiting),
        (6, 0, 0),
        "{fourth:?}"
    );
    assert!(heard.bodies_asked().is_empty());
    Ok(())
}

/// A photo whose base64 lost one character is kept as it was written: it does
/// not stop its letter, nor the letter after it.
#[tokio::test]
async fn a_damaged_photo_does_not_stop_its_letter_or_the_next_one() -> Result<()> {
    // A whole small JPEG, `!` in the place of its ninth character.
    const DAMAGED: &str = "/9j/4AAQ!kZJRgABAQAAAQABAAD/2Q==";
    let ready = ready().await?;
    let channel =
        talk::create_channel(&ready.handle, ready.owner.actor(), "Desk", None, "team").await?;
    incoming::set_alias(
        &ready.handle,
        incoming::AliasSetting {
            local: "desk".into(),
            target: "channel".into(),
            record: Some(channel.id.clone()),
        },
    )
    .await?;
    let photo = format!(
        "From: Sam <sam@example.com>\r\nTo: desk@acme.test\r\nSubject: The photo\r\nMessage-ID: <photo-1@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=bound\r\n\r\n--bound\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the photo.\r\n--bound\r\nContent-Type: image/jpeg; name=\"photo.jpg\"\r\nContent-Disposition: attachment; filename=\"photo.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{DAMAGED}\r\n--bound--\r\n"
    );
    let after = letter(
        "Sam <sam@example.com>",
        "desk@acme.test",
        "after-2@example.com",
        "And then",
        "An ordinary letter.",
    );
    let port = a_mailbox(vec![photo, after]).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await?;

    let fetched = incoming::fetch_within(&ready.owner, &incoming::ReadLimits::default()).await?;
    assert_eq!((fetched.landed, fetched.waiting), (2, 0), "{fetched:?}");

    let mut found = ready
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM attachment WHERE name = 'photo.jpg'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    assert_eq!(ids.len(), 1, "{ids:?}");
    let (_, bytes) =
        xlarge_platform::files::read(&ready.handle, ready.owner.files(), &ids[0]).await?;
    assert_eq!(bytes, DAMAGED.as_bytes());
    Ok(())
}

/// An address is not pointed at an app the workspace does not have.
#[tokio::test]
async fn an_alias_to_an_app_the_workspace_does_not_have_is_refused() -> Result<()> {
    let ready = ready().await?;
    let refused = ready
        .call(
            &ready.manager,
            "mail.set_alias",
            serde_json::json!({
                "local": "jobs", "target": "opening", "record": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            }),
        )
        .await
        .expect_err("no such app here");
    assert_eq!(refused.code, "entitlement.not_enabled");
    assert_eq!(refused.field.as_deref(), Some("target"));
    assert!(incoming::aliases(&ready.handle).await?.is_empty());
    Ok(())
}

/// Letters to an app the workspace does not have wait without taking a later
/// read's limit: the letters after them still land.
#[tokio::test]
async fn letters_waiting_for_an_app_do_not_hold_back_the_ones_after_them() -> Result<()> {
    let ready = ready().await?;
    let channel =
        talk::create_channel(&ready.handle, ready.owner.actor(), "Desk", None, "team").await?;
    for (local, target, record) in [
        ("jobs", "opening", "01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        ("desk", "channel", channel.id.as_str()),
    ] {
        incoming::set_alias(
            &ready.handle,
            incoming::AliasSetting {
                local: local.into(),
                target: target.into(),
                record: Some(record.into()),
            },
        )
        .await?;
    }
    let heard = Heard::default();
    let sent = |to: &str, id: &str| {
        Held::plain(letter(
            "Sam <sam@example.com>",
            to,
            id,
            "Hello",
            "Words of the letter.",
        ))
    };
    let held = vec![
        sent("jobs@acme.test", "job-1@example.com"),
        sent("jobs@acme.test", "job-2@example.com"),
        sent("desk@acme.test", "desk-3@example.com"),
    ];
    let port = a_mailbox_holding(held, heard.clone()).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await?;
    let limits = incoming::ReadLimits {
        messages: 1,
        ..incoming::ReadLimits::default()
    };

    for (body, landed, waiting) in [("1", 0, 3), ("2", 0, 3), ("3", 1, 2)] {
        heard.forget();
        let fetched = incoming::fetch_within(&ready.owner, &limits).await?;
        assert_eq!(heard.bodies_asked(), [body], "{fetched:?}");
        assert_eq!(
            (fetched.landed, fetched.waiting),
            (landed, waiting),
            "{fetched:?}"
        );
    }
    heard.forget();
    let fetched = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!((fetched.skipped, fetched.waiting), (1, 2), "{fetched:?}");
    assert!(heard.bodies_asked().is_empty());
    Ok(())
}

/// Send the identity schema back to `version` and run its upgrade again.
async fn upgrade_from(ready: &Ready, version: u32) -> Result<()> {
    ready
        .handle
        .conn()
        .query(format!(
            "UPDATE type::record('{table}', 'identity') SET version = {version}, fingerprint = NONE;",
            table = xlarge_platform::schema::VERSION_TABLE
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    identity::migrate(&ready.handle).await?;
    Ok(())
}

async fn run(ready: &Ready, query: &str) -> Result<()> {
    ready
        .handle
        .conn()
        .query(query.to_string())
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn count(ready: &Ready, table: &str) -> Result<usize> {
    let mut found = ready
        .handle
        .conn()
        .query(format!("SELECT VALUE id FROM {table}"))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.len())
}

/// What `mail.fetch` answered, as (landed, skipped, held).
async fn read_box(ready: &Ready) -> Result<(i64, i64, i64)> {
    let fetched = ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await?;
    let number = |field: &str| fetched[field].as_i64().unwrap_or(-1);
    Ok((number("landed"), number("skipped"), number("held")))
}

/// The letters `mail.waiting` lists for the owner, as (message id, review),
/// sorted.
async fn waiting_letters(ready: &Ready) -> Result<Vec<(String, String)>> {
    let listed = ready
        .call(&ready.owner, "mail.waiting", serde_json::json!({}))
        .await?;
    let mut found: Vec<(String, String)> = listed["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            (
                item["messageId"].as_str().unwrap_or("").to_string(),
                item["review"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    found.sort();
    Ok(found)
}

async fn decide(ready: &Ready, message_id: &str, decision: &str) -> Result<serde_json::Value> {
    ready
        .call(
            &ready.owner,
            "mail.decide_waiting",
            serde_json::json!({ "messageId": message_id, "decision": decision }),
        )
        .await
}

fn from_cem(to: &str, id: &str, subject: &str) -> Held {
    Held::plain(letter(
        "Cem <cem@example.com>",
        to,
        id,
        subject,
        "Words of the letter.",
    ))
}

/// A reader stopped before version 104 left its letter's row with nothing
/// landed. It stopped before the lander ran, or after the lander wrote the
/// record under an id of its own and before the row said so: the row is the
/// same, and a record from before 104 does not name its letter. Landing it
/// again could give the customer a second ticket, and skipping it could lose
/// the letter, so the upgrade does neither: the letter waits for the owner,
/// who finds it in `mail.waiting` and lands it or leaves it. A letter that
/// landed whole stays done, and the upgrade run again holds nothing again.
#[tokio::test]
async fn a_letter_a_crash_left_unlanded_before_version_104_waits_for_the_owner() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        incoming::set_alias(
            &ready.handle,
            incoming::AliasSetting {
                local: "help".into(),
                target: "ticket".into(),
                record: None,
            },
        )
        .await?;
        // What version 104's fill made of three letters read before it: one
        // whose reader stopped before the ticket, one whose reader stopped
        // after the ticket and before the row said so (the ticket is there,
        // under an id the row does not name), and one landed whole.
        run(
            &ready,
            "CREATE ticket:old1 SET title = 'Its ticket was written';
             CREATE mail_fetched SET message_id = 'crashed-1@example.com', alias = 'help',
                 target = 'ticket', landed = NONE, done = true, claim = NONE;
             CREATE mail_fetched SET message_id = 'written-1@example.com', alias = 'help',
                 target = 'ticket', landed = NONE, done = true, claim = NONE;
             CREATE mail_fetched SET message_id = 'whole-1@example.com', alias = 'help',
                 target = 'ticket', landed = 'T0', done = true, claim = NONE;",
        )
        .await?;
        upgrade_from(&ready, 104).await?;

        let heard = Heard::default();
        let port = a_mailbox_holding(
            vec![
                from_cem(
                    "help@acme.test",
                    "crashed-1@example.com",
                    "Left behind by a crash",
                ),
                from_cem(
                    "help@acme.test",
                    "written-1@example.com",
                    "Its ticket was written",
                ),
                from_cem("help@acme.test", "whole-1@example.com", "Landed whole"),
            ],
            heard.clone(),
        )
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;

        assert_eq!(read_box(&ready).await?, (0, 1, 2));
        assert_eq!(handed(), (Vec::new(), Vec::new()));
        assert!(heard.bodies_asked().is_empty(), "a held letter was fetched");
        assert_eq!(count(&ready, "ticket").await?, 1);
        assert_eq!(
            waiting_letters(&ready).await?,
            [
                ("crashed-1@example.com".to_string(), "unsure".to_string()),
                ("written-1@example.com".to_string(), "unsure".to_string()),
            ]
        );
        let refused = ready
            .call(&ready.manager, "mail.waiting", serde_json::json!({}))
            .await
            .expect_err("the owner's alone");
        assert_eq!(refused.code, "action.not_allowed");
        let refused = decide(&ready, "whole-1@example.com", "land")
            .await
            .expect_err("a letter that is done");
        assert_eq!(refused.code, "mail.waiting_no_such");
        let refused = decide(&ready, "crashed-1@example.com", "later")
            .await
            .expect_err("no such decision");
        assert_eq!(refused.code, "mail.waiting_bad_decision");

        // The owner finds the ticket of the one and not of the other.
        decide(&ready, "written-1@example.com", "leave").await?;
        decide(&ready, "crashed-1@example.com", "land").await?;
        heard.forget();
        assert_eq!(read_box(&ready).await?, (1, 2, 0));
        let crashed = (Vec::new(), vec!["Left behind by a crash".to_string()]);
        assert_eq!(handed(), crashed);
        assert_eq!(heard.bodies_asked(), ["1"]);
        assert_eq!(count(&ready, "ticket").await?, 2);
        assert!(waiting_letters(&ready).await?.is_empty());

        // A later schema runs the whole file again: nothing is held again.
        upgrade_from(&ready, 104).await?;
        heard.forget();
        assert_eq!(read_box(&ready).await?, (0, 3, 0));
        assert_eq!(handed(), crashed);
        assert!(heard.bodies_asked().is_empty());
        assert!(waiting_letters(&ready).await?.is_empty());
        assert_eq!(count(&ready, "ticket").await?, 2);
        Ok(())
    })
    .await
}

/// A workspace upgraded straight from before version 104: its rows have no
/// `done` at all. Version 104's fill and the hold after it run in one
/// upgrade, in that order: a letter left unlanded waits for the owner, and one
/// landed whole is done.
#[tokio::test]
async fn an_upgrade_from_before_version_104_holds_a_letter_left_unlanded() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        incoming::set_alias(
            &ready.handle,
            incoming::AliasSetting {
                local: "help".into(),
                target: "ticket".into(),
                record: None,
            },
        )
        .await?;
        // The table as version 103 had it, and two rows it wrote.
        run(
            &ready,
            "REMOVE FIELD IF EXISTS done ON mail_fetched;
             REMOVE FIELD IF EXISTS record ON mail_fetched;
             REMOVE FIELD IF EXISTS claim ON mail_fetched;
             REMOVE FIELD IF EXISTS claimed_at ON mail_fetched;
             REMOVE FIELD IF EXISTS review ON mail_fetched;
             REMOVE FIELD IF EXISTS alias_record ON mail_fetched;
             REMOVE FIELD IF EXISTS alias_target ON mail_fetched;
             CREATE mail_fetched SET message_id = 'crashed-2@example.com', alias = 'help',
                 target = 'ticket', landed = NONE;
             CREATE mail_fetched SET message_id = 'whole-2@example.com', alias = 'help',
                 target = 'ticket', landed = 'T0';",
        )
        .await?;
        let mut before = ready
            .handle
            .conn()
            .query("SELECT VALUE done FROM mail_fetched")
            .await
            .map_err(AppError::from)?;
        let before: Vec<Option<bool>> = before.take(0).map_err(AppError::from)?;
        assert_eq!(before, [None, None], "the rows are not as 103 left them");
        upgrade_from(&ready, 103).await?;

        let port = a_mailbox(vec![
            letter(
                "Cem <cem@example.com>",
                "help@acme.test",
                "crashed-2@example.com",
                "Left behind by a crash",
                "Words.",
            ),
            letter(
                "Cem <cem@example.com>",
                "help@acme.test",
                "whole-2@example.com",
                "Landed whole",
                "Words.",
            ),
        ])
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;
        assert_eq!(read_box(&ready).await?, (0, 1, 1));
        assert_eq!(handed(), (Vec::new(), Vec::new()));
        assert_eq!(
            waiting_letters(&ready).await?,
            [("crashed-2@example.com".to_string(), "unsure".to_string())]
        );
        Ok(())
    })
    .await
}

/// A letter waiting to be landed again (its reader stopped after it claimed
/// it) is held for the owner when its address now lands somewhere else, or
/// nowhere: a read never lands old mail where the address happens to point
/// now, and a held letter is not fetched again at every read. The owner's
/// `land` lands it where its address lands now.
#[tokio::test]
async fn a_waiting_letter_whose_address_moved_or_went_away_waits_for_the_owner() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let before =
            talk::create_channel(&ready.handle, ready.owner.actor(), "Before", None, "team")
                .await?;
        let now =
            talk::create_channel(&ready.handle, ready.owner.actor(), "Now", None, "team").await?;
        // `help` was the helpdesk's address and is a channel's now; `desk`
        // landed on one channel and lands on another now; `old` is gone.
        for (local, record) in [("help", now.id.as_str()), ("desk", now.id.as_str())] {
            incoming::set_alias(
                &ready.handle,
                incoming::AliasSetting {
                    local: local.into(),
                    target: "channel".into(),
                    record: Some(record.into()),
                },
            )
            .await?;
        }
        // Three letters whose readers stopped after the claim.
        run(
            &ready,
            &format!(
                "CREATE mail_fetched SET message_id = 'moved-1@example.com', alias = 'help',
                     target = 'ticket', done = false, record = 'r-moved', claim = NONE;
                 CREATE mail_fetched SET message_id = 'moved-2@example.com', alias = 'desk',
                     target = 'channel', alias_record = '{before}', done = false,
                     record = 'r-desk', claim = NONE;
                 CREATE mail_fetched SET message_id = 'gone-1@example.com', alias = 'old',
                     target = 'ticket', done = false, record = 'r-gone', claim = NONE;",
                before = before.id
            ),
        )
        .await?;
        let heard = Heard::default();
        let port = a_mailbox_holding(
            vec![
                from_cem("help@acme.test", "moved-1@example.com", "To the old desk"),
                from_cem(
                    "desk@acme.test",
                    "moved-2@example.com",
                    "To the first channel",
                ),
                from_cem("old@acme.test", "gone-1@example.com", "To an old address"),
            ],
            heard.clone(),
        )
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;

        assert_eq!(read_box(&ready).await?, (0, 0, 3));
        assert_eq!(heard.bodies_asked(), ["1", "2", "3"]);
        assert_eq!(handed(), (Vec::new(), Vec::new()));
        assert_eq!(count(&ready, "channel_message").await?, 0);
        assert_eq!(
            waiting_letters(&ready).await?,
            [
                ("gone-1@example.com".to_string(), "gone".to_string()),
                ("moved-1@example.com".to_string(), "moved".to_string()),
                ("moved-2@example.com".to_string(), "moved".to_string()),
            ]
        );

        heard.forget();
        assert_eq!(read_box(&ready).await?, (0, 0, 3));
        assert!(heard.bodies_asked().is_empty(), "a held letter was fetched");

        decide(&ready, "moved-1@example.com", "land").await?;
        decide(&ready, "moved-2@example.com", "leave").await?;
        decide(&ready, "gone-1@example.com", "leave").await?;
        heard.forget();
        assert_eq!(read_box(&ready).await?, (1, 2, 0));
        assert_eq!(heard.bodies_asked(), ["1"]);
        assert_eq!(handed(), (Vec::new(), Vec::new()));
        let mut posted = ready
            .handle
            .conn()
            .query("SELECT VALUE record::id(channel) FROM channel_message")
            .await
            .map_err(AppError::from)?;
        let posted: Vec<String> = posted.take(0).map_err(AppError::from)?;
        assert_eq!(posted, std::slice::from_ref(&now.id));
        assert!(waiting_letters(&ready).await?.is_empty());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn an_approved_letter_keeps_its_files_on_the_ticket_after_a_move() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let id = "files@example.com";
        let port = a_mailbox_holding(
            vec![Held::plain(with_a_file(
                "Cem <cem@example.com>",
                "help@acme.test",
                id,
                "Broken door",
            ))],
            Heard::default(),
        )
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "help", "target": "ticket" }),
            )
            .await?;
        run(
            &ready,
            "DEFINE EVENT fail_file ON attachment WHEN $event = 'CREATE' THEN { THROW 'file failed' };",
        )
        .await?;
        assert!(read_box(&ready).await.is_err(), "the file should fail");
        assert_eq!(count(&ready, "attachment").await?, 0);
        let mut tickets = ready
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM ticket")
            .await
            .map_err(AppError::from)?;
        let tickets: Vec<String> = tickets.take(0).map_err(AppError::from)?;
        assert_eq!(tickets.len(), 1);

        let channel =
            talk::create_channel(&ready.handle, ready.owner.actor(), "Now", None, "team").await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "help", "target": "channel", "record": channel.id }),
            )
            .await?;
        assert_eq!(read_box(&ready).await?, (0, 0, 1));
        decide(&ready, id, "land").await?;
        assert!(read_box(&ready).await.is_err(), "the file still fails");
        assert_eq!(count(&ready, "attachment").await?, 0);
        // The route has not changed since approval. Only storage recovered.
        run(&ready, "REMOVE EVENT fail_file ON attachment").await?;
        assert_eq!(read_box(&ready).await?, (1, 0, 0));
        let mut files = ready
            .handle
            .conn()
            .query("SELECT VALUE about FROM attachment")
            .await
            .map_err(AppError::from)?;
        let files: Vec<String> = files.take(0).map_err(AppError::from)?;
        assert_eq!(files, [format!("ticket:{}", tickets[0])]);
        assert_eq!(count(&ready, "channel_message").await?, 0);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn an_approved_letter_can_be_left_before_another_read() -> Result<()> {
    let ready = ready().await?;
    let id = "old@example.com";
    run(
        &ready,
        "CREATE mail_fetched SET message_id = 'old@example.com', alias = 'help',
             target = 'ticket', done = false, review = 'unsure';",
    )
    .await?;
    decide(&ready, id, "land").await?;
    assert_eq!(
        waiting_letters(&ready).await?,
        [(id.into(), "approved".into())]
    );
    assert_eq!(decide(&ready, id, "leave").await?["review"], "left");
    assert!(waiting_letters(&ready).await?.is_empty());
    Ok(())
}

/// One read takes so many bytes of messages, and the rest waits.
#[tokio::test]
async fn a_mailbox_read_stops_at_its_total() -> Result<()> {
    let ready = ready().await?;
    let heard = Heard::default();
    let held = ["a-1@example.com", "b-2@example.com", "c-3@example.com"]
        .into_iter()
        .map(|id| Held::plain(padded(id, 600)))
        .collect();
    let port = a_mailbox_holding(held, heard.clone()).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await?;
    let limits = incoming::ReadLimits {
        largest: 2_000,
        messages: 10,
        bytes: 1_500,
        listed: 100,
    };
    let first = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!((first.unmatched, first.waiting), (2, 1), "{first:?}");
    assert_eq!(heard.bodies_asked(), ["1", "2"]);
    heard.forget();
    let second = incoming::fetch_within(&ready.owner, &limits).await?;
    assert_eq!(
        (second.skipped, second.unmatched, second.waiting),
        (2, 1, 0),
        "{second:?}"
    );
    assert_eq!(heard.bodies_asked(), ["3"]);

    // The night's read takes the limits a server keeps.
    let nightly = incoming::ReadLimits::default();
    assert_eq!(nightly.largest, 8_000_000);
    assert!(nightly.messages > 0 && nightly.bytes >= nightly.largest);
    Ok(())
}

/// A JPEG cut off half way: its second segment says it is longer than what
/// is left of the file.
const CUT_JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBg==";
/// A small PDF that is kept as it is.
const GOOD_PDF: &str = "JVBERi0xLjQKJSBhIHNtYWxsIGdvb2QgZmlsZQolJUVPRgo=";

/// A letter with two files: a picture cut off half way, then a good PDF.
fn with_a_cut_picture(from: &str, to: &str, id: &str, subject: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=bound\r\n\r\n--bound\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe photo and the offer.\r\n--bound\r\nContent-Type: image/jpeg; name=\"photo.jpg\"\r\nContent-Disposition: attachment; filename=\"photo.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{CUT_JPEG}\r\n--bound\r\nContent-Type: application/pdf; name=\"offer.pdf\"\r\nContent-Disposition: attachment; filename=\"offer.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{GOOD_PDF}\r\n--bound--\r\n"
    )
}

/// The names of the files on one record, sorted.
async fn names_on(ready: &Ready, about: &str) -> Result<Vec<String>> {
    let mut names: Vec<String> = xlarge_platform::files::about(ready.owner.handle(), about)
        .await?
        .into_iter()
        .map(|file| file.name)
        .collect();
    names.sort();
    Ok(names)
}

/// The words of the file of this name on one record.
async fn words_of(ready: &Ready, about: &str, name: &str) -> Result<String> {
    let found = xlarge_platform::files::about(ready.owner.handle(), about)
        .await?
        .into_iter()
        .find(|file| file.name == name)
        .ok_or_else(|| AppError::not_found("files.not_found"))?;
    let (_, bytes) =
        xlarge_platform::files::read(ready.owner.handle(), ready.owner.files(), &found.id).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What `mail.fetch` answered, by field.
async fn fetched(ready: &Ready) -> Result<serde_json::Value> {
    ready
        .call(&ready.owner, "mail.fetch", serde_json::json!({}))
        .await
}

/// A letter whose picture cannot be kept lands with its other files, and a
/// note named after the picture says, in the workspace's language, what was
/// left out. The letter after it lands in the same read, and a second read
/// adds nothing.
#[tokio::test]
async fn a_picture_that_cannot_be_kept_leaves_a_note_and_the_letters_after_it_land() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        xlarge_platform::language::set_workspace(&ready.owner, Some("de")).await?;
        let port = a_mailbox(vec![
            with_a_cut_picture(
                "Ada <ada@example.com>",
                "sales@acme.test",
                "cut-1@example.com",
                "A photo and an offer",
            ),
            letter(
                "Ada <ada@example.com>",
                "sales@acme.test",
                "cut-2@example.com",
                "After the photo",
                "Please call.",
            ),
        ])
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "sales", "target": "lead" }),
            )
            .await?;

        let first = fetched(&ready).await?;
        assert_eq!(first["landed"], 2, "{first}");
        assert_eq!(first["failed"], 0, "{first}");
        assert_eq!(handed().0, ["A photo and an offer", "After the photo"]);
        assert_eq!(
            names_on(&ready, "crm_lead:L1").await?,
            ["offer.pdf", "photo.jpg.txt"]
        );
        let note = words_of(&ready, "crm_lead:L1", "photo.jpg.txt").await?;
        let sentence = xlarge_platform::i18n::say("de", "files.picture_unreadable", &[]);
        assert!(note.contains(&sentence), "{note}");
        assert!(note.contains("photo.jpg"), "{note}");
        assert!(
            words_of(&ready, "crm_lead:L1", "offer.pdf")
                .await?
                .starts_with("%PDF-1.4")
        );

        let second = fetched(&ready).await?;
        assert_eq!(
            (&second["landed"], &second["skipped"]),
            (&0.into(), &2.into()),
            "{second}"
        );
        assert_eq!(
            names_on(&ready, "crm_lead:L1").await?,
            ["offer.pdf", "photo.jpg.txt"]
        );
        assert_eq!(count(&ready, "attachment").await?, 2);
        Ok(())
    })
    .await
}

fn from_ada(to: &str, id: &str, subject: &str) -> Held {
    Held::plain(letter("Ada <ada@example.com>", to, id, subject, "Words."))
}

async fn refusing_mailbox(ready: &Ready, letters: Vec<Held>) -> Result<Heard> {
    let heard = Heard::default();
    let port = a_mailbox_holding(letters, heard.clone()).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    ready
        .call(
            &ready.owner,
            "mail.set_box",
            a_box("127.0.0.1", port, "none"),
        )
        .await?;
    for (local, target) in [("help", "ticket"), ("sales", "lead")] {
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": local, "target": target }),
            )
            .await?;
    }
    Ok(heard)
}

#[tokio::test]
async fn refused_letters_do_not_spend_the_next_reads_budget() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let heard = refusing_mailbox(
            &ready,
            vec![
                from_ada("help@acme.test", "one@example.com", "Cannot be a ticket"),
                from_ada("help@acme.test", "two@example.com", "Taken"),
                from_ada("help@acme.test", "three@example.com", "Other company"),
                from_ada("sales@acme.test", "four@example.com", "Good"),
            ],
        )
        .await?;
        let limits = incoming::ReadLimits {
            messages: 2,
            ..Default::default()
        };
        let first = incoming::fetch_within(&ready.owner, &limits).await?;
        assert_eq!(first.failed, 2);
        let second = incoming::fetch_within(&ready.owner, &limits).await?;
        assert_eq!((second.held, second.failed, second.landed), (2, 1, 1));
        assert_eq!(handed().0, ["Good"]);
        assert_eq!(heard.bodies_asked(), ["1", "2", "3", "4"]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn refused_letters_wait_for_the_owner_to_retry_or_leave() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        xlarge_platform::language::set_workspace(&ready.owner, Some("de")).await?;
        let heard = refusing_mailbox(
            &ready,
            vec![
                from_ada("help@acme.test", "one@example.com", "Cannot be a ticket"),
                from_ada("help@acme.test", "two@example.com", "Cannot be a ticket"),
                from_ada("sales@acme.test", "three@example.com", "Good"),
            ],
        )
        .await?;
        let first = fetched(&ready).await?;
        assert_eq!(first["failed"], 2);
        assert_eq!(first["landed"], 1);
        let listed = ready
            .call(&ready.owner, "mail.waiting", serde_json::json!({}))
            .await?;
        assert_eq!(listed["items"][0]["review"], "refused");
        assert_eq!(
            listed["items"][0]["refusal"],
            xlarge_platform::i18n::say("de", "mail.incoming_no_lander", &[])
        );
        assert_eq!(fetched(&ready).await?["held"], 2);
        assert_eq!(heard.bodies_asked(), ["1", "2", "3"]);
        decide(&ready, "one@example.com", "leave").await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({"local":"help","target":"lead"}),
            )
            .await?;
        decide(&ready, "two@example.com", "land").await?;
        assert_eq!(fetched(&ready).await?["landed"], 1);
        assert_eq!(fetched(&ready).await?["skipped"], 3);
        assert_eq!(heard.bodies_asked(), ["1", "2", "3", "2"]);
        assert!(waiting_letters(&ready).await?.is_empty());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_failed_review_write_returns_the_claim_and_ends_the_read() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let heard = refusing_mailbox(
            &ready,
            vec![
                from_ada("help@acme.test", "write@example.com", "Cannot be a ticket"),
                from_ada("sales@acme.test", "after@example.com", "Good"),
            ],
        )
        .await?;
        let handle = ready.owner.handle();
        handle
            .conn()
            .query(
                "DEFINE EVENT refuse_review ON TABLE mail_fetched
            WHEN $after.review = 'refused' THEN { THROW 'write failed' };",
            )
            .await?
            .check()?;
        assert!(fetched(&ready).await.is_err());
        assert_eq!(heard.bodies_asked(), ["1"]);
        assert_eq!(waiting_letters(&ready).await?[0].1, "");
        handle
            .conn()
            .query("REMOVE EVENT refuse_review ON TABLE mail_fetched")
            .await?
            .check()?;
        let again = fetched(&ready).await?;
        assert_eq!(again["failed"], 1);
        assert_eq!(again["landed"], 1);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_stale_write_ends_the_read_without_review() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let heard = refusing_mailbox(
            &ready,
            vec![
                from_ada("help@acme.test", "stale@example.com", "Stale"),
                from_ada("sales@acme.test", "later@example.com", "Good"),
            ],
        )
        .await?;
        assert_eq!(fetched(&ready).await.unwrap_err().code, "partners.stale");
        assert_eq!(heard.bodies_asked(), ["1"]);
        assert_eq!(waiting_letters(&ready).await?[0].1, "");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn an_unknown_error_ends_the_read_and_returns_the_claim() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let heard = refusing_mailbox(
            &ready,
            vec![from_ada(
                "help@acme.test",
                "unexpected@example.com",
                "Unknown",
            )],
        )
        .await?;
        for _ in 0..2 {
            assert_eq!(fetched(&ready).await.unwrap_err().code, "unknown");
        }
        assert_eq!(heard.bodies_asked(), ["1", "1"]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn expunge_without_a_uid_does_not_hide_the_next_letter() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let without_id = |subject| {
            let mut mail = from_ada("help@acme.test", "missing", subject);
            mail.text = mail.text.replace("Message-ID: <missing>\r\n", "");
            mail
        };
        let bad = without_id("Cannot be a ticket");
        let good = without_id("Please open ticket");
        assert_eq!(bad.text.len(), good.text.len());
        let heard = refusing_mailbox(&ready, vec![bad, good]).await?;
        let limits = incoming::ReadLimits {
            messages: 1,
            ..Default::default()
        };
        assert_eq!(
            incoming::fetch_within(&ready.owner, &limits).await?.failed,
            1
        );
        heard.expunged.store(1, Ordering::SeqCst);
        assert_eq!(fetched(&ready).await?["landed"], 1);
        assert_eq!(heard.bodies_asked(), ["1", "1"]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_refusal_without_a_message_id_also_skips_the_body() -> Result<()> {
    landing(async {
        let ready = ready().await?;
        let mut letter = from_ada("help@acme.test", "missing", "Cannot be a ticket");
        letter.text = letter.text.replace("Message-ID: <missing>\r\n", "");
        let heard = refusing_mailbox(&ready, vec![letter]).await?;
        heard.uid_validity.store(1, Ordering::SeqCst);
        assert_eq!(fetched(&ready).await?["failed"], 1);
        assert_eq!(fetched(&ready).await?["held"], 1);
        assert_eq!(heard.bodies_asked(), ["1"]);
        heard.uid_validity.store(2, Ordering::SeqCst);
        assert_eq!(fetched(&ready).await?["held"], 1);
        assert_eq!(fetched(&ready).await?["held"], 1);
        let id = &waiting_letters(&ready).await?[0].0;
        decide(&ready, id, "leave").await?;
        assert_eq!(fetched(&ready).await?["skipped"], 1);
        assert_eq!(heard.bodies_asked(), ["1", "1"]);
        heard.uid_validity.store(3, Ordering::SeqCst);
        for _ in 0..2 {
            assert_eq!(fetched(&ready).await?["skipped"], 1);
        }
        assert_eq!(heard.bodies_asked(), ["1", "1", "1"]);
        Ok(())
    })
    .await
}

/// A store that cannot take a file ends the read and gives the letter back;
/// the next read lands it, with its note, its other file and the letter after
/// it, each once.
#[tokio::test]
async fn a_store_that_fails_once_lands_the_letter_on_the_next_read_with_nothing_twice() -> Result<()>
{
    landing(async {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/incoming-refused-store")
            .join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::folder(&root)?;
        // A file where the workspace's folder must go: every write fails.
        std::fs::write(root.join("tenants"), b"in the way").expect("in the way");
        let ready = ready_with(store).await?;
        let port = a_mailbox(vec![
            with_a_cut_picture(
                "Ada <ada@example.com>",
                "sales@acme.test",
                "store-1@example.com",
                "Kept on the second read",
            ),
            letter(
                "Ada <ada@example.com>",
                "sales@acme.test",
                "store-2@example.com",
                "After the full store",
                "Please call.",
            ),
        ])
        .await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        ready
            .call(
                &ready.owner,
                "mail.set_box",
                a_box("127.0.0.1", port, "none"),
            )
            .await?;
        ready
            .call(
                &ready.manager,
                "mail.set_alias",
                serde_json::json!({ "local": "sales", "target": "lead" }),
            )
            .await?;

        let refused = fetched(&ready).await.expect_err("the store took nothing");
        assert_eq!(refused.code, "files.not_written");
        assert_eq!(waiting_letters(&ready).await?[0].1, "");
        assert_eq!(count(&ready, "attachment").await?, 0);
        std::fs::remove_file(root.join("tenants")).expect("out of the way");

        let next = fetched(&ready).await?;
        assert_eq!(next["landed"], 2, "{next}");
        assert_eq!(
            handed().0,
            ["Kept on the second read", "After the full store"],
            "a lead was opened twice"
        );
        assert_eq!(
            names_on(&ready, "crm_lead:L1").await?,
            ["offer.pdf", "photo.jpg.txt"]
        );
        let again = fetched(&ready).await?;
        assert_eq!(again["skipped"], 2, "{again}");
        assert_eq!(count(&ready, "attachment").await?, 2);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .await
}
