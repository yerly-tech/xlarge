//! Documents, folders, required reading, signature requests and contracts as
//! they cross the wire (spec 021).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

// ─────────────────────────── documents ───────────────────────────

/// A document's own fields.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRow {
    pub id: String,
    /// `DOK-2026-0001`.
    pub number: String,
    pub title: String,
    pub category: Option<String>,
    /// The partner it concerns, by id, and its name.
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub note: Option<String>,
    pub reference: Option<String>,
    /// The attachment that holds this version's file, and its name.
    pub file: Option<String>,
    pub file_name: Option<String>,
    /// Which version is in force, from one.
    pub revision: i64,
    pub published_at: String,
    pub published_by: String,
    /// `active` or `recalled`.
    pub state: String,
    pub recalled_at: Option<String>,
    pub recalled_by: Option<String>,
    pub recall_reason: Option<String>,
    pub review_on: Option<String>,
    pub version: i64,
}

/// A version as it was published.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub id: String,
    pub document: String,
    pub revision: i64,
    pub title: String,
    pub reference: Option<String>,
    pub file: Option<String>,
    pub file_name: Option<String>,
    pub published_at: String,
    pub published_by: String,
    pub replaced_at: String,
    pub has_file: bool,
}

/// A folder a document is filed in.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct FolderRef {
    pub id: String,
    pub name: String,
}

/// One person's reading of a document's version.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub id: String,
    pub document: String,
    pub number: String,
    pub title: String,
    pub revision: i64,
    pub person: String,
    pub name: String,
    pub handed_at: String,
    pub acknowledged_at: Option<String>,
    pub acknowledged: bool,
}

/// How a document's version in force has been read (docs/invariants.md 820):
/// worked out from the rows, never stored.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingSummary {
    pub handed: i64,
    pub acknowledged: i64,
    pub pending: i64,
}

/// A request for somebody to sign a document.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub id: String,
    pub document: String,
    pub number: String,
    pub title: String,
    pub signer_name: String,
    pub signer_email: String,
    /// `pending`, `signed` or `declined`.
    pub state: String,
    pub decided_at: Option<String>,
    pub requested_at: String,
    pub version: i64,
    pub pending: bool,
}

/// A document, its history, its folders, its readers and its signatures.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    #[serde(flatten)]
    pub row: DocumentRow,
    pub revisions: Vec<Revision>,
    pub folders: Vec<FolderRef>,
    pub readings: Vec<Reading>,
    pub reading: ReadingSummary,
    pub signatures: Vec<Signature>,
    pub active: bool,
    pub has_file: bool,
    /// The person asking was handed the version in force and has not yet
    /// acknowledged it.
    pub to_acknowledge: bool,
}

/// A row of the list.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSummary {
    pub id: String,
    pub number: String,
    pub title: String,
    pub category: Option<String>,
    pub revision: i64,
    pub state: String,
    pub review_on: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentFilter {
    /// `active` (the default), `recalled` or `all`.
    #[serde(default)]
    pub state: Option<String>,
    /// `any` (the default) or `none`: only the documents in no folder.
    #[serde(default)]
    pub filed: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewDocument {
    pub title: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub reference: Option<String>,
    /// An attachment's id, uploaded first.
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub review_on: Option<String>,
}

/// What may be corrected without a new version.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub category: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub review_on: Option<Option<String>>,
}

/// A new version: what it says now.
///
/// `file` and `reference` follow `mentioned`: left out keeps the value in
/// force, and `null` or a blank clears that one because the caller said so.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Publishing {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub reference: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub file: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recalling {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub recall_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

// ─────────────────────────── folders ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct FolderRow {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub parent_name: Option<String>,
    pub version: i64,
}

/// A folder, what is filed in it and the folders under it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    #[serde(flatten)]
    pub row: FolderRow,
    pub documents: Vec<DocumentSummary>,
    pub folders: Vec<FolderRow>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewFolder {
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub parent: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// A document filed in, or taken out of, a folder.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filing {
    /// The document's id.
    pub id: String,
    pub folder: String,
}

/// What a filing answers: the document's folders now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Filed {
    pub id: String,
    pub folder: String,
    pub folders: Vec<FolderRef>,
}

// ─────────────────────────── reading and signing ───────────────────────────

/// A version handed to one person, or to everybody with a role.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Handing {
    /// The document's id.
    pub id: String,
    /// A person, by the address they sign in with.
    #[serde(default)]
    pub person: Option<String>,
    /// Or everybody with this role now.
    #[serde(default)]
    pub role: Option<String>,
}

/// What handing answers: how many were handed it now, and the summary.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Handed {
    pub id: String,
    pub person: Option<String>,
    pub role: Option<String>,
    pub added: i64,
    pub reading: ReadingSummary,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSignature {
    /// The document's id.
    pub id: String,
    pub signer_name: String,
    pub signer_email: String,
}

/// Somebody who may sign in, for a picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
}

// ─────────────────────────── contracts ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ContractRow {
    pub id: String,
    /// `SZL-2026-0001`.
    pub number: String,
    pub title: String,
    pub partner: String,
    pub partner_name: String,
    /// `customer`, `supplier` or `other`.
    pub kind: String,
    pub starts_on: String,
    pub ends_on: Option<String>,
    pub value: Option<Decimal>,
    pub currency: Option<String>,
    /// `none`, `automatic` or `notice`.
    pub renewal: String,
    pub renewal_months: Option<i64>,
    pub document: Option<String>,
    pub document_number: Option<String>,
    pub note: Option<String>,
    /// `draft`, `active`, `expired` or `terminated`.
    pub state: String,
    pub version: i64,
}

/// The terms a contract had before a change.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Amendment {
    pub id: String,
    pub title: String,
    pub partner_name: String,
    pub kind: String,
    pub starts_on: String,
    pub ends_on: Option<String>,
    pub value: Option<Decimal>,
    pub currency: Option<String>,
    pub renewal: String,
    pub renewal_months: Option<i64>,
    pub note: Option<String>,
    pub replaced_in_version: i64,
    pub replaced_at: String,
}

/// A contract, whether it ends soon, what may be done with it, and its trail.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contract {
    #[serde(flatten)]
    pub row: ContractRow,
    /// Active, and ending within thirty days or already past its end
    /// (docs/invariants.md 821): worked out when asked.
    pub expiring: bool,
    pub missing_term: bool,
    pub suggested_months: Option<i64>,
    pub draft: bool,
    pub active: bool,
    pub expired: bool,
    pub open: bool,
    pub amendments: Vec<Amendment>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractFilter {
    /// `all` (the default), or one state.
    #[serde(default)]
    pub state: Option<String>,
    /// `all` (the default), or one kind.
    #[serde(default)]
    pub kind: Option<String>,
    /// `yes`: only the ones expiring soon.
    #[serde(default)]
    pub expiring: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewContract {
    pub title: String,
    pub partner: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub starts_on: String,
    #[serde(default)]
    pub ends_on: Option<String>,
    #[serde(default)]
    pub value: Option<Decimal>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub renewal: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub renewal_months: Option<i64>,
    /// The document that holds its wording, by id.
    #[serde(default)]
    pub document: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub starts_on: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub ends_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub value: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub currency: Option<Option<String>>,
    #[serde(default)]
    pub renewal: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub renewal_months: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub document: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
}
