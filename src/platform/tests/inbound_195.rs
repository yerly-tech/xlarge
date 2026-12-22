//! Inbound mail (spec 195): a webhook letter, an alias that opens a record,
//! and a reply filed only by a signed token. Its own test binary, because
//! the landers and the document keeper are one per process.

use std::sync::{Arc, LazyLock, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::inbound::{self, KeptFile, Webhook};
use xlarge_platform::incoming::{self, AliasSetting};
use xlarge_platform::talk;
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";
const OPENING: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

struct Made {
    leads: Vec<(String, String)>,
    tickets: Vec<(String, String)>,
    /// Each ticket's subject and whether its sender was proved.
    proved: Vec<(String, bool)>,
    openings: Vec<String>,
    files: Vec<KeptFile>,
    flaky_failed: bool,
}

static MADE: LazyLock<Mutex<Made>> = LazyLock::new(|| {
    Mutex::new(Made {
        leads: Vec::new(),
        tickets: Vec::new(),
        proved: Vec::new(),
        openings: Vec::new(),
        files: Vec::new(),
        flaky_failed: false,
    })
});

fn wire() {
    incoming::land_leads_with(Arc::new(|_ctx, arrived| {
        Box::pin(async move {
            let id = xlarge_platform::ids::new_id();
            MADE.lock()
                .expect("made")
                .leads
                .push((arrived.subject, id.clone()));
            Ok(id)
        })
    }));
    incoming::land_tickets_with(Arc::new(|_ctx, arrived| {
        Box::pin(async move {
            // Slow enough that a second delivery arrives while it works.
            if arrived.subject.starts_with("Slow") {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            let id = xlarge_platform::ids::new_id();
            let mut made = MADE.lock().expect("made");
            made.proved
                .push((arrived.subject.clone(), arrived.sender_proved));
            made.tickets.push((arrived.subject, id.clone()));
            Ok(id)
        })
    }));
    incoming::land_openings_with(Arc::new(|_ctx, mail| {
        Box::pin(async move {
            let id = xlarge_platform::ids::new_id();
            MADE.lock().expect("made").openings.push(id.clone());
            assert_eq!(mail.opening, OPENING);
            Ok(id)
        })
    }));
    inbound::keep_documents_with(Arc::new(|_ctx, kept| {
        Box::pin(async move {
            let mut made = MADE.lock().expect("made");
            // The first try at a flaky file fails, as a full disk does.
            if kept.name == "flaky.txt" && !made.flaky_failed {
                made.flaky_failed = true;
                return Err(AppError::internal("files.not_written"));
            }
            made.files.push(kept);
            Ok(())
        })
    }));
}

struct Ready {
    handle: xlarge_platform::db::Handle,
    owner: Ctx,
}

async fn ready() -> Result<Ready> {
    wire();
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["crm", "partners", "helpdesk", "recruitment", "documents"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let files = Store::in_memory();
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.com", PASSWORD).await?;
    let owner = Ctx::open(&db, &files, "acme", &grant.token).await?;
    incoming::set_alias(
        &handle,
        AliasSetting {
            local: "sales".into(),
            target: "lead".into(),
            record: None,
        },
    )
    .await?;
    incoming::set_alias(
        &handle,
        AliasSetting {
            local: "help".into(),
            target: "ticket".into(),
            record: None,
        },
    )
    .await?;
    incoming::set_alias(
        &handle,
        AliasSetting {
            local: "jobs".into(),
            target: "opening".into(),
            record: Some(OPENING.into()),
        },
    )
    .await?;
    Ok(Ready { handle, owner })
}

fn letter(from: &str, to: &str, id: &str, subject: &str, body: &str, extra: &str) -> String {
    format!(
        r#"{{"From":{from:?},"To":{to:?},"Subject":{subject:?},"TextBody":{body:?},"MessageID":{id:?}{extra}}}"#
    )
}

async fn texts(handle: &xlarge_platform::db::Handle, kind: &str, id: &str) -> Result<Vec<String>> {
    let talk_id = talk::on_record(kind, id);
    let mut response = handle
        .conn()
        .query("SELECT text FROM talk_message WHERE talk = type::record('talk', $talk)")
        .bind(("talk", talk_id))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            row.get("text")
                .and_then(|text| text.as_str())
                .map(str::to_string)
        })
        .collect())
}

async fn serve(body: String) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let addr = listener.local_addr().expect("the address");
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.expect("a caller");
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf).await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.write_all(body.as_bytes()).await;
    });
    addr
}

