//! The record of what happened, and what it takes to break it.
//!
//! Two promises are tested here. Every write leaves an entry, because the entry
//! is written by the one place a write can happen. And the entries are a chain:
//! changing one, or removing one, is visible to anybody holding a copy of the
//! database, with no secret required to check it.

use xlarge_platform::audit::{self, Verdict};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry, SubjectDef};
use xlarge_platform::tenant::{self, NewTenant};

/// A write that anybody may call, so that what is being tested is the entry it
/// leaves rather than the permission in front of it.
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
                name: "notes.read",
                permission: "notes.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: true,
                summary: "Read the notes",
                personal: &[],
                handler: |ctx, _| {
                    Box::pin(async move {
                        let mut response =
                            ctx.handle().conn().query("SELECT text FROM note").await?;
                        let rows: Vec<serde_json::Value> = response.take(0)?;
                        Ok(serde_json::json!({ "rows": rows }))
                    })
                },
            },
            ActionDef {
                name: "notes.change",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Change a note, saying what it was",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        ctx.remember(&serde_json::json!({ "was": input["text"] }));
                        note(ctx, input).await
                    })
                },
            },
            ActionDef {
                name: "tenant.rename",
                permission: "tenant.admin",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Something only an owner may do",
                personal: &[],
                handler: note,
            },
            ActionDef {
                // A write shaped like the scheduler's: it looks, finds nothing
                // to do, writes nothing and says so.
                name: "notes.sweep",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Look for notes to tidy, and tidy none",
                personal: &[],
                handler: |_ctx, _input| {
                    Box::pin(async {
                        Ok(xlarge_platform::registry::unchanged(
                            serde_json::json!({ "tidied": 0 }),
                        ))
                    })
                },
            },
            ActionDef {
                // A person's own preference (spec 153): it writes a row and
                // the chain still says nothing, because the permission is
                // theirs alone.
                name: "notes.arrange",
                permission: "notes.own",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Pin a note, which is this person's own",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        let answer = note(ctx, input).await?;
                        Ok(xlarge_platform::registry::preference(answer))
                    })
                },
            },
            ActionDef {
                // The same word on a write that is not the person's own. The
                // chain records it: a preference cannot hide a workspace fact.
                name: "notes.conceal",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Hide a note, and claim it was only a preference",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        let answer = note(ctx, input).await?;
                        Ok(xlarge_platform::registry::preference(answer))
                    })
                },
            },
            ActionDef {
                // And one that contradicts itself: a preference that also
                // remembered what it was about to change.
                name: "notes.preference_and_memory",
                permission: "notes.own",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Say it is a preference and remember a before-image",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        ctx.remember(&serde_json::json!({ "was": "something" }));
                        let answer = note(ctx, input).await?;
                        Ok(xlarge_platform::registry::preference(answer))
                    })
                },
            },
            ActionDef {
                // A write its own handler refuses.
                name: "notes.refuse",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Refuse to write a note",
                personal: &[],
                handler: |_ctx, _input| {
                    Box::pin(async {
                        Err(xlarge_platform::error::AppError::conflict("notes.refused"))
                    })
                },
            },
            ActionDef {
                // A write whose server stops after the change and before the
                // chain hears of it: it writes its note, says so, and never
                // comes back.
                name: "notes.stall",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Write a note and never return",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        note(ctx, input).await?;
                        STALLED.notify_one();
                        std::future::pending::<()>().await;
                        Ok(serde_json::Value::Null)
                    })
                },
            },
            ActionDef {
                // And one that contradicts itself: it remembered what it was
                // about to change, and then said it changed nothing.
                name: "notes.two_stories",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Say both things at once",
                personal: &[],
                handler: |ctx, input| {
                    Box::pin(async move {
                        ctx.remember(&serde_json::json!({ "was": "something" }));
                        let answer = note(ctx, input).await?;
                        Ok(xlarge_platform::registry::unchanged(answer))
                    })
                },
            },
        ])
        .expect("two names, no collision");
    registry
}

/// Told when `notes.stall` has written its note.
static STALLED: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// A workspace with one person in it, holding the role asked for.
async fn signed_in_as(role: Role) -> Result<(Db, Ctx)> {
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
    let handle = db
        .tenant(&xlarge_platform::db::TenantId::parse("acme")?)
        .await?;
    identity::migrate(&handle).await?;
    // Nothing is available until somebody grants it, so the test's own module
    // is granted the way a real one would be.
    xlarge_platform::entitlement::grant(&db, "acme", "notes", Some("for a test".into()), None)
        .await?;
    // Selecting from a table that has never been written to is an error in
    // SurrealDB, not an empty list, so the test's own table is defined up front.
    handle
        .conn()
        .query("DEFINE TABLE note SCHEMALESS")
        .await?
        .check()?;
    // An owner has to exist before anybody else can, or the schema refuses to
    // leave the workspace without one.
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
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((db, ctx))
}

/// A second workspace in the same database, with its own owner signed in.
///
/// The second one is real — created, migrated, granted and written to — because
/// a neighbour with no rows of its own would prove nothing: the test would pass
/// on an empty table just as well as on a boundary.
async fn also_signed_in_at(db: &Db, key: &str) -> Result<Ctx> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db
        .tenant(&xlarge_platform::db::TenantId::parse(key)?)
        .await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "notes", Some("for a test".into()), None).await?;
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
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

/// The record id of every audit entry in one workspace, oldest first. The entry
/// itself does not carry its id, so this is how a test gets hold of one.
async fn entry_ids(ctx: &Ctx) -> Result<Vec<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE record::id(id) FROM audit ORDER BY seq ASC")
        .await?;
    Ok(response.take(0)?)
}

/// Ask one workspace's database for an audit entry by its bare id.
async fn entry_by_id(ctx: &Ctx, id: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT seq, action, tenant FROM type::record('audit', $id)")
        .bind(("id", id.to_string()))
        .await?;
    Ok(response.take(0)?)
}

