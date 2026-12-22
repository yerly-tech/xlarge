//! Every rule this module promises besides the gate itself (`the_lock.rs`),
//! with a test that tries to break it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Subscriber;
use tracing::{Event, Metadata};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt as SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use xlarge_module_calibration::actions;
use xlarge_module_calibration::model::{NewProgramme, NewReading, Reissue};
use xlarge_module_calibration::published::Lock;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await
}

async fn workspace(db: &Db, name: &str) -> Result<Handle> {
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_calibration::migrate(&handle).await?;
    Ok(handle)
}

fn from<T: serde::de::DeserializeOwned>(payload: serde_json::Value) -> T {
    serde_json::from_value(payload).expect("a payload a client could have sent")
}

async fn instrument(handle: &Handle, code: &str) -> Result<String> {
    Ok(
        xlarge_module_equipment::actions::create(handle, from(json!({"code": code, "name": code})))
            .await?
            .id,
    )
}

async fn enrol(handle: &Handle, code: &str, every: i64) -> Result<String> {
    Ok(actions::enrol(
        handle,
        "system",
        from::<NewProgramme>(json!({"equipment": code, "intervalDays": every})),
    )
    .await?
    .id)
}

async fn record(
    handle: &Handle,
    payload: serde_json::Value,
    today: &str,
) -> Result<serde_json::Value> {
    actions::record(handle, "system", today, from::<NewReading>(payload)).await
}

async fn raw(handle: &Handle, body: &str) -> Result<()> {
    handle.guarded(body).run().await.map(|_| ())
}

fn refused<T>(outcome: Result<T>, why: &str) -> AppError {
    match outcome {
        Ok(_) => panic!("{why}: it went through"),
        Err(err) => err,
    }
}

async fn count(handle: &Handle, table: &str) -> Result<i64> {
    let n: Option<i64> = handle
        .conn()
        .query(format!("RETURN count(SELECT id FROM {table})"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

// invariant 813
#[tokio::test]
async fn a_next_due_date_cannot_precede_the_calibration_it_follows() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    enrol(&handle, "BAL-1", 365).await?;
    let err = refused(
        record(
            &handle,
            json!({"equipment": "BAL-1", "calibratedOn": "2026-09-10",
                               "dueOn": "2026-09-09", "outcome": "pass"}),
            "2026-09-18",
        )
        .await,
        "due before calibrated",
    );
    assert_eq!(err.code, "calibration.due_before_calibrated");
    record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-10",
                           "dueOn": "2026-09-10", "outcome": "pass"}),
        "2026-09-18",
    )
    .await?;
    Ok(())
}

// invariant 814
#[tokio::test]
async fn a_recurrence_interval_of_zero_days_is_refused() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    for every in [0, -1] {
        let err = refused(enrol(&handle, "BAL-1", every).await, "no interval");
        assert_eq!(err.code, "calibration.interval_not_positive");
    }
    let programme = enrol(&handle, "BAL-1", 30).await?;
    let err = refused(
        actions::update(
            &handle,
            from(json!({"id": programme, "version": 1, "intervalDays": 0})),
        )
        .await,
        "no interval on update",
    );
    assert_eq!(err.code, "calibration.interval_not_positive");
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE calibration:`{programme}` SET interval_days = 0, version += 1"),
        )
        .await,
        "no interval, written directly",
    );
    assert_eq!(err.code, "calibration.interval_not_positive");
    Ok(())
}

// invariant 792
#[tokio::test]
async fn a_next_due_date_left_out_is_the_calibration_day_plus_the_interval() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    instrument(&handle, "BAL-2").await?;
    enrol(&handle, "BAL-1", 30).await?;
    enrol(&handle, "BAL-2", 1).await?;
    let made = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-01-31",
                                      "outcome": "pass"}),
        "2026-02-01",
    )
    .await?;
    assert_eq!(made["dueOn"], "2026-03-02");
    let made = record(
        &handle,
        json!({"equipment": "BAL-2", "calibratedOn": "2028-02-28",
                                      "outcome": "pass"}),
        "2028-02-28",
    )
    .await?;
    assert_eq!(made["dueOn"], "2028-02-29");
    let made = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-03-01",
                                      "dueOn": "2026-12-31", "outcome": "pass"}),
        "2026-03-01",
    )
    .await?;
    assert_eq!(made["dueOn"], "2026-12-31", "a given due day is kept");
    Ok(())
}

