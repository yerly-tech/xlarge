//! A workspace's signing certificates (spec 178).
//!
//! PEM only. No crate already in Cargo.lock reads PKCS#12, so a `.p12` is
//! refused and the owner is told to bring PEM. The private key is sealed
//! under this server's key, in a row no takeout carries. The row a person
//! can read shows the subject, the issuer and the two dates. Storing one
//! leaves a to-do for the owner, due thirty days before the certificate
//! expires.

use base64::Engine;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::clock::LocalDay;
use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::page::{Listing, Page};
use crate::registry::{ActionDef, ActionKind};

/// Who may store one: the owner, and nobody the workspace can hand this to.
const STORE: &str = "tenant.admin";
/// Who may see the subject, the issuer and the dates.
const READ: &str = "certificate.read";

/// How many days before the certificate expires the reminder is due.
const REMIND_DAYS: i64 = 30;
/// A PEM a person can paste. A certificate and a key are a few kilobytes.
const PEM_LIMIT: usize = 100_000;
/// PKCS#12's object identifier, `1.2.840.113549.1.12`.
const PKCS12_OID: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c];

/// What storing sends: an optional name, and the PEM of the certificate and
/// its private key.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Store {
    #[serde(default)]
    pub label: Option<String>,
    pub pem: String,
}

/// One certificate, as a list shows it. Never the private key.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    pub id: String,
    pub label: String,
    pub subject: String,
    pub issuer: String,
    pub not_before: DateTime<Utc>,
    pub not_after: DateTime<Utc>,
}

struct Parsed {
    subject: String,
    issuer: String,
    not_before: DateTime<Utc>,
    not_after: DateTime<Utc>,
    key_pem: String,
}

struct Block {
    label: String,
    der: Vec<u8>,
    text: String,
}

struct Der<'a> {
    bytes: &'a [u8],
    at: usize,
}

fn may(ctx: &Ctx, permission: &str, code: &str) -> Result<()> {
    if crate::permission::allows(ctx.role(), permission) {
        Ok(())
    } else {
        Err(AppError::forbidden(code))
    }
}

fn pem_only() -> AppError {
    AppError::new("certificate.pem_only").on_field("pem")
}

fn unreadable() -> AppError {
    AppError::new("certificate.unreadable").on_field("pem")
}

/// Store a PEM certificate and its private key. The key is sealed. A to-do
/// for the owner is due thirty days before the certificate expires.
pub async fn store(ctx: &Ctx, input: Store) -> Result<Certificate> {
    may(ctx, STORE, "certificate.not_owner")?;
    let parsed = read_pem(&input.pem)?;
    let label = label_of(input.label, &parsed.subject, ctx.language())?;
    let key = crate::second_step::key().ok_or_else(|| AppError::new("certificate.no_key"))?;
    let sealed = key.seal(parsed.key_pem.as_bytes())?;
    let id = crate::ids::new_id();
    let who = ctx.actor().to_string();
    ctx.handle()
        .guarded(
            "CREATE type::record('signing_certificate', $id) SET
                 label = $label, subject = $subject, issuer = $issuer,
                 not_before = <datetime> $before, not_after = <datetime> $after,
                 stored_by = type::record('app_user', $who), stored_at = time::now();
             CREATE type::record('signing_certificate_secret', $id) SET
                 sealed = $sealed, key_id = $key_id, stored_at = time::now();",
        )
        .bind("id", id.clone())
        .bind("label", label.clone())
        .bind("subject", parsed.subject.clone())
        .bind("issuer", parsed.issuer.clone())
        .bind("before", parsed.not_before)
        .bind("after", parsed.not_after)
        .bind("who", who.clone())
        .bind("sealed", sealed)
        .bind("key_id", key.id().to_string())
        .run()
        .await?;
    let expiry = expiry_day(parsed.not_after, ctx.timezone());
    let due = reminder_day(parsed.not_after, ctx.timezone())?;
    let summary = crate::i18n::say(
        ctx.language(),
        "certificate.activity.remind",
        &[("label", label.as_str()), ("day", expiry.as_str())],
    );
    if let Err(err) = crate::activities::schedule(
        ctx,
        crate::activities::Schedule {
            type_code: "todo".into(),
            summary,
            note: None,
            due_on: Some(due),
            assignee: Some(who),
            record_table: Some("signing_certificate".into()),
            record_id: Some(id.clone()),
        },
    )
    .await
    {
        let _ = ctx
            .handle()
            .guarded(
                "DELETE type::record('signing_certificate', $id);
                 DELETE type::record('signing_certificate_secret', $id);",
            )
            .bind("id", id)
            .run()
            .await;
        return Err(err);
    }
    Ok(Certificate {
        id,
        label,
        subject: parsed.subject,
        issuer: parsed.issuer,
        not_before: parsed.not_before,
        not_after: parsed.not_after,
    })
}

