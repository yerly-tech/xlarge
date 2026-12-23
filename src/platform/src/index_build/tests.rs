use super::*;
use crate::db::{Db, TEST_BUDGET, TenantId};
use crate::schema;

#[tokio::test]
async fn only_finished_definitions_count_while_an_index_waits() -> Result<()> {
    let handle = sample("acme").await?;
    schema::carried_versions(&handle, [("identity".into(), Some(74))]).await?;
    assert_eq!(
        schema::definitions_version(&handle, "identity").await?,
        None
    );
    let turn = TURN.lock().await;
    schema::apply(&handle, "identity", 75, FILE).await?;
    assert_eq!(schema::current_version(&handle, "identity").await?, Some(0));
    assert_eq!(
        schema::migration_version(&handle, "identity", 75).await?,
        Some(74)
    );
    assert_eq!(
        schema::definitions_version(&handle, "identity").await?,
        Some(75)
    );
    drop(turn);
    tokio::time::timeout(TEST_BUDGET, async {
        while schema::current_version(&handle, "identity").await? != Some(75) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Result::Ok(())
    })
    .await
    .expect("version after the build")?;
    let marker: Vec<bool> = handle
        .conn()
        .query("SELECT VALUE definitions_version = NONE FROM _schema_version:identity")
        .await?
        .take(0)?;
    assert_eq!(marker, [true]);
    Ok(())
}

fn revision(version: u32) -> AppliedVersion {
    AppliedVersion {
        module: "sample".into(),
        version,
        fingerprint: None,
        applied_at: chrono::Utc::now(),
    }
}

const FILE: &str = "DEFINE INDEX OVERWRITE by_n ON sample FIELDS n;";

async fn sample(name: &str) -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    let setup = "DEFINE TABLE sample SCHEMALESS; CREATE sample SET n = 1;";
    schema::apply(&handle, "sample", 1, setup).await?;
    define_table(&handle).await?;
    Ok(handle)
}

#[tokio::test]
async fn two_applies_queued_behind_the_same_turn_build_once() -> Result<()> {
    let handle = sample("queued").await?;
    // Stamp every write so SurrealDB cannot elide an identical second UPSERT.
    let count_builds = "DEFINE TABLE sent SCHEMALESS;
         DEFINE TABLE completed SCHEMALESS;
         DEFINE FIELD stamp ON _index_fingerprint TYPE uuid VALUE rand::uuid();
         DEFINE EVENT count_build ON _index_fingerprint
         WHEN $after.id = _index_fingerprint:['sample','by_n'] AND $after.shown != NONE
         THEN { CREATE completed; };";
    handle.conn().query(count_builds).await?.check()?;
    let file = format!("{FILE}\n-- recompute\nCREATE sent;");
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 2, &file).await?;
    let command = schema::one_shot(schema::apply(&handle, "sample", 2, &file));
    // Recompute follows send. Both applies must have queued the index
    // before the first one is allowed to build it.
    let release = async {
        let count = "RETURN count(SELECT * FROM sent)";
        while !matches!(handle.conn().query(count).await?.take(0)?, Some(2_i64)) {
            tokio::task::yield_now().await;
        }
        drop(turn);
        Result::Ok(())
    };
    tokio::time::timeout(TEST_BUDGET, async { tokio::try_join!(command, release) })
        .await
        .expect("both files finished")?;
    let _finished = TURN.lock().await;
    let count: Option<i64> = handle
        .conn()
        .query("RETURN count(SELECT * FROM completed)")
        .await?
        .take(0)?;
    assert_eq!(count, Some(1));
    Ok(())
}

