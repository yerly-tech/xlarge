use chrono::{DateTime, Utc};

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::files::{self, NewAttachment, Retention};

use super::letter::{digest_bytes, locals_of, message_id_of};
use super::port::{Arrived, IncomingFile, LEADS, OPENINGS, OpeningMail, TICKETS};
use super::settings::{Alias, aliases};
use super::state::{CLAIM_FOR, Claim, Claimed, claim, finish, release, stamp};
use super::state::{already, remember, written_before};

#[cfg(test)]
use super::imap::LARGEST;
#[cfg(test)]
use super::port::land_leads_with;
#[cfg(test)]
use super::settings::{AliasSetting, set_alias};

pub(super) enum One {
    Landed,
    Skipped,
    Unmatched,
    /// Its app is closed to this workspace: it waits for a later read.
    Waiting,
    /// It waits for the owner's word.
    Held,
    /// Newly refused and put aside for the owner.
    Failed,
}

pub(super) async fn land_one(
    ctx: &Ctx,
    bytes: &[u8],
    largest: usize,
    listing: Option<&str>,
) -> Result<One> {
    if bytes.is_empty() || bytes.len() > largest {
        remember(ctx.handle(), &digest_bytes(bytes), None, None, "unreadable").await?;
        return Ok(One::Unmatched);
    }
    let Some(message) = mail_parser::MessageParser::default().parse(bytes) else {
        remember(ctx.handle(), &digest_bytes(bytes), None, None, "unreadable").await?;
        return Ok(One::Unmatched);
    };
    let message_id = message_id_of(&message, bytes);
    let seen = async |id: &str, outcome| {
        if let Some(listing) = listing {
            super::state::refresh_listing(ctx.handle(), id, listing).await?;
        }
        Ok(outcome)
    };
    if already(ctx.handle(), &message_id).await? {
        return seen(&message_id, One::Skipped).await;
    }
    let mut letter = letter_of(&message, message_id, bytes);
    let aliases = aliases(ctx.handle()).await?;
    let locals = locals_of(&message);
    let alias = aliases
        .iter()
        .find(|alias| locals.iter().any(|local| local == &alias.local));
    let Some(alias) = alias else {
        // A letter claimed before, and waiting, came to an address the
        // workspace has no more: it waits for the owner, and is not fetched
        // again at every read.
        if hold_gone(ctx.handle(), ctx.now(), &letter.message_id).await? {
            return seen(&letter.message_id, One::Held).await;
        }
        if !remember(ctx.handle(), &letter.message_id, None, None, "none").await? {
            return seen(&letter.message_id, One::Skipped).await;
        }
        return Ok(One::Unmatched);
    };
    // The claim is written before the lander runs. The unique index on
    // `message_id` lets one reader through; the other skips and does not open
    // a second lead. The letter waits until its record and its files are
    // written: a shared failure gives the claim back, and a
    // reader stopped mid-way leaves a claim that grows old and is taken again.
    // A waiting letter whose address lands somewhere else now is not taken:
    // it waits for the owner.
    let claimed = match claim(
        ctx.handle(),
        ctx.now(),
        &letter.message_id,
        Some(&alias.local),
        &alias.target,
        alias.record.as_deref(),
    )
    .await?
    {
        Claim::Mine(claimed) => claimed,
        Claim::Held | Claim::Done => return seen(&letter.message_id, One::Skipped).await,
        Claim::Review => return seen(&letter.message_id, One::Held).await,
    };
    letter.record = claimed.record.clone();
    let outcome = match land_claimed(ctx, alias, &letter, &message, &claimed).await {
        Ok(()) => finish(ctx.handle(), &letter.message_id)
            .await
            .map(|()| One::Landed),
        Err(err) if the_letters_own(&err) => super::state::refuse(
            ctx.handle(),
            &letter.message_id,
            &claimed,
            &err.code,
            listing,
        )
        .await
        .map(|()| {
            tracing::warn!(code = %err.code, "a letter waits for the owner");
            One::Failed
        }),
        Err(err) => Err(err),
    };
    // A failed finish or review write also gives the letter back.
    match outcome {
        Ok(one) => Ok(one),
        Err(err) => {
            release(ctx.handle(), &letter.message_id, &claimed).await?;
            match err.code.as_str() {
                "entitlement.not_enabled" | "entitlement.read_only" => Ok(One::Waiting),
                _ => Err(err),
            }
        }
    }
}

