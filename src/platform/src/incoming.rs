//! A workspace mailbox read over IMAP (spec 178).
//!
//! The owner enters where the mailbox is and its password. The password is
//! sealed under the server's key, as the outgoing server's is, and is never
//! shown again. Gmail and Outlook sign in with XOAUTH2 instead, using the
//! workspace grant, renewed before it expires. Each night the mailbox is
//! read. A message to an alias lands on the record that alias names: a reply
//! on a channel, or, through a port the host wires once (ADR 0050), a new
//! lead, a new ticket, or an applicant for the job opening the alias names.
//! A message already read is not landed twice, and neither is one that two
//! reads claim at the same moment: the memory row is written before the
//! lander runs. Attachments are kept with the record. A letter stays waiting
//! until its record and its files are written: a read stopped mid-way, or a
//! file the store refused, leaves it for a later read, which writes the
//! record under the same id and so never opens a second one.

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::files::{self, NewAttachment, Retention};

mod fence;
use fence::{Fence, Fenced};

/// The owner's: a mailbox for the whole workspace.
const OWNER: &str = "tenant.admin";
/// A manager may say which address lands where.
const MAIL: &str = "mail.admin";

const BOX: &str =
    "host, port, security, account, auth ?? 'password' AS auth, folder, set_at, version";

/// How large a message may be before it is left unread as unreadable.
const LARGEST: usize = 8_000_000;
/// What one step of the talk around the messages may take from the server:
/// the greeting, the sign-in, the folder, one message's framing, the goodbye.
const TALK: usize = 64 * 1024;
/// What one message may take in the list a read starts with: its number,
/// size, date and `Message-ID`.
const LISTED_EACH: usize = 1024;
/// How long one step may take: connecting, signing in, one message.
const STEP_TIME: Duration = Duration::from_secs(30);

/// One message, as a lead or a ticket is opened from it. The host's lander
/// receives this and answers the new record's id.
#[derive(Debug, Clone)]
pub struct Arrived {
    pub from_address: String,
    pub from_name: Option<String>,
    pub subject: String,
    pub body: String,
    pub message_id: String,
    /// The id to write the new record under. Drawn once, when the letter is
    /// claimed, and the same on every later try: a read that stopped after
    /// the record was written finds it there and opens no second one. Empty
    /// when nobody claimed the letter, and the lander draws its own.
    pub record: String,
    /// Whether the server that received the letter proved its sender: SPF,
    /// DKIM and DMARC all passed ([`sender_proved`]). An unproved sender is
    /// whoever the `From` line says, and staff are told so.
    pub sender_proved: bool,
}

/// What lands a lead or a ticket. The platform does not know those modules.
pub type Lander = Arc<dyn Fn(Ctx, Arrived) -> BoxFuture<'static, Result<String>> + Send + Sync>;

/// One file on an incoming message, for the module that keeps it.
#[derive(Debug, Clone)]
pub struct IncomingFile {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// A mail to an opening's alias: the message, the opening it names, and the
/// files on it. The host's lander answers the new applicant's id and keeps
/// the files itself, the CV among them.
#[derive(Debug, Clone)]
pub struct OpeningMail {
    pub arrived: Arrived,
    pub opening: String,
    pub files: Vec<IncomingFile>,
}

/// What lands an applicant for one opening. The platform does not know that module.
pub type OpeningLander =
    Arc<dyn Fn(Ctx, OpeningMail) -> BoxFuture<'static, Result<String>> + Send + Sync>;

static LEADS: OnceLock<Lander> = OnceLock::new();
static TICKETS: OnceLock<Lander> = OnceLock::new();
static OPENINGS: OnceLock<OpeningLander> = OnceLock::new();

/// Say, once, how a mail becomes a lead. A second call is ignored.
pub fn land_leads_with(lander: Lander) {
    let _ = LEADS.set(lander);
}

/// Say, once, how a mail becomes a ticket. A second call is ignored.
pub fn land_tickets_with(lander: Lander) {
    let _ = TICKETS.set(lander);
}

/// Say, once, how a mail to an opening's address becomes an applicant.
/// A second call is ignored.
pub fn land_openings_with(lander: OpeningLander) {
    let _ = OPENINGS.set(lander);
}

/// Whether the host has said how a mail becomes a lead.
pub fn leads_are_wired() -> bool {
    LEADS.get().is_some()
}

/// Whether the host has said how a mail becomes a ticket.
pub fn tickets_are_wired() -> bool {
    TICKETS.get().is_some()
}

/// Whether the host has said how a mail to an opening becomes an applicant.
pub fn openings_are_wired() -> bool {
    OPENINGS.get().is_some()
}

/// Open a lead from a letter. The host said how, once.
pub async fn open_lead(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let lander = LEADS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), arrived).await
}

/// Open a ticket from a letter. The host said how, once.
pub async fn open_ticket(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let lander = TICKETS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), arrived).await
}

/// Open an applicant from a letter to an opening. The host said how, once.
pub async fn open_opening(ctx: &Ctx, mail: OpeningMail) -> Result<String> {
    let lander = OPENINGS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), mail).await
}

/// The mailbox, as the screen shows it: never its password.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Mailbox {
    pub host: String,
    pub port: i64,
    pub security: String,
    pub account: String,
    /// `password` or `xoauth2`. A row from before the choice is a password.
    pub auth: String,
    pub folder: String,
    pub set_at: DateTime<Utc>,
    pub version: i64,
}

/// What `mail.box` answers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub mailbox: Option<Mailbox>,
    pub password_kept: bool,
}

/// What the form sends.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoxSetting {
    pub host: String,
    pub port: serde_json::Value,
    pub security: String,
    pub account: String,
    #[serde(default)]
    pub password: Option<String>,
    /// `password`, or `xoauth2` to sign in with the workspace grant. Left out
    /// keeps what the mailbox already says.
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub version: Option<i64>,
}

/// One alias: the local part, and where a mail to it lands.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Alias {
    pub local: String,
    pub target: String,
    pub record: Option<String>,
}

/// What `mail.set_alias` is given.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasSetting {
    pub local: String,
    pub target: String,
    #[serde(default)]
    pub record: Option<String>,
}

/// What `mail.remove_alias` is given.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AliasName {
    local: String,
}

