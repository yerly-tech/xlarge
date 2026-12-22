//! Check the actions a module offers in words once gates and screens are in.
use std::collections::BTreeSet;

use super::{ActionKind, Gate, Registry};
use crate::entitlement::{is_platform, module_of};
use crate::error::{AppError, Result};
use crate::i18n::LANGUAGES;
use crate::manifest::{ModuleManifest, SpokenDecl, SpokenField};

fn owner(action: &str) -> &str {
    let module = module_of(action);
    if is_platform(module) {
        "platform"
    } else {
        module
    }
}

impl Registry {
    /// Every declaration, in action order. Listing an action grants no rights.
    pub fn spoken(&self) -> impl Iterator<Item = &SpokenDecl> {
        self.tables.spoken.values()
    }

    pub fn declare_spoken(&mut self, manifest: &ModuleManifest) -> Result<()> {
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
        for field in entry.fields.values() {
            if let SpokenField::Record(read) = field {
                if !self.get(read).is_ok_and(|def| def.kind == ActionKind::Read) {
                    return Err(
                        AppError::internal("registry.spoken_record_not_read").with("read", read)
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

        let phrases = checked_phrases(entry)?;
        for key in &phrases {
            if let Some(other) = self.tables.spoken_phrases.get(key) {
                return Err(AppError::internal("registry.spoken_ambiguous")
                    .with("language", key.0)
                    .with("phrase", &key.1)
                    .with("other", other));
            }
        }
        let tables = self.tables_mut();
        tables
            .spoken_phrases
            .extend(phrases.into_iter().map(|key| (key, action)));
        tables.spoken.insert(action, entry.clone());
        Ok(())
    }
}

fn checked_phrases(entry: &SpokenDecl) -> Result<Vec<(&'static str, String)>> {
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
            keys.push((lang, crate::help::lowered(lang, &shape)));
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
