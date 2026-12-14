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

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::registry::Registry;

use crate::pipeline;
use crate::whatsapp;

/// A POST larger than this is refused before it is parsed. The guard's own
/// ceiling for an action body is higher; this door is not an action body.
const MOST_BODY: usize = 1024 * 1024;
/// A challenge longer than this, or one that is not printable, is not reflected.
const MOST_CHALLENGE: usize = 1024;
const MOST_TEXT: usize = 2000;
const MOST_NAME: usize = 200;
const MOST_USER: usize = 128;
const MOST_META: usize = 200;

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

/// What one kept call did. `lead` is the first lead this call touched, so
/// the chain can point at it. The words are not in here.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub kept: i64,
    pub already: i64,
    pub lead: Option<String>,
}

/// The registry write. Only the machine's own door may call it: a person
/// holding `crm.write` must not forge an inbound message.
pub async fn keep(ctx: &Ctx, input: serde_json::Value) -> Result<Kept> {
    if !ctx.principal().is_system() {
        return Err(AppError::forbidden("action.not_allowed"));
    }
    let asked: Asked =
        serde_json::from_value(input).map_err(|_| AppError::new("action.bad_input"))?;
    let company = asked.company.clone().unwrap_or_else(|| {
        ctx.handle()
            .company_scope()
            .current
            .unwrap_or_else(|| "the".to_string())
    });
    company::write_company(ctx.handle(), Some(&company))?;
    let mut kept = 0i64;
    let mut already = 0i64;
    let mut lead = None;
    for mut message in asked.messages {
        if message.kind == "other" {
            message.body = None;
        }
        if !acceptable(&message) {
            continue;
        }
        match keep_message(ctx.handle(), &company, &message).await? {
            Outcome::Kept { lead: id } => {
                kept += 1;
                if lead.is_none() {
                    lead = Some(id);
                }
            }
            Outcome::Already { lead: id } => {
                already += 1;
                if lead.is_none() {
                    lead = id;
                }
            }
        }
    }
    for status in asked.statuses {
        if keep_status(ctx.handle(), &company, &status).await? {
            kept += 1;
        }
    }
    Ok(Kept {
        kept,
        already,
        lead,
    })
}

