//! Stored cards through a port this module owns (spec 192, group F).
//!
//! A card number is handed to the provider once and never stored here: what
//! stays is the provider's token, the brand and the last four digits. A charge
//! names the token, and deleting the card tells the provider to forget it.
//!
//! The first adapters are iyzico and Stripe, each reached over the server's own
//! egress and proved against a fake. Money is whole minor units of its
//! currency here, and crosses in the unit the provider's own document names for
//! that currency (`units`). A currency it does not take is refused before
//! anything is sent.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// The providers this round ships an adapter for.
pub const PROVIDERS: [&str; 2] = ["iyzico", "stripe"];

/// What the person typed, and what the provider is asked to keep. The number
/// lives only in this value, on its way out. Not [`Debug`]: a log of this
/// value would be the number and the CVC.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardIn {
    pub provider: String,
    pub card_number: String,
    pub holder: String,
    pub expire_month: String,
    pub expire_year: String,
    pub cvc: String,
    /// What the card is called on this workspace's screen.
    #[serde(default)]
    pub label: Option<String>,
}

/// What a provider answered: its token and what may be shown afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub token: String,
    pub brand: String,
    pub last_four: String,
}

/// One charge: whole minor units of `currency`, which has `places`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charge {
    pub amount_kurus: i64,
    pub currency: String,
    pub places: u32,
    pub description: String,
    /// Sent to a provider that takes one, so the same charge asked again is
    /// one charge there too. Made from this workspace's claim on the charge,
    /// never a caller's own words. Absent when the caller gave no key.
    pub idempotency_key: Option<String>,
}

/// What a charge answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Charged {
    pub reference: String,
    pub state: String,
    pub amount_kurus: i64,
}

/// Keep a card, charge it and forget it. Boxed so a host or a test can hold
/// one implementation.
pub trait Cards: Send + Sync {
    fn store<'a>(
        &'a self,
        card: &'a CardIn,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + 'a>>;

    fn charge<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        charge: &'a Charge,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Charged>> + Send + 'a>>;

    fn forget<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Cards> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Cards) {
    let _ = PORT.set(port);
}

/// The wired port, or the adapters this build carries.
pub fn cards() -> Box<dyn Cards> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(Providers::new()),
    }
}

struct Ref(&'static dyn Cards);

impl Cards for Ref {
    fn store<'a>(
        &'a self,
        card: &'a CardIn,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + 'a>> {
        self.0.store(card, key, base)
    }

    fn charge<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        charge: &'a Charge,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Charged>> + Send + 'a>> {
        self.0.charge(provider, token, charge, key, base)
    }

    fn forget<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.0.forget(provider, token, key, base)
    }
}

pub const IYZICO_BASE: &str = "XLARGE_CARD_IYZICO_BASE";
pub const IYZICO_KEY: &str = "XLARGE_CARD_IYZICO_KEY";
pub const STRIPE_BASE: &str = "XLARGE_CARD_STRIPE_BASE";
pub const STRIPE_KEY: &str = "XLARGE_CARD_STRIPE_KEY";
pub const DEFAULT_IYZICO: &str = "https://sandbox-api.iyzipay.com";
pub const DEFAULT_STRIPE: &str = "https://api.stripe.com";

/// The two adapters, chosen by the card's provider.
pub struct Providers {
    egress: Egress,
}

impl Providers {
    pub fn new() -> Self {
        Self {
            egress: egress::current(),
        }
    }

    pub fn at(egress: Egress) -> Self {
        Self { egress }
    }
}

impl Default for Providers {
    fn default() -> Self {
        Self::new()
    }
}

fn provider_of(provider: &str) -> Result<(&'static str, &'static str)> {
    match provider {
        "iyzico" => Ok((IYZICO_KEY, DEFAULT_IYZICO)),
        "stripe" => Ok((STRIPE_KEY, DEFAULT_STRIPE)),
        other => Err(AppError::new("payment.card_unknown_provider")
            .with("provider", other.to_string())
            .on_field("provider")),
    }
}