/// Only a known refusal of this letter or its destination can wait for
/// the owner. A new code, including any store, limit or write error, ends
/// the read. A taken customer code and a stale write can both be 409.
fn the_letters_own(err: &AppError) -> bool {
    matches!(
        err.code.as_str(),
        "mail.alias_bad_target"
            | "mail.alias_needs_opening"
            | "mail.incoming_no_lander"
            | "mail.incoming_no_address"
            | "field.not_an_email"
            | "talk.no_such_channel"
            | "identity.not_in_company"
            | "files.about_names_its_record"
            | "crm.no_stage"
            | "crm.no_such_stage"
            | "crm.no_such_lead"
            | "partners.code_taken"
            | "partners.codes_taken"
            | "helpdesk.no_such_partner"
            | "helpdesk.say_the_subject"
            | "helpdesk.say_the_title"
            | "helpdesk.say_something"
            | "helpdesk.no_such_priority"
            | "recruitment.no_such_opening"
            | "recruitment.opening_closed"
            | "recruitment.not_an_email"
            | "recruitment.say_the_name"
            | "recruitment.no_open_stage"
    )
}

/// The work of one claimed letter: its record, unless an earlier read wrote
/// it, and then its files. Each step is written as it is done, so a later
/// read starts where this one stopped.
async fn land_claimed(
    ctx: &Ctx,
    alias: &Alias,
    letter: &Arrived,
    message: &mail_parser::Message<'_>,
    claimed: &Claimed,
) -> Result<()> {
    // `kept` is true when the lander stored the files itself. An opening's
    // CV is one of those files, so they are not stored a second time here.
    let landed = match &claimed.landed {
        Some(id) => landed_as(&claimed.target, id.clone())?,
        None => {
            let landed = land_on(ctx, alias, letter, message).await?;
            stamp(ctx.handle(), &letter.message_id, &landed.id).await?;
            landed
        }
    };
    if !landed.kept {
        keep_files(ctx, &landed.about, message).await?;
    }
    Ok(())
}

struct LandedOn {
    id: String,
    about: String,
    kept: bool,
}

/// Where a record an earlier read landed on is, by the target it used.
fn landed_as(target: &str, id: String) -> Result<LandedOn> {
    let table = table_of(target).ok_or_else(|| AppError::new("mail.alias_bad_target"))?;
    Ok(LandedOn {
        about: format!("{table}:{id}"),
        kept: target == "opening",
        id,
    })
}

/// The table a target's record is written in.
pub(crate) fn table_of(target: &str) -> Option<&'static str> {
    match target {
        "channel" => Some("channel_message"),
        "lead" => Some("crm_lead"),
        "ticket" => Some("ticket"),
        "opening" => Some("applicant"),
        _ => None,
    }
}

/// The apps a letter to this target writes in. A channel is the platform's
/// own, and every workspace has it.
fn apps_of(target: &str) -> &'static [&'static str] {
    match target {
        "lead" => &["crm"],
        // A ticket may open a partner for its sender.
        "ticket" => &["helpdesk", "partners"],
        "opening" => &["recruitment"],
        // What a webhook letter's files become.
        "document" => &["documents"],
        _ => &[],
    }
}

/// Refuse a target whose app the workspace does not have.
pub(super) fn has_apps(ctx: &Ctx, target: &str) -> Result<()> {
    match apps_of(target).iter().find(|app| !ctx.workspace_has(app)) {
        Some(app) => Err(AppError::forbidden("entitlement.not_enabled").with("module", *app)),
        None => Ok(()),
    }
}

/// Refuse a letter whose app the workspace does not have, or has left
/// read-only. A lander writes around the registry, so this door asks what
/// the registry asks before a write.
pub(crate) fn may_land(ctx: &Ctx, target: &str) -> Result<()> {
    has_apps(ctx, target)?;
    for app in apps_of(target) {
        ctx.refuse_read_only(app, "mail.receive")?;
    }
    Ok(())
}

