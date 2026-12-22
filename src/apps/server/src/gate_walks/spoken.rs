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
        ("en".into(), vec!["show {id}".into()]),
        ("de".into(), vec!["Zeige {id}".into()]),
        ("tr".into(), vec!["{id} ARA".into()]),
    ]
    .into();
    refused(&build, other, "ambiguous");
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
