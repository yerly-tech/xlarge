//! The Peppol network through a port this module owns (spec 192, group G).
//!
//! One access point sends a document, receives the documents addressed to this
//! workspace, and carries the response messages back and forth: acknowledged,
//! accepted, or rejected with a reason. The adapter below is shaped like a
//! common access point's REST API and is proved against a fake server; a real
//! certificate only switches it on. No live call is made here.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

use crate::check::{decimal, minor};
use crate::company::plain;
use crate::xml::{self, Element};

/// A Peppol participant: the scheme and the id a partner's electronic address
/// holds (spec 191).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Participant {
    pub scheme: String,
    pub id: String,
}

/// One document on its way over the network. The payload is the Peppol BIS
/// Billing 3.0 file spec 191 writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub id: String,
    pub sender: Participant,
    pub receiver: Participant,
    pub document_type: String,
    pub payload: Vec<u8>,
}

/// A document received from the access point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub id: String,
    pub sender: Participant,
    pub receiver: Participant,
    pub document_type: String,
    pub payload: Vec<u8>,
    pub received_at: String,
}

/// What a response message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Acknowledged,
    Accepted,
    Rejected { reason: String },
}

impl Response {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::Accepted => "accepted",
            Self::Rejected { .. } => "rejected",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Rejected { reason } => Some(reason),
            _ => None,
        }
    }
}

/// One response message as it was sent or received.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseMessage {
    pub document: String,
    /// `acknowledged`, `accepted` or `rejected`.
    pub status: String,
    pub reason: Option<String>,
    pub at: String,
}

/// What a send answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub id: String,
    pub state: String,
}

/// Send a document, receive the ones addressed here, and carry responses.
/// Boxed so a host or a test holds one implementation.
pub trait AccessPoint: Send + Sync {
    fn send<'a>(
        &'a self,
        document: &'a Document,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>>;

    fn receive<'a>(
        &'a self,
        receiver: &'a Participant,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Received>>> + Send + 'a>>;

    fn respond<'a>(
        &'a self,
        document: &'a str,
        response: &'a Response,
    ) -> Pin<Box<dyn Future<Output = Result<ResponseMessage>> + Send + 'a>>;

    fn responses<'a>(
        &'a self,
        document: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ResponseMessage>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn AccessPoint> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn AccessPoint) {
    let _ = PORT.set(port);
}

/// Whether this workspace has both the key and the certificate the access
/// point needs. A screen says so before offering to send.
pub fn key_set() -> bool {
    PORT.get().is_some() || (token(KEY).is_some() && token(CERTIFICATE).is_some())
}

/// The wired port, or the REST adapter this build carries.
pub fn access_point() -> Box<dyn AccessPoint> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(RestAccessPoint::new()),
    }
}

struct Ref(&'static dyn AccessPoint);

impl AccessPoint for Ref {
    fn send<'a>(
        &'a self,
        document: &'a Document,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        self.0.send(document)
    }

    fn receive<'a>(
        &'a self,
        receiver: &'a Participant,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Received>>> + Send + 'a>> {
        self.0.receive(receiver)
    }

    fn respond<'a>(
        &'a self,
        document: &'a str,
        response: &'a Response,
    ) -> Pin<Box<dyn Future<Output = Result<ResponseMessage>> + Send + 'a>> {
        self.0.respond(document, response)
    }

    fn responses<'a>(
        &'a self,
        document: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ResponseMessage>>> + Send + 'a>> {
        self.0.responses(document)
    }
}

pub const BASE: &str = "XLARGE_PEPPOL";
pub const KEY: &str = "XLARGE_PEPPOL_KEY";
pub const CERTIFICATE: &str = "XLARGE_PEPPOL_CERTIFICATE";
pub const DEFAULT_BASE: &str = "https://accesspoint.example";

