//! Sending and receiving over Peppol, and the rows each leaves behind (spec
//! 192, group G).
//!
//! The access point is a port. This file calls it, reads the partner's
//! electronic address for the participant id, and keeps both the documents
//! (`account_peppol`) and the response messages (`account_peppol_response`).
//! A received invoice is written as a supplier invoice draft, the same draft a
//! person confirms onto an order.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry;

use crate::peppol::{self, Document, Participant, Received, Response};

const FIELDS: &str = "record::id(id) AS id, direction, document_id, sender_scheme, sender_id, \
     receiver_scheme, receiver_id, document_type, state, invoice, draft, created_at, version";
const RESPONSE_FIELDS: &str = "record::id(id) AS id, record::id(document) AS document, \
     direction, status, reason, created_at, version";

/// One document on the network, as the screen reads it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    /// `sent` or `received`.
    pub direction: String,
    pub document_id: String,
    pub sender_scheme: String,
    pub sender_id: String,
    pub receiver_scheme: String,
    pub receiver_id: String,
    pub document_type: String,
    pub state: String,
    pub invoice: Option<String>,
    pub draft: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
}

/// One response message, sent or received.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub id: String,
    pub document: String,
    pub direction: String,
    pub status: String,
    pub reason: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
}

/// The Peppol screen: the documents and their messages.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub documents: Vec<Row>,
    pub responses: Vec<Answer>,
    pub key_set: bool,
}

/// A send asks for one issued invoice.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sending {
    pub invoice: String,
}

/// A response names the document's id and what it says.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answering {
    pub document: String,
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A read asks for one document's messages.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfDocument {
    pub document: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct FoundDocument {
    document: String,
}

/// This workspace's own participant, as the account screen set it:
/// `scheme:id`.
pub fn our_participant() -> Result<Participant> {
    let raw = std::env::var("XLARGE_PEPPOL_PARTICIPANT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::new("edocument.peppol_no_participant"))?;
    let (scheme, id) = raw
        .split_once(':')
        .or_else(|| raw.split_once('|'))
        .ok_or_else(|| AppError::new("edocument.peppol_no_participant"))?;
    if scheme.trim().is_empty() || id.trim().is_empty() {
        return Err(AppError::new("edocument.peppol_no_participant"));
    }
    Ok(Participant {
        scheme: scheme.trim().to_string(),
        id: id.trim().to_string(),
    })
}

/// The participant id of a partner: the electronic address spec 191 stores, or
/// its GLN as scheme 0088. The partner is asked through its own door, never by
/// reading its table.
pub async fn participant_of(ctx: &Ctx, partner: &str) -> Result<Participant> {
    let registry = registry::calling().ok_or_else(|| AppError::internal("action.not_a_call"))?;
    let row = registry
        .call(ctx, "partners.get", serde_json::json!({ "id": partner }))
        .await?;
    let text = |key: &str| {
        row.get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    if let (Some(scheme), Some(id)) = (text("endpointScheme"), text("endpointId")) {
        return Ok(Participant { scheme, id });
    }
    if let Some(gln) = text("gln") {
        return Ok(Participant {
            scheme: "0088".into(),
            id: gln,
        });
    }
    Err(AppError::new("edocument.peppol_no_participant").on_field("partner"))
}

/// Send one issued invoice as its Peppol BIS file.
///
/// A row that already names this invoice is the send. The access point is
/// not called again, and a second insert of the same invoice is the unique
/// key's refusal, answered as that row.
pub async fn send_invoice(ctx: &Ctx, invoice: &str) -> Result<Row> {
    if let Some(kept) = sent_invoice(ctx.handle(), invoice).await?
        && kept.state != "reserved"
    {
        return Ok(kept);
    }
    let registry = registry::calling().ok_or_else(|| AppError::internal("action.not_a_call"))?;
    let invoice_row = registry
        .call(ctx, "invoice.invoice", serde_json::json!({ "id": invoice }))
        .await?;
    let partner = invoice_row
        .get("partner")
        .and_then(|value| value.as_str())
        .ok_or_else(|| AppError::new("edocument.peppol_bad_file").on_field("invoice"))?;
    let file = registry
        .call(ctx, "invoice.peppol", serde_json::json!({ "id": invoice }))
        .await?;
    let xml = file
        .get("printed")
        .and_then(|printed| printed.get("xml"))
        .and_then(|value| value.as_str())
        .ok_or_else(|| AppError::new("edocument.peppol_bad_file").on_field("invoice"))?;
    let receiver = participant_of(ctx, partner).await?;
    let sender = our_participant()?;
    let reserved = match sent_invoice(ctx.handle(), invoice).await? {
        Some(row) => row,
        None => {
            match record(
                ctx.handle(),
                "sent",
                sender.clone(),
                &receiver,
                "invoice",
                "reserved",
                Some(invoice),
                None,
                Some(&format!("invoice-{invoice}")),
            )
            .await
            {
                Ok(row) => row,
                Err(err) if err.code == "db.duplicate" => {
                    sent_invoice(ctx.handle(), invoice).await?.ok_or(err)?
                }
                Err(err) => return Err(err),
            }
        }
    };
    if reserved.state != "reserved" {
        return Ok(reserved);
    }
    let document = Document {
        id: reserved.document_id.clone(),
        sender,
        receiver,
        document_type: "invoice".into(),
        payload: xml.as_bytes().to_vec(),
    };
    let sent = peppol::access_point().send(&document).await?;
    let row: Option<Row> = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('account_peppol', $id) SET
                 state = $state, document_id = $document_id, version = version + 1
             WHERE state = 'reserved'
             RETURN {FIELDS}"
        ))
        .bind(("id", reserved.id.clone()))
        .bind(("state", sent.state))
        .bind(("document_id", sent.id))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if let Some(row) = row {
        return Ok(row);
    }
    sent_invoice(ctx.handle(), invoice)
        .await?
        .ok_or_else(|| AppError::internal("edocument.peppol_not_written"))
}

