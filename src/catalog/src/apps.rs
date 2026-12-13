//! The apps a buyer understands (spec 145).
//!
//! An app is a set of modules with a name, one sentence and an icon, not a
//! crate of its own. The core is free and is never an app. What an app
//! costs is the price list (spec 146), not this catalog.
//! The words live in `i18n/` because they are a dictionary, and the shape
//! lives in `apps.toml`. The front page and the pricing page read
//! [`catalog`]. Nothing here decides an amount. [`declared_bundles`] lists the hosted bundles.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// The catalog, parsed once. A broken file is a programming error: the
/// process refuses it rather than serving a buyer a half list.
pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(load)
}

/// What the door serves, and what `docs/apps.md` is generated from.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Catalog {
    pub core: Vec<String>,
    pub categories: Vec<Category>,
    pub apps: Vec<App>,
}

/// One shelf of the catalog, in the order a buyer meets them.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Category {
    pub key: String,
    pub name: Text,
}

/// One app. `needs` is the other apps its modules' `depends_on` reach.
/// A module's `uses` is not a need: the module still runs without it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct App {
    pub key: String,
    pub category: String,
    pub icon: String,
    pub name: Text,
    pub sentence: Text,
    pub modules: Vec<String>,
    pub edition: String,
    pub needs: Vec<String>,
    /// The private vertical repository the app's modules live in (spec 207),
    /// when they are not this repository's. The hosted service still sells
    /// the app; `docs/apps.md` names the vertical once instead of the app.
    #[serde(skip)]
    pub vertical: Option<String>,
}

/// The same words in the three languages the product speaks, in the order
/// the spec names them.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Text {
    pub tr: String,
    pub en: String,
    pub de: String,
}