enum Outcome {
    Kept { lead: String },
    Already { lead: Option<String> },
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

#[derive(Debug, Deserialize)]
struct Envelope {
    #[serde(default)]
    entry: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    #[serde(default)]
    changes: Vec<Change>,
}

#[derive(Debug, Deserialize)]
struct Change {
    value: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Value {
    metadata: Option<Metadata>,
    #[serde(default)]
    contacts: Vec<Contact>,
    #[serde(default)]
    messages: Vec<RawMessage>,
    #[serde(default)]
    statuses: Vec<RawStatus>,
}

#[derive(Debug, Deserialize)]
struct Metadata {
    phone_number_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Contact {
    profile: Option<Profile>,
    wa_id: Option<String>,
    user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Profile {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawMessage {
    from: Option<String>,
    from_user_id: Option<String>,
    id: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<TextBody>,
}

#[derive(Debug, Deserialize)]
struct TextBody {
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawStatus {
    id: Option<String>,
    status: Option<String>,
    timestamp: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    #[serde(default)]
    company: Option<String>,
    messages: Vec<Incoming>,
    statuses: Vec<IncomingStatus>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incoming {
    meta_id: String,
    #[serde(default)]
    user_id: Option<String>,
    #[serde(default)]
    phone: Option<String>,
    #[serde(default)]
    profile_name: Option<String>,
    kind: String,
    #[serde(default)]
    body: Option<String>,
    arrived: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncomingStatus {
    reply: String,
    state: String,
    at: String,
}

/// Changes for another phone number id are ignored. A message with neither a
/// user id nor a number is ignored: no anonymous lead. Other kinds keep a
/// marker and no content.
fn accept(phone_number_id: &str, envelope: &Envelope) -> Asked {
    let mut messages = Vec::new();
    let mut statuses = Vec::new();
    for entry in &envelope.entry {
        for change in &entry.changes {
            let Some(value) = change.value.as_ref() else {
                continue;
            };
            if value
                .metadata
                .as_ref()
                .and_then(|meta| meta.phone_number_id.as_deref())
                != Some(phone_number_id)
            {
                continue;
            }
            for message in &value.messages {
                let Some(meta_id) = tidy_id(message.id.as_deref()) else {
                    continue;
                };
                let user_id = tidy_user(message.from_user_id.as_deref()).or_else(|| {
                    value
                        .contacts
                        .iter()
                        .find_map(|contact| tidy_user(contact.user_id.as_deref()))
                });
                let phone = message
                    .from
                    .as_deref()
                    .and_then(xlarge_module_partners::published::digits)
                    .or_else(|| {
                        value.contacts.iter().find_map(|contact| {
                            contact
                                .wa_id
                                .as_deref()
                                .and_then(xlarge_module_partners::published::digits)
                        })
                    });
                if user_id.is_none() && phone.is_none() {
                    continue;
                }
                let kind = if message.kind.as_deref() == Some("text") {
                    "text"
                } else {
                    "other"
                };
                let body = if kind == "text" {
                    tidy_body(message.text.as_ref().and_then(|text| text.body.as_deref()))
                } else {
                    None
                };
                messages.push(Incoming {
                    meta_id,
                    profile_name: profile_name(&value.contacts, &user_id, &phone),
                    user_id,
                    phone,
                    kind: kind.to_string(),
                    body,
                    arrived: arrived(message.timestamp.as_deref()),
                });
            }
            for status in &value.statuses {
                let Some(reply) = tidy_id(status.id.as_deref()) else {
                    continue;
                };
                let Some(state) = state_of(status.status.as_deref()) else {
                    continue;
                };
                statuses.push(IncomingStatus {
                    reply,
                    state: state.to_string(),
                    at: arrived(status.timestamp.as_deref()),
                });
            }
        }
    }
    Asked {
        company: None,
        messages,
        statuses,
    }
}

fn profile_name(
    contacts: &[Contact],
    user_id: &Option<String>,
    phone: &Option<String>,
) -> Option<String> {
    let matched = contacts.iter().find(|contact| {
        let same_user = user_id.is_some() && tidy_user(contact.user_id.as_deref()) == *user_id;
        let same_phone = phone.is_some()
            && contact
                .wa_id
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                == *phone;
        same_user || same_phone
    });
    matched
        .or_else(|| contacts.first())
        .and_then(|contact| contact.profile.as_ref())
        .and_then(|profile| tidy_name(profile.name.as_deref()))
}

fn tidy_user(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.chars().count() > MOST_USER {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(text.to_string())
}

fn tidy_id(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.chars().count() > MOST_META {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(text.to_string())
}

fn tidy_name(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MOST_NAME).collect())
}

/// The words, cut at 2,000 characters so a genuine message is not refused
/// for its length. Not trimmed: the words are the message.
fn tidy_body(raw: Option<&str>) -> Option<String> {
    let text = raw?;
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MOST_TEXT).collect())
}

fn state_of(raw: Option<&str>) -> Option<&'static str> {
    match raw? {
        "sent" => Some("sent"),
        "delivered" => Some("delivered"),
        "read" => Some("read"),
        "failed" => Some("failed"),
        _ => None,
    }
}

fn arrived(stamp: Option<&str>) -> String {
    let when = stamp
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|secs| *secs >= 0)
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0));
    when.unwrap_or_else(chrono::Utc::now).to_rfc3339()
}

fn acceptable(message: &Incoming) -> bool {
    tidy_id(Some(&message.meta_id)).is_some()
        && (message.kind == "text" || message.kind == "other")
        && (message.user_id.is_some() || message.phone.is_some())
}

fn acceptable_status(status: &IncomingStatus) -> bool {
    tidy_id(Some(&status.reply)).is_some() && state_of(Some(&status.state)).is_some()
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ThreadRow {
    id: String,
    user_id: Option<String>,
    phone: Option<String>,
    profile_name: Option<String>,
    lead: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LeadBits {
    phone: Option<String>,
    contact: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct IdPhone {
    id: String,
    phone: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DealHit {
    id: String,
    phone: Option<String>,
    lead: Option<String>,
    partner: String,
}

struct Place {
    thread: Option<String>,
    lead: Option<String>,
    create_lead: bool,
    partner: Option<String>,
    deal: Option<String>,
    tell: bool,
    fill_phone: bool,
    fill_user: bool,
    fill_name: bool,
    fill_lead_phone: bool,
    fill_lead_name: bool,
}

async fn keep_message(handle: &Handle, company: &str, message: &Incoming) -> Result<Outcome> {
    company::write_company(handle, Some(company))?;
    if let Some(lead) = lead_of_message(handle, company, &message.meta_id).await? {
        return Ok(Outcome::Already { lead: Some(lead) });
    }
    let place = resolve(
        handle,
        company,
        &message.user_id,
        &message.phone,
        &message.profile_name,
    )
    .await?;
    let written = write_message(handle, company, message, &place).await;
    match written {
        Ok(lead) => Ok(Outcome::Kept { lead }),
        Err(err) if err.code == "crm.whatsapp_kept" => Ok(Outcome::Already {
            lead: lead_of_message(handle, company, &message.meta_id).await?,
        }),
        Err(err) if err.code == "db.duplicate" => {
            if let Some(lead) = lead_of_message(handle, company, &message.meta_id).await? {
                return Ok(Outcome::Already { lead: Some(lead) });
            }
            // The thread lost a race. Attach to the one that won, once.
            let again = resolve(
                handle,
                company,
                &message.user_id,
                &message.phone,
                &message.profile_name,
            )
            .await?;
            if again.thread.is_none() && again.create_lead {
                return Err(err);
            }
            let lead = write_message(handle, company, message, &again).await?;
            Ok(Outcome::Kept { lead })
        }
        Err(err) => Err(err),
    }
}

async fn resolve(
    handle: &Handle,
    company: &str,
    user_id: &Option<String>,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    if let Some(user) = user_id
        && let Some(thread) = thread_by(handle, company, "user_id", user).await?
    {
        return place_on_thread(handle, company, thread, user_id, phone, profile_name).await;
    }
    if let Some(number) = phone
        && let Some(thread) = thread_by(handle, company, "phone", number).await?
    {
        return place_on_thread(handle, company, thread, user_id, phone, profile_name).await;
    }
    if let Some(number) = phone {
        let leads = leads_with_phone(handle, company, number).await?;
        if leads.len() == 1 {
            let lead = leads.into_iter().next().expect("one lead");
            return new_thread_on(handle, company, lead, phone, profile_name).await;
        }
        // Several leads share these digits: do not guess which one.
        if !leads.is_empty() {
            return Ok(stranger());
        }
        let deals = deals_with_phone(handle, company, number).await?;
        if deals.len() == 1 {
            let deal = deals.into_iter().next().expect("one deal");
            if let Some(lead) = deal.lead {
                return new_thread_on(handle, company, lead, phone, profile_name).await;
            }
            return Ok(Place {
                thread: None,
                lead: None,
                create_lead: true,
                partner: Some(deal.partner),
                deal: Some(deal.id),
                tell: false,
                fill_phone: false,
                fill_user: false,
                fill_name: false,
                fill_lead_phone: false,
                fill_lead_name: false,
            });
        }
        // Several partners with the same digits: do not guess which customer.
        if deals.is_empty()
            && let Some(partner) =
                xlarge_module_partners::published::customer_by_digits(handle, number).await?
        {
            if let Some(lead) = newest_open_lead(handle, company, &partner).await? {
                return new_thread_on(handle, company, lead, phone, profile_name).await;
            }
            return Ok(Place {
                thread: None,
                lead: None,
                create_lead: true,
                partner: Some(partner),
                deal: None,
                tell: false,
                fill_phone: false,
                fill_user: false,
                fill_name: false,
                fill_lead_phone: false,
                fill_lead_name: false,
            });
        }
    }
    Ok(stranger())
}

fn stranger() -> Place {
    Place {
        thread: None,
        lead: None,
        create_lead: true,
        partner: None,
        deal: None,
        tell: true,
        fill_phone: false,
        fill_user: false,
        fill_name: false,
        fill_lead_phone: false,
        fill_lead_name: false,
    }
}

async fn place_on_thread(
    handle: &Handle,
    company: &str,
    thread: ThreadRow,
    user_id: &Option<String>,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    let lead_bits = lead_bits(handle, company, &thread.lead).await?;
    let fill_phone = match phone {
        Some(number) if thread.phone.is_none() => {
            owner_of(handle, company, "phone", number).await?.is_none()
        }
        _ => false,
    };
    let fill_user = match user_id {
        Some(user) if thread.user_id.is_none() => {
            owner_of(handle, company, "user_id", user).await?.is_none()
        }
        _ => false,
    };
    let fill_name = profile_name.is_some() && thread.profile_name.is_none();
    let (fill_lead_phone, fill_lead_name) = lead_fills(&lead_bits, phone, profile_name);
    Ok(Place {
        thread: Some(thread.id),
        lead: Some(thread.lead),
        create_lead: false,
        partner: None,
        deal: None,
        tell: false,
        fill_phone,
        fill_user,
        fill_name,
        fill_lead_phone,
        fill_lead_name,
    })
}

async fn new_thread_on(
    handle: &Handle,
    company: &str,
    lead: String,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> Result<Place> {
    company::write_company(handle, Some(company))?;
    let lead_bits = lead_bits(handle, company, &lead).await?;
    let (fill_lead_phone, fill_lead_name) = lead_fills(&lead_bits, phone, profile_name);
    Ok(Place {
        thread: None,
        lead: Some(lead),
        create_lead: false,
        partner: None,
        deal: None,
        tell: false,
        fill_phone: false,
        fill_user: false,
        fill_name: false,
        fill_lead_phone,
        fill_lead_name,
    })
}

fn lead_fills(
    lead: &LeadBits,
    phone: &Option<String>,
    profile_name: &Option<String>,
) -> (bool, bool) {
    let phone_blank = lead
        .phone
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    let name_blank = lead
        .contact
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    (
        phone.is_some() && phone_blank,
        profile_name.is_some() && name_blank,
    )
}

/// A number already on the lead, typed by a person, is left as it is. The
/// thread still keeps the digits that arrived.
async fn write_message(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    place: &Place,
) -> Result<String> {
    company::write_company(handle, Some(company))?;
    if place.create_lead {
        return write_new_lead(handle, company, message, place).await;
    }
    let lead = place
        .lead
        .clone()
        .ok_or_else(|| AppError::internal("crm.whatsapp_unreadable"))?;
    if place.thread.is_none() {
        write_new_thread(handle, company, message, &lead, place).await?;
    } else {
        let thread = place
            .thread
            .clone()
            .ok_or_else(|| AppError::internal("crm.whatsapp_unreadable"))?;
        write_on_thread(handle, company, message, &thread, &lead, place).await?;
    }
    Ok(lead)
}

async fn write_new_lead(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    place: &Place,
) -> Result<String> {
    company::write_company(handle, Some(company))?;
    let stage = pipeline::first_stage_in(handle, company)
        .await?
        .ok_or_else(|| AppError::new("crm.no_stage").on_field("stage"))?;
    let lead = ids::new_id();
    let title = title_of(&message.profile_name, &message.phone, &message.user_id);
    if title.is_empty() {
        return Err(AppError::internal("crm.whatsapp_unreadable"));
    }
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             CREATE type::record('crm_lead', $lead) SET
                 company_ref = type::record('company', $company),
                 title = $title,
                 contact = $profile_name ?? NONE,
                 phone = $phone ?? NONE,
                 source = 'whatsapp',
                 stage = type::record('crm_stage', $stage),
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END;
             IF $deal {
                 UPDATE type::record('crm_deal', $deal) SET
                     lead = type::record('crm_lead', $lead),
                     version = version + 1
                 WHERE lead = NONE AND company_ref = type::record('company', $company);
             };
             CREATE type::record('crm_whatsapp_thread', $thread) SET
                 company_ref = type::record('company', $company),
                 user_id = $user_id ?? NONE,
                 phone = $phone ?? NONE,
                 profile_name = $profile_name ?? NONE,
                 lead = type::record('crm_lead', $lead);
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("lead", &lead)
        .bind("title", &title)
        .bind("profile_name", &message.profile_name)
        .bind("phone", &message.phone)
        .bind("stage", &stage)
        .bind("partner", &place.partner)
        .bind("deal", &place.deal)
        .bind("thread", ids::new_id())
        .bind("user_id", &message.user_id)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    // After the lead is kept. The platform owns the bell, so this is not a
    // write of its table from here. The same rule about the same lead arrives
    // once. A failure answers 503 and Meta calls again; the message is then
    // already kept, and the bell is raised here only for a lead just opened.
    if place.tell {
        notify::raise(
            handle,
            Message::to(To::Role(Role::Manager), "crm.told.whatsapp")
                .with(serde_json::json!({ "title": title }))
                .pointing_at("screen:crm.lead")
                .once_about("crm.whatsapp", lead.clone()),
        )
        .await?;
    }
    Ok(lead)
}

async fn write_new_thread(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    lead: &str,
    place: &Place,
) -> Result<()> {
    company::write_company(handle, Some(company))?;
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             CREATE type::record('crm_whatsapp_thread', $thread) SET
                 company_ref = type::record('company', $company),
                 user_id = $user_id ?? NONE,
                 phone = $phone ?? NONE,
                 profile_name = $profile_name ?? NONE,
                 lead = type::record('crm_lead', $lead);
             UPDATE type::record('crm_lead', $lead) SET
                 phone = IF phone = NONE OR phone = '' THEN $phone ELSE phone END,
                 contact = IF contact = NONE OR contact = '' THEN $profile_name ELSE contact END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_lead_phone AND (phone = NONE OR phone = ''))
                OR ($fill_lead_name AND (contact = NONE OR contact = '')));
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("thread", ids::new_id())
        .bind("user_id", &message.user_id)
        .bind("phone", &message.phone)
        .bind("profile_name", &message.profile_name)
        .bind("lead", lead.to_string())
        .bind("fill_lead_phone", place.fill_lead_phone)
        .bind("fill_lead_name", place.fill_lead_name)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    Ok(())
}

async fn write_on_thread(
    handle: &Handle,
    company: &str,
    message: &Incoming,
    thread: &str,
    lead: &str,
    place: &Place,
) -> Result<()> {
    company::write_company(handle, Some(company))?;
    handle
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_message
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             UPDATE type::record('crm_whatsapp_thread', $thread) SET
                 phone = IF phone = NONE THEN $phone ELSE phone END,
                 user_id = IF user_id = NONE THEN $user_id ELSE user_id END,
                 profile_name = IF profile_name = NONE THEN $profile_name ELSE profile_name END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_phone AND phone = NONE)
                OR ($fill_user AND user_id = NONE)
                OR ($fill_name AND profile_name = NONE));
             UPDATE type::record('crm_lead', $lead) SET
                 phone = IF phone = NONE OR phone = '' THEN $phone ELSE phone END,
                 contact = IF contact = NONE OR contact = '' THEN $profile_name ELSE contact END,
                 version = version + 1
             WHERE company_ref = type::record('company', $company)
               AND (($fill_lead_phone AND (phone = NONE OR phone = ''))
                OR ($fill_lead_name AND (contact = NONE OR contact = '')));
             CREATE crm_whatsapp_message SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 kind = $kind,
                 body = $body ?? NONE,
                 arrived_at = type::datetime($arrived);",
        )
        .bind("company", company)
        .bind("meta_id", &message.meta_id)
        .bind("thread", thread.to_string())
        .bind("lead", lead.to_string())
        .bind("phone", &message.phone)
        .bind("user_id", &message.user_id)
        .bind("profile_name", &message.profile_name)
        .bind("fill_phone", place.fill_phone)
        .bind("fill_user", place.fill_user)
        .bind("fill_name", place.fill_name)
        .bind("fill_lead_phone", place.fill_lead_phone)
        .bind("fill_lead_name", place.fill_lead_name)
        .bind("kind", &message.kind)
        .bind("body", &message.body)
        .bind("arrived", &message.arrived)
        .run()
        .await?;
    Ok(())
}

fn state_rank(state: &str) -> i64 {
    match state {
        "sent" => 1,
        "failed" => 2,
        "delivered" => 3,
        "read" => 4,
        _ => 0,
    }
}

async fn keep_status(handle: &Handle, company: &str, status: &IncomingStatus) -> Result<bool> {
    company::write_company(handle, Some(company))?;
    if !acceptable_status(status) {
        return Ok(false);
    }
    let rank = state_rank(&status.state);
    let mut committed = handle
        .guarded(
            "LET $was = (SELECT state, at FROM crm_whatsapp_receipt
                 WHERE reply = $reply AND company_ref = type::record('company', $company) LIMIT 1)[0];
             LET $at_dt = type::datetime($at);
             LET $was_rank = IF $was = NONE THEN 0
                 ELSE IF $was.state = 'read' THEN 4
                 ELSE IF $was.state = 'delivered' THEN 3
                 ELSE IF $was.state = 'failed' THEN 2
                 ELSE 1 END;
             LET $advance = IF $was = NONE {
                 true
             } ELSE {
                 ($rank > $was_rank AND $at_dt >= $was.at)
                     OR ($rank = $was_rank AND $at_dt > $was.at)
             };
             IF $was = NONE {
                 CREATE crm_whatsapp_receipt SET
                     company_ref = type::record('company', $company),
                     reply = $reply,
                     state = $state,
                     at = $at_dt;
             } ELSE IF $advance {
                 UPDATE crm_whatsapp_receipt SET state = $state, at = $at_dt
                     WHERE reply = $reply AND company_ref = type::record('company', $company);
             };
             IF $advance {
                 LET $thread = (SELECT VALUE record::id(thread) FROM crm_whatsapp_reply
                     WHERE meta_id = $reply AND company_ref = type::record('company', $company) LIMIT 1)[0];
                 IF $thread != NONE {
                     UPDATE type::record('crm_whatsapp_thread', $thread) SET version = version + 1
                     WHERE company_ref = type::record('company', $company);
                 };
             };
             RETURN $advance;",
        )
        .bind("company", company)
        .bind("reply", &status.reply)
        .bind("state", &status.state)
        .bind("rank", rank)
        .bind("at", &status.at)
        .run()
        .await?;
    Ok(committed.answer::<Option<bool>>()?.unwrap_or(false))
}

fn title_of(name: &Option<String>, phone: &Option<String>, user_id: &Option<String>) -> String {
    for text in [name, phone, user_id].into_iter().flatten() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(MOST_NAME).collect();
        }
    }
    String::new()
}

