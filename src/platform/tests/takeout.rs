//! An owner's own takeout (spec 082): asked once a day, made once by one
//! server, kept seven days outside the workspace's files, and gone with the
//! workspace.

use xlarge_platform::clock::Clock;
use xlarge_platform::db::Db;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::takeout;
use xlarge_platform::tenant;

async fn a_workspace(db: &Db, key: &str) -> Result<()> {
    tenant::migrate(db).await?;
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    Ok(())
}

fn at(instant: &str) -> Clock {
    Clock::fixed(instant).expect("an instant")
}

/// Once a day, never while one is being made, made by the server that took
/// it, kept seven days and counted when downloaded, then removed.
#[tokio::test]
async fn a_takeout_is_asked_once_a_day_made_once_and_kept_seven_days() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(at("2026-10-13T09:00:00Z"));
    let store = Store::in_memory();
    a_workspace(&db, "acme").await?;
    let platform = db.platform().await?;
    let now = db.clock().now();

    let asked = takeout::ask(&platform, "acme", "u1", "2026-10-13", now).await?;
    assert_eq!(asked.state, "waiting");
    let refused = takeout::ask(&platform, "acme", "u1", "2026-10-13", now)
        .await
        .expect_err("a second the same day");
    assert_eq!(refused.code, "takeout.today");
    // The next day, while the first is still waiting.
    let refused = takeout::ask(&platform, "acme", "u1", "2026-10-14", now)
        .await
        .expect_err("one still waiting");
    assert_eq!(refused.code, "takeout.busy");
    // Another workspace's day is its own.
    a_workspace(&db, "beta").await?;
    takeout::ask(&platform, "beta", "u2", "2026-10-13", now).await?;

    // Taken by one server; the other finds nothing of acme's left to take.
    let taken = takeout::claim(&platform, now).await?.expect("one to make");
    assert_eq!(taken.state, "making");
    let other = takeout::claim(&platform, now).await?.expect("beta's");
    assert_ne!(other.tenant, taken.tenant);
    assert!(takeout::claim(&platform, now).await?.is_none());
    // A server that stopped half way gives it up when its lease runs out.
    let later = db.clone().with_clock(at("2026-10-13T12:00:00Z"));
    let again = takeout::claim(&platform, later.clock().now())
        .await?
        .expect("a lease run out");
    assert_eq!(again.id, taken.id);

    let made = takeout::make(&db, &store, &again).await?;
    assert_eq!(made.state, "ready");
    assert!(made.bytes.unwrap_or(0) > 0);
    let kept = store.get(&takeout::key_of(&made.tenant, &made.id)).await?;
    let header = String::from_utf8_lossy(&kept[..kept.len().min(200)]).to_string();
    assert!(header.contains("xlarge-takeout/"), "{header}");
    // Outside the workspace's own files, so the next takeout does not carry it.
    let id = tenant::get(&db, &made.tenant).await?.id()?;
    assert!(
        store
            .keys(&xlarge_platform::files::prefix_of(&id))
            .await?
            .is_empty()
    );

    let opened = takeout::opened(&platform, &made.tenant, &made.id, now).await?;
    assert_eq!(opened.downloads, 1);
    let refused = takeout::opened(&platform, &other.tenant, &made.id, now)
        .await
        .expect_err("another workspace's");
    assert_eq!(refused.code, "takeout.gone");
    assert_eq!(takeout::list(&platform, &made.tenant).await?.len(), 1);

    // Seven days on it is gone, file and all.
    let week = db.clone().with_clock(at("2026-10-20T13:00:00Z"));
    let refused = takeout::opened(&platform, &made.tenant, &made.id, week.clock().now())
        .await
        .expect_err("past its days");
    assert_eq!(refused.code, "takeout.gone");
    assert_eq!(takeout::sweep(&week, &store).await?, 1);
    assert_eq!(
        takeout::one(&platform, &made.tenant, &made.id).await?.state,
        "gone"
    );
    assert!(
        store
            .get(&takeout::key_of(&made.tenant, &made.id))
            .await
            .is_err()
    );

    // A workspace deleted takes its takeouts with it.
    let theirs = takeout::make(&db, &store, &other).await?;
    tenant::delete(&db, &store, &theirs.tenant).await?;
    assert!(takeout::list(&platform, &theirs.tenant).await?.is_empty());
    assert!(
        store
            .get(&takeout::key_of(&theirs.tenant, &theirs.id))
            .await
            .is_err()
    );
    Ok(())
}

