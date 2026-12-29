use super::*;
use crate::db::{Db, TEST_BUDGET, TenantId};
use crate::schema;

async fn recorded(h: &Handle, module: &str, version: u32) -> Result<()> {
    tokio::time::timeout(TEST_BUDGET, async {
        while schema::current_version(h, module).await? != Some(version) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    })
    .await
    .expect("version after the build")
}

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
    recorded(&handle, "identity", 75).await?;
    let marker: Vec<bool> = handle
        .conn()
        .query("SELECT VALUE definitions_version = NONE FROM _schema_version:identity")
        .await?
        .take(0)?;
    assert_eq!(marker, [true]);
    Ok(())
}

fn index_of(file: &str) -> IndexStatement {
    crate::surql::overwritten_indexes(file).1.remove(0)
}

async fn command(h: &Handle, version: u32, file: &str) -> Result<bool> {
    schema::one_shot(schema::apply(h, "sample", version, file)).await
}

async fn until_started(
    h: &Handle,
    index: &IndexStatement,
    command: impl std::future::Future<Output = Result<bool>>,
) -> Result<()> {
    tokio::select! {
        result = command => panic!("command finished early: {result:?}"),
        result = tokio::time::timeout(TEST_BUDGET, wait_for_start(h,index)) => result.expect("build started"),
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
    let command = command(&handle, 2, &file);
    // Recompute follows send. Both applies must have queued the index
    // before the first one is allowed to build it.
    let release = async {
        while rows(&handle, "sent").await != 2 {
            tokio::task::yield_now().await;
        }
        drop(turn);
        Result::Ok(())
    };
    tokio::time::timeout(TEST_BUDGET, async { tokio::try_join!(command, release) })
        .await
        .expect("both files finished")?;
    let _finished = TURN.lock().await;
    assert_eq!(rows(&handle, "completed").await, 1);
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
    let (outcome, deleted) =
        tokio::join!(biased; build_behind(&handle, ("sample",2), pending), delete);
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
    command(&handle, 2, FILE).await?;
    let index = index_of(FILE);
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
    let index = index_of(CHANGED);
    let setup = "DELETE sample; FOR $i IN 0..15 {
        INSERT INTO sample (SELECT VALUE {n: $this, m: $i, k: $i * 2000 + $this} FROM array::range(0, 2000)) RETURN NONE;
    };";
    handle.conn().query(setup).await?.check()?;
    Ok((handle, index))
}

async fn changing(name: &str) -> Result<(Handle, IndexStatement)> {
    let (handle, index) = populated(name).await?;
    // Finish waiting behind other tests before starting the old build.
    let _turn = TURN.lock().await;
    let old_build = "UPDATE _schema_version:sample SET definitions_version = 3;
        DEFINE INDEX OVERWRITE by_n ON sample FIELDS n CONCURRENTLY;";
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
    command(&handle, 3, CHANGED).await?;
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
    recorded(&handle, "sample", 3).await?;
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
    build_behind(&handle, ("sample", 3), pending).await?;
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
    let file = ("sample", 3);
    tokio::try_join!(watch(&handle, file, &index), watch(&peer, file, &index))?;
    changed(&handle, &index).await?;
    assert_eq!(rows(&handle, "starts").await, 1);
    Ok(())
}

#[tokio::test]
async fn repeated_changes_stop_the_watch_and_degrade_health() -> Result<()> {
    let handle = sample("contended").await?;
    // Simulate a peer replacing the saved definition after every start.
    let replace = "DEFINE FIELD OVERWRITE shown ON _index_fingerprint TYPE option<string>
        VALUE 'DEFINE INDEX by_n ON sample FIELDS n';";
    handle.conn().query(replace).await?.check()?;
    let error = tokio::time::timeout(TEST_BUDGET, command(&handle, 3, CHANGED))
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
    let command = command(&handle, 3, CHANGED);
    tokio::pin!(command);
    until_started(&handle, &index, &mut command).await?;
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
    let by_a = index_of(first);
    tokio::time::timeout(TEST_BUDGET, async {
        schema::apply(&handle, "sample", 2, &format!("{first}\n{FILE}")).await?;
        // Hold the older queue between by_a and by_n until the command
        // in the other process has recorded version 3.
        wait_for_start(&handle, &by_a).await?;
        let pause = TURN.lock().await;
        PROCESS_TURN
            .scope(&OTHER, command(&handle, 3, CHANGED))
            .await?;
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
    let error = build_behind(&handle, ("sample", 2), pending)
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

static OTHER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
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
    let by_a = index_of(first);
    let old = format!("{first}\n{FILE}\nDEFINE INDEX OVERWRITE by_z ON sample FIELDS n;");
    let new = format!("{CHANGED}\n{SECOND}");
    tokio::time::timeout(TEST_BUDGET, async {
        schema::apply(&handle, "sample", 2, &old).await?;
        // Join the FIFO behind by_a. The older by_n gets its turn between
        // the command's by_n and by_c, before version 3 can be recorded.
        wait_for_start(&handle, &by_a).await?;
        command(&handle, 3, &new).await?;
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
    let (handle, index) = populated("processes").await?;
    let peer = handle.own_session().await?;
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 2, FILE).await?;
    let command = PROCESS_TURN.scope(&OTHER, command(&peer, 3, CHANGED));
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
        let command = command(&handle, 3, &new);
        tokio::pin!(command);
        until_started(&handle, &index, &mut command).await?;
    }
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(0));
    assert_eq!(
        schema::migration_version(&handle, "sample", 3).await?,
        Some(1)
    );
    assert!(!schema::apply(&handle, "sample", 2, FILE).await?);
    assert_eq!(rows(&handle, "sample").await, 30000);
    assert_eq!(
        schema::definitions_version(&handle, "sample").await?,
        Some(3)
    );
    assert!(command(&handle, 3, &new).await?);
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    changed(&handle, &index).await?;
    changed(&handle, &index_of(SECOND)).await
}

#[tokio::test]
async fn a_command_rechecks_the_row_when_publication_loses_a_race() -> Result<()> {
    let handle = sample("publication").await?;
    // Another file finishes after the initial read, before we publish.
    let file = format!(
        "{CHANGED}\n-- recompute\nUPDATE _schema_version:sample SET version = 2 WHERE version = 1;"
    );
    command(&handle, 3, &file).await?;
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(3));
    Ok(())
}

