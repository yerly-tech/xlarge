use super::*;
use crate::db::{Db, TEST_BUDGET, TenantId};
use crate::schema;

#[tokio::test]
async fn only_finished_definitions_count_while_an_index_waits() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::carried_versions(&handle, [("identity".into(), Some(74))]).await?;
    assert_eq!(
        schema::definitions_version(&handle, "identity").await?,
        None
    );
    handle
        .conn()
        .query("DEFINE TABLE pending SCHEMALESS; CREATE pending SET n = 1;")
        .await?
        .check()?;
    let file = "DEFINE INDEX OVERWRITE by_n ON pending FIELDS n;";
    let turn = TURN.lock().await;
    schema::apply(&handle, "identity", 75, file).await?;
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

const FILE: &str = "DEFINE INDEX OVERWRITE by_n ON sample FIELDS n;";

async fn sample(name: &str) -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    schema::apply(&handle, "sample", 1, "DEFINE TABLE sample SCHEMALESS;").await?;
    handle
        .conn()
        .query("CREATE sample SET n = 1;")
        .await?
        .check()?;
    define_table(&handle).await?;
    Ok(handle)
}

#[tokio::test]
async fn two_applies_queued_behind_the_same_turn_build_once() -> Result<()> {
    let handle = sample("queued").await?;
    // Stamp every write so SurrealDB cannot elide an identical second UPSERT.
    handle
        .conn()
        .query(
            "DEFINE TABLE completed SCHEMALESS;
         DEFINE FIELD stamp ON _index_fingerprint TYPE uuid VALUE rand::uuid();
         DEFINE EVENT count_build ON _index_fingerprint
         WHEN $after.id = _index_fingerprint:['sample','by_n'] AND $after.shown != NONE
         THEN { CREATE completed; };",
        )
        .await?
        .check()?;
    let file = format!("{FILE}\n-- recompute\nCREATE sent;");
    handle
        .conn()
        .query("DEFINE TABLE sent SCHEMALESS;")
        .await?
        .check()?;
    let turn = TURN.lock().await;
    schema::apply(&handle, "sample", 2, &file).await?;
    let command = schema::one_shot(schema::apply(&handle, "sample", 2, &file));
    // Recompute follows send. Both applies must have queued the index
    // before the first one is allowed to build it.
    let (result, queued) = tokio::join!(command, async {
        tokio::time::timeout(TEST_BUDGET, async {
            loop {
                let sent: Option<i64> = handle
                    .conn()
                    .query("RETURN count(SELECT * FROM sent)")
                    .await?
                    .take(0)?;
                if sent == Some(2) {
                    return Result::Ok(());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both files reached recompute")?;
        drop(turn);
        Result::Ok(())
    });
    queued?;
    result?;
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
    let record = tenant::create(
        &db,
        NewTenant {
            key: "discarded".into(),
            name: "Discarded".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    handle
        .conn()
        .query("DEFINE TABLE sample SCHEMALESS; CREATE sample SET n = 1")
        .await?
        .check()?;
    let indexes = crate::surql::overwritten_indexes(FILE).1;
    let pending = send(&handle, &indexes, true).await?;
    mark(&handle, &indexes[0], true);
    let turn = TURN.lock().await;
    let delete = async {
        tenant::delete(&db, &Store::in_memory(), "discarded").await?;
        drop(turn);
        Result::Ok(())
    };
    let (outcome, deleted) = tokio::join!(biased; build_behind(&handle, pending), delete);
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
async fn a_ready_index_without_a_receipt_is_adopted() -> Result<()> {
    let handle = sample("adopt").await?;
    handle.conn().query(FILE).await?.check()?;
    handle
        .conn()
        .query("CREATE sample SET n = 2")
        .await?
        .check()?;
    schema::one_shot(schema::apply(&handle, "sample", 2, FILE)).await?;
    let index = crate::surql::overwritten_indexes(FILE).1.remove(0);
    assert!(found(&handle, &index).await?.current(&fingerprint(&index)));
    assert_eq!(schema::current_version(&handle, "sample").await?, Some(2));
    Ok(())
}
