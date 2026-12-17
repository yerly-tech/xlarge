//! A datetime index built on SurrealDB 4.x and the integer keys used for 3.x
//! must agree on ranges crossing a whole millisecond.
//!
//! The index here is a fresh one, defined and filled on 4.x. A 3.3.5 store
//! does not carry its indexes over: it reaches 4.1 by export and import, which
//! builds every index anew (the server's `main_walks::surrealdb_3_3_5`), and an
//! index whose order may have changed is rebuilt once by the schema step
//! (`index_build.rs`).

use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Timelike, Utc};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{Answer, Egress};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::mail::Answer as MailAnswer;
use xlarge_platform::outgoing::{self, Limits, Outgoing, Post};
use xlarge_platform::schema::AppliedVersion;
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{door, erasure, jobs, leads, report_schedules, talk, webhooks};

/// `2026-01-01T00:00:05.120Z`, then 200µs and 500µs later. The first is a whole
/// millisecond. Its index key drops the trailing zero (`…05.12Z`) and sorts
/// after the other two.
fn triple() -> (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>) {
    let whole = "2026-01-01T00:00:05.120Z"
        .parse::<DateTime<Utc>>()
        .expect("a whole millisecond");
    (
        whole,
        whole + Duration::microseconds(200),
        whole + Duration::microseconds(500),
    )
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

/// SurrealDB 3.3.4 ignores an index until `INFO FOR INDEX` says `ready`.
async fn wait_ready(handle: &Handle, index: &str, table: &str) -> Result<()> {
    for _ in 0..200 {
        let info: Vec<serde_json::Value> = handle
            .conn()
            .query(format!("INFO FOR INDEX {index} ON {table}"))
            .await?
            .take(0)
            .unwrap_or_default();
        let status = info
            .first()
            .and_then(|row| row.get("building"))
            .and_then(|building| building.get("status"))
            .and_then(|status| status.as_str())
            .unwrap_or("none");
        if status == "ready" {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{index} on {table} was not ready after ten seconds");
}

async fn labels(handle: &Handle, sql: &str, bound: DateTime<Utc>) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(sql)
        .bind(("bound", stamp(bound)))
        .await?;
    response.take(0).map_err(Into::into)
}

/// 3.x sorted the whole millisecond after the later instant.
#[tokio::test]
async fn datetime_and_nanosecond_indexes_agree_at_a_whole_millisecond() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let (whole, bound, later) = triple();
    handle
        .conn()
        .query(
            "DEFINE TABLE skew SCHEMAFULL;
             DEFINE FIELD at ON skew TYPE datetime;
             DEFINE FIELD label ON skew TYPE string;
             DEFINE INDEX skew_at ON skew FIELDS at;
             DEFINE TABLE kept SCHEMAFULL;
             DEFINE FIELD at ON kept TYPE datetime;
             DEFINE FIELD at_ns ON kept TYPE int VALUE time::nano(at);
             DEFINE FIELD label ON kept TYPE string;
             DEFINE INDEX kept_at ON kept FIELDS at_ns;",
        )
        .await?
        .check()?;
    // The planner ignores an index until its build is `ready` and reads the
    // table instead, which compares the instants correctly. The miss is the
    // scan, so the rows go in only once both indexes are ready.
    wait_ready(&handle, "skew_at", "skew").await?;
    wait_ready(&handle, "kept_at", "kept").await?;
    handle
        .conn()
        .query(
            "CREATE skew:whole SET at = <datetime> $whole, label = 'whole';
             CREATE skew:later SET at = <datetime> $later, label = 'later';
             CREATE kept:whole SET at = <datetime> $whole, label = 'whole';
             CREATE kept:later SET at = <datetime> $later, label = 'later';",
        )
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;

    // A bound parameter can be planned off the index. The literal is what the
    // 3.3.0 measurement scanned, and what 3.3.4 encodes with AutoSi.
    let bound_lit = stamp(bound);
    let plan: Vec<serde_json::Value> = handle
        .conn()
        .query(format!(
            "SELECT * FROM skew WHERE at <= d'{bound_lit}' EXPLAIN"
        ))
        .await?
        .take(0)?;
    let plan_text = plan
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        plan_text.contains("IndexScan") && plan_text.contains("skew_at"),
        "the range was not planned over the datetime index: {plan_text}"
    );

    let scanned = labels(
        &handle,
        &format!("SELECT VALUE label FROM skew WHERE at <= d'{bound_lit}' ORDER BY label"),
        bound,
    )
    .await?;
    assert_eq!(
        scanned,
        vec!["whole"],
        "the datetime index must include the earlier instant"
    );

    let kept = labels(
        &handle,
        "SELECT VALUE label FROM kept WHERE at_ns <= time::nano(<datetime> $bound) ORDER BY label",
        bound,
    )
    .await?;
    assert_eq!(kept, vec!["whole".to_string()]);
    Ok(())
}