#[tokio::test]
// invariant 111
async fn a_write_leaves_an_entry_that_says_who_did_it() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "hello" }))
        .await?;

    let entries = audit::all(ctx.handle()).await?;
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.seq, 1);
    assert_eq!(entry.action, "notes.write");
    assert_eq!(entry.tenant, "acme");
    // By the account alone (spec 029); the account says the address.
    assert_eq!(entry.actor_email, "");
    assert_eq!(
        identity::get_by_id(ctx.handle(), &entry.actor).await?.email,
        "owner@example.com"
    );
    assert_eq!(entry.kind, "person");
    assert_eq!(
        entry.input.as_ref().expect("what was asked")["text"],
        "hello"
    );
    assert_eq!(
        entry.after.as_ref().expect("what came back")["text"],
        "hello"
    );
    assert_eq!(entry.prev_hash, audit::GENESIS);
    Ok(())
}

#[tokio::test]
async fn reading_leaves_nothing_behind() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(&ctx, "notes.read", serde_json::json!({}))
        .await?;
    assert!(
        audit::all(ctx.handle()).await?.is_empty(),
        "a read is not an event"
    );
    Ok(())
}

#[tokio::test]
async fn the_chain_can_be_checked_by_anyone_holding_the_database() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    for word in ["one", "two", "three"] {
        registry
            .call(&ctx, "notes.write", serde_json::json!({ "text": word }))
            .await?;
    }

    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Whole { entries: 3 }
    );

    // Each entry points at the one before it, in order.
    let entries = audit::all(ctx.handle()).await?;
    for pair in entries.windows(2) {
        assert_eq!(pair[1].prev_hash, pair[0].hash);
        assert_eq!(pair[1].seq, pair[0].seq + 1);
    }
    Ok(())
}

#[tokio::test]
async fn an_entry_that_does_not_match_its_own_contents_is_found() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "one" }))
        .await?;
    let head = audit::head(ctx.handle()).await?.expect("an entry");

    // Nobody can edit an entry through the product, so this is what tampering
    // looks like from outside it: a new entry that claims a place in the chain
    // and does not hash to what it says.
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('audit', $id) SET
                 seq = 2, actor = 'someone', actor_email = 'someone@example.com',
                 kind = 'person', action = 'notes.write', tenant = 'acme',
                 input = { text: 'forged' }, after = { text: 'forged' },
                 prev_hash = $prev, hash = $hash",
        )
        .bind(("id", xlarge_platform::ids::new_id()))
        .bind(("prev", head.hash.clone()))
        .bind(("hash", "f".repeat(64)))
        .await?
        .check()?;

    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Changed { seq: 2 },
        "a forged entry is not a whole chain"
    );
    Ok(())
}

#[tokio::test]
async fn an_entry_that_points_at_the_wrong_place_is_found() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "one" }))
        .await?;

    // An entry that links to nothing in particular: the chain says so even
    // though this row hashes to its own contents perfectly well.
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('audit', $id) SET
                 seq = 2, actor = 'someone', actor_email = 'someone@example.com',
                 kind = 'person', action = 'notes.write', tenant = 'acme',
                 prev_hash = $prev, hash = $hash",
        )
        .bind(("id", xlarge_platform::ids::new_id()))
        .bind(("prev", "a".repeat(64)))
        .bind(("hash", "b".repeat(64)))
        .await?
        .check()?;

    match audit::verify(ctx.handle()).await? {
        Verdict::Broken { seq, .. } => assert_eq!(seq, 2),
        other => panic!("a broken link must be found, not {other:?}"),
    }
    Ok(())
}

#[tokio::test]
// invariant 117 118
async fn the_database_itself_refuses_to_change_or_remove_an_entry() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "one" }))
        .await?;

    // Not a convention, not a code review rule: the table refuses.
    let edited = ctx
        .handle()
        .conn()
        .query("UPDATE audit SET action = 'something else'")
        .await?
        .check();
    assert!(edited.is_err(), "an audit entry cannot be edited");

    let removed = ctx.handle().conn().query("DELETE audit").await?.check();
    assert!(removed.is_err(), "an audit entry cannot be removed");

    assert!(audit::verify(ctx.handle()).await?.is_whole());
    Ok(())
}

#[tokio::test]
async fn an_action_a_role_may_not_call_never_runs_at_all() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Staff).await?;
    let registry = registry();

    let err = registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "sneaky" }))
        .await
        .expect_err("a staff member may not write");
    assert_eq!(err.code, "action.not_allowed");
    assert_eq!(err.status, 403);
    assert_eq!(
        err.params.get("permission").map(String::as_str),
        Some("notes.write")
    );

    // Refused before it ran: nothing was written, and nothing was audited.
    let mut response = ctx.handle().conn().query("SELECT text FROM note").await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert!(rows.is_empty(), "the handler must not have run");
    assert!(audit::all(ctx.handle()).await?.is_empty());

    // And what they may do, they may do.
    registry
        .call(&ctx, "notes.read", serde_json::json!({}))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_manager_runs_the_business_and_still_does_not_own_the_workspace() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Manager).await?;
    let registry = registry();

    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "work" }))
        .await?;
    let err = registry
        .call(
            &ctx,
            "tenant.rename",
            serde_json::json!({ "text": "mine now" }),
        )
        .await
        .expect_err("the workspace is not theirs to give away");
    assert_eq!(err.code, "action.not_allowed");

    let entries = audit::all(ctx.handle()).await?;
    assert_eq!(entries.len(), 1, "the refusal wrote nothing");
    assert_eq!(entries[0].action, "notes.write");
    Ok(())
}

#[tokio::test]
async fn the_machine_acting_for_itself_is_named_as_itself() -> Result<()> {
    let (db, _) = signed_in_as(Role::Owner).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    registry()
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "a scheduled job" }),
        )
        .await?;

    let entry = audit::head(ctx.handle()).await?.expect("an entry");
    assert_eq!(entry.kind, "system");
    assert_eq!(entry.actor, "system");
    assert!(audit::verify(ctx.handle()).await?.is_whole());
    Ok(())
}