/// One access point reached over the product's own egress, with the key and
/// the certificate the workspace's account was given.
pub struct RestAccessPoint {
    base: String,
    key: Option<String>,
    certificate: Option<String>,
    egress: Egress,
}

impl RestAccessPoint {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            variable(BASE, DEFAULT_BASE),
            token(KEY),
            token(CERTIFICATE),
        )
    }

    pub fn at(
        egress: Egress,
        base: impl Into<String>,
        key: Option<String>,
        certificate: Option<String>,
    ) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            key,
            certificate,
            egress,
        }
    }

    fn headers(&self) -> Result<Vec<(String, String)>> {
        let Some(key) = &self.key else {
            return Err(AppError::new("edocument.peppol_no_key"));
        };
        let Some(certificate) = &self.certificate else {
            return Err(AppError::new("edocument.peppol_no_certificate"));
        };
        Ok(vec![
            ("accept".into(), "application/json".into()),
            ("content-type".into(), "application/json".into()),
            ("authorization".into(), format!("Bearer {key}")),
            ("x-peppol-certificate".into(), certificate.clone()),
            ("user-agent".into(), "xlarge-erp".into()),
        ])
    }

    async fn call(&self, method: &'static str, path: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        let headers = self.headers()?;
        let answer = self
            .egress
            .call(method, &format!("{}{path}", self.base), headers, body)
            .await?;
        if !(200..300).contains(&answer.status) {
            return Err(
                AppError::new("edocument.peppol_refused").with("status", answer.status.to_string())
            );
        }
        Ok(answer.body)
    }
}

impl Default for RestAccessPoint {
    fn default() -> Self {
        Self::new()
    }
}