/// `docs/apps.md`, generated from [`catalog`] so the page cannot drift.
pub fn page(stages: &BTreeMap<String, String>) -> String {
    let catalog = catalog();
    let mut out = String::new();
    push(&mut out, "# Apps");
    push(&mut out, "");
    push(
        &mut out,
        "What a buyer understands (spec 145), generated from `src/catalog`. \
         The core is free and is never an app. What an app costs is the price \
         list in the database (spec 146), which this page does not copy.",
    );
    push(&mut out, "");
    let core = catalog
        .core
        .iter()
        .map(|module| format!("`{module}`"))
        .collect::<Vec<_>>()
        .join(", ");
    push(&mut out, &format!("**Core:** {core}."));
    push(&mut out, "");
    push(
        &mut out,
        "An app marked commercial is one of the commercial offerings (spec 207, \
         amendment 1): a vertical's, or a contracted adapter of `xlarge-cloud`. \
         It is paid and runs only in the hosted service; the one exception is \
         the self-hosted e-document add-on (spec 184). Its catalog edition is \
         `enterprise`. A community app is in this repository, free to self-host.",
    );
    push(&mut out, "");
    push(
        &mut out,
        "A module marked beta is new and still has open findings: its name wears \
         a Beta mark and its first screen says to check the figures before \
         relying on them. The mark comes from the module's manifest.",
    );
    let mut told = BTreeSet::new();
    for category in &catalog.categories {
        push(&mut out, "");
        push(
            &mut out,
            &format!("## {} (`{}`)", category.name.en, category.key),
        );
        for app in catalog
            .apps
            .iter()
            .filter(|app| app.category == category.key)
        {
            // A vertical's apps are one short entry, where its first app is,
            // and no feature list: its source is not in this repository.
            if let Some(vertical) = &app.vertical {
                if told.insert(vertical.as_str()) {
                    push(&mut out, "");
                    push(&mut out, &format!("### {}", app.name.en));
                    push(&mut out, "");
                    push(
                        &mut out,
                        &format!(
                            "{} work is the private `{vertical}` vertical. It runs \
                             only in the company's hosted service (spec 207, \
                             decision 1). Its source is not in this repository, \
                             and its apps are not listed here.",
                            app.name.en
                        ),
                    );
                }
                continue;
            }
            push(&mut out, "");
            push(&mut out, &format!("### {}", app.name.en));
            push(&mut out, "");
            push(
                &mut out,
                &format!("{} · {} · {}", app.name.tr, app.name.en, app.name.de),
            );
            push(&mut out, "");
            push(&mut out, &app.sentence.en);
            push(&mut out, "");
            let modules = app
                .modules
                .iter()
                .map(|module| match stages.get(module) {
                    Some(stage) => format!("`{module}` ({stage})"),
                    None => format!("`{module}`"),
                })
                .collect::<Vec<_>>()
                .join(", ");
            // The catalog's key stays `enterprise`; the page uses the README's word.
            let edition = match app.edition.as_str() {
                "enterprise" => "commercial",
                other => other,
            };
            let mut line = format!("Modules: {modules}. Edition: {edition}.");
            if !app.needs.is_empty() {
                let needs = app
                    .needs
                    .iter()
                    .map(|need| format!("`{need}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                line.push_str(&format!(" Needs: {needs}."));
            }
            push(&mut out, &line);
        }
    }
    out
}

fn push(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    core: Vec<String>,
    category: Vec<CategoryRow>,
    app: Vec<AppRow>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryRow {
    key: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppRow {
    key: String,
    category: String,
    icon: String,
    modules: Vec<String>,
    edition: String,
    needs: Vec<String>,
    #[serde(default)]
    vertical: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Dictionary {
    category: BTreeMap<String, CategoryWords>,
    app: BTreeMap<String, AppWords>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryWords {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppWords {
    name: String,
    sentence: String,
}

fn load() -> Catalog {
    let file: File = toml::from_str(include_str!("../apps.toml"))
        .unwrap_or_else(|err| panic!("src/catalog/apps.toml: {err}"));
    let mut errors = Vec::new();
    let languages = [
        ("en", dictionary(include_str!("../i18n/en.toml"), "en")),
        ("tr", dictionary(include_str!("../i18n/tr.toml"), "tr")),
        ("de", dictionary(include_str!("../i18n/de.toml"), "de")),
    ];
    // A fourth language the platform grows has no words here until somebody
    // writes them. The three files above are the ones this product speaks.
    for language in xlarge_platform::i18n::LANGUAGES {
        if !languages.iter().any(|(code, _)| *code == language) {
            errors.push(format!("no dictionary for {language}"));
        }
    }
    check_shape(&file, &languages, &mut errors);
    if !errors.is_empty() {
        panic!("the app catalog is not usable:\n{}", errors.join("\n"));
    }
    assemble(&file, &languages)
}

fn dictionary(text: &str, language: &str) -> Dictionary {
    toml::from_str(text).unwrap_or_else(|err| panic!("src/catalog/i18n/{language}.toml: {err}"))
}

fn check_shape(file: &File, languages: &[(&str, Dictionary)], errors: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for module in &file.core {
        if !seen.insert(module.clone()) {
            errors.push(format!("the core lists {module} twice"));
        }
    }
    let mut categories = BTreeSet::new();
    for category in &file.category {
        if category.key.is_empty() || !categories.insert(category.key.clone()) {
            errors.push(format!("category {:?} is empty or repeated", category.key));
        }
    }
    let mut apps = BTreeSet::new();
    let mut placed = BTreeSet::new();
    for app in &file.app {
        if app.key.is_empty() || !apps.insert(app.key.clone()) {
            errors.push(format!("app {:?} is empty or repeated", app.key));
        }
        if !categories.contains(&app.category) {
            errors.push(format!(
                "{} is in an unknown category {}",
                app.key, app.category
            ));
        }
        if !crate::icon::ALL.contains(&app.icon.as_str()) {
            errors.push(format!(
                "{} names an icon the client does not draw: {}",
                app.key, app.icon
            ));
        }
        if app.edition != "community" && app.edition != "enterprise" {
            errors.push(format!(
                "{} has an unknown edition {}",
                app.key, app.edition
            ));
        }
        if app.modules.is_empty() {
            errors.push(format!("{} lists no module", app.key));
        }
        if let Some(vertical) = &app.vertical
            && !vertical.starts_with("xlarge-")
        {
            errors.push(format!(
                "{} names a vertical that is not a repository: {vertical:?}",
                app.key
            ));
        }
        let mut own = BTreeSet::new();
        for module in &app.modules {
            if !own.insert(module.clone()) {
                errors.push(format!("{} lists {module} twice", app.key));
            }
            if file.core.contains(module) {
                errors.push(format!("{module} is in the core and in {}", app.key));
            }
            if !placed.insert(module.clone()) {
                errors.push(format!("{module} is in more than one app"));
            }
        }
        let mut needs = BTreeSet::new();
        for need in &app.needs {
            if need == &app.key {
                errors.push(format!("{} needs itself", app.key));
            }
            if !needs.insert(need.clone()) {
                errors.push(format!("{} needs {need} twice", app.key));
            }
        }
    }
    for app in &file.app {
        for need in &app.needs {
            if !apps.contains(need) {
                errors.push(format!("{} needs {need}, which is not an app", app.key));
            }
        }
    }
    for (language, words) in languages {
        for category in &file.category {
            match words.category.get(&category.key) {
                Some(text) if !text.name.trim().is_empty() => {}
                _ => errors.push(format!(
                    "{language} has no name for category {}",
                    category.key
                )),
            }
        }
        for key in words.category.keys() {
            if !categories.contains(key) {
                errors.push(format!("{language} names an unknown category {key}"));
            }
        }
        for app in &file.app {
            match words.app.get(&app.key) {
                Some(text) if !text.name.trim().is_empty() && !text.sentence.trim().is_empty() => {}
                _ => errors.push(format!(
                    "{language} has no name or sentence for {}",
                    app.key
                )),
            }
        }
        for key in words.app.keys() {
            if !apps.contains(key) {
                errors.push(format!("{language} names an unknown app {key}"));
            }
        }
    }
}

fn assemble(file: &File, languages: &[(&str, Dictionary)]) -> Catalog {
    Catalog {
        core: file.core.clone(),
        categories: file
            .category
            .iter()
            .map(|category| Category {
                key: category.key.clone(),
                name: Text {
                    tr: category_name(languages, "tr", &category.key),
                    en: category_name(languages, "en", &category.key),
                    de: category_name(languages, "de", &category.key),
                },
            })
            .collect(),
        apps: file
            .app
            .iter()
            .map(|app| App {
                key: app.key.clone(),
                category: app.category.clone(),
                icon: app.icon.clone(),
                name: Text {
                    tr: app_words(languages, "tr", &app.key).name.clone(),
                    en: app_words(languages, "en", &app.key).name.clone(),
                    de: app_words(languages, "de", &app.key).name.clone(),
                },
                sentence: Text {
                    tr: app_words(languages, "tr", &app.key).sentence.clone(),
                    en: app_words(languages, "en", &app.key).sentence.clone(),
                    de: app_words(languages, "de", &app.key).sentence.clone(),
                },
                modules: app.modules.clone(),
                edition: app.edition.clone(),
                needs: app.needs.clone(),
                vertical: app.vertical.clone(),
            })
            .collect(),
    }
}

fn dictionary_of<'a>(languages: &'a [(&str, Dictionary)], code: &str) -> &'a Dictionary {
    match languages.iter().find(|(language, _)| *language == code) {
        Some((_, words)) => words,
        None => panic!("no {code} dictionary"),
    }
}

fn category_name(languages: &[(&str, Dictionary)], code: &str, key: &str) -> String {
    dictionary_of(languages, code).category[key].name.clone()
}

fn app_words<'a>(languages: &'a [(&str, Dictionary)], code: &str, key: &str) -> &'a AppWords {
    &dictionary_of(languages, code).app[key]
}

/// One module of this build, as the plan's entitlements need it: whether it
/// is community, and what it does not run without.
#[derive(Debug, Clone)]
pub struct ModuleFact {
    pub key: String,
    pub community: bool,
    pub depends_on: Vec<String>,
}

/// Why a plan's set of modules could not be worked out.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanSetError {
    Unknown,
    NoSuchApp,
    NotAFreeApp,
    KeptAppOnlyOnFree,
    /// The app is not in this plan, or none of its modules are in this build.
    NotInThisPlan,
}

/// How many apps a trial turns on at the start (spec 145). More can be
/// switched on later, while the trial lasts.
pub const AT_THE_START: usize = 10;

/// The app a module belongs to, when it belongs to one. The core is not an app.
pub fn app_of(module: &str) -> Option<&'static str> {
    catalog()
        .apps
        .iter()
        .find(|app| app.modules.iter().any(|named| named == module))
        .map(|app| app.key.as_str())
}

/// The apps in `modules`, in that order, core skipped, each app once, and
/// at most [`AT_THE_START`]. A kind's module list arrives here as it is
/// written, and the first ten apps are the ones a trial starts with.
pub fn apps_in_order(modules: &[String]) -> Vec<String> {
    let catalog = catalog();
    let core: BTreeSet<&str> = catalog.core.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for module in modules {
        if core.contains(module.as_str()) {
            continue;
        }
        let Some(app) = app_of(module) else {
            continue;
        };
        if seen.insert(app.to_string()) {
            out.push(app.to_string());
            if out.len() == AT_THE_START {
                break;
            }
        }
    }
    out
}

/// The modules a trial turns on for these apps: the core, each named app's
/// modules that this build has, and what those do not run without.
///
/// Only `standart` and `kurumsal`. An enterprise app on `standart`, or an app
/// whose modules this build does not have, is [`PlanSetError::NotInThisPlan`].
/// The cap of ten is the caller's: a dependency may add a module of another app.
pub fn modules_of(
    plan: &str,
    apps: &[String],
    present: &[ModuleFact],
) -> Result<BTreeSet<String>, PlanSetError> {
    if !matches!(plan, "standart" | "kurumsal") {
        return Err(PlanSetError::Unknown);
    }
    let present_keys: BTreeSet<&str> = present.iter().map(|module| module.key.as_str()).collect();
    let catalog = catalog();
    let mut set: BTreeSet<String> = catalog
        .core
        .iter()
        .filter(|module| present_keys.contains(module.as_str()))
        .cloned()
        .collect();
    for key in apps {
        let app = catalog
            .apps
            .iter()
            .find(|app| app.key == *key)
            .ok_or(PlanSetError::NoSuchApp)?;
        if app.edition != "community" && plan != "kurumsal" {
            return Err(PlanSetError::NotInThisPlan);
        }
        let mut any = false;
        for module in &app.modules {
            if present_keys.contains(module.as_str()) {
                set.insert(module.clone());
                any = true;
            }
        }
        if !any {
            return Err(PlanSetError::NotInThisPlan);
        }
    }
    close(&mut set, present, plan == "kurumsal");
    Ok(set)
}

/// The modules a plan grants from the modules this build actually has.
///
/// `ucretsiz` is the core, plus the one community app it keeps and what that
/// app does not run without. `standart` is the core and every community
/// module. `kurumsal` is that plus the enterprise modules this build has.
/// A module named in the catalog and absent here is not granted: a community
/// build has no enterprise module to turn on. `platform` is named in the
/// core and is not a module, so it is never granted.
pub fn modules_for(
    plan: &str,
    kept_app: Option<&str>,
    present: &[ModuleFact],
) -> Result<BTreeSet<String>, PlanSetError> {
    if kept_app.is_some() && plan != "ucretsiz" {
        return Err(PlanSetError::KeptAppOnlyOnFree);
    }
    let present_keys: BTreeSet<&str> = present.iter().map(|module| module.key.as_str()).collect();
    let catalog = catalog();
    let mut set: BTreeSet<String> = catalog
        .core
        .iter()
        .filter(|module| present_keys.contains(module.as_str()))
        .cloned()
        .collect();
    match plan {
        "ucretsiz" => {
            if let Some(key) = kept_app.filter(|key| !key.is_empty()) {
                let app = catalog
                    .apps
                    .iter()
                    .find(|app| app.key == key)
                    .ok_or(PlanSetError::NoSuchApp)?;
                if app.edition != "community" {
                    return Err(PlanSetError::NotAFreeApp);
                }
                for module in &app.modules {
                    if present_keys.contains(module.as_str()) {
                        set.insert(module.clone());
                    }
                }
            }
            close(&mut set, present, false);
        }
        "standart" => {
            for module in present.iter().filter(|module| module.community) {
                set.insert(module.key.clone());
            }
            close(&mut set, present, false);
        }
        "kurumsal" => {
            for module in present {
                set.insert(module.key.clone());
            }
            close(&mut set, present, true);
        }
        _ => return Err(PlanSetError::Unknown),
    }
    Ok(set)
}

/// Add what the set does not run without. An enterprise dependency is added
/// only when the plan is the one that has enterprise.
fn close(set: &mut BTreeSet<String>, present: &[ModuleFact], allow_enterprise: bool) {
    let by_key: BTreeMap<&str, &ModuleFact> = present
        .iter()
        .map(|module| (module.key.as_str(), module))
        .collect();
    loop {
        let mut add = Vec::new();
        for key in set.iter() {
            let Some(fact) = by_key.get(key.as_str()) else {
                continue;
            };
            for dependency in &fact.depends_on {
                if set.contains(dependency) {
                    continue;
                }
                let Some(needed) = by_key.get(dependency.as_str()) else {
                    continue;
                };
                if !needed.community && !allow_enterprise {
                    continue;
                }
                add.push(dependency.clone());
            }
        }
        if add.is_empty() {
            break;
        }
        for key in add {
            set.insert(key);
        }
    }
}

pub use xlarge_platform::prices::{LABORATORY_PRO, LABORATORY_STANDARD};

/// The bundles a price line may name. A solution preset is not one of these.
pub fn declared_bundles() -> &'static [&'static str] {
    &[LABORATORY_STANDARD, LABORATORY_PRO]
}