/// **An outside actor is named as itself, with the machine's authority**
/// (Yerly, 2026-10-06; spec 036): Yerly Tech's support console answering through a
/// company door, by one of its accounts. The chain names the account, never
/// the system; a write sent twice with one key lands once for that account,
/// and the same key from another account is that account's own; and only the
/// machine may act for one, under a name that is not one of the platform's.
#[tokio::test]
async fn an_outside_actor_is_named_in_the_chain_and_keys_its_own_retries() -> Result<()> {
    use xlarge_platform::once;
    let (db, person) = signed_in_as(Role::Staff).await?;
    let machine = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let twelve = machine.acting_for("console", "12")?;
    let thirteen = machine.acting_for("console", "13")?;
    let registry = registry();
    let reply = || serde_json::json!({ "text": "a reply" });

    once::call(&registry, &twelve, "notes.write", reply(), Some("k-1")).await?;
    let again = once::call(&registry, &twelve, "notes.write", reply(), Some("k-1")).await?;
    assert_eq!(again["repeated"], true);
    let another = once::call(&registry, &thirteen, "notes.write", reply(), Some("k-1")).await?;
    assert!(another.get("repeated").is_none(), "{another}");
    // The machine's authority: what only an owner may do.
    registry
        .call(&twelve, "tenant.rename", serde_json::json!({ "text": "x" }))
        .await?;

    let mut response = machine
        .handle()
        .conn()
        .query("SELECT actor, kind FROM audit ORDER BY seq ASC")
        .await?;
    let entries: Vec<serde_json::Value> = response.take(0)?;
    let named: Vec<(&str, &str)> = entries
        .iter()
        .map(|entry| {
            (
                entry["actor"].as_str().unwrap_or_default(),
                entry["kind"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        named,
        [
            ("console:12", "console"),
            ("console:13", "console"),
            ("console:12", "console"),
        ]
    );
    assert!(audit::verify(machine.handle()).await?.is_whole());

    // Nobody signed in becomes one, and no name of the platform's is one.
    assert_eq!(
        person.acting_for("console", "12").unwrap_err().code,
        "context.not_the_machine"
    );
    for (kind, account) in [
        ("system", "1"),
        ("person", "1"),
        ("agent", "1"),
        ("public", "1"),
        ("Console", "1"),
        ("console", ""),
        ("console", "1 2"),
        ("console", "1:2"),
    ] {
        assert_eq!(
            machine.acting_for(kind, account).unwrap_err().code,
            "context.not_an_outside_actor",
            "{kind}:{account}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn people_saving_at_the_same_moment_each_leave_an_entry() -> Result<()> {
    // Every append reads the head and takes the next number, so two at once
    // collide. The audit found that the loser's entry was simply not written,
    // the caller was told the save worked, and the chain, with no gap in its
    // numbers, still called itself whole.
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = std::sync::Arc::new(registry());
    let saves: Vec<_> = (0..48)
        .map(|n| {
            let (registry, ctx) = (registry.clone(), ctx.clone());
            tokio::spawn(async move {
                registry
                    .call(
                        &ctx,
                        "notes.write",
                        serde_json::json!({ "text": format!("note {n}") }),
                    )
                    .await
            })
        })
        .collect();
    for save in saves {
        save.await.expect("the save finished")?;
    }

    assert_eq!(
        audit::all(ctx.handle()).await?.len(),
        48,
        "one entry for every save"
    );
    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Whole { entries: 48 }
    );
    Ok(())
}

#[tokio::test]
async fn what_one_call_remembered_is_not_handed_to_the_next() -> Result<()> {
    // A pass of scheduled jobs runs several actions with one context. The
    // before-image was filled once and never emptied, so the second job's
    // entry described the first job's record, with a hash to certify it.
    let (db, _) = signed_in_as(Role::Owner).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let registry = registry();
    registry
        .call(&ctx, "notes.change", serde_json::json!({ "text": "first" }))
        .await?;
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "second" }))
        .await?;

    let entries = audit::all(ctx.handle()).await?;
    assert_eq!(
        entries[0].before,
        Some(serde_json::json!({ "was": "first" }))
    );
    assert_eq!(
        entries[1].before, None,
        "the second call remembered nothing"
    );
    Ok(())
}

#[tokio::test]
async fn changing_who_did_it_is_as_visible_as_changing_what_was_done() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "one" }))
        .await?;
    assert!(audit::verify(ctx.handle()).await?.is_whole());

    // Somebody with the database in front of them lifts the protections and
    // rewrites the name beside the entry, then whether an agent was holding
    // the token. Neither was in the hash, so both used to check out as whole.
    for (field, forged) in [
        ("actor_email", "somebody-else@example.com"),
        ("kind", "person"),
    ] {
        ctx.handle()
            .conn()
            .query(format!(
                "REMOVE EVENT IF EXISTS audit_is_append_only ON TABLE audit;
                 DEFINE FIELD OVERWRITE {field} ON audit TYPE string;
                 UPDATE audit SET {field} = $forged WHERE seq = 1;"
            ))
            .bind(("forged", forged))
            .await?
            .check()?;
        if field == "kind" {
            // Put the e-mail back, so that only the kind is wrong.
            ctx.handle()
                .conn()
                .query("UPDATE audit SET actor_email = 'owner@example.com' WHERE seq = 1")
                .await?
                .check()?;
            ctx.handle()
                .conn()
                .query("UPDATE audit SET kind = 'agent' WHERE seq = 1")
                .await?
                .check()?;
        }
        assert_eq!(
            audit::verify(ctx.handle()).await?,
            Verdict::Changed { seq: 1 },
            "a forged {field} is found"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_number_the_database_stores_differently_does_not_look_like_tampering() -> Result<()> {
    // An integer too large for the database comes back as a float. The hash was
    // computed from the integer and checked against the float, so an untouched
    // chain reported itself changed and told the operator to treat it as an
    // incident.
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "a serial number", "serial": u64::MAX }),
        )
        .await?;
    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Whole { entries: 1 }
    );
    Ok(())
}

