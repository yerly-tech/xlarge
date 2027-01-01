//! Hosted-checkout adapters behind this module's port (spec 192, payment
//! providers).
//!
//! PayPal, Adyen, Mollie, Stripe Checkout, PayTR and Param each speak their
//! own start, refund and signed webhook. Every call goes through the server's
//! own egress; a test wires a fake and opens no socket. A missing key refuses
//! before the egress is reached. An amount is sent in the unit the provider's
//! own document names for its currency (`units`), never a float, and a currency
//! it does not take is refused before the egress too. A signature is checked
//! over the raw bytes before anything moves.

use std::future::Future;
use std::pin::Pin;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use xlarge_platform::db::Handle;
use xlarge_platform::egress::{self, Answer, Egress};
use xlarge_platform::error::{AppError, Result};

use crate::units::{self, Counted};

/// One hosted checkout to open.
#[derive(Debug, Clone)]
pub struct Order {
    /// Whole minor units of `currency`, which has `places`.
    pub amount_kurus: i64,
    pub currency: String,
    pub places: u32,
    pub reference: String,
    pub description: String,
    pub return_url: String,
    pub merchant: String,
    pub email: String,
    pub ip: String,
    /// The buyer's name, address and telephone. PayTR's form asks for all
    /// three; no other provider here is sent them.
    pub name: String,
    pub address: String,
    pub phone: String,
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
#[derive(Debug, Clone)]
pub struct Refund {
    pub reference: String,
    /// Whole minor units of `currency`, which has `places`.
    pub amount_kurus: i64,
    pub currency: String,
    pub places: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refunded {
    pub reference: String,
    pub amount_kurus: i64,
    pub state: String,
}

/// What a signed notice says. The amount is as the provider counts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub provider: &'static str,
    pub reference: String,
    pub units: i64,
    pub currency: String,
    pub state: String,
}

impl Event {
    /// The amount as whole minor units of its currency, which has `places`:
    /// what a kept payment is compared with.
    pub fn minor_at(&self, places: u32) -> Result<i64> {
        units::read(self.provider, self.units, &self.currency, places)
    }
}

/// PayTR's checked word on one order, with the two things only PayTR says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayTrTold {
    pub event: Event,
    /// The money was a test's, which is none.
    pub test: bool,
    /// It named no test mark at all, which is read as real money.
    pub unmarked: bool,
    /// PayTR's number for why it refused. Its words are not read: they are
    /// Turkish alone, and may say something of the payer.
    pub reason: Option<String>,
}

/// PayTR calls the lira `TL`; the books call it `TRY`.
fn lira_named(currency: &str) -> String {
    match currency {
        "TL" => "TRY".to_string(),
        other => other.to_string(),
    }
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
    paytr: Option<PayTrStore>,
    live: bool,
    /// The language PayTR's page is drawn in, when it is said.
    page_language: Option<&'static str>,
    egress: Egress,
}

