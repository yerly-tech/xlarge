use std::collections::BTreeMap;

use crate::error::AppError;
use serde::{Deserialize, Deserializer, de::Error};

/// One action a module offers in words, and the screen that goes with it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpokenDecl {
    pub action: String,
    pub screen: String,
    pub phrases: BTreeMap<String, Vec<String>>,
    pub fields: BTreeMap<String, SpokenField>,
}

/// What may fill one named placeholder in a phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpokenField {
    Record(String),
    Text,
}

impl<'de> Deserialize<'de> for SpokenField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let kind = String::deserialize(deserializer)?;
        match kind.as_str() {
            "text" => Ok(Self::Text),
            _ => kind
                .strip_prefix("record:")
                .map(|read| Self::Record(read.into()))
                .ok_or_else(|| D::Error::custom("unknown spoken field kind")),
        }
    }
}

/// On a failed decode the field deserializer has no access to the enclosing
/// action. Read its context only on that error path.
pub(super) fn kind_error(text: &str) -> Option<AppError> {
    let manifest: toml::Table = toml::from_str(text).ok()?;
    let module = manifest.get("key")?.as_str()?;
    for entry in manifest.get("spoken")?.as_array()? {
        for (name, value) in entry.get("fields")?.as_table()? {
            if value.clone().try_into::<SpokenField>().is_err() {
                return Some(
                    AppError::internal("module.spoken_kind_unknown")
                        .with("module", module)
                        .with("action", entry.get("action")?.as_str()?)
                        .with("field", name),
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::manifest::ModuleManifest;

    #[test]
    fn unknown_kinds_name_the_module_and_action() {
        let parse = |fields: &str, extra: &str| {
            ModuleManifest::parse(&format!(
                r#"
key = "crm"
name = "Leads"
group = "commercial"
edition = "community"
schema_version = 1
[[spoken]]
action = "crm.leads"
screen = "crm.leads"
phrases = {{}}
fields = {{ {fields} }}
{extra}
"#
            ))
        };
        let valid = r#"query = "text", id = "record:crm.leads""#;
        assert_eq!(parse(valid, "").unwrap().spoken[0].fields.len(), 2);
        for invalid in [
            r#"id = "word""#,
            r#"count = "number""#,
            r#"start = "date""#,
            r#"state = { enum = ["won"] }"#,
        ] {
            let err = parse(invalid, "").unwrap_err();
            assert_eq!(err.code, "module.spoken_kind_unknown");
            assert_eq!(err.params["module"], "crm");
            assert_eq!(err.params["action"], "crm.leads");
        }
        assert!(parse(valid, "extra = true").is_err());
    }
}
