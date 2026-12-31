//! What a payment screen sends and is shown (spec 185).
//!
//! A secret is never one of these. The key, the secret and PayTR's salt are
//! write-only on [`Save`] and are sealed before they are stored. [`Shown`] says only whether
//! one is kept.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// The providers this build can name. The first three are wired to the
/// engine; the last six are the hosted adapters in [`crate::providers`].
pub const KINDS: [&str; 9] = [
    "demo", "transfer", "iyzico", "paypal", "adyen", "mollie", "stripe", "paytr", "param",
];

/// What the settings screen is shown. No secret, and no sealed blob.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub providers: Vec<ProviderShown>,
    /// The IBAN a transfer shows, one per company and currency, of the
    /// companies this person is in.
    pub ibans: Vec<NamedIban>,
    /// The approval request a change of a named IBAN waits on, when this save
    /// asked for one. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    /// PayTR and iyzico payments a person has to look at.
    pub look_at: Vec<crate::engine::LookAt>,
    /// Whether there is one, for the screen.
    pub any_to_look_at: bool,
    /// There are more than the list shows.
    pub look_at_cut: bool,
    /// Whether one of them is a person's to mark as dealt with.
    pub any_to_deal_with: bool,
    /// What a person marked so, with who and when.
    pub dealt_with: Vec<crate::engine::Dealt>,
    pub any_dealt_with: bool,
    /// Where PayTR's notice is to be sent, to copy into its panel. None where
    /// this server was not told the workspace's address.
    pub paytr_notice_address: Option<String>,
    /// The same for iyzico's notice.
    pub iyzico_notice_address: Option<String>,
    /// The server has a sealing key, so an iyzico secret can be kept at all.
    pub can_keep_a_secret: bool,
}

/// One default IBAN a company named for a currency.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct NamedIban {
    /// The company, by id: `the` is the workspace's first.
    pub company: String,
    pub currency: String,
    pub iban: String,
}

/// One provider as the screen lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderShown {
    pub kind: String,
    pub enabled: bool,
    pub live: bool,
    pub secret_set: bool,
    pub fee_profile: Option<String>,
    /// The store's number at PayTR. Not a secret. None for any other.
    pub store_number: Option<String>,
    /// A PayTR key is kept from before the store number was asked for: the
    /// screen says to add it.
    pub needs_store_number: bool,
    /// The same, for the salt.
    pub needs_salt: bool,
    pub version: i64,
}

/// What the owner sends to turn one provider on or to change it.
///
/// `api_key`, `secret` and `merchant_salt` are named so the registry's
/// redaction hides them from the chain. Empty keeps the pair already sealed. Not [`Debug`]: a log
/// of this value would be the secret.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    pub kind: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub secret: Option<String>,
    /// The store's number at PayTR. Empty keeps the one already named.
    #[serde(default)]
    pub store_number: Option<String>,
    /// PayTR's salt, sealed beside its key. Empty keeps the one sealed.
    #[serde(default)]
    pub merchant_salt: Option<String>,
    #[serde(default)]
    pub fee_profile: Option<String>,
    /// A transfer's default IBAN for `currency`, in the company whose bank
    /// account it is. Empty keeps the ones already named.
    #[serde(default)]
    pub iban: Option<String>,
    /// The currency that IBAN is the default for. One default per currency.
    #[serde(default)]
    pub currency: Option<String>,
    /// The version the screen read. Nought when the provider has no row yet.
    #[serde(default)]
    pub version: i64,
}

/// Open the pay link for one quote or one invoice.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenIn {
    pub document_kind: String,
    pub document_id: String,
    pub provider: String,
}

/// A signed notice from iyzico. The signature is the provider's header, not
/// the sealed secret. Not [`Debug`]: a log of this value is not useful and
/// the header should not be printed beside a payment.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeIn {
    #[serde(default)]
    pub signature: Option<String>,
    pub event_type: String,
    #[serde(deserialize_with = "xlarge_platform::iyzico::id_text")]
    pub payment_id: String,
    /// The page the notice is about. iyzico signs it with the rest.
    #[serde(default)]
    pub token: String,
    pub conversation_id: String,
    pub status: String,
}