async fn land_on(
    ctx: &Ctx,
    alias: &Alias,
    letter: &Arrived,
    message: &mail_parser::Message<'_>,
) -> Result<LandedOn> {
    if let Some(table) = table_of(&alias.target)
        && alias.target != "channel"
        && written_before(ctx.handle(), table, &letter.record).await?
    {
        return landed_as(&alias.target, letter.record.clone());
    }
    may_land(ctx, &alias.target)?;
    let (id, about, kept) = match alias.target.as_str() {
        "channel" => {
            let id = reply_on(ctx, alias.record.as_deref().unwrap_or(""), letter).await?;
            (id.clone(), format!("channel_message:{id}"), false)
        }
        "lead" => {
            let lander = LEADS
                .get()
                .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
            let id = lander(ctx.clone(), letter.clone()).await?;
            (id.clone(), format!("crm_lead:{id}"), false)
        }
        "ticket" => {
            let lander = TICKETS
                .get()
                .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
            let id = lander(ctx.clone(), letter.clone()).await?;
            (id.clone(), format!("ticket:{id}"), false)
        }
        "opening" => {
            let opening = alias
                .record
                .clone()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| AppError::new("mail.alias_needs_opening"))?;
            let lander = OPENINGS
                .get()
                .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
            let id = lander(
                ctx.clone(),
                OpeningMail {
                    arrived: letter.clone(),
                    opening,
                    files: incoming_files(message),
                },
            )
            .await?;
            (id.clone(), format!("applicant:{id}"), true)
        }
        _ => return Err(AppError::new("mail.alias_bad_target")),
    };
    Ok(LandedOn { id, about, kept })
}

fn letter_of(message: &mail_parser::Message<'_>, message_id: String, bytes: &[u8]) -> Arrived {
    let from = message.from().and_then(|address| address.first());
    Arrived {
        from_address: from
            .and_then(|addr| addr.address())
            .unwrap_or("")
            .trim()
            .to_string(),
        from_name: from
            .and_then(|addr| addr.name())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string),
        subject: message.subject().unwrap_or("").trim().to_string(),
        body: message
            .body_text(0)
            .map(|text| text.trim().to_string())
            .unwrap_or_default(),
        message_id,
        record: String::new(),
        sender_proved: sender_proved(&raw_headers(bytes)),
    }
}

/// The headers of a raw message, unfolded, in the order they are written:
/// the first is the one the last server to take the letter put on top.
fn raw_headers(bytes: &[u8]) -> Vec<(String, String)> {
    let end = bytes
        .windows(4)
        .position(|mark| mark == b"\r\n\r\n")
        .or_else(|| bytes.windows(2).position(|mark| mark == b"\n\n"))
        .unwrap_or(bytes.len());
    let head = String::from_utf8_lossy(&bytes[..end]);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in head.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = headers.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    headers
}

/// Whether the server that received a letter proved who sent it: its
/// `Authentication-Results` says SPF, DKIM and DMARC all passed. Only the
/// topmost one counts: a sender may write that header too, and theirs sits
/// below the one the receiving server added. No such header, or any of the
/// three missing or not passing, is unproved.
pub fn sender_proved(headers: &[(String, String)]) -> bool {
    let Some((_, value)) = headers
        .iter()
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("authentication-results"))
    else {
        return false;
    };
    let mut passed = [false; 3];
    // The first part names the server that checked; the results follow.
    for part in value.split(';').skip(1) {
        let Some((method, rest)) = part.trim().split_once('=') else {
            continue;
        };
        let at = match method.trim().to_ascii_lowercase().as_str() {
            "spf" => 0,
            "dkim" => 1,
            "dmarc" => 2,
            _ => continue,
        };
        let result = rest
            .trim()
            .split(|c: char| c.is_whitespace() || c == '(')
            .next()
            .unwrap_or("");
        if result.eq_ignore_ascii_case("pass") {
            passed[at] = true;
        }
    }
    passed.iter().all(|one| *one)
}

/// Hold a waiting letter whose address the workspace has no more for the
/// owner (`gone`). False when no letter waits under this id, or a reader
/// holds it now.
async fn hold_gone(handle: &Handle, now: DateTime<Utc>, message_id: &str) -> Result<bool> {
    let mut committed = handle
        .guarded(
            "UPDATE mail_fetched SET review = 'gone'
                 WHERE message_id = $message_id AND done = false
                     AND (claimed_at = NONE OR claimed_at < <datetime> $stale)
                 RETURN VALUE message_id;",
        )
        .bind("message_id", message_id.to_string())
        .bind("stale", now - CLAIM_FOR)
        .run()
        .await?;
    let rows: Vec<String> = committed.answer()?;
    Ok(!rows.is_empty())
}

