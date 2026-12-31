//! A workspace's providers, and the keys sealed on that workspace (spec 185).
//!
//! Demo may be turned on only while the workspace is on a trial. The key, the
//! secret and PayTR's salt are sealed under the server's key and never answered, logged or
//! taken out. A server with no sealing key cannot keep one.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::approval::{self, Asking, Requests};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::second_step;

use crate::model::{KINDS, NamedIban, ProviderShown, Save, Shown};

/// The longest a key or a secret the owner pastes may be.
const MOST_SECRET: usize = 2000;
const MOST_PROFILE: usize = 80;
const MOST_STORE_NUMBER: usize = 64;

const PROVIDER_FIELDS: &str = "kind, enabled, live, fee_profile, store_number, version";

/// Where PayTR posts its notice, on the workspace's own address. The server
/// answers there, and the owner copies it into PayTR's panel.
pub const PAYTR_NOTICE_PATH: &str = "/pay/paytr/notice";

/// Where iyzico posts its notice, the same way.
pub const IYZICO_NOTICE_PATH: &str = "/pay/iyzico/notice";

/// What a change of a transfer IBAN already named is approved under: a
/// changed IBAN sends the money elsewhere. A workspace that has not said otherwise asks a manager.
/// The request and the effect write it out, as the boundary check asks.
pub const IBAN_CHANGE: &str = "payment.iban";

/// One provider's sealed values, opened. Debug prints no value.
pub struct MerchantKeys {
    pub api_key: String,
    /// Empty for PayTR, which has a salt instead.
    pub secret: String,
    /// PayTR's salt. None for any other, and for a PayTR key kept before the
    /// salt was asked for.
    pub merchant_salt: Option<String>,
}

impl std::fmt::Debug for MerchantKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MerchantKeys")
            .field("api_key", &"[redacted]")
            .field("secret", &"[redacted]")
            .field("merchant_salt", &"[redacted]")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct SealedPair {
    #[serde(rename = "apiKey")]
    api_key: String,
    secret: String,
    #[serde(rename = "merchantSalt", default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    merchant_salt: Option<String>,
}