// invariant 804
#[tokio::test]
async fn a_retired_calibration_cannot_be_revived_by_a_new_reading() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let programme = enrol(&handle, "BAL-1", 365).await?;
    let made = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-01",
                                      "outcome": "pass"}),
        "2026-09-01",
    )
    .await?;
    actions::retire(&handle, from(json!({"id": programme, "version": 2}))).await?;
    let err = refused(
        record(
            &handle,
            json!({"equipment": "BAL-1", "calibratedOn": "2026-09-10",
                               "outcome": "pass"}),
            "2026-09-10",
        )
        .await,
        "a reading on a retired programme",
    );
    assert_eq!(err.code, "calibration.retired");
    assert_eq!(count(&handle, "calibration_record").await?, 1);
    let err = refused(
        raw(
            &handle,
            &format!(
                "CREATE calibration_record SET calibration = calibration:`{programme}`,
                 calibrated_on = '2026-09-10', due_on = '2027-09-10', outcome = 'pass',
                 recorded_on = '2026-09-10', created_by = app_user:system"
            ),
        )
        .await,
        "a reading written directly on a retired programme",
    );
    assert_eq!(err.code, "calibration.retired");
    let record_id = made["record"].as_str().expect("an id");
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE calibration:`{programme}` SET current = NONE, version += 1"),
        )
        .await,
        "the reading in force removed",
    );
    assert_eq!(err.code, "calibration.current_is_kept");
    let _ = record_id;
    Ok(())
}

// invariant 804
/// A retirement and a new reading at once. Both write the programme's row, so
/// they collide and one waits for the other: either the reading landed first
/// and is in force on a programme that was then retired, or the retirement
/// landed first and the reading is refused. Never a reading made in force on a
/// programme already retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_retirement_and_a_new_reading_at_once_cannot_leave_a_reading_on_a_retired_programme()
-> Result<()> {
    for round in 0..20 {
        let db = Db::in_memory().await?;
        let t = workspace(&db, &format!("acme{round}")).await?;
        instrument(&t, "BAL-1").await?;
        let programme = enrol(&t, "BAL-1", 365).await?;
        let retiring = {
            let own = t.own_session().await?;
            let programme = programme.clone();
            tokio::spawn(async move {
                // Half the rounds let the reading go first, so both orders
                // are tried: the retirement alone is the quicker write and
                // would otherwise always win.
                if round % 2 == 1 {
                    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
                }
                actions::retire(&own, from(json!({"id": programme, "version": 1})))
                    .await
                    .map(|_| ())
            })
        };
        let recording = {
            let own = t.own_session().await?;
            tokio::spawn(async move {
                actions::record(
                    &own,
                    "system",
                    "2026-09-18",
                    from(json!({"equipment": "BAL-1", "calibratedOn": "2026-09-18", "outcome": "pass"})),
                )
                .await
                .map(|_| ())
            })
        };
        let _ = retiring.await.expect("a writer panicked");
        let _ = recording.await.expect("a writer panicked");
        let readings = count(&t, "calibration_record").await?;
        let now = actions::get(&t, &programme).await?;
        if readings == 1 {
            assert!(
                now.record.is_some(),
                "round {round}: a reading that is not in force"
            );
        } else {
            assert_eq!(readings, 0, "round {round}");
        }
    }
    Ok(())
}

// invariant 806
#[tokio::test]
async fn a_transition_from_the_wrong_state_is_refused() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let programme = enrol(&handle, "BAL-1", 365).await?;
    let retired = actions::retire(&handle, from(json!({"id": programme, "version": 1}))).await?;
    let err = refused(
        actions::retire(
            &handle,
            from(json!({"id": programme, "version": retired.version})),
        )
        .await,
        "retired twice",
    );
    assert_eq!(err.code, "calibration.already_retired");
    assert_eq!(
        actions::get(&handle, &programme).await?.version,
        retired.version
    );
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE calibration:`{programme}` SET state = 'active', version += 1"),
        )
        .await,
        "retired back to active",
    );
    assert_eq!(err.code, "calibration.illegal_transition");
    // Dictionary keys, not column values: see
    // `a_refusal_names_a_state_by_its_word_and_not_by_its_column_value`.
    assert_eq!(
        err.params.get("from").map(String::as_str),
        Some("calibration.state.retired")
    );
    assert_eq!(
        err.params.get("to").map(String::as_str),
        Some("calibration.state.active")
    );
    Ok(())
}