#[tokio::test]
async fn a_deleted_workspace_does_not_leave_health_degraded() -> Result<()> {
    use crate::{
        files::Store,
        tenant::{self, NewTenant},
    };
    let db = Db::in_memory().await?;
    let input: NewTenant =
        serde_json::from_str(r#"{"key":"discarded","name":"Discarded"}"#).expect("tenant");
    let record = tenant::create(&db, input).await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    let setup = "DEFINE TABLE sample SCHEMALESS; CREATE sample SET n = 1;";
    handle.conn().query(setup).await?.check()?;
    let indexes = crate::surql::overwritten_indexes(FILE).1;
    let pending = send(&handle, &indexes, true).await?;
    mark(&handle, &indexes[0], true);
    let turn = TURN.lock().await;
    let delete = async {
        tenant::delete(&db, &Store::in_memory(), "discarded").await?;
        drop(turn);
        Result::Ok(())
    };
    let file = revision(2);
    let (outcome, deleted) = tokio::join!(biased; build_behind(&handle, &file, pending), delete);
    deleted?;
    assert!(!in_error().iter().any(|key| key.starts_with("t_discarded.")));
    assert!(outcome.is_err(), "a deleted file must not be recorded");
    // A server in a different process still has its old error in memory.
    mark(&handle, &indexes[0], true);
    forget_deleted(&db).await?;
    assert!(!in_error().iter().any(|key| key.starts_with("t_discarded.")));
    Ok(())
}

#[tokio::test]
async fn the_workspace_names_its_company_while_an_index_is_pending() -> Result<()> {
    let handle = sample("renaming").await?;
    schema::apply(&handle, "identity", 88, "").await?;
    let turn = TURN.lock().await;
    let file =
        format!("DEFINE TABLE company SCHEMALESS; CREATE company:the SET name = 'Company'; {FILE}");
    schema::apply(&handle, "identity", 89, &file).await?;
    crate::identity::use_workspace_name(&handle, "New name").await?;
    let name: Vec<String> = handle
        .conn()
        .query("SELECT VALUE name FROM company:the")
        .await?
        .take(0)?;
    assert_eq!(name, ["New name"]);
    drop(turn);
    Ok(())
}

#[test]
fn a_build_can_progress_for_longer_than_five_minutes() {
    let start = Instant::now();
    let mut progress = Progress::new(start);
    for minute in 0..=90 {
        let now = start + Duration::from_secs(minute * 60);
        let counters = (minute.min(60), minute.saturating_sub(60));
        assert!(!progress.stalled(now, counters));
    }
    assert!(progress.stalled(start + Duration::from_secs(90 * 60) + STALL_AFTER, (60, 30)));
}

#[tokio::test]
async fn a_ready_index_without_a_fingerprint_is_adopted() -> Result<()> {
    let handle = sample("adopt").await?;
    let setup = format!("{FILE} CREATE sample SET n = 2;");
    handle.conn().query(setup).await?.check()?;
    schema::one_shot(schema::apply(&handle, "sample", 2, FILE)).await?;
    let index = crate::surql::overwritten_indexes(FILE).1.remove(0);
    assert!(found(&handle, &index).await?.current(&fingerprint(&index)));
    let info = "RETURN (INFO FOR INDEX by_n ON sample).building.initial";
    let initial: Option<i64> = handle.conn().query(info).await?.take(0)?;
    assert_eq!(initial, Some(1), "the second row was added after the build");
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(2));
    Ok(())
}

const CHANGED: &str = "DEFINE INDEX OVERWRITE by_n ON sample FIELDS m;";

async fn populated(name: &str) -> Result<(Handle, IndexStatement)> {
    let handle = sample(name).await?;
    let index = crate::surql::overwritten_indexes(CHANGED).1.remove(0);
    let setup = "DELETE sample; FOR $i IN 0..15 {
        INSERT INTO sample (SELECT VALUE {n: $this, m: $i} FROM array::range(0, 2000)) RETURN NONE;
    };";
    handle.conn().query(setup).await?.check()?;
    Ok((handle, index))
}

async fn changing(name: &str) -> Result<(Handle, IndexStatement)> {
    let (handle, index) = populated(name).await?;
    // Finish waiting behind other tests before starting the old build.
    let _turn = TURN.lock().await;
    let old_build = "DEFINE INDEX OVERWRITE by_n ON sample FIELDS n CONCURRENTLY;";
    handle.conn().query(old_build).await?.check()?;
    let old = found(&handle, &index).await?;
    assert!(old.shown.unwrap_or_default().ends_with("FIELDS n"));
    assert!(matches!(
        old.status.as_deref(),
        Some("started" | "indexing")
    ));
    Ok((handle, index))
}