/// The key and base a provider is reached with, from the environment unless a
/// caller named them.
pub fn provider_settings(provider: &str) -> Result<(Option<String>, String)> {
    let (key_name, default_base) = provider_of(provider)?;
    let key = std::env::var(key_name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let base = std::env::var(match provider {
        "iyzico" => IYZICO_BASE,
        _ => STRIPE_BASE,
    })
    .ok()
    .map(|value| value.trim().trim_end_matches('/').to_string())
    .filter(|value| !value.is_empty())
    .unwrap_or_else(|| default_base.to_string());
    Ok((key, base))
}

impl Cards for Providers {
    fn store<'a>(
        &'a self,
        card: &'a CardIn,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Token>> + Send + 'a>> {
        Box::pin(async move {
            let Some(key) = key else {
                return Err(
                    AppError::new("payment.card_no_key").with("provider", card.provider.clone())
                );
            };
            let digits: String = card
                .card_number
                .chars()
                .filter(char::is_ascii_digit)
                .collect();
            if digits.len() < 12 {
                return Err(AppError::new("payment.card_bad_number").on_field("cardNumber"));
            }
            match card.provider.as_str() {
                "iyzico" => {
                    let body = serde_json::json!({
                        "cardNumber": digits,
                        "cardHolderName": card.holder,
                        "expireMonth": card.expire_month,
                        "expireYear": card.expire_year,
                        "cvc": card.cvc,
                        "externalId": card.label,
                    })
                    .to_string();
                    let answer = self
                        .egress
                        .call(
                            "POST",
                            &format!("{base}/cardstorage/v1/card"),
                            vec![
                                ("accept".into(), "application/json".into()),
                                ("content-type".into(), "application/json".into()),
                                ("authorization".into(), format!("Bearer {key}")),
                                ("user-agent".into(), "xlarge-erp".into()),
                            ],
                            body.into_bytes(),
                        )
                        .await?;
                    if !(200..300).contains(&answer.status) {
                        return Err(AppError::new("payment.card_refused")
                            .with("provider", "iyzico")
                            .with("status", answer.status.to_string()));
                    }
                    let stored: Stored = serde_json::from_slice(&answer.body)
                        .map_err(|_| AppError::new("payment.card_bad_answer"))?;
                    Ok(Token {
                        token: stored.card_token,
                        brand: stored.card_association.unwrap_or_else(|| "card".into()),
                        last_four: stored.last_four_digits.unwrap_or_else(|| tail(&digits)),
                    })
                }
                "stripe" => {
                    let body = format!(
                        "type=card&card[number]={}&card[exp_month]={}&card[exp_year]={}&card[cvc]={}",
                        encode(&digits),
                        encode(&card.expire_month),
                        encode(&card.expire_year),
                        encode(&card.cvc)
                    );
                    let answer = self
                        .egress
                        .call(
                            "POST",
                            &format!("{base}/v1/payment_methods"),
                            vec![
                                ("accept".into(), "application/json".into()),
                                (
                                    "content-type".into(),
                                    "application/x-www-form-urlencoded".into(),
                                ),
                                ("authorization".into(), format!("Bearer {key}")),
                                ("user-agent".into(), "xlarge-erp".into()),
                            ],
                            body.into_bytes(),
                        )
                        .await?;
                    if !(200..300).contains(&answer.status) {
                        return Err(AppError::new("payment.card_refused")
                            .with("provider", "stripe")
                            .with("status", answer.status.to_string()));
                    }
                    let stored: StripeCard = serde_json::from_slice(&answer.body)
                        .map_err(|_| AppError::new("payment.card_bad_answer"))?;
                    Ok(Token {
                        token: stored.id,
                        brand: stored
                            .card
                            .as_ref()
                            .and_then(|card| card.brand.clone())
                            .unwrap_or_else(|| "card".into()),
                        last_four: stored
                            .card
                            .as_ref()
                            .and_then(|card| card.last4.clone())
                            .unwrap_or_else(|| tail(&digits)),
                    })
                }
                other => Err(AppError::new("payment.card_unknown_provider")
                    .with("provider", other.to_string())),
            }
        })
    }

    fn charge<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        charge: &'a Charge,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Charged>> + Send + 'a>> {
        Box::pin(async move {
            let Some(key) = key else {
                return Err(
                    AppError::new("payment.card_no_key").with("provider", provider.to_string())
                );
            };
            if charge.amount_kurus <= 0 {
                return Err(AppError::new("payment.card_bad_amount").on_field("amountKurus"));
            }
            match provider {
                "iyzico" => {
                    let price = counted(provider, charge)?.words();
                    let body = serde_json::json!({
                        "locale": "tr",
                        "conversationId": charge.description,
                        "price": price,
                        "paidPrice": price,
                        "currency": charge.currency,
                        "cardToken": token,
                        "paymentGroup": "PRODUCT",
                    })
                    .to_string();
                    let answer = self
                        .egress
                        .call(
                            "POST",
                            &format!("{base}/payment/3dsecure/auth"),
                            vec![
                                ("accept".into(), "application/json".into()),
                                ("content-type".into(), "application/json".into()),
                                ("authorization".into(), format!("Bearer {key}")),
                                ("user-agent".into(), "xlarge-erp".into()),
                            ],
                            body.into_bytes(),
                        )
                        .await?;
                    if !(200..300).contains(&answer.status) {
                        return Err(AppError::new("payment.card_refused")
                            .with("provider", "iyzico")
                            .with("status", answer.status.to_string()));
                    }
                    let paid: ChargedIyzico = serde_json::from_slice(&answer.body)
                        .map_err(|_| AppError::new("payment.card_bad_answer"))?;
                    if paid.status.as_deref() == Some("failure") {
                        return Err(
                            AppError::new("payment.card_declined").with("provider", "iyzico")
                        );
                    }
                    Ok(Charged {
                        reference: paid
                            .payment_id
                            .or(paid.payment_transaction_id)
                            .unwrap_or_default(),
                        state: paid.status.unwrap_or_else(|| "success".into()),
                        amount_kurus: charge.amount_kurus,
                    })
                }
                "stripe" => {
                    let body = format!(
                        "amount={}&currency={}&payment_method={}&confirm=true&description={}",
                        counted(provider, charge)?.units,
                        encode(&charge.currency.to_ascii_lowercase()),
                        encode(token),
                        encode(&charge.description)
                    );
                    let mut headers = vec![
                        ("accept".into(), "application/json".into()),
                        (
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        ),
                        ("authorization".into(), format!("Bearer {key}")),
                        ("user-agent".into(), "xlarge-erp".into()),
                    ];
                    // Stripe answers the same key with the first charge.
                    if let Some(once) = charge.idempotency_key.as_deref() {
                        headers.push(("idempotency-key".into(), once.to_string()));
                    }
                    let answer = self
                        .egress
                        .call(
                            "POST",
                            &format!("{base}/v1/payment_intents"),
                            headers,
                            body.into_bytes(),
                        )
                        .await?;
                    if !(200..300).contains(&answer.status) {
                        return Err(AppError::new("payment.card_refused")
                            .with("provider", "stripe")
                            .with("status", answer.status.to_string()));
                    }
                    let paid: StripeCharge = serde_json::from_slice(&answer.body)
                        .map_err(|_| AppError::new("payment.card_bad_answer"))?;
                    if paid.status.as_deref() == Some("requires_payment_method") {
                        return Err(
                            AppError::new("payment.card_declined").with("provider", "stripe")
                        );
                    }
                    Ok(Charged {
                        reference: paid.id,
                        state: paid.status.unwrap_or_else(|| "succeeded".into()),
                        amount_kurus: charge.amount_kurus,
                    })
                }
                other => Err(AppError::new("payment.card_unknown_provider")
                    .with("provider", other.to_string())),
            }
        })
    }

    fn forget<'a>(
        &'a self,
        provider: &'a str,
        token: &'a str,
        key: Option<&'a str>,
        base: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let Some(key) = key else {
                return Err(
                    AppError::new("payment.card_no_key").with("provider", provider.to_string())
                );
            };
            let (method, url) = match provider {
                "iyzico" => (
                    "DELETE",
                    format!("{base}/cardstorage/v1/card?cardToken={}", encode(token)),
                ),
                "stripe" => (
                    "POST",
                    format!("{base}/v1/payment_methods/{}/detach", encode(token)),
                ),
                other => {
                    return Err(AppError::new("payment.card_unknown_provider")
                        .with("provider", other.to_string()));
                }
            };
            let answer = self
                .egress
                .call(
                    method,
                    &url,
                    vec![
                        ("accept".into(), "application/json".into()),
                        ("authorization".into(), format!("Bearer {key}")),
                        ("user-agent".into(), "xlarge-erp".into()),
                    ],
                    Vec::new(),
                )
                .await?;
            if !(200..300).contains(&answer.status) && answer.status != 404 {
                return Err(AppError::new("payment.card_refused")
                    .with("provider", provider.to_string())
                    .with("status", answer.status.to_string()));
            }
            Ok(())
        })
    }
}

