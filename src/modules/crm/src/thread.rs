//! The WhatsApp thread on a lead and on the deal that lead opened, and the
//! reply a person sends (spec 175).
//!
//! Reading is `crm.read`. Sending is `crm.write`, and only a person: the
//! stage robot, a job, an agent and a key are refused before any call.
//! The 24-hour window is the customer's last message. Outside it, and when
//! the customer never wrote, nothing is posted. The browser is never given
//! the token; it travels only as the egress call's Bearer header.

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN_REF};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::egress;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::record_company;
use xlarge_platform::review;
use xlarge_platform::wire;

use crate::deals;
use crate::pipeline;
use crate::whatsapp;

/// The same cap as an inbound message and as spec 077's conversation.
const MOST_TEXT: usize = 2000;
const WINDOW: TimeDelta = TimeDelta::hours(24);
const HOST: &str = "graph.facebook.com";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    lead: Option<String>,
    #[serde(default)]
    deal: Option<String>,
    #[serde(default)]
    record: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct ThreadRow {
    id: String,
    company_ref: String,
    user_id: Option<String>,
    phone: Option<String>,
    profile_name: Option<String>,
    lead: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Stamp {
    at: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredLine {
    meta_id: String,
    body: Option<String>,
    at: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredReceipt {
    reply: String,
    state: String,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub lead: String,
    pub thread: String,
    pub meta_id: String,
}

/// Who a reply on this thread goes to: what a person reads before they press.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    /// The customer's name on WhatsApp and their number, or the id Meta knows
    /// them by where they gave no number.
    to: String,
    thread: String,
    user_id: Option<String>,
    phone: Option<String>,
}

fn recipient_of(thread: &ThreadRow) -> Recipient {
    let reached = thread.phone.as_deref().or(thread.user_id.as_deref());
    let to: Vec<&str> = [thread.profile_name.as_deref(), reached]
        .into_iter()
        .flatten()
        .collect();
    Recipient {
        to: to.join(", "),
        thread: thread.id.clone(),
        user_id: thread.user_id.clone(),
        phone: thread.phone.clone(),
    }
}

/// Who `crm.send_whatsapp` would write to, asked with the same input.
pub async fn recipient(ctx: &Ctx, input: serde_json::Value) -> Result<Recipient> {
    let asked: Asked = wire::read(input)?;
    let thread = locate(ctx.handle(), &asked, true)
        .await?
        .ok_or_else(|| AppError::new("crm.whatsapp_window"))?;
    Ok(recipient_of(&thread))
}

/// A person pressing send. A job is the system, the robot is a script, and
/// an agent keeps the person's role, so the permission check alone would
/// let all three through.
fn a_person(ctx: &Ctx) -> Result<()> {
    let principal = ctx.principal();
    if principal.kind != "person"
        || principal.guest.is_some()
        || principal.portal.is_some()
        || !principal.lendings.is_empty()
    {
        return Err(AppError::forbidden("action.not_allowed"));
    }
    Ok(())
}

fn named(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn tidy_text(raw: Option<String>) -> Result<String> {
    let text = raw.unwrap_or_default();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AppError::new("crm.whatsapp_empty").on_field("text"));
    }
    if trimmed.chars().count() > MOST_TEXT {
        return Err(AppError::new("crm.whatsapp_too_long").on_field("text"));
    }
    Ok(trimmed.to_string())
}

fn messages_url(phone_number_id: &str) -> Option<String> {
    if phone_number_id.is_empty() || !phone_number_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(format!(
        "https://{HOST}/{version}/{phone_number_id}/messages",
        version = whatsapp::GRAPH_VERSION
    ))
}

fn meta_id_ok(id: &str) -> bool {
    let count = id.chars().count();
    (1..=200).contains(&count) && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn moment(raw: &str) -> Option<DateTime<Utc>> {
    let text = raw.trim().trim_start_matches("d'").trim_matches('\'');
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// A numeric Meta error code, and never the message text beside it.
fn meta_code(value: &serde_json::Value) -> Option<String> {
    let code = value.get("error")?.get("code")?;
    let text = match code {
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::String(text) => text.clone(),
        _ => return None,
    };
    if !text.is_empty() && text.len() <= 12 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        Some(text)
    } else {
        None
    }
}

fn accepted(answer: &egress::Answer) -> std::result::Result<String, Option<String>> {
    let value = serde_json::from_slice::<serde_json::Value>(&answer.body)
        .unwrap_or(serde_json::Value::Null);
    if (200..300).contains(&answer.status)
        && let Some(id) = value
            .pointer("/messages/0/id")
            .and_then(serde_json::Value::as_str)
        && meta_id_ok(id)
    {
        return Ok(id.to_string());
    }
    Err(meta_code(&value))
}

fn refused(code: Option<String>) -> AppError {
    match code {
        Some(code) => {
            tracing::debug!(code = code.as_str(), "whatsapp.refused");
            AppError::new("crm.whatsapp_refused").with("meta", code)
        }
        None => {
            tracing::debug!("whatsapp.refused");
            AppError::new("crm.whatsapp_refused")
        }
    }
}

fn closed(for_send: bool) -> Result<Option<ThreadRow>> {
    if for_send {
        Err(AppError::new("crm.whatsapp_window"))
    } else {
        Ok(None)
    }
}

async fn thread_by_id(handle: &Handle, id: &str) -> Result<Option<ThreadRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(company_ref ?? type::record('company', 'the')) AS company_ref, user_id, phone, profile_name, record::id(lead) AS lead
             FROM crm_whatsapp_thread
             WHERE id = type::record('crm_whatsapp_thread', $id) AND {READ_IN_REF} LIMIT 1"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn thread_by_lead(handle: &Handle, lead: &str) -> Result<Option<ThreadRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(company_ref ?? type::record('company', 'the')) AS company_ref, user_id, phone, profile_name, record::id(lead) AS lead
             FROM crm_whatsapp_thread
             WHERE lead = type::record('crm_lead', $lead) AND {READ_IN_REF} ORDER BY id LIMIT 1"
        ))
        .bind(("lead", lead.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ThreadRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn thread_or_closed(
    handle: &Handle,
    lead: &str,
    for_send: bool,
) -> Result<Option<ThreadRow>> {
    match thread_by_lead(handle, lead).await? {
        Some(thread) => Ok(Some(thread)),
        None => closed(for_send),
    }
}

async fn lead_of_deal(handle: &Handle, deal: &str, for_send: bool) -> Result<Option<ThreadRow>> {
    let row = deals::deal_row(handle, deal).await?;
    let Some(lead) = row.lead else {
        return closed(for_send);
    };
    thread_or_closed(handle, &lead, for_send).await
}

/// The thread this card is about. A send to a customer who never wrote is
/// the window refusal. A read of that card is an empty thread.
/// The company of the thread, the lead or the deal a reply names, read in
/// the order [`locate`] reads them: whose managers a gated one asks.
pub async fn company_named(handle: &Handle, input: serde_json::Value) -> Result<Option<String>> {
    let asked: Asked = wire::read(input)?;
    let thread = named(&asked.record).filter(|record| record.starts_with("crm_whatsapp_thread:"));
    let (kind, id, field) = if let Some(thread) = thread {
        ("crm_whatsapp_thread", thread, "record")
    } else if let Some(lead) = named(&asked.lead) {
        ("crm_lead", lead, "lead")
    } else if let Some(deal) = named(&asked.deal) {
        ("crm_deal", deal, "deal")
    } else if let Some(id) = named(&asked.id) {
        // The screen's own record: a lead, or else a deal.
        let lead = company::reads_record(handle, "crm_lead", id).await?;
        let kind = if lead.flatten().is_some() {
            "crm_lead"
        } else {
            "crm_deal"
        };
        (kind, id, "id")
    } else {
        return Ok(None);
    };
    record_company(handle, kind, id, field).await
}

async fn locate(handle: &Handle, asked: &Asked, for_send: bool) -> Result<Option<ThreadRow>> {
    if let Some(record) = named(&asked.record)
        && let Some(id) = record.strip_prefix("crm_whatsapp_thread:")
        && !id.is_empty()
    {
        return thread_by_id(handle, id)
            .await?
            .map(Some)
            .ok_or_else(|| AppError::not_found("crm.whatsapp_no_thread"));
    }
    if let Some(lead) = named(&asked.lead) {
        pipeline::lead_row(handle, lead).await?;
        return thread_or_closed(handle, lead, for_send).await;
    }
    if let Some(deal) = named(&asked.deal) {
        return lead_of_deal(handle, deal, for_send).await;
    }
    if let Some(id) = named(&asked.id) {
        match pipeline::lead_row(handle, id).await {
            Ok(_) => return thread_or_closed(handle, id, for_send).await,
            Err(err) if err.code == "crm.no_such_lead" => {}
            Err(err) => return Err(err),
        }
        return match deals::deal_row(handle, id).await {
            Ok(row) => match row.lead {
                Some(lead) => thread_or_closed(handle, &lead, for_send).await,
                None => closed(for_send),
            },
            Err(err) if err.code == "crm.no_such_deal" => {
                Err(AppError::not_found("crm.no_such_lead"))
            }
            Err(err) => Err(err),
        };
    }
    Err(AppError::new("action.bad_input"))
}

async fn last_message(handle: &Handle, thread: &str) -> Result<Option<DateTime<Utc>>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT type::string(arrived_at) AS at FROM crm_whatsapp_message
             WHERE thread = type::record('crm_whatsapp_thread', $thread) AND {READ_IN_REF}
             ORDER BY arrived_at DESC LIMIT 1"
        ))
        .bind(("thread", thread.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Stamp> = response.take(0).map_err(AppError::from)?;
    // A stamp this server cannot read closes the window: Meta is not called.
    Ok(found.into_iter().next().and_then(|line| moment(&line.at)))
}

async fn window(ctx: &Ctx, thread: &str) -> Result<(bool, Option<String>)> {
    let Some(last) = last_message(ctx.handle(), thread).await? else {
        return Ok((false, None));
    };
    let until = last + WINDOW;
    Ok((
        ctx.now() <= until,
        Some(until.to_rfc3339_opts(SecondsFormat::Secs, true)),
    ))
}

enum Address<'a> {
    User(&'a str),
    Phone(&'a str),
}

fn address<'a>(user_id: Option<&'a str>, phone: Option<&'a str>) -> Result<Address<'a>> {
    if let Some(user) = user_id.map(str::trim).filter(|text| !text.is_empty()) {
        return Ok(Address::User(user));
    }
    if let Some(phone) = phone.map(str::trim).filter(|text| {
        (7..=15).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
    }) {
        return Ok(Address::Phone(phone));
    }
    Err(AppError::new("crm.whatsapp_unreadable"))
}

fn post_body(text: &str, user_id: Option<&str>, phone: Option<&str>) -> Result<Vec<u8>> {
    let mut body = serde_json::Map::new();
    body.insert("messaging_product".into(), json!("whatsapp"));
    body.insert("recipient_type".into(), json!("individual"));
    match address(user_id, phone)? {
        Address::User(user) => body.insert("recipient".into(), json!(user)),
        Address::Phone(phone) => body.insert("to".into(), json!(phone)),
    };
    body.insert("type".into(), json!("text"));
    body.insert("text".into(), json!({ "body": text, "preview_url": false }));
    serde_json::to_vec(&serde_json::Value::Object(body))
        .map_err(|_| AppError::internal("action.bad_output"))
}

async fn store(ctx: &Ctx, thread: &ThreadRow, meta_id: &str, body: &str) -> Result<()> {
    company::write_company(ctx.handle(), Some(&thread.company_ref))?;
    let by = ctx.actor();
    if by.is_empty() || by.chars().count() > 80 {
        return Err(AppError::new("crm.whatsapp_unreadable"));
    }
    let stored = ctx
        .handle()
        .guarded(
            "LET $have = array::len(SELECT id FROM crm_whatsapp_reply
                 WHERE meta_id = $meta_id AND company_ref = type::record('company', $company) LIMIT 1);
             IF $have > 0 { THROW '{\"code\":\"crm.whatsapp_kept\"}' };
             CREATE crm_whatsapp_reply SET
                 company_ref = type::record('company', $company),
                 meta_id = $meta_id,
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 body = $body,
                 sent_at = type::datetime($sent_at),
                 by = $by;
             UPDATE type::record('crm_whatsapp_thread', $thread) SET version = version + 1
             WHERE company_ref = type::record('company', $company);",
        )
        .bind("company", &thread.company_ref)
        .bind("meta_id", meta_id.to_string())
        .bind("thread", thread.id.clone())
        .bind("lead", thread.lead.clone())
        .bind("body", body.to_string())
        .bind("sent_at", ctx.now().to_rfc3339())
        .bind("by", by.to_string())
        .run()
        .await;
    match stored {
        Ok(_) => Ok(()),
        Err(err) if err.code == "crm.whatsapp_kept" || err.code == "db.duplicate" => Ok(()),
        Err(err) => {
            tracing::debug!(code = err.code.as_str(), "whatsapp.not_stored");
            Err(AppError::new("crm.whatsapp_unreadable"))
        }
    }
}

/// Post one reply. The window is decided before the connection is opened
/// and before the egress guard is asked, so a late send never calls Meta.
pub async fn send(ctx: &Ctx, input: serde_json::Value) -> Result<Sent> {
    a_person(ctx)?;
    let asked: Asked = wire::read(input)?;
    let text = tidy_text(asked.text.clone())?;
    let thread = locate(ctx.handle(), &asked, true)
        .await?
        .ok_or_else(|| AppError::new("crm.whatsapp_window"))?;
    // The message goes to this address and no other the card may have shown.
    review::agree("crm.send_whatsapp", &recipient_of(&thread))?;
    let (open, _) = window(ctx, &thread.id).await?;
    if !open {
        return Err(AppError::new("crm.whatsapp_window"));
    }
    let connection = whatsapp::connection_in(ctx.handle(), &thread.company_ref)
        .await?
        .ok_or_else(|| AppError::new("crm.whatsapp_off"))?;
    let url = messages_url(&connection.phone_number_id)
        .ok_or_else(|| AppError::new("crm.whatsapp_unreadable"))?;
    let bytes = post_body(&text, thread.user_id.as_deref(), thread.phone.as_deref())?;
    let by = ctx.actor();
    if by.is_empty() || by.chars().count() > 80 {
        return Err(AppError::new("crm.whatsapp_unreadable"));
    }
    // A reply Meta already accepted, whose row was not stored, is written
    // now. Meta is not called again.
    if let Some(meta_id) = unfinished(ctx.handle(), &thread.id, &text).await? {
        store(ctx, &thread, &meta_id, &text).await?;
        release(ctx.handle(), &pending_key(&thread.id, by, &text)).await?;
        return Ok(Sent {
            lead: thread.lead,
            thread: thread.id,
            meta_id,
        });
    }
    let key = pending_key(&thread.id, by, &text);
    claim(ctx, &thread, &text, by, &key).await?;
    let answer = match egress::current()
        .call(
            "POST",
            &url,
            vec![
                (
                    "Authorization".into(),
                    format!("Bearer {}", connection.token),
                ),
                ("Content-Type".into(), "application/json".into()),
            ],
            bytes,
        )
        .await
    {
        Ok(answer) => answer,
        Err(err) => {
            forget(ctx.handle(), &key).await;
            return Err(err);
        }
    };
    let meta_id = match accepted(&answer) {
        Ok(id) => id,
        Err(code) => {
            forget(ctx.handle(), &key).await;
            return Err(refused(code));
        }
    };
    // The provider id is kept before the reply row. A lost row is not a
    // second message: the next send finds this intent and stores it.
    remember_meta(ctx, &key, &meta_id).await?;
    store(ctx, &thread, &meta_id, &text).await?;
    release(ctx.handle(), &key).await?;
    Ok(Sent {
        lead: thread.lead,
        thread: thread.id,
        meta_id,
    })
}

fn pending_key(thread: &str, by: &str, body: &str) -> String {
    let raw = format!("{thread}\0{by}\0{body}");
    hex::encode(aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        raw.as_bytes(),
    ))
}