async fn changed(handle: &Handle, index: &IndexStatement) -> Result<()> {
    let live = found(handle, index).await?;
    assert!(live.current(&fingerprint(index)), "{live:?}");
    assert!(live.shown.unwrap_or_default().ends_with("FIELDS m"));
    Ok(())
}

#[tokio::test]
async fn one_shot_replaces_an_unfinished_definition() -> Result<()> {
    let (handle, index) = changing("command").await?;
    schema::one_shot(schema::apply(&handle, "sample", 3, CHANGED)).await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    changed(&handle, &index).await
}

#[tokio::test]
async fn server_replaces_an_unfinished_definition() -> Result<()> {
    let (handle, index) = changing("background").await?;
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 3, CHANGED).await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(1));
    drop(turn);
    tokio::time::timeout(TEST_BUDGET, async {
        while schema::current_version(&handle, "sample").await? != Some(3) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Result::Ok(())
    })
    .await
    .expect("the server must record the changed index")?;
    changed(&handle, &index).await
}

#[tokio::test]
async fn old_build_finishes_between_send_and_start() -> Result<()> {
    let (handle, index) = changing("between").await?;
    let pending = send(&handle, std::slice::from_ref(&index), true).await?;
    assert_eq!(pending.len(), 1);
    tokio::time::timeout(TEST_BUDGET, async {
        while found(&handle, &index).await?.status.as_deref() != Some("ready") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Result::Ok(())
    })
    .await
    .expect("old build ready")?;
    build_behind(&handle, &revision(2), pending).await?;
    changed(&handle, &index).await
}

#[tokio::test]
async fn two_starts_replace_the_old_build_once() -> Result<()> {
    let (handle, index) = changing("together").await?;
    let peer = handle.own_session().await?;
    let count = "DEFINE TABLE starts SCHEMALESS;
        DEFINE FIELD stamp ON _index_fingerprint TYPE uuid VALUE rand::uuid();
        DEFINE EVENT count_start ON _index_fingerprint WHEN true THEN { CREATE starts; };";
    handle.conn().query(count).await?.check()?;
    let file = revision(3);
    tokio::try_join!(watch(&handle, &file, &index), watch(&peer, &file, &index))?;
    changed(&handle, &index).await?;
    let starts: Option<i64> = handle
        .conn()
        .query("RETURN count(SELECT * FROM starts)")
        .await?
        .take(0)?;
    assert_eq!(starts, Some(1));
    Ok(())
}

#[tokio::test]
async fn repeated_changes_stop_the_watch_and_degrade_health() -> Result<()> {
    let handle = sample("contended").await?;
    // Simulate a peer replacing the saved definition after every start.
    let replace = "DEFINE FIELD OVERWRITE shown ON _index_fingerprint TYPE option<string>
        VALUE 'DEFINE INDEX by_n ON sample FIELDS n';";
    handle.conn().query(replace).await?.check()?;
    let error = tokio::time::timeout(
        TEST_BUDGET,
        schema::one_shot(schema::apply(&handle, "sample", 3, CHANGED)),
    )
    .await
    .expect("bounded replacements")
    .expect_err("definition keeps changing");
    assert_eq!(error.code, "db.index_changed");
    assert!(
        in_error()
            .iter()
            .any(|key| key == "t_contended.sample.by_n")
    );
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(1));
    Ok(())
}

#[tokio::test]
async fn a_different_ready_definition_during_the_watch_is_replaced() -> Result<()> {
    let (handle, index) = populated("interrupted").await?;
    let wanted = fingerprint(&index);
    let command = schema::one_shot(schema::apply(&handle, "sample", 3, CHANGED));
    tokio::pin!(command);
    // Stop polling the command after it has issued DEFINE. Let an older
    // writer finish its definition before the next observation.
    let started = async {
        while found(&handle, &index).await?.kept_fingerprint.as_ref() != Some(&wanted) {
            tokio::task::yield_now().await;
        }
        Result::Ok(())
    };
    tokio::select! {
        result = &mut command => panic!("command ended before the competing write: {result:?}"),
        result = tokio::time::timeout(TEST_BUDGET, started) => result.expect("wanted build started")?,
    }
    handle.conn().query(FILE).await?.check()?;
    assert_eq!(
        found(&handle, &index).await?.status.as_deref(),
        Some("ready")
    );
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(1));
    command.await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    changed(&handle, &index).await
}