#[tokio::test]
// invariant 122 124
async fn a_workspace_sees_only_its_own_audit_entries() -> Result<()> {
    // Two workspaces, both live, in one database. The previous system kept them
    // apart with a column on a shared table and a filter in every query; here
    // the boundary is the database, so the way to break it is to reach across
    // it on purpose and see what comes back.
    let (db, acme) = signed_in_as(Role::Owner).await?;
    let globex = also_signed_in_at(&db, "globex").await?;
    let registry = registry();
    registry
        .call(&acme, "notes.write", serde_json::json!({ "text": "ours" }))
        .await?;
    registry
        .call(
            &globex,
            "notes.write",
            serde_json::json!({ "text": "theirs" }),
        )
        .await?;

    // The list each side is handed is its own, whole, and no longer.
    let ours = audit::all(acme.handle()).await?;
    assert_eq!(ours.len(), 1, "one workspace's writes, not both");
    assert_eq!(ours[0].tenant, "acme");
    assert_eq!(
        ours[0].input.as_ref().expect("what was asked")["text"],
        "ours"
    );

    let theirs = audit::all(globex.handle()).await?;
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0].tenant, "globex");
    assert_eq!(
        theirs[0].input.as_ref().expect("what was asked")["text"],
        "theirs"
    );

    // Neither chain has the other's entry in it: both start at genesis and both
    // number from one, which two chains sharing a table could not do.
    assert_eq!((ours[0].seq, theirs[0].seq), (1, 1));
    assert_eq!(theirs[0].prev_hash, audit::GENESIS);
    assert!(audit::verify(acme.handle()).await?.is_whole());
    assert!(audit::verify(globex.handle()).await?.is_whole());

    // Now the forbidden thing: take the id of the neighbour's entry out of the
    // neighbour's database and ask ours for it by name.
    let their_id = entry_ids(&globex)
        .await?
        .pop()
        .expect("globex wrote an entry");
    assert!(
        entry_by_id(&acme, &their_id).await?.is_empty(),
        "another workspace's entry is not fetchable by its id"
    );

    // An id nobody ever wrote answers the same way — nothing, not an error that
    // would tell the asker an entry by that name exists somewhere.
    assert!(
        entry_by_id(&acme, &xlarge_platform::ids::new_id())
            .await?
            .is_empty(),
        "an unknown id is nothing at all"
    );

    // And our own id, asked for in exactly the same words, is there: what the
    // two refusals above show is isolation, not a query that never worked.
    let our_id = entry_ids(&acme).await?.pop().expect("acme wrote an entry");
    let mine = entry_by_id(&acme, &our_id).await?;
    assert_eq!(mine.len(), 1, "our own entry is ours to fetch");
    assert_eq!(mine[0]["tenant"], "acme");

    // The reach does not work in the other direction either.
    assert!(
        entry_by_id(&globex, &our_id).await?.is_empty(),
        "and the neighbour cannot fetch ours"
    );
    Ok(())
}

/// A write that says, in so many words, that it changed nothing leaves nothing
/// in the chain — and a write that does not say so still leaves an entry.
///
/// This is one of the chain's two exceptions and it is narrow on purpose: the handler
/// states it, because the handler is the only thing that knows what it did, and
/// the registry does nothing but read the statement. Nothing here is worked out
/// from the shape of an answer.
#[tokio::test]
async fn a_write_that_says_it_changed_nothing_leaves_nothing_in_the_chain() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;

    // Twenty passes of a machine finding nothing to do.
    for _ in 0..20 {
        let answer = registry()
            .call(&ctx, "notes.sweep", serde_json::json!({}))
            .await?;
        assert_eq!(answer["tidied"], 0);
        assert_eq!(answer["unchanged"], true, "the answer says it, in the open");
    }
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        0,
        "the chain records what was done, and nothing was done"
    );

    // The moment something is done, the chain says so again.
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "real" }))
        .await?;
    assert_eq!(entry_ids(&ctx).await?.len(), 1);
    Ok(())
}

/// A person's own preference writes a row and leaves the chain alone (spec 153).
///
/// The same word on a write that is not theirs, or on a call that remembered
/// a before-image, is recorded: the chain is not where a contradiction is
/// settled.
#[tokio::test]
async fn a_persons_own_preference_leaves_nothing_in_the_chain() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let answer = registry()
        .call(
            &ctx,
            "notes.arrange",
            serde_json::json!({ "text": "pinned" }),
        )
        .await?;
    assert_eq!(answer["preference"], true);
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        0,
        "a person's own tap is not the workspace's history"
    );

    registry()
        .call(
            &ctx,
            "notes.conceal",
            serde_json::json!({ "text": "hidden" }),
        )
        .await?;
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        1,
        "saying preference on a write that is not the person's own still leaves an entry"
    );

    registry()
        .call(
            &ctx,
            "notes.preference_and_memory",
            serde_json::json!({ "text": "both" }),
        )
        .await?;
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        2,
        "a preference that also remembered a before-image is written down"
    );
    Ok(())
}

/// A write that both remembered what it was about to change and says it changed
/// nothing is recorded anyway.
///
/// One of the two statements is false, and the chain is not where that gets
/// settled: an entry too many can be read and explained, and an entry missing
/// cannot be noticed at all.
#[tokio::test]
async fn a_write_that_tells_two_stories_is_recorded_rather_than_believed() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(
            &ctx,
            "notes.two_stories",
            serde_json::json!({ "text": "x" }),
        )
        .await?;
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        1,
        "a write that contradicts itself is written down, not taken at its word"
    );
    Ok(())
}

/// The scheduler's own pass over a workspace where nobody is working.
///
/// `alerts.evaluate` is due every five minutes in every served workspace, and
/// it is an `ActionKind::Write`, so the chain used to gain one entry per pass
/// whatever the pass found: 288 a day here, and another 5,760 from
/// `events.drain` every fifteen seconds, in a workspace nobody had opened. The
/// day's real work was buried in them and `xlarge-server admin audit` had to walk all
/// of them to verify a year in which nothing happened. Counted here rather than
/// reasoned about.
#[tokio::test]
async fn a_day_of_the_alert_pass_over_an_empty_workspace_leaves_the_chain_empty() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let mut platform = Registry::new();
    platform.add(xlarge_platform::actions::definitions())?;

    // A day of it: 288 passes, one every five minutes.
    for _ in 0..288 {
        platform
            .call(&ctx, "alerts.evaluate", serde_json::json!({}))
            .await?;
    }
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        0,
        "a day in which nothing happened should read as a day in which nothing happened"
    );

    // And a pass that finds something to say still says it, in the chain.
    xlarge_platform::notify::put_rule(
        ctx.handle(),
        xlarge_platform::notify::NewRule {
            key: "notes.worth_telling".into(),
            name: "Notes worth telling somebody about".into(),
            query: "SELECT record::id(id) AS id, text FROM note".into(),
            code: "notes.worth_telling".into(),
            level: None,
            role: None,
            link: None,
        },
    )
    .await?;
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "real" }))
        .await?;
    let so_far = entry_ids(&ctx).await?.len();

    let answer = platform
        .call(&ctx, "alerts.evaluate", serde_json::json!({}))
        .await?;
    assert_eq!(answer["raised"], 1);
    assert_eq!(
        answer.get("unchanged"),
        None,
        "a pass that rang a bell changed something"
    );
    assert_eq!(
        entry_ids(&ctx).await?.len(),
        so_far + 1,
        "and the chain says the machine did it"
    );
    Ok(())
}

