//! Paying a hosted workspace (spec 171): a month by card through iyzico, or
//! a quarter or a year by bank transfer.
//!
//! The callback alone extends nothing. A retrieve that says SUCCESS for our
//! conversation id and the exact amount extends `paid_until` by one month,
//! once, even when the callback and the webhook both arrive. A transfer is
//! asked for with a short reference; the operator marking it received is
//! what extends the period, once, and a request older than seven days lapses.
//! The IBAN and the name on the account are read when the instructions are
//! shown. They are not stored on the request.

use std::sync::Mutex;

use chrono::{Months, NaiveDate};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::egress::Egress;
use crate::error::{AppError, Result};
use crate::ids;
use crate::iyzico::{self, Buyer, Checkout, Keys, Retrieved};

/// Where iyzico sends the browser after the form.
pub const CALLBACK_PATH: &str = "/pay/iyzico/callback";
/// Where iyzico sends the webhook.
pub const WEBHOOK_PATH: &str = "/pay/iyzico/webhook";

/// The pre-information form, the distance contract, and the cancellation
/// page. The first two are also the links beside the pay button.
pub const PRE_INFORMATION_URL: &str = "https://yerly.tech/yasal/on-bilgilendirme/";
pub const DISTANCE_CONTRACT_URL: &str = "https://yerly.tech/yasal/mesafeli-satis/";
pub const CANCELLATION_URL: &str = "https://yerly.tech/yasal/cayma/";

/// The wording of the three boxes, dated the day it was approved. A new
/// sentence is a new version, kept with the order.
pub const CONSENT_VERSION: &str = "2026-11-03";

/// Turkish sale VAT, in percent. Shown beside the total. The amount asked
/// of iyzico and of the bank stays the net the price list names.
pub const VAT_PERCENT: i64 = 20;

static SERVED: Mutex<Option<(Keys, bool, Egress)>> = Mutex::new(None);
tokio::task_local! {
    /// A test's client, scoped to its task so parallel tests cannot replace
    /// one another's fake. Production uses `SERVED`.
    static TASK_SERVED: (Keys, bool, Egress);
}
static IBAN: Mutex<Option<String>> = Mutex::new(None);
static HOLDER: Mutex<Option<String>> = Mutex::new(None);

/// How many days a transfer request stays valid.
pub const TRANSFER_DAYS: i64 = 7;
/// The company's IBAN, from the environment or the server's file.
pub const IBAN_SETTING: &str = "XLARGE_TRANSFER_IBAN";
pub const IBAN_FILE: &str = "XLARGE_TRANSFER_IBAN_FILE";
/// The name on that account, shown beside the IBAN. Unset, the instructions
/// name the IBAN and no holder.
pub const HOLDER_SETTING: &str = "XLARGE_TRANSFER_HOLDER";
pub const HOLDER_FILE: &str = "XLARGE_TRANSFER_HOLDER_FILE";

/// The client this process uses: a test's fake, or the server's keys and the
/// process egress.
pub fn serve(keys: Keys, live: bool, egress: Egress) {
    *SERVED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((keys, live, egress));
}

/// Run `fut` with its own client, so parallel tests never share a fake.
pub async fn with_serve<F, T>(keys: Keys, live: bool, egress: Egress, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    TASK_SERVED.scope((keys, live, egress), fut).await
}

pub fn client() -> Result<(Keys, bool, Egress)> {
    if let Ok(served) = TASK_SERVED.try_with(|served| served.clone()) {
        return Ok(served);
    }
    if let Some(served) = SERVED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        return Ok(served);
    }
    Ok((
        iyzico::keys()?,
        iyzico::live_from(std::env::var(iyzico::LIVE_SETTING).ok().as_deref()),
        crate::egress::current(),
    ))
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Row {
    tenant: String,
    checkout_token: Option<String>,
    amount_kurus: i64,
    state: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, SurrealValue)]
struct Outcome {
    outcome: String,
    paid_until: Option<String>,
}