/// What one read of the mailbox did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetched {
    pub landed: i64,
    pub skipped: i64,
    pub unmatched: i64,
    /// Not landed this time: past the read's limits, or to an app that is
    /// closed to this workspace. A later read takes them.
    pub waiting: i64,
    /// Not landed: waiting for the owner's word (`mail.waiting`), because no
    /// reader can tell on its own whether landing them is right. Never
    /// fetched until the owner decides.
    pub held: i64,
}

/// What one read of the mailbox may take. A message is fetched alone, one
/// after another, so the memory holds one message at a time; past `messages`
/// or `bytes` the rest waits for the next read.
#[derive(Debug, Clone)]
pub struct ReadLimits {
    /// How large one message may be. A larger one is never fetched, and is
    /// remembered as unreadable.
    pub largest: usize,
    /// How many messages one read fetches.
    pub messages: usize,
    /// How many bytes of messages one read fetches.
    pub bytes: usize,
    /// How many of the newest messages one read looks at.
    pub listed: usize,
}

impl Default for ReadLimits {
    /// The night's read.
    fn default() -> Self {
        Self {
            largest: LARGEST,
            messages: 200,
            bytes: 100_000_000,
            listed: 2_000,
        }
    }
}

/// Mail servers inside this server's own network that its operator allowed on
/// purpose, each a host and one port (`XLARGE_MAILBOX_INSIDE`). Any other
/// place inside is refused: a workspace names its mailbox, and must not make
/// the server call the network it stands in.
static INSIDE: RwLock<Vec<(String, u16)>> = RwLock::new(Vec::new());

/// Allow mail servers inside the network, as `host:port`, separated by
/// commas or spaces: `localhost:143, mail.internal:993`. Each call adds to
/// what was allowed before. Only the operator says this, never a workspace.
pub fn allow_inside(places: &str) -> Result<()> {
    let bad = || AppError::new("mail.box_inside_bad");
    let mut found = Vec::new();
    for place in places.split([',', ' ']).filter(|place| !place.is_empty()) {
        let (host, port) = place.rsplit_once(':').ok_or_else(bad)?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(bad)?;
        if host.is_empty() {
            return Err(bad());
        }
        found.push((host, port));
    }
    INSIDE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(found);
    Ok(())
}

fn allowed_inside(host: &str, port: u16) -> bool {
    INSIDE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|(allowed, at)| allowed == host && *at == port)
}

/// The address a mailbox is read at, checked as every call this server makes
/// on a person's word is (`crate::egress`): a name that gives an address
/// inside the network is refused, unless the operator allowed that place.
async fn place_of(host: &str, port: u16) -> Result<SocketAddr> {
    let egress = crate::egress::current();
    let found = if allowed_inside(host, port) {
        egress.place_inside(host, port).await
    } else {
        egress.check_place(host, port).await
    };
    found.map_err(|err| match err.code.as_str() {
        "egress.address_refused" => AppError::new("mail.box_address_refused").on_field("host"),
        "egress.name_not_found" => AppError::new("mail.box_name_not_found").on_field("host"),
        _ => err,
    })
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct KeptPassword {
    sealed: String,
    key_id: String,
}

fn security_of(text: &str) -> Option<&'static str> {
    match text {
        "tls" => Some("tls"),
        "starttls" => Some("starttls"),
        "none" => Some("none"),
        _ => None,
    }
}

