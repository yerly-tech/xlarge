use std::future::Future;
use std::pin::Pin;

use super::*;

fn nothing(_: Ctx, _: serde_json::Value) -> ActionResult {
    Box::pin(async { Ok(serde_json::Value::Null) })
}

fn def(name: &'static str) -> ActionDef {
    ActionDef {
        name,
        permission: "demo.read",
        kind: ActionKind::Read,
        confirm: false,
        script_safe: false,
        summary: "demo",
        personal: &[],
        handler: nothing,
    }
}

/// The router clones the registry for every route, and a copy for each held
/// 1.2 GB in a server with no workspace. A clone shares the tables, and a
/// write to one clone is not seen by another.
#[test]
fn a_clone_shares_the_tables_until_it_is_written_to() {
    let mut registry = Registry::new();
    registry.add([def("demo.one")]).expect("registered");
    let route = registry.clone();
    assert!(std::sync::Arc::ptr_eq(&registry.tables, &route.tables));
    registry.add([def("demo.two")]).expect("registered");
    assert!(registry.get("demo.two").is_ok());
    assert!(route.get("demo.two").is_err());
}

/// A personal field is hidden at any depth, under any spelling of its
/// name, and only for the action that declared it.
#[test]
fn a_personal_value_is_hidden_wherever_it_is_and_whatever_it_is_called() {
    let value = serde_json::json!({
        "phone": "0212 555 55 55",
        "cards": [{ "Phone": "0212 666 66 66" }, { "phone": null }],
        "name": "Ayla",
    });
    let hidden = conceal(&["phone"], value.clone());
    assert!(!hidden.to_string().contains("0212"), "{hidden}");
    assert_eq!(hidden["phone"], PERSONAL);
    assert_eq!(hidden["cards"][0]["Phone"], PERSONAL);
    assert_eq!(
        hidden["cards"][1]["phone"],
        serde_json::Value::Null,
        "nothing is not personal"
    );
    assert_eq!(hidden["name"], "Ayla");
    // Another action's phone is its own business.
    assert_eq!(conceal(&[], value.clone()), value);
}

/// What a write left behind says whether a personal value moved, without
/// holding either value.
#[test]
fn a_personal_value_after_a_write_says_whether_it_moved_and_nothing_more() {
    let personal: &[&str] = &["phone"];
    let before = serde_json::json!({ "phone": "0212 111 11 11", "name": "Ayla" });
    let same = mark(
        personal,
        Some(&before),
        serde_json::json!({ "phone": "0212 111 11 11" }),
    );
    assert_eq!(same["phone"], "[personal: unchanged]");
    let moved = mark(
        personal,
        Some(&before),
        serde_json::json!({ "phone": "0212 222 22 22" }),
    );
    assert_eq!(moved["phone"], "[personal: changed]");
    let cleared = mark(
        personal,
        Some(&before),
        serde_json::json!({ "phone": null }),
    );
    assert_eq!(cleared["phone"], serde_json::Value::Null);
    let made = mark(
        personal,
        None,
        serde_json::json!({ "phone": "0212 333 33 33" }),
    );
    assert_eq!(made["phone"], PERSONAL);
    for answer in [same, moved, made] {
        assert!(!answer.to_string().contains("0212"), "{answer}");
    }
}

#[test]
fn a_secret_is_replaced_wherever_it_is_and_whatever_it_is_called() {
    let value = serde_json::json!({
        "email": "someone@example.com",
        "password": "a long enough password",
        "nested": { "apiKey": "abc", "NEW-PASSWORD": "def", "keep": "this" },
        "list": [ { "token": "ghi" } ],
        "refreshToken": "refresh-gmail-token",
        "passwordHint": null,
        "cardNumber": "4242424242424242",
        "cvc": "918273",
        "cardToken": "tok-secret-card",
        "merchantSalt": "salt-of-the-store",
    });
    let hidden = redact(value);
    let text = hidden.to_string();
    for secret in [
        "a long enough password",
        "abc",
        "def",
        "ghi",
        "refresh-gmail-token",
        "4242424242424242",
        "918273",
        "tok-secret-card",
        "salt-of-the-store",
    ] {
        assert!(!text.contains(secret), "{secret} survived: {text}");
    }
    assert_eq!(hidden["email"], "someone@example.com");
    assert_eq!(hidden["nested"]["keep"], "this");
    assert_eq!(hidden["password"], "[redacted]");
}

#[test]
fn an_unknown_action_is_refused_by_name() {
    let registry = Registry::new();
    let err = registry
        .get("partners.create")
        .expect_err("nothing is registered");
    assert_eq!(err.code, "action.unknown");
    assert_eq!(
        err.params.get("action").map(String::as_str),
        Some("partners.create")
    );
}