fn channel_text(letter: &Arrived) -> String {
    let from = match &letter.from_name {
        Some(name) => format!("{name} <{}>", letter.from_address),
        None => letter.from_address.clone(),
    };
    let mut text = format!("From: {from}\n{}", letter.subject);
    if !letter.body.is_empty() {
        text.push_str("\n\n");
        text.push_str(&letter.body);
    }
    let text: String = text.chars().take(2000).collect();
    if text.trim().is_empty() {
        "Mail".to_string()
    } else {
        text
    }
}

/// The letter as a message on the channel, written under the claim's record
/// id: a read that runs again after it was written writes nothing more.
async fn reply_on(ctx: &Ctx, channel: &str, letter: &Arrived) -> Result<String> {
    let row = crate::talk::channel(ctx.handle(), channel).await?;
    let text = channel_text(letter);
    let message = if letter.record.is_empty() {
        crate::ids::new_id()
    } else {
        letter.record.clone()
    };
    ctx.handle()
        .guarded(
            "LET $c = type::record('channel', $id);
             IF record::exists(type::record('channel_message', $message)) = false {
                 CREATE type::record('channel_message', $message)
                     SET channel = $c, by = NONE, text = $text, mentions = [],
                         at = <datetime> $now;
                 UPDATE type::record('channel', $id) SET last_at = <datetime> $now;
             };",
        )
        .bind("id", row.id)
        .bind("message", &message)
        .bind("text", text)
        .bind("now", ctx.now())
        .run()
        .await?;
    Ok(message)
}

/// The parts of a letter that are files. Since 1.0 `attachments()` follows
/// RFC 8621 and leaves out a picture shown between the paragraphs of a
/// `multipart/mixed` letter. A sender that writes no `Content-Disposition:
/// attachment` still sent a file, so every part that is not text counts too.
fn file_parts<'m>(
    message: &'m mail_parser::Message<'_>,
) -> impl Iterator<Item = mail_parser::MessagePart<'m>> {
    // The root's own parts: a forwarded letter keeps its files to itself.
    message.root().parts().filter(|part| {
        part.is_attachment()
            || matches!(
                part.kind(),
                mail_parser::PartKind::Binary | mail_parser::PartKind::InlineBinary
            )
    })
}

fn incoming_files(message: &mail_parser::Message<'_>) -> Vec<IncomingFile> {
    let mut files = Vec::new();
    for part in file_parts(message) {
        let Some((name, content_type, bytes)) = part_bytes(part) else {
            continue;
        };
        files.push(IncomingFile {
            name,
            content_type,
            bytes,
        });
    }
    files
}

fn file_name(raw: &str) -> String {
    let raw = raw.rsplit(['/', '\\']).next().unwrap_or("attachment");
    let name: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .take(80)
        .collect();
    if name.is_empty() {
        "attachment".to_string()
    } else {
        name
    }
}

/// The body as it was written, when it is base64 with a character that is not
/// base64 in it. The parser skips that character; when it stood in for a good
/// one, every bit after it moves, so the decoded bytes are another file. A
/// damaged quoted-printable escape moves nothing and is decoded as usual.
fn damaged_base64<'m>(part: &mail_parser::MessagePart<'m>) -> Option<&'m [u8]> {
    let damaged = part.encoding() == mail_parser::Encoding::Base64
        && part
            .decoded_checked()
            .1
            .contains(mail_parser::DecodeProblems::MALFORMED_TRANSFER_ENCODING);
    damaged.then(|| part.raw_body())
}

fn part_bytes(part: mail_parser::MessagePart<'_>) -> Option<(String, String, Vec<u8>)> {
    let name = file_name(part.attachment_name().unwrap_or("attachment"));
    let content_type = part
        .content_type()
        .map(|kind| match kind.subtype() {
            Some(sub) => format!("{}/{}", kind.ctype(), sub),
            None => kind.ctype().to_string(),
        })
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let content_type: String = content_type.chars().take(200).collect();
    let bytes = match part.kind() {
        mail_parser::PartKind::Text | mail_parser::PartKind::Html => match damaged_base64(&part) {
            Some(written) => written.to_vec(),
            None => part.text()?.into_owned().into_bytes(),
        },
        mail_parser::PartKind::Binary | mail_parser::PartKind::InlineBinary => {
            match damaged_base64(&part) {
                Some(written) => written.to_vec(),
                None => part.decoded().into_owned(),
            }
        }
        _ => return None,
    };
    if bytes.is_empty() {
        None
    } else {
        Some((name, content_type, bytes))
    }
}

