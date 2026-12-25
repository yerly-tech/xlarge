//! An opening's mail address (spec 178). A message to it, read by the
//! platform's incoming mail, becomes an applicant and the file on it is
//! their CV. A reply on the applicant is queued back to the sender.
//! Closing the opening takes the address away.

use std::sync::{Arc, LazyLock};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xlarge_module_recruitment::hiring;
use xlarge_module_recruitment::model::{At, NewOpening};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::incoming::{self, OpeningMail};
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant;

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

fn seal() -> Option<&'static Key> {
    Some(&KEY)
}

async fn workspace(db: &Db) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["recruitment", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_employees::seed(&handle).await?;
    xlarge_module_recruitment::migrate(&handle).await?;
    xlarge_module_recruitment::seed(&handle).await?;
    Ok(handle)
}

async fn manager(db: &Db, handle: &Handle) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: "mia@example.com".into(),
            name: "Mia".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, "mia@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn wire() {
    incoming::land_openings_with(Arc::new(|ctx, mail: OpeningMail| {
        Box::pin(async move { xlarge_module_recruitment::mail::land(&ctx, mail).await })
    }));
}

fn application(from: &str, to: &str, id: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: Application\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=bound\r\n\r\n--bound\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nI would like the job.\r\n--bound\r\nContent-Type: application/pdf; name=\"cv.pdf\"\r\nContent-Disposition: attachment; filename=\"cv.pdf\"\r\n\r\nCV-BYTES-178\r\n--bound--\r\n"
    )
}

/// Speaks just enough IMAP to hand over one message, once per connection.
async fn a_mailbox(message: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let message = message.clone();
            tokio::spawn(async move {
                speak(socket, &message).await;
            });
        }
    });
    port
}