#[test]
fn two_modules_cannot_claim_the_same_action() {
    let mut registry = Registry::new();
    registry.add([def("partners.create")]).expect("first wins");
    let err = registry
        .add([def("partners.create")])
        .expect_err("second must fail");
    assert_eq!(err.code, "registry.duplicate_action");
}

#[test]
fn the_api_document_comes_from_the_same_declarations() {
    let mut registry = Registry::new();
    registry
        .add([def("partners.create"), def("partners.list")])
        .unwrap();
    let document = registry.openapi();

    // One route, and it is the route the server actually serves. An earlier
    // version of this document advertised a URL per action, none of which
    // existed: a document that promises endpoints nobody routes is worse
    // than no document, because a client believes it.
    assert!(document["paths"]["/api/v1/action"]["post"].is_object());
    assert_eq!(document["paths"].as_object().expect("paths").len(), 1);

    let actions = document["x-actions"].as_array().expect("x-actions");
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["name"], "partners.create");
    assert_eq!(actions[0]["permission"], "demo.read");
    assert_eq!(actions[0]["kind"], "read");
    assert_eq!(registry.len(), 2);
}

/// A card's read is one of the write's own module, named once: anything else
/// stops the boot rather than leaving a card with a raw id.
#[test]
fn a_review_names_one_write_and_one_read_of_its_module() {
    let write = |name| ActionDef {
        kind: ActionKind::Write,
        ..def(name)
    };
    let mut registry = Registry::new();
    registry
        .add([write("book.add"), def("book.price"), def("shop.price")])
        .expect("registered");
    let review = |action: &str, reads: &str| {
        [crate::manifest::ReviewDecl {
            action: action.into(),
            reads: reads.into(),
            fields: Vec::new(),
        }]
    };
    for (action, reads) in [
        ("book.price", "book.price"),
        ("book.add", "book.add"),
        ("book.add", "shop.price"),
    ] {
        let err = registry
            .declare_reviews("book", &review(action, reads))
            .expect_err(reads);
        assert_eq!(err.code, "registry.bad_review", "{action} {reads}");
    }
    let good = review("book.add", "book.price");
    registry.declare_reviews("book", &good).expect("declared");
    assert!(registry.review_of("book.add").is_some());
    let twice = registry.declare_reviews("book", &good);
    assert_eq!(twice.expect_err("twice").code, "registry.bad_review");
}

/// A field declared to hold a record is of one of the module's own writes: a
/// renamed action stops the boot rather than leaving its card with a raw id.
#[test]
fn a_module_says_which_fields_of_its_own_writes_hold_a_record() {
    let write = |name| ActionDef {
        kind: ActionKind::Write,
        ..def(name)
    };
    let mut registry = Registry::new();
    registry
        .add([write("book.join"), def("book.price"), write("shop.join")])
        .expect("registered");
    let records = |action: &str, fields: &[&str]| {
        let fields = fields.iter().map(ToString::to_string).collect();
        std::collections::BTreeMap::from([(action.to_string(), fields)])
    };
    for (action, fields) in [
        ("book.price", &["id"][..]),
        ("shop.join", &["id"]),
        ("book.join", &[]),
        ("book.renamed", &["id"]),
    ] {
        let refused = registry.declare_records("book", &records(action, fields));
        assert!(refused.is_err(), "{action}");
    }
    registry
        .declare_records("book", &records("book.join", &["id", "rows.other"]))
        .expect("declared");
    for (path, holds) in [
        ("id", Holds::Record),
        ("rows.other", Holds::Record),
        ("rows", Holds::Unsaid),
        ("note", Holds::Unsaid),
    ] {
        assert_eq!(registry.field_holds("book.join", path), holds, "{path}");
    }
    assert!(registry.knows_field("book.join", "rows"));
    assert!(!registry.knows_field("book.join", "note"));
}

fn closed(_ctx: &Ctx) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
    Box::pin(async { false })
}

/// A gate names a policy this build declared. A typo stops the boot.
#[test]
fn a_gate_names_a_policy_this_build_has() {
    let mut registry = Registry::new();
    registry.add([def("book.get")]).expect("the read");
    registry
        .guard_reads(&crate::manifest::ReadPolicyDecl {
            name: "book.customer".into(),
            actions: vec!["book.get".into()],
            fields: vec!["partnerName".into()],
            hidden_from: vec!["operator".into()],
            recorded_on: None,
            kind: None,
            id: None,
        })
        .expect("the policy");
    registry
        .when_policy("book.customer", closed)
        .expect("the gate attaches");
    let err = registry
        .when_policy("book.missing", closed)
        .expect_err("no such policy");
    assert_eq!(err.code, "registry.no_such_policy");
}

fn answer() -> ActionResult {
    Box::pin(async {
        Ok(serde_json::json!({
            "id": "sample-1",
            "name": "The bottle",
            "partnerName": "Acme Kimya",
            "taxNumber": "1234567890",
        }))
    })
}