/// What applying did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub tenant: String,
    pub conversation_id: String,
    pub paid_until: String,
    pub already: bool,
}

/// The pre-information form, the distance contract, and the withdrawal
/// statement, as the owner ticked them. All three have to be true. A missing
/// box arrives as false, and false is a refusal: nothing is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Consents {
    pub pre_information: bool,
    pub distance_contract: bool,
    pub no_withdrawal: bool,
}

fn require_consent(consents: Consents) -> Result<()> {
    if consents.pre_information && consents.distance_contract && consents.no_withdrawal {
        Ok(())
    } else {
        Err(AppError::new("pay.consent_required"))
    }
}

// turkish-on-purpose: the domain documentation keeps the Turkish tax and subunit names.
/// KDV on a net amount in kuruş, half-up to a whole kuruş. Not a float.
pub fn vat_on(net_kurus: i64) -> i64 {
    if net_kurus <= 0 {
        return 0;
    }
    net_kurus.saturating_mul(VAT_PERCENT).saturating_add(50) / 100
}

// turkish-on-purpose: the domain documentation keeps the Turkish tax and subunit names.
/// The net plus its KDV, in kuruş. What the screen shows as the total.
pub fn total_with_vat(net_kurus: i64) -> i64 {
    net_kurus.saturating_add(vat_on(net_kurus))
}

/// The confirmation, in every language, with the three pages.
pub fn confirmation_mail() -> (String, String) {
    (
        crate::i18n::in_every_language("pay.mail.confirmed.subject", &[]),
        crate::i18n::in_every_language(
            "pay.mail.confirmed",
            &[
                ("form", PRE_INFORMATION_URL),
                ("contract", DISTANCE_CONTRACT_URL),
                ("cancel", CANCELLATION_URL),
            ],
        ),
    )
}

/// Start a month by card. Stores the order, asks iyzico for a form, and
/// returns the page the person must open. Nothing is paid yet.
pub async fn start_month(
    platform: &Handle,
    tenant: &str,
    amount_kurus: i64,
    callback_url: &str,
    buyer: Buyer,
    consents: Consents,
) -> Result<iyzico::Started> {
    require_consent(consents)?;
    if amount_kurus <= 0 {
        return Err(AppError::new("pay.nothing_due"));
    }
    let (keys, live, egress) = client()?;
    let conversation_id = ids::new_id();
    platform
        .conn()
        .query(
            "CREATE hosted_payment SET
                 tenant = $tenant, conversation_id = $conversation,
                 amount_kurus = $amount, period = 'month', state = 'started',
                 pre_information = $pre, distance_contract = $contract,
                 no_withdrawal = $withdrawal,
                 consent_version = $version, consent_at = time::now()",
        )
        .bind(("conversation", conversation_id.clone()))
        .bind(("tenant", tenant.to_string()))
        .bind(("amount", amount_kurus))
        .bind(("pre", true))
        .bind(("contract", true))
        .bind(("withdrawal", true))
        .bind(("version", CONSENT_VERSION.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let started = iyzico::initialize(
        &egress,
        &keys,
        live,
        &Checkout {
            conversation_id: conversation_id.clone(),
            amount_kurus,
            callback_url: callback_url.to_string(),
            buyer,
        },
    )
    .await?;
    // The token is stored in this same step, before the page is handed back.
    // A crash before the statement leaves the row started with no token; the
    // callback still carries the token and [`apply_token`] retrieves the order.
    let stored = remember_token(platform, &conversation_id, &started.token).await?;
    if !stored {
        return Err(AppError::internal("pay.not_written"));
    }
    Ok(started)
}

/// Apply a retrieve: SUCCESS, our conversation, the exact amount, once.
pub async fn apply_retrieve(
    platform: &Handle,
    retrieved: &Retrieved,
    today: &str,
) -> Result<Applied> {
    if retrieved.payment_status != "SUCCESS" {
        return Err(AppError::new("pay.not_success"));
    }
    let Some(row) = payment(platform, &retrieved.conversation_id).await? else {
        return Err(AppError::new("pay.no_such"));
    };
    if retrieved.paid_kurus != row.amount_kurus {
        return Err(AppError::new("pay.amount_mismatch"));
    }
    apply_row(platform, &retrieved.conversation_id, &row, today).await
}

/// Retrieve from iyzico by token, then apply. The callback's token is not
/// enough on its own: the retrieve has to name our order and our amount.
///
/// A started row whose token was never stored is still that order. iyzico says
/// back whatever conversation the question carries, so the order is read from
/// the basket the page was opened for; the token is written onto its row, and
/// the month is applied. A later webhook can then find the token.
pub async fn apply_token(platform: &Handle, token: &str, today: &str) -> Result<Applied> {
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::new("pay.no_token"));
    }
    let (keys, live, egress) = client()?;
    let known = conversation_for_token(platform, token).await?;
    let hint = known.clone().unwrap_or_default();
    let mut retrieved = iyzico::retrieve(&egress, &keys, live, token, &hint).await?;
    if known.is_none() {
        retrieved.conversation_id = retrieved.basket_id.clone().unwrap_or_default();
    }
    if retrieved.conversation_id.is_empty() {
        return Err(AppError::new("pay.no_such"));
    }
    match known {
        Some(conversation_id) if conversation_id != retrieved.conversation_id => {
            return Err(AppError::new("pay.no_such"));
        }
        Some(_) => {}
        None => {
            let stored = remember_token(platform, &retrieved.conversation_id, token).await?;
            if !stored {
                return Err(AppError::new("pay.no_such"));
            }
        }
    }
    apply_retrieve(platform, &retrieved, today).await
}