#[tokio::test]
async fn an_extension_queue_cannot_replace_another_file_recorded_at_the_same_number() -> Result<()>
{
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
    changed(&handle, &index_of(CHANGED)).await
}

// Reproduce the older writer's committed change during recompute without
// relying on how long either index takes. On a retry the writer is gone.
const INTERFERE: &str = "
-- recompute
IF !record::exists(sample:once) {
    DEFINE INDEX OVERWRITE by_n ON sample FIELDS m;
    CREATE sample:once SET k = -1;
};";

#[tokio::test]
async fn final_check_includes_unique_and_skipped_indexes() -> Result<()> {
    for (name, unique, queued) in [
        ("alone", true, false),
        ("alongside", true, true),
        ("skipped", false, true),
    ] {
        let (h, _) = populated(name).await?;
        command(&h, 1, FILE).await?;
        let wanted = if unique {
            "DEFINE INDEX OVERWRITE by_n ON sample FIELDS k UNIQUE;"
        } else {
            FILE
        };
        let file = format!("{wanted}\n{}{INTERFERE}", if queued { SECOND } else { "" });
        command(&h, 3, &file).await?;
        let index = index_of(wanted);
        let live = found(&h, &index).await?;
        assert!(live.current(&fingerprint(&index)), "{name}: {live:?}");
        assert_eq!(live.shown, Some(expected(&index)));
        if unique {
            let duplicate = h.conn().query("CREATE sample SET k = -1").await?;
            assert!(duplicate.check().is_err());
        }
    }
    Ok(())
}

#[tokio::test]
async fn final_check_cannot_lose_a_write_or_refuse_a_same_number_edit() -> Result<()> {
    for (name, index) in [("lost", ""), ("edited", FILE)] {
        let h = sample(name).await?;
        let file = format!(
            "{index}\n-- recompute\nUPDATE _schema_version:sample SET fingerprint = 'peer' WHERE fingerprint != 'peer';"
        );
        assert!(command(&h, 1, &file).await?);
        assert!(!command(&h, 1, &file).await?);
    }
    Ok(())
}

#[tokio::test]
async fn final_check_bounds_repairs_and_leaves_a_retry() -> Result<()> {
    let h = sample("repeated").await?;
    let wanted = "DEFINE INDEX OVERWRITE by_n ON sample FIELDS n UNIQUE;";
    let file = format!("{wanted}\n-- recompute\n{CHANGED}");
    let error = command(&h, 2, &file).await.expect_err("keeps changing");
    assert_eq!(error.code, "db.index_changed");
    assert!(in_error().iter().any(|s| s == "t_repeated.sample.by_n"));
    assert_eq!(schema::current_version(&h, "sample").await?, Some(1));
    assert!(command(&h, 2, wanted).await?);
    assert!(!in_error().iter().any(|s| s == "t_repeated.sample.by_n"));
    Ok(())
}

#[tokio::test]
async fn final_check_reconciles_interleaved_extensions() -> Result<()> {
    static PEER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let (h, index) = populated("extensions").await?;
    let turn = TURN.lock().await;
    let b = format!("{CHANGED} DEFINE INDEX OVERWRITE by_z ON sample FIELDS n;");
    schema::apply_when_changed(&h, "sample", &b).await?;
    let a = format!("{FILE} {SECOND}");
    // Both chose version 2. Let B replace A's first index while A waits
    // on its second one, then keep B behind the turn until A records.
    let first = PROCESS_TURN.scope(
        &PEER,
        schema::one_shot(schema::apply_when_changed(&h, "sample", &a)),
    );
    tokio::pin!(first);
    until_started(&h, &index_of(SECOND), &mut first).await?;
    drop(turn);
    let _pause = TURN.lock().await;
    changed(&h, &index).await?;
    assert!(first.await?);
    assert_eq!(schema::current_version(&h, "sample").await?, Some(2));
    assert_eq!(
        found(&h, &index).await?.shown,
        Some(expected(&index_of(FILE)))
    );
    Ok(())
}

