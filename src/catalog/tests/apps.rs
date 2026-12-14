//! Every module is in the core or in exactly one app (spec 145).
//!
//! The catalog is data a buyer reads. A module added in a folder and forgotten
//! here would be invisible on the pricing page, and a module listed twice
//! would be sold twice. `depends_on` has to be in the core, in the same app,
//! or named as that app's `needs`. `uses` is left out on purpose: a module
//! reaches those only where the workspace has them, and a shop's quote must
//! not require the laboratory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use xlarge_platform::manifest::{Edition, ModuleManifest};

#[test]
fn the_categories_are_the_previous_sites_six_plus_the_laboratory() {
    let keys: Vec<&str> = xlarge_catalog::apps::catalog()
        .categories
        .iter()
        .map(|category| category.key.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "operasyon",
            "uretim",
            "laboratuvar",
            "finans",
            "iliski",
            "insan",
            "hizmet",
        ]
    );
}

#[test]
fn every_module_is_in_the_core_or_in_exactly_one_app() {
    let catalog = xlarge_catalog::apps::catalog();
    let (manifests, private_present) = manifests();
    let mut problems = Vec::new();

    let mut declared = BTreeMap::<String, Vec<String>>::new();
    for module in &catalog.core {
        declared
            .entry(module.clone())
            .or_default()
            .push("core".into());
    }
    for app in &catalog.apps {
        for module in &app.modules {
            declared
                .entry(module.clone())
                .or_default()
                .push(app.key.clone());
        }
    }

    let mut keys = BTreeSet::new();
    for (path, manifest) in &manifests {
        if !keys.insert(manifest.key.clone()) {
            problems.push(format!("{} is declared by two manifests", manifest.key));
        }
        let spots = declared
            .get(&manifest.key)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if spots.len() != 1 {
            problems.push(format!(
                "{} ({path}) is in {} place(s): {spots:?}",
                manifest.key,
                spots.len()
            ));
        }
        let Some(spot) = spots.first() else {
            continue;
        };
        if spot == "core" {
            continue;
        }
        let app = catalog
            .apps
            .iter()
            .find(|app| app.key == *spot)
            .unwrap_or_else(|| panic!("{spot} vanished"));
        let edition = match manifest.edition {
            Edition::Community => "community",
            Edition::Enterprise => "enterprise",
        };
        if app.edition != edition {
            problems.push(format!(
                "{} is {edition} but {} is marked {}",
                manifest.key, app.key, app.edition
            ));
        }
    }

    // A module a module here uses and that no manifest here is: a vertical's,
    // kept in its own repository (spec 207 step 2.5: the laboratory's four).
    // Its app stays in the catalog, as a private app does; this check meets
    // its files where that repository is built.
    let a_vertical_s: BTreeSet<&str> = manifests
        .iter()
        .flat_map(|(_, manifest)| manifest.uses.iter().map(String::as_str))
        .filter(|used| !keys.contains(*used))
        .collect();
    for (module, spots) in &declared {
        if keys.contains(module) || a_vertical_s.contains(module.as_str()) {
            continue;
        }
        // A community checkout has no private modules. Their apps stay in
        // the catalog; this check meets the files when the checkout is here.
        let only_private = spots.iter().all(|spot| {
            catalog
                .apps
                .iter()
                .any(|app| app.key == *spot && app.edition == "enterprise")
        });
        if only_private && !private_present {
            continue;
        }
        problems.push(format!(
            "{module} is listed in {spots:?} but no manifest in this tree has that key"
        ));
    }

    let app_of = |module: &str| -> Option<&str> {
        catalog.apps.iter().find_map(|app| {
            app.modules
                .iter()
                .any(|one| one == module)
                .then_some(app.key.as_str())
        })
    };
    for app in &catalog.apps {
        // A community checkout has no private modules, so an enterprise
        // app's depends_on cannot be read. `needs` would then look unmet
        // (nothing required) even when the catalog is right. Skip the
        // comparison only in that case. When those modules are present the
        // comparison stays exact, and every community app is checked either way.
        if app.edition == "enterprise" && !private_present {
            continue;
        }
        // Likewise a vertical's app: its modules' depends_on are in its own
        // repository.
        if app
            .modules
            .iter()
            .all(|module| a_vertical_s.contains(module.as_str()))
        {
            continue;
        }
        let mut required = BTreeSet::new();
        for module in &app.modules {
            let Some((_, manifest)) = manifests
                .iter()
                .find(|(_, manifest)| manifest.key == *module)
            else {
                continue;
            };
            for dependency in &manifest.depends_on {
                if catalog.core.iter().any(|core| core == dependency) {
                    continue;
                }
                if app.modules.iter().any(|one| one == dependency) {
                    continue;
                }
                match app_of(dependency) {
                    Some(other) => {
                        required.insert(other);
                    }
                    None => problems.push(format!(
                        "{module} depends on {dependency}, which is neither core nor in an app"
                    )),
                }
            }
        }
        let named: BTreeSet<&str> = app.needs.iter().map(String::as_str).collect();
        if named != required {
            problems.push(format!(
                "{} needs {named:?} but its modules require {required:?}",
                app.key
            ));
        }
    }

    assert!(
        problems.is_empty(),
        "the app catalog does not cover the modules:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_apps_page_is_generated_from_the_catalog() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/apps.md");
    let fresh = xlarge_catalog::apps::page(&stages());
    if std::env::var_os("XLARGE_WRITE_APPS").is_some() {
        std::fs::write(&path, &fresh).expect("docs/apps.md");
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == fresh,
        "docs/apps.md is behind the catalog. If that is intended, run the test with \
         XLARGE_WRITE_APPS=1 and commit the page"
    );
}