#[derive(Deserialize)]
struct Stored {
    #[serde(rename = "cardToken", default)]
    card_token: String,
    #[serde(rename = "cardAssociation", default)]
    card_association: Option<String>,
    #[serde(rename = "lastFourDigits", default)]
    last_four_digits: Option<String>,
}

#[derive(Deserialize)]
struct StripeCard {
    id: String,
    #[serde(default)]
    card: Option<StripeDetails>,
}

#[derive(Deserialize)]
struct StripeDetails {
    #[serde(default)]
    brand: Option<String>,
    #[serde(default)]
    last4: Option<String>,
}

#[derive(Deserialize)]
struct ChargedIyzico {
    #[serde(rename = "paymentId", default)]
    payment_id: Option<String>,
    #[serde(rename = "paymentTransactionId", default)]
    payment_transaction_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct StripeCharge {
    id: String,
    #[serde(default)]
    status: Option<String>,
}

fn tail(digits: &str) -> String {
    let len = digits.len();
    digits[len.saturating_sub(4)..].to_string()
}

/// A charge as its provider counts it.
fn counted(provider: &str, charge: &Charge) -> Result<crate::units::Counted> {
    crate::units::sent(
        provider,
        charge.amount_kurus,
        &charge.currency,
        charge.places,
    )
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

/// One stored card as a charge or a delete reads it. The token stays here so
/// the provider can be asked. A screen does not read this.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StoredCard {
    pub id: String,
    pub provider: String,
    pub card_token: String,
    pub brand: String,
    pub last_four: String,
    pub label: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub created_by: String,
    pub version: i64,
}

/// One stored card as a screen reads it. Never the number, and never the
/// token: the token pays.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ShownCard {
    pub id: String,
    pub provider: String,
    pub brand: String,
    pub last_four: String,
    pub label: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub created_by: String,
    pub version: i64,
}