/// The client's own `t()`, transcribed from `src/apps/web/src/i18n.ts`: a
/// parameter whose value is itself a key is shown as that key's word, and
/// anything else is printed as it stands.
fn as_the_client_reads_it(language: &str, code: &str, params: &[(&str, &str)]) -> String {
    let words: toml::Table = toml::from_str(xlarge_module_calibration::dictionary(language))
        .expect("a dictionary is TOML");
    let word = |key: &str| words.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let mut sentence = word(code).unwrap_or_else(|| panic!("{language} has no words for {code}"));
    for (name, value) in params {
        sentence = sentence.replace(
            &format!("{{{name}}}"),
            &word(value).unwrap_or_else(|| (*value).to_string()),
        );
    }
    sentence
}

/// A refusal's parameters carry dictionary keys, so each language reads its own
/// word for a closed set's member.
///
/// The throw put `active` and `retired` — the bare column values — into a
/// Turkish sentence, and this module had no `calibration.state.*` words at all,
/// so there was nothing for `t()` to resolve them to even if it had tried. The
/// platform's `approvals.asker_cannot_decide` shows the idiom: the parameter
/// carries the key, not the value.
#[tokio::test]
async fn a_refusal_names_a_state_by_its_word_and_not_by_its_column_value() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let programme = enrol(&handle, "BAL-1", 365).await?;
    actions::retire(&handle, from(json!({"id": programme, "version": 1}))).await?;
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE calibration:`{programme}` SET state = 'active', version += 1"),
        )
        .await,
        "retired back to active",
    );
    assert_eq!(err.code, "calibration.illegal_transition");

    for language in ["en", "tr", "de"] {
        let words: toml::Table = toml::from_str(xlarge_module_calibration::dictionary(language))
            .expect("a dictionary is TOML");
        for name in ["from", "to"] {
            let value = err
                .params
                .get(name)
                .unwrap_or_else(|| panic!("the refusal carries no `{name}`"));
            assert!(
                words.contains_key(value.as_str()),
                "{language} has no word for `{value}`, so a reader is shown that \
                 text exactly as written — which is the column's own value"
            );
        }
    }

    let params = [
        ("from", err.params["from"].as_str()),
        ("to", err.params["to"].as_str()),
    ];
    // turkish-on-purpose: the sentence a Turkish reader sees is the thing
    // being measured — the point is that no English column value is left in it.
    assert_eq!(
        as_the_client_reads_it("tr", &err.code, &params),
        "Bir kalibrasyon programı Sonlandırıldı durumundan Sürüyor durumuna geçemez."
    );
    assert_eq!(
        as_the_client_reads_it("en", &err.code, &params),
        "A calibration programme cannot move from Retired to Active."
    );
    Ok(())
}

// invariant 800
#[tokio::test]
async fn a_calibration_s_equipment_must_be_this_workspace_s() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    let theirs = instrument(&beta, "BAL-9").await?;
    let err = refused(
        enrol(&acme, "BAL-9", 365).await,
        "another workspace's instrument",
    );
    assert_eq!(err.code, "calibration.no_such_equipment");
    let err = refused(
        raw(
            &acme,
            &format!(
                "CREATE calibration SET equipment = equipment:`{theirs}`, interval_days = 365,
                 created_by = app_user:system"
            ),
        )
        .await,
        "another workspace's instrument, written directly",
    );
    assert_eq!(err.code, "db.invalid_value");
    let err = refused(
        raw(
            &acme,
            "CREATE calibration SET interval_days = 365, created_by = app_user:system",
        )
        .await,
        "no instrument at all",
    );
    assert_eq!(err.code, "calibration.no_such_equipment");
    assert_eq!(count(&acme, "calibration").await?, 0);
    Ok(())
}

