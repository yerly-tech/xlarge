use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::jwk::Jwk;
use serde::Deserialize;

use crate::egress::Egress;

use super::*;

struct Kept {
    keys: Vec<Jwk>,
    /// When the keys were last fetched, or never.
    fetched_at: Option<DateTime<Utc>>,
    /// When the provider was last asked, answered or not.
    asked_at: DateTime<Utc>,
}

/// The most addresses kept at once: one per provider in use on this
/// server, so this is far more than will be, and a bound all the same.
const MOST_KEPT: usize = 1000;

static KEPT: OnceLock<Mutex<HashMap<String, Kept>>> = OnceLock::new();

fn kept() -> std::sync::MutexGuard<'static, HashMap<String, Kept>> {
    KEPT.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The key a token names, by its id.
pub(super) async fn find(
    egress: &Egress,
    uri: &str,
    kid: &str,
    now: DateTime<Utc>,
) -> std::result::Result<Jwk, Refused> {
    let (known, fresh) = {
        let kept = kept();
        match kept.get(uri) {
            Some(entry) => (
                entry
                    .keys
                    .iter()
                    .any(|key| key.common.key_id.as_deref() == Some(kid)),
                entry
                    .fetched_at
                    .is_some_and(|at| now - at < Duration::minutes(KEYS_FRESH_MINUTES)),
            ),
            None => (false, false),
        }
    };
    if !(known && fresh) && claim_a_turn(uri, now) {
        match fetch(egress, uri).await {
            Ok(keys) => {
                let mut kept = kept();
                if let Some(entry) = kept.get_mut(uri) {
                    entry.keys = keys;
                    entry.fetched_at = Some(now);
                }
            }
            Err(check) => tracing::warn!(check, "a provider's keys could not be fetched"),
        }
    }
    let kept = kept();
    let entry = kept.get(uri).ok_or_else(|| refused("keys"))?;
    let Some(fetched_at) = entry.fetched_at else {
        return Err(refused("keys"));
    };
    if now - fetched_at > Duration::hours(KEYS_OUTLIVE_HOURS) {
        return Err(refused("keys_too_old"));
    }
    entry
        .keys
        .iter()
        .find(|key| key.common.key_id.as_deref() == Some(kid))
        .cloned()
        .ok_or_else(|| refused("unknown_key"))
}

/// Whether this request may ask the provider now, said and noted in one
/// step so that two at once do not both ask.
fn claim_a_turn(uri: &str, now: DateTime<Utc>) -> bool {
    let mut kept = kept();
    if let Some(entry) = kept.get_mut(uri) {
        if now - entry.asked_at < Duration::minutes(ASK_EVERY_MINUTES) {
            return false;
        }
        entry.asked_at = now;
        return true;
    }
    if kept.len() >= MOST_KEPT {
        // The longest unasked goes first.
        if let Some(oldest) = kept
            .iter()
            .min_by_key(|(_, entry)| entry.asked_at)
            .map(|(uri, _)| uri.clone())
        {
            kept.remove(&oldest);
        }
    }
    kept.insert(
        uri.to_string(),
        Kept {
            keys: Vec::new(),
            fetched_at: None,
            asked_at: now,
        },
    );
    true
}

/// The keys at the address, through the egress check. One that cannot be
/// read — a type this server does not take — is left out rather than
/// losing the others.
async fn fetch(egress: &Egress, uri: &str) -> std::result::Result<Vec<Jwk>, &'static str> {
    let answer = egress
        .call(
            "GET",
            uri,
            vec![("accept".into(), "application/json".into())],
            Vec::new(),
        )
        .await
        .map_err(|_| "keys_unreachable")?;
    if answer.status != 200 {
        return Err("keys_not_served");
    }
    #[derive(Deserialize)]
    struct Set {
        keys: Vec<serde_json::Value>,
    }
    let set: Set = serde_json::from_slice(&answer.body).map_err(|_| "keys_unreadable")?;
    Ok(set
        .keys
        .into_iter()
        .filter_map(|key| serde_json::from_value::<Jwk>(key).ok())
        .collect())
}

/// Forget every provider's keys: for a test that starts from nothing.
pub fn forget() {
    kept().clear();
}