/// A policy with no gate always hides. A policy with a gate hides only
/// while the gate says so, and a gate that is off does not uncover the
/// other policy's field (spec 023, spec 099).
#[tokio::test]
async fn a_gate_hides_only_its_own_policy() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static ON: AtomicBool = AtomicBool::new(false);
    fn gate(_ctx: &Ctx) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async { ON.load(Ordering::SeqCst) })
    }

    let db = crate::db::Db::in_memory().await.expect("memory");
    crate::tenant::create(
        &db,
        crate::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("tenant");
    crate::entitlement::grant(&db, "acme", "book", None, None)
        .await
        .expect("grant");
    let handle = db
        .tenant(&crate::db::TenantId::parse("acme").expect("key"))
        .await
        .expect("handle");
    crate::identity::migrate(&handle).await.expect("identity");
    let files = crate::files::Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("staff-gate@example.com", crate::identity::Role::Staff),
        ("operator-gate@example.com", crate::identity::Role::Operator),
    ] {
        crate::identity::create_user(
            &handle,
            crate::identity::NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("user");
        let signed = crate::identity::sign_in(&handle, email, "a long enough password")
            .await
            .expect("sign in");
        sessions.push(
            Ctx::open(&db, &files, "acme", &signed.token)
                .await
                .expect("session"),
        );
    }
    let operator = sessions.pop().expect("operator");
    let staff = sessions.pop().expect("staff");

    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "book.get",
            permission: "book.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One record",
            personal: &[],
            handler: |_, _| answer(),
        }])
        .expect("the read");
    registry
        .guard_reads(&crate::manifest::ReadPolicyDecl {
            name: "book.tax_number".into(),
            actions: vec!["book.get".into()],
            fields: vec!["taxNumber".into()],
            hidden_from: vec!["staff".into()],
            recorded_on: None,
            kind: None,
            id: None,
        })
        .expect("tax number");
    registry
        .guard_reads(&crate::manifest::ReadPolicyDecl {
            name: "book.customer".into(),
            actions: vec!["book.get".into()],
            fields: vec!["partnerName".into()],
            hidden_from: vec!["operator".into(), "staff".into()],
            recorded_on: Some("book.get".into()),
            kind: Some("sample".into()),
            id: Some("id".into()),
        })
        .expect("customer");
    registry
        .when_policy("book.customer", gate)
        .expect("the gate");

    let ask = serde_json::json!({});

    ON.store(false, Ordering::SeqCst);
    let staff_off = registry
        .call(&staff, "book.get", ask.clone())
        .await
        .expect("staff, gate off");
    assert_eq!(staff_off["taxNumber"], serde_json::Value::Null);
    assert_eq!(staff_off["partnerName"], "Acme Kimya");
    assert_eq!(staff_off["name"], "The bottle");
    let operator_off = registry
        .call(&operator, "book.get", ask.clone())
        .await
        .expect("operator, gate off");
    assert_eq!(operator_off["taxNumber"], "1234567890");
    assert_eq!(operator_off["partnerName"], "Acme Kimya");
    assert_eq!(operator_off["name"], "The bottle");

    ON.store(true, Ordering::SeqCst);
    let staff_on = registry
        .call(&staff, "book.get", ask.clone())
        .await
        .expect("staff, gate on");
    assert_eq!(staff_on["taxNumber"], serde_json::Value::Null);
    assert_eq!(staff_on["partnerName"], serde_json::Value::Null);
    assert_eq!(staff_on["name"], "The bottle");
    let operator_on = registry
        .call(&operator, "book.get", ask)
        .await
        .expect("operator, gate on");
    assert_eq!(operator_on["taxNumber"], "1234567890");
    assert_eq!(operator_on["partnerName"], serde_json::Value::Null);
    assert_eq!(operator_on["name"], "The bottle");
}

/// A public read answers a stranger. A script is not a stranger: the grant
/// is checked first, so an ungranted script calling `coa.verify` is
/// `scripts.not_granted` even though the permission is `coa.public`.
#[tokio::test]
async fn a_public_read_still_asks_a_script_for_its_grant() {
    let db = crate::db::Db::in_memory().await.expect("memory");
    crate::tenant::create(
        &db,
        crate::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("tenant");
    crate::entitlement::grant(&db, "acme", "coa", None, None)
        .await
        .expect("grant");
    let files = crate::files::Store::in_memory();
    let stranger = Ctx::stranger(&db, &files, "acme").await.expect("stranger");
    let script = stranger.as_script("s1", Vec::new());

    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "coa.verify",
            permission: "coa.public",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Check a signature",
            personal: &[],
            handler: nothing,
        }])
        .expect("registered");

    let open = registry
        .authorize(&stranger, "coa.verify")
        .expect("a stranger may verify");
    assert_eq!(open.name, "coa.verify");

    let refused = registry
        .authorize(&script, "coa.verify")
        .expect_err("a script needs a grant");
    assert_eq!(refused.code, "scripts.not_granted");
}

