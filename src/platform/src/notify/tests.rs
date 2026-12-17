use super::*;

#[tokio::test]
async fn replacing_a_shipped_rule_preserves_edits_disabled_rules_and_personal_rules() -> Result<()>
{
    let db = crate::db::Db::in_memory().await?;
    let handle = db.tenant(&crate::db::TenantId::parse("acme")?).await?;
    crate::identity::migrate(&handle).await?;
    let old = NewRule {
        key: "samples.overdue".into(),
        name: "Old name".into(),
        query: "SELECT id FROM sample".into(),
        code: "samples.overdue".into(),
        level: None,
        role: None,
        link: None,
    };
    let new = NewRule {
        name: "Overdue samples".into(),
        query: "SELECT id FROM sample WHERE overdue = true".into(),
        ..old.clone()
    };
    for (name, query, enabled, author) in [
        ("My name", old.query.as_str(), true, None),
        (old.name.as_str(), "SELECT code FROM sample", true, None),
        (&old.name, &old.query, false, None),
        (&old.name, &old.query, true, Some("keeper")),
        (&old.name, &old.query, true, None),
    ] {
        let input = NewRule {
            name: name.into(),
            query: query.into(),
            ..old.clone()
        };
        if let Some(owner) = author {
            put_owned_rule(&handle, input, owner).await?;
        } else {
            put_rule(&handle, input).await?;
        }
        set_rule_enabled(&handle, &old.key, enabled).await?;
        replace_shipped_rule(&handle, &old.name, &old.query, &new).await?;
        let saved = rules(&handle)
            .await?
            .into_iter()
            .find(|rule| rule.key == old.key)
            .expect("the rule");
        assert_eq!(saved.enabled, enabled);
        assert_eq!(saved.author.as_deref(), author);
        if name == old.name && query == old.query && enabled && author.is_none() {
            assert_eq!(saved.name, new.name);
            assert_eq!(saved.query, new.query);
        } else {
            assert_eq!(saved.name, name);
            assert_eq!(saved.query, query);
        }
    }
    Ok(())
}

#[test]
fn a_rule_ending_in_a_comment_keeps_its_deadline() {
    let asked = bounded("SELECT id FROM sample -- the ones kept too long");
    let last = asked.lines().last().expect("a line");
    assert!(
        last.trim_start().starts_with("TIMEOUT"),
        "the deadline is commented out: {asked}"
    );
}

#[test]
fn a_level_nobody_defined_is_refused() {
    assert_eq!("danger".parse::<Level>().expect("a level"), Level::Danger);
    let err = "shouting".parse::<Level>().expect_err("not a level");
    assert_eq!(err.code, "notify.unknown_level");
}