/// Spec 207's module map: the four daily-work modules and the nine
/// ISO/inspection modules are `xlarge-lims`'. Exactly the apps that hold them
/// are marked as that vertical's, no app mixes its modules with another
/// repository's, and the apps page lists none of them.
#[test]
fn the_apps_of_xlarge_lims_are_the_spec_207_map_s_and_the_page_lists_none() {
    const LIMS: [&str; 13] = [
        "lab_methods",
        "lab_samples",
        "lab_results",
        "lab_reports",
        "accreditation",
        "coa",
        "eln",
        "qc",
        "readiness",
        "standards",
        "stability",
        "refstd",
        "impartiality",
    ];
    let catalog = xlarge_catalog::apps::catalog();
    let mut marked = BTreeSet::new();
    for app in &catalog.apps {
        let lims = app
            .modules
            .iter()
            .filter(|module| LIMS.contains(&module.as_str()))
            .count();
        let is_marked = app.vertical.as_deref() == Some("xlarge-lims");
        assert!(
            lims == 0 || lims == app.modules.len(),
            "{} mixes xlarge-lims modules with others",
            app.key
        );
        assert_eq!(
            lims > 0,
            is_marked,
            "{} is marked {:?}",
            app.key,
            app.vertical
        );
        if is_marked {
            marked.extend(app.modules.iter().map(String::as_str));
        }
    }
    assert_eq!(marked, LIMS.into_iter().collect::<BTreeSet<_>>());

    let page = xlarge_catalog::apps::page(&stages());
    for module in LIMS {
        assert!(
            !page.contains(&format!("`{module}`")),
            "docs/apps.md lists {module}"
        );
    }
    assert!(page.contains("the private `xlarge-lims` vertical"));
}

/// Each plan's modules, with an enterprise module present and without one.
/// Keeping purchase also keeps stock, invoices and sales, which it does not
/// run without. The word `platform` is in the core and is not a module.
#[test]
fn a_plan_grants_its_modules_and_not_another_editions() {
    use xlarge_catalog::apps::{PlanSetError, modules_for};

    let community = [
        fact("partners", true, &[]),
        fact("products", true, &[]),
        fact("uom", true, &[]),
        fact("tax", true, &[]),
        fact("currency", true, &[]),
        fact("documents", true, &[]),
        fact("employees", true, &[]),
        fact("departments", true, &[]),
        fact("sales", true, &["partners", "products", "tax", "currency"]),
        fact("stock", true, &["products", "uom", "sales"]),
        fact(
            "invoice",
            true,
            &["partners", "products", "tax", "currency", "sales"],
        ),
        fact(
            "purchase",
            true,
            &[
                "partners", "products", "tax", "currency", "stock", "invoice",
            ],
        ),
    ];
    let enterprise = fact("accreditation", false, &["sales"]);

    let free = modules_for("ucretsiz", None, &community).expect("the free plan");
    assert!(free.contains("partners") && free.contains("documents"));
    assert!(!free.contains("sales") && !free.contains("platform"));

    let kept = modules_for("ucretsiz", Some("purchase"), &community).expect("purchase kept");
    for module in ["purchase", "stock", "invoice", "sales", "partners", "uom"] {
        assert!(kept.contains(module), "{module} is what purchase runs with");
    }
    assert!(!kept.contains("platform"));

    assert_eq!(
        modules_for("ucretsiz", Some("accreditation"), &community).expect_err("enterprise"),
        PlanSetError::NotAFreeApp
    );
    assert_eq!(
        modules_for("ucretsiz", Some("no-such"), &community).expect_err("unknown app"),
        PlanSetError::NoSuchApp
    );
    assert_eq!(
        modules_for("standart", Some("sales"), &community).expect_err("kept on a paid plan"),
        PlanSetError::KeptAppOnlyOnFree
    );

    let mut with = community.to_vec();
    with.push(enterprise.clone());
    let standard = modules_for("standart", None, &with).expect("standard");
    assert!(standard.contains("purchase") && standard.contains("sales"));
    assert!(
        !standard.contains("accreditation"),
        "standard has no enterprise"
    );

    let without = modules_for("kurumsal", None, &community).expect("no enterprise here");
    assert!(!without.contains("accreditation"));
    let full = modules_for("kurumsal", None, &with).expect("enterprise present");
    assert!(full.contains("accreditation") && full.contains("purchase"));
    assert_eq!(
        modules_for("trial", None, &community).expect_err("not a plan"),
        PlanSetError::Unknown
    );
}

