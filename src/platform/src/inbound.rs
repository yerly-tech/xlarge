//! Inbound mail through a webhook (spec 195).
//!
//! An alias per record kind creates a record: a lead, a ticket, or an
//! applicant. A reply is matched only by a signed token in the address or
//! in a header, never by who sent it. Attachments are kept as files and,
//! when the host has said so, as documents. A file refused for what it is
//! (`files::REFUSED_FOR_WHAT_IT_IS`) is left out, and a note named after it
//! says so on the record; the letter still lands. A letter past [`LARGEST`] is
//! refused before it is read. A sender past [`PER_HOUR`] in one hour is
//! refused. The platform does not know the modules that own the records:
//! the host wires those landers, and the document keeper, once (ADR 0050).

use std::sync::{Arc, OnceLock};

use base64::Engine;
use futures::future::BoxFuture;
use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::files::{self, NewAttachment, Retention};
use crate::incoming::{self, Arrived, IncomingFile, OpeningMail};
use crate::talk;

/// How large a letter may be, in bytes, before it is refused unread.
pub const LARGEST: usize = 8_000_000;
/// How many letters one sender may hand in one hour.
const PER_HOUR: i64 = 30;
const MAIL: &str = "mail.admin";

/// One letter, as the provider's adapter read it.
#[derive(Debug, Clone)]
pub struct Letter {
    pub from_address: String,
    pub from_name: Option<String>,
    pub to: Vec<String>,
    pub subject: String,
    pub body: String,
    pub message_id: String,
    pub headers: Vec<(String, String)>,
    pub attachments: Vec<Attached>,
}

/// One file on a letter.
#[derive(Debug, Clone)]
pub struct Attached {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// What reads a provider's body into a [`Letter`].
pub trait Inbound: Send + Sync {
    fn letter(&self, body: &[u8]) -> Result<Letter>;
}

/// A webhook body in the shape a mail provider posts: `From`, `To`,
/// `Subject`, `TextBody`, `MessageID`, `Headers` and `Attachments`.
/// The same names in lowercase are read too.
#[derive(Debug, Default, Clone, Copy)]
pub struct Webhook;

impl Inbound for Webhook {
    fn letter(&self, body: &[u8]) -> Result<Letter> {
        let value: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| AppError::new("mail.inbound_bad"))?;
        let from_raw = text_of(&value, "From").unwrap_or_default();
        let (from_name, from_address) = split_from(&from_raw);
        let to = addresses_of(&value);
        let subject = text_of(&value, "Subject").unwrap_or_default();
        let text = text_of(&value, "TextBody").unwrap_or_default();
        let message_id = text_of(&value, "MessageID").unwrap_or_default();
        let headers = headers_of(&value);
        let attachments = attachments_of(&value)?;
        if from_address.is_empty() && to.is_empty() && text.is_empty() && subject.is_empty() {
            return Err(AppError::new("mail.inbound_bad"));
        }
        Ok(Letter {
            from_address,
            from_name,
            to,
            subject,
            body: text,
            message_id,
            headers,
            attachments,
        })
    }
}

/// Where a letter landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    pub target: String,
    pub id: Option<String>,
}

/// One file the host may keep as a document: the attachment's id, its name,
/// and the record it is about (`kind:id`).
#[derive(Debug, Clone)]
pub struct KeptFile {
    pub attachment: String,
    pub name: String,
    pub about: String,
}

/// What keeps an attachment as a document. The platform does not know that
/// module. It may be handed a file it already keeps, when a delivery finishes
/// a letter an earlier one began, and keeps one document per file.
pub type DocumentKeeper =
    Arc<dyn Fn(Ctx, KeptFile) -> BoxFuture<'static, Result<()>> + Send + Sync>;

static DOCUMENTS: OnceLock<DocumentKeeper> = OnceLock::new();

/// Say, once, how an attachment becomes a document. A second call is ignored.
pub fn keep_documents_with(keeper: DocumentKeeper) {
    let _ = DOCUMENTS.set(keeper);
}

/// Whether the host has said how an attachment becomes a document.
pub fn documents_are_wired() -> bool {
    DOCUMENTS.get().is_some()
}