fn a_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with(['.', '-'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn a_folder(folder: &str) -> bool {
    !folder.is_empty()
        && folder.chars().count() <= 200
        && folder.chars().all(|c| !c.is_control() && c != '"')
}

/// An id a module already wrote: the opening the alias names. The platform
/// does not look the row up; the lander does, and refuses one that is not there.
fn a_record(record: &str) -> bool {
    !record.is_empty()
        && record.len() <= 40
        && record
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn a_local(local: &str) -> bool {
    let mut chars = local.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    local.len() <= 64
        && local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '+' || c == '-')
}

async fn row(handle: &Handle) -> Result<Option<Mailbox>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {BOX} FROM ONLY type::record('mail_box', 'the')"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn password(handle: &Handle) -> Result<Option<String>> {
    let mut found = handle
        .conn()
        .query("SELECT sealed, key_id FROM ONLY type::record('mail_box_secret', 'the')")
        .await
        .map_err(AppError::from)?;
    let kept: Option<KeptPassword> = found.take(0).map_err(AppError::from)?;
    let (Some(kept), Some(key)) = (kept, crate::second_step::key()) else {
        return Ok(None);
    };
    if kept.key_id != key.id() {
        return Ok(None);
    }
    String::from_utf8(key.open(&kept.sealed)?)
        .map(Some)
        .map_err(|_| AppError::internal("mail.box_unreadable"))
}

/// The mailbox as the screen shows it.
pub async fn shown(handle: &Handle) -> Result<Shown> {
    let mailbox = row(handle).await?;
    let password_kept = password(handle).await?.is_some();
    Ok(Shown {
        mailbox,
        password_kept,
    })
}

/// Enter the workspace's mailbox, or change it.
pub async fn set(handle: &Handle, asked: BoxSetting) -> Result<Shown> {
    let host = asked.host.trim().to_ascii_lowercase();
    if !a_host(&host) {
        return Err(AppError::new("mail.box_bad_host").on_field("host"));
    }
    let port = match &asked.port {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
    .and_then(|port| u16::try_from(port).ok())
    .filter(|port| *port > 0)
    .ok_or_else(|| AppError::new("mail.box_bad_port").on_field("port"))?;
    let security = security_of(asked.security.trim())
        .ok_or_else(|| AppError::new("mail.box_bad_security").on_field("security"))?;
    let account = asked.account.trim().to_string();
    if account.is_empty() || account.chars().count() > 200 || account.chars().any(char::is_control)
    {
        return Err(AppError::new("mail.box_bad_account").on_field("account"));
    }
    let folder = asked
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .unwrap_or("INBOX");
    if !a_folder(folder) {
        return Err(AppError::new("mail.box_bad_folder").on_field("folder"));
    }
    if security == "none" && !crate::mail::this_machine(&host) {
        return Err(AppError::new("mail.box_in_the_clear").on_field("security"));
    }
    place_of(&host, port).await?;
    let previous = row(handle).await?;
    let auth = match asked
        .auth
        .as_deref()
        .map(str::trim)
        .filter(|auth| !auth.is_empty())
    {
        Some("xoauth2") => "xoauth2",
        Some("password") => "password",
        Some(_) => return Err(AppError::new("mail.box_bad_auth").on_field("auth")),
        None => previous
            .as_ref()
            .map(|was| was.auth.as_str())
            .unwrap_or("password"),
    };
    // A password and the workspace grant are not kept together. XOAUTH2
    // deletes the password. A password keeps the grant where it is: the
    // outgoing server owns that row.
    let (sealed, drop_secret) = if auth == "xoauth2" {
        (None, true)
    } else {
        (
            seal(handle, &asked, previous.as_ref(), &account).await?,
            false,
        )
    };
    let (sealed, key_id) = sealed.unzip();
    handle
        .guarded(
            "LET $was = type::record('mail_box', 'the').*;
             IF $was.version != ($version ?? NONE) {
                 THROW '{\"code\":\"mail.box_stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('mail_box', 'the') SET
                 host = $host, port = $port, security = $security, account = $account,
                 auth = $how, folder = $folder, set_at = time::now(),
                 version = ($was.version ?? 0) + 1;
             IF $sealed != NONE AND $sealed != NULL {
                 UPSERT type::record('mail_box_secret', 'the') SET
                     sealed = $sealed, key_id = $key_id, set_at = time::now()
             };
             IF $drop_secret = true { DELETE type::record('mail_box_secret', 'the') };",
        )
        .bind("version", asked.version)
        .bind("host", &host)
        .bind("port", i64::from(port))
        .bind("security", security)
        .bind("account", &account)
        .bind("how", auth)
        .bind("folder", folder)
        .bind("sealed", sealed)
        .bind("key_id", key_id)
        .bind("drop_secret", drop_secret)
        .run()
        .await?;
    shown(handle).await
}

async fn seal(
    handle: &Handle,
    asked: &BoxSetting,
    previous: Option<&Mailbox>,
    account: &str,
) -> Result<Option<(String, String)>> {
    let typed = asked
        .password
        .as_deref()
        .map(str::trim)
        .filter(|password| !password.is_empty());
    match typed {
        Some(typed) => {
            if typed.chars().count() > 500 {
                return Err(AppError::new("mail.box_bad_password").on_field("password"));
            }
            let key = crate::second_step::key()
                .ok_or_else(|| AppError::new("mail.box_no_key").on_field("password"))?;
            Ok(Some((key.seal(typed.as_bytes())?, key.id().to_string())))
        }
        None => {
            let same = previous.is_some_and(|was| was.account == account);
            if !same || password(handle).await?.is_none() {
                return Err(AppError::new("mail.box_needs_password").on_field("password"));
            }
            Ok(None)
        }
    }
}

/// Take the mailbox away, with its password. Aliases stay.
pub async fn remove(handle: &Handle) -> Result<Shown> {
    handle
        .guarded(
            "DELETE type::record('mail_box', 'the');
             DELETE type::record('mail_box_secret', 'the');",
        )
        .run()
        .await?;
    shown(handle).await
}

/// Every alias, by the local part.
pub async fn aliases(handle: &Handle) -> Result<Vec<Alias>> {
    let mut found = handle
        .conn()
        .query("SELECT local, target, record FROM mail_alias ORDER BY local")
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Save an alias. The same local part replaces the one already kept.
pub async fn set_alias(handle: &Handle, asked: AliasSetting) -> Result<Alias> {
    let local = asked.local.trim().to_ascii_lowercase();
    if !a_local(&local) {
        return Err(AppError::new("mail.alias_bad_local").on_field("local"));
    }
    let target = asked.target.trim();
    if !matches!(target, "channel" | "lead" | "ticket" | "opening") {
        return Err(AppError::new("mail.alias_bad_target").on_field("target"));
    }
    let record = asked
        .record
        .as_deref()
        .map(str::trim)
        .filter(|record| !record.is_empty())
        .map(str::to_string);
    let record = match target {
        "channel" => {
            let record = record
                .ok_or_else(|| AppError::new("mail.alias_needs_channel").on_field("record"))?;
            let channel = crate::talk::channel(handle, &record).await?;
            Some(channel.id)
        }
        "opening" => {
            let record = record
                .ok_or_else(|| AppError::new("mail.alias_needs_opening").on_field("record"))?;
            if !a_record(&record) {
                return Err(AppError::new("mail.alias_needs_opening").on_field("record"));
            }
            Some(record)
        }
        _ => {
            if record.is_some() {
                return Err(AppError::new("mail.alias_no_record").on_field("record"));
            }
            None
        }
    };
    let id = crate::identity::digest_of(&local);
    handle
        .guarded(
            "UPSERT type::record('mail_alias', $id) SET
                 local = $local, target = $target, record = $record ?? NONE;",
        )
        .bind("id", &id)
        .bind("local", &local)
        .bind("target", target)
        .bind("record", record.clone())
        .run()
        .await?;
    Ok(Alias {
        local,
        target: target.to_string(),
        record,
    })
}

/// Take an alias away. The messages it already landed stay.
pub async fn remove_alias(handle: &Handle, local: &str) -> Result<()> {
    let local = local.trim().to_ascii_lowercase();
    if !a_local(&local) {
        return Err(AppError::new("mail.alias_bad_local").on_field("local"));
    }
    let id = crate::identity::digest_of(&local);
    let mut found = handle
        .conn()
        .query("SELECT VALUE local FROM ONLY type::record('mail_alias', $id)")
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let kept: Option<String> = found.take(0).map_err(AppError::from)?;
    if kept.is_none() {
        return Err(AppError::not_found("mail.alias_no_such").with("local", &local));
    }
    handle
        .guarded("DELETE type::record('mail_alias', $id);")
        .bind("id", &id)
        .run()
        .await?;
    Ok(())
}

/// Read the mailbox and land what has not landed yet, within the night's
/// limits. No mailbox is nothing to do, so the night's job stays quiet until
/// the owner enters one.
pub async fn fetch(ctx: &Ctx) -> Result<Fetched> {
    fetch_within(ctx, &ReadLimits::default()).await
}

/// The same read, within the limits given.
pub async fn fetch_within(ctx: &Ctx, limits: &ReadLimits) -> Result<Fetched> {
    let Some(mailbox) = row(ctx.handle()).await? else {
        return Ok(Fetched::default());
    };
    let port = u16::try_from(mailbox.port)
        .map_err(|_| AppError::new("mail.box_bad_port").on_field("port"))?;
    if security_of(&mailbox.security).is_none() {
        return Err(AppError::new("mail.box_bad_security").on_field("security"));
    }
    // Checked at every read, not only when it was entered: a name can move,
    // and a row can be older than the check.
    let place = place_of(&mailbox.host, port).await?;
    if mailbox.auth == "xoauth2" {
        let token =
            crate::mail_server::refresh_grant(ctx.handle(), &crate::egress::current(), ctx.now())
                .await?;
        read_mailbox(ctx, &mailbox, place, SignIn::Xoauth2(&token), limits).await
    } else {
        let Some(password) = password(ctx.handle()).await? else {
            return Err(AppError::new("mail.box_needs_password"));
        };
        read_mailbox(ctx, &mailbox, place, SignIn::Password(&password), limits).await
    }
}

enum One {
    Landed,
    Skipped,
    Unmatched,
    /// Its app is closed to this workspace: it waits for a later read.
    Waiting,
    /// It waits for the owner's word.
    Held,
}

async fn land_one(ctx: &Ctx, bytes: &[u8], largest: usize) -> Result<One> {
    if bytes.is_empty() || bytes.len() > largest {
        remember(ctx.handle(), &digest_bytes(bytes), None, None, "unreadable").await?;
        return Ok(One::Unmatched);
    }
    let Some(message) = mail_parser::MessageParser::default().parse(bytes) else {
        remember(ctx.handle(), &digest_bytes(bytes), None, None, "unreadable").await?;
        return Ok(One::Unmatched);
    };
    let message_id = message_id_of(&message, bytes);
    if already(ctx.handle(), &message_id).await? {
        return Ok(One::Skipped);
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
            return Ok(One::Held);
        }
        if !remember(ctx.handle(), &letter.message_id, None, None, "none").await? {
            return Ok(One::Skipped);
        }
        return Ok(One::Unmatched);
    };
    // The claim is written before the lander runs. The unique index on
    // `message_id` lets one reader through; the other skips and does not open
    // a second lead. The letter waits until its record and its files are
    // written: a lander or a file that fails gives the claim back, and a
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
        Claim::Held | Claim::Done => return Ok(One::Skipped),
        Claim::Review => return Ok(One::Held),
    };
    letter.record = claimed.record.clone();
    match land_claimed(ctx, alias, &letter, &message, claimed).await {
        Ok(()) => {
            finish(ctx.handle(), &letter.message_id).await?;
            Ok(One::Landed)
        }
        Err(err) => {
            let _ = release(ctx.handle(), &letter.message_id).await;
            // One closed app does not stop the letters after this one.
            if matches!(
                err.code.as_str(),
                "entitlement.not_enabled" | "entitlement.read_only"
            ) {
                return Ok(One::Waiting);
            }
            Err(err)
        }
    }
}

/// The work of one claimed letter: its record, unless an earlier read wrote
/// it, and then its files. Each step is written as it is done, so a later
/// read starts where this one stopped.
async fn land_claimed(
    ctx: &Ctx,
    alias: &Alias,
    letter: &Arrived,
    message: &mail_parser::Message<'_>,
    claimed: Claimed,
) -> Result<()> {
    // `kept` is true when the lander stored the files itself. An opening's
    // CV is one of those files, so they are not stored a second time here.
    let landed = match claimed.landed {
        Some(id) => landed_as(&claimed.target, id)?,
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
fn has_apps(ctx: &Ctx, target: &str) -> Result<()> {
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

/// Whether a record is already written under this id: an earlier read wrote
/// it and stopped before it said so. A table this workspace does not have
/// yet holds no record.
pub(crate) async fn written_before(handle: &Handle, table: &str, id: &str) -> Result<bool> {
    if id.is_empty() {
        return Ok(false);
    }
    let found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record($table, $id)")
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
        .and_then(|mut response| response.take::<Vec<String>>(0));
    match found {
        Ok(rows) => Ok(!rows.is_empty()),
        Err(err) if crate::activities::missing_table(&err.to_string()) => Ok(false),
        Err(err) => Err(AppError::from(err)),
    }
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

fn digest_bytes(bytes: &[u8]) -> String {
    hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes))
}

fn message_id_of(message: &mail_parser::Message<'_>, bytes: &[u8]) -> String {
    clean_id(message).unwrap_or_else(|| digest_bytes(bytes))
}

fn clean_id(message: &mail_parser::Message<'_>) -> Option<String> {
    let raw = message
        .message_id()
        .map(str::trim)
        .map(|id| id.trim_matches(|c| c == '<' || c == '>').trim())
        .filter(|id| !id.is_empty());
    match raw {
        Some(id) if id.len() <= 500 && !id.chars().any(char::is_control) => Some(id.to_string()),
        _ => None,
    }
}

/// The ids among these that are done. A letter still waiting is fetched again.
async fn already_among(handle: &Handle, ids: Vec<String>) -> Result<HashSet<String>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE message_id FROM mail_fetched
             WHERE message_id IN $ids AND (done ?? true) = true",
        )
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().collect())
}

/// The letters that wait for the owner's word, as `review` says. A reader
/// never takes one on its own.
fn held_states() -> Vec<String> {
    ["unsure", "moved", "gone"].map(str::to_string).to_vec()
}

/// The ids among these that wait for the owner's word. They are not fetched:
/// nothing a read could do with them is right until the owner says.
async fn held_among(handle: &Handle, ids: Vec<String>) -> Result<HashSet<String>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE message_id FROM mail_fetched
             WHERE message_id IN $ids AND done = false AND review IN $held",
        )
        .bind(("ids", ids))
        .bind(("held", held_states()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().collect())
}