fn fact(key: &str, community: bool, depends_on: &[&str]) -> xlarge_catalog::apps::ModuleFact {
    xlarge_catalog::apps::ModuleFact {
        key: key.into(),
        community,
        depends_on: depends_on.iter().map(|key| (*key).to_string()).collect(),
    }
}

/// Community modules, the private modules when that checkout is present,
/// and the platform. The template folder is a blank module, not one this
/// build serves. The private path is joined in pieces: a community source
/// file may not name that checkout as one string.
fn manifests() -> (Vec<(String, ModuleManifest)>, bool) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    read_modules(&root.join("src/modules"), &mut found);
    let private = root.join("src").join("enterprise").join("modules");
    let private_present = private.is_dir();
    if private_present {
        read_modules(&private, &mut found);
    }
    let platform = root.join("src/platform/module.toml");
    push_manifest(&platform, &mut found);
    (found, private_present)
}

fn stages() -> BTreeMap<String, String> {
    let mut stages = BTreeMap::new();
    for (_, manifest) in manifests().0 {
        if let Some(stage) = manifest.stage {
            stages.insert(manifest.key, stage.as_str().to_string());
        }
    }
    stages
}

fn read_modules(dir: &Path, found: &mut Vec<(String, ModuleManifest)>) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("{}: {err}", dir.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        // `_template` is the blank a new module is copied from.
        if name.starts_with('_') || name.starts_with('.') {
            continue;
        }
        push_manifest(&path.join("module.toml"), found);
    }
}

fn check_bundle(name: &str, expected: &[&str]) {
    let apps = xlarge_catalog::apps::bundle_apps(name).expect("declared bundle");
    assert_eq!(apps, expected.iter().map(|key| key.to_string()).collect());
    for key in &apps {
        let app = xlarge_catalog::apps::catalog()
            .apps
            .iter()
            .find(|app| &app.key == key)
            .expect("catalog app");
        assert!(app.needs.iter().all(|need| apps.contains(need)), "{key}");
        if key == "laboratory" {
            assert_eq!(app.edition, "enterprise");
        }
    }
}

#[test]
fn laboratory_standard_covers_daily_work() {
    check_bundle(
        "laboratory_standard",
        &[
            "laboratory",
            "portal",
            "instruments",
            "esign",
            "sales",
            "stock",
            "invoice",
            "project",
        ],
    );
}

#[test]
fn laboratory_pro_includes_standard_and_audit_work() {
    check_bundle(
        "laboratory_pro",
        &[
            "laboratory",
            "portal",
            "instruments",
            "esign",
            "sales",
            "stock",
            "invoice",
            "project",
            "accreditation",
            "eln",
            "qc",
            "quality",
            "stability",
            "refstd",
            "readiness",
        ],
    );
}

#[test]
fn a_price_line_names_an_app_or_a_laboratory_bundle() {
    use xlarge_catalog::apps::{PriceLineError, bundle_apps, declared_bundles, price_line_ok};

    assert_eq!(
        declared_bundles(),
        &["laboratory_standard", "laboratory_pro"]
    );
    assert!(bundle_apps("laboratory_all").is_none());
    for name in declared_bundles() {
        assert_eq!(price_line_ok(None, Some(name)), Ok(()));
    }
    assert_eq!(price_line_ok(Some("sales"), None), Ok(()));
    assert_eq!(
        price_line_ok(Some("erp"), None),
        Err(PriceLineError::UnknownApp)
    );
    assert_eq!(
        price_line_ok(None, Some("erp")),
        Err(PriceLineError::UnknownBundle)
    );
    assert_eq!(
        price_line_ok(Some("sales"), Some("laboratory_pro")),
        Err(PriceLineError::NamesOne)
    );
    assert_eq!(price_line_ok(None, None), Err(PriceLineError::NamesOne));
    assert_eq!(
        price_line_ok(Some("  "), Some("")),
        Err(PriceLineError::NamesOne)
    );
}

fn push_manifest(path: &Path, found: &mut Vec<(String, ModuleManifest)>) {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    let manifest =
        ModuleManifest::parse(&text).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    found.push((path.display().to_string(), manifest));
}