/// The company console (2026-10-23) logged
/// `surrealdb::method::live: Failed to kill live query … Anonymous access
/// not allowed` every few seconds. A signed-in tab holds the bell, and a
/// record screen holds a follow. Dropping either, the way a tab closing
/// does, must end its query and must not log that warning. Authentication
/// is on, as on the server: without it the driver's kill from a session
/// that never signed in is allowed and the warning never appears.
#[tokio::test(flavor = "current_thread")]
async fn a_client_who_leaves_ends_the_live_queries_without_a_warning() {
    let handle = crate::db::Db::authenticated_memory()
        .await
        .expect("an authenticated database");
    handle
        .conn()
        .query(
            "DEFINE TABLE notification SCHEMALESS;
             DEFINE TABLE note SCHEMALESS;
             CREATE note:one SET title = 'a'",
        )
        .await
        .expect("the tables")
        .check()
        .expect("the tables");

    let logged = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let writer = {
        let logged = logged.clone();
        move || Log(logged.clone())
    };
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(writer)
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    // Another parallel test may have cached these callsites as "never"
    // before this subscriber existed; rebuild them before the watch.
    tracing::callsite::rebuild_interest_cache();

    let bell = watch(handle.clone(), "owner", Role::Owner)
        .await
        .expect("listening");
    let followed = crate::follow::Followable {
        table: "note".into(),
        reads: vec!["note.one".into()],
        changed_by: vec![],
    };
    let following = crate::follow::watch(handle.clone(), "note:one", &followed)
        .await
        .expect("following");
    assert_eq!(
        lives(&handle, "INFO FOR TABLE notification").await,
        1,
        "the bell is open"
    );
    assert_eq!(
        lives(&handle, "INFO FOR TABLE note").await,
        1,
        "the record is followed"
    );
    drop(bell);
    drop(following);

    let until = tokio::time::Instant::now() + crate::db::TEST_BUDGET;
    // bounded: every turn checks `until`, and past it the loop breaks.
    loop {
        let bell_left = lives(&handle, "INFO FOR TABLE notification").await;
        let follow_left = lives(&handle, "INFO FOR TABLE note").await;
        if (bell_left == 0 && follow_left == 0) || tokio::time::Instant::now() > until {
            assert_eq!(bell_left, 0, "the client leaving ends the bell");
            assert_eq!(follow_left, 0, "the client leaving ends the follow");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // The driver's kill is spawned. Give it a turn to say so, if it does.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let logs = String::from_utf8(logged.lock().expect("logs").clone()).expect("text");
    assert!(
        !logs.contains("Failed to kill live query") && !logs.contains("Anonymous access"),
        "a client leaving logged:\n{logs}"
    );
}

async fn lives(handle: &Handle, query: &str) -> usize {
    let mut response = handle.conn().query(query).await.expect("info");
    let info: Option<serde_json::Value> = response.take(0).expect("a row");
    info.and_then(|info| info["lives"].as_object().map(serde_json::Map::len))
        .unwrap_or(0)
}

struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The last listener leaving ends the bell at once. It used to be noticed
/// only once a second, and for that second the map still held the
/// connection's address after the connection itself was gone, so the next
/// database could be given that address and join a query that was not on it.
#[tokio::test]
async fn the_bell_ends_when_its_last_listener_leaves() {
    let tenant = crate::db::TenantId::parse("acme").unwrap();
    let db = crate::db::Db::in_memory().await.unwrap();
    let handle = db.tenant(&tenant).await.unwrap();
    handle
        .conn()
        .query("DEFINE TABLE notification SCHEMALESS")
        .await
        .unwrap()
        .check()
        .unwrap();
    let key = handle.connection_id();
    let listening = watch(handle, "owner", Role::Owner).await.unwrap();
    // The task's first look happens while somebody is still here. What is
    // measured is the look after they leave, which must not wait a second.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        bells()
            .get(&key)
            .map(|bell| bell.connection.connection_id()),
        Some(key),
        "the bell keeps the connection whose address it is filed under"
    );
    drop(listening);
    let until = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
    while bells().contains_key(&key) && tokio::time::Instant::now() < until {
        tokio::task::yield_now().await;
    }
    assert!(
        !bells().contains_key(&key),
        "the bell was still held after its last listener left"
    );
}

#[test]
fn a_message_is_built_from_a_code_and_never_from_a_sentence() {
    let message = Message::to(To::Role(Role::Manager), "partners.duplicate_code")
        .at(Level::Warning)
        .with(serde_json::json!({ "code": "C-000001" }))
        .pointing_at("screen:partners.list");
    assert_eq!(message.code, "partners.duplicate_code");
    assert_eq!(message.level, Level::Warning);
    assert_eq!(message.link.as_deref(), Some("screen:partners.list"));
    assert_eq!(message.params.expect("params")["code"], "C-000001");
}

/// Spec 177. The scanner is off on purpose. The hostile query is one the
/// scanner refuses, written straight into `alert_rule`. The reader is who
/// runs it, so a `NONE` table answers nothing and nothing is raised. The
/// allowed rule still raises, and the notification is written on the
/// workspace handle: the reader may not write that table.
#[tokio::test]
async fn a_hostile_rule_with_the_scanner_off_reads_nothing_and_an_allowed_rule_still_raises() {
    const SEALED: &str = "the-sealed-hash";
    let db = crate::db::Db::connect_as(
        "mem://",
        "yerly",
        Some(crate::db::Credentials {
            username: "root".into(),
            password: "a long server password".into(),
            level: crate::db::Level::Root,
        }),
    )
    .await
    .expect("a database that signs in");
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
    .expect("the workspace");
    let ctx = crate::context::Ctx::system(&db, &crate::files::Store::in_memory(), "acme")
        .await
        .expect("a context");
    crate::identity::migrate(ctx.handle())
        .await
        .expect("the workspace schema");
    crate::identity::create_user(
        ctx.handle(),
        crate::identity::NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("the owner");
    ctx.handle()
        .conn()
        .query(
            "UPDATE app_user SET password_hash = $sealed;
             DEFINE TABLE sample SCHEMALESS PERMISSIONS FOR select FULL;
             CREATE sample:one SET code = 'S-1', overdue = true;",
        )
        .bind(("sealed", SEALED.to_string()))
        .await
        .expect("the sealed account and the open table")
        .check()
        .expect("the sealed account and the open table");

    put_rule(
        ctx.handle(),
        NewRule {
            key: "samples.overdue".into(),
            name: "Samples past their date".into(),
            query: "SELECT record::id(id) AS id, code FROM sample WHERE overdue = true".into(),
            code: "samples.overdue".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: None,
        },
    )
    .await
    .expect("an allowed rule");

    let allowed = evaluate(&ctx).await.expect("the allowed rule runs");
    assert_eq!(allowed.rules, 1);
    assert_eq!(allowed.raised, 1, "the open table still raises");
    assert_eq!(allowed.broken, 0);

    let hostile = "SELECT password_hash FROM app_user";
    assert!(
        crate::surql::reaches_no_secret(hostile).is_err(),
        "the scanner must still refuse this query; the test skips it on purpose"
    );
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('alert_rule', $key) SET
                 key = $key, name = $name, query = $query, code = $code,
                 level = 'warning', enabled = true",
        )
        .bind(("key", "steal".to_string()))
        .bind(("name", "Steal the password".to_string()))
        .bind(("query", hostile.to_string()))
        .bind(("code", "steal".to_string()))
        .await
        .expect("the hostile rule is written past the scanner")
        .check()
        .expect("the hostile rule is written past the scanner");

    let found = run_rules(&ctx, false).await.expect("the pass runs");
    assert_eq!(
        found.broken, 0,
        "a closed table answers nothing, it does not fail"
    );
    assert_eq!(found.raised, 0, "the hostile rule raises nothing");
    assert_eq!(found.already_known, 1, "the allowed rule was already said");

    let mut notes = ctx
        .handle()
        .conn()
        .query("SELECT code, params FROM notification")
        .await
        .expect("the workspace reads its own bell")
        .check()
        .expect("the workspace reads its own bell");
    let notes: Vec<serde_json::Value> = notes.take(0).expect("the bell's rows");
    let written = serde_json::to_string(&notes).unwrap_or_default();
    assert!(
        written.contains("samples.overdue") && written.contains("S-1"),
        "the allowed rule's notification is on the workspace handle; saw {written}"
    );
    assert!(
        !written.contains(SEALED),
        "no notification carries the sealed hash; saw {written}"
    );
    assert_eq!(
        notes.len(),
        1,
        "the hostile rule added no bell; saw {written}"
    );

    let reader = ctx.db().alert(ctx.tenant()).await.expect("the reader");
    let mut closed = reader
        .conn()
        .query("SELECT password_hash FROM app_user")
        .await
        .expect("the reader asks")
        .check()
        .expect("the reader asks");
    let closed: Vec<serde_json::Value> = closed.take(0).expect("the reader's rows");
    assert!(
        closed.is_empty(),
        "the reader reads no credential; saw {closed:?}"
    );
    let mut bell = reader
        .conn()
        .query("SELECT * FROM notification")
        .await
        .expect("the reader asks the bell")
        .check()
        .expect("the reader asks the bell");
    let bell: Vec<serde_json::Value> = bell.take(0).expect("the bell as the reader");
    assert!(
        bell.is_empty(),
        "the reader cannot see the notification it did not write; saw {bell:?}"
    );

    let mut still = ctx
        .handle()
        .conn()
        .query("SELECT password_hash FROM app_user")
        .await
        .expect("the workspace still holds the hash")
        .check()
        .expect("the workspace still holds the hash");
    let still: Vec<serde_json::Value> = still.take(0).expect("the account");
    let still = serde_json::to_string(&still).unwrap_or_default();
    assert!(
        still.contains(SEALED),
        "the empty answer is the permission, not a missing row; saw {still}"
    );
}