/// Project supplies the portal's shared tasks. Quality is required by QC.
pub fn bundle_apps(bundle: &str) -> Option<BTreeSet<String>> {
    let mut apps = BTreeSet::from([
        "laboratory",
        "portal",
        "instruments",
        "esign",
        "sales",
        "stock",
        "invoice",
        "project",
    ]);
    match bundle {
        LABORATORY_STANDARD => {}
        LABORATORY_PRO => apps.extend([
            "accreditation",
            "eln",
            "qc",
            "quality",
            "stability",
            "refstd",
            "readiness",
        ]),
        _ => return None,
    }
    Some(apps.into_iter().map(str::to_owned).collect())
}

/// Why a price line does not name something this catalog sells.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceLineError {
    /// Both an app and a bundle, or neither.
    NamesOne,
    /// The app is not in the catalog.
    UnknownApp,
    /// The bundle is not declared.
    UnknownBundle,
}

/// A price line names a catalog app or a declared bundle, and only one.
pub fn price_line_ok(app: Option<&str>, bundle: Option<&str>) -> Result<(), PriceLineError> {
    let app = app.map(str::trim).filter(|text| !text.is_empty());
    let bundle = bundle.map(str::trim).filter(|text| !text.is_empty());
    match (app, bundle) {
        (Some(app), None) => {
            if catalog().apps.iter().any(|known| known.key == app) {
                Ok(())
            } else {
                Err(PriceLineError::UnknownApp)
            }
        }
        (None, Some(bundle)) => {
            if declared_bundles().contains(&bundle) {
                Ok(())
            } else {
                Err(PriceLineError::UnknownBundle)
            }
        }
        _ => Err(PriceLineError::NamesOne),
    }
}

/// The catalog's names and sentences as dictionary codes (`app.<key>.name`),
/// for the one dictionary the client reads.
pub fn words(language: &str) -> BTreeMap<String, String> {
    let catalog = catalog();
    let mut out = BTreeMap::new();
    for app in &catalog.apps {
        let (name, sentence) = match language {
            "tr" => (&app.name.tr, &app.sentence.tr),
            "de" => (&app.name.de, &app.sentence.de),
            _ => (&app.name.en, &app.sentence.en),
        };
        out.insert(format!("app.{}.name", app.key), name.clone());
        out.insert(format!("app.{}.sentence", app.key), sentence.clone());
    }
    out
}