#[tokio::test]
async fn an_alias_opens_a_record_and_only_a_signed_token_files_a_reply() -> Result<()> {
    let w = ready().await?;
    let raw = letter(
        "Ada Lovelace <ada@example.com>",
        "sales@acme.test",
        "lead-1@example.com",
        "A press",
        "Please call me.",
        r#","Attachments":[{"Name":"note.txt","ContentType":"text/plain","Content":"aGVsbG8="}]"#,
    );
    let addr = serve(raw).await;
    let fetched = inbound::pull_loopback(addr, "/inbound").await?;
    let landed = inbound::receive(&w.owner, &Webhook, &fetched).await?;
    assert_eq!(landed.target, "lead");
    let id = landed.id.expect("the lead");
    let lines = texts(&w.handle, "crm_lead", &id).await?;
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("Please call me."), "{lines:?}");
    let kept = MADE.lock().expect("made").files.clone();
    assert!(
        kept.iter()
            .any(|file| file.about == format!("crm_lead:{id}") && file.name == "note.txt"),
        "{kept:?}"
    );

    // The same sender, a reply subject, and no token does not file on the lead.
    let again = letter(
        "Ada Lovelace <ada@example.com>",
        "nobody@acme.test",
        "lead-2@example.com",
        "Re: A press",
        "Following up with no token.",
        "",
    );
    let missed = inbound::receive(&w.owner, &Webhook, again.as_bytes()).await?;
    assert_eq!(missed.target, "none");
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 1);

    // A token carried only in From is not a match.
    let token = inbound::reply_token(&w.handle, "crm_lead", &id)?;
    let forged = letter(
        &format!("Ada <{token}@evil.test>"),
        "nobody@acme.test",
        "lead-3@example.com",
        "Re: A press",
        "The token is only in From.",
        "",
    );
    let forged = inbound::receive(&w.owner, &Webhook, forged.as_bytes()).await?;
    assert_eq!(forged.target, "none");
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 1);

    // A second letter to the alias opens a second record.
    let second = letter(
        "Ada Lovelace <ada@example.com>",
        "sales@acme.test",
        "lead-4@example.com",
        "Another press",
        "A different record.",
        "",
    );
    let other = inbound::receive(&w.owner, &Webhook, second.as_bytes()).await?;
    assert_ne!(other.id.as_deref(), Some(id.as_str()));
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 1);

    // The token in the address files on the first record. Folded case still does.
    let reply = letter(
        "Ada Lovelace <ada@example.com>",
        &format!("reply+{token}@acme.test"),
        "lead-5@example.com",
        "Re: A press",
        "Filed by the address.",
        "",
    );
    let filed = inbound::receive(&w.owner, &Webhook, reply.to_ascii_lowercase().as_bytes()).await?;
    // Lowercasing the whole JSON lowercases the From too, which is fine.
    // The token in To was lowercased with it.
    assert_eq!(filed.target, "reply");
    assert_eq!(filed.id.as_deref(), Some(id.as_str()));
    let lines = texts(&w.handle, "crm_lead", &id).await?;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains("filed by the address.")),
        "{lines:?}"
    );

    let header = letter(
        "Bea <bea@example.com>",
        "nobody@acme.test",
        "lead-6@example.com",
        "Re: A press",
        "Filed by the header.",
        &format!(r#","Headers":[{{"Name":"X-Xl-Reply","Value":"{token}"}}]"#),
    );
    let filed = inbound::receive(&w.owner, &Webhook, header.as_bytes()).await?;
    assert_eq!(filed.id.as_deref(), Some(id.as_str()));
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 3);

    // The same message is not landed twice.
    let repeat = inbound::receive(&w.owner, &Webhook, header.as_bytes()).await?;
    assert_eq!(repeat.target, "none");
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 3);

    let ticket = letter(
        "Bea <bea@example.com>",
        "help@acme.test",
        "ticket-1@example.com",
        "The door sticks",
        "It will not close.",
        "",
    );
    let ticket = inbound::receive(&w.owner, &Webhook, ticket.as_bytes()).await?;
    assert_eq!(ticket.target, "ticket");
    let ticket_id = ticket.id.expect("the ticket");
    assert_eq!(texts(&w.handle, "ticket", &ticket_id).await?.len(), 1);

    let job = letter(
        "Cem <cem@example.com>",
        "jobs@acme.test",
        "job-1@example.com",
        "Application",
        "I can start Monday.",
        "",
    );
    let job = inbound::receive(&w.owner, &Webhook, job.as_bytes()).await?;
    assert_eq!(job.target, "opening");
    let applicant = job.id.expect("the applicant");
    assert_eq!(texts(&w.handle, "applicant", &applicant).await?.len(), 1);

    let elsewhere = "8.8.8.8:80".parse().expect("an address");
    let refused = inbound::pull_loopback(elsewhere, "/").await.unwrap_err();
    assert_eq!(refused.code, "mail.inbound_bad");
    Ok(())
}

