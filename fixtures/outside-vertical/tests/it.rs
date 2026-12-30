//! A vertical outside the workspace reaches every seam it needs (spec 207
//! step 2.3): its module through `ExtraModule`, its kind, home screen and
//! bundle through the kind registry, its scales through the readings port,
//! its printed marks through the report port, and its schema through the
//! platform's test composition helper, beside core modules only.
//!
//! The server keeps one module list, one kind set and one wiring per port
//! for the process, so every test starts with the same `prepared`.

use xlarge_platform::compose::compose;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::files::Store;
use xlarge_platform::tenant::{self, NewTenant};

/// What the binary does before `serve_with`, and what `serve_with` itself
/// installs.
fn prepared() {
    outside_vertical::prepare();
    xlarge::extras::install(outside_vertical::EXTRAS);
}

/// A workspace with the platform's own schema, the core's partners and this
/// vertical's hives built in it, and their starting rows sown. The platform's
/// schema is what every workspace has before any module: the partners seed
/// writes the approval tier its bank accounts wait under.
async fn an_apiary() -> (Db, Handle) {
    let db = Db::in_memory().await.expect("a database");
    tenant::create(
        &db,
        NewTenant {
            key: "apiary".into(),
            name: "The apiary".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    let handle = db
        .tenant(&TenantId::parse("apiary").expect("a key"))
        .await
        .expect("a handle");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("the platform's schema");
    let keys = compose(
        &handle,
        &[
            xlarge_platform::part!(xlarge_module_partners),
            xlarge_platform::part!(apiary_hives),
        ],
    )
    .await
    .expect("composed");
    assert_eq!(keys, ["partners", "hives"]);
    xlarge_module_partners::seed(&handle)
        .await
        .expect("partners sown");
    apiary_hives::seed(&handle).await.expect("hives sown");
    (db, handle)
}

#[test]
fn the_module_joins_the_build_through_serve_with_s_list() {
    prepared();
    let keys: Vec<String> = xlarge::modules::manifests()
        .expect("manifests")
        .into_iter()
        .map(|manifest| manifest.key)
        .collect();
    assert_eq!(keys.last().map(String::as_str), Some("hives"));

    let registry = xlarge::modules::registry().expect("the registry");
    assert!(registry.get("hives.list").is_ok());
    assert!(registry.get("hives.weigh").is_ok());
    assert!(xlarge::modules::surface("hives.list").is_ok());
    assert!(xlarge::modules::schema_texts().contains(&apiary_hives::SCHEMA));

    for language in ["en", "tr", "de"] {
        let words = xlarge::modules::dictionary(language).expect("the dictionary");
        for code in [
            "hives.nav.hives",
            "hives.title.list",
            "shell.group.apiary",
            "shell.tour.hive",
            "workspace.bundle.beekeeping",
        ] {
            assert!(words[code].is_string(), "{language}: {code}");
        }
    }
}

#[test]
fn the_kind_brings_its_group_home_screen_and_bundle() {
    prepared();
    let apiary = xlarge::kinds::own("apiary").expect("the kind is registered");
    assert_eq!(apiary.group(), "apiary");
    assert!(xlarge::kinds::in_an_own_group("apiary"));
    assert!(
        xlarge::kinds::offered_kinds()
            .expect("kinds")
            .iter()
            .any(|kind| kind.key == "apiary")
    );
    let refused = xlarge::kinds::no_such("orchard");
    assert!(refused.params["known"].contains("apiary"), "{refused:?}");

    let bundles = xlarge::kinds::offered_bundles().expect("bundles");
    let beekeeping = bundles
        .iter()
        .find(|bundle| bundle.key == "beekeeping")
        .expect("the vertical's bundle is offered");
    assert!(beekeeping.modules.contains(&"hives".to_string()));

    // The kind's home screen is the module's to declare; the shell names
    // none. Its tour step's words are the kind's (checked above).
    let hives = apiary_hives::manifest().expect("the manifest");
    let homes: Vec<_> = hives
        .extends
        .nav
        .iter()
        .filter(|entry| entry.home)
        .collect();
    assert_eq!(homes.len(), 1);
    assert_eq!(homes[0].surface, "hives.list");
    assert_eq!(homes[0].tour.as_deref(), Some("shell.tour.hive"));
    assert_eq!(homes[0].group, "apiary");
}

#[tokio::test]
async fn the_composition_builds_the_core_s_and_this_vertical_s_schema_only() {
    prepared();
    let (_db, handle) = an_apiary().await;
    for module in ["partners", "hives"] {
        assert!(
            xlarge_platform::schema::current_version(&handle, module)
                .await
                .expect("a version")
                .is_some(),
            "{module} is built"
        );
    }
    // The community server carries the laboratory today; composing this
    // vertical builds none of it.
    for module in ["lab_methods", "lab_samples", "lab_results", "lab_reports"] {
        assert!(
            xlarge_platform::schema::current_version(&handle, module)
                .await
                .expect("a version")
                .is_none(),
            "{module} is not built"
        );
    }
    let mut hives = handle
        .conn()
        .query("SELECT name FROM hive")
        .await
        .expect("the hives");
    let hives: Vec<serde_json::Value> = hives.take(0).expect("rows");
    assert_eq!(hives.len(), 1, "the first hive is sown, once");

    // The kind remembers itself, once.
    let apiary = xlarge::kinds::own("apiary").expect("the kind");
    apiary.sow(&handle).await.expect("sown");
    apiary.sow(&handle).await.expect("sown again");
}

#[tokio::test]
async fn a_scale_s_weights_arrive_through_the_readings_port() {
    prepared();
    let (db, handle) = an_apiary().await;
    let hive = apiary_hives::actions::create(&handle, "Hive 2", Some("scale-2"))
        .await
        .expect("a weighed hive");

    let sink = xlarge_platform::readings_sink::sink().expect("a sink is wired");
    assert_eq!(sink.module(), "hives");
    assert_eq!(sink.action(), "hives.weigh");
    assert!(
        sink.channel_of_key(&handle, "nobody's")
            .await
            .expect("asked")
            .is_none()
    );
    let keyed = sink
        .channel_of_key(&handle, "scale-2")
        .await
        .expect("asked")
        .expect("the hive's scale");
    assert_eq!(keyed.channel, hive.id);
    assert!(
        sink.door_open_for(&handle, &keyed.company)
            .await
            .expect("asked")
    );

    let ctx = Ctx::system(&db, &Store::in_memory(), "apiary")
        .await
        .expect("the machine's context");
    let batch = serde_json::json!({ "readings": [
        { "at": "2026-11-24T06:00:00Z", "kilograms": "41.20" },
        { "at": "2026-11-24T07:00:00Z", "kilograms": "41.35" },
        { "at": "yesterday", "kilograms": "40" },
    ]})
    .to_string();
    let first = sink
        .arrive(&ctx, &keyed, batch.as_bytes())
        .await
        .expect("arrived");
    assert_eq!((first.kept, first.refused, first.duplicates), (2, 1, 0));
    let again = sink
        .arrive(&ctx, &keyed, batch.as_bytes())
        .await
        .expect("arrived again");
    assert_eq!((again.kept, again.refused, again.duplicates), (0, 1, 2));
    assert!(sink.arrive(&ctx, &keyed, b"not json").await.is_err());
}

#[tokio::test]
async fn a_hive_s_page_carries_its_number_and_marks_through_the_report_port() {
    prepared();
    let (db, handle) = an_apiary().await;
    let hive = apiary_hives::actions::create(&handle, "Hive 3", None)
        .await
        .expect("a hive");
    let provider = xlarge_platform::report_provider::provider().expect("a provider is wired");
    let ctx = Ctx::system(&db, &Store::in_memory(), "apiary")
        .await
        .expect("the machine's context");

    assert_eq!(
        provider.number(&ctx, &hive.id).await.expect("a number"),
        format!("HIVE-{}", hive.id)
    );
    assert!(provider.number(&ctx, "nobody").await.is_err());
    assert!(
        provider
            .marks(&handle, &hive.id)
            .await
            .expect("marks")
            .is_empty()
    );

    apiary_hives::actions::record(
        &handle,
        &hive.id,
        &apiary_hives::model::NewWeight {
            at: "2026-11-24T08:00:00Z".into(),
            kilograms: "38.5".into(),
        },
    )
    .await
    .expect("weighed");
    let marks = provider.marks(&handle, &hive.id).await.expect("marks");
    assert_eq!(marks.len(), 1);
    assert!(marks[0].starts_with("38.5 kg"), "{marks:?}");
}

#[test]
fn a_vertical_cannot_invent_a_list_input() {
    prepared();
    let mut registry = xlarge::modules::registry().unwrap();
    let mut manifest = apiary_hives::manifest().unwrap();
    // turkish-on-purpose: the declaration must have all three languages.
    manifest.spoken.push(xlarge_platform::manifest::SpokenDecl {
        action: "hives.list".into(),
        screen: "hives.list".into(),
        phrases: [
            ("en".into(), vec!["find hive {nmae}".into()]),
            ("tr".into(), vec!["kovan ara {nmae}".into()]),
            ("de".into(), vec!["Bienenstock {nmae} suchen".into()]),
        ]
        .into(),
        fields: [("nmae".into(), xlarge_platform::manifest::SpokenField::Text)].into(),
    });
    let err = registry.declare_spoken(&manifest).unwrap_err();
    assert_eq!(err.code, "registry.spoken_unknown_input");
    assert_eq!(err.params["action"], "hives.list");
}

async fn apiary_workspace(plans: bool) -> xlarge_platform::error::Result<Db> {
    prepared();
    let db = Db::in_memory().await?;
    xlarge::provision_with_plan(
        &db,
        NewTenant {
            key: "apiary".into(),
            name: "Orchard bees".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
        Some("apiary"),
        None,
        plans,
    )
    .await?;
    Ok(db)
}

#[tokio::test]
async fn the_kind_grants_hives_only_where_the_plan_allows_it() -> xlarge_platform::error::Result<()>
{
    use xlarge_platform::entitlement;
    let db = apiary_workspace(false).await?;
    let rows = entitlement::list(&db, "apiary").await?;
    assert!(
        rows.iter().any(|r| r.module == "hives"
            && r.is_live()
            && r.note.as_deref() == Some("kind:apiary"))
    );
    let hosted = apiary_workspace(true).await?;
    assert!(
        !entitlement::live(&hosted, "apiary")
            .await?
            .contains("hives")
    );
    Ok(())
}

#[test]
fn boot_names_the_kind_and_its_missing_module() {
    prepared();
    let mut modules = xlarge::modules::manifests().expect("manifests");
    modules.retain(|m| m.key != "hives");
    let error = xlarge::kinds::validate(&modules).expect_err("the build lacks hives");
    assert_eq!(error.params["kind"], "apiary");
    assert_eq!(error.params["module"], "hives");
    for language in ["tr", "en", "de"] {
        let sentence = xlarge_platform::i18n::say(
            language,
            &error.code,
            &[("kind", "apiary"), ("module", "hives")],
        );
        assert!(
            sentence.contains("apiary") && sentence.contains("hives"),
            "{sentence}"
        );
    }
}

#[tokio::test]
async fn a_takeout_keeps_the_name_grant_sources_and_owner_choices()
-> xlarge_platform::error::Result<()> {
    use xlarge_platform::entitlement;
    let db = apiary_workspace(false).await?;
    let store = Store::in_memory();
    let until = "2099-01-01T00:00:00Z".parse().expect("expiry");
    entitlement::grant(&db, "apiary", "uom", Some("operator".into()), Some(until)).await?;
    entitlement::mark_read_only(&db.platform().await?, "apiary", &["uom".into()]).await?;
    entitlement::switch_off_in(&db.platform().await?, "apiary", "partners", &[]).await?;
    let dump = tenant::export(&db, &store, "apiary").await?;
    let open = || Ok(std::io::Cursor::new(dump.as_bytes()));
    let other = Db::in_memory().await?;
    tenant::delete(&db, &store, "apiary").await?;
    for (dest, key, over_deleted) in [
        (&db, "apiary", true),
        (&db, "copy", false),
        (&other, "apiary", false),
    ] {
        let to = tenant::Landing {
            key,
            name: "",
            over_deleted,
        };
        let (workspace, skipped) = xlarge::restore_onto(dest, &store, to, open, "move").await?;
        assert_eq!(workspace.name, "Orchard bees");
        assert!(skipped.not_granted.is_empty(), "{skipped:?}");
        let rows = entitlement::list(dest, key).await?;
        for (module, source) in [("hives", "kind:apiary"), ("uom", "operator")] {
            assert!(
                rows.iter().any(|r| r.module == module
                    && r.is_live()
                    && r.note.as_deref() == Some(source)),
                "{rows:?}"
            );
        }
        assert!(rows.iter().any(|r| r.module == "partners" && !r.enabled));
        assert!(
            rows.iter()
                .any(|r| r.module == "uom" && r.read_only && r.until == Some(until))
        );
    }
    entitlement::keep_free(&other, Some(&["uom".into()])).await?;
    let to = tenant::Landing {
        key: "limited",
        name: "New name",
        over_deleted: false,
    };
    let (workspace, skipped) = xlarge::restore_onto(&other, &store, to, open, "move").await?;
    assert_eq!(workspace.name, "New name");
    assert_eq!(skipped.not_granted, ["hives"]);
    assert!(entitlement::live(&other, "limited").await?.contains("uom"));
    Ok(())
}

#[tokio::test]
async fn a_legacy_takeout_without_a_name_uses_the_key_and_reports_missing_modules()
-> xlarge_platform::error::Result<()> {
    let db = apiary_workspace(false).await?;
    let store = Store::in_memory();
    let dump = tenant::export(&db, &store, "apiary").await?;
    let (first, rest) = dump.split_once('\n').expect("header");
    let mut header: serde_json::Value = serde_json::from_str(first).expect("header");
    let fields = header.as_object_mut().expect("object");
    fields.remove("name");
    fields.remove("grants");
    fields.insert(
        "switchedOn".into(),
        serde_json::json!(["partners", "absent"]),
    );
    let older = format!("{header}\n{rest}");
    let to = tenant::Landing {
        key: "legacy",
        name: "",
        over_deleted: false,
    };
    let open = || Ok(std::io::Cursor::new(older.as_bytes()));
    let (record, skipped) = xlarge::restore_onto(&db, &store, to, open, "move").await?;
    assert_eq!(record.name, "legacy");
    assert_eq!(skipped.not_granted, ["absent"]);
    assert!(
        xlarge_platform::entitlement::live(&db, "legacy")
            .await?
            .contains("partners")
    );
    Ok(())
}

async fn edited_takeout(
    on: &[&str],
    off: &[&str],
    details: serde_json::Value,
) -> xlarge_platform::error::Result<String> {
    let db = apiary_workspace(false).await?;
    let dump = tenant::export(&db, &Store::in_memory(), "apiary").await?;
    let (first, rest) = dump.split_once('\n').expect("header");
    let mut header: serde_json::Value = serde_json::from_str(first).expect("header");
    header["switchedOn"] = serde_json::json!(on);
    header["switchedOff"] = serde_json::json!(off);
    header["grants"] = details;
    Ok(format!("{header}\n{rest}"))
}

#[tokio::test]
async fn restore_enables_required_modules_and_keeps_their_terms()
-> xlarge_platform::error::Result<()> {
    use xlarge_platform::entitlement;
    let dump = edited_takeout(&["bank","stock"], &["accounting","invoice","products","uom","hives"],
        serde_json::json!({"products":{"note":"operator","until":"2099-01-01T00:00:00Z","readOnly":true}})).await?;
    let db = Db::in_memory().await?;
    let to = tenant::Landing {
        key: "copy",
        name: "",
        over_deleted: false,
    };
    let (_, report) = xlarge::restore_onto(
        &db,
        &Store::in_memory(),
        to,
        || Ok(std::io::Cursor::new(dump.as_bytes())),
        "move",
    )
    .await?;
    let live = entitlement::live(&db, "copy").await?;
    for module in ["bank", "stock"] {
        assert!(live.contains(module), "{module} missing from {live:?}");
    }
    assert!(!live.contains("hives"));
    let rows = entitlement::list(&db, "copy").await?;
    let products = rows
        .iter()
        .find(|row| row.module == "products")
        .expect("products");
    assert!(products.read_only);
    assert_eq!(products.note.as_deref(), Some("operator"));
    assert_eq!(
        products.until,
        Some("2099-01-01T00:00:00Z".parse().expect("term"))
    );
    assert!(report.not_granted.is_empty());
    let required = [
        // Switched off in the takeout.
        "products",
        "invoice",
        "accounting",
        "uom",
        // Absent from both lists, also needed by bank or stock.
        "partners",
        "tax",
        "currency",
        "sales",
    ];
    assert_eq!(report.required.len(), required.len(), "{report:?}");
    for module in required {
        assert!(live.contains(module), "{module} missing from {live:?}");
        assert!(
            report.required.iter().any(|key| key == module),
            "{report:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_ended_term_blocks_every_dependent_on_either_side_of_export()
-> xlarge_platform::error::Result<()> {
    use xlarge_platform::entitlement;
    for (on, off) in [
        (vec!["stock", "bank", "uom", "hives"], vec![]),
        (vec!["stock", "bank", "hives"], vec!["uom"]),
    ] {
        let dump = edited_takeout(&on,&off,serde_json::json!({"uom":{"note":"limited","until":"2001-01-01T00:00:00Z","readOnly":true}})).await?;
        let db = Db::in_memory().await?;
        let to = tenant::Landing {
            key: "copy",
            name: "",
            over_deleted: false,
        };
        let (_, report) = xlarge::restore_onto(
            &db,
            &Store::in_memory(),
            to,
            || Ok(std::io::Cursor::new(dump.as_bytes())),
            "move",
        )
        .await?;
        let live = entitlement::live(&db, "copy").await?;
        assert!(live.contains("hives"));
        for module in ["stock", "bank", "products", "invoice", "accounting", "uom"] {
            assert!(!live.contains(module), "{module} was granted");
            assert!(
                report.not_granted.iter().any(|key| key == module),
                "{report:?}"
            );
        }
        let rows = entitlement::list(&db, "copy").await?;
        assert_eq!(report.expired, ["uom"]);
        assert_eq!(report.blocked_by["products"], "uom");
        assert_eq!(report.blocked_by["accounting"], "invoice");
        assert_eq!(report.blocked_by["invoice"], "products");
        assert_eq!(report.blocked_by["bank"], "invoice");
        let ended = rows
            .iter()
            .find(|row| row.module == "uom")
            .expect("ended term");
        assert!(!ended.enabled && ended.read_only);
        assert_eq!(ended.note.as_deref(), Some("limited"));
        assert_eq!(
            ended.until,
            Some("2001-01-01T00:00:00Z".parse().expect("term"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_grant_without_read_only_defaults_to_writable() -> xlarge_platform::error::Result<()> {
    let dump = edited_takeout(
        &["partners"],
        &[],
        serde_json::json!({"partners":{"note":"operator"}}),
    )
    .await?;
    let origin = tenant::origin(dump.as_bytes())?;
    assert!(!origin.grants["partners"].read_only);
    Ok(())
}

#[test]
fn the_operator_and_password_help_use_the_reader_s_words() {
    use xlarge_platform::i18n::say;
    assert!(say("de", "server.kind_missing_module", &[]).contains("Betriebsart"));
    // The reader stands at the door, so both name the person to ask.
    assert!(say("de", "auth.reset_no_mail", &[]).contains("Person, die den Server betreibt"));
    // turkish-on-purpose: the person running the server, in everyday Turkish.
    assert!(say("tr", "auth.reset_no_mail", &[]).contains("Sunucuyu yöneten kişi"));
}

// Both paths use the same instant. A grant that ends later does not shorten
// its dependent's saved term. The runtime policy for that case is #422.
async fn check_terms(db: &Db, key: &str) -> xlarge_platform::error::Result<()> {
    let rows = xlarge_platform::entitlement::list(db, key).await?;
    let units = rows.iter().find(|row| row.module == "uom").expect("units");
    let products = rows
        .iter()
        .find(|row| row.module == "products")
        .expect("products");
    let end = "2099-01-01T00:00:00Z".parse().expect("term");
    assert_eq!(units.until, Some(end));
    assert_eq!(products.until, None);
    assert!(units.is_live() && products.is_live());
    assert!(!units.is_live_at(end));
    assert!(products.is_live_at(end));
    Ok(())
}

#[tokio::test]
async fn a_direct_grant_keeps_its_term_when_its_dependency_ends()
-> xlarge_platform::error::Result<()> {
    use xlarge_platform::entitlement;
    let (db, _) = an_apiary().await;
    let until = "2099-01-01T00:00:00Z".parse().expect("term");
    entitlement::grant(&db, "apiary", "uom", None, Some(until)).await?;
    entitlement::grant(&db, "apiary", "products", None, None).await?;
    check_terms(&db, "apiary").await
}

#[tokio::test]
async fn a_restored_grant_keeps_its_term_when_its_dependency_ends()
-> xlarge_platform::error::Result<()> {
    let dump = edited_takeout(
        &["products", "uom"],
        &[],
        serde_json::json!({"uom":{"until":"2099-01-01T00:00:00Z"}}),
    )
    .await?;
    let db = Db::in_memory().await?;
    let to = tenant::Landing {
        key: "copy",
        name: "",
        over_deleted: false,
    };
    let (_, report) = xlarge::restore_onto(
        &db,
        &Store::in_memory(),
        to,
        || Ok(std::io::Cursor::new(dump.as_bytes())),
        "move",
    )
    .await?;
    assert!(report.is_empty(), "{report:?}");
    check_terms(&db, "copy").await
}
