//! Check the actions a module offers in words once gates and screens are in.
mod reader;
pub use reader::*;

use std::collections::BTreeSet;

use super::{ActionKind, Gate, Registry};
use crate::entitlement::{is_platform, module_of};
use crate::error::{AppError, Result};
use crate::i18n::LANGUAGES;
use crate::manifest::{ModuleManifest, SpokenDecl, SpokenField};

#[derive(Debug, Clone)]
pub(super) struct Phrase {
    action: &'static str,
    original: String,
    shape: String,
}

/// The manifest an action is declared in: its module's, or the platform's.
pub(super) fn owner(action: &str) -> &str {
    let module = module_of(action);
    if is_platform(module) {
        "platform"
    } else {
        module
    }
}

impl Registry {
    /// A field a screen sends to this action, independent of its spoken declaration.
    pub fn declare_input(&mut self, action: &str, field: &str) {
        self.tables_mut()
            .inputs
            .entry(action.into())
            .or_default()
            .insert(field.into());
    }

    /// A screen asks this action for a page of records without a parent id.
    pub fn declare_list(&mut self, action: &str) {
        self.tables_mut().lists.insert(action.into());
    }

    /// Every declaration, in action order. Listing an action grants no rights.
    pub fn spoken(&self) -> impl Iterator<Item = &SpokenDecl> {
        self.tables.spoken.values()
    }

    /// Whether this list takes `named` and answers from an index.
    pub fn answers_by_name(&self, action: &str) -> bool {
        self.tables.by_name.contains(action)
    }

    pub fn declare_spoken(&mut self, manifest: &ModuleManifest) -> Result<()> {
        for list in &manifest.answers_by_name {
            if owner(list) != manifest.key || !self.tables.lists.contains(list) {
                return Err(AppError::internal("registry.named_not_list")
                    .with("module", &manifest.key)
                    .with("action", list));
            }
            self.tables_mut().by_name.insert(list.clone());
        }
        for entry in &manifest.spoken {
            self.add_spoken(manifest, entry).map_err(|error| {
                error
                    .with("module", &manifest.key)
                    .with("action", &entry.action)
            })?;
        }
        Ok(())
    }

    fn add_spoken(&mut self, manifest: &ModuleManifest, entry: &SpokenDecl) -> Result<()> {
        let def = self
            .get(&entry.action)
            .map_err(|_| AppError::internal("registry.spoken_unknown_action"))?;
        let action = def.name;
        if owner(action) != manifest.key {
            return Err(AppError::internal("registry.spoken_another_module"));
        }
        if self.tables.spoken.contains_key(action) {
            return Err(AppError::internal("registry.spoken_twice"));
        }
        if self.gate(action) != Gate::None {
            return Err(AppError::internal("registry.spoken_gated"));
        }
        if def.confirm {
            return Err(AppError::internal("registry.spoken_confirm"));
        }
        if crate::identity::needs_step_up(action) {
            return Err(AppError::internal("registry.spoken_step_up"));
        }
        if def.kind == ActionKind::Write && !def.script_safe {
            return Err(AppError::internal("registry.spoken_unsafe_write"));
        }
        if self.screen(&entry.screen).is_none() {
            return Err(
                AppError::internal("registry.spoken_unknown_screen").with("screen", &entry.screen)
            );
        }
        for (name, field) in &entry.fields {
            let inputs = self.tables.inputs.get(action).ok_or_else(|| {
                AppError::internal("registry.spoken_inputs_unknown").with("field", name)
            })?;
            if !inputs.contains(name) {
                return Err(AppError::internal("registry.spoken_unknown_input").with("field", name));
            }
            if let SpokenField::Record(read) = field {
                if !self.get(read).is_ok_and(|def| def.kind == ActionKind::Read) {
                    return Err(
                        AppError::internal("registry.spoken_record_not_read").with("read", read)
                    );
                }
                if crate::identity::needs_step_up(read) {
                    return Err(
                        AppError::internal("registry.spoken_record_step_up").with("read", read)
                    );
                }
                if !self.tables.lists.contains(read) {
                    return Err(
                        AppError::internal("registry.spoken_record_not_list").with("read", read)
                    );
                }
                let module = owner(read);
                if module != manifest.key && !manifest.depends_on.iter().any(|key| key == module) {
                    return Err(
                        AppError::internal("registry.spoken_record_dependency").with("read", read)
                    );
                }
            }
        }

        let phrases = checked_phrases(entry, action)?;
        for (lang, phrase) in &phrases {
            if let Some(other) = self.tables.spoken_phrases.get(lang).and_then(|known| {
                known
                    .iter()
                    .find(|other| overlaps(&other.shape, &phrase.shape))
            }) {
                return Err(AppError::internal("registry.spoken_ambiguous")
                    .with("language", lang)
                    .with("phrase", &phrase.original)
                    .with("other", other.action)
                    .with("other_phrase", &other.original));
            }
        }
        let tables = self.tables_mut();
        for (lang, phrase) in phrases {
            tables.spoken_phrases.entry(lang).or_default().push(phrase);
        }
        tables.spoken.insert(action, entry.clone());
        Ok(())
    }
}