/// What a screen and the door may see of a stored card. Never the token.
pub fn shown_of(card: &StoredCard) -> ShownCard {
    ShownCard {
        id: card.id.clone(),
        provider: card.provider.clone(),
        brand: card.brand.clone(),
        last_four: card.last_four.clone(),
        label: card.label.clone(),
        created_at: card.created_at,
        created_by: card.created_by.clone(),
        version: card.version,
    }
}

const FIELDS: &str = "record::id(id) AS id, provider, card_token, brand, last_four, label, \
                      created_at, created_by.email AS created_by, version";

const LIST_FIELDS: &str = "record::id(id) AS id, provider, brand, last_four, label, \
                           created_at, created_by.email AS created_by, version";

/// The cards this workspace keeps, newest first. The token is not selected.
pub async fn listed(handle: &xlarge_platform::db::Handle) -> Result<Vec<ShownCard>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM stored_card ORDER BY created_at DESC"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Keep a card: the provider is asked once, and only its token is written.
pub async fn store(ctx: &xlarge_platform::context::Ctx, card: CardIn) -> Result<StoredCard> {
    let (key, base) = provider_settings(&card.provider)?;
    let token = cards().store(&card, key.as_deref(), &base).await?;
    let id = xlarge_platform::ids::new_id();
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('stored_card', $id) SET
                 provider = $provider, card_token = $card_token, brand = $brand,
                 last_four = $last_four, label = $label,
                 created_by = type::record('app_user', $by)
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("provider", card.provider))
        .bind(("card_token", token.token))
        .bind(("brand", token.brand))
        .bind(("last_four", token.last_four))
        .bind(("label", card.label.map(|label| label.trim().to_string())))
        .bind(("by", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    found
        .take::<Option<StoredCard>>(0)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::internal("payment.card_not_stored"))
}