#[tokio::test]
async fn a_queued_older_file_cannot_replace_a_recorded_index() -> Result<()> {
    let (handle, index) = populated("rolling").await?;
    let first = "DEFINE INDEX OVERWRITE by_a ON sample FIELDS n;";
    let by_a = crate::surql::overwritten_indexes(first).1.remove(0);
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 2, &format!("{first}\n{FILE}")).await?;
    let newer = format!(
        "{CHANGED}\n-- recompute\nDEFINE TABLE sent SCHEMALESS PERMISSIONS FOR select FULL;"
    );
    let command = schema::one_shot(schema::apply(&handle, "sample", 3, &newer));
    // Recompute follows send. Queue the command behind by_a, then hold the
    // next turn until version 3 is recorded. The older by_n runs last.
    let pause = async {
        let sent = "RETURN schema::table::exists('sent')";
        while !matches!(handle.conn().query(sent).await?.take(0)?, Some(true)) {
            tokio::task::yield_now().await;
        }
        drop(turn);
        while found(&handle, &by_a).await?.status.is_none() {
            tokio::task::yield_now().await;
        }
        Result::Ok(TURN.lock().await)
    };
    tokio::time::timeout(TEST_BUDGET, async {
        let (_, pause) = tokio::try_join!(biased; command, pause)?;
        assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
        drop(pause);
        let _finished = TURN.lock().await;
        changed(&handle, &index).await?;
        assert!(in_error().iter().any(|key| key == "t_rolling.sample.by_n"));
        Result::Ok(())
    })
    .await
    .expect("both versions finished")
}

#[tokio::test]
async fn newer_definitions_between_send_and_start_block_the_old_build() -> Result<()> {
    let handle = sample("advanced").await?;
    let indexes = crate::surql::overwritten_indexes(FILE).1;
    let pending = send(&handle, &indexes, true).await?;
    handle
        .conn()
        .query("UPDATE _schema_version:sample SET definitions_version = 3")
        .await?
        .check()?;
    let error = build_behind(&handle, &revision(2), pending)
        .await
        .expect_err("obsolete build");
    assert_eq!(error.code, "db.index_superseded");
    assert!(found(&handle, &indexes[0]).await?.shown.is_none());
    assert!(in_error().iter().any(|key| key == "t_advanced.sample.by_n"));
    Ok(())
}

#[test]
fn an_aborted_competing_definition_is_replaced() -> Result<()> {
    let live = Found {
        shown: Some(FILE.into()),
        kept_fingerprint: Some("other".into()),
        status: Some("aborted".into()),
        ..Found::default()
    };
    assert!(live.needs_restart("wanted")?);
    assert_eq!(
        live.needs_restart("other").unwrap_err().code,
        "db.index_watch_ended"
    );
    Ok(())
}

tokio::task_local! {
    pub(super) static PROCESS_TURN: &'static tokio::sync::Mutex<()>;
}

const SECOND: &str = "DEFINE INDEX OVERWRITE by_c ON sample FIELDS m;";