#[tokio::test]
async fn only_one_calibration_programme_is_active_for_an_instrument() -> Result<()> {
    let handle = ready().await?;
    let id = instrument(&handle, "BAL-1").await?;
    let first = enrol(&handle, "BAL-1", 365).await?;
    let err = refused(enrol(&handle, "BAL-1", 365).await, "enrolled twice");
    assert_eq!(err.code, "calibration.already_enrolled");
    // Written directly, without naming a state: the key must not lose its
    // input to the order fields are computed in.
    let err = refused(
        raw(
            &handle,
            &format!(
                "CREATE calibration SET equipment = equipment:`{id}`, interval_days = 30,
                 created_by = app_user:system"
            ),
        )
        .await,
        "a second active programme with the state left to its default",
    );
    assert_eq!(err.code, "db.duplicate");
    actions::retire(&handle, from(json!({"id": first, "version": 1}))).await?;
    enrol(&handle, "BAL-1", 180).await?;
    Ok(())
}

#[tokio::test]
async fn an_issued_calibration_record_cannot_be_updated_or_deleted() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    enrol(&handle, "BAL-1", 365).await?;
    let made = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-01",
                                      "outcome": "pass", "certificateNo": "C-1"}),
        "2026-09-01",
    )
    .await?;
    let id = made["record"].as_str().expect("an id");
    let before = actions::reading(&handle, id).await?;
    for body in [
        format!("UPDATE calibration_record:`{id}` SET note = 'changed'"),
        format!("UPDATE calibration_record:`{id}` SET due_on = '2030-01-01'"),
        format!("DELETE calibration_record:`{id}`"),
    ] {
        let err = refused(raw(&handle, &body).await, &body);
        assert!(
            err.code == "calibration.record_issued" || err.code.starts_with("db."),
            "{body}: {err:?}"
        );
    }
    let after = actions::reading(&handle, id).await?;
    assert_eq!(format!("{before:?}"), format!("{after:?}"));
    Ok(())
}

#[tokio::test]
async fn re_issuing_creates_a_new_revision_and_leaves_the_previous_one_intact() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let programme = enrol(&handle, "BAL-1", 365).await?;
    let made = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-01",
                                      "outcome": "pass", "certificateNo": "C-1"}),
        "2026-09-01",
    )
    .await?;
    let old = made["record"].as_str().expect("an id").to_string();
    let before = actions::reading(&handle, &old).await?;
    let err = refused(
        actions::reissue(
            &handle,
            "system",
            "2026-09-05",
            from::<Reissue>(json!({"record": old, "certificateNo": "C-1A", "reason": "  "})),
        )
        .await,
        "no reason",
    );
    assert_eq!(err.code, "calibration.reason_required");
    let fixed = actions::reissue(
        &handle,
        "system",
        "2026-09-05",
        from::<Reissue>(json!({"record": old, "certificateNo": "C-1A", "reason": "wrong number"})),
    )
    .await?;
    assert_eq!(fixed.revision, 1);
    assert_eq!(fixed.revises.as_deref(), Some(old.as_str()));
    assert_eq!(fixed.certificate_no.as_deref(), Some("C-1A"));
    assert_eq!(fixed.calibrated_on, "2026-09-01", "carried over");
    assert_eq!(
        format!("{before:?}"),
        format!("{:?}", actions::reading(&handle, &old).await?)
    );
    assert_eq!(
        actions::get(&handle, &programme).await?.record.as_deref(),
        Some(fixed.id.as_str())
    );
    let err = refused(
        actions::reissue(
            &handle,
            "system",
            "2026-09-06",
            from::<Reissue>(json!({"record": old, "reason": "again"})),
        )
        .await,
        "the same reading corrected twice",
    );
    assert_eq!(err.code, "calibration.already_reissued");
    match actions::lock_status(&handle, "BAL-1", "2026-09-18").await? {
        Lock::Allowed {
            record, revision, ..
        } => {
            assert_eq!(record, fixed.id);
            assert_eq!(revision, 1);
        }
        other => panic!("{other:?}"),
    }
    Ok(())
}