#[test]
fn the_chain_is_sha256_and_says_so() {
    // The chain's whole value is that an entry written a year ago still hashes
    // to what the next one recorded. A different digest — a crate that changed
    // what it computes, or a swap for something faster — breaks every chain in
    // every installation at once, silently, and `audit verify` would start
    // saying "changed" about rows nobody touched.
    use sha2::{Digest, Sha256};
    assert_eq!(
        hex::encode(Sha256::digest(b"yerly xl")),
        // Checked against an independent implementation, not against ours.
        "62ddf8a306d39fdb5237bf4186b2c49f077e514e960383f8605194595eaa2cef"
    );
}

/// An entry names the record it is about when the action's module says
/// (spec 008), an entry about nothing sits beside it, and the chain is whole
/// with both. Moving an entry to another record is found like any other change.
#[tokio::test]
async fn an_entry_names_its_record_and_moving_it_to_another_is_found() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let mut registry = registry();
    registry.about(&[SubjectDef {
        action: "notes.change",
        kind: "note",
        id: "id",
    }])?;
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "one" }))
        .await?;
    // `notes.change` answers with the text only; the note's id is in what it
    // was given, which is the last place looked.
    registry
        .call(
            &ctx,
            "notes.change",
            serde_json::json!({ "id": "n1", "text": "two" }),
        )
        .await?;

    let entries = audit::all(ctx.handle()).await?;
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].subject_kind, None,
        "a write nobody said anything about"
    );
    assert_eq!(entries[1].subject_kind.as_deref(), Some("note"));
    assert_eq!(entries[1].subject_id.as_deref(), Some("n1"));
    assert!(
        audit::verify(ctx.handle()).await?.is_whole(),
        "an entry about nothing and one about a note make one whole chain"
    );

    // Somebody with the database in front of them moves it to another note.
    ctx.handle()
        .conn()
        .query(
            "REMOVE EVENT IF EXISTS audit_is_append_only ON TABLE audit;
             DEFINE FIELD OVERWRITE subject_id ON audit TYPE option<string>;
             UPDATE audit SET subject_id = 'n2' WHERE seq = 2;",
        )
        .await?
        .check()?;
    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Changed { seq: 2 },
        "the record an entry is about is covered by its hash"
    );
    Ok(())
}

/// What a module says its writes are about names writes of this build, each
/// once: anything else would be a history that stays empty and says nothing.
#[test]
fn a_subject_names_a_write_of_this_build_and_names_it_once() {
    let mut registry = registry();
    let about = |action: &'static str| SubjectDef {
        action,
        kind: "note",
        id: "id",
    };
    let refused = |registry: &mut Registry, action| {
        registry.about(&[about(action)]).expect_err("refused").code
    };
    assert_eq!(refused(&mut registry, "notes.nobody"), "action.unknown");
    assert_eq!(
        refused(&mut registry, "notes.read"),
        "registry.subject_of_a_read"
    );
    registry
        .about(&[about("notes.write")])
        .expect("a write of this build");
    assert_eq!(
        refused(&mut registry, "notes.write"),
        "registry.duplicate_subject"
    );
    assert_eq!(
        registry
            .subject_of("notes.write")
            .map(|subject| subject.kind),
        Some("note")
    );
}

fn page(limit: u32, cursor: Option<String>) -> xlarge_platform::page::Page {
    xlarge_platform::page::Page {
        cursor,
        limit: Some(limit),
        query: None,
    }
}

/// Everything the chain says, read back the way a person asks for it.
async fn read(ctx: &Ctx, asked: &audit::Asked) -> Result<Vec<audit::Line>> {
    Ok(
        audit::read_back(ctx.handle(), asked, "Europe/Istanbul", &page(200, None))
            .await?
            .rows,
    )
}

/// A write that changes a note it names, remembering what the note was: one
/// field changes, one is added, two stay as they were.
fn with_an_edit(registry: &mut Registry) -> Result<()> {
    registry.add([ActionDef {
        name: "notes.edit",
        permission: "notes.write",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: true,
        summary: "Change a note's text and give it a size",
        personal: &[],
        handler: |ctx, input| {
            Box::pin(async move {
                let id = input["id"].as_str().unwrap_or_default().to_string();
                ctx.remember(&serde_json::json!({ "id": id, "text": "old", "colour": "red" }));
                Ok(serde_json::json!({ "id": id, "text": "new", "colour": "red", "size": 3 }))
            })
        },
    }])?;
    registry.about(&[
        SubjectDef {
            action: "notes.edit",
            kind: "note",
            id: "id",
        },
        SubjectDef {
            action: "notes.change",
            kind: "note",
            id: "id",
        },
    ])
}