async fn lead_of_message(handle: &Handle, company: &str, meta_id: &str) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(lead) FROM crm_whatsapp_message
             WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("meta_id", meta_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn thread_by(
    handle: &Handle,
    company: &str,
    field: &str,
    value: &str,
) -> Result<Option<ThreadRow>> {
    company::write_company(handle, Some(company))?;
    // Two whole literals. A name chosen in a variable is a query body the
    // boundary scan will not accept, even when both choices are this code's.
    if field == "user_id" {
        let mut response = handle
            .company_read()
            .conn()
            .query(
                "SELECT record::id(id) AS id, user_id, phone, profile_name, record::id(lead) AS lead
                 FROM crm_whatsapp_thread
                 WHERE user_id = $value AND company_ref = type::record('company', $company) LIMIT 1",
            )
            .bind(("company", company.to_string()))
            .bind(("value", value.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
        return Ok(found.into_iter().next());
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, user_id, phone, profile_name, record::id(lead) AS lead
             FROM crm_whatsapp_thread
             WHERE phone = $value AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("value", value.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn owner_of(
    handle: &Handle,
    company: &str,
    field: &str,
    value: &str,
) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    if field == "user_id" {
        let mut response = handle
            .company_read()
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM crm_whatsapp_thread
                 WHERE user_id = $value AND company_ref = type::record('company', $company) LIMIT 1",
            )
            .bind(("company", company.to_string()))
            .bind(("value", value.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        return Ok(found.into_iter().next());
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_whatsapp_thread
             WHERE phone = $value AND company_ref = type::record('company', $company) LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("value", value.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn lead_bits(handle: &Handle, company: &str, id: &str) -> Result<LeadBits> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT phone, contact FROM ONLY type::record('crm_lead', $id)
             WHERE company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LeadBits> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::new("crm.no_such_lead").on_field("lead"))
}

async fn leads_with_phone(handle: &Handle, company: &str, digits: &str) -> Result<Vec<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, phone FROM crm_lead
             WHERE phone != NONE AND merged_into = NONE
               AND company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<IdPhone> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.phone
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                .as_deref()
                == Some(digits)
        })
        .map(|row| row.id)
        .collect())
}

async fn deals_with_phone(handle: &Handle, company: &str, digits: &str) -> Result<Vec<DealHit>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(id) AS id, phone,
                    IF lead = NONE THEN NONE ELSE record::id(lead) END AS lead,
                    record::id(partner) AS partner
             FROM crm_deal WHERE state = 'active' AND phone != NONE
               AND company_ref = type::record('company', $company)",
        )
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DealHit> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            row.phone
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                .as_deref()
                == Some(digits)
        })
        .collect())
}

async fn newest_open_lead(handle: &Handle, company: &str, partner: &str) -> Result<Option<String>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM crm_lead
             WHERE state = 'active' AND merged_into = NONE
                 AND partner = type::record('partner', $partner)
                 AND company_ref = type::record('company', $company)
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}
