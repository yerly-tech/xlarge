//! Work that runs by itself, and the lock that stops it running twice.

use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId, conflict_once};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::jobs::{self, NewJob, Schedule};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{audit, entitlement};

fn note(ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        let text = input
            .get("text")
            .and_then(|value| value.as_str())
            .unwrap_or("nothing")
            .to_string();
        ctx.handle()
            .conn()
            .query("CREATE type::record('note', $id) SET text = $text")
            .bind(("id", xlarge_platform::ids::new_id()))
            .bind(("text", text.clone()))
            .await?
            .check()?;
        Ok(serde_json::json!({ "text": text }))
    })
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .add([
            ActionDef {
                name: "notes.write",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Write a note",
                personal: &[],
                handler: note,
            },
            ActionDef {
                name: "notes.explode",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Fail on purpose",
                personal: &[],
                handler: |_ctx, _input| {
                    Box::pin(async { Err(xlarge_platform::error::AppError::new("notes.broken")) })
                },
            },
        ])
        .expect("no collision");
    registry
}

async fn ready() -> Result<(Db, Ctx)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    entitlement::grant(&db, "acme", "notes", Some("for a test".into()), None).await?;
    handle
        .conn()
        .query("DEFINE TABLE note SCHEMALESS")
        .await?
        .check()?;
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
    // A job runs as the machine, never as whoever happened to be signed in.
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, ctx))
}

/// The platform's own actions, exactly as the server registers them, so that
/// `jobs.run_now` is reached the way a request reaches it.
fn platform_actions() -> Registry {
    let mut registry = Registry::new();
    registry
        .add(xlarge_platform::actions::definitions())
        .expect("the platform's own actions, with no two names alike");
    registry
}

/// The same workspace with a person of this role signed in.
///
/// A person, not the machine: a job is *asked for* by somebody and only ever
/// *run* by the machine, and the whole question here is what the asking costs.
async fn signed_in_as(db: &Db, role: Role) -> Result<Ctx> {
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let email = format!("{role}@example.com");
    if role != Role::Owner {
        identity::create_user(
            &handle,
            NewUser {
                email: email.clone(),
                name: format!("{role}"),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let who = if role == Role::Owner {
        "owner@example.com".to_string()
    } else {
        email
    };
    let grant = identity::sign_in(&handle, &who, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn every_minute() -> NewJob {
    NewJob {
        key: "notes.tidy".into(),
        action: "notes.write".into(),
        input: Some(serde_json::json!({ "text": "swept" })),
        schedule: Schedule::Every,
        every_seconds: Some(60),
        at_hour: None,
        at_minute: None,
    }
}

#[tokio::test]
async fn a_job_runs_its_action_and_the_chain_says_the_machine_did_it() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;

    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass.ran, 1);
    assert_eq!(pass.failed, 0);

    // The work happened.
    let mut response = ctx.handle().conn().query("SELECT text FROM note").await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["text"], "swept");

    // And it is in the chain, as the machine rather than as a person who
    // happened to be nearby.
    let entry = audit::head(ctx.handle()).await?.expect("an entry");
    assert_eq!(entry.action, "notes.write");
    assert_eq!(entry.kind, "system");
    assert_eq!(entry.actor, "system");

    // The job put itself down and knows when it is next due.
    let job = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job");
    assert_eq!(job.runs, 1);
    assert_eq!(job.failures, 0);
    assert!(job.locked_by.is_none(), "the lock was released");
    assert!(job.last_error.is_none());
    assert!(job.next_run_at.expect("due again") > chrono::Utc::now());
    Ok(())
}

#[tokio::test]
async fn two_servers_cannot_run_the_same_job() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;

    let first = jobs::claim(ctx.handle(), "notes.tidy", "runner-1").await?;
    assert!(first.is_some(), "the first runner takes it");

    let second = jobs::claim(ctx.handle(), "notes.tidy", "runner-2").await?;
    assert!(second.is_none(), "the second finds it held");

    // Nor does a second runner's tick do the work anyway.
    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-2").await?;
    assert_eq!(pass.ran, 0);
    let mut response = ctx.handle().conn().query("SELECT text FROM note").await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert!(rows.is_empty(), "the held job did not run twice");
    Ok(())
}

#[tokio::test]
async fn a_lease_that_has_run_out_lets_another_server_carry_on() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;
    jobs::claim(ctx.handle(), "notes.tidy", "runner-1").await?;

    // The server holding it died. Its lease runs out on its own; nobody has to
    // clear a flag by hand.
    ctx.handle()
        .conn()
        .query("UPDATE job SET locked_until = time::now() - 1m WHERE key = 'notes.tidy'")
        .await?
        .check()?;

    let taken = jobs::claim(ctx.handle(), "notes.tidy", "runner-2").await?;
    assert!(
        taken.is_some(),
        "a dead runner does not hold a job for ever"
    );
    assert_eq!(
        taken.expect("the job").locked_by.as_deref(),
        Some("runner-2")
    );
    Ok(())
}