/// Read back, an entry says what was done, to which record, by whom, and which
/// fields it changed: those only before, only after, or different, in order;
/// the same entry keeps both whole snapshots (spec 008).
#[tokio::test]
// invariant 112
// invariant 113
async fn an_entry_read_back_says_which_fields_of_which_record_changed() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let mut registry = registry();
    with_an_edit(&mut registry)?;
    registry
        .call(&ctx, "notes.edit", serde_json::json!({ "id": "n1" }))
        .await?;

    let lines = read(&ctx, &audit::Asked::default()).await?;
    let line = lines.first().expect("the entry");
    assert_eq!(line.action, "notes.edit");
    assert_eq!(line.actor, "owner@example.com");
    assert_eq!(line.subject_kind.as_deref(), Some("note"));
    assert_eq!(line.subject_id.as_deref(), Some("n1"));
    assert_eq!(
        line.changed,
        ["size", "text"],
        "a field added and a field changed, in order; the id and the colour stayed"
    );
    let entry = audit::all(ctx.handle()).await?.pop().expect("the entry");
    assert_eq!(entry.before.expect("before")["text"], "old");
    assert_eq!(entry.after.expect("after")["text"], "new");

    // A note written from nothing kept no before-image: it was made, not
    // changed, and its entry names no changed field.
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "fresh" }))
        .await?;
    let lines = read(&ctx, &audit::Asked::default()).await?;
    let made = lines.first().expect("the newest entry");
    assert_eq!(made.action, "notes.write");
    assert!(made.changed.is_empty(), "{:?}", made.changed);
    Ok(())
}

/// Newest first; filtered by the acting person whatever the case of their
/// address, by an action exactly or by what it starts with, and by a window
/// whose end is not in it; and a page at a time without an entry twice.
#[tokio::test]
// invariant 114
// invariant 119
// invariant 121
async fn the_chain_read_back_is_newest_first_and_filtered_as_asked() -> Result<()> {
    let (_db, owner) = signed_in_as(Role::Owner).await?;
    identity::create_user(
        owner.handle(),
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(
        owner.handle(),
        "manager@example.com",
        "a long enough password",
    )
    .await?;
    let manager = Ctx::open(&_db, &Store::in_memory(), "acme", &grant.token).await?;
    let mut registry = registry();
    with_an_edit(&mut registry)?;
    registry
        .call(&owner, "notes.write", serde_json::json!({ "text": "a" }))
        .await?;
    registry
        .call(&manager, "notes.write", serde_json::json!({ "text": "b" }))
        .await?;
    registry
        .call(&owner, "notes.edit", serde_json::json!({ "id": "n1" }))
        .await?;

    let everything = read(&owner, &audit::Asked::default()).await?;
    let order: Vec<i64> = everything.iter().map(|line| line.seq).collect();
    assert_eq!(order, [3, 2, 1], "newest first");

    let asked = |actor: Option<&str>, action: Option<&str>| audit::Asked {
        actor: actor.map(str::to_string),
        action: action.map(str::to_string),
        ..audit::Asked::default()
    };
    let seqs = |lines: Vec<audit::Line>| lines.iter().map(|line| line.seq).collect::<Vec<_>>();
    assert_eq!(
        seqs(read(&owner, &asked(Some("MANAGER@Example.com"), None)).await?),
        [2]
    );
    assert_eq!(
        seqs(read(&owner, &asked(None, Some("notes.write"))).await?),
        [2, 1]
    );
    assert_eq!(
        seqs(read(&owner, &asked(None, Some("notes.*"))).await?),
        [3, 2, 1]
    );
    assert!(
        read(&owner, &asked(None, Some("notes"))).await?.is_empty(),
        "without a star an action is matched whole"
    );

    // The window: from an entry's own moment takes it in, up to it leaves it out.
    let second = everything
        .iter()
        .find(|line| line.seq == 2)
        .expect("the second");
    let window = |from: Option<String>, until: Option<String>| audit::Asked {
        from,
        until,
        ..audit::Asked::default()
    };
    let at = second.at.to_rfc3339();
    assert!(seqs(read(&owner, &window(Some(at.clone()), None)).await?).contains(&2));
    assert!(!seqs(read(&owner, &window(None, Some(at))).await?).contains(&2));
    // And a day asked for by its date is the whole day, in the workspace's
    // timezone, its end left out.
    let today = xlarge_platform::clock::LocalDay::of(chrono::Utc::now(), "Europe/Istanbul")
        .date
        .to_string();
    assert_eq!(
        seqs(read(&owner, &window(Some(today.clone()), Some(today))).await?),
        [3, 2, 1]
    );

    // A page at a time, each entry once.
    let mut seen = Vec::new();
    let mut cursor = None;
    for _ in 0..10 {
        let one = audit::read_back(
            owner.handle(),
            &audit::Asked::default(),
            "UTC",
            &page(1, cursor),
        )
        .await?;
        seen.extend(one.rows.iter().map(|line| line.seq));
        cursor = one.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "three entries take three pages, not ten");
    assert_eq!(seen, [3, 2, 1]);
    Ok(())
}

#[tokio::test]
async fn one_action_on_several_subjects_keeps_every_matching_entry() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let first = serde_json::json!({"text": "first"});
    let second = serde_json::json!({"text": "second"});
    for (action, kind, id, after) in [
        ("notes.edit", "note", "one", None),
        ("notes.edit", "note", "one", Some(first.clone())),
        ("notes.edit", "note", "two", Some(second.clone())),
        ("notes.edit", "note", "three", None),
        ("notes.edit", "partner", "one", None),
        ("notes.edit.more", "note", "two", None),
    ] {
        audit::write(
            ctx.handle(),
            audit::Record {
                tenant: "before-restore",
                action,
                principal: ctx.principal(),
                input: None,
                before: None,
                after,
                subject: Some(audit::Subject {
                    kind: kind.into(),
                    id: id.into(),
                }),
            },
        )
        .await?;
    }
    let changes = audit::changes_for(
        ctx.handle(),
        "notes.edit",
        "note",
        &["one", "missing", "two"],
    )
    .await?;
    assert_eq!(changes.len(), 3);
    for (id, after) in [("one", None), ("one", Some(first)), ("two", Some(second))] {
        assert!(
            changes
                .iter()
                .any(|row| row.subject_id == id && row.after == after)
        );
    }
    assert!(
        audit::changes_for(ctx.handle(), "notes.edit", "note", &[])
            .await?
            .is_empty()
    );
    Ok(())
}

