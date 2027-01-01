//! Automation rules (spec 178): once per event, as the owner, with a loop
//! guard, on a fake clock. The webhook lives in `automation_webhook`, its own
//! process, because serving a sealing key here would offer an app to every
//! other test in this binary.

use xlarge_platform::activities;
use xlarge_platform::automation::{self, ActionIn, Put};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::AutomationDecl;
use xlarge_platform::registry::{ActionDef, ActionHandler, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};

async fn workspace() -> Result<(Db, Ctx)> {
    workspace_in(None).await
}

async fn workspace_in(timezone: Option<&str>) -> Result<(Db, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T05:00:00Z").expect("a clock"));
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: timezone.map(str::to_string),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    for module in ["invoice", "dated"] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, ctx))
}

fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(activities::definitions())?;
    registry.add(automation::definitions())?;
    registry.about(activities::SUBJECTS)?;
    registry.add([
        noting("activities.set_note", |ctx, input| {
            note(ctx, input, "activity")
        }),
        noting("invoice.set_note", |ctx, input| note(ctx, input, "invoice")),
        noting("dated.set_note", |ctx, input| note(ctx, input, "dated")),
        noting("dated.plan", plan),
    ])?;
    let open = |table: &str, by: &str| AutomationDecl {
        table: table.into(),
        writes: [("note".to_string(), by.to_string())].into(),
        ..AutomationDecl::default()
    };
    registry.open_to_rules(
        "platform",
        &[
            AutomationDecl {
                about: true,
                ..open("activity", "activities.set_note")
            },
            AutomationDecl {
                company: Some("company".into()),
                ..open("invoice", "invoice.set_note")
            },
            AutomationDecl {
                shared: Some("a test's".into()),
                ..open("dated", "dated.set_note")
            },
            AutomationDecl {
                table: "note_card".into(),
                shared: Some("a test's".into()),
                ..AutomationDecl::default()
            },
        ],
    )?;
    Ok(registry)
}

/// The action that owns a table's note: what a rule's write goes through.
fn noting(name: &'static str, handler: ActionHandler) -> ActionDef {
    ActionDef {
        name,
        permission: "activities.write",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Write a note",
        personal: &[],
        handler,
    }
}

fn note(ctx: Ctx, input: serde_json::Value, table: &'static str) -> ActionResult {
    Box::pin(async move {
        ctx.handle()
            .conn()
            .query(
                "UPDATE type::record($table, $id) SET note = $note, version = version + 1
                 WHERE version = $version",
            )
            .bind(("table", table))
            .bind(("id", input["id"].as_str().map(str::to_string)))
            .bind(("note", input["note"].as_str().map(str::to_string)))
            .bind(("version", input["version"].as_i64()))
            .await?
            .check()?;
        Ok(input)
    })
}

/// Plan a dated record the way the product planning actions do: the typed
/// time is read where the workspace is, and the row keeps the instant.
fn plan(ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        let typed = input["at"].as_str().unwrap_or_default();
        let at = xlarge_platform::clock::instant(typed, ctx.timezone())
            .ok_or_else(|| xlarge_platform::error::AppError::new("dated.bad_time"))?;
        ctx.handle()
            .conn()
            .query("CREATE type::record('dated', $id) SET due_on = $due, version = 1")
            .bind(("id", input["id"].as_str().map(str::to_string)))
            .bind(("due", at))
            .await?
            .check()?;
        Ok(input)
    })
}