/// A token a later letter must carry to be filed on this record. It is an
/// HMAC under this server's key, so another server's copy does not file here.
pub fn reply_token(handle: &crate::db::Handle, kind: &str, id: &str) -> Result<String> {
    if !a_kind(kind) || !a_id(id) {
        return Err(AppError::new("mail.inbound_bad"));
    }
    let body = format!("{kind}.{id}");
    let sig = &handle.keyed_digest("mail-reply", &body)[..16];
    Ok(format!("{body}.{sig}"))
}

/// The record a token names, when the signature is this server's.
pub fn reply_of(handle: &crate::db::Handle, token: &str) -> Option<(String, String)> {
    let (kind, rest) = token.split_once('.')?;
    let (id, sig) = rest.split_once('.')?;
    if sig.contains('.') {
        return None;
    }
    // A mailbox may fold the address to lower case. The id this product draws
    // is an uppercase ULID, so the folded form is tried in capitals too.
    let kind = kind.to_ascii_lowercase();
    let sig = sig.to_ascii_lowercase();
    if !a_kind(&kind) || sig.len() != 16 || !sig.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    for candidate in [id.to_string(), id.to_ascii_uppercase()] {
        if !a_id(&candidate) {
            continue;
        }
        let body = format!("{kind}.{candidate}");
        let expected = &handle.keyed_digest("mail-reply", &body)[..16];
        if aws_lc_rs::constant_time::verify_slices_are_equal(sig.as_bytes(), expected.as_bytes())
            .is_ok()
        {
            return Some((kind, candidate));
        }
    }
    None
}

/// Read one letter from a loopback address. Anything else is refused: this
/// is how a test fetches a provider's body, not how production calls out.
pub async fn pull_loopback(addr: std::net::SocketAddr, path: &str) -> Result<Vec<u8>> {
    if !addr.ip().is_loopback() {
        return Err(AppError::new("mail.inbound_bad"));
    }
    let path = if path.starts_with('/') { path } else { "/" };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sock = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|_| AppError::new("mail.inbound_bad"))?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    sock.write_all(request.as_bytes())
        .await
        .map_err(|_| AppError::new("mail.inbound_bad"))?;
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw)
        .await
        .map_err(|_| AppError::new("mail.inbound_bad"))?;
    let at = raw
        .windows(4)
        .position(|mark| mark == b"\r\n\r\n")
        .ok_or_else(|| AppError::new("mail.inbound_bad"))?;
    Ok(raw[at + 4..].to_vec())
}

/// Take one letter. Too big, or too many from one sender this hour, is refused.
/// A letter already taken is not landed again. Where it goes is read first;
/// then the letter is claimed by its message id in one guarded write, before
/// anything else is written, so two deliveries of one letter make one record.
/// The letter waits until its record, its note and its
/// files are written; a delivery that failed part-way is finished by the next
/// one, on the same record. While another delivery holds it, this one is
/// refused as busy, so the provider sends it again. A letter whose app the
/// workspace does not have, or has left read-only, is refused and waits the
/// same way: nothing is written until the app is open.
pub async fn receive(ctx: &Ctx, inbound: &dyn Inbound, body: &[u8]) -> Result<Landed> {
    if body.len() > LARGEST {
        return Err(AppError::new("mail.inbound_too_big"));
    }
    let parsed = inbound.letter(body);
    let from = parsed
        .as_ref()
        .map(|letter| letter.from_address.clone())
        .unwrap_or_default();
    if too_many(ctx, &from).await? {
        return Err(AppError::new("mail.inbound_too_many"));
    }
    let mut letter = parsed?;
    if letter.message_id.is_empty() || letter.message_id.len() > 500 {
        letter.message_id = digest(body);
    }
    let nothing = || Landed {
        target: "none".into(),
        id: None,
    };
    let route = match signed_reply(ctx, &letter) {
        Some((kind, id)) => Route::Reply { kind, id },
        None => {
            let aliases = incoming::aliases(ctx.handle()).await?;
            let local = alias_local(&letter);
            match aliases
                .into_iter()
                .find(|alias| local.iter().any(|one| one == &alias.local))
            {
                Some(alias) => Route::Alias(alias),
                None => {
                    incoming::remember(ctx.handle(), &letter.message_id, None, None, "none")
                        .await?;
                    return Ok(nothing());
                }
            }
        }
    };
    let (alias, target, alias_record) = match &route {
        Route::Reply { .. } => (None, "reply".to_string(), None),
        Route::Alias(alias) => (
            Some(alias.local.clone()),
            alias.target.clone(),
            alias.record.clone(),
        ),
    };
    let claimed = match incoming::claim(
        ctx.handle(),
        ctx.now(),
        &letter.message_id,
        alias.as_deref(),
        &target,
        alias_record.as_deref(),
    )
    .await?
    {
        incoming::Claim::Mine(claimed) => claimed,
        incoming::Claim::Done => return Ok(nothing()),
        // The letter waits for the owner's word (`mail.waiting`): a second
        // delivery does not decide it.
        incoming::Claim::Review => return Ok(nothing()),
        incoming::Claim::Held => return Err(AppError::busy("mail.inbound_busy")),
    };
    match land_claimed(ctx, &letter, route, &claimed).await {
        Ok(landed) => {
            incoming::finish(ctx.handle(), &letter.message_id).await?;
            Ok(landed)
        }
        Err(err) => {
            let _ = incoming::release(ctx.handle(), &letter.message_id, &claimed).await;
            Err(err)
        }
    }
}

