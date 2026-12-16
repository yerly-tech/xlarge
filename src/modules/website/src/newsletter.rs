//! A newsletter address with a confirm mail (spec 179, gap B36).
//!
//! The subscribe block posts an address. It stays pending until the person
//! opens the confirm link and posts it. The mail also carries a stop link.
//! Only a digest of each link is kept. The row keeps the source and, once
//! confirmed, the time. Nothing is paid and no notice beyond that mail is stored.

use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::ids;
use xlarge_platform::outgoing::{self, Outgoing};

use crate::draw;

const MOST: usize = 200;

const ROW_FIELDS: &str = "record::id(id) AS id, email, status, source";

/// What asking, confirming or stopping returns. The address is not on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    pub id: String,
    pub status: String,
    pub source: String,
}

/// A new ask, an address that was already confirmed, or one that was mailed
/// within the day and is not mailed again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Pending(Consent),
    Already(Consent),
    /// Mailed within `ASK_AGAIN`: the mail already sent stands and no other
    /// goes, while pending and after a stop alike. The visitor is
    /// told the same as for a new ask.
    Waiting(Consent),
}

/// How long an address waits between two confirm mails, as SurrealDB writes
/// a duration: a stranger may type anybody's address, and must not be able
/// to mail it again and again.
pub const ASK_AGAIN: &str = "1d";

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Row {
    id: String,
    email: String,
    status: String,
    source: String,
}

impl From<Row> for Consent {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            status: row.status,
            source: row.source,
        }
    }
}

/// Ask for the newsletter. A confirmed address is not mailed again, and any
/// other is mailed once a day at most.
pub async fn subscribe(
    ctx: &Ctx,
    email: &str,
    source: &str,
    base: &str,
    language: &str,
) -> Result<Asked> {
    let email = email_of(email)?;
    let source = source_of(source)?;
    let base = base_of(base)?;
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    if let Some(row) = by_email(ctx, &email).await? {
        if row.status == "confirmed" {
            return Ok(Asked::Already(row.into()));
        }
        let (confirm, stop) = links();
        let id = row.id.clone();
        let Some(row) = write_again(ctx, &id, &source, &confirm.1, &stop.1).await? else {
            return Ok(Asked::Waiting(row.into()));
        };
        send(ctx, &row, &base, language, &confirm.0, &stop.0).await?;
        return Ok(Asked::Pending(row.into()));
    }
    let (confirm, stop) = links();
    let row = write_new(ctx, &email, &source, &confirm.1, &stop.1).await?;
    send(ctx, &row, &base, language, &confirm.0, &stop.0).await?;
    Ok(Asked::Pending(row.into()))
}

/// The confirm link, posted from the page it opens. A second post keeps the
/// first time. After a stop, the same link does not confirm again.
pub async fn confirm(ctx: &Ctx, token: &str) -> Result<Consent> {
    let Some(row) = by_kept(ctx, false, token).await? else {
        return Err(AppError::new("website.not_found"));
    };
    if row.status == "unsubscribed" {
        return Err(AppError::new("website.newsletter.closed"));
    }
    if row.status == "confirmed" {
        return Ok(row.into());
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('subscriber', $id) SET
                 status = 'confirmed', confirmed_at = time::now(), unsubscribed_at = NONE
             RETURN {ROW_FIELDS}"
        ))
        .bind(("id", row.id))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .map(Consent::from)
        .ok_or_else(|| AppError::new("website.not_found"))
}

/// The stop link, posted from the page it opens. The source and the confirm
/// time stay. A second post keeps the first stop time.
pub async fn stop(ctx: &Ctx, token: &str) -> Result<Consent> {
    let Some(row) = by_kept(ctx, true, token).await? else {
        return Err(AppError::new("website.not_found"));
    };
    if row.status == "unsubscribed" {
        return Ok(row.into());
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('subscriber', $id) SET
                 status = 'unsubscribed',
                 unsubscribed_at = IF unsubscribed_at IS NONE THEN time::now() ELSE unsubscribed_at END
             RETURN {ROW_FIELDS}"
        ))
        .bind(("id", row.id))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .map(Consent::from)
        .ok_or_else(|| AppError::new("website.not_found"))
}

fn links() -> ((String, String), (String, String)) {
    (identity::new_link_secret(), identity::new_link_secret())
}

