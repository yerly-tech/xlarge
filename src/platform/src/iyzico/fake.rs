//! An iyzico that lives in this process, for the tests (spec 171).
//!
//! It speaks the same initialize, retrieve and webhook V3 as the live
//! client, on the sandbox and live hosts, and never reaches the network.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::egress::{Answer, Deliver, Egress, Outgoing, Resolve};
use crate::error::{AppError, Result};

use super::{
    Buyer, Checkout, INIT_PATH, Keys, LIVE_HOST, RETRIEVE_PATH, SANDBOX_HOST, amount_kurus,
    amount_string, authorization_ok, webhook_signature,
};

struct Held {
    conversation_id: String,
    amount_kurus: i64,
    status: String,
    opened: u64,
    /// What was paid, when it is not what was asked.
    paid_kurus: Option<i64>,
    fraud_status: Option<i64>,
    asked: usize,
}

struct Inner {
    keys: Keys,
    by_token: HashMap<String, Held>,
    next: u64,
}

impl Inner {
    /// The last page opened for this conversation, or no token.
    fn token_for(&self, conversation: &str) -> String {
        self.by_token
            .iter()
            .filter(|(_, page)| page.conversation_id == conversation)
            .max_by_key(|(_, page)| page.opened)
            .map(|(token, _)| token.clone())
            .unwrap_or_default()
    }
}

/// A buyer with this surname gets no answer when a page is asked for.
pub const UNANSWERED: &str = "Unanswered";

/// The fake. One pair of keys, and the checkouts it has seen.
pub struct Fake {
    inner: Arc<Mutex<Inner>>,
}

impl Fake {
    pub fn new(api_key: &str, secret: &str) -> Result<Self> {
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                keys: Keys::new(api_key, secret)?,
                by_token: HashMap::new(),
                next: 1,
            })),
        })
    }

    pub fn keys(&self) -> Keys {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.keys.clone()
    }

    /// Set the next retrieval result for one page.
    pub fn set_status(&self, token: &str, status: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .by_token
            .get_mut(token)
            .expect("initialized page")
            .status = status.into();
    }

    /// Set iyzico's `fraudStatus` for one page: 1 unless set, 0 while it is
    /// looked at, then 2 or -1. None leaves the field out.
    pub fn set_fraud(&self, token: &str, fraud_status: Option<i64>) {
        self.change(token, |page| page.fraud_status = fraud_status);
    }

    /// Another amount was paid on this page than was asked for.
    pub fn set_paid(&self, token: &str, kurus: i64) {
        self.change(token, |page| page.paid_kurus = Some(kurus));
    }

    fn change(&self, token: &str, with: impl FnOnce(&mut Held)) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        with(inner.by_token.get_mut(token).expect("initialized page"));
    }

    /// iyzico's own number for the payment on this page.
    pub fn payment_id(&self, token: &str) -> String {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        number_of(inner.by_token.get(token).expect("initialized page")).to_string()
    }

    /// How often this page was asked about.
    pub fn asked(&self, token: &str) -> usize {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.by_token.get(token).map_or(0, |page| page.asked)
    }

    /// The token of the last page opened for this conversation, as its notice
    /// carries it. None opened: empty.
    pub fn token_for(&self, conversation: &str) -> String {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.token_for(conversation)
    }

    pub fn pages_for(&self, conversation: &str) -> usize {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .by_token
            .values()
            .filter(|page| page.conversation_id == conversation)
            .count()
    }

    /// The conversation iyzico stored for this checkout token, if it saw it.
    pub fn conversation_of(&self, token: &str) -> Option<String> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner
            .by_token
            .get(token)
            .map(|held| held.conversation_id.clone())
    }

    /// `X-IYZ-SIGNATURE-V3` for this payment, signed with the fake's secret.
    pub fn webhook_header(
        &self,
        event_type: &str,
        payment_id: &str,
        conversation_id: &str,
        status: &str,
    ) -> String {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        webhook_signature(
            inner.keys.secret(),
            event_type,
            payment_id,
            &inner.token_for(conversation_id),
            conversation_id,
            status,
        )
    }

    /// The egress the live client talks to: only iyzico's two hosts, answered
    /// here.
    pub fn egress(&self) -> Egress {
        Egress::stand_in(resolve(), send(self.inner.clone()))
    }
}

fn number_of(page: &Held) -> u64 {
    24_478_000 + page.opened
}

fn resolve() -> Resolve {
    Arc::new(|host: String| {
        Box::pin(async move {
            if host == SANDBOX_HOST || host == LIVE_HOST {
                Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))])
            } else {
                Err(AppError::new("egress.name_not_found").on_field("url"))
            }
        })
    })
}

fn send(inner: Arc<Mutex<Inner>>) -> Deliver {
    Arc::new(move |outgoing: Outgoing| {
        let inner = inner.clone();
        Box::pin(async move { answer(&inner, outgoing) })
    })
}

