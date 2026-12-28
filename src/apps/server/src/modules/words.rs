//! The dictionaries this build serves, whole or for one screen.

use xlarge_platform::error::{AppError, Result};

use super::module_sources;

/// The part of `modules_in_this_build!` that merges the dictionaries.
macro_rules! words_in_this_build {
    ($($module:ident),* $(,)?) => {
        /// Every dictionary for one language, merged into one map: the shell's
        /// own codes first, then each module's. A module cannot overwrite
        /// another module's code; a collision is a bug in the naming and it
        /// stops the request rather than changing a label silently.
        pub fn dictionary(language: &str) -> Result<serde_json::Value> {
            dictionary_for(language, None)
        }

        /// The words one screen needs: the shell's, the shelf's own module,
        /// and every module's menu entry. The shell also carries the screen
        /// titles its palette offers and the notices its bell can show, since
        /// both are drawn before any module's screen is opened. A screen that
        /// was not opened is not downloaded; a name this build does not serve —
        /// a product built on this one may have more — falls back to the whole
        /// dictionary rather than leaving a label missing (spec 170).
        pub fn dictionary_for(
            language: &str,
            screen: Option<&str>,
        ) -> Result<serde_json::Value> {
            let all = all_dictionaries(language);
            let whole = || {
                let mut everything = shell_dictionaries(language);
                everything.extend(all.iter().copied());
                merged_dictionary(language, &everything, &[], FromModules::All, &[])
            };
            let Some(screen) = screen.map(str::trim).filter(|name| !name.is_empty()) else {
                return whole();
            };
            let asked = screen.strip_prefix("screen:").unwrap_or(screen);
            let modules = module_sources(language)?;
            // A refusal can belong to a module with no open screen.
            if let Some(key) = asked.strip_prefix("module:") {
                if let Some((_, _, _, words)) = modules.iter().find(|(name, ..)| name == key) {
                    return merged_dictionary(language, &[*words], &[], FromModules::All, &[]);
                }
                return whole();
            }
            let selected = modules.iter().find(|(_, _, screens, _)| {
                screens.iter().any(|(name, _)| *name == asked)
            });
            if selected.is_none() {
                if !surfaces().iter().any(|(name, _)| *name == asked) {
                    // Not a screen of this build: the whole dictionary, so a
                    // product with screens of its own keeps every word.
                    return whole();
                }
                if !shares_the_shell(asked) {
                    // A platform screen can show any module's refusal or rows:
                    // approvals decide a stock difference, the dashboard counts
                    // a laboratory, and the workspace's setup names every
                    // module. It gets every module's words; only the door and
                    // the shell keep the light one.
                    return whole();
                }
                // The door and the shell share one answer so the door after
                // the home costs nothing. It carries every module that hangs a
                // card in one of them — a laboratory's figures on Today — and
                // the titles and notices every other module can put in the
                // shell's palette and bell.
                let mut wanted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
                for (module, _, screens, _) in &modules {
                    for (_, text) in screens {
                        if let Some(at) = text.find("fills = \"") {
                            let rest = &text[at + "fills = \"".len()..];
                            if let Some((into, _)) = rest.split_once('#')
                                && shares_the_shell(into)
                            {
                                wanted.insert(module.clone());
                            }
                        }
                    }
                }
                let mut sources = shell_dictionaries(language);
                for (module, _, _, words) in &modules {
                    if wanted.contains(module) {
                        sources.push(*words);
                    }
                }
                // The palette offers the forms a person may complete, by the
                // title of the screen it opens. A list's title is not drawn in
                // the shell, so it waits for the list (spec 170).
                let mut titles: Vec<String> = Vec::new();
                for (_, _, screens, _) in &modules {
                    for (_, text) in screens {
                        let Ok(def) = xlarge_catalog::SurfaceDef::parse(text) else {
                            continue;
                        };
                        let offers_a_form = def.components.iter().any(|component| {
                            component
                                .properties
                                .get("submit")
                                .is_some_and(|submit| matches!(submit, toml::Value::String(_)))
                        });
                        if offers_a_form {
                            titles.push(def.title.clone());
                        }
                    }
                }
                titles.sort();
                titles.dedup();
                return merged_dictionary(language, &sources, &all, FromModules::Shell, &titles);
            }
            let (key, _, _, _) = selected.expect("a selected module");
            let mut wanted: std::collections::BTreeSet<String> = [key.clone()].into();
            // A module that hangs a fill in this screen brings its words.
            for (module, _, screens, _) in &modules {
                if screens
                    .iter()
                    .any(|(_, text)| text.contains(&format!("fills = \"{asked}#")))
                {
                    wanted.insert(module.clone());
                }
            }
            // And what the module reaches: the modules it depends on, and the
            // ones it uses where a workspace has them, to the end of the chain.
            loop {
                let mut grew = false;
                for (module, reaches, _, _) in &modules {
                    if !wanted.contains(module) {
                        continue;
                    }
                    for next in reaches {
                        if wanted.insert(next.clone()) {
                            grew = true;
                        }
                    }
                }
                if !grew {
                    break;
                }
            }
            let mut sources = shell_dictionaries(language);
            for (module, _, _, words) in &modules {
                if wanted.contains(module) {
                    sources.push(*words);
                }
            }
            merged_dictionary(language, &sources, &all, FromModules::Menu, &[])
        }

        /// Every module this build carries, with its key, what it reaches and
        /// the screens and words it ships.
        pub fn module_sources(
            language: &str,
        ) -> Result<Vec<(String, Vec<String>, Vec<(&'static str, &'static str)>, &'static str)>> {
            let mut all = Vec::new();
            $(
                let manifest = $module::manifest()?;
                all.push((
                    manifest.key,
                    manifest.depends_on.into_iter().chain(manifest.uses).collect(),
                    $module::SURFACES.to_vec(),
                    $module::dictionary(language),
                ));
            )*
            for extra in crate::extras::all() {
                let manifest = extra.manifest()?;
                all.push((
                    manifest.key,
                    manifest.depends_on.into_iter().chain(manifest.uses).collect(),
                    extra.surfaces().to_vec(),
                    extra.dictionary(language),
                ));
            }
            Ok(all)
        }

        /// Every module's dictionary this build carries, for the whole-word
        /// answer and for the menu entries a shell draws before any screen.
        pub fn all_dictionaries(language: &str) -> Vec<&'static str> {
            let mut all = vec![$($module::dictionary(language)),*];
            for extra in crate::extras::all() {
                all.push(extra.dictionary(language));
            }
            all
        }

        /// The screens whose words one answer already carries: a module's own
        /// when one is asked for, the door and the shell when either is asked
        /// for, and none when the answer is the whole dictionary. The client
        /// caches them together, so opening the next screen of the same module
        /// — or the door after the shell — asks for nothing (spec 170). A
        /// platform screen answered with the whole dictionary is not in the
        /// shell's answer, so it is read when it opens.
        pub fn screens_sharing(screen: &str) -> Vec<&'static str> {
            let asked = screen.strip_prefix("screen:").unwrap_or(screen);
            // A module-only answer covers no complete screen. An empty
            // list means the whole dictionary on the wire.
            if asked.starts_with("module:") {
                return vec!["module:"];
            }
            $(if $module::SURFACES.iter().any(|(name, _)| *name == asked) {
                // A module's screens share its own words, but not the fills
                // and dependencies another screen of it brings: only this
                // screen's answer is known to carry this screen's.
                return surfaces()
                    .into_iter()
                    .filter(|(name, _)| *name == asked)
                    .map(|(name, _)| name)
                    .collect();
            })*
            for extra in crate::extras::all() {
                if extra.surfaces().iter().any(|(name, _)| *name == asked) {
                    return surfaces()
                        .into_iter()
                        .filter(|(name, _)| *name == asked)
                        .map(|(name, _)| name)
                        .collect();
                }
            }
            if !surfaces().iter().any(|(name, _)| *name == asked) {
                return Vec::new();
            }
            if !shares_the_shell(asked) {
                // The whole dictionary, which covers every screen, and is
                // asked for again only when another whole screen opens.
                return Vec::new();
            }
            surfaces()
                .into_iter()
                .filter(|(name, _)| shares_the_shell(name))
                .map(|(name, _)| name)
                .collect()
        }
    };
}
pub(super) use words_in_this_build;

