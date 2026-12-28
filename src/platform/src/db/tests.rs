use super::*;

#[test]
fn a_storage_failure_at_sign_in_never_triggers_user_repair() {
    use surrealdb::Error;
    use surrealdb::types::{AuthError, ConnectionError};

    for err in [
        Error::connection(
            "storage unavailable".into(),
            ConnectionError::ConnectionFailed,
        ),
        Error::internal("storage unavailable".into()),
    ] {
        for failure in [sign_in::sign_in_error(&err), sign_in::session_error(&err)] {
            assert_eq!(failure.status, 503);
            assert_eq!(failure.code, "db.unreachable");
        }
    }
    for err in [
        Error::not_allowed("invalid credentials".into(), AuthError::InvalidAuth),
        Error::not_found("no record".into(), None),
        Error::internal("The access method does not exist".into()),
    ] {
        assert_eq!(sign_in::sign_in_error(&err).code, "db.refused_sign_in");
    }
}

/// The compiled branch links: macOS asks the malloc zone, glibc calls
/// `malloc_trim`, Windows calls `_heapmin`, and musl returns 0.
#[test]
fn cfg_gap_this_build_can_ask_the_allocator_and_read_what_it_holds() {
    let _released = release_unused_pages();
    let (used, reserved) = allocator_held();
    #[cfg(target_os = "macos")]
    assert!(
        reserved >= used && reserved > 0,
        "used {used}, reserved {reserved}"
    );
    let _ = (used, reserved);
}

/// Windows trims with `_heapmin` and reads the working set. macOS reads
/// the malloc zone. glibc trims with `malloc_trim`. Deleting a branch
/// fails this test on the machines that do not compile it. The names are
/// split so this test is not the text it searches for.
#[test]
fn cfg_gap_windows_trims_with_heapmin_and_reads_the_working_set() {
    let source = include_str!("../db.rs");
    assert!(source.contains(concat!("fn _heap", "min()")));
    assert!(source.contains(concat!("K32", "GetProcessMemoryInfo")));
    assert!(source.contains(concat!("target_os = \"", "windows\"")));
    assert!(source.contains(concat!("malloc_zone_", "pressure_relief")));
    assert!(source.contains(concat!("fn malloc_", "trim(")));
}

/// The password of a workspace's own user is worked out, not kept, so the
/// working out is the thing that must not move. If it ever changes, every
/// workspace on a running server is refused at its next connection and
/// defined again — recoverable, but a surprise nobody asked for — and
/// `scripts/rehearse/confined.sh`, which does the same arithmetic in
/// Python, goes red.
#[test]
fn a_workspace_s_password_is_the_same_arithmetic_every_time() {
    let db = |namespace: &str, password: &str| Db {
        endpoint: "ws://nowhere".into(),
        namespace: namespace.into(),
        credentials: Some(Credentials {
            username: "xlarge".into(),
            password: password.into(),
            level: Level::Namespace,
        }),
        pool: Arc::new(Mutex::new(HashMap::new())),
        live: fresh_live(),
        clock: Arc::new(std::sync::RwLock::new(crate::clock::Clock::System)),
        door_secret: door_secret(None, namespace),
    };
    let one = db("yerly", "a long server password");

    // The same every time, and the shape of a SHA-256 in hex.
    let acme = one.request_password("t_acme").expect("a password");
    assert_eq!(acme, one.request_password("t_acme").expect("again"));
    assert_eq!(acme.len(), 64);
    assert!(acme.chars().all(|c| c.is_ascii_hexdigit()));

    // Pinned, so that a change to the arithmetic is a decision somebody
    // made rather than something that happened.
    assert_eq!(
        acme,
        "b4943eb601ce18e9aa6b9ce4ad801783877a5e705c7d9a523b63de2a6e931677"
    );

    // A different workspace, namespace or server password is a different
    // password, and the separator means two names cannot run together
    // into one.
    assert_ne!(acme, one.request_password("t_globex").expect("another"));
    assert_ne!(
        acme,
        db("other", "a long server password")
            .request_password("t_acme")
            .expect("another namespace")
    );
    assert_ne!(
        acme,
        db("yerly", "another server password")
            .request_password("t_acme")
            .expect("another server")
    );
    // Two names that would run together into the same bytes: namespace
    // `yerly` with database `t_acme`, and namespace `yerlyt` with database
    // `_acme`. Without the separator between them both digests are taken
    // over `…yerlyt_acme` and the two workspaces are handed one password —
    // each able to sign in to the other's database. What stood here
    // compared a digest with `String::new()`, so it held whatever the
    // arithmetic did; this one goes red the moment a separator is dropped.
    // Found by the phase 2 audit, 2026-09-21.
    assert_ne!(
        acme,
        db("yerlyt", "a long server password")
            .request_password("_acme")
            .expect("a namespace whose name runs into the database's")
    );

    // No credentials, no user to be.
    let nobody = Db {
        credentials: None,
        ..db("yerly", "unused")
    };
    assert!(nobody.request_password("t_acme").is_none());

    // The alert reader is the same arithmetic under its own label, so a
    // change is a decision, and the two passwords are never one.
    let reader = one.alert_password("t_acme").expect("a reader password");
    assert_eq!(
        reader,
        "cd0919e4a4a91a8edab3451f59ae404bacb50e7cce227297242cb251643c51d8"
    );
    assert_ne!(reader, acme);
    assert_ne!(
        reader,
        one.alert_password("t_globex").expect("another database")
    );
    assert!(nobody.alert_password("t_acme").is_none());
}