async fn keep_files(ctx: &Ctx, about: &str, message: &mail_parser::Message<'_>) -> Result<()> {
    files::names_a_record(about)?;
    for part in file_parts(message) {
        let Some((name, content_type, bytes)) = part_bytes(part) else {
            continue;
        };
        // A file an earlier read of this letter kept is not kept twice. A
        // file refused for what it is leaves a note in its place and does
        // not stop the letter.
        files::attach_once_or_note(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            ctx.actor(),
            NewAttachment {
                name: &name,
                content_type: &content_type,
                bytes,
                about: Some(about.to_string()),
                retention: Retention::Ordinary,
            },
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod claim {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};

    use super::LARGEST;
    use super::One;
    use super::land_one;
    use crate::clock::Clock;
    use crate::context::Ctx;
    use crate::db::{Db, TenantId};
    use crate::files::Store;
    use crate::tenant::{self, NewTenant};

    /// How many times the one lead lander of this test binary was called, by
    /// message id. The landers are one per process, so every test here shares
    /// this one and tells its letters apart by their ids.
    static CALLS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);

    fn calls(id: &str) -> usize {
        CALLS.lock().expect("calls").get(id).copied().unwrap_or(0)
    }

    fn wire() {
        super::land_leads_with(Arc::new(|_ctx, arrived| {
            Box::pin(async move {
                let call = {
                    let mut calls = CALLS.lock().expect("calls");
                    let call = calls.entry(arrived.message_id.clone()).or_insert(0);
                    *call += 1;
                    *call
                };
                match arrived.message_id.as_str() {
                    "race-1@example.com" => {
                        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                        Ok("L1".to_string())
                    }
                    "retry-1@example.com" if call == 1 => {
                        Err(crate::error::AppError::conflict("db.conflict"))
                    }
                    "retry-1@example.com" => Ok("L2".to_string()),
                    // The first reader stops here, as a server that is
                    // stopped mid-way does.
                    "crash-1@example.com" if call == 1 => std::future::pending().await,
                    "crash-1@example.com" => Ok("L3".to_string()),
                    "files-1@example.com" => Ok("L4".to_string()),
                    other => panic!("no letter {other} in these tests"),
                }
            })
        }));
    }

    async fn world(files: Store) -> (Db, Ctx) {
        wire();
        let db = Db::in_memory().await.expect("memory");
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
        .await
        .expect("tenant");
        crate::entitlement::grant(&db, "acme", "crm", None, None)
            .await
            .expect("crm");
        let handle = db
            .tenant(&TenantId::parse("acme").expect("id"))
            .await
            .expect("handle");
        crate::identity::migrate(&handle).await.expect("schema");
        let ctx = Ctx::system(&db, &files, "acme").await.expect("ctx");
        super::set_alias(
            ctx.handle(),
            super::AliasSetting {
                local: "sales".into(),
                target: "lead".into(),
                record: None,
            },
        )
        .await
        .expect("alias");
        (db, ctx)
    }

    fn letter() -> Vec<u8> {
        b"From: Ada <ada@example.com>\r\n\
          To: sales@acme.test\r\n\
          Subject: A press\r\n\
          Message-ID: <race-1@example.com>\r\n\
          MIME-Version: 1.0\r\n\
          Content-Type: text/plain; charset=utf-8\r\n\
          \r\n\
          Please call.\r\n"
            .to_vec()
    }

    fn landed(one: &One) -> bool {
        matches!(one, One::Landed)
    }

    /// Two reads of the same message, overlapping while the lead is being
    /// opened. The memory row is what makes the second one skip. A land that
    /// runs first and is remembered after it can open the lead twice.
    #[tokio::test]
    async fn two_overlapping_landings_of_one_message_open_one_lead() {
        let (_db, ctx) = world(Store::in_memory()).await;
        let bytes = letter();
        let (one, other) = tokio::join!(
            land_one(&ctx, &bytes, LARGEST, None),
            land_one(&ctx, &bytes, LARGEST, None)
        );
        let one = one.expect("the first read");
        let other = other.expect("the second read");
        let opened = u8::from(landed(&one)) + u8::from(landed(&other));
        assert_eq!(opened, 1, "one message was landed more than once");
        assert_eq!(calls("race-1@example.com"), 1, "the lead was opened twice");

        // A write conflict gives the claim back. The next read opens the lead.
        let retry = letter_named("retry-1@example.com");
        let refused = match land_one(&ctx, &retry, LARGEST, None).await {
            Err(err) => err,
            Ok(_) => panic!("the lander failed"),
        };
        assert_eq!(refused.code, "db.conflict");
        let opened = land_one(&ctx, &retry, LARGEST, None)
            .await
            .expect("the retry");
        assert!(landed(&opened), "a failed land kept the message");
    }

    /// A reader stopped after it claimed a letter and before its lead was
    /// written (a server stopped mid-way) does not lose the letter: while the
    /// claim is fresh another read leaves it to that reader, and once the
    /// claim is old the next read lands it, once.
    #[tokio::test]
    async fn a_letter_whose_reader_stopped_mid_way_lands_on_a_later_read() {
        let (db, ctx) = world(Store::in_memory()).await;
        let bytes = letter_named("crash-1@example.com");
        let stopped = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            land_one(&ctx, &bytes, LARGEST, None),
        )
        .await;
        assert!(stopped.is_err(), "the first reader was stopped mid-way");
        let held = land_one(&ctx, &bytes, LARGEST, None).await.expect("a read");
        assert!(
            matches!(held, One::Skipped),
            "a fresh claim is its reader's"
        );

        db.set_clock(Clock::Ahead(chrono::TimeDelta::hours(1)));
        let later = land_one(&ctx, &bytes, LARGEST, None)
            .await
            .expect("a later read");
        assert!(landed(&later), "a stopped reader lost the letter for ever");
        assert_eq!(calls("crash-1@example.com"), 2);
        let again = land_one(&ctx, &bytes, LARGEST, None)
            .await
            .expect("once more");
        assert!(
            matches!(again, One::Skipped),
            "a landed letter landed again"
        );
    }

    /// A file the store refused is kept by the next read, on the lead the
    /// first read opened: the letter waits until its files are kept too.
    #[tokio::test]
    async fn a_file_that_could_not_be_kept_is_kept_by_the_next_read_on_the_same_lead() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/incoming-claim-files")
            .join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::folder(&root).expect("a folder");
        // A file where the workspace's folder must go: every write fails.
        std::fs::write(root.join("tenants"), b"in the way").expect("in the way");
        let (_db, ctx) = world(store).await;
        let bytes = letter_with_file("files-1@example.com");

        let refused = land_one(&ctx, &bytes, LARGEST, None).await;
        assert!(refused.is_err(), "the store refused the file");
        std::fs::remove_file(root.join("tenants")).expect("out of the way");

        let kept = land_one(&ctx, &bytes, LARGEST, None)
            .await
            .expect("the next read");
        assert!(
            landed(&kept),
            "a letter whose file failed was never read again"
        );
        assert_eq!(calls("files-1@example.com"), 1, "the lead was opened twice");
        let files = crate::files::about(ctx.handle(), "crm_lead:L4")
            .await
            .expect("the files");
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].name, "note.txt");
        let again = land_one(&ctx, &bytes, LARGEST, None)
            .await
            .expect("once more");
        assert!(matches!(again, One::Skipped));
        assert_eq!(
            crate::files::about(ctx.handle(), "crm_lead:L4")
                .await
                .expect("the files")
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn letter_named(id: &str) -> Vec<u8> {
        format!(
            "From: Ada <ada@example.com>\r\n\
             To: sales@acme.test\r\n\
             Subject: Again\r\n\
             Message-ID: <{id}>\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             Please call.\r\n"
        )
        .into_bytes()
    }

    fn letter_with_file(id: &str) -> Vec<u8> {
        format!(
            "From: Ada <ada@example.com>\r\n\
             To: sales@acme.test\r\n\
             Subject: With a file\r\n\
             Message-ID: <{id}>\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\
             \r\n\
             --b\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             See the note.\r\n\
             --b\r\n\
             Content-Type: text/plain; name=\"note.txt\"\r\n\
             Content-Disposition: attachment; filename=\"note.txt\"\r\n\
             \r\n\
             hello\r\n\
             --b--\r\n"
        )
        .into_bytes()
    }
}

