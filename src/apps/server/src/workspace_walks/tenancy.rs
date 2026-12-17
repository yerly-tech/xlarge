//! One server and many workspaces: each address reaches its own, a closed workspace answers as none, and strangers hold only their own turns.
#![cfg(test)]

use crate::walk_helpers::*;

/// The phase-3 audit: strangers with no session — slow bodies at the
/// sign-in door — held every turn a workspace had, so its own people
/// waited and were told the workspace was busy. Strangers have their own
/// few now: with every one of them held, a signed-in person is answered
/// at once.
#[tokio::test]
async fn strangers_holding_every_turn_they_have_do_not_keep_a_workspace_s_people_waiting() {
    let turns = crate::workspaces::Turns::default();
    let (router, _db, _files) = many_at_with(None, turns.clone()).await;
    let (status, grant) = at(
        &router,
        "acme.lab.test",
        "auth.sign_in",
        serde_json::json!({ "email": "owner@example.com", "password": "a long enough password" }),
        None,
    )
    .await;
    assert_eq!(status, 200, "{grant}");
    let token = grant["token"].as_str().expect("a session").to_string();
    let acme = TenantId::parse("acme").expect("a key");
    let strangers = turns.of(&acme, false);
    let _held = strangers
        .clone()
        .try_acquire_many_owned(u32::try_from(crate::workspaces::STRANGERS).expect("a few"))
        .expect("every stranger's turn");
    // Waiting behind the strangers, who never let go, ends as
    // `workspace.busy`: the answer is the proof, not how long it took.
    let (status, answer) = at(
        &router,
        "acme.lab.test",
        "partners.list",
        serde_json::json!({}),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
}

/// A workspace that is not open answers at its address as one that never
/// was: a stranger there learns neither that it exists nor how its
/// account stands (the phase-3 audit).
#[tokio::test]
async fn a_closed_workspace_answers_as_one_that_never_was() {
    let (router, db, _files) = many_at(None).await;
    let sign_in = serde_json::json!({ "email": "owner@example.com",
                                      "password": "a long enough password" });
    let (_, nobody) = at(
        &router,
        "nobody.lab.test",
        "auth.sign_in",
        sign_in.clone(),
        None,
    )
    .await;
    xlarge_platform::tenant::set_state(&db, "acme", xlarge_platform::tenant::State::Suspended)
        .await
        .expect("suspended");
    let (status, closed) = at(&router, "acme.lab.test", "auth.sign_in", sign_in, None).await;
    assert_eq!(status, 404, "{closed}");
    assert_eq!(
        closed, nobody,
        "a closed workspace answered differently from none"
    );
}

/// Spec 004 §3: one server answers for two workspaces at once, each
/// request reaching its own by the address it arrived at, and a request for
/// a workspace that does not exist is refused by code.
// invariant 18
#[tokio::test]
async fn one_server_answers_for_each_workspace_at_its_own_address() {
    let (router, _db, _files) = many_at(None).await;
    let sign_in = serde_json::json!({ "email": "owner@example.com",
                                      "password": "a long enough password" });
    let mut tokens = std::collections::BTreeMap::new();
    for (host, name) in [
        ("acme.lab.test", "Acme's customer"),
        ("globex.lab.test:3001", "Globex's customer"),
    ] {
        let (status, grant) = at(&router, host, "auth.sign_in", sign_in.clone(), None).await;
        assert_eq!(status, 200, "{host}: {grant}");
        let token = grant["token"].as_str().expect("a token").to_string();
        let (status, made) = at(
            &router,
            host,
            "partners.create",
            serde_json::json!({ "name": name }),
            Some(&token),
        )
        .await;
        assert_eq!(status, 200, "{host}: {made}");
        tokens.insert(host, token);
    }
    // Each reads its own rows and nobody else's.
    for (host, own, other) in [
        ("acme.lab.test", "Acme's customer", "Globex's customer"),
        (
            "globex.lab.test:3001",
            "Globex's customer",
            "Acme's customer",
        ),
    ] {
        let (status, listed) = at(
            &router,
            host,
            "partners.list",
            serde_json::json!({}),
            Some(&tokens[host]),
        )
        .await;
        assert_eq!(status, 200, "{host}: {listed}");
        let names: Vec<&str> = listed["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert!(names.contains(&own), "{host}: {names:?}");
        assert!(!names.contains(&other), "{host} sees {other}: {names:?}");
    }
    // A session is its workspace's: carried to the other address it opens
    // nothing, because it is not in that workspace's database at all.
    let (status, refused) = at(
        &router,
        "globex.lab.test",
        "partners.list",
        serde_json::json!({}),
        Some(&tokens["acme.lab.test"]),
    )
    .await;
    assert_eq!(status, 401, "{refused}");
    // A workspace nobody has, a host outside the domain and the bare
    // domain itself are all the same refusal, and none of them reaches a
    // workspace's door.
    for host in [
        "nobody.lab.test",
        "acme.other.test",
        "lab.test",
        "a.b.lab.test",
    ] {
        let (status, refused) = at(&router, host, "auth.sign_in", sign_in.clone(), None).await;
        assert_eq!(status, 404, "{host}: {refused}");
        assert_eq!(refused["code"], "workspace.unknown", "{host}");
    }
}