/// A correction of an old reading does not take the place of a newer one: the
/// decision is made inside the write, on what is there.
#[tokio::test]
async fn re_issuing_a_reading_no_longer_in_force_leaves_the_newer_one_in_force() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let programme = enrol(&handle, "BAL-1", 365).await?;
    let old = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-08-01",
                                     "outcome": "pass"}),
        "2026-08-01",
    )
    .await?;
    let newer = record(
        &handle,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-10",
                                       "outcome": "fail"}),
        "2026-09-10",
    )
    .await?;
    actions::reissue(
        &handle,
        "system",
        "2026-09-12",
        from::<Reissue>(json!({"record": old["record"], "certificateNo": "C-9", "reason": "typo"})),
    )
    .await?;
    assert_eq!(
        actions::get(&handle, &programme).await?.record.as_deref(),
        newer["record"].as_str()
    );
    assert!(
        !actions::lock_status(&handle, "BAL-1", "2026-09-18")
            .await?
            .permits()
    );
    Ok(())
}

#[tokio::test]
async fn a_reading_cannot_be_dated_after_the_day_it_was_recorded() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    enrol(&handle, "BAL-1", 365).await?;
    let err = refused(
        record(
            &handle,
            json!({"equipment": "BAL-1", "calibratedOn": "2026-09-19",
                               "outcome": "pass"}),
            "2026-09-18",
        )
        .await,
        "tomorrow's calibration",
    );
    assert_eq!(err.code, "calibration.calibrated_in_the_future");
    Ok(())
}

// invariant 809
#[tokio::test]
async fn a_calibration_is_visible_only_inside_the_workspace_that_owns_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    instrument(&acme, "BAL-1").await?;
    let programme = enrol(&acme, "BAL-1", 365).await?;
    assert_eq!(
        actions::list(&acme, Page::default(), true, "2026-09-18")
            .await?
            .rows
            .len(),
        1
    );
    assert!(
        actions::list(&beta, Page::default(), true, "2026-09-18")
            .await?
            .rows
            .is_empty()
    );
    assert!(
        actions::readings(&beta, Page::default(), &programme)
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

// invariant 810
#[tokio::test]
async fn another_workspace_cannot_read_list_or_record_a_calibration_whose_id_it_knows() -> Result<()>
{
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    instrument(&acme, "BAL-1").await?;
    let programme = enrol(&acme, "BAL-1", 365).await?;
    let made = record(
        &acme,
        json!({"equipment": "BAL-1", "calibratedOn": "2026-09-01",
                                    "outcome": "pass"}),
        "2026-09-01",
    )
    .await?;
    assert_eq!(
        refused(actions::get(&beta, &programme).await, "read").code,
        "calibration.not_found"
    );
    assert_eq!(
        refused(
            actions::retire(&beta, from(json!({"id": programme, "version": 2}))).await,
            "retire"
        )
        .code,
        "calibration.not_found"
    );
    assert_eq!(
        refused(
            record(
                &beta,
                json!({"equipment": "BAL-1", "calibratedOn": "2026-09-02",
                                     "outcome": "pass"}),
                "2026-09-02"
            )
            .await,
            "record"
        )
        .code,
        "calibration.no_such_equipment"
    );
    assert_eq!(
        refused(
            actions::reissue(
                &beta,
                "system",
                "2026-09-03",
                from::<Reissue>(json!({"record": made["record"], "reason": "x"}))
            )
            .await,
            "reissue"
        )
        .code,
        "calibration.record_not_found"
    );
    assert_eq!(count(&beta, "calibration").await?, 0);
    assert_eq!(count(&beta, "calibration_record").await?, 0);
    Ok(())
}

async fn fields_of(handle: &Handle, table: &str) -> Result<Vec<(String, String)>> {
    let info: Option<serde_json::Value> = handle
        .conn()
        .query(format!("INFO FOR TABLE {table}"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let info = info.expect("defined");
    Ok(info["fields"]
        .as_object()
        .expect("fields")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
        .collect())
}

#[tokio::test]
async fn calibration_carries_no_reference_standard_column() -> Result<()> {
    let handle = ready().await?;
    for table in ["calibration", "calibration_record"] {
        for (field, _) in fields_of(&handle, table).await? {
            assert!(
                !field.contains("standard") && !field.contains("reference"),
                "{table}.{field}"
            );
        }
    }
    Ok(())
}

/// Counts `Datastore::execute` spans on this thread. One client query is one span.
struct QuerySpans(Arc<AtomicUsize>);

impl<S> Layer<S> for QuerySpans
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
        let meta = attrs.metadata();
        if meta.name() == "execute" && meta.target() == "surrealdb::core::kvs::ds" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }
}

/// Keeps every callsite enabled for the whole process, and counts nothing.
///
/// Whether a span is wanted is decided once per callsite, for every thread.
/// With a single registered dispatcher, that decision is whatever subscriber
/// the registering thread happens to hold — often none, which caches "never".
/// A later test then sees no `execute` span even though the query ran. Two
/// dispatchers that are never dropped keep the rebuild on the list, and this
/// one always wants the span, so the cache cannot settle on "never".
struct QueryEnabler;

impl Subscriber for QueryEnabler {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= &tracing::Level::TRACE
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn register_callsite(&self, _: &'static Metadata<'static>) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, _: &Event<'_>) {}

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn keep_query_spans_enabled() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let enabler = tracing::Dispatch::new(QueryEnabler);
        let anchor = tracing::Dispatch::new(tracing_subscriber::registry());
        std::mem::forget(enabler);
        std::mem::forget(anchor);
    });
}