/// A webhook that already passed the V3 check: retrieve, then apply.
pub async fn apply_webhook(
    platform: &Handle,
    conversation_id: &str,
    today: &str,
) -> Result<Applied> {
    let Some(row) = payment(platform, conversation_id).await? else {
        return Err(AppError::new("pay.no_such"));
    };
    let token = row
        .checkout_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| AppError::new("pay.no_token"))?;
    let (keys, live, egress) = client()?;
    let retrieved = iyzico::retrieve(&egress, &keys, live, token, conversation_id).await?;
    apply_retrieve(platform, &retrieved, today).await
}

async fn apply_row(
    platform: &Handle,
    conversation_id: &str,
    row: &Row,
    today: &str,
) -> Result<Applied> {
    // One writer at a time in this process. The in-memory engine loses an
    // update when two of them meet on one billing row (measured on the series
    // counter). Another server is answered with a conflict, and the body runs
    // again from the date the winner stored.
    let _turn = platform.turn().lock().await;
    let body = format!(
        "LET $row = SELECT * FROM hosted_payment WHERE conversation_id = $conversation LIMIT 1;
         IF array::len($row) = 0 {{ RETURN {{ outcome: 'missing', paid_until: NONE }} }};
         IF $row[0].state = 'applied' {{ RETURN {{ outcome: 'already', paid_until: NONE }} }};
         LET $moved = (UPDATE hosted_payment SET state = 'applied'
             WHERE conversation_id = $conversation AND state = 'started' RETURN AFTER);
         IF array::len($moved) = 0 {{ RETURN {{ outcome: 'already', paid_until: NONE }} }};
         {}",
        extend_billing("$bill.period")
    );
    let mut committed = platform
        .guarded(body)
        .bind("conversation", conversation_id)
        .bind("tenant", &row.tenant)
        .bind("today", today)
        .bind("months", 1_i64)
        .bind("who", "iyzico")
        .run_block()
        .await?;
    let rows: Vec<Outcome> = committed.answer()?;
    let outcome = rows
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("pay.not_written"))?;
    applied_outcome(platform, &row.tenant, conversation_id, today, outcome).await
}