/// A job written when `job_due` indexed `next_run_at`, brought forward by the
/// boot migration. The companion is filled, and the range finds the whole
/// millisecond.
#[tokio::test]
async fn a_job_written_the_old_way_is_due_after_migrate() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let (whole, bound, later) = triple();
    handle
        .conn()
        .query(
            "DEFINE TABLE job SCHEMAFULL;
             DEFINE FIELD key ON job TYPE string;
             DEFINE FIELD action ON job TYPE string;
             DEFINE FIELD enabled ON job TYPE bool DEFAULT true;
             DEFINE FIELD schedule ON job TYPE string DEFAULT 'manual';
             DEFINE FIELD runs ON job TYPE int DEFAULT 0;
             DEFINE FIELD failures ON job TYPE int DEFAULT 0;
             DEFINE FIELD next_run_at ON job TYPE option<datetime>;
             DEFINE INDEX job_due ON job FIELDS next_run_at;
             CREATE job:whole SET key = 'whole', action = 'notes.write', enabled = true,
                 schedule = 'manual', runs = 0, failures = 0,
                 next_run_at = <datetime> $whole;
             CREATE job:later SET key = 'later', action = 'notes.write', enabled = true,
                 schedule = 'manual', runs = 0, failures = 0,
                 next_run_at = <datetime> $later;
             DEFINE TABLE IF NOT EXISTS _schema_version SCHEMAFULL;
             DEFINE FIELD IF NOT EXISTS module ON _schema_version TYPE string;
             DEFINE FIELD IF NOT EXISTS version ON _schema_version TYPE int;
             DEFINE FIELD IF NOT EXISTS applied_at ON _schema_version TYPE datetime;
             DEFINE FIELD IF NOT EXISTS fingerprint ON _schema_version TYPE option<string>;",
        )
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    let _: Option<AppliedVersion> = handle
        .conn()
        .upsert(("_schema_version", "identity"))
        .content(AppliedVersion {
            module: "identity".into(),
            version: identity::SCHEMA_VERSION,
            applied_at: Utc::now(),
            fingerprint: Some("not-this-file".into()),
        })
        .await?;
    assert!(identity::migrate(&handle).await?, "the file is applied");

    let keys = labels(
        &handle,
        "SELECT VALUE key FROM job WHERE next_run_ns <= time::nano(<datetime> $bound) ORDER BY key",
        bound,
    )
    .await?;
    assert_eq!(keys, vec!["whole".to_string()]);
    Ok(())
}

async fn workspace() -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, handle, ctx))
}

