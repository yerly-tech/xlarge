use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// The DNS TXT record that proves a custom domain is this workspace's.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct DomainRecord {
    pub name: String,
    pub value: String,
}

/// The site itself. One row, id `site`.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Site {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub domain: Option<String>,
    /// Whether this server saw the domain's proof. Never the caller's word.
    pub domain_verified: bool,
    /// What to publish, then save the domain again. None once it is proved.
    #[serde(default)]
    pub domain_record: Option<DomainRecord>,
    pub theme: String,
    #[serde(default)]
    pub cookies_bar: bool,
    #[serde(default)]
    pub favicon: Option<String>,
    #[serde(default)]
    pub head_code: Option<String>,
    #[serde(default)]
    pub footer_code: Option<String>,
    pub archived: bool,
    pub version: i64,
}

/// A save of the site. No version yet means the row is being created.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteChange {
    #[serde(default)]
    pub version: Option<i64>,
    pub title: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub domain: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub theme: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub cookies_bar: Option<bool>,
    /// A path on this site, or blank to clear it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub favicon: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub head_code: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub footer_code: Option<Option<String>>,
}

/// One line of the menu, in the order it is shown.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct MenuItem {
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub new_window: bool,
    #[serde(default)]
    pub mega: bool,
}

/// The menu, replaced whole.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuSave {
    pub items: Vec<MenuItem>,
}

/// A path that moves.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Redirect {
    pub from_path: String,
    pub to_path: String,
    #[serde(default = "permanent")]
    pub permanent: bool,
    /// 301, 302, 404 or 308. Zero means the permanent flag decides.
    #[serde(default)]
    pub status: i64,
}

fn permanent() -> bool {
    true
}

/// Every redirect, replaced whole.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectSave {
    pub items: Vec<Redirect>,
}