async fn wait_for_start(handle: &Handle, index: &IndexStatement) -> Result<()> {
    let wanted = fingerprint(index);
    while found(handle, index).await?.kept_fingerprint.as_ref() != Some(&wanted) {
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_newer_command_protects_its_first_index_until_the_last_is_ready() -> Result<()> {
    let (handle, index) = populated("interleaved").await?;
    let first = "DEFINE INDEX OVERWRITE by_a ON sample FIELDS n;";
    let by_a = crate::surql::overwritten_indexes(first).1.remove(0);
    let old = format!("{first}\n{FILE}\nDEFINE INDEX OVERWRITE by_z ON sample FIELDS n;");
    let new = format!("{CHANGED}\n{SECOND}");
    tokio::time::timeout(TEST_BUDGET, async {
        schema::apply(&handle, "sample", 2, &old).await?;
        // Join the FIFO behind by_a. The older by_n gets its turn between
        // the command's by_n and by_c, before version 3 can be recorded.
        wait_for_start(&handle, &by_a).await?;
        schema::one_shot(schema::apply(&handle, "sample", 3, &new)).await?;
        let _done = TURN.lock().await;
        assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
        changed(&handle, &index).await?;
        assert!(in_error().contains(&"t_interleaved.sample.by_n".to_owned()));
        Result::Ok(())
    })
    .await
    .expect("both queues finished")
}

#[tokio::test]
async fn a_newer_command_precedes_an_older_queue_in_another_process() -> Result<()> {
    static OTHER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let (handle, index) = populated("processes").await?;
    let peer = handle.own_session().await?;
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 2, FILE).await?;
    let command = PROCESS_TURN.scope(
        &OTHER,
        schema::one_shot(schema::apply(&peer, "sample", 3, CHANGED)),
    );
    let older = async {
        wait_for_start(&handle, &index).await?;
        drop(turn);
        let _done = TURN.lock().await;
        Result::Ok(())
    };
    tokio::time::timeout(TEST_BUDGET, async { tokio::try_join!(command, older) })
        .await
        .expect("both processes finished")?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    changed(&handle, &index).await
}

#[tokio::test]
async fn a_killed_command_can_resume_while_an_older_server_serves() -> Result<()> {
    let (handle, index) = populated("killed").await?;
    schema::carried_versions(&handle, [("sample".into(), Some(1))]).await?;
    let new = format!("{CHANGED}\n{SECOND}");
    {
        let command = schema::one_shot(schema::apply(&handle, "sample", 3, &new));
        tokio::pin!(command);
        tokio::select! {
            result = &mut command => panic!("command finished early: {result:?}"),
            result = tokio::time::timeout(TEST_BUDGET, wait_for_start(&handle, &index)) => result.expect("first build started")?,
        }
    }
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(0));
    assert_eq!(
        schema::migration_version(&handle, "sample", 3).await?,
        Some(1)
    );
    assert!(!schema::apply(&handle, "sample", 2, FILE).await?);
    let rows: Option<i64> = handle
        .conn()
        .query("RETURN count(SELECT * FROM sample)")
        .await?
        .take(0)?;
    assert_eq!(rows, Some(30000));
    assert_eq!(
        schema::definitions_version(&handle, "sample").await?,
        Some(3)
    );
    assert!(schema::one_shot(schema::apply(&handle, "sample", 3, &new)).await?);
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    changed(&handle, &index).await?;
    changed(
        &handle,
        &crate::surql::overwritten_indexes(SECOND).1.remove(0),
    )
    .await
}

#[tokio::test]
async fn a_command_rechecks_the_row_when_publication_loses_a_race() -> Result<()> {
    let handle = sample("publication").await?;
    // Another file finishes after the initial read, before we publish.
    let file = format!(
        "{CHANGED}\n-- recompute\nUPDATE _schema_version:sample SET version = 2 WHERE version = 1;"
    );
    schema::one_shot(schema::apply(&handle, "sample", 3, &file)).await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    Ok(())
}

#[tokio::test]
async fn an_extension_queue_cannot_replace_another_file_recorded_at_the_same_number() -> Result<()>
{
    static OTHER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let handle = sample("equal").await?;
    let turn = TURN.lock().await;
    schema::apply_when_changed(&handle, "sample", FILE).await?;
    PROCESS_TURN
        .scope(
            &OTHER,
            schema::one_shot(schema::apply_when_changed(&handle, "sample", CHANGED)),
        )
        .await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(2));
    drop(turn);
    let _done = TURN.lock().await;
    changed(
        &handle,
        &crate::surql::overwritten_indexes(CHANGED).1.remove(0),
    )
    .await
}