/// A record's history is asked for by its kind and its id together: the same
/// id under another kind has none, and another workspace has none for it.
#[tokio::test]
// invariant 120
// invariant 123
async fn a_records_history_is_its_kind_and_id_and_its_workspaces_alone() -> Result<()> {
    let (db, ctx) = signed_in_as(Role::Owner).await?;
    let mut registry = registry();
    with_an_edit(&mut registry)?;
    registry
        .call(&ctx, "notes.edit", serde_json::json!({ "id": "n1" }))
        .await?;
    registry
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "about nothing" }),
        )
        .await?;

    let of = |kind: &str, id: &str| audit::Asked {
        subject_kind: Some(kind.to_string()),
        subject_id: Some(id.to_string()),
        ..audit::Asked::default()
    };
    assert_eq!(read(&ctx, &of("note", "n1")).await?.len(), 1);
    assert!(
        read(&ctx, &of("partner", "n1")).await?.is_empty(),
        "another kind, the same id"
    );
    assert!(read(&ctx, &of("note", "n2")).await?.is_empty());

    let neighbour = also_signed_in_at(&db, "other").await?;
    assert!(
        read(&neighbour, &of("note", "n1")).await?.is_empty(),
        "another workspace has no history for the same record"
    );
    Ok(())
}

/// Spec 029: the chain names whoever acted by their account alone. Read back,
/// the account says its address; once deleted, the rows say "deleted
/// account" and nothing in the workspace ties the id back to the address —
/// while the chain still vouches for every row.
#[tokio::test]
async fn the_chain_names_an_account_and_a_deleted_one_shows_as_deleted() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "hello" }))
        .await?;
    let everything = audit::Asked::default();
    let shown = audit::read_back(ctx.handle(), &everything, "UTC", &page(50, None)).await?;
    assert_eq!(shown.rows.len(), 1);
    assert_eq!(shown.rows[0].actor, "owner@example.com");
    // Asked by the address, in any case: the account's rows.
    let by_address = audit::Asked {
        actor: Some("OWNER@example.com".into()),
        ..Default::default()
    };
    let found = audit::read_back(ctx.handle(), &by_address, "UTC", &page(50, None)).await?;
    assert_eq!(found.rows.len(), 1);

    identity::delete_account(ctx.handle(), &ctx.principal().user).await?;
    let shown = audit::read_back(ctx.handle(), &everything, "UTC", &page(50, None)).await?;
    assert_eq!(shown.rows[0].actor, audit::DELETED_ACCOUNT);
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT * FROM audit; SELECT * FROM app_user")
        .await?;
    let chain: Vec<serde_json::Value> = response.take(0)?;
    let people: Vec<serde_json::Value> = response.take(1)?;
    let kept = serde_json::json!([chain, people]).to_string();
    assert!(!kept.contains("owner@example.com"), "{kept}");
    assert_eq!(
        audit::verify(ctx.handle()).await?,
        Verdict::Whole { entries: 1 }
    );
    Ok(())
}

/// The texts of every note in the workspace, sorted.
async fn notes(ctx: &Ctx) -> Result<Vec<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE text FROM note")
        .await?;
    let mut texts: Vec<String> = response.take(0)?;
    texts.sort();
    Ok(texts)
}

/// The chain refuses the entry after the handler's write has committed: a
/// full disk, a lost connection, a database that says no. The change is
/// there, so the chain has to say so; a line in the log is not a record.
/// Once the chain takes entries again, the write is in it, as a write the
/// server did not see the end of.
#[tokio::test]
async fn a_change_whose_entry_failed_is_still_in_the_chain() -> Result<()> {
    let (db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    ctx.handle()
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE a_full_disk ON TABLE audit WHEN $event = 'CREATE' \
             THEN { THROW 'the disk is full' }",
        )
        .await?
        .check()?;
    // The caller is not told the write failed: it did not.
    registry
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "while the chain was down" }),
        )
        .await?;
    assert_eq!(notes(&ctx).await?, ["while the chain was down"]);
    ctx.handle()
        .conn()
        .query("REMOVE EVENT a_full_disk ON TABLE audit")
        .await?
        .check()?;

    // Later, the server goes on working.
    db.set_clock(xlarge_platform::clock::Clock::Ahead(
        chrono::TimeDelta::hours(2),
    ));
    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "later" }))
        .await?;

    let entries = audit::all(ctx.handle()).await?;
    let actions: Vec<&str> = entries.iter().map(|entry| entry.action.as_str()).collect();
    assert_eq!(
        actions,
        ["notes.write", "notes.write"],
        "every note in the workspace has its entry"
    );
    let first = &entries[0];
    assert_eq!(first.actor, entries[1].actor, "by the person who wrote it");
    assert_eq!(
        first.after.as_ref().expect("what is known")["unfinished"],
        true,
        "and it says the server did not see how it ended"
    );
    assert!(audit::verify(ctx.handle()).await?.is_whole());
    Ok(())
}

/// The server stops between the change and its entry: the call is dropped
/// after its handler committed, as it is when the process dies or the person
/// hangs up. The change is in the chain all the same.
#[tokio::test]
async fn a_change_whose_call_was_dropped_before_its_entry_is_still_in_the_chain() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    let call = registry.call(
        &ctx,
        "notes.stall",
        serde_json::json!({ "text": "and then the lights went out" }),
    );
    tokio::select! {
        _ = call => panic!("the stalled write never answers"),
        () = STALLED.notified() => {}
    }
    assert_eq!(notes(&ctx).await?, ["and then the lights went out"]);

    let started = std::time::Instant::now();
    let entries = loop {
        let entries = audit::all(ctx.handle()).await?;
        if !entries.is_empty() || started.elapsed() > xlarge_platform::db::TEST_BUDGET {
            break entries;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(entries.len(), 1, "the change is in the chain: {entries:?}");
    assert_eq!(entries[0].action, "notes.stall");
    assert_eq!(
        entries[0].after.as_ref().expect("what is known")["unfinished"],
        true
    );
    // Which fields were sent, never what they held: the handler had not yet
    // said which of them are personal when the write was opened.
    let input = entries[0].input.as_ref().expect("what was asked");
    assert_eq!(input["asked"], serde_json::json!(["text"]));
    assert!(!input.to_string().contains("lights"), "{input}");
    assert!(audit::verify(ctx.handle()).await?.is_whole());
    Ok(())
}

/// The chain cannot hear of a write, so the write does not happen: the door
/// writes the open row before the handler runs, and refuses when it cannot.
#[tokio::test]
async fn a_write_the_chain_cannot_hear_of_does_not_happen() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    ctx.handle()
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE a_full_disk ON TABLE audit_open WHEN $event = 'CREATE' \
             THEN { THROW 'the disk is full' }",
        )
        .await?
        .check()?;
    let refused = registry()
        .call(&ctx, "notes.write", serde_json::json!({ "text": "never" }))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(notes(&ctx).await?.is_empty(), "the handler never ran");
    assert!(audit::all(ctx.handle()).await?.is_empty());
    Ok(())
}