/// The start of the current second, while that second still has most of
/// itself left. A whole second sorts after every later instant in it.
async fn start_of_this_second() -> DateTime<Utc> {
    // The open part of a second is 220ms of each 1000. Two seconds of tries
    // is enough; past that the clock is not moving and the test should say so.
    for _ in 0..400 {
        let now = Utc::now();
        let sub = now.timestamp_subsec_nanos();
        if (30_000_000..250_000_000).contains(&sub) {
            return now.with_nanosecond(0).expect("a second starts");
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the clock never sat inside the open part of a second");
}

fn still_in(second: DateTime<Utc>) -> bool {
    Utc::now() < second + Duration::seconds(1)
}

#[tokio::test]
async fn a_job_on_a_whole_second_is_due() -> Result<()> {
    let (_db, handle, _ctx) = workspace().await?;
    for _ in 0..8 {
        let second = start_of_this_second().await;
        let also = second + Duration::microseconds(500);
        handle
            .conn()
            .query(
                "DELETE job;
                 CREATE job:whole SET key = 'whole', action = 'notes.write', enabled = true,
                     next_run_at = <datetime> $whole;
                 CREATE job:also SET key = 'also', action = 'notes.write', enabled = true,
                     next_run_at = <datetime> $also;
                 CREATE job:later SET key = 'later', action = 'notes.write', enabled = true,
                     next_run_at = <datetime> $later;",
            )
            .bind(("whole", stamp(second)))
            .bind(("also", stamp(also)))
            .bind(("later", stamp(second + Duration::hours(1))))
            .await?
            .check()?;
        let due = jobs::due(&handle).await?;
        if !still_in(second) {
            continue;
        }
        let mut keys: Vec<&str> = due.iter().map(|job| job.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["also", "whole"]);
        let claimed = jobs::claim(&handle, "whole", "runner").await?;
        assert!(claimed.is_some(), "the whole second is claimable");
        return Ok(());
    }
    panic!("the second rolled before the scan");
}

#[tokio::test]
async fn a_delivery_on_a_whole_millisecond_is_sent() -> Result<()> {
    let (db, handle, _) = workspace().await?;
    let (whole, bound, later) = triple();
    let clocked = db.with_clock(Clock::fixed(&stamp(bound)).expect("the bound"));
    let ctx = Ctx::system(&clocked, &Store::in_memory(), "acme").await?;
    let owner = identity::get_user(&handle, "owner@example.com").await?;
    handle
        .conn()
        .query(
            "CREATE webhook_endpoint:hook SET url = 'https://hooks.example.com/xl',
                 events = ['sample.ready'], secret = 'top-secret', paused = false,
                 created_by = type::record('app_user', $owner);
             CREATE webhook_delivery:whole SET endpoint = webhook_endpoint:hook, event = 'e1',
                 event_name = 'sample.ready', payload = {}, event_at = <datetime> $whole,
                 next_at = <datetime> $whole, state = 'pending';
             CREATE webhook_delivery:later SET endpoint = webhook_endpoint:hook, event = 'e2',
                 event_name = 'sample.ready', payload = {}, event_at = <datetime> $later,
                 next_at = <datetime> $later, state = 'pending';",
        )
        .bind(("owner", owner.id))
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    let address: IpAddr = "93.184.216.34".parse().expect("an address");
    let egress = Egress::stand_in(
        Arc::new(move |_| Box::pin(async move { Ok(vec![address]) })),
        Arc::new(|_outgoing| {
            Box::pin(async {
                Ok(Answer {
                    status: 204,
                    body: Vec::new(),
                })
            })
        }),
    );
    let done = webhooks::dispatch(&ctx, &egress).await?;
    assert_eq!(done.delivered, 1, "{done:?}");
    let pending: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM webhook_delivery WHERE state = 'pending'")
        .await?
        .take(0)?;
    assert_eq!(pending, vec!["later".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_schedule_on_a_whole_second_is_run() -> Result<()> {
    let (_db, handle, ctx) = workspace().await?;
    let owner = identity::get_user(&handle, "owner@example.com").await?;
    for _ in 0..8 {
        let second = start_of_this_second().await;
        let also = second + Duration::microseconds(500);
        handle
            .conn()
            .query(
                "DELETE report_schedule;
                 CREATE report_schedule:whole SET title = 'Daily', surface = 'no.such',
                     screen = 'no.such', language = 'en', recipients = ['owner@example.com'],
                     every = 'day', hour = 8, next_at = <datetime> $whole, active = true,
                     made_by = type::record('app_user', $owner);
                 CREATE report_schedule:also SET title = 'Also', surface = 'no.such',
                     screen = 'no.such', language = 'en', recipients = ['owner@example.com'],
                     every = 'day', hour = 8, next_at = <datetime> $also, active = true,
                     made_by = type::record('app_user', $owner);
                 CREATE report_schedule:later SET title = 'Later', surface = 'no.such',
                     screen = 'no.such', language = 'en', recipients = ['owner@example.com'],
                     every = 'day', hour = 8, next_at = <datetime> $later, active = true,
                     made_by = type::record('app_user', $owner);",
            )
            .bind(("owner", owner.id.clone()))
            .bind(("whole", stamp(second)))
            .bind(("also", stamp(also)))
            .bind(("later", stamp(second + Duration::hours(1))))
            .await?
            .check()?;
        report_schedules::deliver_carrying(
            &ctx,
            report_schedules::Carrying {
                most: report_schedules::MOST_ATTACHED,
                address: None,
            },
        )
        .await?;
        if !still_in(second) {
            continue;
        }
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT record::id(id) AS id, next_at FROM report_schedule ORDER BY id")
            .await?
            .take(0)?;
        let moved = |name: &str| {
            rows.iter()
                .find(|row| row["id"] == name)
                .and_then(|row| row["next_at"].as_str())
                .unwrap_or_default()
                .to_string()
        };
        assert_ne!(
            moved("whole"),
            stamp(second),
            "the whole second was not claimed"
        );
        assert_ne!(
            moved("also"),
            stamp(also),
            "the later instant was not claimed"
        );
        let later_at = second + Duration::hours(1);
        let kept: Vec<String> = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM report_schedule
                 WHERE next_at = <datetime> $later",
            )
            .bind(("later", stamp(later_at)))
            .await?
            .take(0)?;
        assert_eq!(kept, vec!["later".to_string()]);
        return Ok(());
    }
    panic!("the second rolled before the scan");
}

#[tokio::test]
async fn a_sandbox_on_a_whole_millisecond_has_expired() -> Result<()> {
    let db = Db::in_memory().await?;
    for (key, name) in [("acme", "Acme"), ("beta", "Beta")] {
        tenant::create(
            &db,
            NewTenant {
                key: key.into(),
                name: name.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
    }
    let (whole, bound, later) = triple();
    tenant::expire_at(&db, "acme", whole).await?;
    tenant::expire_at(&db, "beta", later).await?;
    let mut keys = tenant::expired(&db, bound).await?;
    keys.sort();
    assert_eq!(keys, vec!["acme".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_lead_on_a_whole_millisecond_is_past_its_year() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let (whole, bound, later) = triple();
    let platform = db.platform().await?;
    platform
        .conn()
        .query(
            "CREATE demo_lead:whole SET email = 'whole@example.com', at = <datetime> $whole;
             CREATE demo_lead:later SET email = 'later@example.com', at = <datetime> $later;",
        )
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    let gone = leads::sweep(&db, bound + Duration::days(leads::KEPT_DAYS)).await?;
    assert_eq!(gone, 1);
    let left: Vec<String> = platform
        .conn()
        .query("SELECT VALUE email FROM demo_lead")
        .await?
        .take(0)?;
    assert_eq!(left, vec!["later@example.com".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_count_inside_the_window_and_a_retry_inside_its_day_stay() -> Result<()> {
    let (_db, handle, _ctx) = workspace().await?;
    let (whole, bound, later) = triple();
    let now = bound + Duration::days(1);
    let window = door::window_of(now);
    handle
        .conn()
        .query(
            "CREATE door_count:kept SET since = <datetime> $edge, refused = 1;
             CREATE door_count:gone SET since = <datetime> $old, refused = 1;
             CREATE call_count:kept SET since = <datetime> $edge;
             CREATE call_count:gone SET since = <datetime> $old;
             CREATE retry_key:gone SET action = 'notes.write', at = <datetime> $whole;
             CREATE retry_key:kept SET action = 'notes.write', at = <datetime> $later;",
        )
        .bind(("edge", stamp(window + Duration::microseconds(500))))
        .bind(("old", stamp(window - Duration::hours(1))))
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    door::sweep(&handle, now).await?;
    let door_left: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM door_count")
        .await?
        .take(0)?;
    let call_left: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM call_count")
        .await?
        .take(0)?;
    let retry_left: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM retry_key")
        .await?
        .take(0)?;
    assert_eq!(door_left, vec!["kept".to_string()]);
    assert_eq!(call_left, vec!["kept".to_string()]);
    assert_eq!(retry_left, vec!["kept".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_chat_message_on_a_whole_millisecond_is_forgotten() -> Result<()> {
    let (_db, handle, _ctx) = workspace().await?;
    let now = "2028-01-01T00:00:05.120200Z"
        .parse::<DateTime<Utc>>()
        .expect("a moment");
    let before = now - chrono::Months::new(24);
    let whole = before - Duration::microseconds(200);
    let later = before + Duration::microseconds(300);
    handle
        .conn()
        .query(
            "CREATE chat:pair SET one = 'a', other = 'b';
             CREATE chat_message:whole SET talk = chat:pair, text = 'old', at = <datetime> $whole;
             CREATE chat_message:later SET talk = chat:pair, text = 'new', at = <datetime> $later;",
        )
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    let forgotten = talk::forget(&handle, now, 0).await?;
    assert_eq!(forgotten.messages, 1);
    let left: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM chat_message")
        .await?
        .take(0)?;
    assert_eq!(left, vec!["later".to_string()]);
    Ok(())
}

#[tokio::test]
async fn an_erasure_after_a_whole_millisecond_is_put_back() -> Result<()> {
    let (db, handle, _ctx) = workspace().await?;
    let owner = identity::get_user(&handle, "owner@example.com").await?;
    let (whole, bound, later) = triple();
    let platform = db.platform().await?;
    platform
        .conn()
        .query(
            "CREATE erasure_copy:whole SET tenant = 'acme', entry = 'log-whole', number = 1,
                 at = <datetime> $whole, kind = 'note', record = '1', fields = [],
                 reason = 'retention', requested_by = $who, decided_by = $who, controller = 'Acme';
             CREATE erasure_copy:later SET tenant = 'acme', entry = 'log-later', number = 2,
                 at = <datetime> $later, kind = 'note', record = '2', fields = [],
                 reason = 'retention', requested_by = $who, decided_by = $who, controller = 'Acme';",
        )
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .bind(("who", owner.id))
        .await?
        .check()?;
    let put_back = erasure::reapply(
        &db,
        &handle,
        &Store::in_memory(),
        &erasure::Catalog::default(),
        "acme",
        bound,
    )
    .await?;
    assert_eq!(put_back, 1);
    let numbers: Vec<i64> = handle
        .conn()
        .query("SELECT VALUE number FROM erasure_log")
        .await?
        .take(0)?;
    assert_eq!(numbers, vec![2]);
    Ok(())
}

#[tokio::test]
async fn a_mail_on_a_whole_second_is_sent() -> Result<()> {
    let (_db, _handle, ctx) = workspace().await?;
    let (post, seen) = {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        (
            Post::stand_in(move |letter| {
                kept.lock().expect("letters").push(letter.clone());
                MailAnswer::Taken
            }),
            seen,
        )
    };
    for _ in 0..8 {
        ctx.handle().conn().query("DELETE mail").await?.check()?;
        seen.lock().expect("letters").clear();
        let second = start_of_this_second().await;
        let also = second + Duration::microseconds(500);
        let mut ids = Vec::new();
        for (about, at) in [
            ("sample:whole@1", second),
            ("sample:also@1", also),
            ("sample:later@1", second + Duration::hours(1)),
        ] {
            let mail = outgoing::queue(
                &ctx,
                Outgoing {
                    kind: "lab_reports.report".into(),
                    about: about.into(),
                    address: "lab@customer.example".into(),
                    subject: "Your report".into(),
                    body: "It is ready.".into(),
                    files: Vec::new(),
                    draft: false,
                    for_whom: None,
                },
            )
            .await?
            .expect("queued");
            ctx.handle()
                .conn()
                .query(
                    "UPDATE type::record('mail', $id)
                     SET next_at = <datetime> $at, version += 1",
                )
                .bind(("id", mail.id.clone()))
                .bind(("at", stamp(at)))
                .await?
                .check()?;
            ids.push((about, mail.id, at));
        }
        if !still_in(second) {
            continue;
        }
        let drained = outgoing::drain(&ctx, &post, Limits::default()).await?;
        if !still_in(second) {
            continue;
        }
        assert_eq!(drained.sent, 2, "{drained:?}");
        assert_eq!(seen.lock().expect("letters").len(), 2);
        let later = outgoing::get(ctx.handle(), &ids[2].1).await?;
        assert_eq!(later.state, "waiting");
        return Ok(());
    }
    panic!("the second rolled before the scan");
}