/// What the owner pasted, still open.
struct Pasted {
    api_key: Option<String>,
    secret: Option<String>,
    store_number: Option<String>,
    merchant_salt: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct ProviderRow {
    kind: String,
    enabled: bool,
    live: bool,
    fee_profile: Option<String>,
    store_number: Option<String>,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct SecretRow {
    sealed_secret: String,
    key_id: String,
}

/// `demo`, `transfer` or `iyzico`, or `payment.unknown_provider`.
pub fn kind_of(raw: &str) -> Result<&'static str> {
    let folded = raw.trim().to_ascii_lowercase();
    KINDS
        .into_iter()
        .find(|kind| *kind == folded)
        .ok_or_else(|| AppError::new("payment.unknown_provider").on_field("kind"))
}

/// The settings screen: every provider, and whether a secret is kept.
pub async fn shown(ctx: &Ctx) -> Result<Shown> {
    let rows = providers(ctx.handle()).await?;
    let ibans = ibans(ctx.handle()).await?;
    let mut providers = Vec::with_capacity(KINDS.len());
    for kind in KINDS {
        let keys = open_keys_for(ctx.handle(), kind).await?;
        let row = rows
            .iter()
            .find(|row| row.kind == kind)
            .cloned()
            .unwrap_or_else(|| ProviderRow {
                kind: kind.to_string(),
                enabled: false,
                live: false,
                fee_profile: None,
                store_number: None,
                version: 0,
            });
        providers.push(shown_of(row, keys.as_ref()));
    }
    let (look_at, look_at_cut) = crate::engine::newest_to_look_at(ctx).await?;
    let dealt_with = crate::engine::dealt(ctx).await?;
    Ok(Shown {
        any_dealt_with: !dealt_with.is_empty(),
        dealt_with,
        any_to_deal_with: !crate::engine::may_be_dealt_with(ctx, "", 1)
            .await?
            .is_empty(),
        look_at_cut,
        any_to_look_at: !look_at.is_empty(),
        look_at,
        paytr_notice_address: address_at(ctx, PAYTR_NOTICE_PATH),
        iyzico_notice_address: address_at(ctx, IYZICO_NOTICE_PATH),
        providers,
        ibans,
        waiting: None,
        can_keep_a_secret: second_step::key().is_some(),
    })
}

/// A path on this workspace's own address, as the server was told it.
pub(crate) fn address_at(ctx: &Ctx, path: &str) -> Option<String> {
    xlarge_platform::mail::address_of(ctx.tenant())
        .map(|address| format!("{}{path}", address.trim_end_matches('/')))
}

/// One row as the screen lists it. A PayTR key kept with no store number or no
/// salt says so; nothing else is asked for either.
fn shown_of(row: ProviderRow, keys: Option<&MerchantKeys>) -> ProviderShown {
    let paytr = (row.kind == "paytr").then_some(keys).flatten();
    ProviderShown {
        needs_store_number: paytr.is_some() && row.store_number.is_none(),
        needs_salt: paytr.is_some_and(|keys| keys.merchant_salt.is_none()),
        kind: row.kind,
        enabled: row.enabled,
        live: row.live,
        secret_set: keys.is_some(),
        fee_profile: row.fee_profile,
        store_number: row.store_number,
        version: row.version,
    }
}

/// Whether a provider needs a key and a signing secret before it is called.
pub fn keyed(kind: &str) -> bool {
    !matches!(kind, "demo" | "transfer")
}

/// One provider as the screen would show it, for the chain's before-image.
/// None when that kind has no row. Never a secret.
pub async fn provider(handle: &Handle, kind: &str) -> Result<Option<ProviderShown>> {
    let Some(row) = providers(handle)
        .await?
        .into_iter()
        .find(|row| row.kind == kind)
    else {
        return Ok(None);
    };
    let keys = open_keys_for(handle, kind).await?;
    Ok(Some(shown_of(row, keys.as_ref())))
}

/// Whether this provider's own row says live. Missing is false. Demo and a
/// transfer are stored false. This is the row, not a process setting.
pub async fn is_live(handle: &Handle, kind: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE live FROM ONLY type::record('payment_provider', $kind)")
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    let live: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(live.unwrap_or(false))
}

/// The workspace's iyzico keys, opened on this server. None when none are
/// kept, or this server's key is not the one that sealed them.
pub async fn open_keys(handle: &Handle) -> Result<Option<MerchantKeys>> {
    open_keys_for(handle, "iyzico").await
}

/// One keyed provider's key and signing secret, opened on this server.
pub async fn open_keys_for(handle: &Handle, kind: &str) -> Result<Option<MerchantKeys>> {
    if !keyed(kind) {
        return Ok(None);
    }
    let Some(kept) = secret(handle, kind).await? else {
        return Ok(None);
    };
    let Some(key) = second_step::key() else {
        return Ok(None);
    };
    if kept.key_id != key.id() {
        return Ok(None);
    }
    let opened = key.open(&kept.sealed_secret)?;
    let pair: SealedPair = serde_json::from_slice(&opened)
        .map_err(|_| AppError::internal("payment.secret_unreadable"))?;
    Ok(Some(MerchantKeys {
        api_key: pair.api_key,
        secret: pair.secret,
        merchant_salt: pair.merchant_salt,
    }))
}

/// Turn one provider on or change it. A secret in the input is sealed here
/// and is not in the answer.
///
/// A transfer IBAN is named for the company whose bank account it is, by a
/// person of that company. The first one a company names for a currency is
/// taken at once: no transfer showed another before it. A change of one
/// already named lands only once somebody else approves it,
/// and the answer names the request it waits on.
pub async fn save(ctx: &Ctx, input: Save) -> Result<Shown> {
    let kind = kind_of(&input.kind)?;
    let fee_profile = clipped(
        input.fee_profile,
        MOST_PROFILE,
        "payment.fee_profile_long",
        "feeProfile",
    )?;
    if kind == "demo" && input.enabled && !xlarge_platform::plan::trial_is_open(ctx).await? {
        return Err(AppError::new("payment.demo_live"));
    }
    let api_key = clipped(
        input.api_key,
        MOST_SECRET,
        "payment.secret_too_long",
        "apiKey",
    )?;
    let secret = clipped(
        input.secret,
        MOST_SECRET,
        "payment.secret_too_long",
        "secret",
    )?;
    // The store number and the salt are PayTR's alone.
    let (store_number, merchant_salt) = if kind == "paytr" {
        (
            clipped(
                input.store_number,
                MOST_STORE_NUMBER,
                "payment.store_number_long",
                "storeNumber",
            )?,
            clipped(
                input.merchant_salt,
                MOST_SECRET,
                "payment.secret_too_long",
                "merchantSalt",
            )?,
        )
    } else {
        (None, None)
    };
    let pasted = Pasted {
        api_key,
        secret,
        store_number: store_number.clone(),
        merchant_salt,
    };
    let sealed = seal_provider(ctx.handle(), kind, input.enabled, pasted).await?;
    let named = named_iban(ctx.handle(), kind, input.currency, input.iban).await?;
    let naming = match named {
        Some(named) => naming_of(ctx.handle(), named).await?,
        None => Naming::Same,
    };
    // A form older than what is saved is told so before anybody is asked. Read
    // after the IBAN: a first naming that landed meanwhile moved the version
    // with it, and is not a change this person asked for.
    let stands = providers(ctx.handle())
        .await?
        .into_iter()
        .find(|row| row.kind == kind)
        .map_or(0, |row| row.version);
    if stands != input.version {
        return Err(AppError::new("payment.stale").on_field("version"));
    }
    // The request is checked before anything is written: a change nobody here
    // could approve is refused with the provider left as it was. It is written
    // with the provider, so a save that is overtaken leaves no request behind.
    let change = match &naming {
        Naming::Change { named, was } => Some(change_of(ctx, named, was).await?),
        _ => None,
    };
    let waiting = change
        .as_ref()
        .and_then(|requests| requests.ids.first().cloned());
    let first = match naming {
        Naming::First(named) => Some(named),
        _ => None,
    };
    let first_company = match &first {
        Some(named) => company::write_company(ctx.handle(), Some(&named.company))?,
        None => String::new(),
    };
    let live = keyed(kind) && input.live;
    let mut saving = ctx
        .handle()
        .guarded(
            "LET $was = type::record('payment_provider', $kind).*;
             IF $was = NONE AND $version != 0 {
                 THROW '{\"code\":\"payment.stale\",\"field\":\"version\"}'
             };
             IF $was != NONE AND $version != $was.version {
                 THROW '{\"code\":\"payment.stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('payment_provider', $kind) SET
                 kind = $kind,
                 enabled = $enabled,
                 live = $live,
                 fee_profile = IF $fee_profile = '' THEN NONE ELSE $fee_profile END,
                 store_number = IF $store_number = '' THEN $was.store_number ELSE $store_number END,
                 version = ($was.version ?? 0) + 1;
             IF $sealed {
                 UPSERT type::record('payment_secret', $kind) SET
                     sealed_secret = $sealed,
                     key_id = $key_id,
                     provider = $kind
             };
             IF $first_iban != '' {
                 CREATE payment_iban SET
                     company = type::record('company', $iban_company),
                     currency = $iban_currency,
                     iban = $first_iban
             };",
        )
        .bind("kind", kind)
        .bind("version", input.version)
        .bind("enabled", input.enabled)
        .bind("live", live)
        .bind("fee_profile", fee_profile.unwrap_or_default())
        .bind("store_number", store_number.unwrap_or_default())
        .bind("sealed", sealed.as_ref().map(|(blob, _)| blob.clone()))
        .bind("key_id", sealed.as_ref().map(|(_, id)| id.clone()))
        .bind(
            "first_iban",
            first
                .as_ref()
                .map(|named| named.iban.clone())
                .unwrap_or_default(),
        )
        .bind(
            "iban_currency",
            first
                .as_ref()
                .map(|named| named.currency.clone())
                .unwrap_or_default(),
        )
        .bind("iban_company", first_company);
    if let Some(requests) = change {
        saving = saving.and(requests.statement);
        for (key, bound) in requests.binds {
            saving = saving.bind(key, bound);
        }
    }
    saving.run().await.map_err(|err| {
        // Two first namings of one company and currency at once: the
        // second finds the first already there.
        if err.code == "db.duplicate" {
            AppError::new("payment.stale").on_field("iban")
        } else {
            err
        }
    })?;
    tracing::info!(provider = kind, "a payment provider was saved");
    let mut shown = shown(ctx).await?;
    shown.waiting = waiting;
    Ok(shown)
}

/// A transfer IBAN somebody asked to name: a live bank account of
/// `company`, in `currency`.
#[derive(Debug, Clone)]
struct Named {
    company: String,
    currency: String,
    iban: String,
}

/// What naming an IBAN does to what the company already named.
enum Naming {
    /// Nothing named, or the same IBAN again: nothing to write.
    Same,
    /// The company's first IBAN for this currency.
    First(Named),
    /// Another IBAN where one is named: it waits for a yes.
    Change { named: Named, was: String },
}

/// Whether this IBAN is the company's first for its currency, a change, or
/// the one already named. The person has to be in that company.
async fn naming_of(handle: &Handle, named: Named) -> Result<Naming> {
    let company = company::write_company(handle, Some(&named.company))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE iban FROM payment_iban
             WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND currency = $currency
             ORDER BY id LIMIT 1",
        )
        .bind(("company", company))
        .bind(("currency", named.currency.clone()))
        .await
        .map_err(AppError::from)?;
    let was: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(match was.into_iter().next() {
        None => Naming::First(named),
        Some(was) if was == named.iban => Naming::Same,
        Some(was) => Naming::Change { named, was },
    })
}

/// The request for a change of a named IBAN, checked and not written yet. It
/// belongs to the company whose IBAN it is, and the asker cannot decide it.
/// Its effect is [`crate::approvals`]'s `payment.save`.
async fn change_of(ctx: &Ctx, named: &Named, was: &str) -> Result<Requests> {
    let asking = Asking {
        subject: "payment.iban",
        transition: None,
        about: None,
        amount: None,
        action: "payment.save",
        input: serde_json::json!({
            "company": named.company,
            "currency": named.currency,
            "iban": named.iban,
            // What it replaces, so the approver sees both, and a yes to
            // a request asked against an older IBAN changes nothing.
            "was": was,
        }),
    };
    approval::requests_in(ctx, vec![(asking, Some(&named.company))]).await
}

/// Seal a new pair, or leave the stored one. `None` means the row is not rewritten.
async fn seal_provider(
    handle: &Handle,
    kind: &str,
    enabled: bool,
    pasted: Pasted,
) -> Result<Option<(String, String)>> {
    if !keyed(kind) {
        return Ok(None);
    }
    if kind == "paytr" {
        return seal_paytr(handle, enabled, pasted).await;
    }
    let Pasted {
        api_key, secret, ..
    } = pasted;
    let changing = api_key.is_some() || secret.is_some();
    let previous = open_keys_for(handle, kind).await?;
    if !changing && !(enabled && previous.is_none()) {
        return Ok(None);
    }
    let Some(key) = second_step::key() else {
        return Err(AppError::new("payment.no_sealing_key"));
    };
    let api_key = api_key.or_else(|| previous.as_ref().map(|pair| pair.api_key.clone()));
    let secret = secret.or_else(|| previous.as_ref().map(|pair| pair.secret.clone()));
    let (Some(api_key), Some(secret)) = (api_key, secret) else {
        return Err(AppError::new("payment.keys_missing").on_field("apiKey"));
    };
    seal(
        key,
        &SealedPair {
            api_key,
            secret,
            merchant_salt: None,
        },
    )
    .map(Some)
}

fn seal(key: &second_step::Key, pair: &SealedPair) -> Result<(String, String)> {
    let blob =
        serde_json::to_vec(pair).map_err(|_| AppError::internal("payment.secret_unreadable"))?;
    Ok((key.seal(&blob)?, key.id().to_string()))
}

/// PayTR has three values and no fourth: the store's number, its key and its
/// salt. Turning it on, or changing one of them, needs all three between what
/// was pasted and what is kept, and the refusal names the one missing. A key
/// kept before the other two were asked for stays, and so does what else is
/// saved beside it, until one of them is changed.
async fn seal_paytr(
    handle: &Handle,
    enabled: bool,
    pasted: Pasted,
) -> Result<Option<(String, String)>> {
    let row = provider(handle, "paytr").await?;
    let was_on = row.as_ref().is_some_and(|row| row.enabled);
    let kept_number = row.and_then(|row| row.store_number);
    let sealing = pasted.api_key.is_some() || pasted.merchant_salt.is_some();
    let renumbered = pasted.store_number.is_some() && pasted.store_number != kept_number;
    let previous = open_keys_for(handle, "paytr").await?;
    let turned_on = enabled && !(was_on && previous.is_some());
    if !sealing && !renumbered && !turned_on {
        return Ok(None);
    }
    let Some(key) = second_step::key() else {
        return Err(AppError::new("payment.no_sealing_key"));
    };
    if pasted.store_number.or(kept_number).is_none() {
        return Err(AppError::new("payment.paytr_no_store_number").on_field("storeNumber"));
    }
    let (kept_key, kept_secret, kept_salt) = match previous {
        Some(kept) => (Some(kept.api_key), kept.secret, kept.merchant_salt),
        None => (None, String::new(), None),
    };
    let Some(api_key) = pasted.api_key.or(kept_key) else {
        return Err(AppError::new("payment.paytr_no_key").on_field("apiKey"));
    };
    let Some(merchant_salt) = pasted.merchant_salt.or(kept_salt) else {
        return Err(AppError::new("payment.paytr_no_salt").on_field("merchantSalt"));
    };
    if !sealing {
        return Ok(None);
    }
    seal(
        key,
        &SealedPair {
            api_key,
            // PayTR gives none. What an older build was handed is kept.
            secret: pasted.secret.unwrap_or(kept_secret),
            merchant_salt: Some(merchant_salt),
        },
    )
    .map(Some)
}

pub(crate) async fn transfer_company(handle: &Handle, input: Save) -> Result<Option<String>> {
    let kind = kind_of(&input.kind)?;
    Ok(named_iban(handle, kind, input.currency, input.iban)
        .await?
        .map(|named| named.company))
}

/// The IBAN a transfer for a document of `company` shows in this currency:
/// the one that company named, still a live account of that company and
/// currency. Otherwise `payment.iban_currency`. Another company's IBAN is
/// never the answer.
pub async fn iban_for(handle: &Handle, company: &str, currency: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE iban FROM payment_iban
             WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND currency = $currency
             ORDER BY id LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("currency", currency.to_string()))
        .await
        .map_err(AppError::from)?;
    let named: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(named) = named.into_iter().find(|iban| !iban.is_empty()) else {
        return Err(AppError::new("payment.iban_currency").on_field("currency"));
    };
    let Some(account) = xlarge_module_bank::published::account_iban(handle, &named).await? else {
        return Err(AppError::new("payment.iban_currency").on_field("iban"));
    };
    if account.currency != currency || account.company != company {
        return Err(AppError::new("payment.iban_currency").on_field("currency"));
    }
    Ok(account.iban)
}