async fn applied_outcome(
    platform: &Handle,
    tenant: &str,
    conversation_id: &str,
    today: &str,
    outcome: Outcome,
) -> Result<Applied> {
    match outcome.outcome.as_str() {
        "missing" => Err(AppError::new("pay.no_such")),
        "lapsed" => Err(AppError::new("pay.lapsed")),
        "already" => Ok(Applied {
            tenant: tenant.to_string(),
            conversation_id: conversation_id.to_string(),
            paid_until: crate::prices::billing_of(platform, tenant)
                .await?
                .and_then(|billing| billing.paid_until)
                .unwrap_or_else(|| today.to_string()),
            already: true,
        }),
        "applied" => Ok(Applied {
            tenant: tenant.to_string(),
            conversation_id: conversation_id.to_string(),
            paid_until: outcome
                .paid_until
                .ok_or_else(|| AppError::internal("pay.not_written"))?,
            already: false,
        }),
        _ => Err(AppError::internal("pay.not_written")),
    }
}

/// The next `paid_until`, computed inside the billing `UPDATE` from the
/// date that row holds at the moment of the write.
///
/// Two payments that both read the date in Rust and then store it write the
/// same next day. The addition has to happen in the statement, the way a
/// series takes its next number. `$today` is `YYYY-MM-DD` and `$months` is
/// how many to add. 31 January plus one month is 28 February, or 29 in a
/// leap year: the same rule as [`add_months`].
const NEXT_PAID_UNTIL: &str = r#"{
    LET $current = paid_until;
    LET $start = IF $current != NONE AND type::string($current) >= $today THEN type::string($current) ELSE $today END;
    LET $when = <datetime> string::concat($start, 'T00:00:00Z');
    LET $total = time::year($when) * 12 + time::month($when) - 1 + $months;
    LET $next_year = <int> math::floor($total / 12);
    LET $next_month = <int> math::floor($total % 12) + 1;
    LET $leap = time::is_leap_year(time::set_year(<datetime> '2000-01-01T00:00:00Z', $next_year));
    LET $dim = IF $next_month = 2 THEN
        IF $leap THEN 29 ELSE 28 END
    ELSE IF $next_month = 4 OR $next_month = 6 OR $next_month = 9 OR $next_month = 11 THEN
        30
    ELSE
        31
    END;
    LET $day = time::day($when);
    LET $next_day = IF $day > $dim THEN $dim ELSE $day END;
    RETURN time::format(
        time::set_day(
            time::set_month(
                time::set_year(<datetime> '2000-01-01T00:00:00Z', $next_year),
                $next_month
            ),
            $next_day
        ),
        '%Y-%m-%d'
    );
}"#;

/// JSON of the billing row, for the history written in the same transaction.
/// `$bill` is that row. `paid_until` and `period` are expressions.
fn billing_history_json(paid_until: &str, period: &str) -> String {
    format!(
        "encoding::json::encode({{ \
            apps: $bill.apps ?? [], \
            bundles: $bill.bundles ?? [], \
            freeApp: $bill.free_app, \
            period: {period}, \
            paidUntil: {paid_until}, \
            priceVersion: $bill.price_version, \
            country: $bill.country, \
            currency: $bill.currency, \
            grandfathered: $bill.grandfathered ?? false \
        }})"
    )
}

/// Read the billing row and extend `paid_until` from the date it holds.
///
/// `period` is an expression when the write also changes the period (a
/// transfer). A card payment passes `$bill.period`. `$who` is bound by the
/// caller; it is never written into the text.
fn extend_billing(period: &str) -> String {
    let before = billing_history_json("$bill.paid_until", "$bill.period");
    let after = billing_history_json("$extended.paid_until", period);
    format!(
        "LET $bill = (SELECT apps, bundles, free_app, period, paid_until, price_version, \
             country, currency, grandfathered \
             FROM ONLY type::record('workspace_billing', $tenant)); \
         IF $bill = NONE {{ THROW '{{\"code\":\"pay.not_billed\"}}' }}; \
         LET $extended = (UPDATE type::record('workspace_billing', $tenant) SET \
             paid_until = {NEXT_PAID_UNTIL}, period = {period} \
             RETURN AFTER)[0]; \
         IF $extended = NONE {{ THROW '{{\"code\":\"pay.not_billed\"}}' }}; \
         LET $prior_billing = {before}; \
         LET $new_billing = {after}; \
         CREATE billing_history SET \
             tenant = $tenant, who = $who, before = $prior_billing, after = $new_billing; \
         RETURN {{ outcome: 'applied', paid_until: $extended.paid_until }};"
    )
}

