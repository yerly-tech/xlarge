//! Exercise the last declaration pass against the actions, gates and screens
//! of the actual build. Each mutation starts with a valid declaration.
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::{ActionKind, Registry};

fn example() -> ModuleManifest {
    // turkish-on-purpose: boot checks a phrase in every supported language.
    ModuleManifest::parse(
        r#"
key = "partners"
name = "Partners"
group = "master_data"
edition = "community"
schema_version = 1
[[spoken]]
action = "partners.list"
screen = "partners.partner"
phrases = { en = ["find {query}"], tr = ["{query} ara"], de = ["Suche {query}"] }
fields = { query = "text" }
"#,
    )
    .expect("a manifest")
}

fn refused(build: &Registry, manifest: ModuleManifest, code: &str) {
    let error = build
        .clone()
        .declare_spoken(&manifest)
        .expect_err("boot must fail");
    assert_eq!(
        error.code,
        format!("registry.spoken_{code}"),
        "{manifest:?}"
    );
    assert_eq!(error.params["module"], manifest.key);
    assert_eq!(
        error.params["action"],
        manifest.spoken.last().unwrap().action
    );
}

#[test]
fn only_own_actions_once_and_on_a_known_screen() {
    let build = crate::modules::registry().unwrap();
    build.clone().declare_spoken(&example()).unwrap();
    let mut manifest = example();
    manifest.spoken.push(manifest.spoken[0].clone());
    refused(&build, manifest, "twice");
    let mut manifest = example();
    manifest.spoken[0].screen = "partners.absent".into();
    refused(&build, manifest, "unknown_screen");
    for (module, action, reason) in [
        ("partners", "partners.lsit", "unknown_action"),
        ("crm", "partners.list", "another_module"),
        ("platform", "partners.list", "another_module"),
        ("partners", "partners.add_bank", "gated"),
    ] {
        let mut manifest = example();
        manifest.key = module.into();
        manifest.spoken[0].action = action.into();
        refused(&build, manifest, reason);
    }
}

#[test]
fn no_approval_decision_or_step_up_even_on_a_read() {
    let build = crate::modules::registry().unwrap();
    for (action, reason) in [
        ("approvals.decide", "confirm"),
        ("agents.proposal_approve", "unsafe_write"),
        ("agents.proposal_reject", "unsafe_write"),
        ("workspace.takeout_file", "step_up"),
        ("auth.passkey_register", "step_up"),
        ("auth.passkey_register_finish", "step_up"),
    ] {
        let mut manifest = example();
        manifest.key = "platform".into();
        manifest.spoken[0].action = action.into();
        refused(&build, manifest, reason);
    }
}

#[test]
fn every_language_and_field_must_be_accounted_for() {
    let build = crate::modules::registry().unwrap();
    let mut manifest = example();
    manifest.spoken[0].phrases.remove("de");
    refused(&build, manifest, "missing_language");
    for (lang, phrases, reason) in [
        ("en", vec![], "missing_language"),
        ("fr", vec!["chercher {query}"], "unknown_language"),
        ("en", vec!["find {name}"], "unknown_field"),
        ("en", vec!["find {query} or {query}"], "repeated_field"),
        ("en", vec!["find partners"], "unused_field"),
        ("en", vec!["{query}"], "no_words"),
        ("en", vec!["find {query"], "bad_placeholder"),
    ] {
        let mut manifest = example();
        manifest.spoken[0]
            .phrases
            .insert(lang.into(), phrases.into_iter().map(String::from).collect());
        refused(&build, manifest, reason);
    }
    let mut manifest = example();
    manifest.spoken[0]
        .phrases
        .get_mut("en")
        .unwrap()
        .push("find partners".into());
    build.clone().declare_spoken(&manifest).unwrap();
}

#[test]
fn record_choices_come_from_own_or_required_reads() {
    use xlarge_platform::manifest::SpokenField;
    let build = crate::modules::registry().unwrap();
    for (name, reason) in [
        ("partners.missing", "record_not_read"),
        ("partners.create", "record_not_read"),
        ("crm.leads", "record_dependency"),
    ] {
        let mut manifest = example();
        manifest.spoken[0]
            .fields
            .insert("query".into(), SpokenField::Record(name.into()));
        refused(&build, manifest, reason);
    }
    let mut manifest = example();
    manifest.depends_on.push("crm".into());
    manifest.spoken[0]
        .fields
        .insert("query".into(), SpokenField::Record("crm.leads".into()));
    build.clone().declare_spoken(&manifest).unwrap();
}