fn answer(inner: &Arc<Mutex<Inner>>, outgoing: Outgoing) -> Result<Answer> {
    if outgoing.host != SANDBOX_HOST && outgoing.host != LIVE_HOST {
        return Err(AppError::new("iyzico.not_ours"));
    }
    if outgoing.method != "POST" {
        return Err(AppError::new("iyzico.refused"));
    }
    let path = path_of(&outgoing.url);
    let header = outgoing
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.as_str())
        .unwrap_or("");
    let keys = {
        let held = inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.keys.clone()
    };
    if !authorization_ok(&keys, header, path, &outgoing.body) {
        tracing::info!("iyzico fake refused a signature");
        return Ok(json_answer(401, json!({ "status": "failure" })));
    }
    match path {
        INIT_PATH => initialize(inner, &outgoing.body),
        RETRIEVE_PATH => retrieve(inner, &outgoing.body),
        _ => Ok(json_answer(404, json!({ "status": "failure" }))),
    }
}

fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    rest.find('/').map(|at| &rest[at..]).unwrap_or("/")
}

fn initialize(inner: &Arc<Mutex<Inner>>, body: &[u8]) -> Result<Answer> {
    let asked: Value = serde_json::from_slice(body).map_err(|_| AppError::new("iyzico.refused"))?;
    let conversation_id = asked
        .get("conversationId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    let paid = asked
        .get("paidPrice")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    let amount_kurus = amount_kurus(paid)?;
    // The page is not opened, and the caller hears nothing.
    if asked.pointer("/buyer/surname").and_then(Value::as_str) == Some(UNANSWERED) {
        return Err(AppError::new("egress.name_not_found"));
    }
    let mut held = inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let n = held.next;
    held.next += 1;
    let token = format!("tok-{n}");
    held.by_token.insert(
        token.clone(),
        Held {
            conversation_id: conversation_id.to_string(),
            amount_kurus,
            status: "SUCCESS".into(),
            opened: n,
            paid_kurus: None,
            fraud_status: Some(1),
            asked: 0,
        },
    );
    Ok(json_answer(
        200,
        json!({
            "status": "success",
            "token": token,
            "tokenExpireTime": 1800,
            "paymentPageUrl": format!("https://sandbox-cpp.iyzipay.com/{token}"),
        }),
    ))
}

fn retrieve(inner: &Arc<Mutex<Inner>>, body: &[u8]) -> Result<Answer> {
    let asked: Value = serde_json::from_slice(body).map_err(|_| AppError::new("iyzico.refused"))?;
    let token = asked
        .get("token")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    let mut held = inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // As iyzico words it for a token it never gave.
    let Some(row) = held.by_token.get_mut(token) else {
        return Ok(json_answer(
            200,
            json!({ "status": "failure", "errorCode": "5124" }),
        ));
    };
    row.asked += 1;
    if row.status == "OFFLINE" {
        return Err(AppError::new("egress.name_not_found"));
    }
    // As iyzico words them: a page nobody finished, one it does not know, and
    // a card the bank turned down.
    let failure = match row.status.as_str() {
        "UNPAID" => Some("5122"),
        "UNKNOWN" => Some("5124"),
        "DECLINED" => Some("10051"),
        "WRONG_KEYS" => Some("1000"),
        _ => None,
    };
    if let Some(code) = failure {
        return Ok(json_answer(
            200,
            json!({ "status": "failure", "errorCode": code }),
        ));
    }
    if row.status == "EXPIRED" {
        return Ok(json_answer(
            200,
            json!({
                "status": "success", "paymentStatus": "EXPIRED",
                "conversationId": row.conversation_id, "token": token,
            }),
        ));
    }
    // A number, as iyzico writes it.
    let paid: Value =
        serde_json::from_str(&amount_string(row.paid_kurus.unwrap_or(row.amount_kurus))?)
            .map_err(|_| AppError::new("iyzico.refused"))?;
    // The conversation is the question's own, said back; the basket is the
    // page's.
    let conversation = asked.get("conversationId").cloned().unwrap_or_default();
    let mut said = json!({
        "status": "success",
        "paymentStatus": row.status,
        "conversationId": conversation,
        "basketId": row.conversation_id,
        "paymentId": number_of(row).to_string(),
        "currency": "TRY",
        "paidPrice": paid,
        "token": token,
    });
    if let Some(fraud_status) = row.fraud_status {
        said["fraudStatus"] = fraud_status.into();
    }
    Ok(json_answer(200, said))
}

fn json_answer(status: u16, body: Value) -> Answer {
    Answer {
        status,
        body: serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec()),
    }
}

impl Fake {
    /// A buyer the form will accept, for tests.
    pub fn buyer() -> Buyer {
        Buyer {
            id: "ws-1".into(),
            name: "Ada".into(),
            surname: "Yilmaz".into(),
            email: "ada@example.com".into(),
            identity_number: "11111111111".into(),
            address: "Somewhere".into(),
            city: "Istanbul".into(),
            country: "Turkey".into(),
            zip: "34000".into(),
            ip: "203.0.113.10".into(),
        }
    }

    pub fn checkout(conversation_id: &str, amount_kurus: i64) -> Checkout {
        Checkout {
            conversation_id: conversation_id.into(),
            amount_kurus,
            callback_url: "https://xl.yerly.app/pay/back".into(),
            buyer: Self::buyer(),
        }
    }
}