/// The certificates this workspace keeps, soonest expiry first. Never a key.
pub async fn list(ctx: &Ctx, page: &Page) -> Result<Listing<Certificate>> {
    may(ctx, READ, "certificate.not_allowed")?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, label, subject, issuer, not_before, not_after
             FROM signing_certificate
             ORDER BY not_after, id
             LIMIT 200",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Certificate> = response.take(0).map_err(AppError::from)?;
    Ok(Listing::of_all(rows, page))
}

fn label_of(raw: Option<String>, subject: &str, language: &str) -> Result<String> {
    let typed = raw.and_then(|text| {
        let text = text.trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    });
    let label = typed.unwrap_or_else(|| {
        common_name(subject)
            .unwrap_or_else(|| crate::i18n::say(language, "certificate.default_label", &[]))
    });
    if label.is_empty() || label.chars().count() > 80 || label.chars().any(|ch| ch.is_control()) {
        return Err(AppError::new("certificate.label").on_field("label"));
    }
    Ok(label)
}

fn common_name(subject: &str) -> Option<String> {
    subject.split(", ").find_map(|part| {
        part.strip_prefix("CN=")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    })
}

/// The day the certificate expires where the workspace is, the way
/// `Ctx::today` counts days. Not UTC: a certificate ending at 00:30 UTC on
/// 1 January ends on 31 December in New York.
fn expiry_day(at: DateTime<Utc>, timezone: &str) -> String {
    LocalDay::of(at, timezone)
        .date
        .format("%Y-%m-%d")
        .to_string()
}

fn reminder_day(at: DateTime<Utc>, timezone: &str) -> Result<String> {
    LocalDay::of(at, timezone)
        .date
        .checked_sub_signed(TimeDelta::days(REMIND_DAYS))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(unreadable)
}

fn read_pem(text: &str) -> Result<Parsed> {
    if text.chars().count() > PEM_LIMIT {
        return Err(AppError::new("certificate.too_large").on_field("pem"));
    }
    if pkcs12(text) {
        return Err(pem_only());
    }
    let blocks = pem_blocks(text);
    if blocks.iter().any(|block| pkcs12_label(&block.label)) {
        return Err(pem_only());
    }
    let cert = blocks
        .iter()
        .find(|block| {
            let label = block.label.to_ascii_uppercase();
            label == "CERTIFICATE" || label == "X509 CERTIFICATE"
        })
        .ok_or_else(unreadable)?;
    let key = blocks
        .iter()
        .find(|block| is_private_key(&block.label))
        .ok_or_else(unreadable)?;
    if !der_is_sequence(&key.der) {
        return Err(unreadable());
    }
    let parsed = parse_cert(&cert.der).ok_or_else(unreadable)?;
    if parsed.subject.chars().count() > 500 || parsed.issuer.chars().count() > 500 {
        return Err(unreadable());
    }
    Ok(Parsed {
        subject: parsed.subject,
        issuer: parsed.issuer,
        not_before: parsed.not_before,
        not_after: parsed.not_after,
        key_pem: key.text.clone(),
    })
}

fn pkcs12(text: &str) -> bool {
    if pkcs12_armored(text) {
        return true;
    }
    if text.to_ascii_uppercase().contains("BEGIN ") {
        return false;
    }
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact.is_empty() {
        return false;
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&compact) else {
        return false;
    };
    pkcs12_der(&bytes)
}

fn pkcs12_armored(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    upper.contains("BEGIN PKCS12") || upper.contains("BEGIN PKCS#12") || upper.contains("BEGIN PFX")
}

fn pkcs12_label(label: &str) -> bool {
    let label = label.to_ascii_uppercase();
    label.contains("PKCS12") || label.contains("PKCS#12") || label == "PFX"
}

fn pkcs12_der(bytes: &[u8]) -> bool {
    bytes.first() == Some(&0x30)
        && bytes
            .windows(PKCS12_OID.len())
            .any(|window| window == PKCS12_OID)
}

fn is_private_key(label: &str) -> bool {
    matches!(
        label.to_ascii_uppercase().as_str(),
        "PRIVATE KEY" | "RSA PRIVATE KEY" | "EC PRIVATE KEY"
    )
}

fn der_is_sequence(bytes: &[u8]) -> bool {
    Der::new(bytes).sequence().is_some()
}