fn checked_phrases(
    entry: &SpokenDecl,
    action: &'static str,
) -> Result<Vec<(&'static str, Phrase)>> {
    for lang in entry.phrases.keys() {
        if !LANGUAGES.contains(&lang.as_str()) {
            return Err(
                AppError::internal("registry.spoken_unknown_language").with("language", lang)
            );
        }
    }
    let mut keys = Vec::new();
    for lang in LANGUAGES {
        let phrases = entry
            .phrases
            .get(lang)
            .filter(|list| !list.is_empty())
            .ok_or_else(|| {
                AppError::internal("registry.spoken_missing_language").with("language", lang)
            })?;
        let mut used = BTreeSet::new();
        for phrase in phrases {
            let shape = phrase_shape(entry, phrase, &mut used)
                .map_err(|error| error.with("language", lang).with("phrase", phrase))?;
            keys.push((
                lang,
                Phrase {
                    action,
                    original: phrase.clone(),
                    shape: normal_form(lang, &shape),
                },
            ));
        }
        for field in entry.fields.keys() {
            if !used.contains(field.as_str()) {
                return Err(AppError::internal("registry.spoken_unused_field")
                    .with("language", lang)
                    .with("field", field));
            }
        }
    }
    Ok(keys)
}

/// Keep the literal words and placeholder positions, dropping only their names.
fn phrase_shape<'a>(
    entry: &SpokenDecl,
    mut rest: &'a str,
    used: &mut BTreeSet<&'a str>,
) -> Result<String> {
    let mut shape = String::new();
    let mut seen = BTreeSet::new();
    let malformed = || AppError::internal("registry.spoken_bad_placeholder");
    while let Some((words, tail)) = rest.split_once('{') {
        let (name, after) = tail.split_once('}').ok_or_else(malformed)?;
        if words.contains('}') || name.contains('{') || name.trim().is_empty() {
            return Err(malformed());
        }
        if !entry.fields.contains_key(name) {
            return Err(AppError::internal("registry.spoken_unknown_field").with("field", name));
        }
        if !seen.insert(name) {
            return Err(AppError::internal("registry.spoken_repeated_field").with("field", name));
        }
        shape.push_str(words);
        shape.push_str("{}");
        rest = after;
    }
    if rest.contains('}') {
        return Err(malformed());
    }
    shape.push_str(rest);
    if !shape.chars().any(char::is_alphanumeric) {
        return Err(AppError::internal("registry.spoken_no_words"));
    }
    used.extend(seen);
    Ok(shape)
}

pub fn normal_form(lang: &str, shape: &str) -> String {
    let nfc = icu_normalizer::ComposingNormalizer::new_nfc();
    let lower = crate::help::lowered(lang, &nfc.normalize(shape));
    nfc.normalize(&lower)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Can the two patterns consume the same whole sentence? Each step matches
/// one literal character or starts a nonempty placeholder. A placeholder
/// may continue across a space, but cannot start or finish on one.
fn overlaps(a: &str, b: &str) -> bool {
    fn first(pattern: &str) -> (&str, &str) {
        if let Some(rest) = pattern.strip_prefix("{}") {
            ("{}", rest)
        } else {
            pattern.split_at(pattern.chars().next().expect("nonempty pattern").len_utf8())
        }
    }

    // Each pair of remaining lengths identifies one pair of suffixes.
    // Each step shortens at least one suffix.
    let mut seen = BTreeSet::new();
    let mut pending = vec![(a, b)];
    while let Some((left, right)) = pending.pop() {
        if left == right {
            return true;
        }
        if left.is_empty() || right.is_empty() || !seen.insert((left.len(), right.len())) {
            continue;
        }
        let (x, xs) = first(left);
        let (y, ys) = first(right);
        if x == y || (x == "{}" && y != " ") || (y == "{}" && x != " ") {
            pending.push((xs, ys));
        }
        if x == "{}" && y != " " {
            pending.push((left, ys.trim_start()));
        }
        if y == "{}" && x != " " {
            pending.push((xs.trim_start(), right));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{normal_form, overlaps};

    #[test]
    fn only_complete_sentences_shared_by_two_phrases_collide() {
        // turkish-on-purpose: test Turkish placement, case and composed letters.
        for (lang, pattern, distinct, shared) in [
            ("en", "show leads of {}", "show leads", "show leads of Ada"),
            (
                "en",
                "show orders awaiting {}",
                "show orders",
                "show orders awaiting payment",
            ),
            ("en", "{} orders", "orders", "last week's orders"),
            (
                "en",
                "show {} orders",
                "show orders",
                "show last week's orders",
            ),
            (
                "tr",
                "{} adayları göster",
                "adayları göster",
                "YENİ ADAYLARI GÖSTER",
            ),
            (
                "tr",
                "bugün {} göster",
                "bugün göster",
                "bugün yeni adayları göster",
            ),
            (
                "tr",
                "müşteriyi bul {}",
                "müşteriyi bul",
                "müşteriyi bul Ada",
            ),
            (
                "de",
                "{} Aufträge anzeigen",
                "Aufträge anzeigen",
                "Offene Aufträge anzeigen",
            ),
            (
                "de",
                "Zeige {} Aufträge",
                "Zeige Aufträge",
                "Zeige alle offenen Aufträge",
            ),
            ("de", "Suche nach {}", "Suche", "Suche nach Ada"),
        ] {
            let pattern = normal_form(lang, pattern);
            for (literal, expected) in [(distinct, false), (shared, true)] {
                let literal = normal_form(lang, literal);
                assert_eq!(
                    overlaps(&literal, &pattern),
                    expected,
                    "{literal} / {pattern}"
                );
                assert_eq!(
                    overlaps(&pattern, &literal),
                    expected,
                    "{pattern} / {literal}"
                );
            }
        }
        assert!(overlaps("show {}", "{} orders"));
        assert!(overlaps("show {} orders", "show open {}"));
        assert!(!overlaps("show {} orders", "show {} invoices"));
        assert!(!overlaps("show {} for {}", "show open orders today"));
        assert!(overlaps("show {} for {}", "show open orders for Ada"));
    }
}

#[cfg(test)]
mod reader_tests;