/// A worker whose lease ran out may not remove or replace what the worker
/// that took the takeout over finished.
#[tokio::test]
async fn a_worker_whose_lease_ran_out_leaves_the_finished_takeout_alone() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(at("2026-10-13T09:00:00Z"));
    let store = Store::in_memory();
    a_workspace(&db, "acme").await?;
    let platform = db.platform().await?;
    let now = db.clock().now();
    let asked = takeout::ask(&platform, "acme", "u1", "2026-10-13", now).await?;

    // The first worker takes it, and its lease runs out while it is writing.
    let first = takeout::claim(&platform, now).await?.expect("one to make");
    let later = db.clone().with_clock(at("2026-10-13T12:00:00Z"));
    // A second worker takes it over and finishes it.
    let second = takeout::claim(&platform, later.clock().now())
        .await?
        .expect("a lease run out");
    assert_eq!(second.id, first.id);
    let made = takeout::make(&later, &store, &second).await?;
    assert_eq!(made.state, "ready");
    let key = takeout::key_of(&made.tenant, &made.id);
    let finished = store.get(&key).await?;

    // The first worker write then fails, after its lease has gone. A path
    // that is a folder makes writing the part fail.
    let part =
        std::env::temp_dir().join(format!("xlarge-takeout-{}-{}.part", first.tenant, first.id));
    std::fs::create_dir_all(&part).expect("a part path that cannot be written");
    let after = db.clone().with_clock(at("2026-10-13T13:00:00Z"));
    let stale = takeout::make(&after, &store, &first).await?;
    let _ = std::fs::remove_dir(&part);

    assert_eq!(stale.state, "ready", "the stale worker answer");
    assert_eq!(
        takeout::one(&platform, "acme", &asked.id).await?.state,
        "ready",
        "the stale worker marked its replacement takeout failed"
    );
    assert!(
        store.get(&key).await? == finished,
        "the stale worker removed or replaced the file its replacement finished"
    );
    Ok(())
}

/// A takeout's file is one its own run made. What is there under the name is
/// neither emptied nor written into, whatever else calls it.
#[test]
fn a_takeout_is_written_into_a_file_of_its_own() {
    use std::io::Write;
    let folder = std::env::temp_dir().join(format!("xlarge-new-file-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    let part = folder.join("one.part");
    let kept = folder.join("kept");
    std::fs::write(&kept, "kept").expect("a file");
    std::fs::hard_link(&kept, &part).expect("a second name");
    let mut file = takeout::new_file(&part).expect("a new file");
    file.write_all(b"rows").expect("written");
    drop(file);
    assert_eq!(std::fs::read(&kept).expect("kept"), b"kept");
    assert_eq!(std::fs::read(&part).expect("part"), b"rows");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&part).expect("part").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_file(&part).expect("removed");
        std::os::unix::fs::symlink(&kept, &part).expect("a link");
        takeout::new_file(&part).expect("in place of the link");
        assert_eq!(std::fs::read(&kept).expect("kept"), b"kept");
    }
    std::fs::remove_file(&part).expect("removed");
    std::fs::create_dir(&part).expect("a folder in the way");
    takeout::new_file(&part).expect_err("a folder is not taken away");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Eight asks for one workspace at once, each with a session of its own and a
/// pause between the checks and the row: one takeout after every round with
/// the unique index, and more than one in some round without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_asks_at_once_make_one_takeout() -> Result<()> {
    let guarded = race(true).await?;
    assert_eq!(
        guarded, 0,
        "a workspace had two takeouts in {guarded} rounds"
    );
    let unguarded = race(false).await?;
    assert!(
        unguarded > 0,
        "without the index no round went wrong, so this race proves nothing about it"
    );
    Ok(())
}

/// Rounds of eight at once; the number that left more than one takeout.
async fn race(with_the_index: bool) -> Result<usize> {
    const ROUNDS: usize = 6;
    const WRITERS: usize = 8;
    let body = takeout::asking();
    let paused = body.replacen("LET $made", "SLEEP 15ms; LET $made", 1);
    assert_ne!(paused, body, "no pause was put in");
    let mut broken = 0;
    for _ in 0..ROUNDS {
        let db = Db::in_memory().await?;
        a_workspace(&db, "acme").await?;
        let platform = db.platform().await?;
        if !with_the_index {
            platform
                .conn()
                .query("REMOVE INDEX owner_takeout_day ON owner_takeout")
                .await
                .and_then(|response| response.check())
                .map_err(xlarge_platform::error::AppError::from)?;
        }
        let mut sessions = Vec::new();
        for _ in 0..WRITERS {
            sessions.push(platform.own_session().await?);
        }
        let start = std::sync::Arc::new(tokio::sync::Barrier::new(WRITERS));
        let mut writers = Vec::new();
        for platform in sessions {
            let (paused, start) = (paused.clone(), start.clone());
            let now = db.clock().now();
            writers.push(tokio::spawn(async move {
                start.wait().await;
                let _ = platform
                    .guarded(paused)
                    .bind("tenant", "acme")
                    .bind("day", "2026-10-13")
                    .bind("asked_by", "u1")
                    .bind("now", now)
                    .run()
                    .await;
            }));
        }
        for writer in writers {
            writer.await.expect("a writer");
        }
        if takeout::list(&platform, "acme").await?.len() > 1 {
            broken += 1;
        }
    }
    Ok(broken)
}