#[tokio::test]
async fn a_job_that_fails_says_why_and_is_due_again() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(
        ctx.handle(),
        NewJob {
            key: "notes.broken".into(),
            action: "notes.explode".into(),
            ..every_minute()
        },
        "Europe/Istanbul",
    )
    .await?;
    jobs::run_now(ctx.handle(), "notes.broken").await?;

    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass.failed, 1);
    assert_eq!(pass.ran, 0);

    let job = jobs::get(ctx.handle(), "notes.broken")
        .await?
        .expect("the job");
    assert_eq!(job.failures, 1);
    assert!(
        job.last_error
            .as_deref()
            .unwrap_or_default()
            .contains("notes.broken"),
        "{:?}",
        job.last_error
    );
    assert!(job.locked_by.is_none(), "a failure still puts the job down");
    assert!(job.next_run_at.is_some(), "and it will be tried again");
    Ok(())
}

#[tokio::test]
async fn a_job_that_is_not_due_is_left_alone() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;

    // Declared a moment ago, due in a minute.
    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass, jobs::Pass::default(), "nothing was due");
    Ok(())
}

#[tokio::test]
async fn declaring_a_job_twice_does_not_reschedule_it() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let first = jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    let again = jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;

    // A server restarting must not make every job run at once, and must not
    // push a due job away from its time either.
    assert_eq!(first.next_run_at, again.next_run_at);
    assert_eq!(again.runs, 0);
    Ok(())
}

#[tokio::test]
async fn a_job_naming_a_module_the_tenant_may_not_use_is_refused_like_anything_else() -> Result<()>
{
    let (db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;
    entitlement::revoke(&db, "acme", "notes").await?;

    // The machine gets no special treatment: a fresh context reads the grants
    // as they are now.
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass.failed, 1, "the job ran and was refused");

    let job = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job");
    assert!(
        job.last_error
            .as_deref()
            .unwrap_or_default()
            .contains("entitlement.not_enabled"),
        "{:?}",
        job.last_error
    );
    Ok(())
}

/// Asking for a job to run is at least as hard as the run itself.
///
/// `jobs.run_now` moves a job's next time, and at the next tick the runner
/// calls the job's action as the machine — `Principal::system`, whose role is
/// owner. The only check in front of that was `jobs.write`, which every
/// operator holds: `jobs` is not about the workspace and `write` reaches
/// everybody who does the work. So an operator could press `events.drain`,
/// whose own permission is `platform.admin` and the owner's alone, and the
/// chain would name the machine for it. Today's three jobs are all on short
/// schedules and would have run anyway; the first `Schedule::Manual` job a
/// module ships — a period close, a re-issue — is what this is about.
#[tokio::test]
async fn an_operator_may_not_ask_the_machine_to_run_a_job_for_them() -> Result<()> {
    let (db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    let doors = platform_actions();

    // The door in front of the action lets an operator through, which is the
    // whole reason there has to be a second check behind it.
    assert!(xlarge_platform::permission::allows(
        Role::Operator,
        "jobs.write"
    ));

    let operator = signed_in_as(&db, Role::Operator).await?;
    let err = doors
        .call(
            &operator,
            "jobs.run_now",
            serde_json::json!({ "key": "notes.tidy" }),
        )
        .await
        .expect_err("an operator may not have the machine run something for them");
    assert_eq!(err.code, "action.not_allowed");
    assert_eq!(
        err.params.get("action").map(String::as_str),
        Some("notes.write"),
        "the refusal names the action that would have run, not the one they called"
    );

    // And the job did not move. A refusal after the write would be no refusal.
    let job = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job");
    assert!(
        job.next_run_at.expect("due in a minute") > chrono::Utc::now(),
        "the job was moved by a call that was refused"
    );
    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass, jobs::Pass::default(), "nothing became due");

    // The owner may, because the owner is what the machine is when it runs.
    let owner = signed_in_as(&db, Role::Owner).await?;
    doors
        .call(
            &owner,
            "jobs.run_now",
            serde_json::json!({ "key": "notes.tidy" }),
        )
        .await?;
    let pass = jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    assert_eq!(pass.ran, 1, "the owner's ask was carried out");
    Ok(())
}

