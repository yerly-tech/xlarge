//! Hosted-checkout adapters behind this module's port (spec 192, payment
//! providers).
//!
//! PayPal, Adyen, Mollie, Stripe Checkout, PayTR and Param each speak their
//! own start, refund and signed webhook. Every call goes through the server's
//! own egress; a test wires a fake and opens no socket. A missing key refuses
//! before the egress is reached. Money crosses as whole kuruş, never a float,
//! and a signature is checked over the raw bytes before anything moves.

use std::future::Future;
use std::pin::Pin;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use xlarge_platform::egress::{self, Answer, Egress};
use xlarge_platform::error::{AppError, Result};

/// One hosted checkout to open.
#[derive(Debug, Clone, Default)]
pub struct Order {
    pub amount_kurus: i64,
    pub currency: String,
    pub reference: String,
    pub description: String,
    pub return_url: String,
    pub merchant: String,
    pub email: String,
    pub ip: String,
}

/// What the provider opened. `reference` is the provider's own id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub reference: String,
    pub state: String,
    pub url: String,
}

/// Give part or all of one payment back.
#[derive(Debug, Clone, Default)]
pub struct Refund {
    pub reference: String,
    pub amount_kurus: i64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refunded {
    pub reference: String,
    pub amount_kurus: i64,
    pub state: String,
}

/// What a signed notice says. The amount is whole kuruş.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub reference: String,
    pub amount_kurus: i64,
    pub currency: String,
    pub state: String,
}

/// Start, refund and check a signed notice. A host or a test wires one.
pub trait Hosted: Send + Sync {
    fn name(&self) -> &'static str;
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>>;
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>>;
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    PayPal,
    Adyen,
    Mollie,
    Stripe,
    PayTr,
    Param,
}

/// One provider's addresses, key and signing secret.
pub struct Adapter {
    shape: Shape,
    base: String,
    key: Option<String>,
    secret: Option<String>,
    egress: Egress,
}

impl Adapter {
    pub fn at(shape: Shape, egress: Egress, base: impl Into<String>, key: Option<String>) -> Self {
        let key = key
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Self {
            shape,
            base: base.into().trim_end_matches('/').to_string(),
            secret: key.clone(),
            key,
            egress,
        }
    }

    fn key(&self) -> Result<&str> {
        self.key
            .as_deref()
            .ok_or_else(|| AppError::new("payment.provider_no_key").on_field("key"))
    }

    fn secret(&self) -> Result<&str> {
        self.secret
            .as_deref()
            .ok_or_else(|| AppError::new("payment.provider_no_key").on_field("key"))
    }