#[cfg(test)]
mod proof {
    use super::{letter_of, raw_headers, sender_proved};

    fn proved(head: &str) -> bool {
        let raw = format!("{head}From: Ada <ada@example.com>\r\nSubject: Hi\r\n\r\nBody.\r\n");
        let message = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .expect("a message");
        let letter = letter_of(&message, "m@example.com".into(), raw.as_bytes());
        assert_eq!(
            letter.sender_proved,
            sender_proved(&raw_headers(raw.as_bytes()))
        );
        letter.sender_proved
    }

    /// Only the receiving server's results prove a sender, and only when SPF,
    /// DKIM and DMARC all passed.
    #[test]
    fn a_sender_is_proved_only_by_the_top_results_with_all_three_passing() {
        assert!(proved(
            "Authentication-Results: mx.acme.test;\r\n spf=pass smtp.mailfrom=example.com;\r\n \
             dkim=pass header.d=example.com; dmarc=pass (p=reject) header.from=example.com\r\n"
        ));
        assert!(!proved(""), "no results is unproved");
        assert!(
            !proved("Authentication-Results: mx.acme.test; spf=pass; dkim=pass\r\n"),
            "no DMARC result is unproved"
        );
        assert!(
            !proved("Authentication-Results: mx.acme.test; spf=fail; dkim=pass; dmarc=pass\r\n"),
            "a failed SPF is unproved"
        );
        assert!(
            !proved(
                "Authentication-Results: mx.acme.test; spf=softfail; dkim=none; dmarc=fail\r\n\
             Authentication-Results: forged.test; spf=pass; dkim=pass; dmarc=pass\r\n"
            ),
            "results the sender wrote below the server's prove nothing"
        );
    }
}