async fn queries_during<T>(work: impl std::future::Future<Output = T>) -> (T, usize) {
    keep_query_spans_enabled();
    let count = Arc::new(AtomicUsize::new(0));
    let subscriber = tracing_subscriber::registry().with(QuerySpans(Arc::clone(&count)));
    let _guard = tracing::subscriber::set_default(subscriber);
    // Rebuild while this thread's counter is the current subscriber, and while
    // the two process-wide dispatchers are on the list. A rebuild that happens
    // later still sees the enabler, so interest cannot fall back to "never".
    tracing::callsite::rebuild_interest_cache();
    let value = work.await;
    (value, count.load(Ordering::Relaxed))
}

/// A page used to ask equipment for every row. Two programmes and eight, with
/// one instrument archived, come back with the same words and the same number
/// of queries.
#[tokio::test(flavor = "current_thread")]
async fn a_list_reads_every_instrument_once() -> Result<()> {
    async fn page(count: usize) -> Result<(Vec<(String, String)>, usize)> {
        let db = Db::in_memory().await?;
        let handle = workspace(&db, &format!("page{count}")).await?;
        let mut made = Vec::new();
        for index in 0..count {
            let code = format!("BAL-{index:02}");
            let equipment = xlarge_module_equipment::actions::create(
                &handle,
                from(json!({"code": code, "name": code})),
            )
            .await?;
            enrol(&handle, &code, 365).await?;
            made.push(equipment);
        }
        let (listing, queries) =
            queries_during(actions::list(&handle, Page::default(), false, "2026-09-18")).await;
        let listing = listing?;
        assert_eq!(listing.rows.len(), count);
        let first = &made[0];
        xlarge_module_equipment::actions::set_archived(
            &handle,
            xlarge_module_equipment::model::At {
                id: first.id.clone(),
                version: first.version,
            },
            true,
        )
        .await?;
        let again = actions::list(&handle, Page::default(), false, "2026-09-18").await?;
        let words = again
            .rows
            .iter()
            .map(|row| (row.equipment.clone(), row.status.clone()))
            .collect();
        Ok((words, queries))
    }

    let (two, queries_two) = page(2).await?;
    let (eight, queries_eight) = page(8).await?;
    for (code, status) in &two {
        let expected = if code == "BAL-00" {
            "archived"
        } else {
            "missing"
        };
        assert_eq!(status, expected, "{code}");
    }
    for (code, status) in &eight {
        let expected = if code == "BAL-00" {
            "archived"
        } else {
            "missing"
        };
        assert_eq!(status, expected, "{code}");
    }
    assert!(queries_two > 0, "the subscriber saw no query");
    assert_eq!(
        queries_two, queries_eight,
        "queries grew with the page ({queries_two} for two rows, {queries_eight} for eight)"
    );
    Ok(())
}

