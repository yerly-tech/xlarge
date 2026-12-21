use super::*;

use xlarge_platform::db::Db;
use xlarge_platform::entitlement;
use xlarge_platform::files::Store;
use xlarge_platform::tenant::{self, NewTenant};

fn nothing(_: Ctx, _: serde_json::Value) -> xlarge_platform::registry::ActionResult {
    Box::pin(async { Ok(serde_json::Value::Null) })
}

fn demo(name: &'static str, kind: ActionKind, confirm: bool) -> ActionDef {
    ActionDef {
        name,
        permission: "demo.read",
        kind,
        confirm,
        script_safe: name == "products.get" || name == "talk.write",
        summary: "demo",
        personal: &[],
        handler: nothing,
    }
}

fn actions() -> Registry {
    let mut registry = Registry::new();
    registry
        .add([
            demo("products.get", ActionKind::Read, false),
            demo("talk.write", ActionKind::Write, false),
            demo("scripts.run", ActionKind::Write, false),
            demo("scripts.subscribe", ActionKind::Write, false),
            demo("teams.add_member", ActionKind::Write, false),
            demo("teams.remove_member", ActionKind::Write, false),
            demo("meetings.invite", ActionKind::Write, false),
            demo("meetings.uninvite", ActionKind::Write, false),
            demo("workspace.takeout_file", ActionKind::Read, false),
            demo("events.drain", ActionKind::Write, false),
            demo("events.list", ActionKind::Read, false),
            demo("imports.commit", ActionKind::Write, false),
            demo("imports.start", ActionKind::Write, false),
            demo("apikeys.add", ActionKind::Write, false),
            demo("identity.invite", ActionKind::Write, false),
            demo("auth.change_password", ActionKind::Write, false),
            demo("webhooks.add", ActionKind::Write, false),
            demo("agents.lend", ActionKind::Write, true),
            demo("employees.link_user", ActionKind::Write, false),
            demo("auth.passkey_register", ActionKind::Write, true),
            demo("approvals.decide", ActionKind::Write, true),
        ])
        .expect("demo actions");
    registry
}

#[test]
fn off_by_default() {
    assert!(!offered());
}

/// `scripts.*` is an action name, and still not one a script may hold.
/// Granting it is how a script runs itself until the blocking pool stops.
#[test]
fn a_grant_of_scripts_is_refused() {
    let registry = actions();
    let err = grants_of(&registry, "scripts.run").expect_err("scripts.run");
    assert_eq!(err.code, "scripts.not_for_a_script");
    let err = grants_of(&registry, "products.get, scripts.subscribe").expect_err("one of them");
    assert_eq!(err.code, "scripts.not_for_a_script");
    assert_eq!(
        grants_of(&registry, "products.get, talk.write").expect("ordinary grants"),
        vec!["products.get".to_string(), "talk.write".to_string()]
    );
}

/// A membership, an invitation and a takeout are not plain record writes.
/// A script may hold only what an action marks safe.
#[test]
fn a_grant_of_a_membership_or_a_takeout_is_refused() {
    let registry = actions();
    for name in [
        "teams.add_member",
        "teams.remove_member",
        "meetings.invite",
        "meetings.uninvite",
        "workspace.takeout_file",
    ] {
        let err = grants_of(&registry, name).expect_err(name);
        assert_eq!(err.code, "scripts.not_for_a_script", "{name}");
        assert!(
            !registry.get(name).expect(name).script_safe,
            "{name} is marked safe"
        );
    }
}

/// Draining the outbox or loading a file would run more work off this
/// run's task, where the depth is not carried unless the product carries
/// it. A script is not granted either.
#[test]
fn a_grant_of_events_or_imports_is_refused() {
    let registry = actions();
    for name in [
        "events.drain",
        "imports.commit",
        "events.list",
        "imports.start",
    ] {
        let err = grants_of(&registry, name).expect_err(name);
        assert_eq!(err.code, "scripts.not_for_a_script", "{name}");
    }
}