async fn person(ctx: &Ctx, email: &str, role: Role) -> Result<String> {
    let user = identity::create_user(
        ctx.handle(),
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(user.id)
}

async fn signed(db: &Db, email: &str, role: Role) -> Result<Ctx> {
    let system = Ctx::system(db, &Store::in_memory(), "acme").await?;
    person(&system, email, role).await?;
    let grant = identity::sign_in(system.handle(), email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn mail_action(subject: &str, body: &str) -> ActionIn {
    ActionIn {
        kind: "mail".into(),
        field: None,
        value: None,
        address: Some("ada@example.com".into()),
        template: None,
        subject: Some(subject.into()),
        body: Some(body.into()),
        activity_type: None,
        activity_summary: None,
        webhook_url: None,
        secret: None,
    }
}

fn write_note(value: &str) -> ActionIn {
    ActionIn {
        kind: "write".into(),
        field: Some("note".into()),
        value: Some(value.into()),
        address: None,
        template: None,
        subject: None,
        body: None,
        activity_type: None,
        activity_summary: None,
        webhook_url: None,
        secret: None,
    }
}

async fn schedule(
    registry: &Registry,
    ctx: &Ctx,
    assignee: &str,
    summary: &str,
    due: &str,
    note: Option<&str>,
) -> Result<serde_json::Value> {
    registry
        .call(
            ctx,
            "activities.schedule",
            serde_json::json!({
                "type": "todo",
                "summary": summary,
                "dueOn": due,
                "assignee": assignee,
                "note": note,
            }),
        )
        .await
}

async fn rows(ctx: &Ctx, query: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = ctx.handle().conn().query(query).await?;
    Ok(response.take(0)?)
}

#[tokio::test]
async fn a_created_record_that_matches_sends_one_mail_and_an_audit_line() -> Result<()> {
    let (db, ctx) = workspace().await?;
    let manager = signed(&db, "maya@example.com", Role::Manager).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    registry
        .call(
            &manager,
            "automation.put",
            serde_json::to_value(Put {
                name: "Hello mail".into(),
                model: "activity".into(),
                when: "created".into(),
                field: None,
                to_value: None,
                filter_field: Some("summary".into()),
                filter_equals: Some("Hello".into()),
                every_seconds: None,
                at_hour: None,
                actions: vec![mail_action("Hello {summary}", "Note {note}")],
            })
            .expect("the rule"),
        )
        .await?;
    let hello = schedule(&registry, &ctx, &ada, "Hello", "2026-10-20", Some("Ask")).await?;
    let id = hello["id"].as_str().expect("an id").to_string();
    let other = schedule(&registry, &ctx, &ada, "Other", "2026-10-20", Some("Ask")).await?;
    let _ = other;
    let queued = rows(
        &ctx,
        "SELECT subject, body FROM mail WHERE kind = 'automation'",
    )
    .await?;
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0]["subject"], "Hello Hello");
    assert_eq!(queued[0]["body"], "Note Ask");
    let again = activities::get(&ctx, &id).await?;
    automation::after_write(
        &registry,
        &ctx,
        "activity",
        &id,
        None,
        &serde_json::to_value(&again).expect("json"),
    )
    .await?;
    let queued = rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'").await?;
    assert_eq!(
        queued.len(),
        1,
        "a second look at the same create does not send again"
    );
    let ran = rows(&ctx, "SELECT outcome FROM automation_run").await?;
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert_eq!(ran[0]["outcome"], "done");
    let audit = rows(
        &ctx,
        "SELECT action FROM audit WHERE action = 'automation.run'",
    )
    .await?;
    assert_eq!(audit.len(), 1, "{audit:?}");
    Ok(())
}

#[tokio::test]
async fn a_field_changes_to_a_value_once_and_again_when_it_returns() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Moved".into(),
            model: "activity".into(),
            when: "field".into(),
            field: Some("due_on".into()),
            to_value: Some("2026-12-01".into()),
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("moved")],
        },
    )
    .await?;
    let registry = registry()?;
    let made = schedule(&registry, &ctx, &ada, "Ring", "2026-10-20", None).await?;
    let id = made["id"].as_str().expect("an id").to_string();
    let mut version = made["version"].as_i64().expect("a version");
    assert!(activities::get(&ctx, &id).await?.note.is_none());

    registry
        .call(
            &ctx,
            "activities.reschedule",
            serde_json::json!({ "id": id, "version": version, "dueOn": "2026-12-01" }),
        )
        .await?;
    let moved = activities::get(&ctx, &id).await?;
    version = moved.version;
    assert_eq!(moved.note.as_deref(), Some("moved"));
    assert_eq!(
        rows(&ctx, "SELECT outcome FROM automation_run")
            .await?
            .len(),
        1
    );

    registry
        .call(
            &ctx,
            "activities.reschedule",
            serde_json::json!({ "id": id, "version": version, "dueOn": "2026-12-01" }),
        )
        .await?;
    version = activities::get(&ctx, &id).await?.version;
    assert_eq!(
        rows(&ctx, "SELECT outcome FROM automation_run")
            .await?
            .len(),
        1
    );

    registry
        .call(
            &ctx,
            "activities.reschedule",
            serde_json::json!({ "id": id, "version": version, "dueOn": "2026-12-02" }),
        )
        .await?;
    version = activities::get(&ctx, &id).await?.version;
    assert_eq!(
        rows(&ctx, "SELECT outcome FROM automation_run")
            .await?
            .len(),
        1
    );

    registry
        .call(
            &ctx,
            "activities.reschedule",
            serde_json::json!({ "id": id, "version": version, "dueOn": "2026-12-01" }),
        )
        .await?;
    assert_eq!(
        rows(&ctx, "SELECT outcome FROM automation_run")
            .await?
            .len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn a_date_is_reached_on_the_fake_clock_and_a_schedule_once_a_slot() -> Result<()> {
    let (db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    let made = schedule(&registry, &ctx, &ada, "Due", "2026-10-15", None).await?;
    let id = made["id"].as_str().expect("an id").to_string();
    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "On the day".into(),
            model: "activity".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("due")],
        },
    )
    .await?;
    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "Hourly".into(),
            model: "activity".into(),
            when: "schedule".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: Some(3600),
            at_hour: None,
            actions: vec![mail_action("Tick", "Tick")],
        },
    )
    .await?;

    // The schedule is due as soon as it is saved. The date is still tomorrow.
    let first = automation::due(&registry, &ctx).await?;
    assert!(first["ran"].as_i64().unwrap_or(0) >= 1, "{first}");
    assert!(activities::get(&ctx, &id).await?.note.is_none());
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        1
    );
    let quiet = automation::due(&registry, &ctx).await?;
    assert_eq!(quiet["unchanged"], true, "{quiet}");

    db.set_clock(Clock::fixed("2026-10-15T05:00:00Z").expect("the next day"));
    let ran = automation::due(&registry, &ctx).await?;
    assert!(ran["ran"].as_i64().unwrap_or(0) >= 1, "{ran}");
    assert_eq!(
        activities::get(&ctx, &id).await?.note.as_deref(),
        Some("due")
    );
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        2
    );
    let again = automation::due(&registry, &ctx).await?;
    assert_eq!(again["unchanged"], true, "{again}");
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        2
    );

    db.set_clock(Clock::fixed("2026-10-15T06:00:00Z").expect("an hour later"));
    automation::due(&registry, &ctx).await?;
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        3
    );
    let dated = rows(
        &ctx,
        "SELECT outcome FROM automation_run WHERE record_id != 'schedule'",
    )
    .await?;
    assert_eq!(dated.len(), 1, "{dated:?}");
    Ok(())
}

