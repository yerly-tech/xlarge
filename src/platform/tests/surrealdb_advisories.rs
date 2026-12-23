//! Application safeguards retained after the SurrealDB 4.1.4 upgrade.

use rust_decimal::Decimal;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::schema;

/// A refused write names an index, never the value or the record it met
/// (GHSA-cff7-q66j-4hc8), and a refused delete names nothing
/// (GHSA-ff2q-h4x7-cpj4). The database's own words hold both.
#[tokio::test]
async fn a_refusal_tells_nobody_what_a_hidden_row_holds() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE person SCHEMALESS; DEFINE TABLE note SCHEMALESS;
             DEFINE INDEX person_mail ON person FIELDS mail UNIQUE;
             DEFINE FIELD about ON note TYPE record<person> REFERENCE ON DELETE REJECT;
             CREATE person:hidden SET mail = 'secret@example.com';
             CREATE note:sealed SET about = person:hidden;",
        )
        .await?
        .check()?;
    for (statement, code) in [
        (
            "CREATE person:other SET mail = 'secret@example.com'",
            "db.duplicate",
        ),
        ("DELETE person:hidden", "db.unexpected"),
    ] {
        let words = handle
            .conn()
            .query(statement)
            .await?
            .check()
            .expect_err(statement);
        assert!(words.to_string().contains("hidden"), "{words}");
        let told = AppError::from(words);
        assert_eq!(told.code, code);
        let sent = serde_json::to_string(&told).expect("json");
        for kept in ["secret@", "hidden", "sealed"] {
            assert!(!sent.contains(kept), "{statement}: {sent}");
        }
    }
    Ok(())
}

/// A number a person can store is never so large that a sum over a table of
/// them could leave the range of a decimal. On 3.3.5 such a sum ends the
/// database process, for every workspace on it (GHSA-g422-fj9r-m92g).
#[tokio::test]
async fn a_stored_number_is_small_enough_to_be_summed() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(
        &handle,
        "sums",
        1,
        "DEFINE TABLE OVERWRITE sums SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE FIELD OVERWRITE plain ON sums TYPE decimal DEFAULT 0dec;
         DEFINE FIELD OVERWRITE maybe ON sums TYPE option<decimal> READONLY;
         DEFINE FIELD OVERWRITE ruled ON sums TYPE option<decimal>
             ASSERT $value = NONE OR $value > 0dec;
         DEFINE FIELD OVERWRITE lines ON sums TYPE array<object> DEFAULT [];
         DEFINE FIELD OVERWRITE lines.*.qty ON sums TYPE decimal ASSERT $value > 0dec;",
    )
    .await?;
    let write = |field: &'static str, value: &'static str| {
        let handle = handle.clone();
        async move {
            handle
                .conn()
                .query(format!("CREATE sums SET {field} = {value}"))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)
                .map(|_| ())
        }
    };
    for (field, value) in [
        ("plain", "1000000000000000dec"),
        ("plain", "-1000000000000000dec"),
        ("maybe", "40000000000000000000000000000dec"),
        ("ruled", "40000000000000000000000000000dec"),
        ("lines", "[{ qty: 40000000000000000000000000000dec }]"),
        // The rule that was there before still holds.
        ("ruled", "-1dec"),
        ("lines", "[{ qty: 0dec }]"),
    ] {
        let err = write(field, value)
            .await
            .expect_err(&format!("{field} = {value} was stored"));
        assert_eq!(err.code, "db.invalid_value", "{field} = {value}");
    }
    for (field, value) in [
        ("plain", "999999999999999dec"),
        ("maybe", "999999999999999dec"),
        ("maybe", "NONE"),
        ("ruled", "999999999999999dec"),
        ("ruled", "NONE"),
        ("lines", "[{ qty: 999999999999999dec }]"),
    ] {
        write(field, value).await?;
    }
    let sum: Option<Decimal> = handle
        .conn()
        .query("SELECT VALUE math::sum(plain) FROM sums GROUP ALL")
        .await?
        .take(0)?;
    assert_eq!(sum, Some(Decimal::from(999_999_999_999_999_i64)));
    Ok(())
}

/// Redefining a decimal field on 3.3.5 leaves an old value alone. An upgrade
/// finds and logs it, including one below an array, without reading a computed
/// field or changing what was stored.
#[tokio::test]
async fn an_old_stored_number_is_found_and_logged_on_an_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let definitions = "DEFINE TABLE OVERWRITE sums SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE FIELD OVERWRITE plain ON sums TYPE decimal;
         DEFINE FIELD OVERWRITE lines ON sums TYPE array<object> DEFAULT [];
         DEFINE FIELD OVERWRITE lines.*.qty ON sums TYPE decimal;";
    schema::apply(&handle, "sums", 1, definitions).await?;
    handle
        .conn()
        .query(
            "REMOVE FIELD plain ON sums;
             REMOVE FIELD lines.*.qty ON sums;
             DEFINE FIELD plain ON sums TYPE decimal;
             DEFINE FIELD lines.*.qty ON sums TYPE decimal;
             CREATE sums:legacy SET plain = 40000000000000000000000000000dec,
                 lines = [{ qty: 40000000000000000000000000000dec }];",
        )
        .await?
        .check()?;

    let logged = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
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
    // before this subscriber existed; rebuild them before writing.
    tracing::callsite::rebuild_interest_cache();
    schema::apply(&handle, "sums", 2, definitions).await?;

    let stored: Option<Decimal> = handle
        .conn()
        .query("SELECT VALUE plain FROM ONLY sums:legacy")
        .await?
        .take(0)?;
    assert_eq!(stored, "40000000000000000000000000000".parse().ok());
    let logs = String::from_utf8(logged.lock().expect("logs").clone()).expect("text");
    for expected in [
        "a stored decimal is outside the sum-safe bound",
        "sums:legacy",
        "field=\"plain\"",
        "field=\"lines.*.qty\"",
    ] {
        assert!(logs.contains(expected), "missing {expected:?}:\n{logs}");
    }
    Ok(())
}

struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