/// One workspace, one alert connection. With nobody to sign in as, the
/// reader is the same connection as the workspace: a second `mem://` would
/// be a second datastore. With a server password, the reader is its own
/// session on that datastore, and a second ask returns the same one.
#[tokio::test]
async fn one_workspace_keeps_one_alert_connection() -> Result<()> {
    let quiet = Db::in_memory().await?;
    let acme = TenantId::parse("acme")?;
    let alert = quiet.alert(&acme).await?;
    let workspace = quiet.tenant(&acme).await?;
    assert_eq!(alert.connection_id(), workspace.connection_id());
    assert_eq!(quiet.pooled().await, 1);

    let db = Db::connect_as(
        "mem://",
        "yerly",
        Some(Credentials {
            username: "root".into(),
            password: "a long server password".into(),
            level: Level::Root,
        }),
    )
    .await?;
    db.define_database("t_acme").await?;
    let server = db.tenant_as_server(&acme).await?;
    let as_workspace = db.tenant(&acme).await?;
    let first = db.alert(&acme).await?;
    let second = db.alert(&acme).await?;
    assert_eq!(first.connection_id(), second.connection_id());
    assert_ne!(first.connection_id(), as_workspace.connection_id());
    assert_ne!(first.connection_id(), server.connection_id());
    assert_eq!(db.pooled().await, 1);
    first.conn().query("RETURN true").await?.check()?;
    as_workspace.conn().query("RETURN true").await?.check()?;
    Ok(())
}

/// Two writers that collided once do not wait exactly as long as each
/// other.
///
/// Measured rather than raced. The defect this guards against —
/// `2 * attempt` milliseconds for everybody — is invisible under any number
/// of concurrent tests, because it is not wrong, only synchronised: each
/// retry is correct and they keep arriving together. What it costs shows up
/// as an occasional 409 to a real caller, which is what
/// `scripts/rehearse/never-negative.sh` measured at four in two hundred.
#[test]
fn a_pause_after_a_collision_is_longer_each_time_and_not_the_same_for_everybody() {
    // Longer each time, so a crowd thins out rather than circling.
    let mut floors: Vec<u128> = (1..=5).map(|n| pause_before(n).as_millis()).collect();
    floors.sort_unstable();
    assert!(
        pause_before(5) > pause_before(1) || floors.first() != floors.last(),
        "the pause does not grow with the attempt"
    );
    // Doubling up to a ceiling, somewhere in the upper half of each step:
    // twelve attempts wait long enough for a crowd to pass.
    let mut total = 0;
    for attempt in 1..=12u32 {
        let waited = pause_before(attempt).as_millis();
        let ceiling = (3u128 << attempt.saturating_sub(1).min(7)).min(200);
        let floor = ceiling - ceiling / 2;
        assert!(
            (floor..=ceiling + 1).contains(&waited),
            "attempt {attempt} waited {waited}ms, outside {floor}..={ceiling}"
        );
        total += waited;
    }
    assert!(total >= 600, "twelve attempts wait only {total}ms in all");

    // And not the same for everybody: a hundred callers asking for the same
    // attempt must not all be handed one number. The jitter comes from the
    // clock, so this is a sample over real time rather than over a seed.
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        seen.insert(pause_before(4).as_millis());
        std::thread::sleep(std::time::Duration::from_nanos(1));
    }
    assert!(
        seen.len() > 1,
        "every caller colliding on attempt 4 waits exactly {seen:?} and collides again"
    );
}