/// The two values PayTR signs with beside its key, from the store's own
/// panel: the store's number and its salt.
#[derive(Clone)]
struct PayTrStore {
    merchant_id: String,
    merchant_salt: String,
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
            paytr: None,
            live: false,
            page_language: None,
            egress,
        }
    }

    /// Real money. PayTR has one address for both, and is told in the call:
    /// a payment started without this is a test.
    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    /// PayTR's page in the payer's language, of the two it has: `tr`, and `en`
    /// for any other. Its page is Turkish when nothing is said.
    pub fn in_language(mut self, tag: &str) -> Self {
        self.page_language = Some(if tag == "tr" { "tr" } else { "en" });
        self
    }

    /// The PayTR store's number and salt. Every call is refused without them:
    /// its signature holds both, and a notice's holds the salt.
    pub fn with_paytr_store(mut self, merchant_id: &str, merchant_salt: &str) -> Self {
        let (merchant_id, merchant_salt) = (merchant_id.trim(), merchant_salt.trim());
        self.paytr = (!merchant_id.is_empty() && !merchant_salt.is_empty()).then(|| PayTrStore {
            merchant_id: merchant_id.to_string(),
            merchant_salt: merchant_salt.to_string(),
        });
        self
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

    fn paytr_store(&self) -> Result<&PayTrStore> {
        self.key()?;
        self.paytr
            .as_ref()
            .ok_or_else(|| AppError::new("payment.provider_no_key").on_field("key"))
    }

    /// PayTR's signature: the base64 of an HMAC-SHA256 by the store's key.
    fn paytr_token(&self, message: &str) -> Result<String> {
        Ok(
            base64::engine::general_purpose::STANDARD.encode(egress::hmac_sha256(
                self.secret()?.as_bytes(),
                message.as_bytes(),
            )),
        )
    }

    fn provider(&self) -> &'static str {
        match self.shape {
            Shape::PayPal => "paypal",
            Shape::Adyen => "adyen",
            Shape::Mollie => "mollie",
            Shape::Stripe => "stripe",
            Shape::PayTr => "paytr",
            Shape::Param => "param",
        }
    }

    /// The amount as this provider counts it. Asked before a body is built,
    /// so nothing is sent for one it does not take.
    fn counted(&self, minor: i64, currency: &str, places: u32) -> Result<Counted> {
        self.key()?;
        if minor <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        units::sent(self.provider(), minor, currency, places)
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
        let sum = self.counted(order.amount_kurus, &order.currency, order.places)?;
        match self.shape {
            Shape::PayPal => {
                let body = json!({
                    "intent": "CAPTURE",
                    "purchase_units": [{
                        "reference_id": order.reference,
                        "amount": {
                            "currency_code": order.currency,
                            "value": sum.words()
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
                    "amount": { "value": sum.units, "currency": order.currency },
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
                        "value": sum.words()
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
                        &sum.units.to_string(),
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
                // https://dev.paytr.com/en/iframe-api/iframe-api-1-adim, read
                // 2026-12-25. `hash_str` is merchant_id + user_ip +
                // merchant_oid + email + payment_amount + user_basket +
                // no_installment + max_installment + currency + test_mode; the
                // salt goes after it, is signed and is never sent.
                let store = self.paytr_store()?;
                paytr_takes(order)?;
                let amount = sum.units.to_string();
                let basket = base64::engine::general_purpose::STANDARD
                    .encode(json!([[order.description, sum.words(), 1]]).to_string());
                let currency = match order.currency.trim().to_ascii_uppercase() {
                    lira if lira == "TRY" => "TL".to_string(),
                    other => other,
                };
                // One payment, no instalments, as the order asks for.
                let (no_installment, max_installment) = ("1", "0");
                let test_mode = if self.live { "0" } else { "1" };
                let (ip, email) = (order.ip.trim(), order.email.trim());
                let token = self.paytr_token(&format!(
                    "{}{ip}{}{email}{amount}{basket}{no_installment}{max_installment}{currency}{test_mode}{}",
                    store.merchant_id, order.reference, store.merchant_salt
                ))?;
                let mut fields = vec![
                    ("merchant_id", store.merchant_id.as_str()),
                    ("user_ip", ip),
                    ("merchant_oid", order.reference.as_str()),
                    ("email", email),
                    ("payment_amount", &amount),
                    ("paytr_token", &token),
                    ("user_basket", &basket),
                    ("no_installment", no_installment),
                    ("max_installment", max_installment),
                    ("user_name", order.name.trim()),
                    ("user_address", order.address.trim()),
                    ("user_phone", order.phone.trim()),
                    ("merchant_ok_url", order.return_url.trim()),
                    ("merchant_fail_url", order.return_url.trim()),
                    ("currency", &currency),
                    ("test_mode", test_mode),
                ];
                // `lang` is not signed.
                fields.extend(self.page_language.map(|lang| ("lang", lang)));
                let body = form(&fields);
                let answer = self
                    .call(
                        "POST",
                        "/odeme/api/get-token",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        body.into_bytes(),
                    )
                    .await?;
                let row: PayTrRow = read(&answer, "payment.provider_bad_answer")?;
                if row.status.as_deref() != Some("success") {
                    return Err(AppError::new("payment.provider_refused"));
                }
                // It goes into an address, so it is held to what one takes.
                let token = row
                    .token
                    .filter(|token| {
                        !token.is_empty()
                            && token.len() <= 512
                            && token
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))
                    })
                    .ok_or_else(|| AppError::new("payment.provider_bad_answer"))?;
                Ok(Started {
                    // The order's number, which is what a refund names
                    // (`merchant_oid`). The token only opens the page.
                    reference: order.reference.clone(),
                    state: "created".into(),
                    url: format!("{}/odeme/guvenli/{}", self.base, token),
                })
            }
            Shape::Param => {
                let body = json!({
                    "reference": order.reference,
                    "amount": sum.units,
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
        let sum = self.counted(refund.amount_kurus, &refund.currency, refund.places)?;
        match self.shape {
            Shape::PayPal => {
                let body = json!({
                    "amount": {
                        "currency_code": refund.currency,
                        "value": sum.words()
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
                    "amount": { "value": sum.units, "currency": refund.currency },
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
                        "value": sum.words()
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
                    ("amount", &sum.units.to_string()),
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
                // https://dev.paytr.com/en/iade-api, read 2026-12-25. The
                // amount is a decimal, where a payment is counted times a
                // hundred: "Only a period (.) should be sent as delimiter.
                // E.g.: 10.25". The token is the base64 of an HMAC-SHA256 by
                // the store's key over `hash_str = merchant_id + merchant_oid
                // + return_amount + merchant_salt`; the salt is signed and
                // never sent.
                let store = self.paytr_store()?;
                let amount = sum.words();
                let token = self.paytr_token(&format!(
                    "{}{}{amount}{}",
                    store.merchant_id, refund.reference, store.merchant_salt
                ))?;
                let answer = self
                    .call(
                        "POST",
                        "/odeme/iade",
                        vec![(
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        )],
                        form(&[
                            ("merchant_id", store.merchant_id.as_str()),
                            ("merchant_oid", refund.reference.as_str()),
                            ("return_amount", amount.as_str()),
                            ("paytr_token", token.as_str()),
                        ])
                        .into_bytes(),
                    )
                    .await?;
                // The same page: `status` is "success", "failed" or "error",
                // and the answer has no id of its own, only the order's.
                let row: PayTrRow = read(&answer, "payment.provider_bad_answer")?;
                match row.status.as_deref() {
                    Some("success") => Ok(Refunded {
                        reference: refund.reference.clone(),
                        amount_kurus: refund.amount_kurus,
                        state: "refunded".into(),
                    }),
                    // "If there is no transaction for the order number": an
                    // older build gave the page's token as the reference, and
                    // PayTR knows no order by it.
                    Some("failed") => Err(AppError::new("payment.paytr_no_such_order")),
                    Some(_) => Err(AppError::new("payment.provider_refused")),
                    None => Err(AppError::new("payment.provider_bad_answer")),
                }
            }
            Shape::Param => {
                let body = json!({
                    "reference": refund.reference,
                    "amount": sum.units,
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
            // Its signature is in the form it posts, not in a header.
            Shape::PayTr => {
                let told = self.paytr_notice(body)?;
                // No order of ours is at hand here to compare the mark with.
                if told.test && self.live {
                    return Err(AppError::new("payment.not_settled").on_field("status"));
                }
                return Ok(told.event);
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
            provider: self.provider(),
            reference: notice.reference,
            units: notice.amount_kurus,
            currency: notice.currency,
            state: state.into(),
        })
    }

    /// PayTR's notice, a form posted once the payment ends:
    /// https://dev.paytr.com/en/iframe-api/iframe-api-2-adim, read
    /// 2026-12-25. Its `hash` is over merchant_oid + merchant_salt + status +
    /// total_amount. `total_amount` is what was collected, and "may be more
    /// than" what was asked; `payment_amount` is what was asked, and it and
    /// `currency` come only with a success and are not signed. So what was
    /// asked is believed only up to the signed total. `test_mode` is not signed
    /// either: who takes the answer compares all three with its own order.
    /// The signature covers four fields, so a form that could be read two ways
    /// is not read.
    fn paytr_notice(&self, body: &[u8]) -> Result<PayTrTold> {
        let bad = || AppError::new("payment.provider_bad_answer");
        let fields = self.paytr_signed(body)?;
        let field = |name: &str| field_of(&fields, name);
        let (order, status, total) = (
            field("merchant_oid"),
            field("status"),
            field("total_amount"),
        );
        let whole = |text: &str| text.parse::<i64>().ok().filter(|units| *units >= 0);
        if order.is_empty() {
            return Err(bad());
        }
        let total = whole(total).ok_or_else(bad)?;
        let test = test_marked(field("test_mode")).ok_or_else(bad)?;
        let (units, state) = match status {
            "success" => {
                let asked = whole(field("payment_amount")).ok_or_else(bad)?;
                if field("currency").is_empty() {
                    return Err(bad());
                }
                if asked > total {
                    return Err(AppError::new("payment.not_settled").on_field("status"));
                }
                (asked, "done")
            }
            "failed" => (total, "failed"),
            _ => return Err(bad()),
        };
        let reason = field("failed_reason_code");
        Ok(PayTrTold {
            event: Event {
                provider: self.provider(),
                reference: order.to_string(),
                units,
                currency: lira_named(field("currency")),
                state: state.into(),
            },
            test,
            unmarked: field("test_mode").is_empty(),
            reason: (state == "failed"
                && (1..=4).contains(&reason.len())
                && reason.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| reason.to_string()),
        })
    }

    /// The fields of a form PayTR signed. Any other is refused.
    fn paytr_signed(&self, body: &[u8]) -> Result<Vec<(String, String)>> {
        let store = self.paytr_store()?;
        let fields =
            form_fields(body).ok_or_else(|| AppError::new("payment.provider_bad_answer"))?;
        let field = |name: &str| field_of(&fields, name);
        let signed = self.paytr_token(&format!(
            "{}{}{}{}",
            field("merchant_oid"),
            store.merchant_salt,
            field("status"),
            field("total_amount")
        ))?;
        if !egress::same(signed.as_bytes(), field("hash").as_bytes()) {
            return Err(AppError::new("payment.bad_signature"));
        }
        Ok(fields)
    }
}

fn field_of<'a>(fields: &'a [(String, String)], name: &str) -> &'a str {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map_or("", |(_, value)| value.as_str())
}

impl Adapter {
    /// PayTR's status inquiry: https://dev.paytr.com/en/durum-sorgu, read
    /// 2026-12-25. The token is over merchant_id + merchant_oid +
    /// merchant_salt. A payment that succeeded is answered with what was asked
    /// (`payment_amount`) and what was collected (`payment_total`), as
    /// decimals; `err_no` 004 is "no successful payment by this order number".
    /// The page says nothing of a payment still under way, so 004 is not read
    /// as a refusal. It also names the card (`masked_pan`), which is not read.
    async fn paytr_ask(&self, order: &str, settled: bool) -> Result<Option<(PayTrTold, i64)>> {
        let store = self.paytr_store()?;
        let token = self.paytr_token(&format!(
            "{}{order}{}",
            store.merchant_id, store.merchant_salt
        ))?;
        let answer = self
            .call(
                "POST",
                "/odeme/durum-sorgu",
                vec![(
                    "content-type".into(),
                    "application/x-www-form-urlencoded".into(),
                )],
                form(&[
                    ("merchant_id", store.merchant_id.as_str()),
                    ("merchant_oid", order),
                    ("paytr_token", &token),
                ])
                .into_bytes(),
            )
            .await?;
        let row: PayTrStatus = read(&answer, "payment.provider_bad_answer")?;
        let bad = || AppError::new("payment.provider_bad_answer");
        if row.status != "success" {
            return match text_of(&row.err_no).as_str() {
                "004" => Ok(None),
                "" => Err(bad()),
                _ => Err(AppError::new("payment.provider_refused")),
            };
        }
        // Money given back in PayTR's own panel meanwhile: neither paid nor
        // unpaid, and a person says which.
        let given_back = match &row.returns {
            serde_json::Value::Array(rows) => !rows.is_empty(),
            serde_json::Value::Object(rows) => !rows.is_empty(),
            serde_json::Value::String(text) => !text.trim().is_empty() && text.trim() != "[]",
            _ => false,
        };
        if given_back && !settled {
            return Err(AppError::new("payment.paytr_given_back")
                .with("returns", digest_of_returns(&row.returns)));
        }
        let asked = hundredths(&text_of(&row.payment_amount)).ok_or_else(bad)?;
        let total = hundredths(&text_of(&row.payment_total)).ok_or_else(bad)?;
        let test = match &row.test_mode {
            serde_json::Value::Null => Some(false),
            serde_json::Value::String(_) | serde_json::Value::Number(_) => {
                test_marked(&text_of(&row.test_mode))
            }
            _ => None,
        }
        .ok_or_else(bad)?;
        if row.currency.is_empty() {
            return Err(bad());
        }
        if asked > total {
            return Err(AppError::new("payment.not_settled").on_field("status"));
        }
        // Only a settled order can be matched to a return. Ignore no part
        // of the list: one unreadable line makes the entire total unknown.
        let returned = if given_back {
            row.returns
                .as_array()
                .ok_or_else(bad)?
                .iter()
                .try_fold(0_i64, |sum, line| {
                    if line.get("status").is_some_and(|status| status != "success") {
                        return Err(bad());
                    }
                    let amount = hundredths(&text_of(&line["return_amount"]))
                        .filter(|n| *n > 0)
                        .ok_or_else(bad)?;
                    sum.checked_add(amount)
                        .filter(|n| *n <= asked)
                        .ok_or_else(bad)
                })?
        } else {
            0
        };
        Ok(Some((
            PayTrTold {
                event: Event {
                    provider: self.provider(),
                    reference: order.to_string(),
                    units: asked,
                    currency: lira_named(&row.currency),
                    state: "done".into(),
                },
                test,
                unmarked: text_of(&row.test_mode).is_empty(),
                reason: None,
            },
            returned,
        )))
    }
}

/// PayTR's word on whether the money was a test's: "Sent as 1 in test mode or
/// while running a test in live mode", and otherwise 0 or not at all. Anything
/// else is not taken for real money.
fn test_marked(mark: &str) -> Option<bool> {
    match mark {
        "1" => Some(true),
        "" | "0" => Some(false),
        _ => None,
    }
}

/// A value PayTR's page calls a string, and may send as a number.
fn text_of(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.trim().to_string(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// An amount of the status page as hundredths, which is how PayTR counts
/// elsewhere. Its page writes "10,8" for one and "0.24" for another, so either
/// mark is the decimal one, once, before one or two digits. Anything else,
/// "1.234" among it, could be read two ways and is not read.
fn hundredths(text: &str) -> Option<i64> {
    let (whole, part) = match text.find([',', '.']) {
        Some(at) => (&text[..at], &text[at + 1..]),
        None => (text, "00"),
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(whole) || !digits(part) || part.len() > 2 {
        return None;
    }
    let part = part.parse::<i64>().ok()? * if part.len() == 1 { 10 } else { 1 };
    whole
        .parse::<i64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(part)
}

/// What PayTR's form asks of an order, refused before anything is sent: an
/// order number of letters and digits, and each of the buyer's fields filled
/// and no longer than its page allows.
pub(crate) fn paytr_takes(order: &Order) -> Result<()> {
    let number = order.reference.as_str();
    if number.len() > 64 || !number.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(AppError::new("payment.paytr_order_number").on_field("reference"));
    }
    for (field, value, most) in [
        ("description", &order.description, usize::MAX),
        ("returnUrl", &order.return_url, 400),
        ("ip", &order.ip, 39),
        ("email", &order.email, 100),
        ("name", &order.name, 60),
        ("address", &order.address, 400),
        ("phone", &order.phone, 20),
    ] {
        let value = value.trim();
        if value.is_empty()
            || value.chars().count() > most
            || (field == "email" && !value.is_ascii())
        {
            return Err(AppError::new("payment.paytr_buyer").on_field(field));
        }
    }
    Ok(())
}

impl Hosted for Adapter {
    fn name(&self) -> &'static str {
        self.provider()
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

impl PayTr {
    /// The same store, its page in the payer's language.
    pub fn in_language(self, tag: &str) -> Self {
        Self(self.0.in_language(tag))
    }

    /// Whether this store takes real money. A payment it starts is a test's
    /// otherwise.
    pub fn is_live(&self) -> bool {
        self.0.live
    }

    /// What PayTR's status page says of one order; `None` when it knows no
    /// successful payment by that number.
    pub async fn ask(&self, order: &str) -> Result<Option<PayTrTold>> {
        Ok(self.0.paytr_ask(order, false).await?.map(|(told, _)| told))
    }

    pub(crate) async fn returns(&self, order: &str) -> Result<Option<(PayTrTold, i64)>> {
        self.0.paytr_ask(order, true).await
    }

    /// The form PayTR posts, once its signature is checked.
    pub fn told(&self, body: &[u8]) -> Result<PayTrTold> {
        self.0.paytr_notice(body)
    }

    /// The order a form PayTR signed is of, for one that is refused all the
    /// same. None for a form PayTR did not sign.
    pub fn signed_order(&self, body: &[u8]) -> Option<String> {
        let fields = self.0.paytr_signed(body).ok()?;
        Some(field_of(&fields, "merchant_oid").to_string()).filter(|order| !order.is_empty())
    }
}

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

/// The fields of a posted form, each named once. None when one comes twice or
/// cannot be read, a body cut in the middle of an escape among them: which of
/// two is meant, and what is missing, is not guessed.
fn form_fields(body: &[u8]) -> Option<Vec<(String, String)>> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for field in body
        .split(|byte| *byte == b'&')
        .filter(|field| !field.is_empty())
    {
        let at = field.iter().position(|byte| *byte == b'=')?;
        let name = decode(&field[..at])?;
        if fields.iter().any(|(kept, _)| *kept == name) {
            return None;
        }
        fields.push((name, decode(&field[at + 1..])?));
    }
    Some(fields)
}

fn decode(text: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            b'+' => out.push(b' '),
            b'%' => {
                out.extend(hex::decode(text.get(at + 1..at + 3)?).ok()?);
                at += 2;
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8(out).ok()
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

/// The status page's answer, as far as it is read.
#[derive(Deserialize)]
struct PayTrStatus {
    #[serde(default)]
    status: String,
    #[serde(default)]
    err_no: serde_json::Value,
    #[serde(default)]
    payment_amount: serde_json::Value,
    #[serde(default)]
    payment_total: serde_json::Value,
    #[serde(default)]
    currency: String,
    #[serde(default)]
    test_mode: serde_json::Value,
    #[serde(default)]
    returns: serde_json::Value,
}

/// The returns PayTR named, as something to compare and nothing to read. The
/// order of the list and of each entry's fields does not count.
fn digest_of_returns(returns: &serde_json::Value) -> String {
    fn in_order(value: &serde_json::Value) -> String {
        let (open, mut parts, close) = match value {
            serde_json::Value::Array(rows) => ('[', rows.iter().map(in_order).collect(), ']'),
            serde_json::Value::Object(rows) => (
                '{',
                rows.iter()
                    .map(|(key, value)| format!("{key:?}:{}", in_order(value)))
                    .collect::<Vec<_>>(),
                '}',
            ),
            other => return other.to_string(),
        };
        parts.sort();
        format!("{open}{}{close}", parts.join(","))
    }
    hex::encode(egress::hmac_sha256(
        b"payment.paytr.returns",
        in_order(returns).as_bytes(),
    ))
}

#[derive(Deserialize)]
struct Notice {
    reference: String,
    amount_kurus: i64,
    currency: String,
    status: String,
}

/// PayTR's own address, as its pages give it: one for a test and for real money.
const PAYTR: &str = "https://www.paytr.com";

/// The workspace's own PayTR: its key, its store's number and its salt, as the
/// settings keep them. Refused by name when one of the three is not kept.
pub async fn paytr(handle: &Handle, egress: Egress) -> Result<PayTr> {
    let Some(keys) = crate::settings::open_keys_for(handle, "paytr").await? else {
        return Err(AppError::new("payment.paytr_no_key").on_field("apiKey"));
    };
    let row = crate::settings::provider(handle, "paytr").await?;
    let live = row.as_ref().is_some_and(|row| row.live);
    let number = row
        .and_then(|row| row.store_number)
        .ok_or_else(|| AppError::new("payment.paytr_no_store_number").on_field("storeNumber"))?;
    let salt = keys
        .merchant_salt
        .ok_or_else(|| AppError::new("payment.paytr_no_salt").on_field("merchantSalt"))?;
    Ok(PayTr(
        Adapter::at(Shape::PayTr, egress, PAYTR, Some(keys.api_key))
            .with_paytr_store(&number, &salt)
            .live(live),
    ))
}

/// The six adapters this build carries. `paytr_store` is the PayTR store's
/// number and salt; with none, PayTR refuses before anything is sent.
pub fn all(
    egress: Egress,
    base: impl Into<String>,
    key: Option<String>,
    paytr_store: Option<(&str, &str)>,
) -> Vec<Box<dyn Hosted>> {
    let base = base.into();
    let (number, salt) = paytr_store.unwrap_or_default();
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
        Box::new(PayTr(
            Adapter::at(Shape::PayTr, egress.clone(), base.clone(), key.clone())
                .with_paytr_store(number, salt),
        )),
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
                "iade" if String::from_utf8_lossy(&outgoing.body).contains("no-such-order") => {
                    br#"{"status":"error","err_no":"004","err_msg":"no such order"}"#.to_vec()
                }
                "iade" if String::from_utf8_lossy(&outgoing.body).contains("tokenofapage") => {
                    br#"{"status":"failed"}"#.to_vec()
                }
                "iade" => br#"{"status":"success","is_test":"1","merchant_oid":"order-1","return_amount":"11.97"}"#.to_vec(),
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
            Shape::PayTr => Box::new(PayTr(
                Adapter::at(
                    shape,
                    Egress::stand_in(resolve, send),
                    "https://pay.example",
                    Some("k-1".into()),
                )
                .with_paytr_store("100001", "salt-1"),
            )),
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
            // The one currency of this file's tests that all six take.
            currency: "EUR".into(),
            places: 2,
            // PayTR takes letters and digits alone.
            reference: "order1".into(),
            description: "Credits".into(),
            return_url: "https://acme.example/back".into(),
            merchant: "acme".into(),
            email: "buyer@acme.example".into(),
            ip: "93.184.216.34".into(),
            name: "Ada Buyer".into(),
            address: "1 Example Street".into(),
            phone: "5550000000".into(),
        }
    }

    #[tokio::test]
    async fn every_adapter_starts_and_refunds_through_the_fake() -> Result<()> {
        for (shape, path, header, back) in [
            (
                Shape::PayPal,
                "/v2/checkout/orders",
                "authorization",
                "/refund",
            ),
            (Shape::Adyen, "/v1/payments", "x-api-key", "/refunds"),
            (Shape::Mollie, "/v2/payments", "authorization", "/refunds"),
            (
                Shape::Stripe,
                "/v1/checkout/sessions",
                "authorization",
                "/v1/refunds",
            ),
            (
                Shape::PayTr,
                "/odeme/api/get-token",
                "content-type",
                "/odeme/iade",
            ),
            (
                Shape::Param,
                "/api/v1/payment",
                "authorization",
                "/api/v1/refund",
            ),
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
                    currency: "EUR".into(),
                    places: 2,
                })
                .await?;
            assert_eq!(refunded.amount_kurus, 500, "{}", adapter.name());
            {
                let calls = seen.lock().expect("seen");
                assert!(
                    calls[1].url.ends_with(back),
                    "{}: {}",
                    adapter.name(),
                    calls[1].url
                );
            }
        }
        Ok(())
    }

    /// The body of a call, as JSON or as a form's fields.
    fn sent_amount(call: &Outgoing) -> String {
        if let Ok(body) = serde_json::from_slice::<serde_json::Value>(&call.body) {
            let found = ["/purchase_units/0/amount/value", "/amount/value", "/amount"]
                .iter()
                .find_map(|at| body.pointer(at))
                .expect("an amount");
            return found
                .as_str()
                .map_or_else(|| found.to_string(), str::to_string);
        }
        let body = String::from_utf8_lossy(&call.body).to_string();
        body.split('&')
            .filter_map(|field| field.split_once('='))
            .find(|(name, _)| {
                ["payment_amount", "return_amount", "amount"].contains(name)
                    || name.contains("unit_amount")
            })
            .map(|(_, value)| value.to_string())
            .expect("an amount")
    }

    /// Yen, dinars and lira: the amount in the unit the provider's document
    /// names, on the way out and on a refund; and nothing sent at all, on
    /// either, for a currency the document does not name.
    #[tokio::test]
    async fn an_amount_is_sent_as_the_provider_counts_its_currency() -> Result<()> {
        for (shape, yen, dinars, lira) in [
            (Shape::PayPal, Some("1234"), None, None),
            (Shape::Adyen, Some("1234"), Some("1234"), Some("1234")),
            (Shape::Mollie, Some("1234"), None, None),
            (Shape::Stripe, Some("1234"), None, Some("1234")),
            (Shape::PayTr, None, None, Some("1234")),
            (Shape::Param, None, None, Some("1234")),
        ] {
            for (currency, places, expected) in
                [("JPY", 0, yen), ("KWD", 3, dinars), ("TRY", 2, lira)]
            {
                let (adapter, seen) = named(shape);
                let started = adapter
                    .start(&Order {
                        currency: currency.into(),
                        places,
                        ..order()
                    })
                    .await;
                let refunded = adapter
                    .refund(&Refund {
                        reference: "pay-1".into(),
                        amount_kurus: 1234,
                        currency: currency.into(),
                        places,
                    })
                    .await;
                let calls = seen.lock().expect("seen");
                let of = format!("{} {currency}", adapter.name());
                match expected {
                    Some(expected) => {
                        started?;
                        assert_eq!(refunded?.amount_kurus, 1234, "{of}");
                        let sent: Vec<String> = calls.iter().map(sent_amount).collect();
                        // PayTR alone counts a payment and a refund apart: the
                        // payment times a hundred, the refund as a decimal.
                        let back = match shape {
                            Shape::PayTr => "12.34",
                            _ => expected,
                        };
                        assert_eq!(sent, [expected, back], "{of}");
                    }
                    None => {
                        for why in [
                            started.expect_err("a currency it does not take"),
                            refunded.expect_err("a currency it does not take"),
                        ] {
                            assert_eq!(why.code, "payment.provider_currency", "{of}");
                        }
                        assert!(calls.is_empty(), "{of}: nothing is sent");
                    }
                }
            }
        }
        Ok(())
    }

    /// PayTR's refund page, https://dev.paytr.com/en/iade-api: the token is
    /// over `merchant_id + merchant_oid + return_amount + merchant_salt`, the
    /// amount "Only a period (.) should be sent as delimiter. E.g.: 10.25",
    /// and the salt stays here. The token below was worked out apart from
    /// this code, with openssl.
    #[tokio::test]
    async fn a_paytr_refund_is_signed_as_its_page_says() -> Result<()> {
        for (minor, words, token) in [
            (
                1197,
                "11.97",
                "9u2VSJTmO+D4185pUM9fQ6XrGHb14Q6Ov+eE8eB3jYA=",
            ),
            (
                1000,
                "10.00",
                "TIGEwhn1jQyloLNQ4VEGT0ZEUhc2c122Yhe5lzw2Q4w=",
            ),
            (5, "0.05", "ptRaPxt5ajTX03/3wha8AmZX4Zytv4bU6+ddF62gxOA="),
        ] {
            let (adapter, seen) = named(Shape::PayTr);
            let refunded = adapter
                .refund(&Refund {
                    reference: "order-1".into(),
                    amount_kurus: minor,
                    currency: "TRY".into(),
                    places: 2,
                })
                .await?;
            assert_eq!(refunded.reference, "order-1");
            let calls = seen.lock().expect("seen");
            assert_eq!(calls[0].url, "https://pay.example/odeme/iade");
            assert_eq!(
                String::from_utf8_lossy(&calls[0].body),
                form(&[
                    ("merchant_id", "100001"),
                    ("merchant_oid", "order-1"),
                    ("return_amount", words),
                    ("paytr_token", token),
                ])
            );
        }
        Ok(())
    }

    /// The list of adapters hands PayTR's its store's number and salt: a
    /// refund from it is signed and sent, and one with neither is not.
    #[tokio::test]
    async fn the_list_of_adapters_gives_paytr_its_store() -> Result<()> {
        for store in [Some(("100001", "salt-1")), None] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let captured = seen.clone();
            let resolve: Resolve =
                Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
            let send: Deliver = Arc::new(move |outgoing| {
                captured.lock().expect("seen").push(outgoing);
                Box::pin(async {
                    Ok(Reply {
                        status: 200,
                        body: br#"{"status":"success"}"#.to_vec(),
                    })
                })
            });
            let list = all(
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
                store,
            );
            let paytr = list
                .iter()
                .find(|adapter| adapter.name() == "paytr")
                .expect("PayTR");
            let refunded = paytr
                .refund(&Refund {
                    reference: "ORDER1".into(),
                    amount_kurus: 1197,
                    currency: "TRY".into(),
                    places: 2,
                })
                .await;
            let calls = seen.lock().expect("seen");
            if store.is_some() {
                refunded?;
                let body = String::from_utf8_lossy(&calls[0].body).to_string();
                // Worked out with openssl.
                let token = encode("j8yQTK/o5RgJvs1fX6uRdYa0Yoa1rDvgU6fIMuvYfuQ=");
                assert!(body.contains(&token), "{body}");
            } else {
                let why = refunded.expect_err("no store");
                assert_eq!(why.code, "payment.provider_no_key");
                assert!(calls.is_empty());
            }
        }
        Ok(())
    }

    /// A refund PayTR did not make is refused, though it answers 200; and one
    /// that cannot be signed is not sent.
    #[tokio::test]
    async fn a_paytr_refund_that_was_not_made_is_not_said_to_be() {
        let refund = |reference: &str| Refund {
            reference: reference.into(),
            amount_kurus: 1197,
            currency: "TRY".into(),
            places: 2,
        };
        let (adapter, _) = named(Shape::PayTr);
        let why = adapter
            .refund(&refund("no-such-order"))
            .await
            .expect_err("PayTR says error");
        assert_eq!(why.code, "payment.provider_refused");

        let bare = Adapter::at(
            Shape::PayTr,
            egress::current(),
            "https://pay.example",
            Some("k-1".into()),
        );
        let why = bare
            .refund(&refund("order-1"))
            .await
            .expect_err("no store number and no salt");
        assert_eq!(why.code, "payment.provider_no_key");
    }

    /// PayTR's page for starting a payment,
    /// https://dev.paytr.com/en/iframe-api/iframe-api-1-adim, read 2026-12-25:
    /// every field it requires, the order it signs them in, and neither the
    /// key nor the salt sent. The tokens and the basket were worked out apart
    /// from this code, with openssl.
    #[tokio::test]
    async fn a_paytr_payment_is_started_as_its_page_says() -> Result<()> {
        for (currency, live, sent, test_mode, token) in [
            (
                "EUR",
                false,
                "EUR",
                "1",
                "6woKpsD4bc+j1JMJzMq39M1INuR24OGlYjKEU/0VMTQ=",
            ),
            (
                "TRY",
                true,
                "TL",
                "0",
                "+k+8OcNL9h02A3MLy0xS8xzRtuO7r6ECnQ9IS4c4NIg=",
            ),
        ] {
            let (_, seen) = named(Shape::PayTr);
            let captured = seen.clone();
            let resolve: Resolve =
                Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
            let send: Deliver = Arc::new(move |outgoing| {
                captured.lock().expect("seen").push(outgoing);
                Box::pin(async {
                    Ok(Reply {
                        status: 200,
                        body: br#"{"status":"success","token":"pt-1"}"#.to_vec(),
                    })
                })
            });
            let adapter = Adapter::at(
                Shape::PayTr,
                Egress::stand_in(resolve, send),
                "https://pay.example",
                Some("k-1".into()),
            )
            .with_paytr_store("100001", "salt-1")
            .live(live);
            let started = adapter
                .start(&Order {
                    currency: currency.into(),
                    ..order()
                })
                .await?;
            assert_eq!(started.reference, "order1");
            assert_eq!(started.url, "https://pay.example/odeme/guvenli/pt-1");
            let calls = seen.lock().expect("seen");
            assert_eq!(calls[0].url, "https://pay.example/odeme/api/get-token");
            assert_eq!(
                String::from_utf8_lossy(&calls[0].body),
                form(&[
                    ("merchant_id", "100001"),
                    ("user_ip", "93.184.216.34"),
                    ("merchant_oid", "order1"),
                    ("email", "buyer@acme.example"),
                    ("payment_amount", "1234"),
                    ("paytr_token", token),
                    ("user_basket", "W1siQ3JlZGl0cyIsIjEyLjM0IiwxXV0="),
                    ("no_installment", "1"),
                    ("max_installment", "0"),
                    ("user_name", "Ada Buyer"),
                    ("user_address", "1 Example Street"),
                    ("user_phone", "5550000000"),
                    ("merchant_ok_url", "https://acme.example/back"),
                    ("merchant_fail_url", "https://acme.example/back"),
                    ("currency", sent),
                    ("test_mode", test_mode),
                ])
            );
        }
        Ok(())
    }

    /// What PayTR's form does not take is refused by name, and nothing is sent.
    #[tokio::test]
    async fn an_order_paytr_does_not_take_is_not_sent() {
        for (wrong, code, field) in [
            (
                Order {
                    reference: "order-1".into(),
                    ..order()
                },
                "payment.paytr_order_number",
                "reference",
            ),
            (
                Order {
                    phone: " ".into(),
                    ..order()
                },
                "payment.paytr_buyer",
                "phone",
            ),
            (
                Order {
                    name: "a".repeat(61),
                    ..order()
                },
                "payment.paytr_buyer",
                "name",
            ),
        ] {
            let (adapter, seen) = named(Shape::PayTr);
            let why = adapter.start(&wrong).await.expect_err("not taken");
            assert_eq!(why.code, code);
            assert_eq!(why.field.as_deref(), Some(field));
            assert!(seen.lock().expect("seen").is_empty());
        }
    }

    /// What PayTR posts, as its page lists it.
    fn paytr_notice(order: &str, status: &str, total: &str, rest: &str, hash: &str) -> Vec<u8> {
        format!(
            "merchant_oid={order}&status={status}&total_amount={total}{rest}\
             &payment_type=card&hash={}",
            encode(hash)
        )
        .into_bytes()
    }

    /// PayTR's notice page, https://dev.paytr.com/en/iframe-api/iframe-api-2-adim,
    /// read 2026-12-25: a form, whose `hash` is over `merchant_oid +
    /// merchant_salt + status + total_amount`. The hashes were worked out
    /// apart from this code, with openssl.
    #[test]
    fn a_paytr_notice_is_checked_as_its_page_says() {
        const PAID: &str = "otv+NtJZYMWuxXxLHy56QQG6Re1djWLoVV25wtKU8Tk=";
        const MORE: &str = "RaPcQHEEZzvtWVVHF3/qwPLs3xbWt4/+Ama5fSf5Dks=";
        const LESS: &str = "ZUrwOYKT+cuF4WqH+5qUnNGk1agXGnd03T3V/CG9UW4=";
        const FAILED: &str = "jCBPClczxthhJhvYTsm79stRLhpvEoKEF77FJO2hRFA=";
        let (adapter, _) = named(Shape::PayTr);
        let asked = "&payment_amount=1234&currency=TL";
        // An instalment's total is more than was asked, and settles what was.
        for (total, hash) in [("1234", PAID), ("1500", MORE)] {
            let event = adapter
                .webhook(&[], &paytr_notice("order1", "success", total, asked, hash))
                .expect("a signed notice");
            assert_eq!(event.reference, "order1");
            assert_eq!(event.units, 1234);
            assert_eq!(event.currency, "TRY");
            assert_eq!(event.state, "done");
        }
        let event = adapter
            .webhook(
                &[],
                &paytr_notice("order1", "failed", "1234", "&failed_reason_code=6", FAILED),
            )
            .expect("a signed notice");
        assert_eq!(event.state, "failed");

        for (order, status, total, hash) in [
            ("order1", "success", "1234", "bm90IHRoZSBoYXNo"),
            ("order1", "success", "1234", ""),
            ("order1", "success", "1234", FAILED),
            ("order1", "success", "9999", PAID),
            ("order2", "success", "1234", PAID),
        ] {
            let why = adapter
                .webhook(&[], &paytr_notice(order, status, total, asked, hash))
                .expect_err("not PayTR's");
            assert_eq!(
                why.code, "payment.bad_signature",
                "{order} {status} {total}"
            );
        }
        // Signed, and less was collected than was asked.
        let why = adapter
            .webhook(&[], &paytr_notice("order1", "success", "1233", asked, LESS))
            .expect_err("too little");
        assert_eq!(why.code, "payment.not_settled");
    }

    /// The signature covers four of the fields, so a form that could be read
    /// two ways, or not to its end, is not read at all.
    #[test]
    fn a_paytr_notice_that_reads_two_ways_is_refused() {
        const PAID: &str = "otv+NtJZYMWuxXxLHy56QQG6Re1djWLoVV25wtKU8Tk=";
        let (adapter, _) = named(Shape::PayTr);
        let asked = "&payment_amount=1234&currency=TL";
        let whole = paytr_notice("order1", "success", "1234", asked, PAID);
        assert!(adapter.webhook(&[], &whole).is_ok());
        for more in [
            "&payment_amount=1234",
            "&currency=USD",
            "&%63urrency=USD",
            "&hash=x",
            "&failed_reason_msg=%C4&failed_reason_msg=x",
            "&failed_reason_msg=%C4",
            "&failed_reason_msg=%zz",
            "&failed_reason_msg=%C4%9",
            "&failed_reason_msg=%",
            "&failed_reason_msg",
        ] {
            let body = [whole.as_slice(), more.as_bytes()].concat();
            let why = adapter.webhook(&[], &body).expect_err(more);
            assert_eq!(why.code, "payment.provider_bad_answer", "{more}");
        }
        let nameless = paytr_notice("order1", "success", "1234", "&payment_amount=1234", PAID);
        let why = adapter.webhook(&[], &nameless).expect_err("no currency");
        assert_eq!(why.code, "payment.provider_bad_answer");
    }

    /// PayTR's refund page: "If there is no transaction for the order number
    /// you have requested, the status value returns failed." That is what a
    /// payment kept by an older build gets, whose reference is the page's
    /// token: it is told apart from any other refusal.
    #[tokio::test]
    async fn a_paytr_refund_of_an_order_it_does_not_know_says_so() {
        let (adapter, _) = named(Shape::PayTr);
        let why = adapter
            .refund(&Refund {
                reference: "tokenofapage".into(),
                amount_kurus: 1197,
                currency: "TRY".into(),
                places: 2,
            })
            .await
            .expect_err("no such order");
        assert_eq!(why.code, "payment.paytr_no_such_order");
    }

    /// A króna is sent to Adyen times a hundred, and its notice comes back as
    /// the whole krónur this product kept.
    #[test]
    fn a_notice_is_read_back_in_this_product_s_units() {
        let event = |provider, units, currency: &str| Event {
            provider,
            reference: "p-1".into(),
            units,
            currency: currency.into(),
            state: "done".into(),
        };
        for (provider, units, currency, places, minor) in [
            ("adyen", 500, "ISK", 0, 5),
            ("adyen", 1234, "KWD", 3, 1234),
            ("stripe", 1234, "JPY", 0, 1234),
            ("paytr", 1234, "TRY", 2, 1234),
        ] {
            assert_eq!(
                event(provider, units, currency)
                    .minor_at(places)
                    .expect("read"),
                minor,
                "{provider} {currency}"
            );
        }
        assert_eq!(
            event("paytr", 1234, "JPY")
                .minor_at(0)
                .expect_err("not taken")
                .code,
            "payment.provider_currency"
        );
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
    fn every_adapter_with_a_signed_header_checks_it() {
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
            assert_eq!(event.units, 1234);
            assert_eq!(event.state, "done");
            let bad = vec![(header.to_string(), "not-the-signature".to_string())];
            assert_eq!(
                adapter.webhook(&bad, body).expect_err("bad signature").code,
                "payment.bad_signature"
            );
        }
    }
}