#[tokio::test]
async fn the_owner_who_may_not_write_is_refused_and_one_who_may_writes() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let staff = person(&ctx, "sam@example.com", Role::Staff).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    automation::save(
        &registry()?,
        &ctx,
        &staff,
        Put {
            name: "Staff".into(),
            model: "activity".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: Some("summary".into()),
            filter_equals: Some("Staff".into()),
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("nope")],
        },
    )
    .await?;
    let registry = registry()?;
    let blocked = schedule(&registry, &ctx, &ada, "Staff", "2026-10-20", None).await?;
    let blocked_id = blocked["id"].as_str().expect("an id");
    assert!(activities::get(&ctx, blocked_id).await?.note.is_none());
    let refused = rows(&ctx, "SELECT outcome FROM automation_run").await?;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["outcome"], "refused");

    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "Operator".into(),
            model: "activity".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: Some("summary".into()),
            filter_equals: Some("Operator".into()),
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("yes")],
        },
    )
    .await?;
    let allowed = schedule(&registry, &ctx, &ada, "Operator", "2026-10-20", None).await?;
    let allowed_id = allowed["id"].as_str().expect("an id");
    assert_eq!(
        activities::get(&ctx, allowed_id).await?.note.as_deref(),
        Some("yes")
    );
    let done = rows(
        &ctx,
        "SELECT outcome FROM automation_run WHERE outcome = 'done'",
    )
    .await?;
    assert_eq!(done.len(), 1, "{done:?}");
    Ok(())
}

#[tokio::test]
async fn a_rule_does_not_trigger_itself_when_it_adds_an_activity() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Child".into(),
            model: "activity".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![ActionIn {
                kind: "activity".into(),
                field: None,
                value: None,
                address: None,
                template: None,
                subject: None,
                body: None,
                activity_type: Some("todo".into()),
                activity_summary: Some("child".into()),
                webhook_url: None,
                secret: None,
            }],
        },
    )
    .await?;
    let registry = registry()?;
    schedule(&registry, &ctx, &ada, "parent", "2026-10-20", None).await?;
    let activities = rows(&ctx, "SELECT summary FROM activity").await?;
    let summaries: Vec<&str> = activities
        .iter()
        .filter_map(|row| row["summary"].as_str())
        .collect();
    assert_eq!(summaries.len(), 2, "{activities:?}");
    assert!(summaries.contains(&"parent"));
    assert!(summaries.contains(&"child"));
    assert_eq!(
        rows(&ctx, "SELECT outcome FROM automation_run")
            .await?
            .len(),
        1
    );
    Ok(())
}

