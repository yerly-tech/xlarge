//! iyzico's hosted checkout form (spec 171).
//!
//! A small client of our own: IYZWSv2 over HMAC-SHA256, initialize and
//! retrieve, and the webhook's V3 header. No community crate. Keys come
//! from the environment or the server's files and are never written to a log,
//! a page or the chain. Calls go only to iyzico's sandbox or live host,
//! through [`crate::egress`]. Amounts are whole kurus; the decimal string
//! on the wire is formatted from those integers.

pub mod fake;

use base64::Engine;
use serde_json::{Value, json};

use crate::egress::{self, Answer, Egress};
use crate::error::{AppError, Result};

/// Sandbox host. Tests and the first hosted payments use this.
pub const SANDBOX: &str = "https://sandbox-api.iyzipay.com";
/// Live host. Used only when `XLARGE_IYZICO_LIVE=on`.
pub const LIVE: &str = "https://api.iyzipay.com";
pub const SANDBOX_HOST: &str = "sandbox-api.iyzipay.com";
pub const LIVE_HOST: &str = "api.iyzipay.com";
pub const INIT_PATH: &str = "/payment/iyzipos/checkoutform/initialize/auth/ecom";
pub const RETRIEVE_PATH: &str = "/payment/iyzipos/checkoutform/auth/ecom/detail";

pub const API_KEY: &str = "XLARGE_IYZICO_API_KEY";
pub const API_KEY_FILE: &str = "XLARGE_IYZICO_API_KEY_FILE";
pub const SECRET: &str = "XLARGE_IYZICO_SECRET";
pub const SECRET_FILE: &str = "XLARGE_IYZICO_SECRET_FILE";
pub const LIVE_SETTING: &str = "XLARGE_IYZICO_LIVE";

/// The pair iyzico gave us. Debug prints no value.
#[derive(Clone)]
pub struct Keys {
    api_key: String,
    secret: String,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys")
    }
}

impl Keys {
    pub fn new(api_key: impl Into<String>, secret: impl Into<String>) -> Result<Self> {
        let api_key = api_key.into();
        let secret = secret.into();
        if api_key.trim().is_empty() || secret.trim().is_empty() {
            return Err(AppError::new("iyzico.keys_missing"));
        }
        Ok(Self { api_key, secret })
    }

    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    pub fn secret(&self) -> &[u8] {
        self.secret.as_bytes()
    }
}

/// The key and secret: from the environment, or from the files it names,
/// never both. The values themselves are not logged.
pub fn keys_from(
    api_key: Option<String>,
    api_key_file: Option<String>,
    secret: Option<String>,
    secret_file: Option<String>,
) -> Result<Keys> {
    let api_key = one_secret(API_KEY, api_key, API_KEY_FILE, api_key_file)?;
    let secret = one_secret(SECRET, secret, SECRET_FILE, secret_file)?;
    Keys::new(api_key, secret)
}

/// The process's keys, if the box named them.
pub fn keys() -> Result<Keys> {
    keys_from(
        std::env::var(API_KEY).ok(),
        std::env::var(API_KEY_FILE).ok(),
        std::env::var(SECRET).ok(),
        std::env::var(SECRET_FILE).ok(),
    )
}

fn one_secret(
    variable: &str,
    given: Option<String>,
    file_variable: &str,
    file: Option<String>,
) -> Result<String> {
    let given = given.filter(|value| !value.trim().is_empty());
    let file = file.filter(|path| !path.trim().is_empty());
    match (given, file) {
        (Some(_), Some(_)) => {
            tracing::error!(variable = file_variable, "an iyzico secret is given twice");
            Err(AppError::new("iyzico.keys_missing"))
        }
        (Some(value), None) => Ok(value),
        (None, Some(path)) => match std::fs::read_to_string(path.trim()) {
            Ok(text) => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    tracing::error!(variable = file_variable, "an iyzico secret file is empty");
                    Err(AppError::new("iyzico.keys_missing"))
                } else {
                    Ok(text)
                }
            }
            Err(_) => {
                tracing::error!(
                    variable = file_variable,
                    "an iyzico secret file could not be read"
                );
                Err(AppError::new("iyzico.keys_missing"))
            }
        },
        (None, None) => {
            tracing::error!(variable, "an iyzico secret is not set");
            Err(AppError::new("iyzico.keys_missing"))
        }
    }
}

/// Live payments when the setting is `on`. Anything else, including unset,
/// is the sandbox.
pub fn live_from(setting: Option<&str>) -> bool {
    setting.map(str::trim) == Some("on")
}

pub fn base(live: bool) -> &'static str {
    if live { LIVE } else { SANDBOX }
}

pub fn host_of(live: bool) -> &'static str {
    if live { LIVE_HOST } else { SANDBOX_HOST }
}

/// Whole kurus as the decimal string iyzico takes. Never a float.
pub fn amount_string(kurus: i64) -> Result<String> {
    if kurus < 0 {
        return Err(AppError::new("price.bad_amount"));
    }
    Ok(format!("{}.{:02}", kurus / 100, kurus % 100))
}