async fn send(
    ctx: &Ctx,
    row: &Row,
    base: &str,
    language: &str,
    confirm: &str,
    stop: &str,
) -> Result<()> {
    let confirm_url = format!("{base}/newsletter/confirm?t={confirm}");
    let stop_url = format!("{base}/newsletter/stop?t={stop}");
    let body = format!(
        "{}\n{}",
        draw::word(language, "website.newsletter.confirm_line").replace("{link}", &confirm_url),
        draw::word(language, "website.newsletter.stop_line").replace("{link}", &stop_url),
    );
    outgoing::queue(
        ctx,
        Outgoing {
            kind: "newsletter".into(),
            about: format!("subscriber:{}:{}", row.id, ids::new_id()),
            address: row.email.clone(),
            subject: draw::word(language, "website.newsletter.subject"),
            body,
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(())
}

async fn by_email(ctx: &Ctx, email: &str) -> Result<Option<Row>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {ROW_FIELDS} FROM subscriber WHERE email_key = fn::fold_key($email) LIMIT 1"
        ))
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn by_kept(ctx: &Ctx, stop: bool, token: &str) -> Result<Option<Row>> {
    let token = token.trim();
    if token.is_empty() {
        return Ok(None);
    }
    let kept = identity::digest_of(token);
    let mut response = if stop {
        ctx.handle()
            .conn()
            .query(format!(
                "SELECT {ROW_FIELDS} FROM subscriber WHERE stop_kept = $kept ORDER BY id LIMIT 1"
            ))
            .bind(("kept", kept))
            .await
            .map_err(AppError::from)?
    } else {
        ctx.handle()
            .conn()
            .query(format!(
                "SELECT {ROW_FIELDS} FROM subscriber WHERE confirm_kept = $kept ORDER BY id LIMIT 1"
            ))
            .bind(("kept", kept))
            .await
            .map_err(AppError::from)?
    };
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn write_new(
    ctx: &Ctx,
    email: &str,
    source: &str,
    confirm_kept: &str,
    stop_kept: &str,
) -> Result<Row> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('subscriber', $id) SET
                 email = $email, status = 'pending', source = $source,
                 confirm_kept = $confirm_kept, stop_kept = $stop_kept
             RETURN {ROW_FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        .bind(("email", email.to_string()))
        .bind(("source", source.to_string()))
        .bind(("confirm_kept", confirm_kept.to_string()))
        .bind(("stop_kept", stop_kept.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::internal("website.not_created"))
}

/// A new ask on an address that was not mailed within `ASK_AGAIN`: new
/// links, and the time. `None` when it was: nothing changes. The time is
/// checked in the write itself, so two asks at once do not both mail.
async fn write_again(
    ctx: &Ctx,
    id: &str,
    source: &str,
    confirm_kept: &str,
    stop_kept: &str,
) -> Result<Option<Row>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('subscriber', $id) SET
                 status = 'pending', source = $source, requested_at = time::now(),
                 confirm_kept = $confirm_kept, stop_kept = $stop_kept
             WHERE requested_at <= time::now() - {ASK_AGAIN}
             RETURN {ROW_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("source", source.to_string()))
        .bind(("confirm_kept", confirm_kept.to_string()))
        .bind(("stop_kept", stop_kept.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

fn email_of(raw: &str) -> Result<String> {
    let email = raw.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(AppError::new("field.not_an_email").on_field("email"));
    };
    let refused = local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || email.chars().count() > MOST
        || email.chars().any(char::is_whitespace)
        || email.contains('<')
        || email.contains('>');
    if refused {
        return Err(AppError::new("field.not_an_email").on_field("email"));
    }
    Ok(email.to_string())
}

fn source_of(raw: &str) -> Result<String> {
    let source = raw.trim();
    if source.is_empty() {
        return Err(AppError::new("website.blank").on_field("source"));
    }
    if source.chars().count() > MOST {
        return Err(AppError::new("website.too_long").on_field("source"));
    }
    Ok(source.to_string())
}

fn base_of(raw: &str) -> Result<String> {
    let base = raw.trim().trim_end_matches('/');
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"));
    let Some(rest) = rest else {
        return Err(AppError::new("website.newsletter.bad_base").on_field("base"));
    };
    let refused = rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.chars().any(char::is_whitespace);
    if refused {
        return Err(AppError::new("website.newsletter.bad_base").on_field("base"));
    }
    Ok(base.to_string())
}
