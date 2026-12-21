//! The work a server runs by itself (spec 087): each module's jobs declared for each workspace, and the loop that runs what is due.

use super::*;

/// How often a server looks for work that is due. Short enough that a job
/// asked for by hand runs while somebody is still watching, long enough that an
/// idle server is idle.
pub(crate) const TICK_SECONDS: u64 = 15;

/// The next beat of the work that runs by itself, or `false` once the server
/// is stopping (#32).
pub(crate) async fn next_beat(beat: &mut tokio::time::Interval, stopping: &Stopping) -> bool {
    if stopping.asked() {
        return false;
    }
    tokio::select! {
        _ = beat.tick() => !stopping.asked(),
        () = stopping.clone().wait() => false,
    }
}

/// The work that runs by itself, and the rules that decide what people are told.
///
/// Declared here rather than in a module, because the alert engine belongs to
/// the platform: a module ships rules, and this is what runs them. Once the
/// server is stopping, no new pass starts; the passes already running finish,
/// and then the loop ends (#32).
pub(crate) async fn start_the_jobs(
    db: Db,
    store: Store,
    served: workspaces::Served,
    registry: xlarge_platform::registry::Registry,
    demo: Option<demo::Demo>,
    stopping: Stopping,
) -> Result<tokio::task::JoinHandle<()>> {
    // A server for one workspace declares its work before it answers anything,
    // and says so at the terminal if it cannot. A server for many declares each
    // workspace's the first time its tick reaches it.
    let mut declared: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let workspaces::Served::One(tenant) = &served {
        let timezone = declare_the_jobs(&db, tenant).await?;
        declared.insert(tenant.as_str().to_string(), timezone);
    }

    let runner = jobs::runner_name();
    let work = tokio::spawn(async move {
        let mut beat = tokio::time::interval(std::time::Duration::from_secs(TICK_SECONDS));
        while next_beat(&mut beat, &stopping).await {
            // Sandboxes whose day is over go first, so no pass is run in a
            // workspace that is about to be removed.
            if matches!(served, workspaces::Served::ByHost { .. })
                && let Err(err) = demo::scheduled_sweep(demo.as_ref(), &db, &store).await
            {
                tracing::error!(error = %err, "the sweep for sandboxes past their last day could not run");
            }
            // A stopping server starts no next sweep; the one run finished.
            if stopping.asked() {
                break;
            }
            // And the sign-ups of workspaces deleted a day ago (spec 084).
            if matches!(served, workspaces::Served::ByHost { .. })
                && let Err(err) = xlarge_platform::sign_up::sweep(&db).await
            {
                tracing::error!(error = %err, "the sweep for deleted workspaces' sign-ups could not run");
            }
            if stopping.asked() {
                break;
            }
            // The trial's days (spec 145): reminders, the fall to the free
            // plan, and the apps that then go quiet. Safe to run twice. A
            // server with no plans has nothing to move.
            if xlarge_platform::plan::on()
                && let Err(err) = crate::trial::pass(&db, &store).await
            {
                tracing::error!(error = %err, "the trial's daily pass could not run");
            }
            if stopping.asked() {
                break;
            }
            let tenants = match &served {
                workspaces::Served::One(tenant) => vec![tenant.clone()],
                // Every workspace that may be served right now: one made since
                // the last tick is picked up by this one, and one suspended is
                // left alone.
                workspaces::Served::ByHost { .. } => match tenant::list(&db).await {
                    Ok(records) => records
                        .into_iter()
                        .filter(|record| record.demo_pending != Some(true))
                        .filter(|record| record.state().is_ok_and(|state| state.serves_requests()))
                        .filter_map(|record| record.id().ok())
                        .collect(),
                    Err(err) => {
                        tracing::error!(error = %err, "the workspaces could not be listed; no work runs this tick");
                        continue;
                    }
                },
            };
            // Each workspace's pass in a task of its own, all at once: one
            // workspace with a slow alert rule does not hold up the others'
            // outboxes.
            let mut passes = Vec::new();
            for tenant in tenants {
                // A stopping server starts no new pass; those started finish.
                if stopping.asked() {
                    break;
                }
                let timezone = match declared.get(tenant.as_str()) {
                    Some(timezone) => timezone.clone(),
                    None => match declare_the_jobs(&db, &tenant).await {
                        Ok(timezone) => {
                            declared.insert(tenant.as_str().to_string(), timezone.clone());
                            timezone
                        }
                        Err(err) => {
                            tracing::warn!(tenant = tenant.as_str(), error = %err, "this workspace's work could not be declared");
                            // `declare_the_jobs` may already have pooled the
                            // client. Drop it so a failed declare does not
                            // keep an idle workspace open (spec 151).
                            db.unpool(&tenant.database()).await;
                            continue;
                        }
                    },
                };
                passes.push(tokio::spawn(one_pass(
                    db.clone(),
                    store.clone(),
                    tenant,
                    registry.clone(),
                    timezone,
                    runner.clone(),
                )));
            }
            for pass in passes {
                let _ = pass.await;
            }
        }
        tracing::info!("the work that runs by itself has stopped");
    });
    Ok(work)
}