/// Where a letter goes: a reply on the record its signed token names, or a
/// new record by its alias.
enum Route {
    Reply { kind: String, id: String },
    Alias(incoming::Alias),
}

/// The work of one claimed letter. Each step is written under the claim's
/// record id, or stamped on the claim, so a later delivery that finishes it
/// writes nothing twice.
async fn land_claimed(
    ctx: &Ctx,
    letter: &Letter,
    route: Route,
    claimed: &incoming::Claimed,
) -> Result<Landed> {
    let (kind, id, target) = match route {
        Route::Reply { kind, id } => {
            note_on(ctx, &kind, &id, &claimed.record, &shown(letter)).await?;
            incoming::stamp(ctx.handle(), &letter.message_id, &claimed.record).await?;
            (kind, id, "reply".to_string())
        }
        Route::Alias(alias) => {
            let kind = incoming::table_of(&claimed.target)
                .filter(|_| claimed.target != "channel")
                .ok_or_else(|| AppError::new("mail.alias_bad_target"))?;
            let id = match &claimed.landed {
                Some(id) => id.clone(),
                None => {
                    let id = open_record(ctx, letter, &alias, &claimed.record).await?;
                    incoming::stamp(ctx.handle(), &letter.message_id, &id).await?;
                    id
                }
            };
            note_on(ctx, kind, &id, &claimed.record, &shown(letter)).await?;
            (kind.to_string(), id, claimed.target.clone())
        }
    };
    keep_all(ctx, &format!("{kind}:{id}"), &letter.attachments).await?;
    Ok(Landed {
        target,
        id: Some(id),
    })
}

/// The record a letter to an alias opens, under the claim's record id. One an
/// earlier delivery wrote there is not opened again.
async fn open_record(
    ctx: &Ctx,
    letter: &Letter,
    alias: &incoming::Alias,
    record: &str,
) -> Result<String> {
    if let Some(table) = incoming::table_of(&alias.target)
        && incoming::written_before(ctx.handle(), table, record).await?
    {
        return Ok(record.to_string());
    }
    incoming::may_land(ctx, &alias.target)?;
    let arrived = Arrived {
        from_address: letter.from_address.clone(),
        from_name: letter.from_name.clone(),
        subject: letter.subject.clone(),
        body: letter.body.clone(),
        message_id: letter.message_id.clone(),
        record: record.to_string(),
        sender_proved: incoming::sender_proved(&letter.headers),
    };
    match alias.target.as_str() {
        "lead" => incoming::open_lead(ctx, arrived).await,
        "ticket" => incoming::open_ticket(ctx, arrived).await,
        "opening" => {
            let opening = alias
                .record
                .clone()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| AppError::new("mail.alias_needs_opening"))?;
            let files = letter
                .attachments
                .iter()
                .map(|file| IncomingFile {
                    name: file.name.clone(),
                    content_type: file.content_type.clone(),
                    bytes: file.bytes.clone(),
                })
                .collect();
            incoming::open_opening(
                ctx,
                OpeningMail {
                    arrived,
                    opening,
                    files,
                },
            )
            .await
        }
        _ => Err(AppError::new("mail.alias_bad_target")),
    }
}