/// A date rule reads a page of 200 and used to stop there. The rows past
/// that page are the same day and are visited too.
#[tokio::test]
async fn a_date_rule_visits_the_rows_past_the_first_page() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "On the day".into(),
            model: "activity".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("due")],
        },
    )
    .await?;
    activities::ensure_types(ctx.handle()).await?;
    let ids: Vec<String> = (0..201).map(|_| xlarge_platform::ids::new_id()).collect();
    ctx.handle()
        .conn()
        .query(
            "FOR $id IN $ids {
                 CREATE type::record('activity', $id) SET
                     type = type::record('activity_type', 'todo'),
                     summary = 'Due', due_on = '2026-10-14',
                     assignee = type::record('app_user', $ada),
                     done = false, version = 1;
             };",
        )
        .bind(("ids", ids))
        .bind(("ada", ada))
        .await?
        .check()?;
    let ran = automation::due(&registry()?, &ctx).await?;
    assert_eq!(ran["ran"].as_i64(), Some(201), "{ran}");
    assert_eq!(
        rows(&ctx, "SELECT id FROM activity WHERE note = 'due'")
            .await?
            .len(),
        201
    );
    Ok(())
}

/// A date rule on a company-tagged table writes only the rows in the companies
/// its owner belongs to (spec 189). The editor connection bypasses the table
/// rule, so the wall has to be in the read and the write.
#[tokio::test]
async fn a_date_rule_does_not_write_another_companys_row() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let manager = person(&ctx, "maya@example.com", Role::Manager).await?;
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    identity::add_company_member(ctx.handle(), "the", &manager).await?;
    ctx.handle()
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS invoice SCHEMALESS;
             CREATE type::record('invoice', $home) SET
                 company = type::record('company', 'the'),
                 due_on = '2026-10-14', note = '', version = 1;
             CREATE type::record('invoice', $other) SET
                 company = type::record('company', 'subsidiary'),
                 due_on = '2026-10-14', note = '', version = 1;",
        )
        .bind(("home", "home"))
        .bind(("other", "other"))
        .await?
        .check()?;
    automation::save(
        &registry()?,
        &ctx,
        &manager,
        Put {
            name: "Due notes".into(),
            model: "invoice".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("seen")],
        },
    )
    .await?;
    automation::due(&registry()?, &ctx).await?;
    let notes = rows(
        &ctx,
        "SELECT record::id(id) AS id, note FROM invoice ORDER BY id",
    )
    .await?;
    let home = notes.iter().find(|row| row["id"] == "home").expect("home");
    let other = notes
        .iter()
        .find(|row| row["id"] == "other")
        .expect("other");
    assert_eq!(home["note"], "seen", "{notes:?}");
    assert_eq!(other["note"], "", "{notes:?}");
    let refused = automation::save(
        &registry()?,
        &ctx,
        &manager,
        Put {
            name: "People".into(),
            model: "app_user".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("no")],
        },
    )
    .await
    .expect_err("a rule cannot name a person");
    assert_eq!(refused.code, "automation.bad_name");
    let company = automation::save(
        &registry()?,
        &ctx,
        &manager,
        Put {
            name: "Company".into(),
            model: "invoice".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![ActionIn {
                kind: "write".into(),
                field: Some("company".into()),
                value: Some("other".into()),
                address: None,
                template: None,
                subject: None,
                body: None,
                activity_type: None,
                activity_summary: None,
                webhook_url: None,
                secret: None,
            }],
        },
    )
    .await
    .expect_err("a rule cannot write the company");
    assert_eq!(company.code, "automation.needs_field");
    Ok(())
}