/// The platform's own work in one workspace, declared again as a declaration
/// is (`jobs::ensure`). Answers with the workspace's timezone, which is what a
/// pass is run in.
pub(crate) async fn declare_the_jobs(db: &Db, tenant: &TenantId) -> Result<String> {
    let record = tenant::get(db, tenant.as_str()).await?;
    let timezone = record.timezone.clone();
    let handle = db.tenant(tenant).await?;

    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "alerts.evaluate".into(),
            action: "alerts.evaluate".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(300),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;

    // Webhooks, every minute: what endpoints want is queued from the outbox
    // and what is due is sent (spec 023).
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "webhooks.dispatch".into(),
            action: "webhooks.dispatch".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(60),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;

    // The outbox, every pass: what is due is sent within the limits (spec
    // 076); and once a day the addresses of mail older than ninety days go.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "mail.send".into(),
            action: "mail.send".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(TICK_SECONDS as i64),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "mail.forget".into(),
            action: "mail.forget".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(10),
        },
        &timezone,
    )
    .await?;
    // Reports sent on a schedule (spec 133): what is due is drawn and queued
    // every minute, and once a night the files past their seven days go.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "reports.deliver".into(),
            action: "reports.deliver".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(60),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "reports.forget".into(),
            action: "reports.forget".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(15),
        },
        &timezone,
    )
    .await?;
    // People talking (spec 077): once a night, the messages past their
    // years go, two people's after two at most and a record's no sooner than
    // its records'. A group channel has no end unless an admin set one
    // (spec 178, B41); the same job then deletes those messages.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "talk.forget".into(),
            action: "talk.forget".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(20),
        },
        &timezone,
    )
    .await?;
    // Incoming mail (spec 178): once a night, the workspace's mailbox is
    // read and a message to an alias is landed.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "mail.fetch".into(),
            action: "mail.fetch".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(40),
        },
        &timezone,
    )
    .await?;
    // Old rows (spec 178): once a night, every enabled rule archives or
    // deletes what is older than the number of days it names.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "platform.recycle".into(),
            action: "platform.recycle".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(50),
        },
        &timezone,
    )
    .await?;
    // The assistant's conversations (spec 095): once a night, those nobody
    // spoke in for longer than the workspace keeps them go.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "agents.forget".into(),
            action: "agents.forget".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(30),
        },
        &timezone,
    )
    .await?;

    // The Central Bank's rates, once a working day after the bank publishes
    // them at half past three, Istanbul time (spec 023). Nothing is called
    // until the workspace sets the address.
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "currency.fetch_rates".into(),
            action: "currency.fetch_rates".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(15),
            at_minute: Some(45),
        },
        &timezone,
    )
    .await?;

    // The outbox, every fifteen seconds. An event is not a notification: a
    // person waiting for a bell would notice five minutes, and a ledger posting
    // behind a receipt would not. Fifteen is the tick, so this is "every pass".
    // Rules whose date is today, or whose schedule is due (spec 178).
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "automation.due".into(),
            action: "automation.due".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(60),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;
    // Scores for the challenges that are open today (spec 178).
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "gamification.compute".into(),
            action: "gamification.compute".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(60),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;
    jobs::ensure(
        &handle,
        xlarge_platform::jobs::NewJob {
            key: "events.drain".into(),
            action: "events.drain".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(TICK_SECONDS as i64),
            at_hour: None,
            at_minute: None,
        },
        &timezone,
    )
    .await?;
    Ok(timezone)
}