/// Nothing retries a collision on its own terms.
///
/// There were two loops and one of them had the lesson written in a comment
/// the other could not read. A third is the next place to get it wrong, so
/// the rule is that a sleep in a retry asks `pause_before` for the number.
#[test]
fn every_retry_in_the_platform_waits_the_same_way() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut wrong = Vec::new();
    for entry in std::fs::read_dir(&here).expect("the platform's sources") {
        let path = entry.expect("a source file").path();
        if path.extension().is_none_or(|kind| kind != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let code = crate::surql::code_only(&text);
        for (number, line) in code.lines().enumerate() {
            if !line.contains("sleep(") || line.contains("pause_before") {
                continue;
            }
            // A pause that is not about a collision is fine, and there is
            // one: `own_session` polls a new session until it knows its
            // database. That is waiting for something to become true, not
            // waiting for a crowd to thin out, and the right number for it
            // is its own. What is refused is a second answer to *this*
            // question.
            let around = code
                .lines()
                .skip(number.saturating_sub(8))
                .take(16)
                .collect::<Vec<_>>()
                .join(" ");
            if ["conflict", "collid", "duplicate"]
                .iter()
                .any(|word| around.contains(word))
            {
                wrong.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a retry waits on its own terms instead of asking pause_before: {wrong:#?}"
    );
}

#[test]
fn a_websocket_address_has_an_http_twin_and_a_local_one_has_none() {
    assert_eq!(
        http_twin("ws://127.0.0.1:8000").as_deref(),
        Some("http://127.0.0.1:8000")
    );
    assert_eq!(
        http_twin("wss://db.example.com/rpc").as_deref(),
        Some("https://db.example.com")
    );
    // A local engine exports by itself, so there is nothing to swap.
    assert_eq!(http_twin("mem://"), None);
    assert_eq!(http_twin("surrealkv:///var/lib/xlarge"), None);
}

#[tokio::test]
async fn every_handle_on_one_database_uses_the_same_session() -> Result<()> {
    // The in-memory engine sets a cloned session up before it answers, so
    // no test here can see the race a database server has. What can be
    // seen is whether a clone happens at all: two servers saving two
    // hundred partners at once is the rehearsal that shows the rest.
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    let first = db.tenant(&tenant).await?;
    let second = db.tenant(&tenant).await?;
    let copied = first.clone();
    assert!(Arc::ptr_eq(&first.conn, &second.conn));
    assert!(Arc::ptr_eq(&first.conn, &copied.conn));
    assert!(Arc::ptr_eq(&first.turn, &second.turn));

    let other = db.tenant(&TenantId::parse("globex")?).await?;
    assert!(
        !Arc::ptr_eq(&first.conn, &other.conn),
        "another database, another session"
    );
    Ok(())
}

fn aged(db: &Db, database: &str, by: Duration) {
    let mut used = live_lock(&db.live.last_used);
    let at = used.get_mut(database).expect("the workspace was noted");
    *at = at.checked_sub(by).expect("an instant that far back");
}

#[test]
fn a_quiet_workspace_has_no_listener_and_no_recent_request() {
    let now = Instant::now();
    let mut used = HashMap::new();
    used.insert("t_acme".into(), now - Duration::from_secs(1_000));
    used.insert("t_kept".into(), now - Duration::from_secs(10));
    used.insert("platform".into(), now - Duration::from_secs(1_000));
    used.insert("t_busy".into(), now - Duration::from_secs(1_000));
    let mut listeners = HashMap::new();
    listeners.insert("t_busy".into(), 1usize);
    assert_eq!(
        quiet_databases(&used, &listeners, now, Duration::from_secs(15 * 60)),
        vec!["t_acme".to_string()]
    );
}

/// A follow, a bell or a turn keeps the workspace off the quiet list, and
/// letting go of it starts the quiet period rather than continuing the one
/// that was already running.
#[tokio::test]
async fn a_listener_keeps_the_workspace_until_it_leaves() {
    let db = Db::nowhere();
    note_used(&db.live, "t_acme");
    let busy = hold(&db.live, "t_acme");
    aged(&db, "t_acme", Duration::from_secs(10_000));
    assert!(db.reap_idle(Duration::from_secs(1)).await.is_empty());
    drop(busy);
    assert!(
        db.quiet_names(Duration::from_secs(1)).is_empty(),
        "leaving starts the quiet period"
    );
    aged(&db, "t_acme", Duration::from_secs(10_000));
    assert_eq!(
        db.reap_idle(Duration::from_secs(1)).await,
        vec!["t_acme".to_string()]
    );
}

#[test]
fn pages_are_asked_back_while_every_workspace_is_quiet() {
    let db = Db::nowhere();
    assert!(
        !db.release_if_quiet(Duration::from_secs(1)),
        "boot, before any workspace, asks for nothing"
    );
    note_used(&db.live, "t_acme");
    aged(&db, "t_acme", Duration::from_secs(10_000));
    assert!(db.release_if_quiet(Duration::from_secs(15)));
    // A later sweep asks again: a job may have allocated and freed since.
    assert!(db.release_if_quiet(Duration::from_secs(15)));
    let busy = hold(&db.live, "t_acme");
    assert!(!db.release_if_quiet(Duration::from_secs(15)));
    drop(busy);
}

#[tokio::test]
async fn an_in_memory_pool_is_never_reaped() -> Result<()> {
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    db.define_database(&tenant.database()).await?;
    let handle = db.tenant(&tenant).await?;
    handle.note_request();
    let pooled = db.pooled().await;
    aged(&db, &tenant.database(), Duration::from_secs(10_000));
    assert!(db.reap_idle(Duration::from_secs(1)).await.is_empty());
    assert_eq!(db.pooled().await, pooled);
    Ok(())
}

/// Dropping the pool is what `forget` and the idle sweep both do. The next
/// open builds a connection again; an in-memory database is a new
/// datastore, which is why the sweep refuses to reap one.
#[tokio::test]
async fn a_dropped_pool_is_opened_again_on_the_next_request() -> Result<()> {
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    db.define_database(&tenant.database()).await?;
    let first = db.tenant(&tenant).await?;
    assert_eq!(db.pooled().await, 1);
    db.forget(&tenant.database()).await;
    assert_eq!(db.pooled().await, 0);
    let second = db.tenant(&tenant).await?;
    assert_eq!(db.pooled().await, 1);
    assert!(!Arc::ptr_eq(&first.conn, &second.conn));
    Ok(())
}

/// After a reap, the pool entry is gone and the door has dropped its
/// COUNTED handle, so the allocator is not asked while that handle still
/// owns the client (spec 151).
#[tokio::test]
async fn after_a_reap_no_counted_handle_and_no_pool_entry_remain() -> Result<()> {
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    db.define_database(&tenant.database()).await?;
    let handle = db.tenant(&tenant).await?;
    crate::door::counted_in(&handle);
    let name = tenant.database();
    drop(handle);
    assert_eq!(db.pooled().await, 1, "the workspace was opened");
    assert_eq!(
        crate::door::counted_for(&name),
        1,
        "the door counted this database in"
    );

    // The idle sweep: drop the pool, then the COUNTED handle, then ask
    // for pages. In-memory is never reaped (`reap_idle`), so the drop is
    // `forget`, the same retain the sweep uses on a real server.
    db.forget(&name).await;
    crate::door::forget_counts(&name);
    db.release_if_quiet(Duration::from_secs(1));

    assert_eq!(
        crate::door::counted_for(&name),
        0,
        "a COUNTED handle remains after the reap"
    );
    assert_eq!(
        db.pooled().await,
        0,
        "a pooled() entry remains after the reap"
    );
    Ok(())
}

/// A request just after a workspace is registered, and one just after the
/// idle sweep, still see the row the registration wrote.
///
/// The job loop drops the pooled client after a pass (`unpool`). On
/// `mem://`, which is what `just e2e` starts, that client is the
/// datastore. The next request opens an empty one and the database
/// answers NotFound (`kind="NotFound"`, `db.unexpected`). The idle sweep
/// leaves an in-memory database alone for the same reason (spec 151).
#[tokio::test]
async fn a_request_after_a_fresh_workspace_and_after_a_reap_does_not_answer_not_found() -> Result<()>
{
    let db = Db::in_memory().await?;
    let tenant = crate::tenant::create(
        &db,
        crate::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?
    .id()?;
    let handle = db.tenant(&tenant).await?;
    handle
        .conn()
        .query("DEFINE TABLE note SCHEMALESS")
        .await?
        .check()?;
    handle
        .conn()
        .query("CREATE note SET text = 'kept'")
        .await?
        .check()?;
    drop(handle);

    // What the job loop does after its pass, before the next request.
    db.unpool(&tenant.database()).await;
    assert_eq!(read_kept(&db, &tenant).await, "kept");

    let handle = db.tenant(&tenant).await?;
    handle.note_request();
    drop(handle);
    aged(&db, &tenant.database(), Duration::from_secs(10_000));
    let dropped = db.reap_idle(Duration::from_secs(1)).await;
    for name in &dropped {
        crate::door::forget_counts(name);
    }
    db.release_if_quiet(Duration::from_secs(1));
    assert_eq!(read_kept(&db, &tenant).await, "kept");
    Ok(())
}

async fn read_kept(db: &Db, tenant: &TenantId) -> String {
    let handle = db.tenant(tenant).await.expect("the workspace opens");
    let mut response = handle
        .conn()
        .query("SELECT text FROM note WHERE text = 'kept'")
        .await
        .and_then(|response| response.check())
        .unwrap_or_else(|err| {
            panic!(
                "a request answered kind=\"{}\" code=db.unexpected",
                err.kind_str()
            )
        });
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    rows.first()
        .and_then(|row| row.get("text"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string()
}

/// A definition sent in a transaction that fails says why. Every other
/// statement of it answers "was not executed" too, and the first error the
/// response holds is one of those, which told a schema step only
/// `db.unexpected`.
#[tokio::test]
async fn a_definition_that_fails_reports_its_own_error() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("defines")?).await?;
    let refused = define_again_on_conflict_for(
        handle.conn(),
        "BEGIN;
         DEFINE TABLE IF NOT EXISTS defined_then_refused SCHEMALESS;
         THROW '{\"code\":\"schema.the_cause\",\"field\":\"line\"}';
         COMMIT;",
        std::time::Duration::from_millis(50),
    )
    .await
    .expect_err("the THROW refuses the definition");
    assert_eq!(refused.code, "schema.the_cause", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("line"), "{refused:?}");

    // A cause that quotes the placeholder's words is still the cause. Looking
    // for the phrase inside each message dropped this THROW as filler, and the
    // step was told only that the transaction failed without one.
    let quoting = r#"{"code":"schema.cause","params":{"detail":"was not executed due to a failed transaction"}}"#;
    let refused = define_again_on_conflict_for(
        handle.conn(),
        &format!(
            "BEGIN;
             DEFINE TABLE IF NOT EXISTS defined_then_quoted SCHEMALESS;
             THROW '{quoting}';
             COMMIT;"
        ),
        std::time::Duration::from_millis(50),
    )
    .await
    .expect_err("the THROW refuses the definition");
    assert_eq!(refused.code, "schema.cause", "{refused:?}");
    assert_eq!(
        refused.params.get("detail").map(String::as_str),
        Some("was not executed due to a failed transaction"),
        "{refused:?}"
    );

    // The same THROW from a guarded body, which picks its cause the same way.
    let refused = handle
        .guarded(format!(
            "DEFINE TABLE IF NOT EXISTS guarded_then_quoted SCHEMALESS; THROW '{quoting}'"
        ))
        .run()
        .await
        .err()
        .expect("the THROW refuses the body");
    assert_eq!(refused.code, "schema.cause", "{refused:?}");
    Ok(())
}

#[tokio::test]
async fn an_expired_http_session_is_replaced_once_on_the_same_database() -> Result<()> {
    use surrealdb::types::AuthError;

    // Supply the HTTP probe's error and use the authenticated memory engine
    // for the replacement sign-in and database selection.
    let db = Db::connect_as(
        "mem://",
        "yerly",
        Some(Credentials {
            username: "root".into(),
            password: "test password".into(),
            level: Level::Root,
        }),
    )
    .await?;
    let old = db.platform().await?;
    let expired = || {
        surrealdb::Error::not_allowed("The session has expired".into(), AuthError::SessionExpired)
    };
    let fresh = db
        .recover_http_session(old.clone(), As::Server, expired())
        .await?;
    assert!(!Arc::ptr_eq(&old.conn, &fresh.conn));
    assert!(Arc::ptr_eq(&old.turn, &fresh.turn));
    let selected: Option<String> = fresh.conn.query("RETURN session::db()").await?.take(0)?;
    assert_eq!(selected.as_deref(), Some(PLATFORM_DB));
    fresh.conn.query("INFO FOR ROOT").await?.check()?;
    let concurrent = db.recover_http_session(old, As::Server, expired()).await?;
    assert!(Arc::ptr_eq(&fresh.conn, &concurrent.conn));
    assert!(Arc::ptr_eq(&fresh.conn, &db.platform().await?.conn));
    Ok(())
}

/// A slow first attempt that collides once still lands.
///
/// The first attempt reads the row and is held past `RETRY_FOR`, as a loaded
/// machine holds one; the other writer commits in between. The limit alone
/// answered `db.busy` to a write that had been tried once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_first_attempt_that_collides_once_lands() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("slow")?).await?;
    handle
        .conn()
        .query("DEFINE TABLE slow SCHEMALESS; CREATE slow:one SET n = 0;")
        .await?
        .check()?;
    let slow = handle
        .guarded(
            "LET $n = (SELECT VALUE n FROM ONLY slow:one);
             IF $n = 0 { sleep(3200ms) };
             UPDATE slow:one SET n = $n + 1;
             RETURN $n;",
        )
        .run();
    let other = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        handle.guarded("UPDATE slow:one SET n = 10;").run().await
    };
    let (slow, other) = tokio::join!(slow, other);
    other?;
    let read: Option<i64> = slow?.answer()?;
    assert_eq!(
        read,
        Some(10),
        "the second attempt read what the other wrote"
    );
    Ok(())
}

/// The same rule in the loop a definition and a single statement go through,
/// with the limit already behind the first attempt.
#[tokio::test]
async fn a_first_attempt_that_used_up_the_limit_is_not_the_last() -> Result<()> {
    let mut tries = 0;
    let landed = again_on_conflict_for(Duration::ZERO, || {
        tries += 1;
        let answer = if tries == 1 {
            Err(AppError::conflict("db.conflict"))
        } else {
            Ok(tries)
        };
        async move { answer }
    })
    .await?;
    assert_eq!(landed, 2);
    Ok(())
}

/// The tries have an end: a write that collides every time, on a machine that
/// spent the limit on the first, is answered `db.busy` after `LEAST_TRIES`.
#[tokio::test]
async fn a_collision_that_never_ends_is_told_busy_after_the_least_tries() {
    let mut tries = 0;
    let refused = again_on_conflict_for(Duration::ZERO, || {
        tries += 1;
        async { Err::<(), _>(AppError::conflict("db.conflict")) }
    })
    .await
    .expect_err("it never lands");
    assert_eq!(refused.code, "db.busy");
    assert_eq!(tries, guarded::LEAST_TRIES);
}

/// How many tries a write needs when people write one row at the same moment
/// and each attempt outlasts the longest pause: what `LEAST_TRIES` was chosen
/// from. In memory by hand, against a server with `just rehearse slow-tries`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a measurement: just rehearse slow-tries"]
async fn tries_a_slow_contended_write_needs() -> Result<()> {
    const ROUNDS: usize = 10;
    let db = match std::env::var("XLARGE_REHEARSAL_DB") {
        Ok(endpoint) => {
            let credentials = Credentials {
                username: std::env::var("XLARGE_DB_USER").expect("XLARGE_DB_USER"),
                password: std::env::var("XLARGE_DB_PASS").expect("XLARGE_DB_PASS"),
                level: Level::Root,
            };
            Db::connect_as(&endpoint, "rehearsal", Some(credentials)).await?
        }
        Err(_) => Db::in_memory().await?,
    };
    let handle = db.tenant(&TenantId::parse("slow_tries")?).await?;
    handle
        .conn()
        .query("DEFINE TABLE slow SCHEMALESS; UPSERT slow:one SET n = 0;")
        .await?
        .check()?;
    for writers in [2usize, 3, 4, 6, 8, 16] {
        let mut needed = Vec::new();
        for _ in 0..ROUNDS {
            let mut crowd = tokio::task::JoinSet::new();
            for _ in 0..writers {
                let handle = handle.clone();
                crowd.spawn(async move {
                    let mut attempt = 0;
                    loop {
                        attempt += 1;
                        let sent = handle
                            .guarded(
                                "LET $n = (SELECT VALUE n FROM ONLY slow:one);
                                 sleep(400ms);
                                 UPDATE slow:one SET n = $n + 1;",
                            )
                            .attempts(1)
                            .run()
                            .await;
                        match sent {
                            Ok(_) => return attempt,
                            Err(err) => assert_eq!(err.code, "db.busy", "{err:?}"),
                        }
                        tokio::time::sleep(pause_before(attempt)).await;
                    }
                });
            }
            while let Some(attempts) = crowd.join_next().await {
                needed.push(attempts.expect("a writer lands"));
            }
        }
        needed.sort_unstable();
        let within = |most: u32| {
            let landed = needed.iter().filter(|tries| **tries <= most).count();
            format!("{most}: {}%", landed * 100 / needed.len())
        };
        println!(
            "{writers} at once: slowest needed {} tries; landed within {}",
            needed.last().expect("somebody wrote"),
            [1, 2, 3, 4, 5, 6, 8, 10].map(within).join(", ")
        );
    }
    Ok(())
}

/// A session the database no longer knows, or refused to sign in again after
/// its restart, sends nothing. That is a database out of reach, not an
/// unexpected failure; a refused permission still is what it was.
#[test]
fn a_session_that_is_over_is_a_database_out_of_reach() {
    use surrealdb::Error;
    use surrealdb::types::{AuthError, NotFoundError};
    let refused = "There was a problem with authentication";
    for over in [
        Error::not_allowed(refused.into(), AuthError::InvalidAuth),
        Error::internal(refused.into()),
        Error::not_found(
            "Session not found".into(),
            NotFoundError::Session { id: None },
        ),
    ] {
        let said = AppError::from(over);
        assert_eq!((said.code.as_str(), said.status), ("db.unreachable", 503));
    }
    let permission = Error::internal("Not enough permissions to perform this action".into());
    assert_eq!(AppError::from(permission).code, "db.not_permitted");
}

#[tokio::test]
async fn losing_the_reply_is_never_a_conflict() {
    let mut attempts = 0;
    let err = again_on_conflict(|| {
        attempts += 1;
        async {
            Err::<(), _>(AppError::from(surrealdb::Error::connection(
                "connection reset, can be retried".into(),
                surrealdb::types::ConnectionError::ConnectionFailed,
            )))
        }
    })
    .await
    .expect_err("no reply");
    assert_eq!(attempts, 1);
    assert_eq!(err.code, "db.unreachable");
    assert_eq!(err.status, 503);
    // A read says that. Whoever was saving says that nobody knows.
    let write = err.of_a_write();
    assert_eq!(
        (write.code.as_str(), write.status),
        ("db.outcome_unknown", 503)
    );
    assert_eq!(write.of_a_read().code, "db.unreachable");
}