#[tokio::test]
async fn a_letter_past_the_size_or_the_hour_is_refused() -> Result<()> {
    let w = ready().await?;
    let huge = vec![b'x'; inbound::LARGEST + 1];
    let big = inbound::receive(&w.owner, &Webhook, &huge)
        .await
        .unwrap_err();
    assert_eq!(big.code, "mail.inbound_too_big");

    let bad = inbound::receive(&w.owner, &Webhook, b"{")
        .await
        .unwrap_err();
    assert_eq!(bad.code, "mail.inbound_bad");

    for n in 0..30 {
        let raw = letter(
            "Flood <flood@example.com>",
            "sales@acme.test",
            &format!("flood-{n}@example.com"),
            "Flood",
            "Again.",
            "",
        );
        let landed = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await?;
        assert_eq!(landed.target, "lead");
    }
    let raw = letter(
        "Flood <flood@example.com>",
        "sales@acme.test",
        "flood-last@example.com",
        "Flood",
        "One too many.",
        "",
    );
    let refused = inbound::receive(&w.owner, &Webhook, raw.as_bytes())
        .await
        .unwrap_err();
    assert_eq!(refused.code, "mail.inbound_too_many");
    Ok(())
}

fn made_with(subject: &str) -> usize {
    let made = MADE.lock().expect("made");
    made.tickets
        .iter()
        .chain(made.leads.iter())
        .filter(|(made, _)| made == subject)
        .count()
}

/// Two deliveries of one letter at the same moment make one ticket: the
/// message id is claimed before any record is written.
/// The one that did not land is told the letter was taken, or to send it again.
#[tokio::test]
async fn two_deliveries_of_one_letter_at_once_make_one_ticket() -> Result<()> {
    let w = ready().await?;
    let raw = letter(
        "Bea <bea@example.com>",
        "help@acme.test",
        "twice-1@example.com",
        "Slow door",
        "It sticks.",
        "",
    );
    let (one, other) = tokio::join!(
        inbound::receive(&w.owner, &Webhook, raw.as_bytes()),
        inbound::receive(&w.owner, &Webhook, raw.as_bytes())
    );
    let landed = [&one, &other]
        .iter()
        .filter(|result| matches!(result, Ok(landed) if landed.target == "ticket"))
        .count();
    assert_eq!(landed, 1, "{one:?} {other:?}");
    for result in [&one, &other] {
        match result {
            Ok(landed) => assert!(matches!(landed.target.as_str(), "ticket" | "none")),
            Err(err) => assert_eq!(err.code, "mail.inbound_busy"),
        }
    }
    assert_eq!(made_with("Slow door"), 1, "two deliveries made two tickets");

    // Sent again later, it is done: no third.
    let again = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await?;
    assert_eq!(again.target, "none");
    assert_eq!(made_with("Slow door"), 1);
    Ok(())
}

/// A delivery whose file could not be kept leaves the letter waiting; the
/// provider's next delivery finishes it on the same record, with one note
/// and the file kept once.
#[tokio::test]
async fn a_delivery_that_failed_part_way_is_finished_by_the_next_on_the_same_record() -> Result<()>
{
    let w = ready().await?;
    let raw = letter(
        "Ada Lovelace <ada@example.com>",
        "sales@acme.test",
        "flaky-1@example.com",
        "Flaky press",
        "With a file.",
        r#","Attachments":[{"Name":"flaky.txt","ContentType":"text/plain","Content":"aGVsbG8="}]"#,
    );
    let failed = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await;
    assert!(failed.is_err(), "the file could not be kept: {failed:?}");
    let landed = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await?;
    assert_eq!(landed.target, "lead");
    let id = landed.id.expect("the lead");
    assert_eq!(made_with("Flaky press"), 1, "the lead was opened twice");
    assert_eq!(texts(&w.handle, "crm_lead", &id).await?.len(), 1);
    let kept: Vec<KeptFile> = MADE
        .lock()
        .expect("made")
        .files
        .iter()
        .filter(|file| file.name == "flaky.txt")
        .cloned()
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].about, format!("crm_lead:{id}"));
    Ok(())
}