/// A date rule's mail is filled from the row, for a model that is not an activity.
#[tokio::test]
async fn a_date_rule_reads_the_row_it_is_about() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    ctx.handle()
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS note_card SCHEMALESS;
             CREATE type::record('note_card', 'keep') SET
                 title = 'Keep', due_on = '2026-10-14', version = 1;
             CREATE type::record('note_card', 'drop') SET
                 title = 'Drop', due_on = '2026-10-14', version = 1;",
        )
        .await?
        .check()?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Titles".into(),
            model: "note_card".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: Some("title".into()),
            filter_equals: Some("Keep".into()),
            every_seconds: None,
            at_hour: None,
            actions: vec![mail_action("Title {title}", "Body {title}")],
        },
    )
    .await?;
    automation::due(&registry()?, &ctx).await?;
    let queued = rows(
        &ctx,
        "SELECT subject, body FROM mail WHERE kind = 'automation'",
    )
    .await?;
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0]["subject"], "Title Keep");
    assert_eq!(queued[0]["body"], "Body Keep");
    Ok(())
}

/// A second action that cannot be kept does not leave the rule behind to run
/// with only the first action.
#[tokio::test]
async fn a_rule_is_not_kept_when_a_later_action_is_refused() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let refused = automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Half".into(),
            model: "activity".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![
                write_note("a"),
                ActionIn {
                    kind: "write".into(),
                    field: None,
                    value: None,
                    address: None,
                    template: None,
                    subject: None,
                    body: None,
                    activity_type: None,
                    activity_summary: None,
                    webhook_url: None,
                    secret: None,
                },
            ],
        },
    )
    .await
    .expect_err("the second action names no field");
    assert_eq!(refused.code, "automation.needs_field");
    assert!(
        rows(&ctx, "SELECT id FROM automation_rule")
            .await?
            .is_empty(),
        "a refused action leaves no rule"
    );
    assert!(
        rows(&ctx, "SELECT id FROM automation_action")
            .await?
            .is_empty()
    );
    Ok(())
}

/// Past the depth cap the next write waits, and the next due pass runs it.
#[tokio::test]
async fn a_chain_past_the_depth_cap_runs_on_the_next_pass() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    for step in 0..9 {
        automation::save(
            &registry()?,
            &ctx,
            &ada,
            Put {
                name: format!("Step {step}"),
                model: "activity".into(),
                when: "created".into(),
                field: None,
                to_value: None,
                filter_field: Some("summary".into()),
                filter_equals: Some(format!("n{step}")),
                every_seconds: None,
                at_hour: None,
                actions: vec![ActionIn {
                    kind: "activity".into(),
                    field: None,
                    value: None,
                    address: None,
                    template: None,
                    subject: None,
                    body: None,
                    activity_type: Some("todo".into()),
                    activity_summary: Some(format!("n{}", step + 1)),
                    webhook_url: None,
                    secret: None,
                }],
            },
        )
        .await?;
    }
    let registry = registry()?;
    schedule(&registry, &ctx, &ada, "n0", "2026-10-20", None).await?;
    let before = summaries(&ctx).await?;
    assert!(before.contains(&"n8".to_string()), "{before:?}");
    assert!(!before.contains(&"n9".to_string()), "{before:?}");
    automation::due(&registry, &ctx).await?;
    let after = summaries(&ctx).await?;
    assert!(after.contains(&"n9".to_string()), "{after:?}");
    Ok(())
}

/// A date kept as a datetime, not only a `YYYY-MM-DD` string, is still due that day.
#[tokio::test]
async fn a_date_rule_matches_a_datetime_column() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    ctx.handle()
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS dated SCHEMALESS;
             CREATE type::record('dated', 'one') SET
                 due_on = <datetime>'2026-10-14T00:00:00Z', note = '', version = 1;",
        )
        .await?
        .check()?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Datetime".into(),
            model: "dated".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("day")],
        },
    )
    .await?;
    automation::due(&registry()?, &ctx).await?;
    let notes = rows(&ctx, "SELECT note FROM dated").await?;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["note"], "day", "{notes:?}");
    Ok(())
}

/// An `at_hour` schedule keeps the hour of the workspace, not of UTC.
#[tokio::test]
async fn an_at_hour_schedule_runs_at_that_hour_where_the_workspace_is() -> Result<()> {
    let (db, ctx) = workspace_in(Some("Europe/Istanbul")).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "Nine here".into(),
            model: "activity".into(),
            when: "schedule".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: Some(9),
            actions: vec![mail_action("Nine", "Nine")],
        },
    )
    .await?;
    // 05:00 UTC is 08:00 in Istanbul: not yet.
    let early = automation::due(&registry, &ctx).await?;
    assert_eq!(early["unchanged"], true, "{early}");
    // 06:00 UTC is 09:00 in Istanbul, and it is the hour the rule names.
    db.set_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("nine here"));
    let ran = automation::due(&registry, &ctx).await?;
    assert!(ran["ran"].as_i64().unwrap_or(0) >= 1, "{ran}");
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        1
    );
    Ok(())
}