#[tokio::test]
async fn totals_count_every_active_programme() -> Result<()> {
    let handle = ready().await?;
    // Equal-width numbers put the only overdue programme last in id order.
    handle
        .conn()
        .query(
            "FOR $n IN 10000..=20000 {
                 LET $code = 'BAL-' + type::string($n);
                 CREATE type::record('equipment', $code) SET code = $code, name = $code;
                 CREATE type::record('calibration', $code) SET
                     equipment = type::record('equipment', $code),
                     interval_days = 30, created_by = app_user:system;
             }",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let on_day = "2026-09-18";
    record(
        &handle,
        json!({"equipment": "BAL-20000", "calibratedOn": "2026-08-01", "outcome": "pass"}),
        on_day,
    )
    .await?;

    let figures = actions::figures(&handle, on_day).await?;
    let total: u64 = figures["byStatus"]
        .as_array()
        .expect("points")
        .iter()
        .map(|point| point["value"].as_u64().expect("count"))
        .sum();
    let today = on_day.parse().expect("a day");
    let period = xlarge_platform::clock::Period::handed(&json!({}), "this_month", today)?;
    let overview = actions::overview(&handle, today, &period).await?;
    assert_eq!(total, 10_001);
    assert_eq!(overview["overdue"], 1);
    Ok(())
}

/// An instrument put away is archived on the due list and in the counts, the
/// way the list already says, and it is not counted as still due.
#[tokio::test]
async fn an_archived_instrument_is_not_counted_as_in_date() -> Result<()> {
    let handle = ready().await?;
    xlarge_module_equipment::actions::create(
        &handle,
        from(json!({"code": "BAL-1", "name": "Balance"})),
    )
    .await?;
    let put_away = xlarge_module_equipment::actions::create(
        &handle,
        from(json!({"code": "BAL-2", "name": "Spare"})),
    )
    .await?;
    enrol(&handle, "BAL-1", 365).await?;
    enrol(&handle, "BAL-2", 365).await?;
    for code in ["BAL-1", "BAL-2"] {
        record(
            &handle,
            json!({"equipment": code, "calibratedOn": "2026-09-01",
                   "dueOn": "2026-10-01", "outcome": "pass"}),
            "2026-09-18",
        )
        .await?;
    }
    xlarge_module_equipment::actions::set_archived(
        &handle,
        xlarge_module_equipment::model::At {
            id: put_away.id,
            version: put_away.version,
        },
        true,
    )
    .await?;

    let due = actions::due(&handle, "2026-09-18", 30, Default::default()).await?;
    let status = |code: &str| {
        due.rows
            .iter()
            .find(|row| row.equipment == code)
            .map(|row| row.status.clone())
    };
    assert_eq!(status("BAL-2").as_deref(), Some("archived"));
    assert_eq!(status("BAL-1").as_deref(), Some("in_date"));

    let figures = actions::figures(&handle, "2026-09-18").await?;
    let points = figures["byStatus"].as_array().expect("points");
    let value = |label: &str| {
        points
            .iter()
            .find(|point| point["label"] == label)
            .and_then(|point| point["value"].as_u64())
            .unwrap_or(0)
    };
    assert_eq!(value("archived"), 1);
    assert_eq!(value("in_date"), 1);

    let today = chrono::NaiveDate::parse_from_str("2026-09-18", "%Y-%m-%d").expect("a day");
    let period = xlarge_platform::clock::Period::handed(&json!({}), "this_month", today)?;
    let overview = actions::overview(&handle, today, &period).await?;
    assert_eq!(overview["dueSoon"], 1);
    assert_eq!(overview["overdue"], 0);
    Ok(())
}