/// A ticket says whether the receiving server proved its sender: only SPF,
/// DKIM and DMARC all passing in the top results prove one.
#[tokio::test]
async fn a_ticket_is_told_whether_its_sender_was_proved() -> Result<()> {
    let w = ready().await?;
    let proved = letter(
        "Bea <bea@example.com>",
        "help@acme.test",
        "proved-1@example.com",
        "Proved door",
        "It sticks.",
        r#","Headers":[{"Name":"Authentication-Results","Value":"mx.acme.test; spf=pass; dkim=pass; dmarc=pass"}]"#,
    );
    inbound::receive(&w.owner, &Webhook, proved.as_bytes()).await?;
    let unproved = letter(
        "Bea <bea@example.com>",
        "help@acme.test",
        "unproved-1@example.com",
        "Unproved door",
        "It sticks.",
        r#","Headers":[{"Name":"Authentication-Results","Value":"mx.acme.test; spf=fail; dkim=none; dmarc=fail"}]"#,
    );
    inbound::receive(&w.owner, &Webhook, unproved.as_bytes()).await?;
    let made = MADE.lock().expect("made").proved.clone();
    assert!(
        made.contains(&("Proved door".to_string(), true)),
        "{made:?}"
    );
    assert!(
        made.contains(&("Unproved door".to_string(), false)),
        "{made:?}"
    );
    Ok(())
}

/// A JPEG cut off half way, and a small PDF, as a provider posts them.
const CUT_JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBg==";
const GOOD_PDF: &str = "JVBERi0xLjQKJSBhIHNtYWxsIGdvb2QgZmlsZQolJUVPRgo=";

/// A delivered letter whose picture cannot be kept lands with its other
/// file, and a note in the picture's place; the next letter lands too, and
/// the same letter delivered again adds nothing. The note is not a document.
#[tokio::test]
async fn a_delivered_picture_that_cannot_be_kept_leaves_a_note_and_the_letter_lands() -> Result<()>
{
    let w = ready().await?;
    let raw = letter(
        "Ada Lovelace <ada@example.com>",
        "sales@acme.test",
        "cut-door-1@example.com",
        "Cut photo press",
        "The photo and the offer.",
        &format!(
            r#","Attachments":[{{"Name":"photo.jpg","ContentType":"image/jpeg","Content":"{CUT_JPEG}"}},{{"Name":"offer.pdf","ContentType":"application/pdf","Content":"{GOOD_PDF}"}}]"#
        ),
    );
    let landed = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await?;
    assert_eq!(landed.target, "lead");
    let id = landed.id.expect("the lead");
    let about = format!("crm_lead:{id}");
    assert_eq!(
        names_on(&w.owner, &about).await?,
        ["offer.pdf", "photo.jpg.txt"]
    );
    let note = xlarge_platform::files::about(w.owner.handle(), &about)
        .await?
        .into_iter()
        .find(|file| file.name == "photo.jpg.txt")
        .expect("the note");
    let (_, words) =
        xlarge_platform::files::read(w.owner.handle(), w.owner.files(), &note.id).await?;
    let words = String::from_utf8_lossy(&words).into_owned();
    assert!(words.contains("photo.jpg"), "{words}");
    assert!(
        words.contains(&xlarge_platform::i18n::say(
            "en",
            "files.picture_unreadable",
            &[]
        )),
        "{words}"
    );
    let documents: Vec<String> = MADE
        .lock()
        .expect("made")
        .files
        .iter()
        .filter(|file| file.about == about)
        .map(|file| file.name.clone())
        .collect();
    assert_eq!(documents, ["offer.pdf"]);

    let after = letter(
        "Ada Lovelace <ada@example.com>",
        "sales@acme.test",
        "cut-door-2@example.com",
        "After the cut photo",
        "Please call.",
        "",
    );
    assert_eq!(
        inbound::receive(&w.owner, &Webhook, after.as_bytes())
            .await?
            .target,
        "lead"
    );
    let again = inbound::receive(&w.owner, &Webhook, raw.as_bytes()).await?;
    assert_eq!(again.target, "none");
    assert_eq!(made_with("Cut photo press"), 1, "the lead was opened twice");
    assert_eq!(
        names_on(&w.owner, &about).await?,
        ["offer.pdf", "photo.jpg.txt"]
    );
    Ok(())
}

/// The names of the files on one record, sorted.
async fn names_on(ctx: &Ctx, about: &str) -> Result<Vec<String>> {
    let mut names: Vec<String> = xlarge_platform::files::about(ctx.handle(), about)
        .await?
        .into_iter()
        .map(|file| file.name)
        .collect();
    names.sort();
    Ok(names)
}
