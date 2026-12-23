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