/// `today` or the current `paid_until`, whichever is later, plus `months`.
pub fn add_months(today: &str, paid_until: Option<&str>, months: u32) -> Result<String> {
    let start = match paid_until {
        Some(until) if until >= today => until,
        _ => today,
    };
    let date =
        NaiveDate::parse_from_str(start, "%Y-%m-%d").map_err(|_| AppError::new("plan.bad_day"))?;
    let next = date
        .checked_add_months(Months::new(months))
        .ok_or_else(|| AppError::new("plan.bad_day"))?;
    Ok(next.format("%Y-%m-%d").to_string())
}

/// `today` or the current `paid_until`, whichever is later, plus one month.
pub fn add_month(today: &str, paid_until: Option<&str>) -> Result<String> {
    add_months(today, paid_until, 1)
}

async fn payment(platform: &Handle, conversation_id: &str) -> Result<Option<Row>> {
    let mut response = platform
        .conn()
        .query("SELECT tenant, checkout_token, amount_kurus, state FROM hosted_payment WHERE conversation_id = $conversation LIMIT 1")
        .bind(("conversation", conversation_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Found {
    conversation_id: String,
}

async fn conversation_for_token(platform: &Handle, token: &str) -> Result<Option<String>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT conversation_id FROM hosted_payment WHERE checkout_token = $checkout ORDER BY id LIMIT 1",
        )
        .bind(("checkout", token.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Found> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| row.conversation_id))
}

/// Write the checkout token onto a started payment that does not have one.
/// Returns whether that order now carries this token.
async fn remember_token(platform: &Handle, conversation_id: &str, token: &str) -> Result<bool> {
    let mut response = platform
        .conn()
        .query(
            "UPDATE hosted_payment SET checkout_token = $checkout
             WHERE conversation_id = $conversation AND state = 'started'
               AND (checkout_token = NONE OR checkout_token = '' OR checkout_token = $checkout)
             RETURN AFTER",
        )
        .bind(("conversation", conversation_id.to_string()))
        .bind(("checkout", token.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Found> = response.take(0).map_err(AppError::from)?;
    if !rows.is_empty() {
        return Ok(true);
    }
    Ok(conversation_for_token(platform, token).await?.as_deref() == Some(conversation_id))
}

/// A buyer the form will take, from the person paying and the workspace.
pub fn buyer_from(user_id: &str, email: &str, name: &str, country: &str) -> Buyer {
    let name = name.trim();
    let (given, surname) = match name.split_once(' ') {
        Some((given, rest)) => (given, rest.trim()),
        None => (name, "Account"),
    };
    let turkey = country.is_empty()
        || matches!(
            country.to_ascii_uppercase().as_str(),
            "TR" | "TUR" | "TURKEY" | "TURKIYE"
        );
    Buyer {
        id: user_id.to_string(),
        name: if given.is_empty() {
            "Owner".into()
        } else {
            given.into()
        },
        surname: if surname.is_empty() {
            "Account".into()
        } else {
            surname.into()
        },
        email: email.to_string(),
        identity_number: "11111111111".into(),
        address: if turkey {
            "Turkiye".into()
        } else {
            country.to_string()
        },
        city: if turkey {
            "Istanbul".into()
        } else {
            country.into()
        },
        country: if turkey {
            "Turkey".into()
        } else {
            country.into()
        },
        zip: "34000".into(),
        ip: "203.0.113.10".into(),
    }
}

/// A transfer the owner asked for: amount, IBAN, the name on the account,
/// reference, until when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct TransferAsked {
    /// A request with an older, generated id uses the subscription currency.
    #[serde(default)]
    pub currency: Option<String>,
    pub tenant: String,
    pub reference: String,
    pub period: String,
    pub amount_kurus: i64,
    pub iban: String,
    pub holder: String,
    pub asked_on: String,
    pub expires_on: String,
    pub state: String,
}

/// The IBAN this process shows: a test's, or the server's.
pub fn serve_iban(iban: impl Into<String>) {
    *IBAN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(iban.into());
}

/// The account holder's name this process shows: a test's, or the server's.
pub fn serve_holder(name: impl Into<String>) {
    *HOLDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(name.into());
}

/// The company's IBAN. The value is never written to a log.
pub fn iban() -> Result<String> {
    if let Some(served) = IBAN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        if served.trim().is_empty() {
            return Err(AppError::new("pay.iban_missing"));
        }
        return checked_iban(&served);
    }
    iban_from(
        std::env::var(IBAN_SETTING).ok(),
        std::env::var(IBAN_FILE).ok(),
    )
    .and_then(|given| checked_iban(&given))
}

/// The IBAN as the server's settings give it, compact and upper case, only when it is one:
/// its shape and its modulo-97 check. A typo is refused here, before an owner
/// ever reads it as the account to pay.
fn checked_iban(typed: &str) -> Result<String> {
    let iban = typed
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if crate::agents::guard::iban(&iban) {
        Ok(iban)
    } else {
        Err(AppError::new("pay.bad_iban"))
    }
}

/// The name on the company's account. Empty when unset. Never written to a log.
pub fn holder() -> Result<String> {
    if let Some(served) = HOLDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        return Ok(served.trim().to_string());
    }
    holder_from(
        std::env::var(HOLDER_SETTING).ok(),
        std::env::var(HOLDER_FILE).ok(),
    )
}

