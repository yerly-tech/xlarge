use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::page::{Block, BlockInput};

/// A saved mail. The blocks are the same five a page uses.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct MailTemplate {
    pub id: String,
    pub name: String,
    pub language: String,
    pub theme: String,
    pub version: i64,
}

/// A saved mail and the mail-safe HTML it previews as.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailView {
    #[serde(flatten)]
    pub template: MailTemplate,
    pub blocks: Vec<Block>,
    pub html: String,
}

/// What creating a mail may set.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMail {
    pub name: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub blocks: Vec<BlockInput>,
}

/// What a mail's change names, and only that.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub language: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub theme: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub blocks: Option<Vec<BlockInput>>,
}

/// One ready mail theme the block designer offers (gap B36).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailTheme {
    pub key: String,
    pub name: String,
    pub blocks: Vec<BlockInput>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailThemeAsk {
    #[serde(default)]
    pub language: Option<String>,
}

/// A preview that is not saved.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailDraft {
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub blocks: Vec<BlockInput>,
}

/// The mail-safe HTML of a draft or a saved mail.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailHtml {
    pub html: String,
}