/// A daily `at_hour` keeps its local hour when the clocks move: 09:00 in
/// Berlin is 08:00 UTC before the spring change and 07:00 UTC after it.
#[tokio::test]
async fn an_at_hour_schedule_keeps_its_local_hour_across_daylight_saving() -> Result<()> {
    let (db, ctx) = workspace_in(Some("Europe/Berlin")).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    db.set_clock(Clock::fixed("2026-03-28T08:00:00Z").expect("nine before the change"));
    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "Nine in Berlin".into(),
            model: "activity".into(),
            when: "schedule".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: Some(9),
            actions: vec![mail_action("Nine", "Nine")],
        },
    )
    .await?;
    let first = automation::due(&registry, &ctx).await?;
    assert!(first["ran"].as_i64().unwrap_or(0) >= 1, "{first}");
    let next = rows(&ctx, "SELECT next_at FROM automation_rule").await?;
    let next: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(next[0]["next_at"].clone()).expect("a next time");
    assert_eq!(next.to_rfc3339(), "2026-03-29T07:00:00+00:00", "{next}");
    db.set_clock(Clock::fixed("2026-03-29T07:00:00Z").expect("nine after the change"));
    let second = automation::due(&registry, &ctx).await?;
    assert!(second["ran"].as_i64().unwrap_or(0) >= 1, "{second}");
    assert_eq!(
        rows(&ctx, "SELECT subject FROM mail WHERE kind = 'automation'")
            .await?
            .len(),
        2
    );
    Ok(())
}

/// A date rule reads a stored instant as the day of the workspace, not as
/// the UTC prefix it happens to carry. 01:00 on the 15th in Istanbul is
/// 22:00 UTC on the 14th, so it is due on the 15th and not a day early.
#[tokio::test]
async fn a_date_rule_reads_a_stored_instant_in_the_workspace_day() -> Result<()> {
    let (db, ctx) = workspace_in(Some("Europe/Istanbul")).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    ctx.handle()
        .conn()
        .query("DEFINE TABLE IF NOT EXISTS dated SCHEMALESS;")
        .await?
        .check()?;
    registry
        .call(
            &ctx,
            "dated.plan",
            serde_json::json!({ "id": "early", "at": "2026-10-15T01:00" }),
        )
        .await?;
    automation::save(
        &registry,
        &ctx,
        &ada,
        Put {
            name: "On the fifteenth".into(),
            model: "dated".into(),
            when: "date".into(),
            field: Some("due_on".into()),
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("day")],
        },
    )
    .await?;
    // 20:00 UTC is 23:00 on the 14th in Istanbul: the UTC prefix says the
    // 14th, but the workspace is still on the 14th, so nothing is due.
    db.set_clock(Clock::fixed("2026-10-14T20:00:00Z").expect("still the fourteenth"));
    let early = automation::due(&registry, &ctx).await?;
    assert_eq!(early["unchanged"], true, "{early}");
    assert_ne!(
        rows(&ctx, "SELECT note FROM dated").await?[0]["note"],
        "day",
        "a rule must not run on the UTC day before the day of the workspace"
    );
    // 22:30 UTC is 01:30 on the 15th in Istanbul.
    db.set_clock(Clock::fixed("2026-10-14T22:30:00Z").expect("the fifteenth here"));
    let ran = automation::due(&registry, &ctx).await?;
    assert!(ran["ran"].as_i64().unwrap_or(0) >= 1, "{ran}");
    assert_eq!(
        rows(&ctx, "SELECT note FROM dated").await?[0]["note"],
        "day"
    );
    Ok(())
}