/// The decimal string iyzico sent, back to whole kurus. Two places, digits
/// only.
pub fn amount_kurus(text: &str) -> Result<i64> {
    let text = text.trim();
    let Some((whole, frac)) = text.split_once('.') else {
        return Err(AppError::new("iyzico.bad_amount"));
    };
    let frac = match frac.len() {
        1 => format!("{frac}0"),
        2 => frac.to_string(),
        _ => return Err(AppError::new("iyzico.bad_amount")),
    };
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(AppError::new("iyzico.bad_amount"));
    }
    let lira: i64 = whole
        .parse()
        .map_err(|_| AppError::new("iyzico.bad_amount"))?;
    let kurus: i64 = frac
        .parse()
        .map_err(|_| AppError::new("iyzico.bad_amount"))?;
    lira.checked_mul(100)
        .and_then(|value| value.checked_add(kurus))
        .ok_or_else(|| AppError::new("iyzico.bad_amount"))
}

/// IYZWSv2 `Authorization` value: HMAC-SHA256 of the random key, the path
/// and the body, then `apiKey` / `randomKey` / `signature` in base64.
pub fn authorization(keys: &Keys, random_key: &str, path: &str, body: &[u8]) -> String {
    let mut payload = Vec::with_capacity(random_key.len() + path.len() + body.len());
    payload.extend_from_slice(random_key.as_bytes());
    payload.extend_from_slice(path.as_bytes());
    payload.extend_from_slice(body);
    let signature = hex::encode(egress::hmac_sha256(keys.secret(), &payload));
    let joined = format!(
        "apiKey:{}&randomKey:{random_key}&signature:{signature}",
        keys.api_key()
    );
    format!(
        "IYZWSv2 {}",
        base64::engine::general_purpose::STANDARD.encode(joined.as_bytes())
    )
}

/// Whether `header` is the IYZWSv2 signature of this path and body.
pub fn authorization_ok(keys: &Keys, header: &str, path: &str, body: &[u8]) -> bool {
    let Some(encoded) = header.strip_prefix("IYZWSv2 ") else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return false;
    };
    let Ok(joined) = String::from_utf8(bytes) else {
        return false;
    };
    let mut api_key = None;
    let mut random_key = None;
    let mut signature = None;
    for part in joined.split('&') {
        if let Some(value) = part.strip_prefix("apiKey:") {
            api_key = Some(value);
        } else if let Some(value) = part.strip_prefix("randomKey:") {
            random_key = Some(value);
        } else if let Some(value) = part.strip_prefix("signature:") {
            signature = Some(value);
        }
    }
    let (Some(api_key), Some(random_key), Some(signature)) = (api_key, random_key, signature)
    else {
        return false;
    };
    if !egress::same(api_key.as_bytes(), keys.api_key().as_bytes()) {
        return false;
    }
    let expected = authorization(keys, random_key, path, body);
    egress::same(expected.as_bytes(), header.trim().as_bytes()) && !signature.is_empty()
}

/// Webhook V3: HMAC-SHA256 (hex) of `secret + eventType + paymentId +
/// conversationId + status`.
pub fn webhook_signature(
    secret: &[u8],
    event_type: &str,
    payment_id: &str,
    conversation_id: &str,
    status: &str,
) -> String {
    let mut message = Vec::with_capacity(
        secret.len() + event_type.len() + payment_id.len() + conversation_id.len() + status.len(),
    );
    message.extend_from_slice(secret);
    message.extend_from_slice(event_type.as_bytes());
    message.extend_from_slice(payment_id.as_bytes());
    message.extend_from_slice(conversation_id.as_bytes());
    message.extend_from_slice(status.as_bytes());
    hex::encode(egress::hmac_sha256(secret, &message))
}

/// A missing or wrong `X-IYZ-SIGNATURE-V3` is refused.
pub fn webhook_ok(
    secret: &[u8],
    header: Option<&str>,
    event_type: &str,
    payment_id: &str,
    conversation_id: &str,
    status: &str,
) -> bool {
    let Some(given) = header.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    let expected = webhook_signature(secret, event_type, payment_id, conversation_id, status);
    egress::same(given.as_bytes(), expected.as_bytes())
}

/// Who pays, as iyzico's form requires. The card never appears here.
#[derive(Debug, Clone)]
pub struct Buyer {
    pub id: String,
    pub name: String,
    pub surname: String,
    pub email: String,
    pub identity_number: String,
    pub address: String,
    pub city: String,
    pub country: String,
    pub zip: String,
    pub ip: String,
}

/// The one currency the form asks for. An amount in another is not sent.
pub const CURRENCY: &str = "TRY";

/// One checkout: our order id, the amount in kurus, where iyzico sends the
/// browser back, and the buyer.
#[derive(Debug, Clone)]
pub struct Checkout {
    pub conversation_id: String,
    pub amount_kurus: i64,
    pub callback_url: String,
    pub buyer: Buyer,
}