async fn speak(mut socket: tokio::net::TcpStream, message: &str) {
    let _ = socket.write_all(b"* OK IMAP4rev1 Service Ready\r\n").await;
    let mut carry = String::new();
    for _ in 0..32 {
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
            if upper.contains(" LOGIN ") {
                let _ = socket
                    .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                    .await;
            } else if upper.contains(" SELECT ") {
                let body = format!(
                    "* FLAGS (\\Seen)\r\n* 1 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1] UIDs valid\r\n* OK [UIDNEXT 2] Predicted next UID\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                );
                let _ = socket.write_all(body.as_bytes()).await;
            } else if upper.contains(" FETCH ") {
                let len = message.len();
                let response = format!(
                    "* 1 FETCH (RFC822.SIZE {len} BODY[] {{{len}}}\r\n{message} FLAGS (\\Seen))\r\n"
                );
                let _ = socket.write_all(response.as_bytes()).await;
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
}

#[tokio::test]
async fn a_mail_to_an_opening_becomes_an_applicant_and_a_reply_goes_back() -> Result<()> {
    second_step::serve(second_step::Served {
        key: seal,
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    wire();
    let db = Db::in_memory().await?;
    let handle = workspace(&db).await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let local = opening.row.alias.clone().expect("the opening's address");
    assert_eq!(local, opening.row.code.to_ascii_lowercase());
    assert_eq!(opening.alias_address.as_deref(), Some(local.as_str()));

    let mut aliases = handle
        .conn()
        .query("SELECT local, target, record FROM mail_alias")
        .await
        .map_err(AppError::from)?;
    let aliases: Vec<serde_json::Value> = aliases.take(0).map_err(AppError::from)?;
    assert_eq!(aliases.len(), 1, "{aliases:?}");
    assert_eq!(aliases[0]["local"], local);
    assert_eq!(aliases[0]["target"], "opening");
    assert_eq!(aliases[0]["record"], opening.row.id);

    let port = a_mailbox(application(
        "Ada Lovelace <ada@example.com>",
        &format!("{local}@acme.test"),
        "apply-1@example.com",
    ))
    .await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    incoming::set(
        mia.handle(),
        incoming::BoxSetting {
            host: "127.0.0.1".into(),
            port: serde_json::json!(port),
            security: "none".into(),
            account: "inbox@acme.test".into(),
            password: Some("a mailbox password".into()),
            auth: None,
            folder: Some("INBOX".into()),
            version: None,
        },
    )
    .await?;
    let shown = hiring::opening(&mia, &opening.row.id, None).await?;
    assert_eq!(
        shown.alias_address.as_deref(),
        Some(format!("{local}@acme.test").as_str())
    );

    let fetched = incoming::fetch(&mia).await?;
    assert_eq!(fetched.landed, 1, "{fetched:?}");
    assert_eq!(fetched.unmatched, 0);
    let again = hiring::opening(&mia, &opening.row.id, None).await?;
    assert_eq!(again.applicants.len(), 1, "{again:?}");
    let applicant = &again.applicants[0];
    assert_eq!(applicant.name, "Ada Lovelace");
    assert_eq!(applicant.email.as_deref(), Some("ada@example.com"));
    assert_eq!(
        applicant.notes.as_deref(),
        Some("Application\n\nI would like the job.")
    );
    let cv = applicant.cv.clone().expect("the CV");
    let file = xlarge_platform::files::get(mia.handle(), &cv).await?;
    assert_eq!(file.name, "cv.pdf");
    assert_eq!(
        file.about.as_deref(),
        Some(format!("applicant:{id}", id = applicant.id).as_str())
    );
    let bytes = mia.files().get(&file.key).await?;
    assert!(
        bytes
            .windows(b"CV-BYTES-178".len())
            .any(|window| window == b"CV-BYTES-178"),
        "the CV bytes were not kept: {bytes:?}"
    );

    let replied = xlarge_module_recruitment::mail::reply(
        &mia,
        xlarge_module_recruitment::model::Replying {
            id: applicant.id.clone(),
            body: "Please come in on Tuesday at 10.".into(),
        },
    )
    .await?;
    assert!(replied.may_reply);
    assert_eq!(replied.replies.len(), 1);
    assert_eq!(
        replied.replies[0].body.as_deref(),
        Some("Please come in on Tuesday at 10.")
    );
    let mut queued = handle
        .conn()
        .query("SELECT kind, address, subject, body, state FROM mail")
        .await
        .map_err(AppError::from)?;
    let queued: Vec<serde_json::Value> = queued.take(0).map_err(AppError::from)?;
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0]["kind"], "recruitment.reply");
    assert_eq!(queued[0]["address"], "ada@example.com");
    assert_eq!(queued[0]["state"], "waiting");
    assert_eq!(queued[0]["body"], "Please come in on Tuesday at 10.");
    let subject = queued[0]["subject"].as_str().unwrap_or("");
    assert!(subject.contains("Laboratory technician"), "{subject}");

    hiring::close_opening(
        &mia,
        At {
            id: opening.row.id.clone(),
            version: shown.row.version,
        },
    )
    .await?;
    let mut left = handle
        .conn()
        .query("SELECT local FROM mail_alias")
        .await
        .map_err(AppError::from)?;
    let left: Vec<serde_json::Value> = left.take(0).map_err(AppError::from)?;
    assert!(left.is_empty(), "the address stayed: {left:?}");
    let closed = hiring::opening(&mia, &opening.row.id, None).await?;
    assert!(closed.alias_address.is_none());
    Ok(())
}

/// A JPEG cut off half way, and a small PDF, as a mail carries them.
const CUT_JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBg==";
const GOOD_PDF: &str = "JVBERi0xLjQKJSBhIHNtYWxsIGdvb2QgZmlsZQolJUVPRgo=";

/// An application with a photo cut off half way, then a good CV.
fn with_a_cut_photo(from: &str, to: &str, id: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: Application\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=bound\r\n\r\n--bound\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nMy photo and my CV.\r\n--bound\r\nContent-Type: image/jpeg; name=\"photo.jpg\"\r\nContent-Disposition: attachment; filename=\"photo.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{CUT_JPEG}\r\n--bound\r\nContent-Type: application/pdf; name=\"cv.pdf\"\r\nContent-Disposition: attachment; filename=\"cv.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{GOOD_PDF}\r\n--bound--\r\n"
    )
}

fn plain(from: &str, to: &str, id: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: Application\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nI would like the job too.\r\n"
    )
}

/// Speaks just enough IMAP to list several messages by size and
/// `Message-ID`, and to hand each one over when it is asked for.
async fn a_mailbox_of(messages: Vec<String>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let messages = messages.clone();
            tokio::spawn(async move {
                speak_many(socket, &messages).await;
            });
        }
    });
    port
}