    fn money(&self, amount_kurus: i64, currency: &str) -> Result<String> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(crate::cards::kurus_words(amount_kurus, currency))
    }

    async fn call(
        &self,
        method: &'static str,
        path: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Answer> {
        let key = self.key()?;
        let mut headers = headers;
        match self.shape {
            Shape::PayPal | Shape::Mollie | Shape::Stripe | Shape::Param => {
                headers.push(("authorization".into(), format!("Bearer {key}")));
            }
            Shape::Adyen => headers.push(("x-api-key".into(), key.to_string())),
            Shape::PayTr => {}
        }
        headers.push(("user-agent".into(), "xlarge-erp".into()));
        self.egress
            .call(method, &format!("{}{}", self.base, path), headers, body)
            .await
    }

    async fn start_order(&self, order: &Order) -> Result<Started> {
        if order.reference.trim().is_empty() || order.currency.trim().len() != 3 {
            return Err(AppError::new("payment.cannot_move").on_field("reference"));
        }
        match self.shape {
            Shape::PayPal => {
                let body = json!({
                    "intent": "CAPTURE",
                    "purchase_units": [{
                        "reference_id": order.reference,
                        "amount": {
                            "currency_code": order.currency,
                            "value": self.money(order.amount_kurus, &order.currency)?
                        }
                    }]
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        "/v2/checkout/orders",
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Started {
                    reference: row.id,
                    state: row.status.unwrap_or_else(|| "created".into()),
                    url: String::new(),
                })
            }
            Shape::Adyen => {
                let body = json!({
                    "reference": order.reference,
                    "amount": { "value": order.amount_kurus, "currency": order.currency },
                    "merchantAccount": order.merchant,
                    "returnUrl": order.return_url
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        "/v1/payments",
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: AdyenRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Started {
                    reference: row.psp_reference,
                    state: row.result_code.unwrap_or_else(|| "received".into()),
                    url: row.action.and_then(|action| action.url).unwrap_or_default(),
                })
            }
            Shape::Mollie => {
                let body = json!({
                    "amount": {
                        "currency": order.currency,
                        "value": self.money(order.amount_kurus, &order.currency)?
                    },
                    "description": order.description,
                    "redirectUrl": order.return_url,
                    "metadata": { "reference": order.reference }
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        "/v2/payments",
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: MollieRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Started {
                    reference: row.id,
                    state: row.status,
                    url: row
                        .links
                        .and_then(|links| links.checkout)
                        .map(|checkout| checkout.href)
                        .unwrap_or_default(),
                })
            }
            Shape::Stripe => {
                let form = form(&[
                    ("mode", "payment"),
                    ("success_url", order.return_url.as_str()),
                    ("client_reference_id", order.reference.as_str()),
                    (
                        "line_items[0][price_data][currency]",
                        order.currency.to_ascii_lowercase().as_str(),
                    ),
                    (
                        "line_items[0][price_data][unit_amount]",
                        &order.amount_kurus.to_string(),
                    ),
                    ("line_items[0][quantity]", "1"),
                ]);
                let answer = self
                    .call(
                        "POST",
                        "/v1/checkout/sessions",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        form.into_bytes(),
                    )
                    .await?;
                let row: UrlRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Started {
                    reference: row.id,
                    state: row.status.unwrap_or_else(|| "open".into()),
                    url: row.url.unwrap_or_default(),
                })
            }
            Shape::PayTr => {
                let fields = [
                    ("merchant_id", order.merchant.as_str()),
                    ("user_ip", order.ip.as_str()),
                    ("merchant_oid", order.reference.as_str()),
                    ("email", order.email.as_str()),
                    ("payment_amount", &order.amount_kurus.to_string()),
                    ("payment_type", "card"),
                    ("installment_count", "0"),
                    ("currency", order.currency.as_str()),
                    ("test_mode", "1"),
                    ("nonce", order.reference.as_str()),
                ];
                let joined: String = fields
                    .iter()
                    .map(|(_, value)| *value)
                    .collect::<Vec<_>>()
                    .join("");
                let hash = base64::engine::general_purpose::STANDARD.encode(egress::hmac_sha256(
                    self.secret()?.as_bytes(),
                    joined.as_bytes(),
                ));
                let mut all = fields.to_vec();
                let hash_owned = hash;
                all.push(("hash", hash_owned.as_str()));
                let answer = self
                    .call(
                        "POST",
                        "/odeme/api/get-token",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        form(&all).into_bytes(),
                    )
                    .await?;
                let row: PayTrRow = read(&answer, "payment.provider_bad_answer")?;
                if row.status.as_deref() != Some("success") {
                    return Err(AppError::new("payment.provider_refused"));
                }
                let token = row
                    .token
                    .ok_or_else(|| AppError::new("payment.provider_bad_answer"))?;
                Ok(Started {
                    reference: token.clone(),
                    state: "created".into(),
                    url: format!("{}/odeme/guvenli/{}", self.base, token),
                })
            }
            Shape::Param => {
                let body = json!({
                    "reference": order.reference,
                    "amount": order.amount_kurus,
                    "currency": order.currency,
                    "callbackUrl": order.return_url
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        "/api/v1/payment",
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Started {
                    reference: row.id,
                    state: row.status.unwrap_or_else(|| "created".into()),
                    url: row.url.unwrap_or_default(),
                })
            }
        }
    }

    async fn refund_payment(&self, refund: &Refund) -> Result<Refunded> {
        if refund.reference.trim().is_empty() || refund.amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        match self.shape {
            Shape::PayPal => {
                let body = json!({
                    "amount": {
                        "currency_code": refund.currency,
                        "value": self.money(refund.amount_kurus, &refund.currency)?
                    }
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        &format!("/v2/payments/captures/{}/refund", refund.reference),
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: row.status.unwrap_or_else(|| "refunded".into()),
                })
            }
            Shape::Adyen => {
                let body = json!({
                    "amount": { "value": refund.amount_kurus, "currency": refund.currency },
                    "reference": refund.reference
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        &format!("/v1/payments/{}/refunds", refund.reference),
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: "refunded".into(),
                })
            }
            Shape::Mollie => {
                let body = json!({
                    "amount": {
                        "currency": refund.currency,
                        "value": self.money(refund.amount_kurus, &refund.currency)?
                    }
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        &format!("/v2/payments/{}/refunds", refund.reference),
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: row.status.unwrap_or_else(|| "refunded".into()),
                })
            }
            Shape::Stripe => {
                let form = form(&[
                    ("payment_intent", refund.reference.as_str()),
                    ("amount", &refund.amount_kurus.to_string()),
                ]);
                let answer = self
                    .call(
                        "POST",
                        "/v1/refunds",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        form.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: row.status.unwrap_or_else(|| "refunded".into()),
                })
            }
            Shape::PayTr => {
                let joined = format!("{}{}", refund.reference, refund.amount_kurus);
                let hash = base64::engine::general_purpose::STANDARD.encode(egress::hmac_sha256(
                    self.secret()?.as_bytes(),
                    joined.as_bytes(),
                ));
                let answer = self
                    .call(
                        "POST",
                        "/odeme/api/refund",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        form(&[
                            ("merchant_oid", refund.reference.as_str()),
                            ("amount", &refund.amount_kurus.to_string()),
                            ("hash", hash.as_str()),
                        ])
                        .into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: row.status.unwrap_or_else(|| "refunded".into()),
                })
            }
            Shape::Param => {
                let body = json!({
                    "reference": refund.reference,
                    "amount": refund.amount_kurus,
                    "currency": refund.currency
                })
                .to_string();
                let answer = self
                    .call(
                        "POST",
                        "/api/v1/refund",
                        vec![("content-type".into(), "application/json".into())],
                        body.into_bytes(),
                    )
                    .await?;
                let row: IdRow = read(&answer, "payment.provider_bad_answer")?;
                Ok(Refunded {
                    reference: row.id,
                    amount_kurus: refund.amount_kurus,
                    state: row.status.unwrap_or_else(|| "refunded".into()),
                })
            }
        }
    }

    fn check_webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        let header = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        };
        let secret = self.secret()?;
        let valid = match self.shape {
            Shape::Stripe => {
                let Some(raw) = header("stripe-signature") else {
                    return Err(AppError::new("payment.bad_signature"));
                };
                let mut timestamp = None;
                let mut signature = None;
                for part in raw.split(',') {
                    if let Some(value) = part.strip_prefix("t=") {
                        timestamp = Some(value);
                    } else if let Some(value) = part.strip_prefix("v1=") {
                        signature = Some(value);
                    }
                }
                let (Some(timestamp), Some(signature)) = (timestamp, signature) else {
                    return Err(AppError::new("payment.bad_signature"));
                };
                let signed = egress::hmac_sha256(
                    secret.as_bytes(),
                    format!("{timestamp}.{}", String::from_utf8_lossy(body)).as_bytes(),
                );
                hex::encode(signed) == signature
            }
            Shape::PayTr => {
                let Some(raw) = header("x-paytr-hash") else {
                    return Err(AppError::new("payment.bad_signature"));
                };
                let signed = base64::engine::general_purpose::STANDARD
                    .encode(egress::hmac_sha256(secret.as_bytes(), body));
                signed == raw
            }
            Shape::PayPal | Shape::Adyen | Shape::Mollie | Shape::Param => {
                let name = match self.shape {
                    Shape::PayPal => "paypal-transmission-sig",
                    Shape::Adyen => "x-adyen-hmacsignature",
                    Shape::Mollie => "x-mollie-signature",
                    Shape::Param => "x-param-signature",
                    _ => unreachable!(),
                };
                let Some(raw) = header(name) else {
                    return Err(AppError::new("payment.bad_signature"));
                };
                hex::encode(egress::hmac_sha256(secret.as_bytes(), body)) == raw
            }
        };
        if !valid {
            return Err(AppError::new("payment.bad_signature"));
        }
        let notice: Notice = serde_json::from_slice(body)
            .map_err(|_| AppError::new("payment.provider_bad_answer"))?;
        if notice.reference.trim().is_empty() || notice.amount_kurus < 0 {
            return Err(AppError::new("payment.provider_bad_answer"));
        }
        let state = match notice.status.to_ascii_lowercase().as_str() {
            "paid" | "succeeded" | "success" | "authorised" | "authorized" | "captured" => "done",
            _ => "failed",
        };
        Ok(Event {
            reference: notice.reference,
            amount_kurus: notice.amount_kurus,
            currency: notice.currency,
            state: state.into(),
        })
    }
}