/// Keep every record's search-by-meaning vector current (spec 148, part E).
///
/// At boot, and then on a slow beat, each workspace's rows that are missing a
/// vector or carry one from another model are made again in small batches.
/// The pass is resumable: it reads the rows from the beginning and skips the
/// ones already made, so a server stopped halfway finishes the rest next time.
/// A server with no meaning service or model has nothing to index, and its
/// pass finds nothing; one waiting for a service that was down at boot starts
/// it anyway, and the first pass after the service answers has work to do.
///
/// Once the server is stopping, no workspace's pass starts; the one running
/// finishes, and the loop ends (#32).
pub(crate) fn start_meaning(
    db: Db,
    served: workspaces::Served,
    stopping: Stopping,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut beat = tokio::time::interval(std::time::Duration::from_secs(300));
        while next_beat(&mut beat, &stopping).await {
            let tenants = match &served {
                workspaces::Served::One(tenant) => vec![tenant.clone()],
                workspaces::Served::ByHost { .. } => match tenant::list(&db).await {
                    Ok(records) => records
                        .into_iter()
                        .filter(|record| record.state().is_ok_and(|state| state.serves_requests()))
                        .filter_map(|record| record.id().ok())
                        .collect(),
                    Err(err) => {
                        tracing::warn!(error = %err, "the workspaces could not be listed; no search-by-meaning pass runs this beat");
                        continue;
                    }
                },
            };
            for tenant in tenants {
                if stopping.asked() {
                    break;
                }
                let handle = match db.tenant(&tenant).await {
                    Ok(handle) => handle,
                    Err(err) => {
                        tracing::warn!(tenant = tenant.as_str(), error = %err, "a workspace could not be opened for search by meaning");
                        continue;
                    }
                };
                match xlarge_platform::similar::reindex(&handle).await {
                    Ok(0) => {}
                    Ok(made) => tracing::info!(
                        tenant = tenant.as_str(),
                        made,
                        "records were indexed for search by meaning"
                    ),
                    Err(err) => tracing::warn!(
                        tenant = tenant.as_str(),
                        code = %err.code,
                        "a search-by-meaning pass could not finish"
                    ),
                }
            }
        }
        tracing::info!("search by meaning has stopped");
    })
}

