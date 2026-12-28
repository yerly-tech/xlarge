//! A signature, as it is kept and as it crosses the wire (spec 098).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// One signature. `sig` is the Ed25519 signature, base64. The private key
/// is not here.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub id: String,
    pub document_kind: String,
    pub document_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    pub digest: String,
    pub signature: String,
    pub signer: String,
    pub signer_name: String,
    pub meaning: String,
    pub at: DateTime<Utc>,
    pub chain: String,
    pub kind: String,
}

/// What a stranger is told. The signer's name, as the workspace shows it,
/// and nothing else about the person.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    pub found: bool,
    pub id: String,
    pub document_kind: String,
    pub document_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    pub digest: String,
    pub signer_name: String,
    pub meaning: String,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub algorithm: String,
    pub public_key: String,
    pub signature: String,
}

/// The published half of the workspace's key.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Published {
    pub algorithm: String,
    pub public_key: String,
}

/// Signing a document. The password or the app code is asked again, however
/// fresh the session is.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sign {
    pub document_kind: String,
    pub document_id: String,
    pub meaning: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub app_code: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// A grant: one kind, one meaning, and either a role or a person.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub document_kind: String,
    pub meaning: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
}

/// One row of the matrix, as it is kept.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Right {
    pub id: String,
    pub document_kind: String,
    pub meaning: String,
    pub holder: String,
    pub role: Option<String>,
    pub person: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub query: Option<String>,
}