/// A send already stored for this invoice, including one reserved and not
/// finished.
async fn sent_invoice(handle: &Handle, invoice: &str) -> Result<Option<Row>> {
    let row: Option<Row> = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM account_peppol
             WHERE direction = 'sent' AND invoice = $invoice ORDER BY id LIMIT 1"
        ))
        .bind(("invoice", invoice.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(row)
}

#[allow(clippy::too_many_arguments)]
async fn record(
    handle: &Handle,
    direction: &str,
    sender: Participant,
    receiver: &Participant,
    document_type: &str,
    state: &str,
    invoice: Option<&str>,
    draft: Option<&str>,
    document_id: Option<&str>,
) -> Result<Row> {
    let id = ids::new_id();
    let row: Option<Row> = handle
        .conn()
        .query(format!(
            "CREATE type::record('account_peppol', $id) SET
                 direction = $direction, document_id = $document_id,
                 sender_scheme = $sender_scheme, sender_id = $sender_id,
                 receiver_scheme = $receiver_scheme, receiver_id = $receiver_id,
                 document_type = $document_type, state = $state,
                 invoice = $invoice, draft = $draft
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("direction", direction.to_string()))
        .bind((
            "document_id",
            document_id
                .map(str::to_string)
                .unwrap_or_else(|| format!("local-{}", ids::new_id())),
        ))
        .bind(("sender_scheme", sender.scheme))
        .bind(("sender_id", sender.id))
        .bind(("receiver_scheme", receiver.scheme.clone()))
        .bind(("receiver_id", receiver.id.clone()))
        .bind(("document_type", document_type.to_string()))
        .bind(("state", state.to_string()))
        .bind(("invoice", invoice.map(str::to_string)))
        .bind(("draft", draft.map(str::to_string)))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("edocument.peppol_not_written"))
}

/// Receive what is addressed to this workspace. Each invoice lands as a
/// supplier invoice draft; a file this product cannot read is still kept as a
/// row, so nothing disappears silently.
pub async fn receive_invoices(ctx: &Ctx) -> Result<Vec<Row>> {
    let receiver = our_participant()?;
    receive_from(ctx.handle(), &receiver).await
}

/// The same receive, with the participant a caller already knows: the test
/// holds one without an environment variable, and the screen uses
/// `receive_invoices`.
pub async fn receive_from(handle: &Handle, receiver: &Participant) -> Result<Vec<Row>> {
    let documents = peppol::access_point().receive(receiver).await?;
    let mut rows = Vec::with_capacity(documents.len());
    for one in documents {
        // A document already stored is that row. The rest of the batch is
        // still written; one duplicate used to stop it.
        if let Some(kept) = find_row(handle, &one.id, "received").await? {
            rows.push(kept);
            continue;
        }
        let draft = match received_draft(handle, &one).await {
            Ok(id) => Some(id),
            Err(err) if err.code == "db.duplicate" => draft_id(handle, &one).await?,
            Err(_) => None,
        };
        match record(
            handle,
            "received",
            one.sender.clone(),
            &one.receiver,
            &one.document_type,
            "received",
            None,
            draft.as_deref(),
            Some(&one.id),
        )
        .await
        {
            Ok(row) => rows.push(row),
            Err(err) if err.code == "db.duplicate" => {
                if let Some(kept) = find_row(handle, &one.id, "received").await? {
                    rows.push(kept);
                } else {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(rows)
}

async fn find_row(handle: &Handle, document: &str, direction: &str) -> Result<Option<Row>> {
    let row: Option<Row> = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM account_peppol
             WHERE document_id = $id AND direction = $direction LIMIT 1"
        ))
        .bind(("id", document.to_string()))
        .bind(("direction", direction.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(row)
}

/// The draft a second copy of the same file already became, if its UUID is
/// already stored.
async fn draft_id(handle: &Handle, received: &Received) -> Result<Option<String>> {
    let Ok(xml) = std::str::from_utf8(&received.payload) else {
        return Ok(None);
    };
    let Ok(drafted) = peppol::draft(xml) else {
        return Ok(None);
    };
    let id: Option<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM edocument_draft WHERE uuid = $uuid LIMIT 1")
        .bind(("uuid", drafted.uuid))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(id)
}

async fn received_draft(handle: &Handle, received: &Received) -> Result<String> {
    let xml = std::str::from_utf8(&received.payload)
        .map_err(|_| AppError::new("edocument.peppol_bad_file"))?;
    let drafted = peppol::draft(xml)?;
    let id = ids::new_id();
    let lines: Vec<serde_json::Value> = drafted
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "position": line.position,
                "name": line.name,
                "qty": line.qty,
                "net_kurus": line.net_kurus,
                "vat_kurus": line.vat_kurus,
            })
        })
        .collect();
    handle
        .guarded(
            "CREATE type::record('edocument_draft', $id) SET
                 supplier_name = $supplier_name,
                 supplier_tax = IF $set_tax THEN $supplier_tax ELSE NONE END,
                 number = $number, day = $day, currency = $currency,
                 net_kurus = $net_kurus, vat_kurus = $vat_kurus,
                 uuid = $uuid, order_id = NONE, confirmed = false;
             FOR $line IN $lines {
                 CREATE edocument_draft_line SET
                     draft = type::record('edocument_draft', $id),
                     position = $line.position, name = $line.name,
                     qty = type::decimal($line.qty),
                     net_kurus = $line.net_kurus, vat_kurus = $line.vat_kurus;
             };",
        )
        .bind("id", id.clone())
        .bind("supplier_name", drafted.supplier_name)
        .bind("set_tax", drafted.supplier_tax.is_some())
        .bind("supplier_tax", drafted.supplier_tax.unwrap_or_default())
        .bind("number", drafted.number)
        .bind("day", drafted.day)
        .bind("currency", drafted.currency)
        .bind("net_kurus", drafted.net_kurus)
        .bind("vat_kurus", drafted.vat_kurus)
        .bind("uuid", drafted.uuid)
        .bind("lines", lines)
        .run()
        .await?;
    Ok(id)
}

/// Send a response message about a document, and keep it.
pub async fn respond(ctx: &Ctx, input: Answering) -> Result<Answer> {
    let response = match input.status.trim() {
        "acknowledged" => Response::Acknowledged,
        "accepted" => Response::Accepted,
        "rejected" => {
            let reason = input.reason.unwrap_or_default().trim().to_string();
            if reason.is_empty() {
                return Err(AppError::new("edocument.peppol_reason_required").on_field("reason"));
            }
            Response::Rejected { reason }
        }
        _ => return Err(AppError::new("edocument.peppol_bad_status").on_field("status")),
    };
    let message = peppol::access_point()
        .respond(&input.document, &response)
        .await?;
    let local = find_document(ctx.handle(), &input.document).await?;
    let answer = write_response(
        ctx.handle(),
        &local.document,
        "sent",
        &message.status,
        message.reason.clone(),
    )
    .await?;
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('account_peppol', $id) SET state = $state, version = version + 1",
        )
        .bind(("id", local.document))
        .bind(("state", message.status))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(answer)
}

