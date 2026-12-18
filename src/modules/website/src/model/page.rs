use serde::{Deserialize, Serialize};
use serde_json::Value;
use surrealdb::types::SurrealValue;

/// One alternate language of a page.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct LangHref {
    pub lang: String,
    pub href: String,
}

/// A page. The home page's slug is empty.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub hreflang: Option<Vec<LangHref>>,
    pub published: bool,
    /// Left out of the sitemap and of robots.txt.
    #[serde(default)]
    pub noindex: bool,
    pub archived: bool,
    pub version: i64,
}

/// What creating a page may set. Published stays false until an update says so.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPage {
    pub slug: String,
    pub title: String,
}

/// What a caller may change, and which of those they actually mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub canonical: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub hreflang: Option<Option<Vec<LangHref>>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub noindex: Option<bool>,
}
/// One block. `body` is the kind's own object: a heading's text and level,
/// rich text, an image, or an empty object for a placeholder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockInput {
    pub kind: String,
    pub body: Value,
}

/// A stored block.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub id: String,
    pub position: i64,
    pub kind: String,
    pub body: Value,
}

/// Replace a page's blocks, at the version the caller read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlocksSave {
    pub id: String,
    pub version: i64,
    pub blocks: Vec<BlockInput>,
}

/// What a list may be widened to.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub include_archived: bool,
}

/// One page by id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// One page, at the version the caller read it at.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub id: String,
    pub version: i64,
}