/// A Meta id this thread already accepted for this text, with no reply row.
async fn unfinished(handle: &Handle, thread: &str, body: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE meta_id FROM crm_whatsapp_intent
             WHERE thread = type::record('crm_whatsapp_thread', $thread)
               AND body = $body AND meta_id != NONE
               AND meta_id NOT IN (
                   SELECT VALUE meta_id FROM crm_whatsapp_reply
                   WHERE thread = type::record('crm_whatsapp_thread', $thread)
                     AND {READ_IN_REF}
               )
               AND {READ_IN_REF}
             ORDER BY id LIMIT 1"
        ))
        .bind(("thread", thread.to_string()))
        .bind(("body", body.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// One in-flight send of this text. A duplicate with no provider id yet is
/// the other click, or a crash before Meta answered: it does not post again.
/// A duplicate that already has an id and a reply is a finished send whose
/// key was left set, so the key is cleared and the claim is taken anew.
async fn claim(ctx: &Ctx, thread: &ThreadRow, body: &str, by: &str, key: &str) -> Result<()> {
    if try_claim(ctx, thread, body, by, key).await? {
        return Ok(());
    }
    let known = meta_of(ctx.handle(), key).await?;
    if known.is_none() {
        return Err(AppError::new("crm.whatsapp_unreadable"));
    }
    release(ctx.handle(), key).await?;
    if try_claim(ctx, thread, body, by, key).await? {
        return Ok(());
    }
    Err(AppError::new("crm.whatsapp_unreadable"))
}

async fn try_claim(ctx: &Ctx, thread: &ThreadRow, body: &str, by: &str, key: &str) -> Result<bool> {
    company::write_company(ctx.handle(), Some(&thread.company_ref))?;
    let written = ctx
        .handle()
        .guarded(
            "CREATE crm_whatsapp_intent SET
                 company_ref = type::record('company', $company),
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 body = $body, by = $by, pending_key = $key,
                 at = type::datetime($at);",
        )
        .bind("company", &thread.company_ref)
        .bind("thread", thread.id.clone())
        .bind("lead", thread.lead.clone())
        .bind("body", body.to_string())
        .bind("by", by.to_string())
        .bind("key", key.to_string())
        .bind("at", ctx.now().to_rfc3339())
        .run()
        .await;
    match written {
        Ok(_) => Ok(true),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

async fn meta_of(handle: &Handle, key: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE meta_id FROM crm_whatsapp_intent
             WHERE pending_key = $key AND meta_id != NONE AND {READ_IN_REF} LIMIT 1"
        ))
        .bind(("key", key.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn remember_meta(ctx: &Ctx, key: &str, meta_id: &str) -> Result<()> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    handle
        .company_read()
        .guarded(format!(
            "UPDATE crm_whatsapp_intent SET meta_id = $meta_id
             WHERE pending_key = $key AND {READ_IN_REF};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("key", key.to_string())
        .bind("meta_id", meta_id.to_string())
        .run()
        .await?;
    Ok(())
}

async fn release(handle: &Handle, key: &str) -> Result<()> {
    let (open, companies) = company::bound(handle);
    handle
        .company_read()
        .guarded(format!(
            "UPDATE crm_whatsapp_intent SET pending_key = NONE
             WHERE pending_key = $key AND {READ_IN_REF};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("key", key.to_string())
        .run()
        .await?;
    Ok(())
}

async fn forget(handle: &Handle, key: &str) {
    let (open, companies) = company::bound(handle);
    let _ = handle
        .company_read()
        .guarded(format!(
            "DELETE crm_whatsapp_intent WHERE pending_key = $key AND {READ_IN_REF};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("key", key.to_string())
        .run()
        .await;
}

async fn lines(handle: &Handle, thread: &str) -> Result<Vec<serde_json::Value>> {
    let (open, companies) = company::bound(handle);
    let mut messages = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT meta_id, body, type::string(arrived_at) AS at FROM crm_whatsapp_message
             WHERE thread = type::record('crm_whatsapp_thread', $thread) AND {READ_IN_REF}"
        ))
        .bind(("thread", thread.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let inbound: Vec<StoredLine> = messages.take(0).map_err(AppError::from)?;
    let mut replies = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT meta_id, body, type::string(sent_at) AS at FROM crm_whatsapp_reply
             WHERE thread = type::record('crm_whatsapp_thread', $thread) AND {READ_IN_REF};
             RETURN {{
                 LET $ids = (SELECT VALUE meta_id FROM crm_whatsapp_reply
                     WHERE thread = type::record('crm_whatsapp_thread', $thread) AND {READ_IN_REF});
                 (SELECT reply, state FROM crm_whatsapp_receipt
                  WHERE {READ_IN_REF} AND reply IN $ids)
             }};"
        ))
        .bind(("thread", thread.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let outbound: Vec<StoredLine> = replies.take(0).map_err(AppError::from)?;
    let receipts: Vec<StoredReceipt> = replies.take(1).map_err(AppError::from)?;
    let state_of = |meta_id: &str| {
        receipts
            .iter()
            .find(|receipt| receipt.reply == meta_id)
            .map(|receipt| receipt.state.clone())
    };
    let mut rows = Vec::new();
    for (direction, line) in inbound
        .into_iter()
        .map(|line| ("in", line))
        .chain(outbound.into_iter().map(|line| ("out", line)))
    {
        let (when, at) = match moment(&line.at) {
            Some(at) => (at, at.to_rfc3339_opts(SecondsFormat::Secs, true)),
            None => (DateTime::<Utc>::UNIX_EPOCH, line.at),
        };
        let state = if direction == "out" {
            state_of(&line.meta_id)
        } else {
            None
        };
        rows.push((when, direction, line.meta_id, line.body, at, state));
    }
    rows.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then(left.1.cmp(right.1))
            .then(left.2.cmp(&right.2))
    });
    Ok(rows
        .into_iter()
        .map(|(_, direction, meta_id, body, at, state)| {
            json!({
                "direction": direction,
                "body": body,
                "at": at,
                "state": state,
                "metaId": meta_id,
            })
        })
        .collect())
}

/// The number on the card when the customer never wrote: the lead's, or the
/// deal's. It is only the old link's address; a send still needs a thread.
async fn card_phone(handle: &Handle, asked: &Asked) -> Result<Option<String>> {
    if let Some(lead) = named(&asked.lead) {
        return Ok(pipeline::lead_row(handle, lead).await?.phone);
    }
    if let Some(deal) = named(&asked.deal) {
        return Ok(deals::deal_row(handle, deal).await?.phone);
    }
    if let Some(id) = named(&asked.id) {
        match pipeline::lead_row(handle, id).await {
            Ok(row) => return Ok(row.phone),
            Err(err) if err.code == "crm.no_such_lead" => {}
            Err(err) => return Err(err),
        }
        match deals::deal_row(handle, id).await {
            Ok(row) => return Ok(row.phone),
            Err(err) if err.code == "crm.no_such_deal" => {}
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

fn whatsapp_link(phone: Option<&str>) -> Option<String> {
    let digits = phone.and_then(xlarge_module_partners::published::digits)?;
    Some(format!("https://wa.me/{digits}"))
}

/// The state of one card's thread: open or shut, who wrote, and the old link
/// while the channel is off or the window is shut. It carries no `rows`, so
/// the ear ring that fills a screen keeps the whole object. `show` answers
/// the same, with the rows and what the open card follows.
async fn sighting(ctx: &Ctx, asked: &Asked) -> Result<(Option<ThreadRow>, serde_json::Value)> {
    let Some(thread) = locate(ctx.handle(), asked, false).await? else {
        let channel = whatsapp::connection(ctx.handle()).await?.is_some();
        let phone = card_phone(ctx.handle(), asked).await?;
        let link = whatsapp_link(phone.as_deref());
        return Ok((
            None,
            json!({
                "open": false,
                "channelOpen": channel,
                "canSend": false,
                "channelOff": !channel,
                "windowClosed": channel,
                "windowUntil": null,
                "windowLeftHours": 0,
                "windowLeftMinutes": 0,
                "lead": null,
                "phone": phone,
                "profileName": null,
                "noNumber": false,
                "link": link,
            }),
        ));
    };
    let channel = whatsapp::connection_in(ctx.handle(), &thread.company_ref)
        .await?
        .is_some();
    let (open, until) = window(ctx, &thread.id).await?;
    let left = until
        .as_deref()
        .and_then(moment)
        .map(|at| (at - ctx.now()).num_minutes().max(0))
        .unwrap_or(0);
    let link = if channel && open {
        None
    } else {
        whatsapp_link(thread.phone.as_deref())
    };
    let status = json!({
        "open": open,
        "channelOpen": channel,
        "canSend": channel && open,
        "channelOff": !channel,
        "windowClosed": channel && !open,
        "windowUntil": until,
        "windowLeftHours": left / 60,
        "windowLeftMinutes": left % 60,
        "lead": thread.lead,
        "phone": thread.phone,
        "profileName": thread.profile_name,
        "noNumber": thread.phone.is_none(),
        "link": link,
    });
    Ok((Some(thread), status))
}

/// What the card's WhatsApp box says, without the thread's rows (spec 175).
pub async fn status(ctx: &Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let asked: Asked = wire::read(input)?;
    let (_, status) = sighting(ctx, &asked).await?;
    Ok(status)
}

/// The thread, oldest first, and what the open card follows. `windowUntil`
/// is the customer's last message plus 24 hours, so two reads of an
/// unchanged thread digest the same. `windowLeftHours` and
/// `windowLeftMinutes` are how long is left; the old link is drawn while the
/// channel is off or the window is shut, and for a customer who never wrote.
pub async fn show(ctx: &Ctx, input: serde_json::Value) -> Result<serde_json::Value> {
    let asked: Asked = wire::read(input)?;
    let (thread, status) = sighting(ctx, &asked).await?;
    let Some(thread) = thread else {
        let mut answer = status;
        answer
            .as_object_mut()
            .ok_or_else(|| AppError::internal("action.bad_output"))?
            .insert("rows".into(), json!([]));
        return Ok(answer);
    };
    let mut answer = status;
    let object = answer
        .as_object_mut()
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    object.insert(
        "rows".into(),
        serde_json::to_value(lines(ctx.handle(), &thread.id).await?)
            .map_err(|_| AppError::internal("action.bad_output"))?,
    );
    object.insert(
        "follow".into(),
        json!({
            "record": format!("crm_whatsapp_thread:{}", thread.id),
            "read": "crm.whatsapp_thread",
        }),
    );
    Ok(answer)
}
