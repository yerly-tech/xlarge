//! The inbound door (spec 175, task 2).
//!
//! Meta calls this server. A verification GET answers the challenge only when
//! `hub.mode` is `subscribe` and the verify token matches one of the open
//! companies' sealed tokens, in constant time. A POST is signed with
//! HMAC-SHA256 over the raw bytes, using an open company's sealed App Secret,
//! and the hex after `sha256=` is compared in constant time before any JSON
//! is read; each change is routed to the company whose phone number id
//! matches. A bad signature, a switched-off channel or no connection keeps
//! nothing and is refused. A kept call, a call already kept, and a call for
//! some other phone number id answer 200.
//!
//! The write goes through `crm.receive_whatsapp`. The chain is told that a
//! message arrived, never what it said: the number, the user id, the profile
//! name and the text are personal (spec 030).

mod keep;
mod place;
mod wire;
mod write;

pub use keep::{Kept, keep};

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::Registry;

use crate::whatsapp;
use wire::{Envelope, accept};

/// A POST larger than this is refused before it is parsed. The guard's own
/// ceiling for an action body is higher; this door is not an action body.
const MOST_BODY: usize = 1024 * 1024;
/// A challenge longer than this, or one that is not printable, is not reflected.
const MOST_CHALLENGE: usize = 1024;

/// What the door answers. `plain` is the verification challenge, as text.
#[derive(Debug)]
#[must_use]
pub struct DoorAnswer {
    pub status: u16,
    pub body: String,
    pub plain: bool,
}

fn refused(status: u16) -> DoorAnswer {
    DoorAnswer {
        status,
        body: String::new(),
        plain: false,
    }
}

fn kept_answer() -> DoorAnswer {
    DoorAnswer {
        status: 200,
        body: String::new(),
        plain: false,
    }
}

/// The verification GET. Anything other than a matching subscribe is refused
/// and keeps nothing. The challenge is answered as text, and not stored.
pub async fn verify(
    handle: &Handle,
    mode: Option<&str>,
    token: Option<&str>,
    challenge: Option<&str>,
) -> Result<DoorAnswer> {
    let connections = whatsapp::connections(handle).await?;
    if connections.is_empty() {
        return Ok(refused(404));
    }
    // Hash both sides so a short token is not a faster compare, and check
    // every open channel without short-circuiting.
    let given = token.unwrap_or("");
    let mut token_ok = false;
    for connection in &connections {
        token_ok |= tokens_match(&connection.verify_token, given);
    }
    let mode_ok = mode == Some("subscribe");
    let challenge = challenge.unwrap_or("");
    if mode_ok && token_ok && printable_challenge(challenge) {
        return Ok(DoorAnswer {
            status: 200,
            body: challenge.to_string(),
            plain: true,
        });
    }
    tracing::debug!(reason = "verify", "whatsapp.refused");
    Ok(refused(403))
}

/// The webhook POST. The signature is checked over `raw` before the bytes
/// are parsed. `signature` is the `X-Hub-Signature-256` header.
pub async fn post(
    ctx: &Ctx,
    registry: &Registry,
    raw: &[u8],
    signature: Option<&str>,
) -> Result<DoorAnswer> {
    if raw.len() > MOST_BODY {
        tracing::debug!(reason = "size", "whatsapp.refused");
        return Ok(refused(413));
    }
    let connections = whatsapp::connections(ctx.handle()).await?;
    if connections.is_empty() {
        tracing::debug!(reason = "closed", "whatsapp.refused");
        return Ok(refused(404));
    }
    let mut signed = Vec::new();
    for connection in connections {
        if signature_matches(&connection.app_secret, raw, signature) {
            signed.push(connection);
        }
    }
    if signed.is_empty() {
        tracing::debug!(reason = "signature", "whatsapp.refused");
        return Ok(refused(403));
    }
    let parsed: Envelope = match serde_json::from_slice(raw) {
        Ok(parsed) => parsed,
        Err(_) => {
            tracing::debug!(reason = "json", "whatsapp.refused");
            return Ok(refused(403));
        }
    };
    let mut deliveries = Vec::new();
    for connection in &signed {
        let mut asked = accept(&connection.phone_number_id, &parsed);
        if asked.messages.is_empty() && asked.statuses.is_empty() {
            continue;
        }
        // Two open companies sharing both the App Secret and the phone number
        // id cannot be told apart: keep nothing rather than deliver twice.
        let owners = signed
            .iter()
            .filter(|other| other.phone_number_id == connection.phone_number_id)
            .count();
        if owners > 1 {
            tracing::debug!(reason = "ambiguous", "whatsapp.not_kept");
            return Ok(refused(503));
        }
        asked.company = Some(connection.company.clone());
        deliveries.push(asked);
    }
    for asked in deliveries {
        match registry
            .call(
                ctx,
                "crm.receive_whatsapp",
                serde_json::to_value(&asked)
                    .map_err(|_| AppError::internal("crm.whatsapp_unreadable"))?,
            )
            .await
        {
            Ok(_) => {}
            Err(err) if err.code == "action.not_allowed" => {
                tracing::debug!(code = err.code.as_str(), "whatsapp.refused");
                return Ok(refused(403));
            }
            Err(err) => {
                // A genuine message that could not be kept, so Meta retries.
                tracing::debug!(code = err.code.as_str(), "whatsapp.not_kept");
                return Ok(refused(503));
            }
        }
    }
    Ok(kept_answer())
}

fn tokens_match(kept: &str, given: &str) -> bool {
    let left = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, kept.as_bytes());
    let right = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, given.as_bytes());
    aws_lc_rs::constant_time::verify_slices_are_equal(left.as_ref(), right.as_ref()).is_ok()
}

/// HMAC-SHA256 over the raw bytes. The MAC is computed even when the header
/// is missing or the hex is not a tag, so those paths are not shorter.
fn signature_matches(secret: &str, raw: &[u8], header: Option<&str>) -> bool {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    let tag = header
        .and_then(|value| value.strip_prefix("sha256="))
        .and_then(|hex_part| hex::decode(hex_part).ok())
        .unwrap_or_default();
    aws_lc_rs::hmac::verify(&key, raw, &tag).is_ok()
}

fn printable_challenge(value: &str) -> bool {
    let count = value.chars().count();
    (1..=MOST_CHALLENGE).contains(&count) && value.chars().all(|c| (' '..='~').contains(&c))
}
