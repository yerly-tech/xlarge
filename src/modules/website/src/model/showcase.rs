use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A partner the workspace chose to show on the public site (spec 178, B18).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PublicPartner {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub partner: Option<String>,
    pub description: Option<String>,
    pub website: Option<String>,
    pub logo: Option<String>,
    pub published: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerSave {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: i64,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub website: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub logo: Option<Option<String>>,
    #[serde(default)]
    pub published: Option<bool>,
}

/// A customer's words the workspace chose to show (spec 178, B19).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CustomerReference {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub partner: Option<String>,
    pub quote: String,
    pub logo: Option<String>,
    pub position: i64,
    pub published: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceSave {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: i64,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub partner: Option<String>,
    pub quote: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub logo: Option<Option<String>>,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub published: Option<bool>,
}