/// One workspace's pass of the scheduler.
///
/// A fresh context each time, so a tenant that was suspended or a module that
/// was revoked takes effect at the next pass rather than at the next restart.
///
/// Drops the pooled client afterwards when nothing is holding the workspace
/// (a follow, a bell or a turn) and the database is not in memory. Opening
/// through `Ctx::system` would otherwise re-pool a workspace the idle sweep
/// had just reaped, even when no job was due (spec 151). An in-memory
/// connection is the datastore, so [`Db::unpool`] leaves it pooled.
pub(crate) async fn one_pass(
    db: Db,
    store: Store,
    tenant: TenantId,
    registry: xlarge_platform::registry::Registry,
    timezone: String,
    runner: String,
) -> xlarge_platform::jobs::Pass {
    let database = tenant.database();
    let outcome = match Ctx::system(&db, &store, tenant.as_str()).await {
        Ok(ctx) => {
            // The pass runs in a task of its own so that a panic costs one
            // pass rather than every pass there will ever be.
            //
            // This loop is the server's whole scheduler and its `JoinHandle`
            // is dropped, so a panic anywhere under `tick` — one `unwrap()` on
            // a malformed payload — ended it silently: no outbox drained again,
            // no alert evaluated again, one line on stderr, and a restart
            // buying exactly one more pass. A panic in a spawned task comes
            // back as a `JoinError` instead, and the next tick happens.
            let pass =
                tokio::spawn(async move { jobs::tick(&ctx, &registry, &timezone, &runner).await });
            match pass.await {
                Ok(Ok(pass)) => pass,
                Ok(Err(err)) => {
                    tracing::error!(tenant = tenant.as_str(), error = %err, "the jobs runner could not finish a pass");
                    xlarge_platform::jobs::Pass::default()
                }
                Err(join) if join.is_panic() => {
                    tracing::error!(
                        tenant = tenant.as_str(),
                        "a scheduled job panicked; this pass is lost and the runner carries on"
                    );
                    xlarge_platform::jobs::Pass::default()
                }
                Err(err) => {
                    tracing::error!(tenant = tenant.as_str(), error = %err, "a pass of the jobs runner stopped");
                    xlarge_platform::jobs::Pass::default()
                }
            }
        }
        Err(err) => {
            tracing::warn!(tenant = tenant.as_str(), error = %err, "no work will run until this tenant is served again");
            xlarge_platform::jobs::Pass::default()
        }
    };
    if !db.held(&database) {
        db.unpool(&database).await;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::jobs::{self, NewJob, Schedule};
    use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
    use xlarge_platform::tenant::{self, NewTenant};
    use xlarge_platform::{entitlement, error::Result};

    fn note(ctx: xlarge_platform::context::Ctx, input: serde_json::Value) -> ActionResult {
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
            .add([ActionDef {
                name: "notes.write",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Write a note",
                personal: &[],
                handler: note,
            }])
            .expect("no collision");
        registry
    }

    async fn ready() -> Result<(Db, TenantId)> {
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
        let tenant = TenantId::parse("acme")?;
        let handle = db.tenant(&tenant).await?;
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
        Ok((db, tenant))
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

    /// The job loop leaves an in-memory client pooled (spec 151). Dropping it
    /// drops the datastore, and the next request answers NotFound. A due job
    /// still runs, and what it wrote is still there after the pass. A server
    /// that is not in memory still drops the client (`Db::unpool`).
    #[tokio::test]
    async fn an_in_memory_workspace_stays_readable_across_passes_and_a_due_job_still_runs()
    -> Result<()> {
        let files = Store::in_memory();
        let runner = "runner-1".to_string();

        let (db, tenant) = ready().await?;
        let handle = db.tenant(&tenant).await?;
        jobs::ensure(&handle, every_minute(), "Europe/Istanbul").await?;
        drop(handle);
        one_pass(
            db.clone(),
            files.clone(),
            tenant.clone(),
            registry(),
            "Europe/Istanbul".into(),
            runner.clone(),
        )
        .await;
        assert!(
            db.pooled_has(&tenant.database()).await,
            "an in-memory workspace was dropped; the next request would answer NotFound"
        );
        one_pass(
            db.clone(),
            files.clone(),
            tenant.clone(),
            registry(),
            "Europe/Istanbul".into(),
            runner.clone(),
        )
        .await;
        assert!(
            db.pooled_has(&tenant.database()).await,
            "a second pass dropped an in-memory workspace"
        );

        let (db, tenant) = ready().await?;
        let handle = db.tenant(&tenant).await?;
        jobs::ensure(&handle, every_minute(), "Europe/Istanbul").await?;
        jobs::run_now(&handle, "notes.tidy").await?;
        drop(handle);
        let pass = one_pass(
            db.clone(),
            files,
            tenant.clone(),
            registry(),
            "Europe/Istanbul".into(),
            runner,
        )
        .await;
        assert_eq!(pass.ran, 1, "a due job still runs");
        assert!(
            db.pooled_has(&tenant.database()).await,
            "the in-memory client was dropped after the due job ran"
        );
        Ok(())
    }

    /// Search by meaning starts no new pass once the server is stopping, and
    /// its loop ends rather than waiting five minutes for its next beat (#32).
    #[tokio::test]
    async fn search_by_meaning_starts_no_new_pass_once_the_server_is_stopping() -> Result<()> {
        let (db, tenant) = ready().await?;
        let ends = std::time::Duration::from_secs(10);

        // Asked before it starts: no pass, and the loop ends.
        let (stop, stopping) = crate::serve::stopping();
        stop.send(true).expect("the loop listens");
        let meaning = start_meaning(
            db.clone(),
            workspaces::Served::One(tenant.clone()),
            stopping,
        );
        tokio::time::timeout(ends, meaning)
            .await
            .expect("a stopping loop ends at once")
            .expect("the loop's task");

        // Started, it ends once asked, without waiting for its next beat.
        let (stop, stopping) = crate::serve::stopping();
        let meaning = start_meaning(db.clone(), workspaces::Served::One(tenant), stopping);
        tokio::task::yield_now().await;
        stop.send(true).expect("the loop listens");
        tokio::time::timeout(ends, meaning)
            .await
            .expect("a waiting loop ends once asked")
            .expect("the loop's task");
        Ok(())
    }
}