/// The actions a screen calls. `mail.receive` takes the provider's raw body.
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![ActionDef {
        name: "mail.receive",
        permission: MAIL,
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Take one inbound letter: open a record from an alias, or file a reply by its signed token",
        personal: &["body"],
        handler: |ctx, input| {
            Box::pin(async move {
                let asked: RawBody = crate::wire::read(input)?;
                let landed = receive(&ctx, &Webhook, asked.body.as_bytes()).await?;
                serde_json::to_value(ShownLanded {
                    target: landed.target,
                    id: landed.id,
                })
                .map_err(|_| AppError::internal("action.bad_output"))
            })
        },
    }]
}

#[derive(Debug, Deserialize)]
struct RawBody {
    body: String,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownLanded {
    target: String,
    id: Option<String>,
}

fn a_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind.len() <= 40
        && !kind.starts_with('_')
        && !kind.ends_with('_')
        && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn a_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn text_of(value: &serde_json::Value, name: &str) -> Option<String> {
    let found = value
        .get(name)
        .or_else(|| value.get(name.to_ascii_lowercase()))?;
    found.as_str().map(|text| text.trim().to_string())
}

fn split_from(raw: &str) -> (Option<String>, String) {
    let raw = raw.trim();
    if let Some(start) = raw.rfind('<')
        && let Some(end) = raw[start..].find('>')
    {
        let address = raw[start + 1..start + end].trim().to_string();
        let name = raw[..start].trim().trim_matches('"').trim();
        let name = (!name.is_empty()).then(|| name.to_string());
        return (name, address);
    }
    (None, raw.to_string())
}

fn addresses_of(value: &serde_json::Value) -> Vec<String> {
    let Some(found) = value
        .get("To")
        .or_else(|| value.get("to"))
        .or_else(|| value.get("ToFull"))
        .or_else(|| value.get("tofull"))
    else {
        return Vec::new();
    };
    match found {
        serde_json::Value::String(text) => text
            .split(',')
            .map(|one| one.trim().to_string())
            .filter(|one| !one.is_empty())
            .collect(),
        serde_json::Value::Array(rows) => rows
            .iter()
            .filter_map(|row| {
                row.get("Email")
                    .or_else(|| row.get("email"))
                    .and_then(|email| email.as_str())
                    .map(str::trim)
                    .filter(|email| !email.is_empty())
                    .map(str::to_string)
                    .or_else(|| row.as_str().map(|text| text.trim().to_string()))
            })
            .filter(|one| !one.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn headers_of(value: &serde_json::Value) -> Vec<(String, String)> {
    let Some(rows) = value
        .get("Headers")
        .or_else(|| value.get("headers"))
        .and_then(|rows| rows.as_array())
    else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let name = row
                .get("Name")
                .or_else(|| row.get("name"))
                .and_then(|name| name.as_str())?;
            let text = row
                .get("Value")
                .or_else(|| row.get("value"))
                .and_then(|text| text.as_str())?;
            Some((name.to_string(), text.to_string()))
        })
        .collect()
}

fn attachments_of(value: &serde_json::Value) -> Result<Vec<Attached>> {
    let Some(rows) = value
        .get("Attachments")
        .or_else(|| value.get("attachments"))
        .and_then(|rows| rows.as_array())
    else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    for row in rows {
        let name = file_name(
            row.get("Name")
                .or_else(|| row.get("name"))
                .and_then(|name| name.as_str())
                .unwrap_or("attachment"),
        );
        let content_type = row
            .get("ContentType")
            .or_else(|| row.get("contenttype"))
            .or_else(|| row.get("Content_type"))
            .and_then(|kind| kind.as_str())
            .unwrap_or("application/octet-stream");
        let content_type: String = content_type.chars().take(200).collect();
        let encoded = row
            .get("Content")
            .or_else(|| row.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or("");
        if encoded.is_empty() {
            continue;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|_| AppError::new("mail.inbound_bad"))?;
        if bytes.is_empty() {
            continue;
        }
        files.push(Attached {
            name,
            content_type,
            bytes,
        });
    }
    Ok(files)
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

fn digest(bytes: &[u8]) -> String {
    hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes))
}

fn shown(letter: &Letter) -> String {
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

/// A reply token in a recipient's address, or in the headers that carry one.
/// `From` is never read here.
fn signed_reply(ctx: &Ctx, letter: &Letter) -> Option<(String, String)> {
    for address in &letter.to {
        for candidate in address_tokens(address) {
            if let Some(found) = reply_of(ctx.handle(), &candidate) {
                return Some(found);
            }
        }
    }
    for (name, value) in &letter.headers {
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "x-xl-reply" | "in-reply-to" | "references"
        ) {
            continue;
        }
        for piece in value.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '<' | '>' | '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | ':' | '@'
                )
        }) {
            if let Some(found) = reply_of(ctx.handle(), piece) {
                return Some(found);
            }
        }
    }
    None
}