/// Read the messages the access point holds for a document, and keep them.
pub async fn receive_responses(handle: &Handle, document: &str) -> Result<Vec<Answer>> {
    let local = find_document(handle, document).await?;
    let messages = peppol::access_point().responses(document).await?;
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        out.push(
            write_response(
                handle,
                &local.document,
                "received",
                &message.status,
                message.reason,
            )
            .await?,
        );
    }
    Ok(out)
}

async fn find_document(handle: &Handle, document: &str) -> Result<FoundDocument> {
    let row: Option<FoundDocument> = handle
        .conn()
        .query(
            "SELECT record::id(id) AS document FROM account_peppol \
             WHERE document_id = $id ORDER BY created_at DESC LIMIT 1",
        )
        .bind(("id", document.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("edocument.peppol_no_document"))
}

async fn write_response(
    handle: &Handle,
    document: &str,
    direction: &str,
    status: &str,
    reason: Option<String>,
) -> Result<Answer> {
    let id = ids::new_id();
    let row: Option<Answer> = handle
        .conn()
        .query(format!(
            "CREATE type::record('account_peppol_response', $id) SET
                 document = type::record('account_peppol', $document),
                 direction = $direction, status = $status, reason = $reason
             RETURN {RESPONSE_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("document", document.to_string()))
        .bind(("direction", direction.to_string()))
        .bind(("status", status.to_string()))
        .bind(("reason", reason))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("edocument.peppol_not_written"))
}

/// The screen: the latest documents and their messages.
pub async fn screen(handle: &Handle) -> Result<Screen> {
    let mut documents = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM account_peppol ORDER BY created_at DESC LIMIT 50"
        ))
        .await
        .map_err(AppError::from)?;
    let documents: Vec<Row> = documents.take(0).map_err(AppError::from)?;
    let mut responses = handle
        .conn()
        .query(format!(
            "SELECT {RESPONSE_FIELDS} FROM account_peppol_response \
             ORDER BY created_at DESC LIMIT 50"
        ))
        .await
        .map_err(AppError::from)?;
    let responses: Vec<Answer> = responses.take(0).map_err(AppError::from)?;
    Ok(Screen {
        documents,
        responses,
        key_set: peppol::key_set(),
    })
}