fn pem_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut label: Option<String> = None;
    let mut start = 0usize;
    let mut body = String::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(name) = trimmed
            .strip_prefix("-----BEGIN ")
            .and_then(|rest| rest.strip_suffix("-----"))
        {
            label = Some(name.to_string());
            start = offset;
            body.clear();
        } else if trimmed.starts_with("-----END ") && trimmed.ends_with("-----") {
            if let Some(name) = label.take() {
                let end = offset + line.len();
                if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(&body) {
                    blocks.push(Block {
                        label: name,
                        der,
                        text: text[start..end].to_string(),
                    });
                }
                body.clear();
            }
        } else if label.is_some() {
            body.push_str(trimmed);
        }
        offset += line.len();
    }
    blocks
}

struct Names {
    subject: String,
    issuer: String,
    not_before: DateTime<Utc>,
    not_after: DateTime<Utc>,
}

fn parse_cert(der: &[u8]) -> Option<Names> {
    let mut cert = Der::new(der).sequence()?;
    let mut tbs = cert.sequence()?;
    if tbs.rest().first() == Some(&0xa0) {
        let _ = tbs.tlv()?;
    }
    let (tag, _) = tbs.tlv()?;
    if tag != 0x02 {
        return None;
    }
    let _ = tbs.sequence()?;
    let issuer = read_name(&mut tbs)?;
    let (not_before, not_after) = read_validity(&mut tbs)?;
    let subject = read_name(&mut tbs)?;
    if not_after <= not_before {
        return None;
    }
    Some(Names {
        subject,
        issuer,
        not_before,
        not_after,
    })
}

fn read_name(der: &mut Der<'_>) -> Option<String> {
    let mut seq = der.sequence()?;
    let mut parts = Vec::new();
    while !seq.rest().is_empty() {
        let (tag, mut set) = seq.tlv()?;
        if tag != 0x31 {
            return None;
        }
        while !set.rest().is_empty() {
            let mut atv = set.sequence()?;
            let (oid_tag, oid) = atv.tlv()?;
            if oid_tag != 0x06 {
                return None;
            }
            let (value_tag, value) = atv.tlv()?;
            let text = string_of(value_tag, value.bytes)?;
            let name = oid_name(oid.bytes)?;
            parts.push(format!("{name}={text}"));
        }
    }
    Some(parts.join(", "))
}

fn read_validity(der: &mut Der<'_>) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let mut seq = der.sequence()?;
    let before = read_time(&mut seq)?;
    let after = read_time(&mut seq)?;
    Some((before, after))
}

fn read_time(der: &mut Der<'_>) -> Option<DateTime<Utc>> {
    let (tag, body) = der.tlv()?;
    let text = std::str::from_utf8(body.bytes).ok()?;
    match tag {
        0x17 => utc_time(text),
        0x18 => general_time(text),
        _ => None,
    }
}

fn utc_time(text: &str) -> Option<DateTime<Utc>> {
    dated(text, true)
}

fn general_time(text: &str) -> Option<DateTime<Utc>> {
    dated(text, false)
}

fn dated(text: &str, utc_time: bool) -> Option<DateTime<Utc>> {
    let (body, offset_minutes) = split_zone(text)?;
    let (year, rest) = if utc_time {
        if body.len() < 10 {
            return None;
        }
        let yy: i32 = body[..2].parse().ok()?;
        let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
        (year, &body[2..])
    } else {
        if body.len() < 12 {
            return None;
        }
        let year: i32 = body[..4].parse().ok()?;
        (year, &body[4..])
    };
    if rest.len() != 8 && rest.len() != 10 {
        return None;
    }
    let month: u32 = rest[0..2].parse().ok()?;
    let day: u32 = rest[2..4].parse().ok()?;
    let hour: u32 = rest[4..6].parse().ok()?;
    let minute: u32 = rest[6..8].parse().ok()?;
    let second: u32 = if rest.len() == 10 {
        rest[8..10].parse().ok()?
    } else {
        0
    };
    let naive = NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, second)?;
    let at = DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc);
    if offset_minutes == 0 {
        Some(at)
    } else {
        at.checked_sub_signed(TimeDelta::minutes(i64::from(offset_minutes)))
    }
}

fn split_zone(text: &str) -> Option<(&str, i32)> {
    if let Some(body) = text.strip_suffix('Z') {
        return Some((body, 0));
    }
    let (body, sign, rest) = if let Some(at) = text.find('+') {
        (&text[..at], 1, &text[at + 1..])
    } else {
        let at = text.rfind('-')?;
        (&text[..at], -1, &text[at + 1..])
    };
    if rest.len() != 4 {
        return None;
    }
    let hours: i32 = rest[..2].parse().ok()?;
    let minutes: i32 = rest[2..].parse().ok()?;
    Some((body, sign * (hours * 60 + minutes)))
}