fn address_tokens(address: &str) -> Vec<String> {
    let local = address
        .split('@')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(|c| c == '<' || c == '>')
        .to_ascii_lowercase();
    if local.is_empty() {
        return Vec::new();
    }
    let mut out = vec![local.clone()];
    if let Some((_, plus)) = local.split_once('+')
        && !plus.is_empty()
    {
        out.push(plus.to_string());
    }
    out
}

fn alias_local(letter: &Letter) -> Vec<String> {
    let mut locals = Vec::new();
    for address in &letter.to {
        let local = address
            .split('@')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(|c| c == '<' || c == '>')
            .to_ascii_lowercase();
        let local = local.split('+').next().unwrap_or("").trim();
        if !local.is_empty() {
            locals.push(local.to_string());
        }
    }
    locals
}

async fn too_many(ctx: &Ctx, from: &str) -> Result<bool> {
    let now = ctx.now().timestamp();
    let start = now - now.rem_euclid(3600);
    let key = ctx.handle().keyed_digest(
        "inbound-mail",
        &format!("{start}\0{}", from.to_ascii_lowercase()),
    );
    let mut response = ctx
        .handle()
        .guarded(
            "UPSERT type::record('inbound_count', $key)
                 SET since = type::datetime($since), sent = (sent ?? 0) + 1
                 RETURN VALUE sent",
        )
        .bind("key", key)
        .bind(
            "since",
            chrono::DateTime::from_timestamp(start, 0)
                .unwrap_or_else(|| ctx.now())
                .to_rfc3339(),
        )
        .run()
        .await?;
    let counted: Vec<i64> = response.take(0)?;
    Ok(counted.first().copied().unwrap_or(0) > PER_HOUR)
}

/// The letter as a note on the record's thread, written under the claim's
/// record id: a delivery that finishes the letter writes no second note.
async fn note_on(ctx: &Ctx, kind: &str, id: &str, message: &str, text: &str) -> Result<()> {
    let talk_id = talk::on_record(kind, id);
    if !matches!(talk::Id::parse(&talk_id), Some(talk::Id::Record { .. })) {
        return Err(AppError::new("mail.inbound_bad"));
    }
    ctx.handle()
        .guarded(
            "LET $t = type::record('talk', $talk);
             IF record::exists(type::record('talk_message', $message)) = false {
                 UPSERT type::record('talk', $talk) SET about = $about, last_at = <datetime> $now;
                 CREATE type::record('talk_message', $message)
                     SET talk = $t, by = NONE, text = $text, at = <datetime> $now;
             };",
        )
        .bind("talk", talk_id)
        .bind("about", format!("{kind}:{id}"))
        .bind("message", message.to_string())
        .bind("text", text.to_string())
        .bind("now", ctx.now())
        .run()
        .await?;
    Ok(())
}

async fn keep_all(ctx: &Ctx, about: &str, files: &[Attached]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    files::names_a_record(about)?;
    let mut attached = Vec::new();
    for file in files {
        // A file an earlier delivery of this letter kept is not kept twice. A
        // file refused for what it is leaves a note in its place and does not
        // stop the letter.
        let kept = files::attach_once_or_note(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            ctx.actor(),
            NewAttachment {
                name: &file.name,
                content_type: &file.content_type,
                bytes: file.bytes.clone(),
                about: Some(about.to_string()),
                retention: Retention::Ordinary,
            },
        )
        .await?;
        // The note says what was left out of the record; it is no document.
        if kept.left_out.is_some() {
            continue;
        }
        attached.push(KeptFile {
            attachment: kept.attachment.id,
            name: file.name.clone(),
            about: about.to_string(),
        });
    }
    let Some(keeper) = DOCUMENTS.get() else {
        return Ok(());
    };
    // Asked after every file is on the record, so a closed documents app
    // loses none of them: the letter waits, and only its documents are left.
    incoming::may_land(ctx, "document")?;
    for file in attached {
        // The keeper is asked again for a file an earlier delivery kept: one
        // that stopped before its document is finished here, and the keeper
        // keeps one document per file.
        keeper(ctx.clone(), file).await?;
    }
    Ok(())
}