/// The screens that need only the shell's own words: the door, the shell and
/// the menu editor, whose labels are the menu's own. Every other platform
/// screen can show another module's rows or refusal, and the rest of the
/// workspace's setup names every module, so those are answered the whole
/// dictionary.
pub(super) fn shares_the_shell(name: &str) -> bool {
    name == "workspace.menu" || matches!(name.split('.').next(), Some("auth" | "shell"))
}

/// The dictionaries every screen shares: the shell's own words, this
/// product's, and the business kinds and bundles (spec 081).
pub(super) fn shell_dictionaries(language: &str) -> Vec<&'static str> {
    let mut sources = vec![
        xlarge_platform::i18n::dictionary(language),
        product_words(language),
        xlarge_vertical_presets::dictionary(language),
    ];
    // A kind the build brings says its own menu group and front-page words
    // (spec 207 step 2.1), so they come and go with it.
    for kind in crate::kinds::all() {
        sources.push(kind.dictionary(language));
    }
    sources
}

/// Which words of the other modules a part answer takes. `All` is the whole
/// dictionary; `Menu` is a module screen's answer, where only the menu is drawn
/// before the screen; `Shell` is the door's and the shell's, which also draw
/// the palette's screen titles and the bell's notices from every module.
#[derive(Clone, Copy)]
pub(super) enum FromModules {
    All,
    Menu,
    Shell,
}

