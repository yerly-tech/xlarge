use std::collections::BTreeMap;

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
    Number,
    Date,
    Enum(Vec<String>),
}

impl<'de> Deserialize<'de> for SpokenField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged, deny_unknown_fields)]
        enum Field {
            Kind(String),
            Choices { r#enum: Vec<String> },
        }

        match Field::deserialize(deserializer)? {
            Field::Kind(kind) => match kind.as_str() {
                "text" => Ok(Self::Text),
                "number" => Ok(Self::Number),
                "date" => Ok(Self::Date),
                _ => kind
                    .strip_prefix("record:")
                    .map(|read| Self::Record(read.into()))
                    .ok_or_else(|| D::Error::custom(format!("unknown spoken kind {kind}"))),
            },
            Field::Choices { r#enum: words } => {
                if words.is_empty() || words.iter().any(|word| word.trim().is_empty()) {
                    return Err(D::Error::custom("a spoken enum needs nonempty words"));
                }
                Ok(Self::Enum(words))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::manifest::ModuleManifest;

    #[test]
    fn spoken_fields_have_known_kinds_and_enums_have_words() {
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
        let valid = r#"state = { enum = ["open", "won"] }, query = "text", count = "number", start = "date", id = "record:crm.leads""#;
        assert_eq!(parse(valid, "").unwrap().spoken[0].fields.len(), 5);
        for invalid in [
            r#"id = "word""#,
            r#"state = "enum""#,
            "state = { enum = [] }",
            r#"state = { enum = [" "] }"#,
        ] {
            assert!(parse(invalid, "").is_err(), "{invalid}");
        }
        assert!(parse(valid, "extra = true").is_err());
    }
}
