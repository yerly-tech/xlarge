//! Harbor's words, by code, in the languages this slice speaks.
//!
//! The shape is the product's (src/platform/src/i18n.rs and the module
//! dictionaries): a code in the code, a TOML dictionary beside it, and English
//! when a language has no answer. The wizard and the status screen use this;
//! the command line and the JSON say the same values in English.

use crate::plan::Language;

/// The languages Harbor ships today. More may come; these are the two spec
/// 147 asks for. The installer's own list, outside the platform's language
/// registry (`src/platform/languages.toml`, spec 210) on purpose: Harbor runs
/// before any server, has its own words, and speaks only these two.
pub const LANGUAGES: [&str; 2] = ["en", "tr"];

const EN: &str = include_str!("../i18n/en.toml");
const TR: &str = include_str!("../i18n/tr.toml");

/// A language's dictionary.
pub fn dictionary(language: Language) -> &'static str {
    match language {
        Language::En => EN,
        Language::Tr => TR,
    }
}

/// One code in one language, with its `{name}` holes filled. An unknown code
/// comes out as itself, which is easier to see than a blank label.
pub fn say(language: Language, code: &str, params: &[(&str, &str)]) -> String {
    let code = match code {
        "harbor.error.path.relative" if cfg!(windows) => "harbor.error.path.windows",
        other => other,
    };
    let table: toml::Table = toml::from_str(dictionary(language)).unwrap_or_default();
    let mut text = table
        .get(code)
        .and_then(|value| value.as_str())
        .unwrap_or(code)
        .to_string();
    for (name, value) in params {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(text: &str) -> Vec<String> {
        let table: toml::Table = toml::from_str(text).expect("valid dictionary");
        let mut keys: Vec<String> = table.keys().cloned().collect();
        keys.sort();
        keys
    }

    #[test]
    fn every_language_defines_exactly_the_same_codes() {
        let english = codes(EN);
        assert!(!english.is_empty());
        assert_eq!(english, codes(TR));
    }

    #[test]
    fn a_word_comes_out_in_the_language_asked_for() {
        assert_eq!(say(Language::En, "harbor.status", &[]), "Status");
        assert_eq!(say(Language::Tr, "harbor.status", &[]), "Durum");
    }

    #[test]
    fn the_path_hint_matches_the_host() {
        for language in [Language::En, Language::Tr] {
            let hint = say(language, "harbor.error.path.relative", &[]);
            assert!(
                hint.contains(if cfg!(windows) { r"C:\" } else { "/" }),
                "{hint}"
            );
        }
    }

    #[test]
    fn holes_are_filled() {
        let text = say(
            Language::En,
            "harbor.wizard.step",
            &[("number", "2"), ("total", "5")],
        );
        assert_eq!(text, "Question 2 of 5");
    }

    #[test]
    fn an_unknown_code_is_its_own_name() {
        assert_eq!(say(Language::En, "harbor.nothing", &[]), "harbor.nothing");
    }

    #[test]
    fn every_check_has_a_label() {
        for id in [
            crate::check::id::OS,
            crate::check::id::CPU,
            crate::check::id::RAM,
            crate::check::id::DISK,
            crate::check::id::DOCKER,
            crate::check::id::PORTS,
            crate::check::id::CLOCK,
            crate::check::id::DNS,
            crate::check::id::SYSTEMD,
            crate::check::id::SERVICE_MANAGER,
        ] {
            let code = format!("harbor.check.{id}");
            assert_ne!(say(Language::Tr, &code, &[]), code, "{code} is written");
        }
    }
}