/// The rules list is a page: one row, and a cursor for the next.
#[tokio::test]
async fn the_rules_list_is_a_page() -> Result<()> {
    let (db, _ctx) = workspace().await?;
    let manager = signed(&db, "maya@example.com", Role::Manager).await?;
    let registry = registry()?;
    for name in ["Alpha", "Beta"] {
        registry
            .call(
                &manager,
                "automation.put",
                serde_json::to_value(Put {
                    name: name.into(),
                    model: "activity".into(),
                    when: "created".into(),
                    field: None,
                    to_value: None,
                    filter_field: Some("summary".into()),
                    filter_equals: Some(name.into()),
                    every_seconds: None,
                    at_hour: None,
                    actions: vec![mail_action("Hi", "There")],
                })
                .expect("the rule"),
            )
            .await?;
    }
    let page = registry
        .call(
            &manager,
            "automation.rules",
            serde_json::json!({ "limit": 1 }),
        )
        .await?;
    assert_eq!(page["rows"].as_array().map(Vec::len), Some(1), "{page}");
    assert!(page["nextCursor"].is_string(), "{page}");
    Ok(())
}

/// Two actions that are both valid are both kept.
#[tokio::test]
async fn a_rule_keeps_both_of_its_actions() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    automation::save(
        &registry()?,
        &ctx,
        &ada,
        Put {
            name: "Both".into(),
            model: "activity".into(),
            when: "created".into(),
            field: None,
            to_value: None,
            filter_field: None,
            filter_equals: None,
            every_seconds: None,
            at_hour: None,
            actions: vec![write_note("a"), mail_action("Hi", "There")],
        },
    )
    .await?;
    let actions = rows(&ctx, "SELECT kind FROM automation_action ORDER BY position").await?;
    assert_eq!(actions.len(), 2, "{actions:?}");
    assert_eq!(actions[0]["kind"], "write");
    assert_eq!(actions[1]["kind"], "mail");
    Ok(())
}

/// A rule can be turned off, and removed, only at the version last read.
/// Off, it does not run. Removed, its actions go and its runs stay.
#[tokio::test]
async fn a_rule_can_be_turned_off_and_removed_at_its_version() -> Result<()> {
    let (db, ctx) = workspace().await?;
    let manager = signed(&db, "maya@example.com", Role::Manager).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    let saved = registry
        .call(
            &manager,
            "automation.put",
            serde_json::to_value(Put {
                name: "Quiet".into(),
                model: "activity".into(),
                when: "created".into(),
                field: None,
                to_value: None,
                filter_field: Some("summary".into()),
                filter_equals: Some("Quiet".into()),
                every_seconds: None,
                at_hour: None,
                actions: vec![mail_action("Hi", "There")],
            })
            .expect("the rule"),
        )
        .await?;
    let id = saved["id"].as_str().expect("an id");
    registry
        .call(
            &manager,
            "automation.set",
            serde_json::json!({ "id": id, "version": 1, "enabled": false }),
        )
        .await?;
    schedule(&registry, &ctx, &ada, "Quiet", "2026-10-20", None).await?;
    assert!(
        rows(&ctx, "SELECT id FROM mail WHERE kind = 'automation'")
            .await?
            .is_empty(),
        "a rule that is off does not send"
    );
    let stale = registry
        .call(
            &manager,
            "automation.set",
            serde_json::json!({ "id": id, "version": 1, "enabled": true }),
        )
        .await
        .expect_err("the version moved");
    assert_eq!(stale.code, "automation.stale");
    registry
        .call(
            &manager,
            "automation.remove",
            serde_json::json!({ "id": id, "version": 2 }),
        )
        .await?;
    assert!(
        rows(&ctx, "SELECT id FROM automation_rule")
            .await?
            .is_empty()
    );
    assert!(
        rows(&ctx, "SELECT id FROM automation_action")
            .await?
            .is_empty()
    );
    Ok(())
}

/// A run claimed and left `started` is refused by the next pass once it is
/// older than a quarter of an hour. A fresh one is left to finish.
#[tokio::test]
async fn a_started_run_that_was_left_is_refused() -> Result<()> {
    let (_db, ctx) = workspace().await?;
    ctx.handle()
        .conn()
        .query(
            "CREATE automation_run SET
                 rule = type::record('automation_rule', 'none'),
                 event_key = 'old', model = 'activity', record_id = 'one',
                 outcome = 'started', at = <datetime>'2026-10-14T00:00:00Z';
             CREATE automation_run SET
                 rule = type::record('automation_rule', 'none'),
                 event_key = 'new', model = 'activity', record_id = 'two',
                 outcome = 'started', at = <datetime>'2026-10-14T05:00:00Z';",
        )
        .await?
        .check()?;
    automation::due(&registry()?, &ctx).await?;
    let runs = rows(
        &ctx,
        "SELECT event_key, outcome, detail FROM automation_run ORDER BY event_key",
    )
    .await?;
    let old = runs
        .iter()
        .find(|row| row["event_key"] == "old")
        .expect("old");
    let fresh = runs
        .iter()
        .find(|row| row["event_key"] == "new")
        .expect("new");
    assert_eq!(old["outcome"], "refused", "{runs:?}");
    assert_eq!(old["detail"], "automation.interrupted", "{runs:?}");
    assert_eq!(fresh["outcome"], "started", "{runs:?}");
    Ok(())
}

