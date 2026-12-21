//! The owner's own takeout walked through the server (spec 082): only the
//! owner asks, reads and downloads; one a day; made by the server's loop and
//! said on the bell and by mail; downloaded through the file route and written
//! in the chain; restored by `tenant import` into a new workspace; and gone
//! after its seven days.
#![cfg(test)]

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::identity::Role;

use crate::walk_helpers::{Fixture, ready};

async fn ask(fixture: &Fixture, token: &str, action: &str) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": {} }),
            Some(token),
        )
        .await
}

async fn download(fixture: &Fixture, token: &str, id: &str) -> (u16, String) {
    fixture
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/export/workspace.takeout_file?shape=file&about={id}"
                ))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
}

/// A takeout marked ready before its bell and mail are sent is still told
/// after a restart: the next round finds it, not only the round that made it.
#[tokio::test]
async fn a_takeout_made_before_a_restart_is_told_after_it() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let (status, asked) = ask(&fixture, &owner, "workspace.takeout_ask").await;
    assert_eq!(status, 200, "{asked}");

    // A server claims and makes it, then stops before it tells the owner.
    let platform = fixture.db.platform().await.expect("the platform");
    let now = fixture.db.clock().now();
    let taken = xlarge_platform::takeout::claim(&platform, now)
        .await
        .expect("the platform")
        .expect("one to make");
    let made = xlarge_platform::takeout::make(&fixture.db, &fixture.files, &taken)
        .await
        .expect("made");
    assert_eq!(made.state, "ready");

    // The next round, after the restart, tells the owner.
    crate::takeout::round(&fixture.db, &fixture.files)
        .await
        .expect("a round");
    let (_, bell) = ask(&fixture, &owner, "notify.list").await;
    assert!(
        bell.to_string().contains("workspace.takeout_ready"),
        "the owner was not told after the restart: {bell}"
    );
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let kinds: Vec<String> = handle
        .conn()
        .query("SELECT VALUE kind FROM mail")
        .await
        .expect("the outbox")
        .take(0)
        .expect("its kinds");
    assert!(
        kinds.iter().any(|kind| kind == "takeout"),
        "no mail was queued after the restart: {kinds:?}"
    );
}

#[tokio::test]
async fn the_owner_alone_asks_downloads_and_restores_a_takeout_once_a_day() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins_as("manager@example.com", Role::Manager).await;
    let operator = fixture
        .joins_as("operator@example.com", Role::Operator)
        .await;

    // Neither a manager nor a member of staff asks for one, or reads the list.
    for token in [&manager, &operator] {
        for action in ["workspace.takeout_ask", "workspace.takeouts"] {
            let (status, refused) = ask(&fixture, token, action).await;
            assert_eq!(status, 403, "{action}: {refused}");
        }
    }

    let (status, asked) = ask(&fixture, &owner, "workspace.takeout_ask").await;
    assert_eq!(status, 200, "{asked}");
    let (status, again) = ask(&fixture, &owner, "workspace.takeout_ask").await;
    assert_eq!(status, 400, "{again}");
    assert_eq!(again["code"], "takeout.today", "{again}");

    // The server's loop makes it, and tells the owner.
    crate::takeout::round(&fixture.db, &fixture.files)
        .await
        .expect("a round");
    let (status, listed) = ask(&fixture, &owner, "workspace.takeouts").await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["list"][0]["state"], "ready", "{listed}");
    assert_eq!(listed["mayAsk"], false, "{listed}");
    let id = listed["list"][0]["id"].as_str().expect("an id").to_string();
    let (_, bell) = ask(&fixture, &owner, "notify.list").await;
    assert!(
        bell.to_string().contains("workspace.takeout_ready"),
        "the owner was not told: {bell}"
    );
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let kinds: Vec<String> = handle
        .conn()
        .query("SELECT VALUE kind FROM mail")
        .await
        .expect("the outbox")
        .take(0)
        .expect("its kinds");
    assert!(
        kinds.iter().any(|kind| kind == "takeout"),
        "no mail was queued: {kinds:?}"
    );

    // Downloaded by the owner alone, and the download is in the chain.
    let (status, refused) = download(&fixture, &manager, &id).await;
    assert_eq!(status, 403, "{refused}");
    let (status, file) = download(&fixture, &owner, &id).await;
    assert_eq!(status, 200, "{}", &file[..file.len().min(300)]);
    assert!(file.contains("xlarge-takeout/"), "not a takeout");
    let chain = xlarge_platform::audit::all(&handle)
        .await
        .expect("the chain");
    assert!(
        chain
            .iter()
            .any(|entry| entry.action == "takeout.downloaded"),
        "the download is not in the chain"
    );

    // It is the file a restore takes: a new workspace from it, its people
    // there.
    let folder = std::env::temp_dir().join(format!("xlarge-owner-takeout-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join("acme.xlarge");
    std::fs::write(&path, &file).expect("the file");
    crate::tenant_command(
        &fixture.db,
        &fixture.files,
        crate::TenantCommand::Import {
            tenant: "acme_again".into(),
            name: None,
            file: path,
            over_deleted: false,
        },
    )
    .await
    .expect("restored");
    let restored = fixture
        .db
        .tenant(&xlarge_platform::db::TenantId::parse("acme_again").expect("a key"))
        .await
        .expect("the restored workspace");
    assert!(
        !xlarge_platform::identity::list_users(&restored)
            .await
            .expect("its people")
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&folder);

    // Seven days on, the server's loop removes it, and it is not handed over.
    let week = fixture.db.clone().with_clock(Clock::days_ahead(8));
    crate::takeout::round(&week, &fixture.files)
        .await
        .expect("a round a week on");
    // Restoring a large schema can outlast the recent sign-in required to
    // download. Ask as the same owner with fresh proof of identity.
    let owner = fixture.owner().await;
    let (status, gone) = download(&fixture, &owner, &id).await;
    assert_eq!(status, 404, "{gone}");
}

/// Once the server is stopping, the takeouts' loop starts no new round and
/// a round under way claims no next takeout; the loop ends, and what was
/// asked for is made after the next start (#32).
#[tokio::test]
async fn the_takeout_loop_starts_no_new_round_once_the_server_is_stopping() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let (status, asked) = ask(&fixture, &owner, "workspace.takeout_ask").await;
    assert_eq!(status, 200, "{asked}");

    // Asked before the loop starts: no round, and the loop ends.
    let (stop, stopping) = crate::serve::stopping();
    stop.send(true).expect("the loop listens");
    let takeouts = crate::takeout::start(fixture.db.clone(), fixture.files.clone(), stopping);
    tokio::time::timeout(std::time::Duration::from_secs(10), takeouts)
        .await
        .expect("a stopping loop ends at once")
        .expect("the loop's task");

    // A round told to stop claims nothing more.
    crate::takeout::round_while(&fixture.db, &fixture.files, || false)
        .await
        .expect("a round");
    let (status, listed) = ask(&fixture, &owner, "workspace.takeouts").await;
    assert_eq!(status, 200, "{listed}");
    assert_ne!(
        listed["list"][0]["state"], "ready",
        "a takeout was made after the stop: {listed}"
    );
}