/// Maintenance refuses a write and leaves a read working (ADR 0049).
#[tokio::test]
async fn a_write_is_refused_while_updating_and_a_read_is_not() {
    let root = std::env::temp_dir().join(format!(
        "xlarge-updating-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let db = crate::db::Db::in_memory().await.expect("memory");
    crate::tenant::create(
        &db,
        crate::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("tenant");
    crate::entitlement::grant(&db, "acme", "book", None, None)
        .await
        .expect("grant");
    let handle = db
        .tenant(&crate::db::TenantId::parse("acme").expect("key"))
        .await
        .expect("handle");
    crate::identity::migrate(&handle).await.expect("identity");
    crate::identity::create_user(
        &handle,
        crate::identity::NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: crate::identity::Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("user");
    let signed = crate::identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await
        .expect("sign in");
    let files = crate::files::Store::folder(&root).expect("files");
    std::fs::write(root.join("maintenance"), b"").expect("flag");
    let ctx = Ctx::open(&db, &files, "acme", &signed.token)
        .await
        .expect("session");
    let mut registry = Registry::new();
    registry
        .add([
            ActionDef {
                name: "book.get",
                permission: "book.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: true,
                summary: "One record",
                personal: &[],
                handler: |_, _| answer(),
            },
            ActionDef {
                name: "book.save",
                permission: "book.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Save",
                personal: &[],
                handler: |_, _| answer(),
            },
        ])
        .expect("registered");
    let read = registry
        .call(&ctx, "book.get", serde_json::json!({}))
        .await
        .expect("a read keeps working");
    assert_eq!(read["name"], "The bottle");
    let refused = registry
        .call(&ctx, "book.save", serde_json::json!({}))
        .await
        .expect_err("a write is refused");
    assert_eq!(refused.code, "updating");
    assert_eq!(refused.status, 503);
    let _ = std::fs::remove_dir_all(&root);
}

static REACHED_THE_LEDGER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// **What an agent's write does decides it, not a list**:
/// a write nobody put in a class that reaches the ledger is
/// refused at that line when an agent runs it, before the ledger moves, with
/// no lending and with one alike. A person's own call runs it as before.
#[tokio::test]
async fn an_agents_write_is_refused_where_it_would_post_and_a_persons_runs() {
    use std::sync::atomic::Ordering;
    let db = crate::db::Db::in_memory().await.expect("memory");
    crate::tenant::create(
        &db,
        crate::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("tenant");
    crate::entitlement::grant(&db, "acme", "book", None, None)
        .await
        .expect("grant");
    let handle = db
        .tenant(&crate::db::TenantId::parse("acme").expect("key"))
        .await
        .expect("handle");
    crate::identity::migrate(&handle).await.expect("identity");
    crate::identity::create_user(
        &handle,
        crate::identity::NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: crate::identity::Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("user");
    let files = crate::files::Store::in_memory();
    let signed = crate::identity::sign_in(&handle, "owner@example.com", "a long enough password")
        .await
        .expect("sign in");
    let person = Ctx::open(&db, &files, "acme", &signed.token)
        .await
        .expect("a person's session");
    let agent_grant = crate::identity::issue_agent_session(&handle, "owner@example.com")
        .await
        .expect("an agent's session");
    let agent = Ctx::open(&db, &files, "acme", &agent_grant.token)
        .await
        .expect("an agent's session");
    assert!(agent.principal().is_agent() && agent.principal().lendings.is_empty());
    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "book.settle",
            permission: "book.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Settle the book, posting it",
            personal: &[],
            handler: |_, _| {
                Box::pin(async {
                    crate::gate::reached(crate::gate::Gate::Money)?;
                    REACHED_THE_LEDGER.store(true, Ordering::SeqCst);
                    Ok(serde_json::json!({ "settled": true }))
                })
            },
        }])
        .expect("registered");
    assert_eq!(registry.gate("book.settle"), crate::gate::Gate::None);

    let refused = registry
        .call(&agent, "book.settle", serde_json::json!({}))
        .await
        .expect_err("an agent posted to the ledger");
    assert_eq!(refused.code, "agent.needs_the_person");
    assert!(
        !REACHED_THE_LEDGER.load(Ordering::SeqCst),
        "the ledger moved"
    );

    let settled = registry
        .call(&person, "book.settle", serde_json::json!({}))
        .await
        .expect("a person settles");
    assert_eq!(settled["settled"], true);
    assert!(REACHED_THE_LEDGER.load(Ordering::SeqCst));

    // Outside any call, the machine's own work, nothing is asked.
    crate::gate::reached(crate::gate::Gate::Outgoing).expect("the machine");
}