impl AccessPoint for RestAccessPoint {
    fn send<'a>(
        &'a self,
        document: &'a Document,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async move {
            let body = serde_json::json!({
                "documentId": document.id,
                "sender": document.sender,
                "receiver": document.receiver,
                "documentType": document.document_type,
                "payload": base64::engine::general_purpose::STANDARD.encode(&document.payload),
            })
            .to_string();
            let answer = self
                .call("POST", "/api/v1/documents", body.into_bytes())
                .await?;
            let sent: SendAnswer = serde_json::from_slice(&answer)
                .map_err(|_| AppError::new("edocument.peppol_bad_answer"))?;
            if sent.id.trim().is_empty() {
                return Err(AppError::new("edocument.peppol_bad_answer"));
            }
            Ok(Sent {
                id: sent.id,
                state: sent.state.unwrap_or_else(|| "sent".into()),
            })
        })
    }

    fn receive<'a>(
        &'a self,
        receiver: &'a Participant,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Received>>> + Send + 'a>> {
        Box::pin(async move {
            let body = self
                .call(
                    "GET",
                    &format!(
                        "/api/v1/documents?receiverScheme={}&receiverId={}",
                        encode(&receiver.scheme),
                        encode(&receiver.id)
                    ),
                    Vec::new(),
                )
                .await?;
            let answer: ReceiveAnswer = serde_json::from_slice(&body)
                .map_err(|_| AppError::new("edocument.peppol_bad_answer"))?;
            let mut out = Vec::with_capacity(answer.documents.len());
            for one in answer.documents {
                // One that does not come out is a file nobody can read, and is
                // kept as that. It does not stop the others.
                let payload = base64::engine::general_purpose::STANDARD
                    .decode(one.payload)
                    .unwrap_or_default();
                out.push(Received {
                    id: one.id,
                    sender: one.sender,
                    receiver: one.receiver,
                    document_type: one.document_type,
                    payload,
                    received_at: one.received_at.unwrap_or_default(),
                });
            }
            Ok(out)
        })
    }

    fn respond<'a>(
        &'a self,
        document: &'a str,
        response: &'a Response,
    ) -> Pin<Box<dyn Future<Output = Result<ResponseMessage>> + Send + 'a>> {
        Box::pin(async move {
            let body = serde_json::json!({
                "status": response.status(),
                "reason": response.reason(),
            })
            .to_string();
            let answer = self
                .call(
                    "POST",
                    &format!("/api/v1/documents/{}/response", encode(document)),
                    body.into_bytes(),
                )
                .await?;
            let message: ResponseMessage = serde_json::from_slice(&answer)
                .map_err(|_| AppError::new("edocument.peppol_bad_answer"))?;
            Ok(message)
        })
    }

    fn responses<'a>(
        &'a self,
        document: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ResponseMessage>>> + Send + 'a>> {
        Box::pin(async move {
            let answer = self
                .call(
                    "GET",
                    &format!("/api/v1/documents/{}/responses", encode(document)),
                    Vec::new(),
                )
                .await?;
            let answer: ResponsesAnswer = serde_json::from_slice(&answer)
                .map_err(|_| AppError::new("edocument.peppol_bad_answer"))?;
            Ok(answer.responses)
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendAnswer {
    id: String,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incoming {
    id: String,
    sender: Participant,
    receiver: Participant,
    document_type: String,
    payload: String,
    #[serde(default)]
    received_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiveAnswer {
    #[serde(default)]
    documents: Vec<Incoming>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResponsesAnswer {
    #[serde(default)]
    responses: Vec<ResponseMessage>,
}

fn variable(name: &str, otherwise: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| otherwise.to_string())
}

fn token(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// One row of an invoice read from a Peppol BIS Billing 3.0 file: enough to
/// land a received invoice as a supplier invoice draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drafted {
    pub supplier_name: String,
    pub supplier_tax: Option<String>,
    pub number: String,
    pub day: String,
    pub currency: String,
    pub net_kurus: i64,
    pub vat_kurus: i64,
    /// Peppol asks for none, and its files normally have none.
    pub uuid: Option<String>,
    pub lines: Vec<DraftedLine>,
}

impl Drafted {
    /// What says that two files are one bill: the file's own UUID, or else its
    /// seller, its number and its day. A number alone is only its seller's.
    ///
    /// The seller is the electronic address the network had the file from and
    /// the tax number in it, or the name where it gives no number. Not the
    /// address alone: an office may send for several sellers from its own.
    pub(crate) fn identity(&self, sender: &Participant) -> String {
        if let Some(uuid) = &self.uuid {
            return uuid.clone();
        }
        let tax = self.supplier_tax.as_deref().map(plain).unwrap_or_default();
        let seller = if tax.is_empty() {
            &self.supplier_name
        } else {
            &tax
        };
        let [scheme, id] = [&sender.scheme, &sender.id].map(|said| said.trim().to_lowercase());
        // As a list, so that no part can run into the next.
        serde_json::json!([scheme, id, seller, self.number, self.day]).to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftedLine {
    pub position: i64,
    pub name: String,
    pub qty: String,
    pub net_kurus: i64,
    pub vat_kurus: i64,
}

/// Read a received Peppol file into the parts a supplier invoice draft keeps.
///
/// Each is read where the norm puts it, or, for a file that leaves the group
/// around it out, directly under what it is said of.
pub fn draft(xml: &str) -> Result<Drafted> {
    let refused = |field: &str| AppError::new("edocument.peppol_bad_file").on_field(field);
    let root = xml::root(xml).ok_or_else(|| AppError::new("edocument.peppol_bad_file"))?;
    let supplier = root
        .first("AccountingSupplierParty")
        .ok_or_else(|| AppError::new("edocument.peppol_bad_file"))?;
    let supplier = supplier.first("Party").unwrap_or(supplier);
    let supplier_name = ["PartyLegalEntity/RegistrationName", "RegistrationName"]
        .iter()
        .chain(&["PartyName/Name", "Name"])
        .find_map(|path| supplier.said(path))
        .ok_or_else(|| refused("supplierName"))?;
    // A seller may have a second registration, which is not for VAT.
    let schemes = supplier.all("PartyTaxScheme");
    let supplier_tax = schemes
        .iter()
        .find(|scheme| scheme.said("TaxScheme/ID").as_deref() == Some("VAT"))
        .or_else(|| schemes.first())
        .and_then(|scheme| scheme.said("CompanyID"))
        .or_else(|| supplier.said("PartyLegalEntity/CompanyID"));
    let number = root.said("ID").ok_or_else(|| refused("number"))?;
    let day = root.said("IssueDate").ok_or_else(|| refused("day"))?;
    let currency = root
        .said("DocumentCurrencyCode")
        .unwrap_or_else(|| "EUR".into());
    let net = root
        .said("LegalMonetaryTotal/TaxExclusiveAmount")
        .or_else(|| root.said("TaxExclusiveAmount"))
        .ok_or_else(|| refused("net"))?;
    // The VAT may be said a second time in the seller's own currency (BT-111).
    let vats = root.all("TaxTotal/TaxAmount");
    let vat = vats
        .iter()
        .find(|vat| vat.attribute("currencyID").as_ref() == Some(&currency))
        .or_else(|| vats.first())
        .map(|vat| vat.text())
        .or_else(|| root.said("TaxAmount"))
        .ok_or_else(|| refused("vat"))?;
    let lines = lines(root)?;
    if lines.is_empty() {
        return Err(refused("lines"));
    }
    Ok(Drafted {
        supplier_name,
        supplier_tax,
        number,
        day,
        currency,
        net_kurus: money(net)?,
        vat_kurus: money(vat)?,
        uuid: root.said("UUID"),
        lines,
    })
}

/// The norm gives a line no VAT amount, only its rate; one that is there is read.
fn lines(root: Element<'_>) -> Result<Vec<DraftedLine>> {
    (1_i64..)
        .zip(root.all("InvoiceLine"))
        .map(|(index, line)| {
            let qty = line.said("InvoicedQuantity").unwrap_or_else(|| "1".into());
            if decimal(&qty).is_none() {
                return Err(AppError::new("edocument.peppol_bad_file").on_field("qty"));
            }
            Ok(DraftedLine {
                position: line
                    .said("ID")
                    .and_then(|text| text.parse::<i64>().ok())
                    .unwrap_or(index),
                name: line
                    .said("Item/Name")
                    .unwrap_or_else(|| "Peppol invoice".into()),
                qty,
                net_kurus: line.said("LineExtensionAmount").map_or(Ok(0), money)?,
                vat_kurus: line
                    .said("TaxTotal/TaxAmount")
                    .or_else(|| line.said("TaxAmount"))
                    .map_or(Ok(0), money)?,
            })
        })
        .collect()
}

/// Hundredths in every currency, which is all the file can carry: EN 16931's
/// BR-DEC rules, "The allowed maximum number of decimals for the Invoice line
/// net amount (BT-131) is 2", and the same for every total and VAT amount.
fn money(text: String) -> Result<i64> {
    minor(&text, 2).ok_or_else(|| AppError::new("edocument.peppol_bad_file").on_field("money"))
}

/// The response message a provider answered, read back into the product's own
/// words. Used by tests and by the screen.
pub fn message(status: &str, reason: Option<String>, at: DateTime<Utc>) -> ResponseMessage {
    ResponseMessage {
        document: String::new(),
        status: status.to_string(),
        reason,
        at: at.to_rfc3339(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as Wire, Deliver, Outgoing, Resolve};

    fn wire(
        status: u16,
        body: &str,
        seen: Arc<Mutex<Vec<Outgoing>>>,
    ) -> (Egress, Arc<Mutex<Vec<Outgoing>>>) {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let captured = seen.clone();
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(Wire { status, body }) })
        });
        (Egress::stand_in(resolve, send), seen)
    }

    fn participant(scheme: &str, id: &str) -> Participant {
        Participant {
            scheme: scheme.into(),
            id: id.into(),
        }
    }

    fn document() -> Document {
        Document {
            id: "doc-1".into(),
            sender: participant("0088", "8690000000017"),
            receiver: participant("0088", "8690000000024"),
            document_type: "invoice".into(),
            payload: b"<Invoice/>".to_vec(),
        }
    }

    #[tokio::test]
    async fn a_document_goes_once_with_its_participants_and_payload() -> Result<()> {
        let (egress, seen) = wire(
            200,
            r#"{"id":"AP-1","state":"sent"}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        let port = RestAccessPoint::at(
            egress,
            DEFAULT_BASE,
            Some("k-1".into()),
            Some("cert-1".into()),
        );
        let sent = port.send(&document()).await?;
        assert_eq!(sent.id, "AP-1");
        let calls = seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("json");
        assert_eq!(body["sender"]["scheme"], "0088");
        assert_eq!(body["receiver"]["id"], "8690000000024");
        let payload = base64::engine::general_purpose::STANDARD
            .decode(body["payload"].as_str().expect("payload"))
            .expect("bytes");
        assert_eq!(payload, b"<Invoice/>");
        assert!(
            calls[0]
                .headers
                .iter()
                .any(|(name, value)| name == "x-peppol-certificate" && value == "cert-1")
        );
        Ok(())
    }

    #[tokio::test]
    async fn received_documents_and_their_responses_are_read_back() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (egress, _) = wire(
            200,
            r#"{"documents":[{"id":"R-1","sender":{"scheme":"0088","id":"1"},"receiver":{"scheme":"0088","id":"2"},"documentType":"invoice","payload":"PFh0Lz4=","receivedAt":"2026-11-17T08:00:00Z"}]}"#,
            seen.clone(),
        );
        let port = RestAccessPoint::at(
            egress,
            DEFAULT_BASE,
            Some("k-1".into()),
            Some("cert-1".into()),
        );
        let got = port.receive(&participant("0088", "2")).await?;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].payload, b"<Xt/>");
        assert!(seen.lock().expect("seen")[0].url.contains("receiverId=2"));

        let seen = Arc::new(Mutex::new(Vec::new()));
        let (egress, _) = wire(
            200,
            r#"{"document":"R-1","status":"rejected","reason":"wrong buyer","at":"2026-11-17T09:00:00Z"}"#,
            seen.clone(),
        );
        let port = RestAccessPoint::at(
            egress,
            DEFAULT_BASE,
            Some("k-1".into()),
            Some("cert-1".into()),
        );
        let answer = port
            .respond(
                "R-1",
                &Response::Rejected {
                    reason: "wrong buyer".into(),
                },
            )
            .await?;
        assert_eq!(answer.status, "rejected");
        assert_eq!(answer.reason.as_deref(), Some("wrong buyer"));
        let body: serde_json::Value =
            serde_json::from_slice(&seen.lock().expect("seen")[0].body).expect("json");
        assert_eq!(body["status"], "rejected");
        assert_eq!(body["reason"], "wrong buyer");

        let (egress, _) = wire(
            200,
            r#"{"responses":[{"document":"R-1","status":"acknowledged","reason":null,"at":"2026-11-17T09:00:00Z"}]}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        let port = RestAccessPoint::at(
            egress,
            DEFAULT_BASE,
            Some("k-1".into()),
            Some("cert-1".into()),
        );
        let all = port.responses("R-1").await?;
        assert_eq!(all[0].status, "acknowledged");
        Ok(())
    }

    /// A document whose bytes do not come out is still one of the answer's: it
    /// is kept as one nobody can read, and the ones behind it arrive.
    #[tokio::test]
    async fn a_payload_that_is_no_base64_does_not_stop_the_answer() -> Result<()> {
        let one = |id: &str, payload: &str| {
            format!(
                r#"{{"id":"{id}","sender":{{"scheme":"0088","id":"1"}},"receiver":{{"scheme":"0088","id":"2"}},"documentType":"invoice","payload":"{payload}"}}"#
            )
        };
        let body = format!(
            r#"{{"documents":[{},{}]}}"#,
            one("R-1", "***"),
            one("R-2", "PFh0Lz4=")
        );
        let (egress, _) = wire(200, &body, Arc::new(Mutex::new(Vec::new())));
        let port = RestAccessPoint::at(
            egress,
            DEFAULT_BASE,
            Some("k-1".into()),
            Some("cert-1".into()),
        );
        let got = port.receive(&participant("0088", "2")).await?;
        let payloads: Vec<&[u8]> = got.iter().map(|one| one.payload.as_slice()).collect();
        assert_eq!(payloads, [&b""[..], b"<Xt/>"]);
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_certificate_or_key_makes_no_call() -> Result<()> {
        let (egress, seen) = wire(200, "{}", Arc::new(Mutex::new(Vec::new())));
        let port = RestAccessPoint::at(egress, DEFAULT_BASE, Some("k-1".into()), None);
        assert_eq!(
            port.send(&document())
                .await
                .expect_err("no certificate")
                .code,
            "edocument.peppol_no_certificate"
        );
        assert!(seen.lock().expect("seen").is_empty());

        let (egress, seen) = wire(200, "{}", Arc::new(Mutex::new(Vec::new())));
        let port = RestAccessPoint::at(egress, DEFAULT_BASE, None, Some("cert-1".into()));
        assert_eq!(
            port.receive(&participant("0088", "2"))
                .await
                .expect_err("no key")
                .code,
            "edocument.peppol_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty());
        Ok(())
    }

    #[test]
    fn a_peppol_file_lands_as_a_supplier_invoice_draft() -> Result<()> {
        let xml = r#"<Invoice><cbc:ID>PP-1</cbc:ID><cbc:IssueDate>2026-11-16</cbc:IssueDate><cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode><cbc:TaxExclusiveAmount>100.00</cbc:TaxExclusiveAmount><cbc:TaxAmount>20.00</cbc:TaxAmount><cac:AccountingSupplierParty><cbc:RegistrationName>Acme GmbH</cbc:RegistrationName><cac:PartyTaxScheme><cbc:CompanyID>DE123</cbc:CompanyID></cac:PartyTaxScheme></cac:AccountingSupplierParty><cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity>2</cbc:InvoicedQuantity><cbc:LineExtensionAmount>100.00</cbc:LineExtensionAmount><cbc:TaxAmount>20.00</cbc:TaxAmount><cac:Item><cbc:Name>A chair</cbc:Name></cac:Item></cac:InvoiceLine></Invoice>"#;
        let drafted = draft(xml)?;
        assert_eq!(drafted.number, "PP-1");
        assert_eq!(drafted.supplier_name, "Acme GmbH");
        assert_eq!(drafted.supplier_tax.as_deref(), Some("DE123"));
        assert_eq!(drafted.net_kurus, 10_000);
        assert_eq!(drafted.vat_kurus, 2_000);
        assert_eq!(drafted.lines.len(), 1);
        assert_eq!(drafted.lines[0].name, "A chair");
        assert_eq!(drafted.lines[0].qty, "2");
        Ok(())
    }

    #[test]
    fn a_rejection_carries_its_reason() {
        let answer = Response::Rejected {
            reason: "wrong buyer".into(),
        };
        assert_eq!(answer.status(), "rejected");
        assert_eq!(answer.reason(), Some("wrong buyer"));
        let at = DateTime::parse_from_rfc3339("2026-11-17T09:00:00Z")
            .expect("an instant")
            .with_timezone(&Utc);
        let message = message("accepted", None, at);
        assert_eq!(message.status, "accepted");
        assert_eq!(message.at, "2026-11-17T09:00:00+00:00");
    }
}