/// Identity, keys, and the other actions whose handlers assume a person
/// are not grantable. `apikeys.add` is not even a confirm: a script that
/// held it would mint a key.
#[test]
fn a_grant_that_manages_people_or_keys_is_refused() {
    let registry = actions();
    for name in [
        "apikeys.add",
        "identity.invite",
        "auth.change_password",
        "webhooks.add",
        "agents.lend",
        "employees.link_user",
        "auth.passkey_register",
        "approvals.decide",
    ] {
        let err = grants_of(&registry, name).expect_err(name);
        assert_eq!(err.code, "scripts.not_for_a_script", "{name}");
    }
}

/// More stack than the script's thread has, so an action that ran there
/// would end the process.
const MORE_THAN_A_SCRIPT_HAS: usize = crate::engine::SCRIPT_STACK + 1024 * 1024;

/// Take at least `left` bytes of the stack this is called on.
fn deep(left: usize) {
    let frame = [1u8; 4096];
    std::hint::black_box(&frame);
    if left > frame.len() {
        deep(left - frame.len());
    }
    // Read after the call, so the frame is still there during it.
    std::hint::black_box(&frame);
}

/// Names the thread it runs on. It stops there when that is the script's,
/// so the test below fails with a word instead of ending the process.
fn goes_deep(_: Ctx, _: serde_json::Value) -> xlarge_platform::registry::ActionResult {
    Box::pin(async {
        let thread = std::thread::current().name().unwrap_or("").to_string();
        if thread != "script" {
            deep(MORE_THAN_A_SCRIPT_HAS);
        }
        Ok(serde_json::json!({ "thread": thread }))
    })
}

/// What an action takes of the stack is the action's affair, and no cap
/// of the engine bounds it. So it is not the script's thread that runs it:
/// it runs where a request's action runs, and one that needs more than the
/// script's thread has does not end the process.
#[test]
fn an_action_a_script_calls_does_not_run_on_the_scripts_stack() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("server")
        .thread_stack_size(4 * crate::engine::SCRIPT_STACK)
        .enable_all()
        .build()
        .expect("a runtime");
    let outcome = runtime.block_on(async {
        tokio::spawn(async {
            let db = Db::in_memory().await.expect("a database");
            tenant::create(
                &db,
                NewTenant {
                    key: "acme".into(),
                    name: "acme".into(),
                    timezone: None,
                    base_currency: None,
                    state: None,
                },
            )
            .await
            .expect("a workspace");
            entitlement::grant(&db, "acme", "demo", None, None)
                .await
                .expect("its module");
            let ctx = Ctx::system(&db, &Store::in_memory(), "acme")
                .await
                .expect("a context")
                .as_script("s1", vec!["demo.deep".to_string()]);
            let mut registry = Registry::new();
            registry
                .add([ActionDef {
                    handler: goes_deep,
                    script_safe: true,
                    ..demo("demo.deep", ActionKind::Read, false)
                }])
                .expect("the action");
            let door = Door {
                handle: tokio::runtime::Handle::current(),
                ctx,
                registry,
                depth: 1,
            };
            tokio::task::spawn_blocking(move || {
                run(
                    Limits::default(),
                    crate::stopped_clock,
                    r#"call("demo.deep", #{})"#,
                    serde_json::json!({}),
                    Arc::new(door),
                )
            })
            .await
            .expect("the run")
            .expect("an outcome")
        })
        .await
        .expect("the server's task")
    });
    assert_eq!(outcome.ended, Ended::Ok, "{outcome:?}");
    assert_eq!(outcome.answer["thread"], "server", "{outcome:?}");
}

/// A null in the text must not be readable as the end of the text and the
/// start of the grants. The two versions below are one string when the
/// parts are only joined.
#[test]
fn the_version_digest_is_not_ambiguous() {
    let joined = version_digest("a\u{0}b", &["c".to_string()]);
    let split = version_digest("a", &["b".to_string(), "c".to_string()]);
    assert_ne!(joined, split);
}

/// The same text with different grants is a different version.
#[test]
fn the_version_digest_covers_the_text_and_the_grants() {
    let text = "1 + 1";
    let products = version_digest(text, &["products.get".to_string()]);
    let talk = version_digest(text, &["talk.write".to_string()]);
    assert_ne!(products, talk);
    assert_ne!(products, crate::digest(text));
    assert_eq!(
        products,
        version_digest(text, &["products.get".to_string()])
    );
}