fn string_of(tag: u8, bytes: &[u8]) -> Option<String> {
    match tag {
        0x0c | 0x13 | 0x14 | 0x16 => String::from_utf8(bytes.to_vec()).ok(),
        0x1e => {
            let (pairs, rest) = bytes.as_chunks::<2>();
            if !rest.is_empty() {
                return None;
            }
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

fn oid_name(bytes: &[u8]) -> Option<String> {
    let dotted = oid_dotted(bytes)?;
    Some(
        match dotted.as_str() {
            "2.5.4.3" => "CN",
            "2.5.4.6" => "C",
            "2.5.4.7" => "L",
            "2.5.4.8" => "ST",
            "2.5.4.10" => "O",
            "2.5.4.11" => "OU",
            "1.2.840.113549.1.9.1" => "emailAddress",
            _ => return Some(dotted),
        }
        .to_string(),
    )
}

fn oid_dotted(bytes: &[u8]) -> Option<String> {
    let first = *bytes.first()?;
    let mut parts = vec![(first / 40).to_string(), (first % 40).to_string()];
    let mut at = 1;
    while at < bytes.len() {
        let mut value: u128 = 0;
        loop {
            let byte = *bytes.get(at)?;
            at += 1;
            if value > (u128::MAX >> 7) {
                return None;
            }
            value = (value << 7) | u128::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
        parts.push(value.to_string());
    }
    Some(parts.join("."))
}

impl<'a> Der<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at..]
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        if end > self.bytes.len() {
            return None;
        }
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Some(slice)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|slice| slice[0])
    }

    fn len(&mut self) -> Option<usize> {
        let first = self.byte()?;
        if first < 0x80 {
            return Some(usize::from(first));
        }
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 3 {
            return None;
        }
        let raw = self.take(count)?;
        let mut value = 0usize;
        for byte in raw {
            value = value << 8 | usize::from(*byte);
        }
        Some(value)
    }

    fn tlv(&mut self) -> Option<(u8, Der<'a>)> {
        let tag = self.byte()?;
        let len = self.len()?;
        let body = self.take(len)?;
        Some((tag, Der::new(body)))
    }

    fn sequence(&mut self) -> Option<Der<'a>> {
        let (tag, body) = self.tlv()?;
        if tag == 0x30 { Some(body) } else { None }
    }
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The actions a workspace can call.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "certificate.store",
            permission: STORE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Store a PEM signing certificate; the private key is sealed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Store = crate::wire::read(input)?;
                    out(&store(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "certificate.shown",
            permission: READ,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Signing certificates: subject, issuer and expiry, never the key",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = crate::wire::read(input)?;
                    crate::page::answer(list(&ctx, &page).await?).await
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().expect("a written instant")
    }

    #[test]
    fn expiry_and_reminder_follow_the_workspace_zone() {
        let not_after = at("2027-01-01T00:30:00Z");
        assert_eq!(expiry_day(not_after, "America/New_York"), "2026-12-31");
        assert_eq!(
            reminder_day(not_after, "America/New_York").unwrap(),
            "2026-12-01"
        );
        assert_eq!(expiry_day(not_after, "UTC"), "2027-01-01");
        assert_eq!(reminder_day(not_after, "UTC").unwrap(), "2026-12-02");
    }

    /// East of UTC the local day starts before UTC's: in Berlin the last
    /// second before midnight and midnight itself, on the night before the
    /// clocks go forward, land on different days.
    #[test]
    fn local_midnight_east_of_utc_moves_both_days() {
        let before = at("2026-03-28T22:59:59Z");
        assert_eq!(expiry_day(before, "Europe/Berlin"), "2026-03-28");
        assert_eq!(reminder_day(before, "Europe/Berlin").unwrap(), "2026-02-26");
        let midnight = at("2026-03-28T23:00:00Z");
        assert_eq!(expiry_day(midnight, "Europe/Berlin"), "2026-03-29");
        assert_eq!(
            reminder_day(midnight, "Europe/Berlin").unwrap(),
            "2026-02-27"
        );
    }

    /// The reminder counts back calendar days from the local expiry day.
    /// Counting back 720 hours from the instant first would cross the
    /// autumn change in New York and land on the wrong day.
    #[test]
    fn the_reminder_counts_calendar_days_across_the_autumn_change() {
        let not_after = at("2026-11-02T04:30:00Z");
        assert_eq!(expiry_day(not_after, "America/New_York"), "2026-11-01");
        assert_eq!(
            reminder_day(not_after, "America/New_York").unwrap(),
            "2026-10-02"
        );
    }
}