#[derive(Debug, SurrealValue)]
struct WaitingRow {
    message_id: String,
    alias: String,
}

/// The ids among these that an earlier read gave back because their app is
/// closed, and whose alias still names a closed app. They are not fetched
/// again: they are the oldest letters, and would take every night's limit
/// before the letters after them.
async fn waiting_for_an_app(ctx: &Ctx, ids: Vec<String>) -> Result<HashSet<String>> {
    let closed: Vec<String> = aliases(ctx.handle())
        .await?
        .into_iter()
        .filter(|alias| may_land(ctx, &alias.target).is_err())
        .map(|alias| alias.local)
        .collect();
    if ids.is_empty() || closed.is_empty() {
        return Ok(HashSet::new());
    }
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT message_id, alias FROM mail_fetched
             WHERE message_id IN $ids AND done = false AND landed = NONE
                 AND claimed_at = NONE AND alias != NONE",
        )
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<WaitingRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| closed.contains(&row.alias))
        .map(|row| row.message_id)
        .collect())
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

fn locals_of(message: &mail_parser::Message<'_>) -> Vec<String> {
    let mut locals = Vec::new();
    for header in [message.to(), message.cc()].into_iter().flatten() {
        for addr in header.iter() {
            let Some(address) = addr.address() else {
                continue;
            };
            let Some(local) = address.split('@').next() else {
                continue;
            };
            let local = local.trim().to_ascii_lowercase();
            if !local.is_empty() {
                locals.push(local);
            }
        }
    }
    locals
}