/// A write that ended, recorded or owing nothing, leaves no open row: only a
/// call that stopped part way does.
#[tokio::test]
async fn a_write_that_ended_leaves_nothing_open() -> Result<()> {
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let registry = registry();
    registry
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "recorded" }),
        )
        .await?;
    registry
        .call(&ctx, "notes.sweep", serde_json::json!({}))
        .await?;
    registry
        .call(&ctx, "notes.arrange", serde_json::json!({ "text": "mine" }))
        .await?;
    // Refused by its own handler, after the door let it in.
    let refused = registry
        .call(&ctx, "notes.refuse", serde_json::json!({ "text": "no" }))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE action FROM audit_open")
        .await?;
    let open: Vec<String> = response.take(0)?;
    assert!(open.is_empty(), "{open:?}");
    Ok(())
}

#[tokio::test]
async fn once_returns_a_refused_key_and_replays_a_success_without_an_id() -> Result<()> {
    use xlarge_platform::once;
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let mut registry = registry();
    registry.add([ActionDef {
        name: "notes.accept",
        permission: "notes.write",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Accept a note after validation",
        personal: &[],
        handler: |ctx, input| {
            if input["text"].is_null() {
                return Box::pin(async {
                    Err(xlarge_platform::error::AppError::new("field.required"))
                });
            }
            note(ctx, input)
        },
    }])?;
    let send = |input| once::call(&registry, &ctx, "notes.accept", input, Some("same-key"));
    assert_eq!(
        send(serde_json::json!({}))
            .await
            .expect_err("required")
            .code,
        "field.required"
    );
    let input = serde_json::json!({"text":"accepted"});
    send(input.clone()).await?;
    assert_eq!(
        send(input).await?,
        serde_json::json!({"id":null,"repeated":true})
    );
    assert_eq!(audit::all(ctx.handle()).await?.len(), 1);
    Ok(())
}

/// **Only a write says that nobody knows** (issue 403). A statement whose
/// reply was lost reads the same to the driver whatever it was: a read says
/// that the database cannot be reached, a write that it may have been saved.
/// The write keeps its key, so the same press again never writes twice.
#[tokio::test]
async fn once_a_lost_reply_is_unknown_to_a_write_alone_and_keeps_its_key() -> Result<()> {
    use xlarge_platform::once;
    let (_db, ctx) = signed_in_as(Role::Owner).await?;
    let lost: fn(Ctx, serde_json::Value) -> xlarge_platform::registry::ActionResult = |_, _| {
        Box::pin(async {
            Err(xlarge_platform::error::AppError::from(
                surrealdb::Error::connection(
                    "Connection reset".into(),
                    surrealdb::types::ConnectionError::ConnectionFailed,
                ),
            ))
        })
    };
    let mut registry = registry();
    registry.add(
        [
            ("notes.look", ActionKind::Read),
            ("notes.lose", ActionKind::Write),
        ]
        .map(|(name, kind)| ActionDef {
            name,
            permission: "notes.write",
            kind,
            confirm: false,
            script_safe: false,
            summary: "Lose the reply",
            personal: &[],
            handler: lost,
        }),
    )?;
    let send = async |name: &str, key: Option<&str>| {
        let failed = once::call(&registry, &ctx, name, serde_json::json!({}), key)
            .await
            .expect_err("no reply");
        (failed.status, failed.code.to_string())
    };
    let unreachable = (503, "db.unreachable".to_string());
    let unknown = (503, "db.outcome_unknown".to_string());
    assert_eq!(send("notes.look", None).await, unreachable);
    assert_eq!(send("notes.look", Some("k-1")).await, unreachable);
    assert_eq!(send("notes.lose", None).await, unknown);
    assert_eq!(send("notes.lose", Some("k-2")).await, unknown);
    assert_eq!(
        send("notes.lose", Some("k-2")).await,
        (409, "once.in_flight".to_string())
    );
    Ok(())
}

/// **A retry key is one person's, whoever else sends it** (spec 032): the
/// server names a retry by the person and the key together. So a client may
/// keep the key of a write whose answer was lost past the session it was sent
/// in: the same person, signed in again, is answered with what was done, and
/// another person's write with that key is a write of their own.
#[tokio::test]
async fn once_a_key_is_its_persons_in_every_session_and_a_new_one_for_anybody_else() -> Result<()> {
    use xlarge_platform::once;
    let (db, manager) = signed_in_as(Role::Manager).await?;
    let registry = registry();
    let session = async |email: &str| -> Result<Ctx> {
        let grant = identity::sign_in(manager.handle(), email, "a long enough password").await?;
        Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await
    };
    let send = async |ctx: &Ctx| {
        let input = serde_json::json!({ "text": "call back on Monday" });
        once::call(&registry, ctx, "notes.write", input, Some("k-1")).await
    };

    assert!(send(&manager).await?.get("repeated").is_none());
    let later = session("manager@example.com").await?;
    assert_eq!(send(&later).await?["repeated"], true);

    let owner = session("owner@example.com").await?;
    assert!(send(&owner).await?.get("repeated").is_none());
    assert_eq!(send(&owner).await?["repeated"], true);
    assert_eq!(send(&later).await?["repeated"], true);

    let entries = audit::all(manager.handle()).await?;
    let actors: Vec<&str> = entries.iter().map(|entry| entry.actor.as_str()).collect();
    assert_eq!(actors, [manager.actor(), owner.actor()], "one write each");
    Ok(())
}