fn holder_from(given: Option<String>, file: Option<String>) -> Result<String> {
    let given = given.filter(|value| !value.trim().is_empty());
    let file = file.filter(|path| !path.trim().is_empty());
    match (given, file) {
        (Some(_), Some(_)) => Err(AppError::new("pay.holder_missing")),
        (Some(value), None) => Ok(value.trim().to_string()),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path.trim())
                .map_err(|_| AppError::new("pay.holder_missing"))?;
            let text = text.trim().to_string();
            if text.is_empty() {
                Err(AppError::new("pay.holder_missing"))
            } else {
                Ok(text)
            }
        }
        (None, None) => Ok(String::new()),
    }
}

fn iban_from(given: Option<String>, file: Option<String>) -> Result<String> {
    let given = given.filter(|value| !value.trim().is_empty());
    let file = file.filter(|path| !path.trim().is_empty());
    match (given, file) {
        (Some(_), Some(_)) => Err(AppError::new("pay.iban_missing")),
        (Some(value), None) => Ok(value.trim().to_string()),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path.trim())
                .map_err(|_| AppError::new("pay.iban_missing"))?;
            let text = text.trim().to_string();
            if text.is_empty() {
                Err(AppError::new("pay.iban_missing"))
            } else {
                Ok(text)
            }
        }
        (None, None) => Err(AppError::new("pay.iban_missing")),
    }
}

fn period_months(period: &str) -> Result<u32> {
    match period {
        "quarter" => Ok(3),
        "year" => Ok(12),
        _ => Err(AppError::new("price.bad_period")),
    }
}

fn period_amount(priced: &crate::prices::Quote, period: &str) -> Result<i64> {
    let tenths = match period {
        "quarter" => crate::prices::QUARTER_TENTHS,
        "year" => crate::prices::YEAR_TENTHS,
        _ => return Err(AppError::new("price.bad_period")),
    };
    Ok(priced.prepaid(tenths))
}