/// A job of a module the workspace may not use is not one anybody may ask for.
///
/// The same rule `jobs::tick` applies an hour later, applied at the moment
/// somebody presses the button, so the refusal reaches a person instead of a
/// log line.
#[tokio::test]
async fn a_job_of_a_revoked_module_is_refused_when_it_is_asked_for() -> Result<()> {
    let (db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    entitlement::revoke(&db, "acme", "notes").await?;

    let owner = signed_in_as(&db, Role::Owner).await?;
    let err = platform_actions()
        .call(
            &owner,
            "jobs.run_now",
            serde_json::json!({ "key": "notes.tidy" }),
        )
        .await
        .expect_err("the workspace may not use this module");
    assert_eq!(err.code, "entitlement.not_enabled");
    assert_eq!(err.params.get("module").map(String::as_str), Some("notes"));
    Ok(())
}

/// A job a later build declares differently is corrected where it already runs.
///
/// A job used to be frozen at the moment it was first declared: `ensure`
/// returned the row it found without reading it, so a workspace kept whatever
/// the first build said. An hourly run could not be made quarter-hourly, a job
/// on the wrong action could not be repaired, and nothing said so — the only
/// way out was editing the row in the database by hand.
#[tokio::test]
async fn a_job_this_build_declares_differently_is_brought_up_to_date() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;
    jobs::tick(&ctx, &registry(), "Europe/Istanbul", "runner-1").await?;
    let before = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job");
    assert_eq!(before.runs, 1);

    // A later build: the same job, every fifteen minutes instead of every
    // minute, doing something slightly different.
    let corrected = jobs::ensure(
        ctx.handle(),
        NewJob {
            every_seconds: Some(900),
            input: Some(serde_json::json!({ "text": "swept better" })),
            ..every_minute()
        },
        "Europe/Istanbul",
    )
    .await?;
    assert_eq!(corrected.every_seconds, Some(900));
    assert_eq!(
        corrected.input,
        Some(serde_json::json!({ "text": "swept better" }))
    );

    // What the workspace did is not the declaration's to reset, and a deploy
    // does not make every job on every workspace run at once.
    assert_eq!(corrected.runs, 1);
    assert_eq!(corrected.next_run_at, before.next_run_at);

    // Somebody switched it off. A deploy does not switch it back on, for the
    // same reason a seed does not put back a row somebody deleted.
    ctx.handle()
        .conn()
        .query("UPDATE job SET enabled = false WHERE key = 'notes.tidy'")
        .await?
        .check()?;
    let again = jobs::ensure(
        ctx.handle(),
        NewJob {
            every_seconds: Some(1800),
            ..every_minute()
        },
        "Europe/Istanbul",
    )
    .await?;
    assert_eq!(again.every_seconds, Some(1800));
    assert!(!again.enabled, "a job an owner switched off stays off");
    Ok(())
}

/// A job that stops being manual is given a time to run at.
///
/// A manual job has no next time at all, so leaving that alone when the
/// schedule itself changes would be a job that is on a clock and never runs.
#[tokio::test]
async fn a_job_that_stops_being_manual_gets_a_time_to_run_at() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let manual = jobs::ensure(
        ctx.handle(),
        NewJob {
            schedule: Schedule::Manual,
            every_seconds: None,
            ..every_minute()
        },
        "UTC",
    )
    .await?;
    assert!(manual.next_run_at.is_none(), "manual means when asked");

    let scheduled = jobs::ensure(ctx.handle(), every_minute(), "UTC").await?;
    assert_eq!(scheduled.schedule, "every");
    assert!(
        scheduled.next_run_at.is_some(),
        "a job on a clock with no time on it never runs"
    );
    Ok(())
}

/// The clock moves only when the first guarded write actually collides.
#[tokio::test]
async fn declaring_a_new_job_retries_a_collision() -> Result<()> {
    let (db, ctx) = ready().await?;
    let after = Clock::fixed("2026-12-29T12:00:00Z").unwrap();
    let job = conflict_once(
        &db,
        "CREATE type::record('job'",
        after.clone(),
        jobs::ensure(ctx.handle(), every_minute(), "UTC"),
    )
    .await?;
    assert_eq!(ctx.handle().now(), after.now(), "the CREATE collided");
    assert_eq!(job.key, "notes.tidy");
    assert!(job.next_run_at.is_some());
    Ok(())
}

#[tokio::test]
async fn declaring_a_changed_job_retries_a_collision() -> Result<()> {
    let (db, ctx) = ready().await?;
    let before = jobs::ensure(ctx.handle(), every_minute(), "UTC").await?;
    let after = Clock::fixed("2026-12-29T12:00:00Z").unwrap();
    let changed = NewJob {
        every_seconds: Some(120),
        input: None,
        ..every_minute()
    };
    let job = conflict_once(
        &db,
        "UPDATE type::record('job'",
        after.clone(),
        jobs::ensure(ctx.handle(), changed, "UTC"),
    )
    .await?;
    assert_eq!(ctx.handle().now(), after.now(), "the UPDATE collided");
    assert_eq!(job.every_seconds, Some(120));
    assert_eq!(job.input, None);
    assert_eq!(job.next_run_at, before.next_run_at);
    Ok(())
}

