use super::*;

#[test]
fn a_takeout_cannot_grant_an_enterprise_module() {
    let mut manifests = modules::manifests().expect("manifests");
    let campaigns = manifests.iter_mut().find(|m| m.key == "campaigns").unwrap();
    campaigns.edition = Edition::Enterprise;
    let switched_on = vec!["campaigns".to_string(), "partners".into(), "absent".into()];
    let (granted, skipped) = grants(&manifests, &switched_on, |m| Free(None).gives(m));
    assert_eq!(granted, ["partners"]);
    assert_eq!(skipped.not_granted, ["absent", "campaigns"]);
    let free = Free(Some(BTreeSet::new()));
    let (granted, skipped) = grants(&manifests, &switched_on, |m| free.gives(m));
    assert!(granted.is_empty());
    assert_eq!(skipped.not_granted, ["absent", "campaigns", "partners"]);
}

/// The free list is read at boot and refused there when it names
/// something this build lacks, or a module without one it needs (spec
/// 084); empty is none, and a name twice is once.
#[test]
fn the_free_list_is_refused_at_boot_when_it_could_not_be_switched_on() {
    let manifests = modules::manifests().expect("manifests");
    for given in [None, Some(""), Some(" , ")] {
        assert_eq!(free_list(&manifests, given).expect("none"), None);
    }
    assert_eq!(
        free_list(&manifests, Some("partners, uom,products,uom")).expect("a list"),
        Some(vec!["partners".into(), "uom".into(), "products".into()])
    );
    let refused = free_list(&manifests, Some("partners,telepathy")).expect_err("unknown");
    assert_eq!(refused.code, "server.free_unknown");
    let refused = free_list(&manifests, Some("workspace")).expect_err("the platform's");
    assert_eq!(refused.code, "server.free_unknown");
    let refused = free_list(&manifests, Some("products")).expect_err("needs uom");
    assert_eq!(refused.code, "server.free_needs");
    assert_eq!(refused.params["needs"], "uom");
}

/// Plans replace the free list on a hosted server (spec 145, spec 146):
/// it is started with plans on and no price file, and prices are the
/// database list. A server of one's own still reads a free list, or none:
/// the self-host stack runs no plans and no price file.
#[test]
fn plans_replace_the_free_list_and_a_server_of_ones_own_runs_none() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let own = std::fs::read_to_string(root.join("deploy/docker-compose.yml"))
        .expect("the self-host stack");
    assert!(
        !own.contains("XLARGE_PLANS")
            && !own.contains("XLARGE_PRICES")
            && !own.contains("prices.toml"),
        "the self-host stack does not run plans"
    );
    assert!(!plans_or_free(None, None).expect("off"));
    assert!(!plans_or_free(Some("off"), Some("partners")).expect("off"));
    assert!(plans_or_free(Some("on"), None).expect("on"));
    assert!(!plans_or_free(Some(""), Some("")).expect("off"));
    assert_eq!(
        plans_or_free(Some("on"), Some("partners"))
            .expect_err("both")
            .code,
        "server.plans_replace_the_free_list"
    );
    assert_eq!(
        plans_or_free(Some("maybe"), None)
            .expect_err("neither")
            .code,
        "server.bad_plans"
    );
}

/// The record of the hosted service's sign-up says what `plans_or_free`
/// does: plans replace the free list there. It points at no hosted compose
/// file, because the hosted stacks are not kept in this repository.
#[test]
fn the_hosted_record_names_plans_and_no_compose_file_that_left() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let record = std::fs::read_to_string(
        root.join("docs/adr/0038-the-hosted-service-s-free-modules-and-sign-up.md"),
    )
    .expect("ADR 0038");
    assert!(
        record.contains("XLARGE_PLANS"),
        "ADR 0038 names the setting that replaces the free list"
    );
    assert!(
        !record.contains("deploy/hosted/compose.yml"),
        "ADR 0038 points at a compose file this repository does not hold"
    );
}