fn new_reference() -> String {
    let id = ids::new_id();
    let tail = if id.len() > 8 {
        &id[id.len() - 8..]
    } else {
        id.as_str()
    };
    format!("XL{tail}")
}

/// Ask for a quarter or a year by transfer. Returns the amount, the IBAN,
/// the reference and the day it lapses. A request still open is returned
/// again; nothing is paid yet.
pub async fn ask_transfer(
    platform: &Handle,
    tenant: &str,
    period: &str,
    amount_kurus: i64,
    currency: &str,
    today: &str,
    consents: Consents,
) -> Result<TransferAsked> {
    // Before an open request is handed back, so a second ask without the
    // boxes does not skip them.
    require_consent(consents)?;
    let _months = period_months(period)?;
    if amount_kurus <= 0 {
        return Err(AppError::new("pay.nothing_due"));
    }
    let expires_on =
        crate::plan::add_days(today, TRANSFER_DAYS).ok_or_else(|| AppError::new("plan.bad_day"))?;
    platform
        .conn()
        .query(
            "UPDATE transfer_request SET state = 'lapsed'
             WHERE tenant = $tenant AND state = 'asked' AND expires_on < $today",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("today", today.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    if let Some(open) = open_transfer(platform, tenant).await? {
        return Ok(open);
    }
    // Read for a new request only: an open one keeps what it showed.
    let iban = iban()?;
    let holder = holder()?;
    let reference = new_reference();
    platform
        .conn()
        .query(
            "CREATE type::record('transfer_request', [$reference, $currency]) SET
                 tenant = $tenant, reference = $reference, period = $period,
                 amount_kurus = $amount, state = 'asked',
                 asked_on = $asked, expires_on = $expires,
                 pre_information = $pre, distance_contract = $contract,
                 no_withdrawal = $withdrawal,
                 consent_version = $version, consent_at = time::now(),
                 iban = $iban, holder = $holder",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("reference", reference.clone()))
        .bind(("currency", currency.to_string()))
        .bind(("period", period.to_string()))
        .bind(("amount", amount_kurus))
        .bind(("asked", today.to_string()))
        .bind(("expires", expires_on.clone()))
        .bind(("pre", true))
        .bind(("contract", true))
        .bind(("withdrawal", true))
        .bind(("version", CONSENT_VERSION.to_string()))
        .bind(("iban", iban.clone()))
        .bind(("holder", holder.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(TransferAsked {
        currency: Some(currency.to_string()),
        tenant: tenant.to_string(),
        reference,
        period: period.to_string(),
        amount_kurus,
        iban,
        holder,
        asked_on: today.to_string(),
        expires_on,
        state: "asked".into(),
    })
}

// The transfer key pairs the printed reference with the currency it was asked in.
// Before that pair was kept, the database assigned a string id.
const TRANSFER_FIELDS: &str = "tenant, reference, period, amount_kurus, asked_on, expires_on, \
    state, iban, holder, IF type::is_array(record::id(id)) THEN record::id(id)[1] ELSE NONE END AS currency";

/// The transfer still waiting for this workspace, if one is.
pub async fn open_transfer(platform: &Handle, tenant: &str) -> Result<Option<TransferAsked>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {TRANSFER_FIELDS} FROM transfer_request
             WHERE tenant = $tenant AND state = 'asked' ORDER BY id LIMIT 1"
        ))
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TransferRow> = response.take(0).map_err(AppError::from)?;
    match rows.into_iter().next() {
        Some(row) => Ok(Some(asked_from(row)?)),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct TransferRow {
    currency: Option<String>,
    tenant: String,
    reference: String,
    period: String,
    amount_kurus: i64,
    asked_on: String,
    expires_on: String,
    state: String,
    /// What the request showed when it was asked; NONE only on a request
    /// asked before these were kept, which shows the server's account.
    iban: Option<String>,
    holder: Option<String>,
}

fn asked_from(row: TransferRow) -> Result<TransferAsked> {
    let iban = match row.iban {
        Some(kept) => kept,
        None => iban()?,
    };
    let holder = match row.holder {
        Some(kept) => kept,
        None => holder()?,
    };
    Ok(TransferAsked {
        currency: row.currency,
        tenant: row.tenant,
        reference: row.reference,
        period: row.period,
        amount_kurus: row.amount_kurus,
        iban,
        holder,
        asked_on: row.asked_on,
        expires_on: row.expires_on,
        state: row.state,
    })
}

/// Every transfer still waiting, for the console.
pub async fn waiting(platform: &Handle) -> Result<Vec<TransferAsked>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {TRANSFER_FIELDS} FROM transfer_request WHERE state = 'asked'"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TransferRow> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().map(asked_from).collect()
}

/// The operator marks a transfer received. Extends `paid_until` by three
/// months or a year, once. A request past its day lapses and pays nothing.
pub async fn receive_transfer(
    platform: &Handle,
    tenant: &str,
    reference: &str,
    who: &str,
    today: &str,
) -> Result<Applied> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err(AppError::new("pay.no_such"));
    }
    let Some(row) = transfer_of(platform, reference).await? else {
        return Err(AppError::new("pay.no_such"));
    };
    if row.tenant != tenant {
        return Err(AppError::new("pay.no_such"));
    }
    if row.state == "received" {
        let paid_until = crate::prices::billing_of(platform, &row.tenant)
            .await?
            .and_then(|billing| billing.paid_until)
            .unwrap_or_else(|| today.to_string());
        return Ok(Applied {
            tenant: row.tenant,
            conversation_id: row.reference,
            paid_until,
            already: true,
        });
    }
    if row.expires_on.as_str() < today {
        platform
            .conn()
            .query(
                "UPDATE transfer_request SET state = 'lapsed'
                 WHERE reference = $reference AND state = 'asked'",
            )
            .bind(("reference", reference.to_string()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
        return Err(AppError::new("pay.lapsed"));
    }
    if row.state != "asked" {
        return Err(AppError::new("pay.lapsed"));
    }
    let months = i64::from(period_months(&row.period)?);
    // Same turn as a card payment: both extend the one billing row.
    let _turn = platform.turn().lock().await;
    let body = format!(
        "LET $row = SELECT * FROM transfer_request WHERE reference = $reference LIMIT 1;
         IF array::len($row) = 0 {{ RETURN {{ outcome: 'missing', paid_until: NONE }} }};
         IF $row[0].state = 'received' {{ RETURN {{ outcome: 'already', paid_until: NONE }} }};
         IF $row[0].expires_on < $today {{
             UPDATE transfer_request SET state = 'lapsed'
                 WHERE reference = $reference AND state = 'asked';
             RETURN {{ outcome: 'lapsed', paid_until: NONE }};
         }};
         LET $moved = (UPDATE transfer_request SET state = 'received'
             WHERE reference = $reference AND state = 'asked' RETURN AFTER);
         IF array::len($moved) = 0 {{ RETURN {{ outcome: 'already', paid_until: NONE }} }};
         {}",
        extend_billing("$period")
    );
    let mut committed = platform
        .guarded(body)
        .bind("reference", reference)
        .bind("tenant", &row.tenant)
        .bind("today", today)
        .bind("months", months)
        .bind("period", &row.period)
        .bind("who", who)
        .run_block()
        .await?;
    let rows: Vec<Outcome> = committed.answer()?;
    let outcome = rows
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("pay.not_written"))?;
    applied_outcome(platform, &row.tenant, &row.reference, today, outcome).await
}

async fn transfer_of(platform: &Handle, reference: &str) -> Result<Option<TransferRow>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {TRANSFER_FIELDS} FROM transfer_request WHERE reference = $reference LIMIT 1"
        ))
        .bind(("reference", reference.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TransferRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The prepaid amount for this period, from the monthly figure.
pub fn transfer_amount(priced: &crate::prices::Quote, period: &str) -> Result<i64> {
    period_amount(priced, period)
}