impl Hosted for Adapter {
    fn name(&self) -> &'static str {
        match self.shape {
            Shape::PayPal => "paypal",
            Shape::Adyen => "adyen",
            Shape::Mollie => "mollie",
            Shape::Stripe => "stripe",
            Shape::PayTr => "paytr",
            Shape::Param => "param",
        }
    }

    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        Box::pin(async move { self.start_order(order).await })
    }

    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        Box::pin(async move { self.refund_payment(refund).await })
    }

    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.check_webhook(headers, body)
    }
}

/// PayPal.
pub struct PayPal(pub Adapter);
impl Hosted for PayPal {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

/// Adyen.
pub struct Adyen(pub Adapter);
/// Mollie.
pub struct Mollie(pub Adapter);
/// Stripe Checkout.
pub struct StripeCheckout(pub Adapter);
/// PayTR.
pub struct PayTr(pub Adapter);
/// Param.
pub struct Param(pub Adapter);

impl Hosted for Adyen {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

impl Hosted for Mollie {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

impl Hosted for StripeCheckout {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

impl Hosted for PayTr {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

impl Hosted for Param {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn start<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Started>> + Send + 'a>> {
        self.0.start(order)
    }
    fn refund<'a>(
        &'a self,
        refund: &'a Refund,
    ) -> Pin<Box<dyn Future<Output = Result<Refunded>> + Send + 'a>> {
        self.0.refund(refund)
    }
    fn webhook(&self, headers: &[(String, String)], body: &[u8]) -> Result<Event> {
        self.0.webhook(headers, body)
    }
}

fn form(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn read<T: for<'de> Deserialize<'de>>(answer: &Answer, code: &str) -> Result<T> {
    if !(200..300).contains(&answer.status) {
        return Err(
            AppError::new("payment.provider_refused").with("status", answer.status.to_string())
        );
    }
    serde_json::from_slice(&answer.body).map_err(|_| AppError::new(code))
}

#[derive(Deserialize)]
struct IdRow {
    #[serde(
        alias = "id",
        alias = "pspReference",
        alias = "token",
        alias = "refundId"
    )]
    id: String,
    #[serde(default, alias = "resultCode", alias = "status")]
    status: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct AdyenRow {
    #[serde(rename = "pspReference")]
    psp_reference: String,
    #[serde(default, rename = "resultCode")]
    result_code: Option<String>,
    #[serde(default)]
    action: Option<AdyenAction>,
}

#[derive(Deserialize)]
struct AdyenAction {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct MollieRow {
    id: String,
    status: String,
    #[serde(default, rename = "_links")]
    links: Option<MollieLinks>,
}

#[derive(Deserialize)]
struct MollieLinks {
    #[serde(default)]
    checkout: Option<Href>,
}

#[derive(Deserialize)]
struct Href {
    href: String,
}

#[derive(Deserialize)]
struct UrlRow {
    id: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct PayTrRow {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Deserialize)]
struct Notice {
    reference: String,
    amount_kurus: i64,
    currency: String,
    status: String,
}

/// The six adapters this build carries.
pub fn all(egress: Egress, base: impl Into<String>, key: Option<String>) -> Vec<Box<dyn Hosted>> {
    let base = base.into();
    vec![
        Box::new(PayPal(Adapter::at(
            Shape::PayPal,
            egress.clone(),
            base.clone(),
            key.clone(),
        ))),
        Box::new(Adyen(Adapter::at(
            Shape::Adyen,
            egress.clone(),
            base.clone(),
            key.clone(),
        ))),
        Box::new(Mollie(Adapter::at(
            Shape::Mollie,
            egress.clone(),
            base.clone(),
            key.clone(),
        ))),
        Box::new(StripeCheckout(Adapter::at(
            Shape::Stripe,
            egress.clone(),
            base.clone(),
            key.clone(),
        ))),
        Box::new(PayTr(Adapter::at(
            Shape::PayTr,
            egress.clone(),
            base.clone(),
            key.clone(),
        ))),
        Box::new(Param(Adapter::at(Shape::Param, egress, base, key))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as Reply, Deliver, Outgoing, Resolve};

    fn named(shape: Shape) -> (Box<dyn Hosted>, Arc<Mutex<Vec<Outgoing>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = seen.clone();
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing.clone());
            let body = match outgoing.url.rsplit('/').next().unwrap_or("") {
                "orders" | "captures" => br#"{"id":"pp-1","status":"created"}"#.to_vec(),
                "payments" if outgoing.url.contains("/v2/") => {
                    br#"{"id":"mo-1","status":"open","_links":{"checkout":{"href":"https://pay.example/mo-1"}}}"#.to_vec()
                }
                "payments" => br#"{"pspReference":"ad-1","resultCode":"Received"}"#.to_vec(),
                "sessions" => br#"{"id":"cs-1","url":"https://checkout.example/cs-1"}"#.to_vec(),
                "get-token" => br#"{"status":"success","token":"pt-1"}"#.to_vec(),
                _ if outgoing.url.ends_with("/refund") || outgoing.url.ends_with("/refunds") => {
                    br#"{"id":"rf-1","status":"refunded"}"#.to_vec()
                }
                _ => br#"{"id":"pa-1","status":"created"}"#.to_vec(),
            };
            Box::pin(async move { Ok(Reply { status: 200, body }) })
        });
        let adapter: Box<dyn Hosted> = match shape {
            Shape::PayPal => Box::new(PayPal(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
            Shape::Adyen => Box::new(Adyen(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
            Shape::Mollie => Box::new(Mollie(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
            Shape::Stripe => Box::new(StripeCheckout(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
            Shape::PayTr => Box::new(PayTr(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
            Shape::Param => Box::new(Param(Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            ))),
        };
        (adapter, seen)
    }

    fn order() -> Order {
        Order {
            amount_kurus: 1234,
            currency: "TRY".into(),
            reference: "order-1".into(),
            description: "Credits".into(),
            return_url: "https://acme.example/back".into(),
            merchant: "acme".into(),
            email: "buyer@acme.example".into(),
            ip: "93.184.216.34".into(),
        }
    }

    #[tokio::test]
    async fn every_adapter_starts_and_refunds_through_the_fake() -> Result<()> {
        for (shape, path, header) in [
            (Shape::PayPal, "/v2/checkout/orders", "authorization"),
            (Shape::Adyen, "/v1/payments", "x-api-key"),
            (Shape::Mollie, "/v2/payments", "authorization"),
            (Shape::Stripe, "/v1/checkout/sessions", "authorization"),
            (Shape::PayTr, "/odeme/api/get-token", "content-type"),
            (Shape::Param, "/api/v1/payment", "authorization"),
        ] {
            let (adapter, seen) = named(shape);
            let started = adapter.start(&order()).await?;
            assert!(!started.reference.is_empty(), "{}", adapter.name());
            {
                let calls = seen.lock().expect("seen");
                assert!(calls[0].url.ends_with(path), "{}", calls[0].url);
                assert!(
                    calls[0].headers.iter().any(|(name, _)| name == header),
                    "{}: {:?}",
                    adapter.name(),
                    calls[0].headers
                );
            }
            let refunded = adapter
                .refund(&Refund {
                    reference: started.reference.clone(),
                    amount_kurus: 500,
                    currency: "TRY".into(),
                })
                .await?;
            assert_eq!(refunded.amount_kurus, 500, "{}", adapter.name());
            {
                let calls = seen.lock().expect("seen");
                assert!(
                    calls[1].url.contains("refund"),
                    "{}: {}",
                    adapter.name(),
                    calls[1].url
                );
            }
        }
        Ok(())
    }

    /// PayPal and Mollie take the amount as words, in major units at the
    /// places the currency is written to: an amount in yen has no point, one
    /// in dinars has three places behind it.
    #[tokio::test]
    async fn an_amount_is_written_at_the_places_of_its_currency() -> Result<()> {
        crate::wire_test_places();
        for (currency, words) in [("JPY", "1234"), ("KWD", "1.234"), ("TRY", "12.34")] {
            for (shape, started_at) in [
                (Shape::PayPal, "/purchase_units/0/amount/value"),
                (Shape::Mollie, "/amount/value"),
            ] {
                let (adapter, seen) = named(shape);
                let asked = Order {
                    currency: currency.into(),
                    ..order()
                };
                let started = adapter.start(&asked).await?;
                adapter
                    .refund(&Refund {
                        reference: started.reference,
                        amount_kurus: 1234,
                        currency: currency.into(),
                    })
                    .await?;
                let calls = seen.lock().expect("seen");
                for (call, at) in calls.iter().zip([started_at, "/amount/value"]) {
                    let body: serde_json::Value =
                        serde_json::from_slice(&call.body).expect("a JSON body");
                    assert_eq!(
                        body.pointer(at).and_then(serde_json::Value::as_str),
                        Some(words),
                        "{currency}: {body}"
                    );
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_call() -> Result<()> {
        for shape in [
            Shape::PayPal,
            Shape::Adyen,
            Shape::Mollie,
            Shape::Stripe,
            Shape::PayTr,
            Shape::Param,
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let captured = seen.clone();
            let resolve: Resolve =
                Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
            let send: Deliver = Arc::new(move |outgoing| {
                captured.lock().expect("seen").push(outgoing);
                Box::pin(async {
                    Ok(Reply {
                        status: 200,
                        body: b"{}".to_vec(),
                    })
                })
            });
            let adapter = Adapter::at(
                shape,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                None,
            );
            assert_eq!(
                adapter.start(&order()).await.expect_err("no key").code,
                "payment.provider_no_key"
            );
            assert!(seen.lock().expect("seen").is_empty());
        }
        Ok(())
    }

    #[test]
    fn every_adapter_checks_its_own_signature() {
        let body = br#"{"reference":"p-1","amount_kurus":1234,"currency":"TRY","status":"paid"}"#;
        let secret = "secret";
        for (shape, header, signature) in [
            (
                Shape::PayPal,
                "paypal-transmission-sig",
                hex::encode(egress::hmac_sha256(secret.as_bytes(), body)),
            ),
            (
                Shape::Adyen,
                "x-adyen-hmacsignature",
                hex::encode(egress::hmac_sha256(secret.as_bytes(), body)),
            ),
            (
                Shape::Mollie,
                "x-mollie-signature",
                hex::encode(egress::hmac_sha256(secret.as_bytes(), body)),
            ),
            (
                Shape::Stripe,
                "stripe-signature",
                format!(
                    "t=1,v1={}",
                    hex::encode(egress::hmac_sha256(
                        secret.as_bytes(),
                        format!("1.{}", String::from_utf8_lossy(body)).as_bytes()
                    ))
                ),
            ),
            (
                Shape::PayTr,
                "x-paytr-hash",
                base64::engine::general_purpose::STANDARD
                    .encode(egress::hmac_sha256(secret.as_bytes(), body)),
            ),
            (
                Shape::Param,
                "x-param-signature",
                hex::encode(egress::hmac_sha256(secret.as_bytes(), body)),
            ),
        ] {
            let adapter = Adapter::at(
                shape,
                egress::current(),
                "https://pay.example",
                Some(secret.into()),
            );
            let good = vec![(header.to_string(), signature)];
            let event = adapter.webhook(&good, body).expect("a signed notice");
            assert_eq!(event.reference, "p-1");
            assert_eq!(event.amount_kurus, 1234);
            assert_eq!(event.state, "done");
            let bad = vec![(header.to_string(), "not-the-signature".to_string())];
            assert_eq!(
                adapter.webhook(&bad, body).expect_err("bad signature").code,
                "payment.bad_signature"
            );
        }
    }
}