/// Whether this message is done: landed, filed nowhere, or unreadable. A
/// letter still waiting is not: the claim decides who takes it.
async fn already(handle: &Handle, message_id: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM mail_fetched
             WHERE message_id = $id AND (done ?? true) = true LIMIT 1",
        )
        .bind(("id", message_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// `Ok(false)` when this message was already remembered. What is remembered
/// here is done: a letter filed nowhere, or one that cannot be read.
pub(crate) async fn remember(
    handle: &Handle,
    message_id: &str,
    alias: Option<&str>,
    landed: Option<&str>,
    target: &str,
) -> Result<bool> {
    match handle
        .guarded(
            "CREATE mail_fetched SET message_id = $message_id, alias = $alias ?? NONE,
                 landed = $landed ?? NONE, target = $target, done = true;",
        )
        .bind("message_id", message_id.to_string())
        .bind("alias", alias.map(str::to_string))
        .bind("landed", landed.map(str::to_string))
        .bind("target", target.to_string())
        .run()
        .await
    {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

/// A letter not landed yet, as the owner sees it: what it is remembered by,
/// the address it came to, where that address landed it when it was read,
/// and, when it waits for the owner's word, why.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct WaitingLetter {
    pub message_id: String,
    pub alias: Option<String>,
    pub target: String,
    pub review: Option<String>,
    pub at: DateTime<Utc>,
}

/// How many waiting letters `mail.waiting` lists, oldest first.
const WAITING_LISTED: i64 = 500;

/// The letters not landed yet, oldest first: the ones that wait for the
/// owner's word, and the ones a later read takes. A read lists only the
/// newest messages of the mailbox ([`ReadLimits::listed`]), so a letter
/// older than those is found here by its `Message-ID`.
pub async fn waiting(handle: &Handle) -> Result<Vec<WaitingLetter>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT message_id, alias, target, review, at FROM mail_fetched
             WHERE done = false ORDER BY at, message_id LIMIT $most",
        )
        .bind(("most", WAITING_LISTED))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// `land` lets the next read finish the letter. `leave` marks it done,
/// even if the owner approved it but no read has reached it since.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub message_id: String,
    pub decision: String,
}

/// Write the owner's word on a letter that waits for it.
pub async fn decide_waiting(handle: &Handle, asked: Decision) -> Result<WaitingLetter> {
    let (done, review) = match asked.decision.as_str() {
        "land" => (false, "approved"),
        "leave" => (true, "left"),
        _ => {
            return Err(AppError::new("mail.waiting_bad_decision").on_field("decision"));
        }
    };
    let mut committed = handle
        .guarded(
            "UPDATE mail_fetched SET done = $done, review = $review, claim = NONE,
                 claimed_at = NONE
                 WHERE message_id = $message_id AND done = false
                     AND (review IN $held OR ($done AND review = 'approved'))
                 RETURN message_id, alias, target, review, at;",
        )
        .bind("message_id", asked.message_id.trim().to_string())
        .bind("done", done)
        .bind("review", review.to_string())
        .bind("held", held_states())
        .run()
        .await?;
    let rows: Vec<WaitingLetter> = committed.answer()?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::not_found("mail.waiting_no_such").with("messageId", asked.message_id.trim())
    })
}

/// How long a reader holds a letter it claimed. Landing one letter takes
/// seconds; a claim older than this belongs to a reader that stopped, and the
/// next read takes the letter over.
const CLAIM_FOR: chrono::TimeDelta = chrono::TimeDelta::minutes(10);

/// A letter this reader holds: the id its record is written under, and the
/// record an earlier read already landed it on.
#[derive(Debug, Clone)]
pub(crate) struct Claimed {
    pub(crate) record: String,
    pub(crate) target: String,
    pub(crate) landed: Option<String>,
}

