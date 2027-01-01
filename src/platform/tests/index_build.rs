//! A schema file sent again rebuilds only the indexes that need it (spec 139).
//!
//! On SurrealDB 3.3.4 `DEFINE INDEX … OVERWRITE` over an index that is there
//! rebuilds it from every row, the same definition included. `INFO FOR INDEX`
//! says how many rows a build started over (`initial`), which is how these
//! tests tell an index left alone from one built again: rows written after
//! the first build are counted only by a second.

use std::time::Duration;

use xlarge_platform::db::{Db, Handle, TEST_BUDGET, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::{index_build, schema};

async fn a_workspace() -> Result<Handle> {
    let db = Db::in_memory().await?;
    db.tenant(&TenantId::parse("acme")?).await
}

/// `building` from `INFO FOR INDEX`: its status and the rows it started over.
/// An index not there yet, its background build still waiting its turn, is
/// `none`.
async fn building(handle: &Handle, index: &str, table: &str) -> Result<(String, Option<i64>)> {
    let info: Vec<serde_json::Value> = handle
        .conn()
        .query(format!("INFO FOR INDEX {index} ON {table}"))
        .await?
        .take(0)
        .unwrap_or_default();
    let building = info
        .first()
        .and_then(|i| i.get("building"))
        .cloned()
        .unwrap_or_default();
    Ok((
        building
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("none")
            .to_string(),
        building.get("initial").and_then(serde_json::Value::as_i64),
    ))
}

async fn ready(handle: &Handle, index: &str, table: &str) -> Result<Option<i64>> {
    tokio::time::timeout(TEST_BUDGET, async {
        // bounded: TEST_BUDGET above covers all polls, including the database reads.
        loop {
            let (status, initial) = building(handle, index, table).await?;
            if status == "ready" {
                return Ok(initial);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("index ready")
}

pub(super) async fn recorded(handle: &Handle, module: &str, version: u32) -> Result<()> {
    tokio::time::timeout(TEST_BUDGET, async {
        while schema::current_version(handle, module).await? != Some(version) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    })
    .await
    .expect("file recorded without another apply")
}

async fn rows(handle: &Handle, statement: &str) -> Result<()> {
    handle.conn().query(statement.to_string()).await?.check()?;
    Ok(())
}

const NOTES: &str = "DEFINE TABLE OVERWRITE ib_note SCHEMAFULL;
DEFINE FIELD OVERWRITE text ON ib_note TYPE string;
DEFINE FIELD OVERWRITE seen ON ib_note TYPE option<bool>;
DEFINE INDEX OVERWRITE ib_note_text ON ib_note FIELDS text;
DEFINE INDEX OVERWRITE ib_note_once ON ib_note FIELDS text UNIQUE;
";

const FIVE_NOTES: &str = "FOR $n IN 1..=5 { CREATE ib_note SET text = <string> $n };";

#[tokio::test]
async fn a_file_changed_elsewhere_rebuilds_none_of_its_indexes() -> Result<()> {
    let handle = a_workspace().await?;
    assert!(schema::apply(&handle, "ib_notes", 1, NOTES).await?);
    rows(&handle, FIVE_NOTES).await?;
    let before = (
        building(&handle, "ib_note_text", "ib_note").await?,
        building(&handle, "ib_note_once", "ib_note").await?,
    );
    assert_eq!(before.0.0, "ready");

    // A field added, the indexes as they were, written with other spaces.
    let changed = format!(
        "{}DEFINE FIELD OVERWRITE kind ON ib_note TYPE option<string>;\n",
        NOTES.replace("FIELDS text UNIQUE", "FIELDS   text\n    UNIQUE")
    );
    assert!(schema::apply(&handle, "ib_notes", 1, &changed).await?);
    assert_eq!(
        (
            building(&handle, "ib_note_text", "ib_note").await?,
            building(&handle, "ib_note_once", "ib_note").await?,
        ),
        before,
        "an index whose definition did not change was built again"
    );

    // The ordinary index changed: built again, behind the apply, over all five.
    let moved = changed.replace(
        "ib_note_text ON ib_note FIELDS text;",
        "ib_note_text ON ib_note FIELDS text, seen;",
    );
    assert!(schema::apply(&handle, "ib_notes", 1, &moved).await?);
    // Until its turn comes the old index stands, `ready` over none of the five:
    // the fingerprint, written once the new one is `ready`, is what says the
    // new one was built. Ten seconds at most; another test's build may be
    // ahead of it in the turn.
    let mut rebuilt = false;
    for _ in 0..200 {
        let kept: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT VALUE shown FROM _index_fingerprint:['ib_note', 'ib_note_text']")
            .await?
            .take(0)?;
        if kept
            .first()
            .and_then(|s| s.as_str())
            .is_some_and(|s| s.contains("text, seen"))
        {
            rebuilt = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(rebuilt, "the changed index's fingerprint was never written");
    assert_eq!(ready(&handle, "ib_note_text", "ib_note").await?, Some(5));
    assert_eq!(
        building(&handle, "ib_note_once", "ib_note").await?,
        before.1,
        "the UNIQUE index beside it was built again"
    );
    Ok(())
}

#[tokio::test]
async fn a_lost_fingerprint_rebuilds_and_never_skips() -> Result<()> {
    let handle = a_workspace().await?;
    assert!(schema::apply(&handle, "ib_notes", 1, NOTES).await?);
    rows(&handle, FIVE_NOTES).await?;
    rows(
        &handle,
        "DELETE _index_fingerprint:['ib_note', 'ib_note_once'];",
    )
    .await?;
    let changed = format!("{NOTES}DEFINE FIELD OVERWRITE kind ON ib_note TYPE option<string>;\n");
    assert!(schema::apply(&handle, "ib_notes", 1, &changed).await?);
    // A UNIQUE index is built before the apply returns.
    assert_eq!(
        building(&handle, "ib_note_once", "ib_note").await?,
        ("ready".to_string(), Some(5))
    );
    Ok(())
}

#[tokio::test]
async fn a_new_unique_index_over_a_duplicate_stops_the_apply_and_names_it() -> Result<()> {
    let handle = a_workspace().await?;
    let before = "DEFINE TABLE OVERWRITE ib_dup SCHEMAFULL;
                  DEFINE FIELD OVERWRITE text ON ib_dup TYPE string;";
    assert!(schema::apply(&handle, "ib_dups", 1, before).await?);
    rows(
        &handle,
        "CREATE ib_dup:a SET text = 'same'; CREATE ib_dup:b SET text = 'same';",
    )
    .await?;
    let after =
        format!("{before}\nDEFINE INDEX OVERWRITE ib_dup_once ON ib_dup FIELDS text UNIQUE;");
    let refused = schema::apply(&handle, "ib_dups", 1, &after)
        .await
        .expect_err("a UNIQUE index over a duplicate");
    assert_eq!(
        refused.params.get("index").map(String::as_str),
        Some("ib_dup.ib_dup_once"),
        "{refused:?}"
    );
    assert!(
        index_build::in_error()
            .iter()
            .any(|i| i.ends_with("ib_dup.ib_dup_once"))
    );
    // Not recorded as applied: the next boot offers the file again, and with
    // the duplicate gone it goes through.
    rows(&handle, "DELETE ib_dup:b;").await?;
    assert!(schema::apply(&handle, "ib_dups", 1, &after).await?);
    assert_eq!(building(&handle, "ib_dup_once", "ib_dup").await?.0, "ready");
    assert!(
        !index_build::in_error()
            .iter()
            .any(|i| i.ends_with("ib_dup.ib_dup_once"))
    );
    Ok(())
}

#[tokio::test]
async fn an_index_in_error_is_built_again_though_its_fingerprint_matches() -> Result<()> {
    let handle = a_workspace().await?;
    let file = "DEFINE TABLE OVERWRITE ib_err SCHEMAFULL;
                DEFINE FIELD OVERWRITE text ON ib_err TYPE string;
                DEFINE INDEX OVERWRITE ib_err_once ON ib_err FIELDS text UNIQUE;";
    assert!(schema::apply(&handle, "ib_errs", 1, file).await?);
    // The way 3.3.4 leaves a UNIQUE index in error: rebuilt CONCURRENTLY over
    // a duplicate, which it lets in (spec 139, measured).
    rows(
        &handle,
        "REMOVE INDEX ib_err_once ON ib_err;
         CREATE ib_err:a SET text = 'same'; CREATE ib_err:b SET text = 'same';
         DEFINE INDEX ib_err_once ON ib_err FIELDS text UNIQUE CONCURRENTLY;",
    )
    .await?;
    for _ in 0..200 {
        if building(&handle, "ib_err_once", "ib_err").await?.0 == "error" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(building(&handle, "ib_err_once", "ib_err").await?.0, "error");
    let next = format!("{file}\nDEFINE FIELD OVERWRITE kind ON ib_err TYPE option<string>;");
    // Its fingerprint matches, and it is still built again, and refused.
    let refused = schema::apply(&handle, "ib_errs", 1, &next)
        .await
        .expect_err("rebuilt over the duplicate");
    assert_eq!(
        refused.params.get("index").map(String::as_str),
        Some("ib_err.ib_err_once"),
        "{refused}"
    );
    assert!(
        index_build::in_error()
            .iter()
            .any(|i| i.ends_with("ib_err.ib_err_once"))
    );
    rows(&handle, "DELETE ib_err:b;").await?;
    assert!(schema::apply(&handle, "ib_errs", 1, &next).await?);
    assert_eq!(building(&handle, "ib_err_once", "ib_err").await?.0, "ready");
    Ok(())
}

#[tokio::test]
async fn an_empty_table_finishes_its_new_index_in_the_first_schema_pass() -> Result<()> {
    let handle = a_workspace().await?;
    let file = "DEFINE TABLE OVERWRITE ib_empty SCHEMAFULL;
                DEFINE FIELD OVERWRITE text ON ib_empty TYPE string;";
    assert!(schema::apply(&handle, "ib_empty", 1, file).await?);
    let changed = format!("{file}\nDEFINE INDEX OVERWRITE ib_empty_text ON ib_empty FIELDS text;");
    assert!(schema::apply(&handle, "ib_empty", 2, &changed).await?);
    assert_eq!(schema::current_version(&handle, "ib_empty").await?, Some(2));
    assert_eq!(
        building(&handle, "ib_empty_text", "ib_empty").await?.0,
        "ready"
    );
    assert!(!schema::apply(&handle, "ib_empty", 2, &changed).await?);
    Ok(())
}

#[tokio::test]
async fn the_last_build_records_the_file_and_its_storage_upgrade() -> Result<()> {
    let handle = a_workspace().await?;
    let original = format!(
        "{NOTES}
        DEFINE FIELD OVERWRITE at ON ib_note TYPE datetime DEFAULT time::now();
        DEFINE INDEX OVERWRITE ib_at ON ib_note FIELDS at;"
    );
    schema::apply(&handle, "notes", 1, &original).await?;
    rows(&handle, FIVE_NOTES).await?;
    rows(
        &handle,
        "UPDATE _schema_version:notes SET index_format = NONE",
    )
    .await?;
    let changed = format!(
        "{original}
        DEFINE INDEX OVERWRITE ib_seen ON ib_note FIELDS seen;
        DEFINE INDEX OVERWRITE ib_pair ON ib_note FIELDS seen, text;"
    );
    assert!(schema::apply(&handle, "notes", 2, &changed).await?);
    assert_eq!(schema::current_version(&handle, "notes").await?, Some(1));
    recorded(&handle, "notes", 2).await?;
    assert_eq!(building(&handle, "ib_at", "ib_note").await?.1, Some(5));
    for index in ["ib_seen", "ib_pair"] {
        assert_eq!(building(&handle, index, "ib_note").await?.0, "ready");
    }
    assert!(!schema::apply(&handle, "notes", 2, &changed).await?);
    Ok(())
}

#[tokio::test]
async fn concurrent_extensions_record_one_revision() -> Result<()> {
    let handle = a_workspace().await?;
    schema::apply(&handle, "notes", 1, NOTES).await?;
    rows(&handle, FIVE_NOTES).await?;
    let key = "more__extends";
    schema::apply_when_changed(&handle, key, "").await?;
    let file = "DEFINE INDEX OVERWRITE ib_more ON ib_note FIELDS seen;";
    let (one, two) = tokio::join!(
        schema::apply_when_changed(&handle, key, file),
        schema::apply_when_changed(&handle, key, file)
    );
    one?;
    two?;
    recorded(&handle, key, 2).await?;
    assert!(!schema::apply_when_changed(&handle, key, file).await?);
    Ok(())
}

#[tokio::test]
async fn a_failed_background_build_leaves_the_file_for_a_later_start() -> Result<()> {
    let handle = a_workspace().await?;
    schema::apply(&handle, "notes", 1, NOTES).await?;
    rows(&handle, FIVE_NOTES).await?;
    let fixed = format!("{NOTES}DEFINE INDEX OVERWRITE ib_retry ON ib_note FIELDS seen");
    schema::apply(&handle, "notes", 2, &format!("{fixed} INVALID;")).await?;
    tokio::time::timeout(TEST_BUDGET, async {
        while !index_build::in_error()
            .iter()
            .any(|i| i.ends_with("ib_note.ib_retry"))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("build failure reported");
    assert_eq!(schema::current_version(&handle, "notes").await?, Some(1));
    assert!(schema::apply(&handle, "notes", 2, &format!("{fixed};")).await?);
    recorded(&handle, "notes", 2).await?;
    assert_eq!(building(&handle, "ib_retry", "ib_note").await?.0, "ready");
    Ok(())
}

#[tokio::test]
async fn unchanged_legacy_schema_rebuilds_affected_indexes_once() -> Result<()> {
    const SCHEMA: &str = "DEFINE TABLE OVERWRITE item SCHEMAFULL;
        DEFINE FIELD OVERWRITE name ON item TYPE string;
        DEFINE FIELD OVERWRITE price ON item TYPE decimal;
        DEFINE FIELD OVERWRITE at ON item TYPE datetime DEFAULT time::now();
        DEFINE INDEX OVERWRITE item_name ON item FIELDS name FULLTEXT ANALYZER xlarge_search BM25;
        DEFINE INDEX OVERWRITE item_price ON item FIELDS price;
        DEFINE INDEX OVERWRITE item_at ON item FIELDS at;";
    let handle = a_workspace().await?;
    schema::apply(&handle, "items", 1, SCHEMA).await?;
    rows(
        &handle,
        "CREATE item:a SET name = 'Apricot', price = 0.10dec;
        UPDATE _schema_version:items SET index_format = NONE;",
    )
    .await?;
    assert!(schema::apply(&handle, "items", 1, SCHEMA).await?);
    rows(
        &handle,
        "CREATE item:b SET name = 'Berry', price = 0.20dec;",
    )
    .await?;
    assert!(!schema::apply(&handle, "items", 1, SCHEMA).await?);
    for index in ["item_name", "item_price", "item_at"] {
        assert_eq!(ready(&handle, index, "item").await?, Some(1), "{index}");
    }
    Ok(())
}

/// The rebuild reads what the database holds, not the file's text: a module's
/// index over a field another module types is rebuilt, whether the index is
/// written `IF NOT EXISTS` or plain, and so is one over a field nobody typed.
#[tokio::test]
async fn a_datetime_index_over_another_module_s_field_is_rebuilt() -> Result<()> {
    const BASE: &str = "DEFINE TABLE OVERWRITE visit SCHEMAFULL;
        DEFINE FIELD OVERWRITE at ON visit TYPE datetime;
        DEFINE FIELD OVERWRITE who ON visit TYPE string;
        DEFINE TABLE OVERWRITE tally SCHEMALESS;";
    const PLANS: &str = "DEFINE INDEX IF NOT EXISTS visit_at ON visit FIELDS at;
        DEFINE INDEX visit_who ON TABLE visit FIELDS who;
        DEFINE INDEX IF NOT EXISTS tally_amount ON tally FIELDS amount;";
    let handle = a_workspace().await?;
    schema::apply(&handle, "base", 1, BASE).await?;
    schema::apply(&handle, "plans", 1, PLANS).await?;
    for index in ["visit_at", "tally_amount"] {
        let table = index.split('_').next().unwrap_or_default();
        assert_eq!(ready(&handle, index, table).await?, Some(0), "{index}");
    }
    rows(
        &handle,
        "CREATE visit:a SET at = d'2026-01-01T00:00:00.001Z', who = 'Ada';
        CREATE tally:a SET amount = 1.10dec;
        UPDATE _schema_version SET index_format = NONE;",
    )
    .await?;
    assert!(schema::apply(&handle, "plans", 1, PLANS).await?);
    assert_eq!(ready(&handle, "visit_at", "visit").await?, Some(1));
    assert_eq!(ready(&handle, "tally_amount", "tally").await?, Some(1));
    // A string index keeps its order across the versions: nothing to rebuild.
    assert_eq!(ready(&handle, "visit_who", "visit").await?, Some(0));
    assert!(!schema::apply(&handle, "plans", 1, PLANS).await?);
    Ok(())
}

#[tokio::test]
async fn positive_search_scores_exclude_unrelated_rows() -> Result<()> {
    let handle = a_workspace().await?;
    schema::apply(&handle, "notes", 1,
        "DEFINE TABLE OVERWRITE note SCHEMALESS;
         DEFINE INDEX OVERWRITE note_body ON note FIELDS body FULLTEXT ANALYZER xlarge_search BM25;").await?;
    rows(
        &handle,
        "CREATE note:a SET body = 'Apricot'; CREATE note:b SET body = 'Berry';",
    )
    .await?;
    let hits: Vec<String> = handle.conn().query(
        "SELECT VALUE body FROM (SELECT body, search::score(1) AS score FROM note WHERE body @1@ 'apricot') WHERE score > 0"
    ).await?.take(0)?;
    assert_eq!(hits, ["Apricot"]);
    Ok(())
}

#[tokio::test]
async fn a_one_shot_failure_names_the_index_and_finishes_its_siblings() -> Result<()> {
    let handle = a_workspace().await?;
    schema::apply(&handle, "notes", 1, NOTES).await?;
    rows(&handle, FIVE_NOTES).await?;
    let changed = format!(
        "{NOTES}
        DEFINE INDEX OVERWRITE ib_bad ON ib_note FIELDS seen INVALID;
        DEFINE INDEX OVERWRITE ib_good ON ib_note FIELDS seen;"
    );
    let error = schema::one_shot(schema::apply(&handle, "notes", 2, &changed))
        .await
        .expect_err("the first index was invalid");
    assert!(error.to_string().contains("ib_note.ib_bad"), "{error}");
    assert_eq!(building(&handle, "ib_good", "ib_note").await?.0, "ready");
    assert_eq!(schema::current_version(&handle, "notes").await?, Some(1));
    assert_eq!(
        schema::definitions_version(&handle, "notes").await?,
        Some(2)
    );
    assert!(!schema::apply(&handle, "notes", 1, NOTES).await?);
    let fixed = changed.replace("seen INVALID", "seen");
    assert!(schema::one_shot(schema::apply(&handle, "notes", 2, &fixed)).await?);
    assert_eq!(building(&handle, "ib_bad", "ib_note").await?.0, "ready");
    assert_eq!(schema::current_version(&handle, "notes").await?, Some(2));
    Ok(())
}