async fn summaries(ctx: &Ctx) -> Result<Vec<String>> {
    Ok(rows(ctx, "SELECT summary FROM activity")
        .await?
        .into_iter()
        .filter_map(|row| row["summary"].as_str().map(str::to_string))
        .collect())
}

/// **A rule whose write waits says so** (review of 2026-12-26, 07:35): with
/// the write behind an approval, the rule's run has asked and changed nothing.
/// The person's own write that set the rule off is made all the same.
#[tokio::test]
async fn a_rule_whose_write_asks_for_an_approval_says_that_it_waits() -> Result<()> {
    let (db, ctx) = workspace().await?;
    let manager = signed(&db, "maya@example.com", Role::Manager).await?;
    person(&ctx, "second@example.com", Role::Manager).await?;
    let ada = person(&ctx, "ada@example.com", Role::Operator).await?;
    let registry = registry()?;
    registry
        .call(
            &manager,
            "automation.put",
            serde_json::to_value(Put {
                name: "Gated note".into(),
                model: "activity".into(),
                when: "created".into(),
                field: None,
                to_value: None,
                filter_field: None,
                filter_equals: None,
                every_seconds: None,
                at_hour: None,
                actions: vec![write_note("by the rule")],
            })
            .expect("the rule"),
        )
        .await?;
    ctx.handle()
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'action:activities.set_note',
                 from_amount = 0dec, steps = ['manager']",
        )
        .await?
        .check()?;
    let made = registry
        .dispatch(
            &ctx,
            "activities.schedule",
            serde_json::json!({
                "type": "todo", "summary": "Hello", "dueOn": "2026-10-20", "assignee": ada,
            }),
        )
        .await?;
    assert_eq!(made.approval, None, "the person's own write is made");
    let id = made.answer["id"].as_str().expect("an id");
    assert_eq!(activities::get(&ctx, id).await?.note, None);
    let ran = rows(&ctx, "SELECT outcome, detail FROM automation_run").await?;
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert_eq!(ran[0]["detail"], "approvals.write_waiting", "{ran:?}");
    let audit = rows(
        &ctx,
        "SELECT VALUE after.outcome FROM audit WHERE action = 'automation.run'",
    )
    .await?;
    assert_eq!(audit, vec![serde_json::json!("waiting")]);
    Ok(())
}

#[tokio::test]
async fn both_authors_stand_behind_a_rule_on_a_child_activity() -> Result<()> {
    let (db, ctx) = workspace().await?;
    let first = signed(&db, "first@example.com", Role::Manager).await?;
    let second = signed(&db, "second@example.com", Role::Manager).await?;
    let registry = registry()?;
    for (author, summary, actions) in [
        (
            &first,
            "parent",
            serde_json::json!([
                {"kind":"activity","activitySummary":"child"}
            ]),
        ),
        (
            &second,
            "child",
            serde_json::json!([
                {"kind":"write","field":"note","value":"done"},
                {"kind":"activity","activitySummary":"parent"}
            ]),
        ),
    ] {
        registry
            .call(
                author,
                "automation.put",
                serde_json::json!({
                    "name":summary, "model":"activity", "when":"created",
                    "filterField":"summary", "filterEquals":summary, "actions":actions
                }),
            )
            .await?;
    }
    schedule(&registry, &ctx, first.actor(), "parent", "2026-10-20", None).await?;
    // The second rule creates a parent again. The first must stop there.
    assert_eq!(summaries(&ctx).await?.len(), 3);
    assert_eq!(rows(&ctx, "SELECT id FROM automation_run").await?.len(), 2);
    let writes = rows(
        &ctx,
        "SELECT actor, asked_by FROM audit WHERE action = 'activities.set_note'",
    )
    .await?;
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["actor"], second.actor());
    assert_eq!(writes[0]["asked_by"], serde_json::json!([first.actor()]));
    Ok(())
}
