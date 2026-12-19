//! A workspace's providers, and the iyzico key sealed on that workspace
//! (spec 185).
//!
//! Demo may be turned on only while the workspace is on a trial. The key and
//! the secret are sealed under the server's key and never answered, logged or
//! taken out. A server with no sealing key cannot keep one.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::second_step;

use crate::model::{KINDS, NamedIban, ProviderShown, Save, Shown};

/// The longest a key or a secret the owner pastes may be.
const MOST_SECRET: usize = 2000;
const MOST_PROFILE: usize = 80;

const PROVIDER_FIELDS: &str = "kind, enabled, live, fee_profile, version";

/// What a change of a transfer IBAN already named is approved under: a
/// changed IBAN sends the money elsewhere. A workspace that has not said otherwise asks a manager.
/// The request and the effect write it out, as the boundary check asks.
pub const IBAN_CHANGE: &str = "payment.iban";

/// The iyzico pair, opened. Debug prints no value.
pub struct MerchantKeys {
    pub api_key: String,
    pub secret: String,
}

impl std::fmt::Debug for MerchantKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MerchantKeys")
            .field("api_key", &"[redacted]")
            .field("secret", &"[redacted]")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct SealedPair {
    #[serde(rename = "apiKey")]
    api_key: String,
    secret: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct ProviderRow {
    kind: String,
    enabled: bool,
    live: bool,
    fee_profile: Option<String>,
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
        let secret_set = if keyed(kind) {
            open_keys_for(ctx.handle(), kind).await?.is_some()
        } else {
            false
        };
        match rows.iter().find(|row| row.kind == kind) {
            Some(row) => providers.push(ProviderShown {
                kind: row.kind.clone(),
                enabled: row.enabled,
                live: row.live,
                secret_set,
                fee_profile: row.fee_profile.clone(),
                version: row.version,
            }),
            None => providers.push(ProviderShown {
                kind: kind.to_string(),
                enabled: false,
                live: false,
                secret_set,
                fee_profile: None,
                version: 0,
            }),
        }
    }
    Ok(Shown {
        providers,
        ibans,
        waiting: None,
        can_keep_a_secret: second_step::key().is_some(),
    })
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
    let secret_set = keyed(kind) && open_keys_for(handle, kind).await?.is_some();
    Ok(Some(ProviderShown {
        kind: row.kind,
        enabled: row.enabled,
        live: row.live,
        secret_set,
        fee_profile: row.fee_profile,
        version: row.version,
    }))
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
    let sealed = seal_provider(ctx.handle(), kind, input.enabled, api_key, secret).await?;
    let named = named_iban(ctx.handle(), kind, input.currency, input.iban).await?;
    let naming = match named {
        Some(named) => naming_of(ctx.handle(), named).await?,
        None => Naming::Same,
    };
    // The request is asked before anything is written: a change nobody here
    // could approve is refused with the provider left as it was.
    let waiting = match &naming {
        Naming::Change { named, was } => Some(ask_to_change(ctx, named, was).await?),
        _ => None,
    };
    let first = match naming {
        Naming::First(named) => Some(named),
        _ => None,
    };
    let first_company = match &first {
        Some(named) => company::write_company(ctx.handle(), Some(&named.company))?,
        None => String::new(),
    };
    let live = keyed(kind) && input.live;
    ctx.handle()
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
        .bind("iban_company", first_company)
        .run()
        .await
        .map_err(|err| {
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

/// Ask for a change of a named IBAN. The request belongs to the company whose
/// IBAN it is, and the asker cannot decide it. Its effect is
/// [`crate::approvals`]'s `payment.save`.
async fn ask_to_change(ctx: &Ctx, named: &Named, was: &str) -> Result<String> {
    approval::ask_in(
        ctx,
        Asking {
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
        },
        Some(&named.company),
    )
    .await
}

/// Seal a new pair, or leave the stored one. `None` means the row is not rewritten.
async fn seal_provider(
    handle: &Handle,
    kind: &str,
    enabled: bool,
    api_key: Option<String>,
    secret: Option<String>,
) -> Result<Option<(String, String)>> {
    if !keyed(kind) {
        return Ok(None);
    }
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
    let blob = serde_json::to_vec(&SealedPair { api_key, secret })
        .map_err(|_| AppError::internal("payment.secret_unreadable"))?;
    Ok(Some((key.seal(&blob)?, key.id().to_string())))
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