#[tokio::test]
async fn a_legacy_record_repairs_a_missing_or_wrong_index() -> Result<()> {
    for (name, change) in [
        ("missing", "REMOVE INDEX by_n ON sample;"),
        ("wrong", CHANGED),
        ("extension", CHANGED),
    ] {
        let h = sample(name).await?;
        command(&h, 3, FILE).await?;
        let damage = format!("{change} UPDATE _schema_version:sample SET index_format = NONE;");
        h.conn().query(damage).await?.check()?;
        if name == "extension" {
            assert!(schema::one_shot(schema::apply_when_changed(&h, "sample", FILE)).await?);
        } else {
            assert!(command(&h, 3, FILE).await?);
        }
        assert_eq!(schema::current_version(&h, "sample").await?, Some(3));
        let index = index_of(FILE);
        let live = found(&h, &index).await?;
        assert_eq!(live.shown, Some(expected(&index)));
        assert_eq!(live.status.as_deref(), Some("ready"));
        assert!(!command(&h, 3, FILE).await?);
    }
    Ok(())
}

#[tokio::test]
async fn a_queued_start_conflicts_with_the_final_version_write() -> Result<()> {
    // Run the same interleaving against a disposable SurrealKV server.
    let db = match std::env::var("XLARGE_TEST_SURREALKV_PORT") {
        Ok(port) => {
            Db::connect(
                format!("ws://127.0.0.1:{}", port.parse::<u16>().unwrap()),
                format!("index_test_{}", std::process::id()),
            )
            .await?
        }
        Err(_) => Db::in_memory().await?,
    };
    let h = db.tenant(&TenantId::parse("overlap")?).await?;
    let setup = format!("DEFINE TABLE sample SCHEMALESS; CREATE sample SET n = 1; {FILE}");
    command(&h, 1, &setup).await?;
    h.conn()
        .query("UPDATE _schema_version:sample SET definitions_version = 2")
        .await?
        .check()?;

    // Hold the old start open across the real version 3 check and write.
    let index = index_of(CHANGED);
    let tx = surrealdb::Surreal::clone(h.conn()).begin().await?;
    let mut start = tx
        .query(start_statement(&index))
        .bind(("module", "sample"))
        .bind(("version", 2))
        .bind(("table", "sample"))
        .bind(("name", "by_n"))
        .bind(("wanted", fingerprint(&index)))
        .bind(("expected", expected(&index)))
        .await?
        .check()?;
    assert_eq!(start.take::<Option<bool>>(0)?, Some(true));
    assert!(command(&h, 3, FILE).await?);
    let conflict = tx.commit().await.expect_err("both writers committed");
    assert_eq!(AppError::from(conflict).code, "db.conflict");
    assert_eq!(schema::current_version(&h, "sample").await?, Some(3));
    assert_eq!(
        found(&h, &index).await?.shown,
        Some(expected(&index_of(FILE)))
    );
    Ok(())
}

/// A person saves while the server replaces an index behind them, as it does
/// after an upgrade. SurrealDB undoes the whole write and says the index's
/// build was cancelled. Nothing was stored and the same write is taken a
/// moment later, so it is a collision, tried again like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_an_index_was_replaced_under_is_written_again() -> Result<()> {
    // The write reaches the index before the replacement, and only after it.
    for (name, first) in [("before", "sample"), ("after", "elsewhere")] {
        let handle = sample(name).await?;
        let setup = "DEFINE TABLE elsewhere SCHEMALESS;
            FOR $i IN 0..20 { INSERT INTO sample (SELECT VALUE {n: $this} FROM array::range(0, 500)) RETURN NONE; };
            DEFINE INDEX OVERWRITE by_n ON sample FIELDS n CONCURRENTLY;";
        handle.conn().query(setup).await?.check()?;
        let writer = handle.own_session().await?;
        let write = format!(
            "BEGIN; CREATE {first}:a SET n = 1; SLEEP 2s; CREATE sample:b SET n = 2; COMMIT;"
        );
        let (written, replaced) = tokio::join!(
            crate::db::define_again_on_conflict_for(writer.conn(), &write, TEST_BUDGET),
            async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                handle
                    .conn()
                    .query("DEFINE INDEX OVERWRITE by_n ON sample FIELDS n, m CONCURRENTLY;")
                    .await?
                    .check()
            }
        );
        replaced?;
        written.unwrap_or_else(|err| panic!("{name}: {err:?}"));
        let kept: Vec<i64> = handle
            .conn()
            .query("SELECT VALUE n FROM sample:b")
            .await?
            .take(0)?;
        assert_eq!(kept, [2], "{name}: written once");
    }
    Ok(())
}
