use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A job posting. `opening` is the recruitment opening's id, as text.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Posting {
    pub id: String,
    pub position: String,
    pub slug: String,
    pub description: Option<String>,
    pub opening: String,
    pub published: bool,
    pub archived: bool,
    pub version: i64,
}

/// What creating a posting may set. It stays unpublished.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPosting {
    pub position: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    pub opening: String,
}

/// What a caller may change on a posting, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostingChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub position: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub opening: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}