/// Every kind, the laboratory's included, and every bundle names a module
/// this build carries or one still to come; a module the build carries is
/// not in the list of those to come, so the line goes the day it arrives.
#[test]
fn every_kind_and_bundle_names_a_module_here_or_to_come() {
    let manifests = modules::manifests().expect("manifests");
    let here: BTreeSet<String> = manifests.iter().map(|m| m.key.clone()).collect();
    let coming: BTreeSet<String> = xlarge_vertical_presets::coming()
        .expect("coming")
        .into_iter()
        .map(|c| c.key)
        .collect();
    let mut wrong = Vec::new();
    for key in &coming {
        if here.contains(key) {
            wrong.push(format!("{key} is in this build and still listed as coming"));
        }
    }
    let presets = kinds()
        .expect("kinds")
        .into_iter()
        .chain(bundles().expect("bundles"));
    let mut named = BTreeSet::new();
    for preset in presets {
        for module in &preset.modules {
            named.insert(module.clone());
            if !here.contains(module) && !coming.contains(module) {
                wrong.push(format!(
                    "{} names {module}, neither here nor coming",
                    preset.key
                ));
            }
        }
    }
    for key in &coming {
        if !named.contains(key) {
            wrong.push(format!("{key} is coming and no kind or bundle names it"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// No kind but a vertical's own is given a module of that vertical's
/// group (spec 081), with everything its modules depend on. The
/// laboratory, which was given every community module, left the build
/// with its kind (spec 207 step 2.5); a vertical's build holds its own.
#[test]
fn no_kind_but_a_vertical_s_own_is_given_its_module() {
    let manifests = modules::manifests().expect("manifests");
    let mut wrong = Vec::new();
    for kind in kinds().expect("kinds") {
        let given = given(&manifests, &kind.modules);
        assert!(!given.is_empty(), "{} is given nothing", kind.key);
        if crate::kinds::own(&kind.key).is_some() {
            continue;
        }
        for key in given {
            let manifest = manifests.iter().find(|m| m.key == key).expect("a module");
            if a_vertical_s(manifest) {
                wrong.push(format!("{} is given {key}", kind.key));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every kind, and a workspace made as no kind, is given exactly the
/// modules pinned in `tests/fixtures/kind-grants.toml`, written down
/// before `customer_portal` stopped being filed under the laboratory's
/// group (spec 207 step 2.1): what decides a vertical's own modules reads
/// the kind registry's group, so moving a label kept every grant. The
/// laboratory's line, and its four modules, left with it (step 2.5); no
/// other kind's grant moved. A change here is a change to what a
/// workspace is given; the failure prints the whole list to pin in its
/// place.
#[test]
fn every_kind_is_given_the_modules_it_was_given_before_the_portal_left_the_laboratory() {
    let manifests = modules::manifests().expect("manifests");
    let mut now = String::from(
        "# The modules each kind is given, and a workspace made as no kind\n\
         # (`none`), in the build's order (spec 207 step 2.1).\n",
    );
    let mut lists: Vec<(String, Vec<String>)> = kinds()
        .expect("kinds")
        .into_iter()
        .map(|kind| {
            let granted = given(&manifests, &kind.modules);
            (kind.key, granted)
        })
        .collect();
    lists.push(("none".into(), given_to_no_kind(&manifests)));
    for (key, granted) in &lists {
        now.push_str(&format!("\n{key} = [\n"));
        for module in granted {
            now.push_str(&format!("    \"{module}\",\n"));
        }
        now.push_str("]\n");
    }
    let pinned: toml::Table =
        toml::from_str(include_str!("../../tests/fixtures/kind-grants.toml")).expect("pinned");
    let read: toml::Table = toml::from_str(&now).expect("now");
    assert_eq!(pinned, read, "pin this instead:\n{now}");
    let given_to = |key: &str| {
        lists
            .iter()
            .find(|(kind, _)| kind == key)
            .map(|(_, granted)| granted.clone())
            .unwrap_or_default()
    };
    assert!(
        given_to("none").iter().any(|m| m == "customer_portal"),
        "a workspace made as no kind keeps the portal"
    );
}

/// Every bundle gives exactly the modules pinned in
/// `tests/fixtures/bundle-grants.toml`, written down while the core's
/// `bundles.toml` still named the laboratory's modules (spec 207 step
/// 2.2): with the laboratory in the build, its `lims` bundle and what it
/// adds to `ebr` and `elogs` came from its own declaration and gave the
/// same. Since it left (step 2.5) `lims` is a vertical's build's, and
/// `ebr` and `elogs` give their core modules alone. The failure prints
/// the whole list to pin in its place.
#[test]
fn every_bundle_gives_the_modules_it_gave_before_the_laboratory_declared_its_own() {
    let manifests = modules::manifests().expect("manifests");
    let mut now = String::new();
    for bundle in bundles().expect("bundles") {
        now.push_str(&format!("\n{} = [\n", bundle.key));
        for module in given(&manifests, &bundle.modules) {
            now.push_str(&format!("    \"{module}\",\n"));
        }
        now.push_str("]\n");
    }
    let pinned: toml::Table =
        toml::from_str(include_str!("../../tests/fixtures/bundle-grants.toml")).expect("pinned");
    let read: toml::Table = toml::from_str(&now).expect("now");
    assert_eq!(pinned, read, "pin this instead:\n{now}");
}

/// A kind's modules come with what they depend on, in the order a
/// workspace takes them: a café's stock brings products, units and sales.
/// Every module says its own name and what it is for, in every
/// language, on the owner's Modules screen.
#[test]
fn every_module_has_a_name_and_says_what_it_is_for_in_every_language() {
    let manifests = modules::manifests().expect("manifests");
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = modules::dictionary(language).expect("a dictionary");
        let missing: Vec<String> = manifests
            .iter()
            .flat_map(|m| {
                [
                    format!("{}.module_name", m.key),
                    format!("{}.module_about", m.key),
                ]
            })
            .filter(|code| words.get(code).is_none())
            .collect();
        assert!(missing.is_empty(), "{language}: {missing:?}");
    }
}

#[test]
fn a_kind_is_given_what_its_modules_depend_on_in_the_build_s_order() {
    let manifests = modules::manifests().expect("manifests");
    let cafe = kinds()
        .expect("kinds")
        .into_iter()
        .find(|k| k.key == "cafe")
        .expect("a café");
    let given = given(&manifests, &cafe.modules);
    for needed in [
        "partners", "stock", "purchase", "products", "uom", "sales", "invoice", "pos",
    ] {
        assert!(
            given.iter().any(|k| k == needed),
            "a café without {needed}: {given:?}"
        );
    }
    let order: Vec<&String> = manifests.iter().map(|m| &m.key).collect();
    let at = |key: &String| order.iter().position(|k| *k == key).expect("in the build");
    assert!(given.windows(2).all(|w| at(&w[0]) < at(&w[1])), "{given:?}");
}

/// The front page's list and button for every kind come from here: the
/// kind's apps, each by its own name and an icon the client draws, the
/// kind's own app first, and a button whose words exist. Nothing on the
/// list is still to come (the company's decision). The five kinds the demo
/// seeds (spec 148) each have their sentence in the three languages.
#[test]
fn every_kind_offers_its_own_apps_and_button() {
    let manifests = modules::manifests().expect("manifests");
    let present: BTreeSet<&str> = manifests
        .iter()
        .filter(|m| m.edition == Edition::Community)
        .map(|m| m.key.as_str())
        .collect();
    let coming: BTreeSet<String> = xlarge_vertical_presets::coming()
        .expect("coming")
        .into_iter()
        .map(|row| row.key)
        .collect();
    let offers = front_offers().expect("offers");
    let presets = kinds().expect("kinds");
    // The words the client is served: the shell's, the kinds' own (spec
    // 207 step 2.1) and every module's, not the platform's alone.
    let dictionaries: Vec<(&str, serde_json::Value)> = xlarge_platform::i18n::LANGUAGES
        .iter()
        .map(|language| {
            (
                *language,
                modules::dictionary(language).expect("a dictionary"),
            )
        })
        .collect();
    let said = |language: &str, code: &str| -> String {
        dictionaries
            .iter()
            .find(|(known, _)| *known == language)
            .and_then(|(_, words)| words.get(code))
            .and_then(|value| value.as_str())
            .unwrap_or(code)
            .to_string()
    };
    assert_eq!(offers.len(), presets.len());
    // The build's own kinds first; the community build brings none since
    // the laboratory left (spec 207 step 2.5), so the presets' order.
    assert_eq!(
        offers.first().map(|offer| offer.key.as_str()),
        presets.first().map(|preset| preset.key.as_str())
    );
    // turkish-on-purpose: the button's own words, in the three languages, are what is measured.
    let buttons = [
        ("cafe", "Kafemi aç", "Open my café", "Mein Café öffnen"),
        (
            "workshop",
            "Atölyemi aç",
            "Open my workshop",
            "Meine Werkstatt öffnen",
        ),
        (
            "restaurant",
            "Restoranımı aç",
            "Open my restaurant",
            "Mein Restaurant öffnen",
        ),
        (
            "retail",
            "Mağazamı aç",
            "Open my shop",
            "Mein Geschäft öffnen",
        ),
        (
            "grocery",
            "Marketimi aç",
            "Open my grocery",
            "Mein Markt öffnen",
        ),
        (
            "pharmacy",
            "Eczanemi aç",
            "Open my pharmacy",
            "Meine Apotheke öffnen",
        ),
        (
            "hairdresser",
            "Kuaförümü aç",
            "Open my salon",
            "Mein Salon öffnen",
        ),
        (
            "general",
            "İşletmemi aç",
            "Open my business",
            "Mein Betrieb öffnen",
        ),
        (
            "manufacturing",
            "Demomu aç",
            "Open my demo",
            "Meine Demo öffnen",
        ),
        (
            "wholesale",
            "Demomu aç",
            "Open my demo",
            "Meine Demo öffnen",
        ),
        ("services", "Demomu aç", "Open my demo", "Meine Demo öffnen"),
        (
            "field_service",
            "Demomu aç",
            "Open my demo",
            "Meine Demo öffnen",
        ),
        (
            "construction",
            "Demomu aç",
            "Open my demo",
            "Meine Demo öffnen",
        ),
        (
            "consulting",
            "Demomu aç",
            "Open my demo",
            "Meine Demo öffnen",
        ),
        ("software", "Demomu aç", "Open my demo", "Meine Demo öffnen"),
    ];
    assert_eq!(buttons.len(), offers.len());
    for (preset, offer) in presets.iter().zip(&offers) {
        assert_eq!(offer.key, preset.key);
        let got: Vec<&str> = offer.apps.iter().map(|row| row.key.as_str()).collect();
        assert!(!got.is_empty(), "{}", preset.key);
        let mut seen_apps = BTreeSet::new();
        for key in &preset.modules {
            if !present.contains(key.as_str()) {
                continue;
            }
            let Some(app) = xlarge_catalog::apps::app_of(key) else {
                continue;
            };
            assert!(
                got.contains(&app),
                "{} names {key} and does not offer {app}",
                preset.key
            );
            seen_apps.insert(app);
        }
        assert_eq!(
            got.len(),
            seen_apps.len(),
            "{} lists an app twice",
            preset.key
        );
        let core: BTreeSet<&str> = xlarge_catalog::apps::catalog()
            .core
            .iter()
            .map(String::as_str)
            .collect();
        for row in &offer.apps {
            assert!(
                !coming.contains(&row.key) && !core.contains(row.key.as_str()),
                "{} lists {}",
                preset.key,
                row.key
            );
            assert_eq!(row.name, format!("app.{}.name", row.key));
            assert!(
                xlarge_catalog::icon::ALL.contains(&row.icon.as_str()),
                "{} icon {}",
                row.key,
                row.icon
            );
            assert_eq!(
                xlarge_catalog::apps::catalog()
                    .apps
                    .iter()
                    .find(|app| app.key == row.key)
                    .map(|app| app.edition.as_str()),
                Some("community"),
                "{}",
                row.key
            );
        }
        let (tr, en, de) = buttons
            .iter()
            .find(|(key, ..)| *key == preset.key.as_str())
            .map(|(_, tr, en, de)| (*tr, *en, *de))
            .expect("a button");
        assert_eq!(said("tr", &offer.button), tr);
        assert_eq!(said("en", &offer.button), en);
        assert_eq!(said("de", &offer.button), de);
        assert_eq!(offer.highlights.len(), 4, "{}", preset.key);
        for card in &offer.highlights {
            assert!(
                xlarge_catalog::icon::ALL.contains(&card.icon.as_str()),
                "{} icon {}",
                preset.key,
                card.icon
            );
        }
        for code in offer
            .highlights
            .iter()
            .flat_map(|card| [card.title.as_str(), card.sub.as_str()])
            .chain([offer.lead.as_str()])
        {
            for language in xlarge_platform::i18n::LANGUAGES {
                let said = said(language, code);
                assert_ne!(said, code, "{language} has no words for {code}");
                let lower = said.to_lowercase();
                // turkish-on-purpose: "later" is refused in the three languages the page speaks.
                assert!(
                    !lower.contains("yakında")
                        && !lower.contains("coming soon")
                        && !lower.contains("demnächst"),
                    "{code} promises later: {said}"
                );
            }
        }
    }
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = modules::dictionary(language).expect("a dictionary");
        for offer in &offers {
            for row in &offer.apps {
                let name = words.get(&row.name).and_then(|value| value.as_str());
                assert!(
                    name.is_some_and(|text| !text.is_empty()),
                    "{language} {}",
                    row.name
                );
            }
        }
    }
    let list = |key: &str| -> Vec<String> {
        offers
            .iter()
            .find(|offer| offer.key == key)
            .expect(key)
            .apps
            .iter()
            .map(|row| row.key.clone())
            .collect()
    };
    assert_ne!(list("workshop"), list("cafe"));
    assert_ne!(list("general"), list("workshop"));
    // The five kinds the demo seeds. The kind's own app leads; a general
    // business keeps the order its modules were written in.
    assert_eq!(list("cafe"), vec!["pos", "stock", "purchase"]);
    assert_eq!(list("retail").first().map(String::as_str), Some("pos"));
    assert_eq!(
        list("manufacturing").first().map(String::as_str),
        Some("manufacturing")
    );
    assert_eq!(
        list("services").first().map(String::as_str),
        Some("service")
    );
    assert_eq!(list("general"), vec!["stock", "sales", "purchase"]);
    for kind in xlarge_platform::agents::drafts::DEMO_KINDS {
        let offer = offers.iter().find(|offer| offer.key == kind).expect(kind);
        for language in xlarge_platform::i18n::LANGUAGES {
            for code in offer
                .highlights
                .iter()
                .flat_map(|card| [card.title.as_str(), card.sub.as_str()])
                .chain([offer.lead.as_str(), offer.button.as_str()])
            {
                let said = said(language, code);
                assert_ne!(said, code, "{language} has no words for {kind}'s {code}");
            }
        }
    }
}

#[test]
fn grants_keep_exactly_the_complete_branches_of_random_dependency_graphs() {
    // A fixed seed keeps a failing graph reproducible. Include cycles, shared
    // dependencies, unrelated roots and modules missing from this build.
    let mut state = 406_u32;
    let mut draw = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state >> 16
    };
    let mut manifests = modules::manifests().expect("manifests");
    manifests.truncate(12);
    let names: Vec<_> = (0..manifests.len()).map(|i| format!("m{i}")).collect();
    for (m, key) in manifests.iter_mut().zip(&names) {
        m.key = key.clone();
        m.edition = Edition::Community;
    }
    for _ in 0..512 {
        for m in &mut manifests {
            m.depends_on = names
                .iter()
                .filter(|key| **key != m.key && draw().is_multiple_of(10))
                .cloned()
                .collect();
            if draw().is_multiple_of(20) {
                m.depends_on.push("missing".into());
            }
        }
        let roots: Vec<_> = names
            .iter()
            .filter(|_| draw().is_multiple_of(3))
            .cloned()
            .collect();
        let allowed: BTreeSet<_> = names
            .iter()
            .filter(|_| !draw().is_multiple_of(4))
            .cloned()
            .collect();
        // Independent oracle: expand each root separately and keep its entire
        // branch only if every name is allowed.
        let mut expected = BTreeSet::new();
        for root in &roots {
            let mut branch = BTreeSet::from([root.clone()]);
            loop {
                let count = branch.len();
                for m in &manifests {
                    if branch.contains(&m.key) {
                        branch.extend(m.depends_on.iter().cloned());
                    }
                }
                if branch.len() == count {
                    break;
                }
            }
            if branch.is_subset(&allowed) {
                expected.extend(branch);
            }
        }
        let (live, refused) = grants(&manifests, &roots, |m| allowed.contains(&m.key));
        assert_eq!(live.into_iter().collect::<BTreeSet<_>>(), expected);
        for key in &roots {
            assert_eq!(refused.not_granted.contains(key), !expected.contains(key));
        }
    }
}

#[tokio::test]
async fn arrivals_refuse_a_switched_off_dependency() -> Result<()> {
    refused_arrival("off").await
}

#[tokio::test]
async fn arrivals_refuse_an_expired_dependency() -> Result<()> {
    refused_arrival("expired").await
}

/// A held-back module is not a missing dependency, whatever row it has, and
/// one with no row comes on the day it is offered where a kind needs it.
#[tokio::test]
async fn an_arrival_does_not_wait_for_a_dependency_held_back() -> Result<()> {
    for row in ["none", "live", "off"] {
        let db = a_bare_workspace().await?;
        // A private name keeps the server-wide hold out of concurrent tests.
        let key = format!("units_held_{row}");
        let manifests = with_units_named(&key)?;
        if row != "none" {
            entitlement::grant(&db, "acme", &key, None, None).await?;
        }
        if row == "off" {
            entitlement::revoke(&db, "acme", &key).await?;
        }
        let before = terms(&db, "acme").await?;
        entitlement::hold_back(&key, true);
        let wants = ["products".to_string()];
        let arrived = switch_arrivals(&db, "acme", &manifests, &Free(None), &wants).await;
        let again = switch_arrivals(&db, "acme", &manifests, &Free(None), &wants).await;
        entitlement::hold_back(&key, false);
        assert_eq!(arrived?, ["products"], "{row}");
        assert!(again?.is_empty(), "{row}");
        let mut after = terms(&db, "acme").await?;
        after.retain(|r| r[0] != "products");
        assert_eq!(after, before, "{row}");

        // Offered: what a kind names brings it, and a workspace of no kind is
        // given nothing.
        for (wants, brought) in [(&[][..], false), (&wants[..], row == "none")] {
            let offered = switch_arrivals(&db, "acme", &manifests, &Free(None), wants).await?;
            let expected: &[&str] = if brought { &[&key] } else { &[] };
            assert_eq!(offered, expected, "{row} {wants:?}");
        }
    }
    Ok(())
}

/// The build's modules, with `uom` under another name and needed by products.
fn with_units_named(key: &str) -> Result<Vec<ModuleManifest>> {
    let mut manifests = modules::manifests()?;
    for m in &mut manifests {
        match m.key.as_str() {
            "uom" => m.key = key.into(),
            "products" => m.depends_on = vec![key.into()],
            _ => (),
        }
    }
    Ok(manifests)
}

async fn refused_arrival(reason: &str) -> Result<()> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let key = format!("units_{reason}");
    let manifests = with_units_named(&key)?;
    let until = (reason == "expired").then_some(chrono::DateTime::UNIX_EPOCH);
    entitlement::grant(&db, "acme", &key, None, until).await?;
    if reason == "off" {
        entitlement::revoke(&db, "acme", &key).await?;
    }
    let log = xlarge_platform::test_support::log::read(tracing::Level::WARN);
    let wants = ["products".into(), "partners".into()];
    let arrived = switch_arrivals(&db, "acme", &manifests, &Free(None), &wants).await?;
    assert_eq!(arrived, ["partners"]);
    let rows = entitlement::list(&db, "acme").await?;
    assert!(rows.iter().any(|r| r.module == "products" && !r.enabled));
    assert!(
        log.text().contains("products") && log.text().contains(&key),
        "{}",
        log.text()
    );
    assert!(
        switch_arrivals(&db, "acme", &manifests, &Free(None), &wants)
            .await?
            .is_empty()
    );
    Ok(())
}

async fn a_bare_workspace() -> Result<Db> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::create(&db, acme("acme")).await?;
    Ok(db)
}

fn acme(key: &str) -> xlarge_platform::tenant::NewTenant {
    xlarge_platform::tenant::NewTenant {
        key: key.into(),
        name: "Acme".into(),
        timezone: None,
        base_currency: None,
        state: None,
    }
}

/// A hold is the server's, and is lifted one day: an arrival under it is not
/// written as switched off, however many times the server starts.
#[tokio::test]
async fn an_arrival_held_back_comes_on_the_day_it_is_offered() -> Result<()> {
    // Private names keep the server-wide hold out of concurrent tests.
    let (till, needy, off) = ("till_arriving", "till_needing_partners", "till_owner_off");
    // Nothing but the till needs it, so it waits with the till.
    let shelf = "shelf_of_the_till";
    let mut manifests = modules::manifests()?;
    for m in &mut manifests {
        match m.key.as_str() {
            "uom" => {
                m.key = till.into();
                m.depends_on = vec![shelf.into()];
            }
            "country" => m.key = shelf.into(),
            "currency" => {
                m.key = needy.into();
                m.depends_on = vec!["partners".into()];
            }
            "tax" => m.key = off.into(),
            _ => (),
        }
    }
    let db = a_bare_workspace().await?;
    for key in ["partners", off] {
        entitlement::grant(&db, "acme", key, None, None).await?;
        entitlement::revoke(&db, "acme", key).await?;
    }
    let wants = [till.to_string(), needy.into(), off.into()];
    for key in &wants {
        entitlement::hold_back(key, true);
    }
    for start in 1..=2 {
        let arrived = switch_arrivals(&db, "acme", &manifests, &Free(None), &wants).await?;
        assert!(arrived.is_empty(), "start {start}: {arrived:?}");
        let rows = entitlement::list(&db, "acme").await?;
        assert!(
            !rows
                .iter()
                .any(|r| [till, needy, shelf].contains(&r.module.as_str())),
            "start {start}: {rows:?}"
        );
    }
    for key in &wants {
        entitlement::hold_back(key, false);
    }
    let arrived = switch_arrivals(&db, "acme", &manifests, &Free(None), &wants).await?;
    assert_eq!(
        arrived.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from([shelf, till])
    );
    // What the owner switched off is still their answer, for the module and
    // for one that needs it.
    let rows = entitlement::list(&db, "acme").await?;
    for key in [needy, off, "partners"] {
        assert!(
            rows.iter().any(|r| r.module == key && !r.enabled),
            "{key}: {rows:?}"
        );
    }
    Ok(())
}

fn holding_the_till(walk: &str) -> bool {
    crate::walk_helpers::holding_the_till(&format!("workspace::tests::{walk}"))
}

/// Every grant of a workspace but the day it was written.
async fn terms(db: &Db, key: &str) -> Result<Vec<serde_json::Value>> {
    Ok(entitlement::list(db, key)
        .await?
        .into_iter()
        .map(|r| serde_json::json!([r.module, r.enabled, r.note, r.until, r.read_only]))
        .collect())
}

async fn start(db: &Db, key: &str) -> Result<()> {
    crate::schema_command(db, Some(key.into()), false).await?;
    Ok(())
}

async fn takeout_of(db: &Db) -> Result<String> {
    xlarge_platform::tenant::export(db, &xlarge_platform::files::Store::in_memory(), "acme").await
}

/// Restore as `copy`, and answer what the operator is told was not granted.
async fn copied(db: &Db, takeout: &str) -> Result<Vec<String>> {
    let store = xlarge_platform::files::Store::in_memory();
    let (_, told) = crate::restore(db, &store, "copy", "Copy", takeout, "move").await?;
    Ok(told)
}

#[tokio::test]
async fn a_cafe_and_its_copy_have_the_till_on_the_day_it_is_offered() -> Result<()> {
    if !holding_the_till("a_cafe_and_its_copy_have_the_till_on_the_day_it_is_offered") {
        return Ok(());
    }
    let db = Db::in_memory().await?;
    crate::provision_as(&db, acme("acme"), Some("cafe"), None).await?;
    start(&db, "acme").await?;
    start(&db, "acme").await?;
    copied(&db, &takeout_of(&db).await?).await?;
    start(&db, "copy").await?;
    for key in ["acme", "copy"] {
        assert_eq!(the_till(&db, key).await?, None, "{key}");
    }

    entitlement::hold_back("pos", false);
    for key in ["acme", "copy"] {
        start(&db, key).await?;
        assert!(entitlement::live(&db, key).await?.contains("pos"), "{key}");
    }
    assert_eq!(terms(&db, "copy").await?, terms(&db, "acme").await?);
    Ok(())
}

/// A workspace of no kind has the till and loyalty, which needs it: both come
/// back as they were, and the till is still not offered here.
#[tokio::test]
async fn a_takeout_carries_the_terms_of_a_till_held_back() -> Result<()> {
    if !holding_the_till("a_takeout_carries_the_terms_of_a_till_held_back") {
        return Ok(());
    }
    let db = Db::in_memory().await?;
    crate::provision_as(&db, acme("acme"), None, None).await?;
    let until = "2099-01-01T00:00:00Z".parse().expect("a day");
    entitlement::grant(&db, "acme", "pos", Some("till trial".into()), Some(until)).await?;
    entitlement::mark_read_only(&db.platform().await?, "acme", &["pos".into()]).await?;
    assert!(
        entitlement::list(&db, "acme")
            .await?
            .iter()
            .any(|r| r.module == "loyalty" && r.is_live())
    );

    let told = copied(&db, &takeout_of(&db).await?).await?;
    assert_eq!(told, ["pos"], "the operator is told it is held back here");
    start(&db, "copy").await?;
    assert_eq!(terms(&db, "copy").await?, terms(&db, "acme").await?);
    let live = entitlement::live(&db, "copy").await?;
    assert_eq!(live, entitlement::live(&db, "acme").await?);
    assert!(!live.contains("pos"));

    entitlement::hold_back("pos", false);
    start(&db, "copy").await?;
    let rows = entitlement::list(&db, "copy").await?;
    let till = rows.iter().find(|r| r.module == "pos").expect("the till");
    assert!(till.is_live() && till.read_only);
    assert_eq!(till.note.as_deref(), Some("till trial"));
    assert_eq!(till.until, Some(until));
    Ok(())
}

#[tokio::test]
async fn a_till_that_ended_or_was_switched_off_under_a_hold_stays_off_in_the_copy() -> Result<()> {
    if !holding_the_till("a_till_that_ended_or_was_switched_off_under_a_hold_stays_off_in_the_copy")
    {
        return Ok(());
    }
    for ended in [true, false] {
        let db = Db::in_memory().await?;
        crate::provision_as(&db, acme("acme"), Some("cafe"), None).await?;
        let until = ended.then_some(chrono::DateTime::UNIX_EPOCH);
        entitlement::grant(&db, "acme", "pos", Some("till trial".into()), until).await?;
        if !ended {
            entitlement::revoke(&db, "acme", "pos").await?;
        }
        // Loyalty needs the till, and worked here without it.
        entitlement::grant(&db, "acme", "loyalty", None, None).await?;
        copied(&db, &takeout_of(&db).await?).await?;
        assert!(entitlement::live(&db, "copy").await?.contains("loyalty"));
        entitlement::hold_back("pos", false);
        start(&db, "copy").await?;
        entitlement::hold_back("pos", true);
        let rows = entitlement::list(&db, "copy").await?;
        let till = rows.iter().find(|r| r.module == "pos").expect("the till");
        assert!(!till.is_live(), "{till:?}");
        assert_eq!(till.note.as_deref(), Some("till trial"));
        assert_eq!(till.until, until);
    }
    Ok(())
}

/// A takeout that left the held-back till out, or that lists no modules at
/// all, says nothing of its terms, so none are made up. Loyalty, which needs
/// it, works as it did at the source, and the till is the owner's to switch on
/// once it is offered.
#[tokio::test]
async fn an_older_takeout_without_the_till_keeps_loyalty_and_makes_up_no_grant() -> Result<()> {
    if !holding_the_till("an_older_takeout_without_the_till_keeps_loyalty_and_makes_up_no_grant") {
        return Ok(());
    }
    let source = Db::in_memory().await?;
    crate::provision_as(&source, acme("acme"), None, None).await?;
    let takeout = takeout_of(&source).await?;
    let (first, rest) = takeout.split_once('\n').expect("a first line");
    for lists in [true, false] {
        entitlement::hold_back("pos", true);
        let mut header: serde_json::Value = serde_json::from_str(first).expect("the header");
        if !lists {
            let header = header.as_object_mut().expect("the header");
            header
                .retain(|key, _| !["switchedOn", "switchedOff", "grants"].contains(&key.as_str()));
        }
        assert!(!header.to_string().contains("\"pos\""));
        let db = Db::in_memory().await?;
        let told = copied(&db, &format!("{header}\n{rest}")).await?;
        assert!(told.is_empty(), "{told:?}");
        for held in [true, false] {
            entitlement::hold_back("pos", held);
            start(&db, "copy").await?;
            assert_eq!(the_till(&db, "copy").await?, None, "{lists} {held}");
            assert!(entitlement::live(&db, "copy").await?.contains("loyalty"));
        }
        called(&db, "copy", "workspace.switch_on", "pos").await?;
        assert!(entitlement::live(&db, "copy").await?.contains("pos"));
    }
    Ok(())
}

/// The till's row as it is stored, the day it was written included.
async fn the_till(db: &Db, key: &str) -> Result<Option<String>> {
    Ok(entitlement::list(db, key)
        .await?
        .iter()
        .find(|row| row.module == "pos")
        .map(|row| serde_json::json!(row).to_string()))
}

/// The answer of one of the owner's actions on the Modules screens.
async fn called(db: &Db, key: &str, action: &str, id: &str) -> Result<serde_json::Value> {
    let ctx = Ctx::system(db, &xlarge_platform::files::Store::in_memory(), key).await?;
    let input = match id {
        "" => serde_json::json!({}),
        id => serde_json::json!({ "id": id }),
    };
    modules::registry()?.call(&ctx, action, input).await
}

/// Loyalty with what sales needs and neither the till nor stock: no start
/// adds a row, whatever the server offers and whatever is missing.
#[tokio::test]
async fn a_workspace_of_no_kind_is_given_nothing_at_a_start() -> Result<()> {
    if !holding_the_till("a_workspace_of_no_kind_is_given_nothing_at_a_start") {
        return Ok(());
    }
    let db = Db::in_memory().await?;
    crate::provision_as(&db, acme("acme"), None, None).await?;
    let sells = ["partners", "products", "sales", "loyalty"];
    let settles = ["uom", "tax", "currency"];
    for kept in [[&sells[..], &settles[..]].concat(), sells.to_vec()] {
        entitlement::hold_back("pos", true);
        db.platform()
            .await?
            .conn()
            .query("DELETE entitlement WHERE tenant = 'acme' AND module NOT IN $kept")
            .bind((
                "kept",
                kept.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
            ))
            .await?
            .check()?;
        let before = terms(&db, "acme").await?;
        assert_eq!(before.len(), kept.len());
        for held in [true, true, false] {
            entitlement::hold_back("pos", held);
            start(&db, "acme").await?;
            assert_eq!(terms(&db, "acme").await?, before, "held: {held}");
        }
    }
    Ok(())
}

/// A workspace that is open for business and has no module.
async fn an_empty_workspace() -> Result<Db> {
    let db = Db::in_memory().await?;
    crate::provision_as(&db, acme("acme"), Some("services"), None).await?;
    db.platform()
        .await?
        .conn()
        .query("DELETE entitlement WHERE tenant = 'acme'")
        .await?
        .check()?;
    Ok(db)
}

/// The till's row before the owner switches anything: none, or a limited one
/// that is live, was switched off, or has ended.
async fn with_a_till(db: &Db, row: &str) -> Result<()> {
    if row == "none" {
        return Ok(());
    }
    let until = match row {
        "ended" => chrono::DateTime::UNIX_EPOCH,
        _ => "2099-01-01T00:00:00Z".parse().expect("a day"),
    };
    entitlement::grant(db, "acme", "pos", Some("till trial".into()), Some(until)).await?;
    if row != "ended" {
        entitlement::mark_read_only(&db.platform().await?, "acme", &["pos".into()]).await?;
    }
    if row == "off" {
        entitlement::revoke(db, "acme", "pos").await?;
    }
    Ok(())
}

/// Loyalty, a demo's selection, a kind, a bundle and everything at once leave
/// the row of a held-back till as it is, and still do when the hold is over.
#[tokio::test]
async fn no_switch_writes_the_row_of_a_till_held_back() -> Result<()> {
    if !holding_the_till("no_switch_writes_the_row_of_a_till_held_back") {
        return Ok(());
    }
    for row in ["none", "live", "off", "ended"] {
        entitlement::hold_back("pos", true);
        let db = an_empty_workspace().await?;
        with_a_till(&db, row).await?;
        let before = the_till(&db, "acme").await?;
        for (action, id, brings) in [
            ("workspace.switch_on", "loyalty", "loyalty"),
            ("demo", "loyalty", "sales"),
            ("workspace.apply", "kind.cafe", "purchase"),
            ("workspace.apply", "bundle.erp", "invoice"),
            ("workspace.everything_on", "", "repair"),
        ] {
            if action == "demo" {
                let store = xlarge_platform::files::Store::in_memory();
                let ctx = Ctx::system(&db, &store, "acme").await?;
                add_to_demo(&ctx, &owner_modules(&db, &[id.into()]).await?).await?;
            } else {
                called(&db, "acme", action, id).await?;
            }
            assert!(
                entitlement::live(&db, "acme").await?.contains(brings),
                "{action} {id}"
            );
            assert_eq!(the_till(&db, "acme").await?, before, "{row}: {action} {id}");
            if id == "loyalty" {
                // Only the till needs stock, which waits with it.
                assert!(!entitlement::live(&db, "acme").await?.contains("stock"));
            }
        }
        entitlement::hold_back("pos", false);
        start(&db, "acme").await?;
        if row == "none" {
            assert!(
                entitlement::live(&db, "acme").await?.contains("pos"),
                "a café's"
            );
        } else {
            assert_eq!(the_till(&db, "acme").await?, before, "{row}");
        }
    }
    Ok(())
}

/// A plan that covers the till leaves the row of a held-back one as it is.
#[tokio::test]
async fn a_plan_leaves_the_row_of_a_till_held_back() -> Result<()> {
    if !holding_the_till("a_plan_leaves_the_row_of_a_till_held_back") {
        return Ok(());
    }
    let target = [
        "partners", "products", "uom", "tax", "currency", "sales", "stock", "pos",
    ]
    .map(String::from)
    .into();
    for row in ["none", "live", "off", "ended"] {
        let db = an_empty_workspace().await?;
        with_a_till(&db, row).await?;
        let before = the_till(&db, "acme").await?;
        let id = xlarge_platform::db::TenantId::parse("acme")?;
        let handle = db.tenant_as_server(&id).await?;
        settle(&db.platform().await?, &handle, "acme", &target).await?;
        assert!(entitlement::live(&db, "acme").await?.contains("stock"));
        assert_eq!(the_till(&db, "acme").await?, before, "{row}");
    }
    Ok(())
}

/// The console gives loyalty where the till is held back, whether the till is
/// free here or paid, and leaves the till's row as it is.
#[tokio::test]
async fn the_console_gives_loyalty_beside_a_till_held_back() -> Result<()> {
    if !holding_the_till("the_console_gives_loyalty_beside_a_till_held_back") {
        return Ok(());
    }
    for paid in [&["loyalty", "pos"][..], &["loyalty"]] {
        let db = an_empty_workspace().await?;
        with_a_till(&db, "off").await?;
        let before = the_till(&db, "acme").await?;
        entitlement::keep_free(&db, Some(&all_but(paid)?)).await?;
        let store = xlarge_platform::files::Store::in_memory();
        let console = Ctx::system(&db, &store, "acme")
            .await?
            .acting_for("console", "7")?;
        let given = modules::registry()?
            .call(
                &console,
                "workspace.give",
                serde_json::json!({ "id": "loyalty" }),
            )
            .await?;
        let live = entitlement::live(&db, "acme").await?;
        assert!(
            live.contains("loyalty") && live.contains("sales"),
            "{given}"
        );
        assert!(!live.contains("stock"), "{given}");
        assert_eq!(the_till(&db, "acme").await?, before, "{paid:?}");
    }
    Ok(())
}

/// A free list of every community module but these.
fn all_but(paid: &[&str]) -> Result<Vec<String>> {
    Ok(given_to_no_kind(&modules::manifests()?)
        .into_iter()
        .filter(|key| !paid.contains(&key.as_str()))
        .collect())
}

/// A café's screen says that the till is not offered here, before and after
/// the kind is applied and where the till is paid, and nobody can ask for it.
#[tokio::test]
async fn a_kind_s_screen_promises_no_till_held_back() -> Result<()> {
    if !holding_the_till("a_kind_s_screen_promises_no_till_held_back") {
        return Ok(());
    }
    let db = an_empty_workspace().await?;
    for step in ["new", "applied", "paid"] {
        match step {
            "applied" => {
                called(&db, "acme", "workspace.apply", "kind.cafe").await?;
            }
            "paid" => entitlement::keep_free(&db, Some(&all_but(&["pos"])?)).await?,
            _ => (),
        }
        let shown = called(&db, "acme", "workspace.preset", "kind.cafe").await?;
        let rows = shown["modules"].as_array().expect("rows");
        let till = rows
            .iter()
            .find(|row| row["id"] == "pos")
            .expect("the till");
        assert_eq!(till["state"], "not_offered", "{step}");
        let added = rows.iter().filter(|row| row["state"] == "added").count();
        assert_eq!(shown["preset"]["adds"], added, "{step}");
        assert_eq!(added > 0, step == "new", "{step}: {shown}");
    }
    let refused = called(&db, "acme", "workspace.ask_for", "pos").await;
    assert_eq!(refused.expect_err("not offered").code, NOT_OFFERED);
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = modules::dictionary(language)?;
        assert!(
            words.get("workspace.preset_state.not_offered").is_some(),
            "{language}"
        );
    }
    Ok(())
}

/// The screen offers no switch for what the server holds back and says why;
/// the action refuses it with the same words.
#[tokio::test]
async fn the_modules_screen_does_not_offer_a_till_held_back() -> Result<()> {
    if !holding_the_till("the_modules_screen_does_not_offer_a_till_held_back") {
        return Ok(());
    }
    let db = a_bare_workspace().await?;
    let store = xlarge_platform::files::Store::in_memory();
    let registry = modules::registry()?;
    let ctx = Ctx::system(&db, &store, "acme").await?;
    let one = async |id: &str| -> Result<serde_json::Value> {
        let answer = registry
            .call(&ctx, "workspace.module", serde_json::json!({ "id": id }))
            .await?;
        Ok(answer["module"].clone())
    };
    let till = one("pos").await?;
    assert_eq!(till["mayOn"], false, "{till}");
    let why = till["about"].as_str().expect("a sentence");
    let brings = one("loyalty").await?["alsoOn"].to_string();
    assert!(
        !brings.contains("pos.") && brings.contains("sales."),
        "{brings}"
    );

    let switch = serde_json::json!({ "id": "pos" });
    let refused = registry
        .call(&ctx, "workspace.switch_on", switch)
        .await
        .expect_err("the server does not offer it");
    assert_eq!(refused.code, why);
    assert!(entitlement::list(&db, "acme").await?.is_empty());
    for language in xlarge_platform::i18n::LANGUAGES {
        assert!(
            modules::dictionary(language)?.get(why).is_some(),
            "{language}"
        );
    }

    entitlement::hold_back("pos", false);
    let till = one("pos").await?;
    assert_eq!(till["mayOn"], true, "{till}");
    assert_eq!(till["about"], "pos.module_about");
    Ok(())
}