/// iyzico accepted the initialize and gave a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub token: String,
    pub payment_page_url: String,
}

/// What retrieve said. Only `payment_status == "SUCCESS"` is a payment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retrieved {
    pub conversation_id: String,
    pub payment_status: String,
    pub paid_kurus: i64,
    pub token: String,
}

fn random_key() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system has a random source");
    hex::encode(bytes)
}

fn url_for(live: bool, path: &str) -> Result<String> {
    let host = host_of(live);
    if host != SANDBOX_HOST && host != LIVE_HOST {
        return Err(AppError::new("iyzico.not_ours"));
    }
    Ok(format!("{}{path}", base(live)))
}

async fn post(
    egress: &Egress,
    keys: &Keys,
    live: bool,
    path: &str,
    body: Vec<u8>,
) -> Result<Value> {
    let url = url_for(live, path)?;
    let random = random_key();
    let authorization = authorization(keys, &random, path, &body);
    let answer = egress
        .call(
            "POST",
            &url,
            vec![
                ("Authorization".into(), authorization),
                ("Content-Type".into(), "application/json".into()),
                ("x-iyzi-rnd".into(), random),
            ],
            body,
        )
        .await
        .map_err(|_| AppError::new("iyzico.unreachable"))?;
    parse_answer(answer)
}

fn parse_answer(answer: Answer) -> Result<Value> {
    let body: Value =
        serde_json::from_slice(&answer.body).map_err(|_| AppError::new("iyzico.refused"))?;
    let status = body.get("status").and_then(Value::as_str).unwrap_or("");
    if status != "success" {
        tracing::info!("iyzico refused a call");
        return Err(AppError::new("iyzico.refused"));
    }
    Ok(body)
}

/// Open iyzico's checkout form for this amount.
pub async fn initialize(
    egress: &Egress,
    keys: &Keys,
    live: bool,
    checkout: &Checkout,
) -> Result<Started> {
    let price = amount_string(checkout.amount_kurus)?;
    let body = serde_json::to_vec(&json!({
        "locale": "tr",
        "conversationId": checkout.conversation_id,
        "price": price,
        "paidPrice": price,
        "currency": CURRENCY,
        "basketId": checkout.conversation_id,
        "paymentGroup": "PRODUCT",
        "callbackUrl": checkout.callback_url,
        "enabledInstallments": [1],
        "buyer": {
            "id": checkout.buyer.id,
            "name": checkout.buyer.name,
            "surname": checkout.buyer.surname,
            "gsmNumber": "+905350000000",
            "email": checkout.buyer.email,
            "identityNumber": checkout.buyer.identity_number,
            "registrationAddress": checkout.buyer.address,
            "ip": checkout.buyer.ip,
            "city": checkout.buyer.city,
            "country": checkout.buyer.country,
            "zipCode": checkout.buyer.zip,
        },
        "shippingAddress": {
            "contactName": format!("{} {}", checkout.buyer.name, checkout.buyer.surname),
            "city": checkout.buyer.city,
            "country": checkout.buyer.country,
            "address": checkout.buyer.address,
            "zipCode": checkout.buyer.zip,
        },
        "billingAddress": {
            "contactName": format!("{} {}", checkout.buyer.name, checkout.buyer.surname),
            "city": checkout.buyer.city,
            "country": checkout.buyer.country,
            "address": checkout.buyer.address,
            "zipCode": checkout.buyer.zip,
        },
        "basketItems": [{
            "id": checkout.conversation_id,
            "name": "Yerly XL",
            "category1": "Software",
            "itemType": "VIRTUAL",
            "price": price,
        }],
    }))
    .map_err(|_| AppError::internal("iyzico.not_written"))?;
    let body = post(egress, keys, live, INIT_PATH, body).await?;
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    let payment_page_url = body
        .get("paymentPageUrl")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    tracing::info!("iyzico checkout initialized");
    Ok(Started {
        token: token.to_string(),
        payment_page_url: payment_page_url.to_string(),
    })
}

/// Fetch the result iyzico stored. The callback is not enough.
pub async fn retrieve(
    egress: &Egress,
    keys: &Keys,
    live: bool,
    token: &str,
    conversation_id: &str,
) -> Result<Retrieved> {
    let body = serde_json::to_vec(&json!({
        "locale": "tr",
        "conversationId": conversation_id,
        "token": token,
    }))
    .map_err(|_| AppError::internal("iyzico.not_written"))?;
    let body = post(egress, keys, live, RETRIEVE_PATH, body).await?;
    let paid = body
        .get("paidPrice")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::new("iyzico.refused"))?;
    let payment_status = body
        .get("paymentStatus")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let conversation = body
        .get("conversationId")
        .and_then(Value::as_str)
        .unwrap_or(conversation_id)
        .to_string();
    tracing::info!("iyzico checkout retrieved");
    Ok(Retrieved {
        conversation_id: conversation,
        payment_status,
        paid_kurus: amount_kurus(paid)?,
        token: token.to_string(),
    })
}