async fn speak_many(mut socket: tokio::net::TcpStream, messages: &[String]) {
    let _ = socket.write_all(b"* OK IMAP4rev1 Service Ready\r\n").await;
    let mut carry = String::new();
    for _ in 0..(32 + 4 * messages.len()) {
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
            if upper.contains(" LOGIN ") {
                let _ = socket
                    .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                    .await;
            } else if upper.contains(" SELECT ") {
                let count = messages.len();
                let body = format!(
                    "* FLAGS (\\Seen)\r\n* {count} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1] UIDs valid\r\n* OK [UIDNEXT {}] Predicted next UID\r\n{tag} OK [READ-WRITE] SELECT completed\r\n",
                    count + 1
                );
                let _ = socket.write_all(body.as_bytes()).await;
            } else if upper.contains(" FETCH ") {
                let set = line.split_whitespace().nth(2).unwrap_or("1:*");
                let (from, to) = set.split_once(':').unwrap_or((set, set));
                let at = |end: &str| {
                    if end == "*" {
                        messages.len()
                    } else {
                        end.parse().expect("a message number")
                    }
                };
                for number in at(from).max(1)..=at(to).min(messages.len()) {
                    let message = &messages[number - 1];
                    let len = message.len();
                    let response = if upper.contains("RFC822.SIZE") {
                        let id = message
                            .lines()
                            .find_map(|line| line.strip_prefix("Message-ID: "))
                            .unwrap_or("")
                            .trim();
                        let header = format!("Message-ID: {id}\r\n\r\n");
                        format!(
                            "* {number} FETCH (RFC822.SIZE {len} INTERNALDATE \"14-Nov-2026 08:00:00 +0000\" BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header})\r\n",
                            header.len()
                        )
                    } else {
                        format!(
                            "* {number} FETCH (BODY[] {{{len}}}\r\n{message} FLAGS (\\Seen))\r\n"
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
}

async fn applications(messages: impl FnOnce(&str) -> Vec<String>) -> Result<(Ctx, String)> {
    second_step::serve(second_step::Served {
        key: seal,
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    wire();
    let db = Db::in_memory().await?;
    let handle = workspace(&db).await?;
    let mia = manager(&db, &handle).await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Photographer".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let local = opening.row.alias.clone().expect("the opening's address");
    let to = format!("{local}@acme.test");
    let port = a_mailbox_of(messages(&to)).await;
    incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
    incoming::set(
        mia.handle(),
        incoming::BoxSetting {
            host: "127.0.0.1".into(),
            port: serde_json::json!(port),
            security: "none".into(),
            account: "inbox@acme.test".into(),
            password: Some("a mailbox password".into()),
            auth: None,
            folder: Some("INBOX".into()),
            version: None,
        },
    )
    .await?;

    Ok((mia, opening.row.id))
}

#[tokio::test]
async fn a_bad_address_waits_while_the_next_application_lands() -> Result<()> {
    let (mia, opening) = applications(|to| {
        vec![
            plain("Ada <bad@host..com>", to, "bad@example.com"),
            plain("Bea <bea@example.com>", to, "good@example.com"),
        ]
    })
    .await?;
    let read = incoming::fetch(&mia).await?;
    assert_eq!((read.failed, read.landed), (1, 1));
    let shown = hiring::opening(&mia, &opening, None).await?;
    assert_eq!(shown.applicants.len(), 1);
    assert_eq!(shown.applicants[0].name, "Bea");
    let mut found = mia.handle().conn().query(
        "SELECT VALUE refusal FROM mail_fetched WHERE message_id = 'bad@example.com' AND done = false AND review = 'refused' AND claim = NONE"
    ).await?;
    let codes: Vec<String> = found.take(0)?;
    assert_eq!(codes, ["recruitment.not_an_email"]);
    Ok(())
}

/// An application whose photo cannot be kept still makes an applicant: the
/// CV is kept and is their CV, a note named after the photo says what was
/// left out, and the application after it lands in the same read. A second
/// read adds nothing.
#[tokio::test]
async fn an_application_with_a_photo_that_cannot_be_kept_lands_with_its_cv() -> Result<()> {
    let (mia, opening) = applications(|to| {
        vec![
            with_a_cut_photo(
                "Ada Lovelace <ada@example.com>",
                to,
                "cut-apply-1@example.com",
            ),
            plain("Bea Brown <bea@example.com>", to, "cut-apply-2@example.com"),
        ]
    })
    .await?;
    let fetched = incoming::fetch(&mia).await?;
    assert_eq!(fetched.landed, 2, "{fetched:?}");
    let shown = hiring::opening(&mia, &opening, None).await?;
    assert_eq!(shown.applicants.len(), 2, "{shown:?}");
    let ada = shown
        .applicants
        .iter()
        .find(|one| one.name == "Ada Lovelace")
        .expect("Ada applied");
    let about = format!("applicant:{}", ada.id);
    let names = |files: Vec<xlarge_platform::files::Attachment>| {
        let mut names: Vec<String> = files.into_iter().map(|file| file.name).collect();
        names.sort();
        names
    };
    assert_eq!(
        names(xlarge_platform::files::about(mia.handle(), &about).await?),
        ["cv.pdf", "photo.jpg.txt"]
    );
    let cv = ada.cv.clone().expect("the CV");
    assert_eq!(
        xlarge_platform::files::get(mia.handle(), &cv).await?.name,
        "cv.pdf"
    );

    let again = incoming::fetch(&mia).await?;
    assert_eq!((again.landed, again.skipped), (0, 2), "{again:?}");
    assert_eq!(
        names(xlarge_platform::files::about(mia.handle(), &about).await?),
        ["cv.pdf", "photo.jpg.txt"]
    );
    assert_eq!(
        hiring::opening(&mia, &opening, None)
            .await?
            .applicants
            .len(),
        2
    );
    Ok(())
}