/// A transfer save may name one default IBAN. Empty leaves the ones already
/// stored. The IBAN has to be a live `bank` account of that currency, in a
/// company this person reads; it is named for that account's company.
async fn named_iban(
    handle: &Handle,
    kind: &str,
    currency: Option<String>,
    iban: Option<String>,
) -> Result<Option<Named>> {
    if kind != "transfer" {
        return Ok(None);
    }
    let currency = currency
        .map(|text| text.trim().to_ascii_uppercase())
        .filter(|text| !text.is_empty());
    let iban = iban
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    match (currency, iban) {
        (None, None) => Ok(None),
        (Some(currency), Some(iban)) => {
            if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
                return Err(AppError::new("payment.iban_currency").on_field("currency"));
            }
            let Some(account) = xlarge_module_bank::published::account_iban(handle, &iban).await?
            else {
                return Err(AppError::new("payment.iban_currency").on_field("iban"));
            };
            if account.currency != currency {
                return Err(AppError::new("payment.iban_currency").on_field("currency"));
            }
            Ok(Some(Named {
                company: account.company,
                currency,
                iban: account.iban,
            }))
        }
        _ => Err(AppError::new("payment.iban_currency").on_field("iban")),
    }
}

fn clipped(value: Option<String>, limit: usize, code: &str, field: &str) -> Result<Option<String>> {
    let Some(text) = value else {
        return Ok(None);
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() > limit {
        return Err(AppError::new(code).on_field(field));
    }
    Ok(Some(text))
}

/// The IBANs named by the companies this person is in.
async fn ibans(handle: &Handle) -> Result<Vec<NamedIban>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(company ?? type::record('company', 'the')) AS company,
                    currency, iban
             FROM payment_iban WHERE {READ_IN}
             ORDER BY company, currency"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn providers(handle: &Handle) -> Result<Vec<ProviderRow>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {PROVIDER_FIELDS} FROM payment_provider"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn secret(handle: &Handle, kind: &str) -> Result<Option<SecretRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT sealed_secret, key_id FROM ONLY payment_secret
             WHERE provider = $kind LIMIT 1",
        )
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