#[tokio::test]
async fn declaring_a_refused_job_reports_the_reason() -> Result<()> {
    let (_db, ctx) = ready().await?;
    ctx.handle()
        .conn()
        .query(
            r#"DEFINE EVENT refuse_job ON job WHEN $event = 'CREATE'
               THEN { THROW '{"code":"notes.refused"}' };"#,
        )
        .await?
        .check()?;
    let error = jobs::ensure(ctx.handle(), every_minute(), "UTC")
        .await
        .expect_err("the database refused the job");
    assert_eq!(error.code, "notes.refused");
    Ok(())
}

/// Two grants at once both run a module's seed, and both declare its job.
/// Both succeed and there is one job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declaring_a_job_twice_at_once_leaves_one_and_neither_fails() -> Result<()> {
    for round in 0..10 {
        let (_db, ctx) = ready().await?;
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let own = ctx.handle().own_session().await?;
            tasks.push(tokio::spawn(async move {
                jobs::ensure(&own, every_minute(), "Europe/Istanbul").await
            }));
        }
        for task in tasks {
            task.await.expect("a declarer panicked")?;
        }
        let rows: Vec<serde_json::Value> = ctx
            .handle()
            .conn()
            .query("SELECT key FROM job WHERE key = 'notes.tidy'")
            .await?
            .take(0)?;
        assert_eq!(rows.len(), 1, "round {round}");
    }
    Ok(())
}

/// A pass longer than the lease pushes a live lease forward. A lease that has
/// already run out stays out, so another server can take the job.
#[tokio::test]
async fn a_live_lease_is_pushed_forward_and_a_spent_one_is_not() -> Result<()> {
    let (_db, ctx) = ready().await?;
    jobs::ensure(ctx.handle(), every_minute(), "Europe/Istanbul").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;
    jobs::claim(ctx.handle(), "notes.tidy", "runner-1").await?;
    ctx.handle()
        .conn()
        .query("UPDATE job SET locked_until = time::now() + 1s WHERE key = 'notes.tidy'")
        .await?
        .check()?;
    let before = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job")
        .locked_until
        .expect("a live lease");
    jobs::extend(ctx.handle(), "notes.tidy").await?;
    let after = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job")
        .locked_until
        .expect("still held");
    assert!(
        after > before,
        "a live lease moves forward: {before} then {after}"
    );

    ctx.handle()
        .conn()
        .query("UPDATE job SET locked_until = time::now() - 1m WHERE key = 'notes.tidy'")
        .await?
        .check()?;
    let spent = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job")
        .locked_until;
    jobs::extend(ctx.handle(), "notes.tidy").await?;
    let still = jobs::get(ctx.handle(), "notes.tidy")
        .await?
        .expect("the job")
        .locked_until;
    assert_eq!(
        still, spent,
        "a spent lease stays spent so another server can take it"
    );
    Ok(())
}

/// **A job whose write only asked has not run it** (review of 2026-12-26,
/// 07:35): the pass counts it as waiting, never as run.
#[tokio::test]
async fn a_job_whose_write_waits_for_an_approval_is_counted_as_waiting() -> Result<()> {
    let (_db, ctx) = ready().await?;
    let mut registry = registry();
    registry.add([
        ActionDef {
            name: "notes.ask",
            permission: "notes.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask instead of writing",
            personal: &[],
            handler: |ctx, _| {
                Box::pin(async move {
                    let answer = serde_json::json!({});
                    Ok(xlarge_platform::approval::waiting_answer(
                        &ctx, "asked", answer,
                    ))
                })
            },
        },
        // The job's own action, which hands the asking on.
        ActionDef {
            name: "notes.nightly",
            permission: "notes.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Call the write that asks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let registry = xlarge_platform::registry::calling().expect("a registry");
                    registry.call(&ctx, "notes.ask", input).await?;
                    Ok(serde_json::json!({ "done": 1 }))
                })
            },
        },
    ])?;
    let nightly = NewJob {
        key: "notes.nightly".into(),
        action: "notes.nightly".into(),
        ..every_minute()
    };
    for job in [nightly, every_minute()] {
        jobs::ensure(ctx.handle(), job, "UTC").await?;
    }
    jobs::run_now(ctx.handle(), "notes.nightly").await?;
    jobs::run_now(ctx.handle(), "notes.tidy").await?;
    let pass = jobs::tick(&ctx, &registry, "UTC", "test").await?;
    let pass = serde_json::to_value(&pass).expect("a pass");
    assert_eq!(
        pass,
        serde_json::json!({ "ran": 1, "waiting": 1, "failed": 0, "skipped": 0 })
    );
    Ok(())
}