/// What a claim found.
pub(crate) enum Claim {
    /// This reader holds the letter now.
    Mine(Claimed),
    /// Another reader holds it, and its claim is fresh.
    Held,
    /// Its work is written.
    Done,
    /// It waits for the owner's word, and no reader takes it.
    Review,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ClaimRow {
    record: Option<String>,
    target: String,
    landed: Option<String>,
    done: bool,
    mine: bool,
    held: bool,
}

/// Claim one letter, in one guarded write: a new letter is remembered as
/// waiting and held by this reader; a waiting letter whose claim is old or
/// was given back is taken over, with the record id it already had. A
/// letter that waits for the owner's word is never taken; one the owner said
/// to land is, and the owner's word is spent. A waiting letter whose address
/// now lands somewhere else than when it was claimed (another alias, target
/// or channel or opening) is not taken: it waits for the owner (`moved`),
/// because a read must not land old mail where an address happens to point
/// now. Compare the route with the last claim's `alias_target` (before
/// version 107, `target`) and, since version 105, its `alias_record`.
/// Once a record exists, `target` still names its table even if the owner
/// approves a move. The unique index on `message_id` and the write's retry
/// on a conflict let one reader through.
pub(crate) async fn claim(
    handle: &Handle,
    now: DateTime<Utc>,
    message_id: &str,
    alias: Option<&str>,
    target: &str,
    alias_record: Option<&str>,
) -> Result<Claim> {
    let token = crate::ids::new_id();
    let committed = handle
        .guarded(
            "LET $alias_now = $alias ?? NONE;
             LET $record_now = $alias_record ?? NONE;
             LET $row = (SELECT done, claimed_at, review, alias, target, alias_target, alias_record
                         FROM mail_fetched WHERE message_id = $message_id LIMIT 1)[0];
             LET $free = $row != NONE AND ($row.done ?? true) = false
                 AND $row.review NOT IN $held
                 AND ($row.claimed_at = NONE OR $row.claimed_at < <datetime> $stale);
             LET $moved = $row.review != 'approved'
                 AND ($row.alias != $alias_now OR ($row.alias_target ?? $row.target) != $target
                     OR ($row.alias_record != NONE AND $row.alias_record != $record_now));
             IF $row = NONE {
                 CREATE mail_fetched SET message_id = $message_id, alias = $alias_now,
                     target = $target, alias_target = $target, alias_record = $record_now,
                     done = false, record = $record, claim = $claim, claimed_at = <datetime> $now;
             } ELSE IF $free AND $moved {
                 UPDATE mail_fetched SET review = 'moved'
                     WHERE message_id = $message_id AND done = false;
             } ELSE IF $free {
                 UPDATE mail_fetched SET claim = $claim, claimed_at = <datetime> $now,
                     record = record ?? $record, alias = $alias_now,
                     target = IF landed = NONE THEN $target ELSE target END,
                     alias_target = $target, alias_record = $record_now, review = NONE
                     WHERE message_id = $message_id AND done = false;
             };
             RETURN (SELECT record, target, landed, done ?? true AS done, (claim ?? '') = $claim AS mine,
                         review IN $held AS held
                     FROM mail_fetched WHERE message_id = $message_id);",
        )
        .bind("message_id", message_id.to_string())
        .bind("alias", alias.map(str::to_string))
        .bind("target", target.to_string())
        .bind("alias_record", alias_record.map(str::to_string))
        .bind("record", crate::ids::new_id())
        .bind("claim", token)
        .bind("now", now)
        .bind("stale", now - CLAIM_FOR)
        .bind("held", held_states())
        .run()
        .await;
    let rows: Vec<ClaimRow> = match committed {
        Ok(mut committed) => committed.answer()?,
        // Another reader created the row first and holds it.
        Err(err) if err.code == "db.duplicate" => return Ok(Claim::Held),
        Err(err) => return Err(err),
    };
    let Some(row) = rows.into_iter().next() else {
        return Ok(Claim::Held);
    };
    Ok(if row.done {
        Claim::Done
    } else if row.held {
        Claim::Review
    } else if row.mine {
        Claim::Mine(Claimed {
            record: row.record.unwrap_or_default(),
            target: row.target,
            landed: row.landed,
        })
    } else {
        Claim::Held
    })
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

/// Say which record a claimed letter landed on, before its files are kept.
pub(crate) async fn stamp(handle: &Handle, message_id: &str, landed: &str) -> Result<()> {
    handle
        .guarded("UPDATE mail_fetched SET landed = $landed WHERE message_id = $message_id;")
        .bind("message_id", message_id.to_string())
        .bind("landed", landed.to_string())
        .run()
        .await?;
    Ok(())
}

/// A claimed letter's work is written: it is never landed again.
pub(crate) async fn finish(handle: &Handle, message_id: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE mail_fetched SET done = true, claim = NONE, claimed_at = NONE,
                     review = NONE
                 WHERE message_id = $message_id;",
        )
        .bind("message_id", message_id.to_string())
        .run()
        .await?;
    Ok(())
}

/// Give back a claim whose work failed, so the next read takes the letter
/// again at once, with the record id and the landing it already has.
pub(crate) async fn release(handle: &Handle, message_id: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE mail_fetched SET claim = NONE, claimed_at = NONE
                 WHERE message_id = $message_id AND done = false;",
        )
        .bind("message_id", message_id.to_string())
        .run()
        .await?;
    Ok(())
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
                 UPDATE $c SET last_at = <datetime> $now;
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

fn incoming_files(message: &mail_parser::Message<'_>) -> Vec<IncomingFile> {
    let mut files = Vec::new();
    for part in message.attachments() {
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

fn part_bytes(part: &mail_parser::MessagePart<'_>) -> Option<(String, String, Vec<u8>)> {
    use mail_parser::MimeHeaders;
    let name = file_name(part.attachment_name().unwrap_or("attachment"));
    let content_type = part
        .content_type()
        .map(|kind| match kind.c_subtype.as_deref() {
            Some(sub) => format!("{}/{}", kind.c_type, sub),
            None => kind.c_type.to_string(),
        })
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let content_type: String = content_type.chars().take(200).collect();
    let bytes = match &part.body {
        mail_parser::PartType::Text(text) | mail_parser::PartType::Html(text) => {
            text.as_bytes().to_vec()
        }
        mail_parser::PartType::Binary(bytes) | mail_parser::PartType::InlineBinary(bytes) => {
            bytes.to_vec()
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
    for part in message.attachments() {
        let Some((name, content_type, bytes)) = part_bytes(part) else {
            continue;
        };
        // A file an earlier read of this letter kept is not kept twice.
        files::attach_once(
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

fn down(err: impl std::fmt::Display) -> AppError {
    tracing::info!(error = %err, "the mailbox could not be read");
    AppError::new("mail.box_unreachable")
}

fn refused(err: impl std::fmt::Display) -> AppError {
    tracing::info!(error = %err, "the mailbox refused the account");
    AppError::new("mail.box_refused")
}

fn tls_connector() -> Result<tokio_rustls::TlsConnector> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|_| AppError::new("mail.box_unreachable"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

fn server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>> {
    rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| AppError::new("mail.box_bad_host").on_field("host"))
}

enum SignIn<'a> {
    Password(&'a str),
    Xoauth2(&'a str),
}

struct OauthToken {
    raw: Vec<u8>,
}

impl async_imap::Authenticator for OauthToken {
    type Response = Vec<u8>;

    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        self.raw.clone()
    }
}

/// One step of the read, within its time.
async fn within<T>(step: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(STEP_TIME, step)
        .await
        .map_err(|_| AppError::new("mail.box_unreachable"))?
}

/// Connect to the place checked, behind a fence that counts every byte the
/// server sends, and read.
async fn read_mailbox(
    ctx: &Ctx,
    mailbox: &Mailbox,
    place: SocketAddr,
    sign_in: SignIn<'_>,
    limits: &ReadLimits,
) -> Result<Fetched> {
    let listed = limits.listed.max(1).saturating_mul(LISTED_EACH);
    let total = limits
        .bytes
        .saturating_add(limits.largest)
        .saturating_add(listed)
        .saturating_add(limits.messages.saturating_add(4).saturating_mul(TALK));
    let fence = Fence::new(total, TALK);
    let tcp = within(async { tokio::net::TcpStream::connect(place).await.map_err(down) }).await?;
    let tcp = Fenced::new(tcp, Arc::clone(&fence));
    let host = mailbox.host.as_str();
    match mailbox.security.as_str() {
        "none" => {
            let client = async_imap::Client::new(tcp);
            pull(ctx, client, true, mailbox, sign_in, &fence, limits).await
        }
        "tls" => {
            let tls = within(async {
                tls_connector()?
                    .connect(server_name(host)?, tcp)
                    .await
                    .map_err(down)
            })
            .await?;
            let client = async_imap::Client::new(tls);
            pull(ctx, client, true, mailbox, sign_in, &fence, limits).await
        }
        "starttls" => {
            let tls = within(upgrade(host, tcp)).await?;
            let client = async_imap::Client::new(tls);
            pull(ctx, client, false, mailbox, sign_in, &fence, limits).await
        }
        _ => Err(AppError::new("mail.box_bad_security").on_field("security")),
    }
}

/// Greeting, then `STARTTLS`, then the same socket wrapped in TLS. The
/// greeting is not sent again.
async fn upgrade(
    host: &str,
    tcp: Fenced<tokio::net::TcpStream>,
) -> Result<tokio_rustls::client::TlsStream<Fenced<tokio::net::TcpStream>>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut client = async_imap::Client::new(tcp);
    client.read_response().await.map_err(down)?;
    let mut tcp = client.into_inner();
    tcp.write_all(b"A001 STARTTLS\r\n").await.map_err(down)?;
    let mut reader = BufReader::new(tcp);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf).await.map_err(down)?;
        if read == 0 {
            return Err(AppError::new("mail.box_unreachable"));
        }
        let line = String::from_utf8_lossy(&buf);
        let upper = line.to_ascii_uppercase();
        if upper.contains("A001") && upper.contains("OK") {
            break;
        }
        if upper.contains("A001") && (upper.contains("NO") || upper.contains("BAD")) {
            return Err(AppError::new("mail.box_refused"));
        }
    }
    let tcp = reader.into_inner();
    tls_connector()?
        .connect(server_name(host)?, tcp)
        .await
        .map_err(down)
}

/// One message as the read's list names it: its number in the folder, the
/// size the server says it has, and what it is remembered by.
struct Listed {
    number: u32,
    size: Option<u32>,
    key: String,
}

/// Sign in, list the newest messages by size and `Message-ID` only, then
/// fetch the ones not read yet one at a time, each landed before the next is
/// fetched.
async fn pull<S>(
    ctx: &Ctx,
    client: async_imap::Client<S>,
    greeting: bool,
    mailbox: &Mailbox,
    sign_in: SignIn<'_>,
    fence: &Fence,
    limits: &ReadLimits,
) -> Result<Fetched>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let account = mailbox.account.as_str();
    let mut session = within(async move {
        let mut client = client;
        if greeting {
            client.read_response().await.map_err(down)?;
        }
        match sign_in {
            SignIn::Password(password) => client
                .login(account, password)
                .await
                .map_err(|(err, _)| refused(err)),
            SignIn::Xoauth2(token) => {
                let auth = OauthToken {
                    raw: format!("user={account}\x01auth=Bearer {token}\x01\x01").into_bytes(),
                };
                client
                    .authenticate("XOAUTH2", auth)
                    .await
                    .map_err(|(err, _)| refused(err))
            }
        }
    })
    .await?;
    let selected = within(async { session.select(&mailbox.folder).await.map_err(down) }).await?;
    let mut fetched = Fetched::default();
    if selected.exists > 0 {
        let most = u32::try_from(limits.listed.max(1)).unwrap_or(u32::MAX);
        let first = selected.exists.saturating_sub(most - 1).max(1);
        fence.step(
            limits
                .listed
                .max(1)
                .saturating_mul(LISTED_EACH)
                .saturating_add(TALK),
        );
        let listed = within(list(&mut session, first, selected.exists)).await?;
        let known = already_among(
            ctx.handle(),
            listed.iter().map(|one| one.key.clone()).collect(),
        )
        .await?;
        let closed =
            waiting_for_an_app(ctx, listed.iter().map(|one| one.key.clone()).collect()).await?;
        let held = held_among(
            ctx.handle(),
            listed.iter().map(|one| one.key.clone()).collect(),
        )
        .await?;
        let (mut bodies, mut taken) = (0_usize, 0_usize);
        let mut rest = listed.into_iter();
        while let Some(one) = rest.next() {
            if known.contains(&one.key) {
                fetched.skipped += 1;
                continue;
            }
            if held.contains(&one.key) {
                fetched.held += 1;
                continue;
            }
            if closed.contains(&one.key) {
                fetched.waiting += 1;
                continue;
            }
            let size = one.size.map_or(limits.largest, |size| {
                usize::try_from(size).unwrap_or(usize::MAX)
            });
            if size > limits.largest {
                if remember(ctx.handle(), &one.key, None, None, "unreadable").await? {
                    fetched.unmatched += 1;
                } else {
                    fetched.skipped += 1;
                }
                continue;
            }
            if bodies >= limits.messages || taken.saturating_add(size) > limits.bytes {
                fetched.waiting += 1;
                continue;
            }
            bodies += 1;
            fence.step(limits.largest.saturating_add(TALK));
            let body = match within(body_of(&mut session, one.number)).await {
                Ok(body) => body,
                // It said it was small and was not: it is remembered as
                // unreadable, the socket is gone, and the rest waits.
                Err(_) if fence.was_cut() => {
                    remember(ctx.handle(), &one.key, None, None, "unreadable").await?;
                    fetched.unmatched += 1;
                    for after in rest {
                        if known.contains(&after.key) {
                            fetched.skipped += 1;
                        } else if held.contains(&after.key) {
                            fetched.held += 1;
                        } else {
                            fetched.waiting += 1;
                        }
                    }
                    return Ok(fetched);
                }
                Err(err) => return Err(err),
            };
            let Some(body) = body else {
                fetched.unmatched += 1;
                continue;
            };
            taken = taken.saturating_add(body.len());
            match land_one(ctx, &body, limits.largest).await? {
                One::Landed => fetched.landed += 1,
                One::Skipped => fetched.skipped += 1,
                One::Unmatched => fetched.unmatched += 1,
                One::Waiting => fetched.waiting += 1,
                One::Held => fetched.held += 1,
            }
        }
    }
    fence.step(TALK);
    let _ = within(async { session.logout().await.map_err(down) }).await;
    Ok(fetched)
}

/// The messages from `first` to `last`, by number, size and `Message-ID`:
/// never a body.
async fn list<S>(session: &mut async_imap::Session<S>, first: u32, last: u32) -> Result<Vec<Listed>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut items = session
        .fetch(
            format!("{first}:{last}"),
            "(RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])",
        )
        .await
        .map_err(down)?;
    let mut listed = BTreeMap::new();
    while let Some(item) = items.next().await {
        let item = item.map_err(down)?;
        // A server may tell of other messages unasked: their flags.
        if !(first..=last).contains(&item.message) || item.size.is_none() {
            continue;
        }
        let key = item
            .header()
            .and_then(|header| mail_parser::MessageParser::default().parse_headers(header))
            .and_then(|header| clean_id(&header))
            .unwrap_or_else(|| {
                format!(
                    "listed-{}-{}",
                    item.internal_date()
                        .map(|date| date.to_rfc3339())
                        .unwrap_or_default(),
                    item.size.unwrap_or(0)
                )
            });
        listed.entry(item.message).or_insert(Listed {
            number: item.message,
            size: item.size,
            key,
        });
    }
    Ok(listed.into_values().collect())
}

/// One message, whole.
async fn body_of<S>(session: &mut async_imap::Session<S>, number: u32) -> Result<Option<Vec<u8>>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    let mut items = session
        .fetch(number.to_string(), "BODY.PEEK[]")
        .await
        .map_err(down)?;
    let mut body = None;
    while let Some(item) = items.next().await {
        let item = item.map_err(down)?;
        if item.message == number && body.is_none() {
            body = item.body().map(<[u8]>::to_vec);
        }
    }
    Ok(body)
}

/// The mailbox's actions (spec 178).
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "mail.box",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's incoming mailbox, and whether its password is kept; never the password",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    serde_json::to_value(shown(ctx.handle()).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.set_box",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Enter the workspace's incoming mailbox, or change it: where it is, how it is encrypted, the account and its password",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(mailbox) = row(ctx.handle()).await? {
                        ctx.remember(&mailbox);
                    }
                    let asked: BoxSetting = crate::wire::read(input)?;
                    serde_json::to_value(set(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.remove_box",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take the workspace's incoming mailbox away, with its password",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    if let Some(mailbox) = row(ctx.handle()).await? {
                        ctx.remember(&mailbox);
                    }
                    serde_json::to_value(remove(ctx.handle()).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.fetch",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read the workspace's incoming mailbox and land mail that has not landed yet",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    serde_json::to_value(fetch(&ctx).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.waiting",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "List waiting letters oldest first. An approved letter waits for the next read that reaches it.",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { Ok(serde_json::json!({ "items": waiting(ctx.handle()).await? })) },
                )
            },
        },
        ActionDef {
            name: "mail.decide_waiting",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve a waiting letter for the next read or leave it, even after approval, while it is still waiting.",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Decision = crate::wire::read(input)?;
                    serde_json::to_value(decide_waiting(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.aliases",
            permission: MAIL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The addresses incoming mail is filed by, and where each one lands",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { Ok(serde_json::json!({ "items": aliases(ctx.handle()).await? })) },
                )
            },
        },
        ActionDef {
            name: "mail.set_alias",
            permission: MAIL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say where mail to one address lands: a channel, a new lead, a new ticket, or a job opening",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AliasSetting = crate::wire::read(input)?;
                    has_apps(&ctx, asked.target.trim()).map_err(|err| err.on_field("target"))?;
                    serde_json::to_value(set_alias(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.remove_alias",
            permission: MAIL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop filing mail to one address",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AliasName = crate::wire::read(input)?;
                    remove_alias(ctx.handle(), &asked.local).await?;
                    Ok(serde_json::json!({ "gone": true }))
                })
            },
        },
    ]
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
                        Err(crate::error::AppError::new("mail.incoming_no_lander"))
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
            land_one(&ctx, &bytes, LARGEST),
            land_one(&ctx, &bytes, LARGEST)
        );
        let one = one.expect("the first read");
        let other = other.expect("the second read");
        let opened = u8::from(landed(&one)) + u8::from(landed(&other));
        assert_eq!(opened, 1, "one message was landed more than once");
        assert_eq!(calls("race-1@example.com"), 1, "the lead was opened twice");

        // A lander that fails gives the claim back. The next read opens the lead.
        let retry = letter_named("retry-1@example.com");
        let refused = match land_one(&ctx, &retry, LARGEST).await {
            Err(err) => err,
            Ok(_) => panic!("the lander failed"),
        };
        assert_eq!(refused.code, "mail.incoming_no_lander");
        let opened = land_one(&ctx, &retry, LARGEST).await.expect("the retry");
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
            land_one(&ctx, &bytes, LARGEST),
        )
        .await;
        assert!(stopped.is_err(), "the first reader was stopped mid-way");
        let held = land_one(&ctx, &bytes, LARGEST).await.expect("a read");
        assert!(
            matches!(held, One::Skipped),
            "a fresh claim is its reader's"
        );

        db.set_clock(Clock::Ahead(chrono::TimeDelta::hours(1)));
        let later = land_one(&ctx, &bytes, LARGEST).await.expect("a later read");
        assert!(landed(&later), "a stopped reader lost the letter for ever");
        assert_eq!(calls("crash-1@example.com"), 2);
        let again = land_one(&ctx, &bytes, LARGEST).await.expect("once more");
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

        let refused = land_one(&ctx, &bytes, LARGEST).await;
        assert!(refused.is_err(), "the store refused the file");
        std::fs::remove_file(root.join("tenants")).expect("out of the way");

        let kept = land_one(&ctx, &bytes, LARGEST)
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
        let again = land_one(&ctx, &bytes, LARGEST).await.expect("once more");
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