#[tokio::test]
async fn calibration_carries_no_column_pointing_at_any_lab_table() -> Result<()> {
    let handle = ready().await?;
    for table in ["calibration", "calibration_record"] {
        for (field, definition) in fields_of(&handle, table).await? {
            if let Some(start) = definition.find("record<") {
                let target: String = definition[start + 7..]
                    .chars()
                    .take_while(|c| *c != '>')
                    .collect();
                assert!(
                    ["equipment", "calibration", "calibration_record", "app_user"]
                        .contains(&target.as_str()),
                    "{table}.{field} points at {target}"
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn equipment_is_the_only_register_of_an_instrument() -> Result<()> {
    let handle = ready().await?;
    for table in ["calibration", "calibration_record"] {
        for (field, _) in fields_of(&handle, table).await? {
            for describing in [
                "instrument_name",
                "serial_no",
                "code",
                "name",
                "location",
                "model",
            ] {
                assert_ne!(field, describing, "{table} describes an instrument itself");
            }
        }
    }
    let err = refused(
        raw(
            &handle,
            "CREATE calibration SET interval_days = 365, created_by = app_user:system",
        )
        .await,
        "a calibration of no instrument",
    );
    assert_eq!(err.code, "calibration.no_such_equipment");
    Ok(())
}

/// Every rule of the previous system that names calibrations is owed in this
/// edition and accounted for here: the hard gate stands on none that is
/// merely deferred.
#[test]
fn no_rule_a_hard_gate_depends_on_is_left_marked_deferred() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let text = std::fs::read_to_string(root.join("docs/invariants.md")).expect("the rule list");
    let manifest = xlarge_module_calibration::manifest().expect("module.toml");
    let accounted: Vec<String> = manifest
        .invariants
        .held
        .iter()
        .map(ToString::to_string)
        .chain(manifest.invariants.later.keys().cloned())
        .chain(manifest.invariants.refuted.keys().cloned())
        .collect();
    let mut deferred = Vec::new();
    for line in text.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // | n | statement | kind | domain? | tables | ... | mechanism | edition | v1 |
        if cells.len() < 10 || !cells[4].split(',').any(|t| t.trim() == "calibrations") {
            continue;
        }
        let Ok(number) = cells[1].parse::<i64>() else {
            continue;
        };
        if cells[7] == "E" {
            continue;
        }
        if cells[8] == "deferred" {
            deferred.push(number);
        } else {
            assert!(
                accounted.contains(&number.to_string()),
                "rule {number} names calibrations and is not accounted for"
            );
        }
    }
    assert!(
        deferred.is_empty(),
        "rules the gate stands on left deferred: {deferred:?}"
    );
}

/// What phase 3's result event reads through its links, published now, so the
/// door is there before anybody walks through it.
#[test]
fn the_fields_phase_three_needs_are_published() {
    let manifest = xlarge_module_calibration::manifest().expect("module.toml");
    for field in [
        "calibration.equipment",
        "calibration.state",
        "calibration.current",
        "calibration_record.calibration",
        "calibration_record.calibrated_on",
        "calibration_record.due_on",
        "calibration_record.outcome",
        "calibration_record.revision",
    ] {
        assert!(
            manifest.publishes.fields.iter().any(|f| f == field),
            "{field} is not published"
        );
    }
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_calibration::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

/// What a result's instrument picker offers: only instruments the lock would
/// let a measurement be taken with today. In date, yes; overdue, failed, never
/// read, or put away, no.
#[tokio::test]
async fn only_an_instrument_in_calibration_today_is_offered() -> Result<()> {
    let handle = ready().await?;
    let today = "2026-09-18";
    for code in ["OK-1", "LATE-1", "FAIL-1", "NEW-1", "AWAY-1"] {
        instrument(&handle, code).await?;
        enrol(&handle, code, 365).await?;
    }
    record(
        &handle,
        json!({"equipment": "OK-1", "calibratedOn": "2026-09-01", "outcome": "pass"}),
        today,
    )
    .await?;
    record(&handle, json!({"equipment": "LATE-1", "calibratedOn": "2024-01-01", "dueOn": "2025-01-01", "outcome": "pass"}), today).await?;
    record(
        &handle,
        json!({"equipment": "FAIL-1", "calibratedOn": "2026-09-01", "outcome": "fail"}),
        today,
    )
    .await?;
    record(
        &handle,
        json!({"equipment": "AWAY-1", "calibratedOn": "2026-09-01", "outcome": "pass"}),
        today,
    )
    .await?;
    let away = xlarge_module_equipment::published::by_code(&handle, "AWAY-1")
        .await?
        .expect("the instrument");
    handle
        .conn()
        .query("UPDATE type::record('equipment', $id) SET archived = true, version = version + 1")
        .bind(("id", away.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let offered: Vec<String> = actions::usable(&handle, Page::default(), today)
        .await?
        .rows
        .into_iter()
        .map(|row| row.code)
        .collect();
    assert_eq!(offered, vec!["OK-1".to_string()], "{offered:?}");
    Ok(())
}