#[cfg(test)]
mod parsing {
    use super::{incoming_files, letter_of};

    #[test]
    fn html_only_body_separates_blocks_and_handles_quoted_attributes() {
        let raw = concat!(
            "From: Ada <ada@example.com>\r\n",
            "Subject:\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/alternative; boundary=\"alt\"\r\n",
            "\r\n",
            "--alt\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<style>.x { display:none; }<br></style>",
            "<div><b>Hello</b> world</div>",
            "<div><img alt=\"a > b\">Next</div>",
            "<table><tr><td>One</td><td>Two</td></tr></table>",
        );
        let message = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .expect("unclosed html alternative parses");
        let letter = letter_of(&message, "html-1@example.com".into(), raw.as_bytes());
        assert_eq!(letter.subject, "");
        assert_eq!(letter.body, "Hello world\nNext\nOne Two");
    }

    #[test]
    fn iso_8859_9_uses_windows_1254_and_adjacent_encoded_words_join() {
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"From: Ada <ada@example.com>\r\n\
              Subject: =?utf-8?q?=C5?= =?utf-8?q?=9F?=\r\n\
              MIME-Version: 1.0\r\n\
              Content-Type: text/plain; charset=iso-8859-9\r\n\
              \r\n",
        );
        // 0x80 is the euro sign in Windows-1254 (C1 control in strict ISO-8859-9);
        // 0xFE is U+015F (Latin small letter s with cedilla).
        raw.extend_from_slice(&[0x80, b'1', b'0', b' ', 0xfe]);
        let message = mail_parser::MessageParser::default()
            .parse(&raw)
            .expect("message");
        let letter = letter_of(&message, "tr-1@example.com".into(), &raw);
        assert_eq!(letter.subject, "\u{015f}");
        assert_eq!(letter.body, "\u{20ac}10 \u{015f}");
    }

    #[test]
    fn every_file_of_a_letter_is_kept_and_a_nested_letter_is_skipped() {
        // Explicit base64 attachment (unpadded quantum), RFC 2231
        // folded filename, inline image in multipart/related (kept), inline
        // image in multipart/mixed (kept, though RFC 8621 lists it as body), and
        // nested message/rfc822 (skipped by part_bytes).
        let raw = concat!(
            "From: Ada <ada@example.com>\r\n",
            "Subject: Files\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"mix\"\r\n",
            "\r\n",
            "--mix\r\n",
            "Content-Type: multipart/related; boundary=\"rel\"\r\n",
            "\r\n",
            "--rel\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<p>See <img src=\"cid:logo\"></p>\r\n",
            "--rel\r\n",
            "Content-Type: image/png; name=\"logo.png\"\r\n",
            "Content-ID: <logo>\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n",
            "iVBORw\r\n",
            "--rel--\r\n",
            "--mix\r\n",
            "Content-Type: image/jpeg; name=\"inline-mixed.jpg\"\r\n",
            "Content-Disposition: inline; filename=\"inline-mixed.jpg\"\r\n",
            "\r\n",
            "jpegbytes\r\n",
            "--mix\r\n",
            "Content-Type: application/pdf\r\n",
            "Content-Disposition: attachment;\r\n",
            " filename*0*=utf-8''rep;\r\n",
            " filename*1*=ort.pdf\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n",
            "JVBERi0xLjQK\r\n",
            "--mix\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "Content-Disposition: inline;\r\n",
            " filename=\r\n",
            " \"named.txt\"\r\n",
            "\r\n",
            "hello\r\n",
            "--mix\r\n",
            "Content-Type: message/rfc822\r\n",
            "\r\n",
            "From: Bob <bob@example.com>\r\n",
            "Subject: Forwarded\r\n",
            "Content-Type: multipart/mixed; boundary=\"inner\"\r\n",
            "\r\n",
            "--inner\r\n",
            "Content-Type: text/plain\r\n",
            "\r\n",
            "Inner text.\r\n",
            "--inner\r\n",
            "Content-Type: text/plain\r\n",
            "Content-Disposition: attachment; filename=\"inner.txt\"\r\n",
            "\r\n",
            "inner\r\n",
            "--inner--\r\n",
            "--mix--\r\n",
        );
        let message = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .expect("multipart message");
        let files = incoming_files(&message);
        let summary: Vec<(&str, &str, &[u8])> = files
            .iter()
            .map(|f| (f.name.as_str(), f.content_type.as_str(), f.bytes.as_slice()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("logo.png", "image/png", &b"\x89PNG"[..]),
                ("inline-mixed.jpg", "image/jpeg", &b"jpegbytes"[..]),
                ("report.pdf", "application/pdf", &b"%PDF-1.4\n"[..]),
                ("named.txt", "text/plain", &b"hello"[..]),
            ]
        );
    }

    #[test]
    fn a_damaged_base64_file_is_kept_as_it_was_written() {
        let kept = |kind: &str, encoding: &str, body: &str| {
            let raw = format!(
                "From: Ada <ada@example.com>\r\nMIME-Version: 1.0\r\n\
                 Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
                 --mix\r\nContent-Type: {kind}\r\n\
                 Content-Disposition: attachment; filename=\"a.bin\"\r\n\
                 Content-Transfer-Encoding: {encoding}\r\n\r\n{body}\r\n--mix--\r\n"
            );
            let message = mail_parser::MessageParser::default()
                .parse(raw.as_bytes())
                .expect("message");
            let mut files = incoming_files(&message);
            assert_eq!(files.len(), 1, "{kind} {encoding} {body}");
            files.remove(0).bytes
        };
        for kind in ["application/pdf", "text/csv; charset=utf-8"] {
            // One character replaced, and a body that is not base64 at all.
            for body in ["SGVs!G8gd29ybGQh", "***###"] {
                assert_eq!(kept(kind, "base64", body), body.as_bytes(), "{kind}");
            }
            // Not damaged: no padding, and padded pieces one after another.
            assert_eq!(kept(kind, "base64", "SGVsbG8"), b"Hello", "{kind}");
            assert_eq!(
                kept(kind, "base64", "SGVsbG8=\r\nIHdvcmxk"),
                b"Hello world",
                "{kind}"
            );
            // A damaged escape leaves the good ones decoded.
            assert_eq!(
                kept(kind, "quoted-printable", "a=C3=A9b=ZZc"),
                "a\u{e9}b=ZZc".as_bytes(),
                "{kind}"
            );
        }
    }
}