#[test]
fn two_actions_cannot_share_a_phrase_in_one_language() {
    let mut build = crate::modules::registry().unwrap();
    build.declare_spoken(&example()).unwrap();
    let mut other = example();
    other.key = "crm".into();
    let entry = &mut other.spoken[0];
    entry.action = "crm.lead".into();
    let field = entry.fields.remove("query").unwrap();
    entry.fields.insert("id".into(), field);
    // turkish-on-purpose: the same Turkish phrase with a different placeholder.
    entry.phrases = [
        ("en".into(), vec!["inspect {id}".into()]),
        ("de".into(), vec!["Zeige {id}".into()]),
        ("tr".into(), vec!["{id} ARA".into()]),
    ]
    .into();
    let error = build
        .declare_spoken(&other)
        .expect_err("same Turkish phrase");
    assert_eq!(error.code, "registry.spoken_ambiguous");
    assert_eq!(error.params["action"], "crm.lead");
    assert_eq!(error.params["phrase"], "{id} ARA");
    assert_eq!(error.params["other"], "partners.list");
    assert_eq!(error.params["other_phrase"], "{query} ara");
}

#[test]
fn every_spoken_action_in_the_build_is_allowed() {
    let build = crate::modules::registry().unwrap();
    for entry in build.spoken() {
        let def = build.get(&entry.action).unwrap();
        assert!(!build.is_gated(def), "{}", def.name);
        assert!(!xlarge_platform::identity::needs_step_up(def.name));
        assert!(def.kind == ActionKind::Read || def.script_safe);
        assert!(build.screen(&entry.screen).is_some());
    }
    for (action, screen) in [
        ("partners.get", "partners.partner"),
        ("partners.create", "partners.form"),
        ("crm.leads", "crm.leads"),
    ] {
        assert!(
            build
                .spoken()
                .any(|s| s.action == action && s.screen == screen),
            "{action}"
        );
    }
}

#[test]
fn matching_a_placeholder_does_not_make_it_an_action_input() {
    let build = crate::modules::registry().unwrap();
    let mut manifest = example();
    manifest.key = "products".into();
    let entry = &mut manifest.spoken[0];
    entry.action = "products.create".into();
    entry.screen = "products.form".into();
    let kind = entry.fields.remove("query").unwrap();
    entry.fields.insert("nmae".into(), kind);
    for phrase in entry.phrases.values_mut().flatten() {
        *phrase = phrase.replace("query", "nmae");
    }
    refused(&build, manifest, "unknown_input");
}

#[test]
fn spacing_composition_and_wildcards_cannot_hide_a_collision() {
    let build = crate::modules::registry().unwrap();
    // turkish-on-purpose: decomposed letters and Turkish casing of both forms of I.
    for (lang, phrase) in [
        ("en", "show  leads"),
        ("en", "show leads "),
        ("en", "show {query}"),
        ("en", "open {query}"),
        ("tr", "ADAYLARI GO\u{308}STER"),
        ("tr", "{query} MU\u{308}S\u{327}TERİSİNİ AC\u{327}"),
    ] {
        let mut manifest = example();
        let entry = &mut manifest.spoken[0];
        if !phrase.contains('{') {
            entry.fields.clear();
            for words in entry.phrases.values_mut() {
                *words = vec!["browse records".into()];
            }
        }
        entry.phrases.insert(lang.into(), vec![phrase.into()]);
        refused(&build, manifest, "ambiguous");
    }
}

#[test]
fn a_record_source_must_list_records_without_step_up() {
    let build = crate::modules::registry().unwrap();
    for (read, reason) in [
        ("partners.get", "record_not_list"),
        ("workspace.takeout_file", "record_step_up"),
    ] {
        let mut manifest = example();
        manifest.depends_on.push("platform".into());
        manifest.spoken[0].fields.insert(
            "query".into(),
            xlarge_platform::manifest::SpokenField::Record(read.into()),
        );
        refused(&build, manifest, reason);
    }
}

#[test]
fn no_known_inputs_means_no_spoken_fields() {
    let build = crate::modules::registry().unwrap();
    let mut manifest = example();
    manifest.spoken[0].action = "partners.by_email".into();
    refused(&build, manifest, "inputs_unknown");
}

#[test]
fn only_a_modules_own_list_answers_by_name() {
    let build = crate::modules::registry().unwrap();
    assert!(build.answers_by_name("partners.list"));
    assert!(!build.answers_by_name("crm.leads"));
    for action in ["partners.lsit", "partners.get", "crm.leads"] {
        let mut manifest = example();
        manifest.answers_by_name = vec![action.into()];
        let error = build
            .clone()
            .declare_spoken(&manifest)
            .expect_err("boot must fail");
        assert_eq!(error.code, "registry.named_not_list", "{action}");
        assert_eq!(error.params["module"], "partners");
        assert_eq!(error.params["action"], action);
    }
}