/// One dictionary, or the shell plus one module's, as a JSON map.
///
/// `sources` are merged whole; `every_module` is every module's dictionary,
/// from which `extras` says which labels travel with a part answer. A shell
/// draws its menu, its palette and its bell before a module screen is opened,
/// so those labels always travel with it.
pub(super) fn merged_dictionary(
    language: &str,
    sources: &[&'static str],
    every_module: &[&'static str],
    extras: FromModules,
    titles: &[String],
) -> Result<serde_json::Value> {
    let mut merged = serde_json::Map::new();
    let mut add = |text: &str, keep: Option<&dyn Fn(&str) -> bool>| -> Result<()> {
        let table: toml::Table = toml::from_str(text).map_err(|err| {
            tracing::error!(error = %err, "a dictionary is not valid TOML");
            AppError::internal("i18n.invalid")
        })?;
        for (code, value) in table {
            if keep.is_some_and(|keep| !keep(&code)) {
                continue;
            }
            let toml::Value::String(text) = value else {
                continue;
            };
            if keep.is_some() {
                merged
                    .entry(code)
                    .or_insert(serde_json::Value::String(text));
            } else if merged
                .insert(code.clone(), serde_json::Value::String(text))
                .is_some()
            {
                return Err(AppError::internal("i18n.duplicate_code").with("code", code));
            }
        }
        Ok(())
    };
    for text in sources {
        add(text, None)?;
    }
    let keep: Box<dyn Fn(&str) -> bool> = match extras {
        FromModules::All => Box::new(|_| true),
        FromModules::Menu => {
            Box::new(|code: &str| code.contains(".nav.") || code.ends_with(".nav"))
        }
        FromModules::Shell => Box::new(|code: &str| {
            (code.contains(".nav.") || code.ends_with(".nav"))
                || code.contains(".alert.")
                || code.contains(".notice.")
                || titles.iter().any(|title| title == code)
        }),
    };
    for text in every_module {
        add(text, Some(keep.as_ref()))?;
    }
    // The apps a buyer understands (spec 145), by the same codes the Modules
    // screen shows. After the files, so a file that already used one is the
    // duplicate, said here.
    for (code, text) in xlarge_catalog::apps::words(language) {
        if merged
            .insert(code.clone(), serde_json::Value::String(text))
            .is_some()
        {
            return Err(AppError::internal("i18n.duplicate_code").with("code", code));
        }
    }
    // Each write gated as itself (spec 134) is named in the tiers and the
    // inbox by its audit label unless the module supplies a specific title.
    if let Some(serde_json::Value::String(any)) = merged.get("approvals.subject.any_write").cloned()
    {
        for subject in xlarge_platform::tiers::known_writes() {
            let action = subject
                .strip_prefix(xlarge_platform::approval::ANY_WRITE)
                .unwrap_or(&subject);
            // A partial dictionary may not carry this module's audit labels.
            if let Some(label) = merged
                .get(&format!("audit.action.{action}"))
                .and_then(|v| v.as_str())
            {
                let title = any.replace("{action}", label);
                merged
                    .entry(format!("approvals.subject.{subject}"))
                    .or_insert(title.into());
            }
        }
    }
    Ok(serde_json::Value::Object(merged))
}

/// This product's own words: its name (spec 012), and its screens for setting
/// the workspace up (spec 081). The platform's dictionary and the modules' are
/// every product's; these are xlarge's.
fn product_words(language: &str) -> &'static str {
    match language {
        "tr" => include_str!("../../i18n/tr.toml"),
        "de" => include_str!("../../i18n/de.toml"),
        _ => include_str!("../../i18n/en.toml"),
    }
}

/// Every module's words in one language, for the gettext export (spec 195).
pub(super) fn word_bundles(language: &str) -> Vec<xlarge_platform::po::ModuleWords> {
    let mut out = Vec::new();
    add_words(
        &mut out,
        "platform",
        xlarge_platform::i18n::dictionary(language),
    );
    add_words(
        &mut out,
        "presets",
        xlarge_vertical_presets::dictionary(language),
    );
    for kind in crate::kinds::all() {
        if let Ok(preset) = kind.preset() {
            add_words(&mut out, &preset.key, kind.dictionary(language));
        }
    }
    if let Ok(sources) = module_sources(language) {
        for (module, _, _, words) in sources {
            add_words(&mut out, &module, words);
        }
    }
    out.push(xlarge_platform::po::ModuleWords {
        module: "apps".into(),
        words: xlarge_catalog::apps::words(language),
    });
    add_words(&mut out, "server", product_words(language));
    out
}

fn add_words(out: &mut Vec<xlarge_platform::po::ModuleWords>, module: &str, text: &str) {
    if let Ok(parsed) = xlarge_platform::po::ModuleWords::parse(module, text) {
        out.push(parsed);
    }
}