/// What a charge asks: which card, and how many minor currency units.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Charging {
    pub card: String,
    pub amount_kurus: i64,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// The same key again is the same charge. Absent, each call is a new one.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

async fn one(handle: &xlarge_platform::db::Handle, id: &str) -> Result<StoredCard> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('stored_card', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let card: Option<StoredCard> = found.take(0).map_err(AppError::from)?;
    card.ok_or_else(|| AppError::not_found("payment.card_missing").with("id", id))
}

/// The longest idempotency key taken. A UUID is 36; room for a client's own.
const LONGEST_KEY: usize = 200;

fn charge_key(asked: Option<String>) -> Result<Option<String>> {
    let Some(raw) = asked else {
        return Ok(None);
    };
    let key = raw.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if key.len() > LONGEST_KEY || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(AppError::new("payment.bad_idempotency_key").on_field("idempotencyKey"));
    }
    Ok(Some(key.to_string()))
}

#[derive(Deserialize, SurrealValue)]
struct KeptCharge {
    reference: String,
    state: String,
    amount_kurus: i64,
}

async fn charge_by_key(
    handle: &xlarge_platform::db::Handle,
    key: &str,
) -> Result<Option<KeptCharge>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT reference, state, amount_kurus FROM card_charge
             WHERE idempotency_key = $key {READ_AND} LIMIT 1"
        ))
        .bind(("key", key.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn answered(row: KeptCharge) -> Result<Charged> {
    if row.state == "held" {
        return Err(AppError::new("payment.charge_in_flight"));
    }
    Ok(Charged {
        reference: row.reference,
        state: row.state,
        amount_kurus: row.amount_kurus,
    })
}

/// Charge one stored card and keep what the provider answered. The charge
/// belongs to the company it was made in: it names no document.
///
/// A key claims the row before the provider is asked. A second click with
/// that key returns the first charge and does not ask again. The claim stays
/// until the provider has answered: a call with no answer may have taken the
/// money, so the same key is then told the charge is in flight. A provider
/// that takes a key is sent one made from the claim.
pub async fn charge(ctx: &xlarge_platform::context::Ctx, asking: Charging) -> Result<Charged> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    if asking.amount_kurus <= 0 {
        return Err(AppError::new("payment.card_bad_amount").on_field("amountKurus"));
    }
    let made_in = company::write_company(ctx.handle(), None)?;
    let once = charge_key(asking.idempotency_key)?;
    if let Some(key) = once.as_deref()
        && let Some(row) = charge_by_key(ctx.handle(), key).await?
    {
        return answered(row);
    }
    let card = one(ctx.handle(), &asking.card).await?;
    let (key, base) = provider_settings(&card.provider)?;
    let currency = match asking
        .currency
        .map(|currency| currency.trim().to_ascii_uppercase())
        .filter(|currency| !currency.is_empty())
    {
        Some(currency) => currency,
        None => {
            xlarge_platform::tenant::get_by_handle(ctx)
                .await?
                .base_currency
        }
    };
    let mut charge = Charge {
        amount_kurus: asking.amount_kurus,
        places: xlarge_module_sales::published::places_of(ctx.handle(), &currency).await?,
        currency,
        description: asking.description.unwrap_or_else(|| {
            format!(
                "Charge on {}",
                card.label.clone().unwrap_or_else(|| card.last_four.clone())
            )
        }),
        idempotency_key: None,
    };
    let claimed = if let Some(idem) = once.clone() {
        Some(claim(ctx, &made_in, &card, &charge, &idem).await?)
    } else {
        None
    };
    if let Some(already) = claimed.as_ref().and_then(|claim| claim.finished.clone()) {
        return Ok(already);
    }
    charge.idempotency_key = claimed
        .as_ref()
        .map(|claim| format!("xlarge-card-charge-{}", claim.id));
    let charged = match cards()
        .charge(
            &card.provider,
            &card.card_token,
            &charge,
            key.as_deref(),
            &base,
        )
        .await
    {
        Ok(charged) => charged,
        Err(err) => {
            if let Some(claim) = &claimed
                && took_nothing(&err)
            {
                let _ = release(ctx, &claim.id).await;
            }
            return Err(err);
        }
    };
    if let Some(claim) = claimed {
        ctx.handle()
            .guarded(
                "UPDATE type::record('card_charge', $id) SET
                     reference = $reference, state = $state
                 WHERE state = 'held'",
            )
            .bind("id", claim.id)
            .bind("reference", charged.reference.clone())
            .bind("state", charged.state.clone())
            .run()
            .await?;
        return Ok(charged);
    }
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('card_charge', $id) SET
                 company = type::record('company', $company),
                 card = type::record('stored_card', $card), provider = $provider,
                 reference = $reference, state = $state,
                 amount_kurus = $amount, currency = $currency,
                 created_by = type::record('app_user', $by)",
        )
        .bind(("id", id))
        .bind(("company", made_in))
        .bind(("card", card.id))
        .bind(("provider", card.provider))
        .bind(("reference", charged.reference.clone()))
        .bind(("state", charged.state.clone()))
        .bind(("amount", charged.amount_kurus))
        .bind(("currency", charge.currency))
        .bind(("by", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(charged)
}

struct Claim {
    id: String,
    /// Set when another call already owns this key, so the provider is not asked.
    finished: Option<Charged>,
}

/// Write the key before the provider is asked. A duplicate is the charge
/// that won, or a charge still in flight.
async fn claim(
    ctx: &xlarge_platform::context::Ctx,
    made_in: &str,
    card: &StoredCard,
    charge: &Charge,
    key: &str,
) -> Result<Claim> {
    let id = xlarge_platform::ids::new_id();
    let inserted = ctx
        .handle()
        .guarded(
            "CREATE type::record('card_charge', $id) SET
                 company = type::record('company', $company),
                 card = type::record('stored_card', $card), provider = $provider,
                 reference = '', state = 'held', idempotency_key = $key,
                 amount_kurus = $amount, currency = $currency,
                 created_by = type::record('app_user', $by)",
        )
        .bind("id", id.clone())
        .bind("company", made_in)
        .bind("card", card.id.clone())
        .bind("provider", card.provider.clone())
        .bind("key", key.to_string())
        .bind("amount", charge.amount_kurus)
        .bind("currency", charge.currency.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await;
    if let Err(err) = inserted {
        if err.code == "db.duplicate" {
            let found = charge_by_key(ctx.handle(), key)
                .await?
                .ok_or_else(|| err.clone())?;
            return Ok(Claim {
                id,
                finished: Some(answered(found)?),
            });
        }
        return Err(err);
    }
    Ok(Claim { id, finished: None })
}

/// Whether a failed charge took nothing for certain: it was never sent, or
/// the provider answered no. A call sent with no answer back, a server error,
/// or an answer that cannot be read may have taken the money.
fn took_nothing(err: &AppError) -> bool {
    match err.code.as_str() {
        "payment.card_no_key"
        | "payment.card_bad_amount"
        | "payment.card_unknown_provider"
        | "payment.provider_currency"
        | "payment.provider_amount"
        | "payment.card_declined"
        | "egress.address_refused"
        | "egress.https_only"
        | "egress.name_not_found"
        | "egress.bad_method" => true,
        // A refusal the provider stands by. A timeout (408) or a key still in
        // flight there (409) is no answer yet.
        "payment.card_refused" => err
            .params
            .get("status")
            .and_then(|status| status.parse::<u16>().ok())
            .is_some_and(|status| (400..500).contains(&status) && status != 408 && status != 409),
        _ => false,
    }
}

/// Drop a claim the provider has answered no to, so the same key may try
/// again. Never after a call that may have taken the money.
async fn release(ctx: &xlarge_platform::context::Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .guarded("DELETE type::record('card_charge', $id) WHERE state = 'held'")
        .bind("id", id.to_string())
        .run()
        .await?;
    Ok(())
}

/// Forget one card here and at the provider.
pub async fn delete(ctx: &xlarge_platform::context::Ctx, id: &str) -> Result<StoredCard> {
    let card = one(ctx.handle(), id).await?;
    let (key, base) = provider_settings(&card.provider)?;
    cards()
        .forget(&card.provider, &card.card_token, key.as_deref(), &base)
        .await?;
    ctx.handle()
        .conn()
        .query("DELETE type::record('stored_card', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(card)
}

/// Whether a card or terminal key is absent, as the screen reads it. A test
/// that wires a port counts as having one.
pub fn keys_missing() -> bool {
    PORT.get().is_none()
        && std::env::var(IYZICO_KEY).is_err()
        && std::env::var(STRIPE_KEY).is_err()
        && std::env::var(crate::terminal::KEY).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer, Deliver, Outgoing, Resolve};

    fn at(status: u16, body: &str, seen: Arc<Mutex<Vec<Outgoing>>>) -> Providers {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            seen.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(Answer { status, body }) })
        });
        Providers::at(Egress::stand_in(resolve, send))
    }

    fn card(provider: &str) -> CardIn {
        CardIn {
            provider: provider.into(),
            card_number: "4111 1111 1111 1111".into(),
            holder: "Ada Lens".into(),
            expire_month: "12".into(),
            expire_year: "2030".into(),
            cvc: "123".into(),
            label: Some("Company card".into()),
        }
    }

    #[tokio::test]
    async fn iyzico_keeps_a_token_and_never_the_number() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"cardToken":"iyz-token","cardAssociation":"VISA","lastFourDigits":"1111"}"#,
            seen.clone(),
        );
        let token = port
            .store(&card("iyzico"), Some("k"), DEFAULT_IYZICO)
            .await?;
        assert_eq!(token.token, "iyz-token");
        assert_eq!(token.last_four, "1111");
        let calls = seen.lock().expect("seen");
        let body = String::from_utf8_lossy(&calls[0].body);
        assert!(body.contains("\"cardNumber\":\"4111111111111111\""));
        assert!(!body.contains("\"cardToken\""));
        Ok(())
    }

    #[tokio::test]
    async fn a_charge_crosses_as_whole_kurus() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(200, r#"{"id":"pi_1","status":"succeeded"}"#, seen.clone());
        let charged = port
            .charge(
                "stripe",
                "pm_1",
                &Charge {
                    amount_kurus: 12345,
                    currency: "TRY".into(),
                    places: 2,
                    description: "An order".into(),
                    idempotency_key: Some("xlarge-card-charge-1".into()),
                },
                Some("sk"),
                DEFAULT_STRIPE,
            )
            .await?;
        assert_eq!(charged.amount_kurus, 12345);
        assert_eq!(charged.reference, "pi_1");
        let calls = seen.lock().expect("seen");
        let body = String::from_utf8_lossy(&calls[0].body);
        assert!(body.contains("amount=12345"), "{body}");
        assert!(body.contains("currency=try"), "{body}");
        // A retry of this charge is the same charge at Stripe.
        assert!(
            calls[0]
                .headers
                .iter()
                .any(|(name, value)| name == "idempotency-key" && value == "xlarge-card-charge-1"),
            "{:?}",
            calls[0]
                .headers
                .iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_same_amount_comes_back_unchanged_from_iyzico() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"status":"success","paymentId":"pay-1"}"#,
            seen.clone(),
        );
        let charged = port
            .charge(
                "iyzico",
                "iyz-token",
                &Charge {
                    amount_kurus: 999,
                    currency: "TRY".into(),
                    places: 2,
                    description: "A coffee".into(),
                    idempotency_key: None,
                },
                Some("k"),
                DEFAULT_IYZICO,
            )
            .await?;
        assert_eq!(charged.amount_kurus, 999);
        let calls = seen.lock().expect("seen");
        let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("json");
        assert_eq!(body["price"], "9.99");
        assert_eq!(body["cardToken"], "iyz-token");
        Ok(())
    }

    /// Yen, dinars and lira through both adapters: each in the unit the
    /// provider's document names, and nothing sent for a currency it does not.
    #[tokio::test]
    async fn a_charge_is_sent_as_the_provider_counts_its_currency() -> Result<()> {
        for (provider, currency, places, sent) in [
            ("iyzico", "TRY", 2, Some("\"price\":\"12.34\"")),
            ("iyzico", "JPY", 0, None),
            ("iyzico", "KWD", 3, None),
            ("stripe", "TRY", 2, Some("amount=1234&currency=try")),
            ("stripe", "JPY", 0, Some("amount=1234&currency=jpy")),
            ("stripe", "KWD", 3, None),
            ("stripe", "ISK", 0, Some("amount=123400&currency=isk")),
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let port = at(
                200,
                r#"{"id":"pi_1","paymentId":"pay-1","status":"succeeded"}"#,
                seen.clone(),
            );
            let charge = Charge {
                amount_kurus: 1234,
                currency: currency.into(),
                places,
                description: "A coffee".into(),
                idempotency_key: None,
            };
            let charged = port
                .charge(provider, "token", &charge, Some("k"), "https://pay.example")
                .await;
            let calls = seen.lock().expect("seen");
            match sent {
                Some(sent) => {
                    assert_eq!(charged?.amount_kurus, 1234, "{provider} {currency}");
                    let body = String::from_utf8_lossy(&calls[0].body);
                    assert!(body.contains(sent), "{provider} {currency}: {body}");
                }
                None => {
                    let why = charged.expect_err("a currency it does not take");
                    assert_eq!(why.code, "payment.provider_currency");
                    assert!(took_nothing(&why), "the same key may try again");
                    assert!(calls.is_empty(), "{provider} {currency}: nothing is sent");
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_call() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(200, "{}", seen.clone());
        assert_eq!(
            port.store(&card("iyzico"), None, DEFAULT_IYZICO)
                .await
                .expect_err("no key")
                .code,
            "payment.card_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn forgetting_a_card_asks_the_provider_once() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(200, "{}", seen.clone());
        port.forget("stripe", "pm_1", Some("sk"), DEFAULT_STRIPE)
            .await?;
        let calls = seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert!(calls[0].url.ends_with("/v1/payment_methods/pm_1/detach"));
        Ok(())
    }
}
