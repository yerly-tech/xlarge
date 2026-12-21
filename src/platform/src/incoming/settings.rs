use std::net::SocketAddr;
use std::sync::RwLock;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

const BOX: &str =
    "host, port, security, account, auth ?? 'password' AS auth, folder, set_at, version";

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
pub(super) async fn place_of(host: &str, port: u16) -> Result<SocketAddr> {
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

pub(super) fn security_of(text: &str) -> Option<&'static str> {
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

pub(super) async fn row(handle: &Handle) -> Result<Option<Mailbox>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {BOX} FROM ONLY type::record('mail_box', 'the')"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub(super) async fn password(handle: &Handle) -> Result<Option<String>> {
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
