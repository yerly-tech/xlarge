//! Loading a spreadsheet, tried against a module that exists only here.
//!
//! The platform's own rules about an import are proved on `things`: a table
//! with a unique code, a create action that needs `things.admin`, a
//! before-hook, a row that stalls the first time it is made and a row that
//! breaks. The server's tests prove the same door on the real partners,
//! products and employees.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::import::{self, Build, Choice, Column, Target, fold};
use xlarge_platform::registry::{
    ActionDef, ActionKind, ActionResult, HookDef, HookResult, Registry, When,
};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{audit, entitlement, schema};

// ───────────────────────────── the fake module ─────────────────────────────

static STALLED: AtomicBool = AtomicBool::new(false);

const THINGS: &str = "
    DEFINE TABLE OVERWRITE thing SCHEMAFULL;
    DEFINE FIELD OVERWRITE code ON thing TYPE string;
    DEFINE FIELD OVERWRITE name ON thing TYPE string ASSERT string::len($value) > 0;
    DEFINE FIELD OVERWRITE kind ON thing TYPE option<string>;
    DEFINE FIELD OVERWRITE phone ON thing TYPE option<string>;
    DEFINE FIELD OVERWRITE created_by ON thing TYPE record<app_user>;
    -- Who the write says asked for it (`Ctx::asked_by`), read by `asked_by.rs`.
    DEFINE FIELD OVERWRITE asked ON thing TYPE option<array<string>>;
    DEFINE INDEX OVERWRITE thing_code ON thing FIELDS code UNIQUE;
";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewThing {
    code: String,
    name: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    phone: Option<String>,
}

pub(crate) fn create_thing(ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        let new: NewThing = xlarge_platform::wire::read(input)?;
        if new.name == "Start peer" {
            let peer = ctx.db().tenant_as_server(ctx.tenant()).await?;
            repair_things(&peer).await?;
        }
        if new.name == "Break here" {
            return Err(AppError::internal("things.broke"));
        }
        let mut response = ctx
            .handle()
            .conn()
            .query(
                "CREATE thing SET code = $code, name = $name, kind = $kind, phone = $phone,
                     created_by = type::record('app_user', $by), asked = $asked
                 RETURN record::id(id) AS id, code, name",
            )
            .bind(("code", new.code.clone()))
            .bind(("name", new.name.clone()))
            .bind(("kind", new.kind))
            .bind(("phone", new.phone))
            .bind(("by", ctx.principal().user.clone()))
            .bind(("asked", ctx.asked_by()))
            .await
            .map_err(AppError::from)?;
        if new.name == "Carry depth" {
            xlarge_platform::event::publish(
                ctx.handle(),
                "things.created",
                serde_json::json!({ "code": new.code }),
            )
            .await?;
        }
        let made: Option<serde_json::Value> = response.take(0).map_err(|err| {
            let mapped = AppError::from(err);
            if mapped.code == "db.duplicate" {
                AppError::conflict("things.code_taken")
                    .on_field("code")
                    .with("code", &new.code)
            } else {
                mapped
            }
        })?;
        // Made, and then the process goes quiet: a crash between a row's
        // write and its settling, the first time only.
        if new.name == "Stall here" && !STALLED.swap(true, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        // Made, and the answer of the database never came.
        if new.name == "Reply lost" {
            return Err(AppError::busy("db.unreachable"));
        }
        made.ok_or_else(|| AppError::internal("things.not_made"))
    })
}

fn refuses_by_name(_: Ctx, input: serde_json::Value, _: Option<serde_json::Value>) -> HookResult {
    Box::pin(async move {
        if input["name"] == "Refused by a hook" {
            return Err(AppError::new("things.not_today").on_field("name"));
        }
        Ok(())
    })
}

pub(crate) fn things() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "things.create",
            // An admin verb, which an operator does not have and a manager
            // does: the shape of `employees.create` needing `employees.admin`.
            permission: "things.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Make a thing",
            personal: &["phone"],
            handler: create_thing,
        },
        // A second form onto the same table: one upload can be loaded through
        // two of them, which is how a file comes to be two jobs' to read.
        ActionDef {
            name: "things.copy",
            permission: "things.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Make a thing again",
            personal: &["phone"],
            handler: create_thing,
        },
        // One an agent may only propose.
        ActionDef {
            name: "things.confirmed",
            permission: "things.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Make a thing once somebody confirmed it",
            personal: &["phone"],
            handler: create_thing,
        },
    ]
}

fn test_registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(things())?;
    registry.add(xlarge_platform::proposal::definitions())?;
    registry.add(xlarge_platform::approval::definitions(
        crate::approvals::effects(),
    ))?;
    registry.add_hooks([HookDef {
        name: "things.refuses_by_name",
        action: "things.create",
        when: When::Before,
        summary: "Refuses a name for a test",
        handler: refuses_by_name,
    }])?;
    registry.add(import_actions())?;
    Ok(registry)
}

/// The import's own actions, for a test that builds a registry of its own.
pub(crate) fn import_actions() -> Vec<ActionDef> {
    import::definitions(Build {
        registry: test_registry,
        targets: test_targets,
        words: test_words,
    })
}

fn column(field: &str, required: bool) -> Column {
    Column {
        field: field.into(),
        label: format!("things.field.{field}"),
        kind: "text".into(),
        required,
        checks: if required {
            vec!["required".into()]
        } else {
            vec![]
        },
        options: vec![],
        names: vec![fold(field)],
    }
}

/// The words a refusal is said in, in the file of rows that did not go in.
fn test_words(_language: &str) -> Result<serde_json::Value> {
    Ok(serde_json::json!({
        "imports.field.why": "Why",
        "imports.field.which_box": "Which box",
        "imports.rejected_name": "not-loaded",
        "field.required": "This box is required.",
        "things.field.code": "Code",
    }))
}

fn test_targets() -> Result<Vec<Target>> {
    let columns = || {
        vec![
            column("code", true),
            column("name", true),
            Column {
                kind: "choice".into(),
                options: ["widget", "gadget"]
                    .iter()
                    .map(|v| Choice {
                        value: v.to_string(),
                        names: vec![fold(v)],
                    })
                    .collect(),
                ..column("kind", false)
            },
            column("phone", false),
        ]
    };
    Ok(vec![
        Target {
            action: "things.create".into(),
            title: "things.title.new".into(),
            columns: columns(),
        },
        Target {
            action: "things.copy".into(),
            title: "things.title.copy".into(),
            columns: columns(),
        },
        Target {
            action: "things.confirmed".into(),
            title: "things.title.confirmed".into(),
            columns: columns(),
        },
    ])
}

// ─────────────────────────────── the world ───────────────────────────────

pub(crate) struct World {
    key: String,
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    store: Store,
    pub(crate) registry: Registry,
}

impl World {
    pub(crate) async fn new(key: &str) -> Result<Self> {
        Self::on(Db::in_memory().await?, key).await
    }

    pub(crate) async fn on(db: Db, key: &str) -> Result<Self> {
        tenant::create(
            &db,
            NewTenant {
                key: key.into(),
                name: key.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse(key)?).await?;
        identity::migrate(&handle).await?;
        handle
            .conn()
            .query(THINGS)
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        entitlement::grant(&db, key, "things", Some("for a test".into()), None).await?;
        for (email, role) in [
            ("owner@example.com", Role::Owner),
            ("manager@example.com", Role::Manager),
            ("second@example.com", Role::Manager),
            ("operator@example.com", Role::Operator),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: email.into(),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        Ok(Self {
            key: key.to_string(),
            db,
            handle,
            store: Store::in_memory(),
            registry: test_registry()?,
        })
    }

    pub(crate) async fn as_(&self, who: &str) -> Result<Ctx> {
        self.as_on(&self.db, who).await
    }

    /// Signed in on a database whose clock may be another.
    pub(crate) async fn as_on(&self, db: &Db, who: &str) -> Result<Ctx> {
        let grant = identity::sign_in(
            &self.handle,
            &format!("{who}@example.com"),
            "a long enough password",
        )
        .await?;
        Ctx::open(db, &self.store, &self.key, &grant.token).await
    }

    pub(crate) async fn upload(&self, ctx: &Ctx, name: &str, text: &str) -> Result<String> {
        let made = files::attach(
            &self.handle,
            &self.store,
            ctx.tenant(),
            &ctx.principal().user,
            NewAttachment {
                name,
                content_type: "text/csv",
                bytes: text.as_bytes().to_vec(),
                about: None,
                retention: Retention::Scratch,
            },
        )
        .await?;
        Ok(made.id)
    }

    async fn upload_bytes(
        &self,
        ctx: &Ctx,
        name: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<String> {
        let made = files::attach(
            &self.handle,
            &self.store,
            ctx.tenant(),
            &ctx.principal().user,
            NewAttachment {
                name,
                content_type,
                bytes,
                about: None,
                retention: Retention::Scratch,
            },
        )
        .await?;
        Ok(made.id)
    }

    async fn start(&self, ctx: &Ctx, file: &str) -> Result<serde_json::Value> {
        self.start_through(ctx, file, "things.create").await
    }

    async fn start_through(
        &self,
        ctx: &Ctx,
        file: &str,
        action: &str,
    ) -> Result<serde_json::Value> {
        self.registry
            .call(
                ctx,
                "imports.start",
                serde_json::json!({ "file": file, "action": action }),
            )
            .await
    }

    pub(crate) async fn commit(&self, ctx: &Ctx, job: &str) -> Result<serde_json::Value> {
        self.registry
            .call(
                ctx,
                "imports.commit",
                serde_json::json!({ "id": job, "limit": 500 }),
            )
            .await
    }

    pub(crate) async fn things(&self) -> Result<Vec<String>> {
        let codes: Vec<String> = self
            .handle
            .conn()
            .query("SELECT VALUE code FROM thing ORDER BY code")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(codes)
    }

    /// Every waiting row of a job settled `done` without calling anything:
    /// what a step that has just sent its last row leaves behind, written
    /// through the same transitions the schema allows.
    async fn settle_every_row(&self, job: &str) -> Result<()> {
        self.handle
            .conn()
            .query(
                "UPDATE import_row SET state = 'sent', sent_at = time::now()
                 WHERE job = type::record('import_job', $job) AND state = 'waiting';
                 UPDATE import_row SET state = 'done'
                 WHERE job = type::record('import_job', $job) AND state = 'sent';",
            )
            .bind(("job", job.to_string()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
        Ok(())
    }

    async fn rows(&self, job: &str) -> Result<Vec<serde_json::Value>> {
        let rows: Vec<serde_json::Value> = self
            .handle
            .conn()
            .query(
                "SELECT n, state, code, params, field FROM import_row
                 WHERE job = type::record('import_job', $job) ORDER BY n",
            )
            .bind(("job", job.to_string()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(rows)
    }
}

fn id_of(answer: &serde_json::Value) -> String {
    answer["id"].as_str().expect("an id").to_string()
}

// ─────────────────────────────── the rules ───────────────────────────────

/// `imports.commit` loads each row on a spawned task. The depth of the run
/// that asked has to still be there, or the event a row raises starts a
/// script chain over.
#[tokio::test]
async fn a_scripts_import_keeps_its_depth() -> Result<()> {
    let world = World::new("depth").await?;
    let owner = world.as_("owner").await?;
    let file = world
        .upload(&owner, "one.csv", "code,name\nD1,Carry depth\n")
        .await?;
    let started = world.start(&owner, &file).await?;
    xlarge_platform::event::as_script_depth(2, world.commit(&owner, &id_of(&started))).await?;
    let waiting = xlarge_platform::event::pending(&world.handle).await?;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].script_depth, 2, "{waiting:?}");
    Ok(())
}

// invariant 12
#[tokio::test]
async fn a_dry_run_writes_nothing() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(
            &manager,
            "five.csv",
            "code,name,kind,Notes\nA-1,One,widget,x\nA-2,,widget,\nA-3,Three,spoon,\nA-4,Four,,\nA-5,Five,GADGET,\n",
        )
        .await?;
    let started = world.start(&manager, &file).await?;
    assert_eq!(started["waiting"], 3, "{started}");
    assert_eq!(started["failed"], 2, "{started}");
    // A column that fed no field is said where the job is listed, not lost.
    let listed = xlarge_platform::import::job(&world.handle, &id_of(&started)).await?;
    assert_eq!(listed.ignored_columns, "Notes");

    // Nothing for the target: no thing, and no `things.create` in the chain.
    assert!(world.things().await?.is_empty(), "a dry run made things");
    assert!(
        !audit::all(&world.handle)
            .await?
            .iter()
            .any(|e| e.action == "things.create"),
        "a dry run reached the target's action"
    );
    // And each row says what it is, on the field it concerns.
    let rows = world.rows(&id_of(&started)).await?;
    let said: Vec<(i64, &str, Option<&str>, Option<&str>)> = rows
        .iter()
        .map(|r| {
            (
                r["n"].as_i64().unwrap_or_default(),
                r["state"].as_str().unwrap_or_default(),
                r["code"].as_str(),
                r["field"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            (2, "waiting", None, None),
            (3, "failed", Some("field.required"), Some("name")),
            (4, "failed", Some("imports.not_an_option"), Some("kind")),
            (5, "waiting", None, None),
            (6, "waiting", None, None),
        ]
    );
    Ok(())
}

// invariant 2 58
#[tokio::test]
async fn a_row_that_fails_is_reported_and_the_rest_still_commit() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(
            &manager,
            "dup.csv",
            "code,name\nB-1,One\nB-2,Two\nB-1,Again\nB-4,Four\nB-5,Five\n",
        )
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    let answer = world.commit(&manager, &job).await?;
    assert_eq!(
        (
            answer["done"].as_i64(),
            answer["failed"].as_i64(),
            answer["waiting"].as_i64()
        ),
        (Some(4), Some(1), Some(0)),
        "{answer}"
    );
    assert_eq!(world.things().await?, vec!["B-1", "B-2", "B-4", "B-5"]);

    // The refusal is the action's own, as the same input sent by hand gets it.
    let by_hand = world
        .registry
        .call(
            &manager,
            "things.create",
            serde_json::json!({ "code": "B-1", "name": "Again" }),
        )
        .await
        .expect_err("a duplicate by hand");
    let problems = world
        .registry
        .call(
            &manager,
            "imports.problems",
            serde_json::json!({ "job": job }),
        )
        .await?;
    let rows = problems["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{problems}");
    assert_eq!(rows[0]["n"], 4);
    assert_eq!(rows[0]["code"], by_hand.code.as_str());
    assert_eq!(
        rows[0]["field"],
        by_hand.field.as_deref().unwrap_or_default()
    );
    // And the box as the form labels it, which is what the problems table
    // shows: a person saw "Code", never `code` (the phase-3 audit).
    assert_eq!(
        rows[0]["fieldLabel"],
        format!(
            "things.field.{}",
            by_hand.field.as_deref().unwrap_or_default()
        )
    );
    // The refusal itself carries the cell that was refused, and the row does
    // not: an import row is kept for ever and a file is removed within the
    // hour, so a cell copied onto the row would outlive the file it came from.
    assert_eq!(by_hand.params.get("code").map(String::as_str), Some("B-1"));
    assert!(
        !rows[0].to_string().contains("B-1"),
        "a cell of the file was kept on its row: {}",
        rows[0]
    );
    Ok(())
}

#[tokio::test]
async fn a_job_killed_half_way_carries_on_from_where_it_stopped() -> Result<()> {
    let at =
        |minute: u32| Clock::fixed(&format!("2026-09-19T10:{minute:02}:00Z")).expect("an instant");
    let db = Db::in_memory().await?.with_clock(at(0));
    let world = World::on(db.clone(), "acme").await?;
    let manager = world.as_("manager").await?;
    let module = xlarge_platform::manifest()?;
    schema::apply(&world.handle, &module.key, module.schema_version, "").await?;
    let file = world
        .upload(
            &manager,
            "stall.csv",
            "code,name\nC-2,Two\nC-3,Three\nC-4,Start peer\nC-5,Stall here\nC-6,Six\nC-7,Seven\n",
        )
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);

    // The step is killed while row 5's thing exists and the row is still sent.
    let registry = test_registry()?;
    let running = {
        let manager = manager.clone();
        let job = job.clone();
        tokio::spawn(async move {
            registry
                .call(&manager, "imports.commit", serde_json::json!({ "id": job }))
                .await
        })
    };
    for _ in 0..200 {
        if world.things().await?.contains(&"C-5".to_string()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    running.abort();
    assert!(
        world.things().await?.contains(&"C-5".to_string()),
        "the stalled row was never made"
    );

    repair_things(&world.handle).await?;
    let missing: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE code FROM thing WHERE kind = NONE")
        .await?
        .take(0)?;
    assert!(missing.is_empty(), "{missing:?}");

    // A minute later: the rest go in, and row 5 is still in flight, not lost.
    let manager_later = world
        .as_on(&db.clone().with_clock(at(1)), "manager")
        .await?;
    let answer = world.commit(&manager_later, &job).await?;
    let states: BTreeMap<i64, String> = world
        .rows(&job)
        .await?
        .iter()
        .map(|r| {
            (
                r["n"].as_i64().unwrap_or_default(),
                r["state"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(states.get(&5).map(String::as_str), Some("sent"), "{answer}");
    assert_eq!(states.get(&7).map(String::as_str), Some("done"));

    // Six minutes on it is taken for lost: unknown, and never sent again.
    let manager_much_later = world
        .as_on(&db.clone().with_clock(at(6)), "manager")
        .await?;
    let answer = world.commit(&manager_much_later, &job).await?;
    assert_eq!(answer["unknown"], 1, "{answer}");
    assert_eq!(answer["done"], 5, "{answer}");
    assert_eq!(answer["waiting"], 0, "{answer}");
    assert_eq!(
        world.things().await?,
        vec!["C-2", "C-3", "C-4", "C-5", "C-6", "C-7"],
        "each made once"
    );
    let problems = world.rows(&job).await?;
    let lost = problems.iter().find(|r| r["n"] == 5).expect("row 5");
    assert_eq!(lost["code"], "imports.not_confirmed");
    Ok(())
}

// invariant 54
#[tokio::test]
async fn a_commit_creates_rows_through_the_same_actions_as_manual_entry_so_the_same_rules_apply()
-> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    world
        .registry
        .call(
            &manager,
            "things.create",
            serde_json::json!({ "code": "AB-1", "name": "By hand" }),
        )
        .await?;
    let by_hand = world
        .registry
        .call(
            &manager,
            "things.create",
            serde_json::json!({ "code": "AB-1", "name": "Again" }),
        )
        .await
        .expect_err("a duplicate");
    let file = world
        .upload(
            &manager,
            "same.csv",
            "code,name,phone\nAB-1,Again,\nAB-2,Refused by a hook,\nAB-3,Fine,0532 000 00 00\n",
        )
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    world.commit(&manager, &job).await?;
    let rows = world.rows(&job).await?;
    assert_eq!(
        rows[0]["code"],
        by_hand.code.as_str(),
        "the unique rule, as by hand"
    );
    assert_eq!(rows[1]["code"], "things.not_today", "the hook ran");
    assert_eq!(rows[2]["state"], "done");

    // The audit entry names the person, and hides the phone.
    let entries = audit::all(&world.handle).await?;
    let made = entries
        .iter()
        .rev()
        .find(|e| e.action == "things.create")
        .expect("an entry for the imported row");
    assert_eq!(
        made.actor_email, "",
        "named by the account alone (spec 029)"
    );
    assert_eq!(
        identity::get_by_id(&world.handle, &made.actor).await?.email,
        "manager@example.com"
    );
    let input = made.input.clone().unwrap_or_default().to_string();
    assert!(
        !input.contains("0532"),
        "the phone reached the chain: {input}"
    );
    let by: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE created_by.email FROM thing WHERE code = 'AB-3'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        by,
        vec!["manager@example.com"],
        "made by the person, not the machine"
    );
    Ok(())
}

async fn repair_things(handle: &Handle) -> Result<()> {
    schema::backfill(handle, &xlarge_platform::manifest()?, 1, async {
        handle
            .conn()
            .query("UPDATE thing SET kind = 'widget' WHERE kind = NONE")
            .await?
            .check()?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_peer_finishing_mid_import_cannot_certify_later_rows() -> Result<()> {
    for last in ["Three", "Break here"] {
        let world = World::new("acme").await?;
        let manager = world.as_("manager").await?;
        let module = xlarge_platform::manifest()?;
        schema::apply(&world.handle, &module.key, module.schema_version, "").await?;
        repair_things(&world.handle).await?;
        let file = world
            .upload(
                &manager,
                "load.csv",
                &format!("code,name\nA,One\nB,Start peer\nC,{last}\n"),
            )
            .await?;
        let job = id_of(&world.start(&manager, &file).await?);
        let result = world.commit(&manager, &job).await;
        if last == "Break here" {
            assert_eq!(result.unwrap_err().code, "things.broke");
        } else {
            result?;
        }
        let missing = || async {
            let rows: Vec<String> = world
                .handle
                .conn()
                .query("SELECT VALUE code FROM thing WHERE kind = NONE ORDER BY code")
                .await?
                .take(0)?;
            Ok::<_, AppError>(rows)
        };
        assert_eq!(missing().await?[0], "B");
        repair_things(&world.handle).await?;
        assert!(missing().await?.is_empty());
    }
    Ok(())
}

// invariant 32 36
#[tokio::test]
async fn an_import_is_this_workspace_s_alone() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = World::on(db.clone(), "acme").await?;
    let globex = World::on(db.clone(), "globex").await?;
    let in_acme = acme.as_("manager").await?;
    let in_globex = globex.as_("manager").await?;
    let file = acme
        .upload(
            &in_acme,
            "three.csv",
            "code,name\nD-1,One\nD-2,Two\nD-3,Three\n",
        )
        .await?;
    for world in [&acme, &globex] {
        world
            .handle
            .conn()
            .query("UPDATE _schema_version:identity SET backfill = 1")
            .await?
            .check()?;
    }
    let job = id_of(&acme.start(&in_acme, &file).await?);
    acme.commit(&in_acme, &job).await?;
    for (world, expected) in [(&acme, None), (&globex, Some(1))] {
        let done: Option<i64> = world
            .handle
            .conn()
            .query("RETURN _schema_version:identity.backfill")
            .await?
            .take(0)?;
        assert_eq!(done, expected);
    }

    let listed = globex
        .registry
        .call(&in_globex, "imports.list", serde_json::json!({}))
        .await?;
    assert!(
        listed["rows"].as_array().expect("rows").is_empty(),
        "{listed}"
    );
    for (action, input) in [
        ("imports.commit", serde_json::json!({ "id": job })),
        ("imports.problems", serde_json::json!({ "job": job })),
    ] {
        let err = globex
            .registry
            .call(&in_globex, action, input)
            .await
            .expect_err(action);
        assert_eq!(err.code, "imports.not_found", "{action}");
    }
    let err = globex
        .start(&in_globex, &file)
        .await
        .expect_err("acme's file from globex");
    assert_eq!(err.code, "files.not_found");
    assert!(globex.things().await?.is_empty());
    let listed = acme
        .registry
        .call(&in_acme, "imports.list", serde_json::json!({}))
        .await?;
    assert_eq!(listed["rows"].as_array().expect("rows").len(), 1);
    Ok(())
}

#[tokio::test]
async fn two_people_continuing_one_import_at_once_send_each_row_once() -> Result<()> {
    let world = World::new("acme").await?;
    let first = world.as_("manager").await?;
    let second = world.as_("second").await?;
    let text: String = std::iter::once("code,name\n".to_string())
        .chain((1..=50).map(|i| format!("E-{i:02},Thing {i}\n")))
        .collect();
    let file = world.upload(&first, "fifty.csv", &text).await?;
    let job = id_of(&world.start(&first, &file).await?);
    let (a, b) = tokio::join!(world.commit(&first, &job), world.commit(&second, &job));
    a?;
    b?;
    assert_eq!(world.things().await?.len(), 50);
    let made = audit::all(&world.handle)
        .await?
        .iter()
        .filter(|e| e.action == "things.create")
        .count();
    assert_eq!(made, 50, "a row was sent twice");
    let done = import::job(&world.handle, &job).await?;
    assert_eq!((done.done, done.failed, done.waiting), (50, 0, 0));
    Ok(())
}

#[tokio::test]
async fn somebody_who_may_not_do_the_target_cannot_import_it_or_carry_one_on() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let operator = world.as_("operator").await?;
    let file = world
        .upload(&operator, "op.csv", "code,name\nF-1,One\n")
        .await?;
    let err = world
        .start(&operator, &file)
        .await
        .expect_err("an operator making things");
    assert_eq!(err.code, "action.not_allowed");
    let jobs: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_job")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(jobs.is_empty(), "a refused check left a job");

    let job = id_of(&world.start(&manager, &file).await?);
    let err = world
        .commit(&operator, &job)
        .await
        .expect_err("an operator carrying it on");
    assert_eq!(err.code, "action.not_allowed");
    let rows = world.rows(&job).await?;
    assert_eq!(
        rows[0]["state"], "waiting",
        "a refusal must not burn the rows"
    );
    Ok(())
}

#[tokio::test]
async fn an_import_s_bookkeeping_only_moves_forward() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "g.csv", "code,name\nG-1,One\nG-2,\n")
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    world.commit(&manager, &job).await?;
    let row = |n: i64| format!("type::record('import_row', ['{job}', {n}])");
    for (statement, code) in [
        (
            format!("UPDATE {} SET state = 'waiting'", row(2)),
            "imports.row_settled",
        ),
        (
            format!("UPDATE {} SET state = 'done'", row(3)),
            "imports.row_settled",
        ),
        (
            format!("UPDATE {} SET code = 'x.y'", row(2)),
            "imports.row_settled",
        ),
        (
            format!(
                "CREATE type::record('import_row', ['{job}', 9]) SET job = type::record('import_job', '{job}'), n = 9, state = 'done'"
            ),
            "imports.row_settled",
        ),
        (format!("DELETE {}", row(2)), "imports.kept"),
        (
            format!("DELETE type::record('import_job', '{job}')"),
            "imports.kept",
        ),
    ] {
        let err = world
            .handle
            .conn()
            .query(statement.as_str())
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)
            .expect_err(&statement);
        assert_eq!(err.code, code, "{statement}");
    }
    let err = world
        .handle
        .conn()
        .query(format!(
            "UPDATE type::record('import_job', '{job}') SET action = 'other.create'"
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("an action is read-only");
    assert!(err.code.starts_with("db."), "{err:?}");
    Ok(())
}

#[tokio::test]
async fn a_mapping_given_once_is_used_again_for_the_same_kind_of_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let first = world
        // turkish-on-purpose: a Turkish header is the mapping being remembered.
        .upload(&manager, "one.csv", "Kod,Müşteri\nH-1,One\n")
        .await?;
    world
        .registry
        .call(
            &manager,
            "imports.start",
            serde_json::json!({
                "file": first, "action": "things.create",
                "mapping": { "Kod": "code", "Müşteri": "name" }
            }),
        )
        .await?;
    let second = world
        .upload(&manager, "two.csv", "Müşteri,Kod\nTwo,H-2\n")
        .await?;
    let started = world.start(&manager, &second).await?;
    assert_eq!(started["waiting"], 1, "{started}");
    Ok(())
}

#[tokio::test]
async fn a_file_that_cannot_be_checked_leaves_no_job() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let many: String = std::iter::once("code,name\n".to_string())
        .chain((0..=import::MOST_ROWS).map(|i| format!("M-{i},x\n")))
        .collect();
    for (text, code) in [
        ("name\nno code\n".to_string(), "imports.missing_column"),
        (
            "code,name,code\nA,B,C\n".to_string(),
            "imports.column_twice",
        ),
        ("code,name\n".to_string(), "imports.no_rows"),
        (many, "imports.too_many_rows"),
    ] {
        let file = world.upload(&manager, "bad.csv", &text).await?;
        let err = world.start(&manager, &file).await.expect_err(code);
        assert_eq!(err.code, code);
    }
    let file = world
        .upload(&manager, "odd.csv", "code,name\nA,B\n")
        .await?;
    let err = world
        .registry
        .call(
            &manager,
            "imports.start",
            serde_json::json!({ "file": file, "action": "things.create", "mapping": { "x": "colour" } }),
        )
        .await
        .expect_err("a field nobody has");
    assert_eq!(err.code, "imports.no_such_field");
    let jobs: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_job")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(jobs.is_empty(), "a refused check left a job: {jobs:?}");
    Ok(())
}

/// The file is an employee list's second copy of every phone. It goes the
/// moment the job has nothing left to send, or when the job is given up; and
/// the same file is not loaded twice.
#[tokio::test]
async fn a_finished_or_cancelled_import_keeps_no_copy_of_the_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let text = "code,name,phone\nP-1,One,0532 111 11 11\n";
    let file = world.upload(&manager, "p.csv", text).await?;
    let job = id_of(&world.start(&manager, &file).await?);
    let err = world
        .start(&manager, &file)
        .await
        .expect_err("the same file again");
    assert_eq!(err.code, "imports.already_loaded");
    world.commit(&manager, &job).await?;
    let gone = files::get(&world.handle, &file)
        .await
        .expect_err("the file after the job");
    assert_eq!(gone.code, "files.not_found");

    let other = world
        .upload(&manager, "q.csv", "code,name\nQ-1,One\nQ-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &other).await?);
    let cancelled = world
        .registry
        .call(&manager, "imports.cancel", serde_json::json!({ "id": job }))
        .await?;
    assert_eq!(
        (cancelled["dropped"].as_i64(), cancelled["waiting"].as_i64()),
        (Some(2), Some(0)),
        "{cancelled}"
    );
    assert_eq!(
        files::get(&world.handle, &other)
            .await
            .expect_err("gone")
            .code,
        "files.not_found"
    );
    assert!(!world.things().await?.contains(&"Q-1".to_string()));
    // And no import row keeps a cell.
    let kept: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query("SELECT * FROM import_row")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        !serde_json::to_string(&kept)
            .unwrap_or_default()
            .contains("0532")
    );
    Ok(())
}

/// A server error does not prove nothing was written: the row is `unknown`,
/// never offered again, and the step stops there.
#[tokio::test]
async fn a_server_error_leaves_the_row_unknown_and_stops_the_step() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(
            &manager,
            "b.csv",
            "code,name\nK-1,One\nK-2,Break here\nK-3,Three\n",
        )
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    let err = world
        .commit(&manager, &job)
        .await
        .expect_err("the step stops");
    assert_eq!(err.code, "things.broke");
    let states: Vec<String> = world
        .rows(&job)
        .await?
        .iter()
        .map(|r| r["state"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(states, vec!["done", "unknown", "waiting"]);
    let answer = world.commit(&manager, &job).await?;
    assert_eq!(
        (answer["done"].as_i64(), answer["unknown"].as_i64()),
        (Some(2), Some(1)),
        "{answer}"
    );
    Ok(())
}

// ───────────────── what the review of 2026-09-21 found ──────────────────

/// A check in which every row fails is a finished job the moment it is made,
/// and a finished job keeps no file. It used to keep it for ever, because the
/// file was only ever removed by a step, and a job with nothing waiting is
/// never stepped.
#[tokio::test]
async fn a_check_in_which_every_row_fails_keeps_no_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    // Every row is missing the name the form requires.
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,\nP-2,\n")
        .await?;
    let job = world.start(&manager, &file).await?;
    assert_eq!(
        (job["waiting"].as_i64(), job["failed"].as_i64()),
        (Some(0), Some(2)),
        "{job}"
    );
    assert_eq!(
        files::get(&world.handle, &file)
            .await
            .expect_err("the file after a job that is already over")
            .code,
        "files.not_found"
    );
    Ok(())
}

/// A job given up while one of its rows was in flight: the row is `unknown`,
/// because nobody can say whether it was made, and the file goes — it used to
/// stay for ever, since a row in flight counts as waiting.
#[tokio::test]
async fn a_job_given_up_while_a_row_was_in_flight_keeps_no_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    // What a step that was killed between claiming a row and settling it
    // leaves behind.
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('import_row', [$job, 2])
             SET state = 'sent', sent_at = time::now()",
        )
        .bind(("job", job.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let given_up = world
        .registry
        .call(&manager, "imports.cancel", serde_json::json!({ "id": job }))
        .await?;
    assert_eq!(
        (
            given_up["waiting"].as_i64(),
            given_up["unknown"].as_i64(),
            given_up["dropped"].as_i64()
        ),
        (Some(0), Some(1), Some(1)),
        "{given_up}"
    );
    assert_eq!(
        files::get(&world.handle, &file)
            .await
            .expect_err("the file after the job was given up")
            .code,
        "files.not_found"
    );
    Ok(())
}

/// One upload, two forms: the file belongs to both jobs, and the first to
/// finish does not take it from the second.
#[tokio::test]
async fn a_file_two_jobs_are_reading_stays_until_both_are_done() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let first = id_of(&world.start(&manager, &file).await?);
    let second = id_of(&world.start_through(&manager, &file, "things.copy").await?);
    world.commit(&manager, &first).await?;
    files::get(&world.handle, &file)
        .await
        .expect("the file while the other job still has rows to send");

    let carried = world
        .registry
        .call(
            &manager,
            "imports.commit",
            serde_json::json!({ "id": second, "limit": 500 }),
        )
        .await?;
    // The rows were already made through the other form, so each is refused by
    // the same unique index a person typing them twice would meet.
    assert_eq!(carried["waiting"].as_i64(), Some(0), "{carried}");
    assert_eq!(
        files::get(&world.handle, &file)
            .await
            .expect_err("the file once both jobs are done")
            .code,
        "files.not_found"
    );
    Ok(())
}

/// Two people press the button on the same file at the same moment. One job
/// is made and one person is told; a read before the write cannot promise it,
/// an index can.
#[tokio::test]
async fn the_same_file_started_twice_at_once_makes_one_job() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let second_person = world.as_("second").await?;
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let (first, second) = tokio::join!(
        world.start(&manager, &file),
        world.start(&second_person, &file)
    );
    let made = [&first, &second].iter().filter(|a| a.is_ok()).count();
    assert_eq!(made, 1, "{first:?} {second:?}");
    for answer in [first, second] {
        if let Err(why) = answer {
            assert_eq!(why.code, "imports.already_loaded");
        }
    }
    let jobs: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM import_job")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    Ok(())
}

/// Given up before it made anything, a file may be loaded again — the person
/// fixed the mapping and is trying once more. Given up after a row was made,
/// it may not, or that row is made a second time.
#[tokio::test]
async fn a_file_may_be_loaded_again_only_if_the_job_that_was_given_up_made_nothing() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    world
        .registry
        .call(&manager, "imports.cancel", serde_json::json!({ "id": job }))
        .await?;
    let again = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &again).await?);
    world
        .registry
        .call(
            &manager,
            "imports.commit",
            serde_json::json!({ "id": job, "limit": 1 }),
        )
        .await?;
    world
        .registry
        .call(&manager, "imports.cancel", serde_json::json!({ "id": job }))
        .await?;
    assert_eq!(world.things().await?, vec!["P-1"]);

    let third = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    assert_eq!(
        world
            .start(&manager, &third)
            .await
            .expect_err("a file whose first load made a row")
            .code,
        "imports.already_loaded"
    );
    Ok(())
}

/// A file kept by law is a record, not working material. The import removes
/// its file when it ends, so it refuses one it would not be allowed to remove
/// rather than keeping it silently.
#[tokio::test]
async fn a_file_kept_by_law_is_not_loaded() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let kept = files::attach(
        &world.handle,
        &world.store,
        manager.tenant(),
        &manager.principal().user,
        NewAttachment {
            name: "p.csv",
            content_type: "text/csv",
            bytes: b"code,name\nP-1,One\n".to_vec(),
            about: None,
            retention: Retention::Regulated,
        },
    )
    .await?;
    let why = world
        .start(&manager, &kept.id)
        .await
        .expect_err("a file kept by law");
    assert_eq!(why.code, "imports.file_kept_by_law");
    assert_eq!(why.field.as_deref(), Some("file"));
    files::get(&world.handle, &kept.id)
        .await
        .expect("the file is still there");
    Ok(())
}

/// The file removed under a job that still has rows to send: the person is
/// told that, and not handed a refusal about a file they never touched.
#[tokio::test]
async fn a_job_whose_file_was_removed_says_so() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "p.csv", "code,name\nP-1,One\nP-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    files::remove(&world.handle, &world.store, &file).await?;
    let why = world
        .commit(&manager, &job)
        .await
        .expect_err("a job with no file");
    assert_eq!(why.code, "imports.file_removed");
    assert_eq!(why.field.as_deref(), Some("file"));
    assert!(world.things().await?.is_empty());
    Ok(())
}

// ───────────────── what the audit of phase 2 found ──────────────────

/// A row that went `unknown` may have been made — that is what the state
/// means. A job given up with one of them holds its file exactly as one that
/// made a row does, or the row nobody can account for is sent a second time.
#[tokio::test]
async fn a_file_may_not_be_loaded_again_when_a_row_may_have_been_made() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    // The server error lands on the first row sent, so the job ends with
    // nothing `done` and nothing `sent` — one row nobody can account for.
    let file = world
        .upload(&manager, "u.csv", "code,name\nU-1,Break here\nU-2,Two\n")
        .await?;
    let job = id_of(&world.start(&manager, &file).await?);
    let err = world
        .commit(&manager, &job)
        .await
        .expect_err("the step stops");
    assert_eq!(err.code, "things.broke");
    let states: Vec<String> = world
        .rows(&job)
        .await?
        .iter()
        .map(|r| r["state"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(states, vec!["unknown", "waiting"]);

    let given_up = world
        .registry
        .call(&manager, "imports.cancel", serde_json::json!({ "id": job }))
        .await?;
    assert_eq!(
        (given_up["done"].as_i64(), given_up["unknown"].as_i64()),
        (Some(0), Some(1)),
        "{given_up}"
    );

    let again = world
        .upload(&manager, "u.csv", "code,name\nU-1,Break here\nU-2,Two\n")
        .await?;
    assert_eq!(
        world
            .start(&manager, &again)
            .await
            .expect_err("a file whose first load may have made a row")
            .code,
        "imports.already_loaded"
    );
    Ok(())
}

/// Two jobs reading one upload that reach their last row at the same moment:
/// whichever lets go of the file last removes it. Each used to read "the other
/// still holds it" before either had let go, so neither removed anything and
/// the bytes stayed for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_jobs_finishing_at_the_same_moment_leave_no_file_behind() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    // A second request of its own, as two people pressing the button are.
    let second_person = world.as_("second").await?;
    // Raced several times over: one run can happen to stagger the two jobs,
    // and a green run that only says they did not collide says nothing.
    for round in 0..5 {
        let file = world
            .upload(
                &manager,
                "p.csv",
                &format!("code,name\nR{round}-1,One\nR{round}-2,Two\n"),
            )
            .await?;
        let first = id_of(&world.start(&manager, &file).await?);
        let second = id_of(&world.start_through(&manager, &file, "things.copy").await?);
        world.settle_every_row(&first).await?;
        world.settle_every_row(&second).await?;

        let (one, other) = tokio::join!(
            world.commit(&manager, &first),
            world.commit(&second_person, &second)
        );
        one?;
        other?;
        assert_eq!(
            files::get(&world.handle, &file)
                .await
                .expect_err("the file once both jobs are done")
                .code,
            "files.not_found",
            "round {round}: neither job removed the file"
        );
    }
    Ok(())
}

/// An instrument file every row of which was refused made nothing, so it
/// holds nothing back: once the cause is fixed the same file loads again. A
/// file that made a row is still not loaded twice (the phase-3 audit).
#[tokio::test]
async fn a_file_that_made_nothing_may_be_loaded_again() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    world
        .registry
        .call(
            &manager,
            "things.create",
            serde_json::json!({ "code": "B-1", "name": "Already here" }),
        )
        .await?;
    let text = "code,name\nB-1,Again\n";
    let file = world.upload(&manager, "b.csv", text).await?;
    let job = id_of(&world.start(&manager, &file).await?);
    let answer = world.commit(&manager, &job).await?;
    assert_eq!(
        (answer["done"].as_i64(), answer["failed"].as_i64()),
        (Some(0), Some(1)),
        "{answer}"
    );

    let again = world.upload(&manager, "b.csv", text).await?;
    let second = world.start(&manager, &again).await?;
    let answer = world.commit(&manager, &id_of(&second)).await?;
    assert_eq!(answer["failed"].as_i64(), Some(1), "{answer}");

    // One row made: that file is loaded, and a third copy is refused.
    let made = "code,name\nB-2,New\n";
    let file = world.upload(&manager, "c.csv", made).await?;
    let job = id_of(&world.start(&manager, &file).await?);
    world.commit(&manager, &job).await?;
    let copy = world.upload(&manager, "c.csv", made).await?;
    let refused = world
        .start(&manager, &copy)
        .await
        .expect_err("a file that made a row was loaded twice");
    assert_eq!(refused.code, "imports.already_loaded");
    Ok(())
}

/// Rows pasted from a spreadsheet are read as the same text in a file would be
/// (spec 010): checked the same way, loaded through the same action, refused
/// the second time as a file chosen twice is; and the history finds the job.
#[tokio::test]
async fn pasted_rows_are_loaded_like_a_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    // What a spreadsheet puts on the clipboard: tabs between the cells.
    let pasted = "code\tname\tkind\nP-1\tOne\twidget\nP-2\t\twidget\n";
    let start = |rows: &str| {
        world.registry.call(
            &manager,
            "imports.start",
            serde_json::json!({ "rows": rows, "action": "things.create" }),
        )
    };
    let started = start(pasted).await?;
    assert_eq!(started["waiting"], 1, "{started}");
    assert_eq!(started["failed"], 1, "the row with no name: {started}");
    let job = id_of(&started);
    world.commit(&manager, &job).await?;
    assert_eq!(world.things().await?, ["P-1"]);

    let again = start(pasted).await.expect_err("the same rows twice");
    assert_eq!(again.code, "imports.already_loaded");
    let nothing = start("   ").await.expect_err("nothing to read");
    assert_eq!(nothing.code, "field.required");
    assert_eq!(nothing.field.as_deref(), Some("file"));

    // The history is searched by the name the pasted rows were kept under.
    let asked = |query: &str| {
        serde_json::from_value::<import::Asking>(serde_json::json!({ "query": query, "limit": 10 }))
            .expect("a question")
    };
    let found = import::list(&world.handle, &asked("pasted")).await?;
    let ids: Vec<&str> = found["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(ids, [job.as_str()], "{found}");
    let none = import::list(&world.handle, &asked("nothing like it")).await?;
    assert_eq!(none["rows"], serde_json::json!([]), "{none}");
    Ok(())
}

/// A load of five rows, two of them bad — one refused by the check, one by
/// the form — asked to hand them back (spec 133): three go in, and the job
/// keeps a file of the two with the file's own cells and each one's reason,
/// which the job's problems point at and its file screen hands over.
#[tokio::test]
async fn a_partial_load_hands_back_the_rows_that_did_not_go_in() -> Result<()> {
    let world = World::new("partial").await?;
    let owner = world.as_("owner").await?;
    // Taken before the load, so the fourth row's code is a duplicate.
    world
        .registry
        .call(
            &owner,
            "things.create",
            serde_json::json!({ "code": "T-4", "name": "Already here" }),
        )
        .await?;
    let file = world
        .upload(
            &owner,
            "things.csv",
            "code,name,phone\nT-1,One,555\n=2+2,,556\nT-3,Three,557\nT-4,Four,558\nT-5,Five,559\n",
        )
        .await?;
    let started = world
        .registry
        .call(
            &owner,
            "imports.start",
            serde_json::json!({ "file": file, "action": "things.create",
                                "partial": true, "language": "en" }),
        )
        .await?;
    assert_eq!(started["waiting"], 4, "{started}");
    assert_eq!(started["failed"], 1);
    let id = started["id"].as_str().expect("a job").to_string();
    let done = world.commit(&owner, &id).await?;
    assert_eq!(done["done"], 3, "{done}");
    assert_eq!(done["failed"], 2);
    let rejected = done["rejectedFile"]
        .as_str()
        .expect("a file handed back")
        .to_string();

    let (attachment, bytes) = files::read(&world.handle, &world.store, &rejected).await?;
    assert!(attachment.name.ends_with(".csv"), "{}", attachment.name);
    let text = String::from_utf8(bytes).expect("UTF-8");
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "a header and two rows: {text}");
    assert_eq!(lines[0], "code,name,phone,Why,Which box");
    assert!(
        lines[1].starts_with("'=2+2,,556,This box is required."),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("T-4,Four,558,things.code_taken"),
        "{}",
        lines[2]
    );

    // The problems say so, and the file screen's action hands it over.
    let problems = world
        .registry
        .call(&owner, "imports.problems", serde_json::json!({ "job": id }))
        .await?;
    assert_eq!(problems["rejectedFile"], rejected.as_str());
    let printed = world
        .registry
        .call(&owner, "imports.rejected", serde_json::json!({ "job": id }))
        .await?;
    assert_eq!(printed["printed"]["file"], rejected.as_str());

    // A load not asked to hand them back keeps nothing of a row.
    let other = world
        .upload(&owner, "more.csv", "code,name\nT-6,Six\nT-7,\n")
        .await?;
    let started = world.start(&owner, &other).await?;
    let id = started["id"].as_str().expect("a job").to_string();
    let done = world.commit(&owner, &id).await?;
    assert_eq!(done["done"], 1);
    assert!(done["rejectedFile"].is_null(), "{done}");
    Ok(())
}

/// Turkish Excel's plain CSV save: Windows-1254 with every Turkish letter.
/// A byte the code page does not define is refused on the file, never read as
/// a replacement character.
#[test]
fn a_windows_1254_file_keeps_every_turkish_letter_and_refuses_a_bad_byte() {
    // turkish-on-purpose: Windows-1254 must preserve all twelve letters below.
    let bytes = b"code,name\nT-1,\xE7\xF0\xFD\xF6\xFE\xFC \xC7\xD0\xDD\xD6\xDE\xDC\n";
    let sheet = import::parse(bytes).expect("a Windows-1254 file");
    assert_eq!(sheet.encoding, "windows-1254");
    assert_eq!(sheet.headers, ["code", "name"]);
    // turkish-on-purpose: the letters windows-1254 has and Latin-1 has not
    assert_eq!(
        sheet.rows,
        vec![(2, vec!["T-1".to_string(), "çğıöşü ÇĞİÖŞÜ".to_string()])]
    );

    // 0x81 is one of the positions Windows-1254 leaves undefined.
    let invalid = b"code,name\nT-2,bad\x81\n";
    let why = import::parse(invalid).expect_err("a byte the code page does not define");
    assert_eq!(why.code, "imports.not_text");
    assert_eq!(why.field.as_deref(), Some("file"));
}

/// A binary workbook is read through the same check and the same load as a
/// CSV: the first sheet, or one named, and the job keeps the name so a later
/// step reads the same one.
#[tokio::test]
async fn a_workbook_loads_through_the_same_form_as_a_csv() -> Result<()> {
    use rust_xlsxwriter::Workbook;

    let world = World::new("workbook").await?;
    let owner = world.as_("owner").await?;
    let mut workbook = Workbook::new();
    let people = workbook.add_worksheet();
    people.set_name("People").expect("a sheet name");
    people.write_string(0, 0, "code").expect("a header");
    people.write_string(0, 1, "name").expect("a header");
    people.write_string(1, 0, "P-1").expect("a cell");
    people.write_string(1, 1, "First sheet").expect("a cell");
    let notes = workbook.add_worksheet();
    notes.set_name("Notes").expect("a sheet name");
    notes.write_string(0, 0, "code").expect("a header");
    notes.write_string(0, 1, "name").expect("a header");
    notes.write_string(1, 0, "N-1").expect("a cell");
    notes.write_string(1, 1, "Second sheet").expect("a cell");
    let bytes = workbook.save_to_buffer().expect("a workbook");
    let file = world
        .upload_bytes(
            &owner,
            "things.xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            bytes,
        )
        .await?;

    let started = world
        .registry
        .call(
            &owner,
            "imports.start",
            serde_json::json!({ "file": file, "action": "things.create", "sheet": "Notes" }),
        )
        .await?;
    assert_eq!(started["encoding"], "xlsx");
    assert_eq!(started["sheet"], "Notes");
    let id = id_of(&started);
    let done = world.commit(&owner, &id).await?;
    assert_eq!(done["done"], 1, "{done}");
    assert_eq!(world.things().await?, vec!["N-1".to_string()]);
    let job = xlarge_platform::import::job(&world.handle, &id).await?;
    assert_eq!(job.sheet.as_deref(), Some("Notes"));

    // A sheet nobody has is refused, and the file is not touched.
    let other = world
        .upload_bytes(
            &owner,
            "again.xlsx",
            "application/octet-stream",
            a_workbook_bytes("X-2"),
        )
        .await?;
    let refused = world
        .registry
        .call(
            &owner,
            "imports.start",
            serde_json::json!({ "file": other, "action": "things.create", "sheet": "Nowhere" }),
        )
        .await
        .expect_err("no such sheet");
    assert_eq!(refused.code, "imports.no_such_sheet");
    Ok(())
}

fn a_workbook_bytes(code: &str) -> Vec<u8> {
    use rust_xlsxwriter::Workbook;
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.write_string(0, 0, "code").expect("a header");
    sheet.write_string(0, 1, "name").expect("a header");
    sheet.write_string(1, 0, code).expect("a cell");
    sheet.write_string(1, 1, "Somewhere").expect("a cell");
    workbook.save_to_buffer().expect("a workbook")
}

/// **A gated row waits, and is counted as waiting** (review of 2026-12-26,
/// 07:35): with the form's own write behind an approval, a row loaded has
/// stored nothing. It is not done, it is not sent again, and once somebody
/// decides it counts as what the decision made of it.
#[tokio::test]
async fn a_row_that_asks_for_an_approval_waits_and_is_not_done() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let second = world.as_("second").await?;
    world
        .handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'action:things.create', from_amount = 0dec,
                 steps = ['manager']",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let file = world
        .upload(&manager, "two.csv", "code,name\nW-1,One\nW-2,Two\n")
        .await?;
    let started = world
        .registry
        .call(
            &manager,
            "imports.start",
            serde_json::json!({ "file": file, "action": "things.create", "partial": true }),
        )
        .await?;
    let id = id_of(&started);
    let counts = |job: &serde_json::Value| {
        ["awaitingApproval", "done", "failed", "waiting", "unknown"].map(|key| job[key].as_i64())
    };
    for _ in 0..2 {
        let job = world.commit(&manager, &id).await?;
        assert_eq!(
            counts(&job),
            [Some(2), Some(0), Some(0), Some(0), Some(0)],
            "{job}"
        );
        assert!(job["rejectedFile"].is_null(), "nothing was refused: {job}");
    }
    assert!(world.things().await?.is_empty());
    let problems = async || {
        let input = serde_json::json!({ "job": id });
        let answer = world
            .registry
            .call(&manager, "imports.problems", input)
            .await?;
        let rows = answer["rows"].as_array().expect("rows").clone();
        Ok::<_, AppError>(
            rows.iter()
                .map(|row| (row["state"].clone(), row["code"].clone()))
                .collect::<Vec<_>>(),
        )
    };
    let waits = (
        serde_json::json!("approval"),
        serde_json::json!("imports.waits_approval"),
    );
    assert_eq!(problems().await?, vec![waits.clone(), waits]);
    let page = world
        .registry
        .call(&manager, "imports.problems", serde_json::json!({"job":id}))
        .await?;
    assert_eq!(page["awaitingApproval"], true);

    for decision in ["approved", "rejected"] {
        let inbox = world
            .registry
            .call(&second, "approvals.inbox", serde_json::json!({}))
            .await?;
        world
            .registry
            .call(
                &second,
                "approvals.decide",
                serde_json::json!({
                    "step": inbox["rows"][0]["id"], "decision": decision, "reason": "So",
                }),
            )
            .await?;
    }
    assert_eq!(world.things().await?.len(), 1);
    let job = world.commit(&manager, &id).await?;
    assert_eq!(
        counts(&job),
        [Some(0), Some(1), Some(1), Some(0), Some(0)],
        "{job}"
    );
    let left = problems().await?;
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].0, "failed");
    Ok(())
}

/// **A row refused after the load is handed back like any other** (review of
/// 2026-12-26, 16:23): with a load stopped at each row and carried on, the row
/// whose approval was refused is the first page of what did not go in, where
/// the one that went in took its place, and it is in the file handed back.
#[tokio::test]
async fn a_row_refused_after_the_load_is_on_the_first_page_and_in_the_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let second = world.as_("second").await?;
    world
        .handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'action:things.create', from_amount = 0dec,
                 steps = ['manager']",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let file = world
        .upload(&manager, "two.csv", "code,name\nW-1,One\nW-2,Two\n")
        .await?;
    let call = async |who: &Ctx, action: &str, input: serde_json::Value| {
        world.registry.call(who, action, input).await
    };
    let start = serde_json::json!({
        "file": file, "action": "things.create", "partial": true, "language": "en",
    });
    let id = id_of(&call(&manager, "imports.start", start).await?);
    for left in [1, 0] {
        let one = serde_json::json!({ "id": id, "limit": 1 });
        let job = call(&manager, "imports.commit", one).await?;
        assert_eq!(job["waiting"], left, "{job}");
    }
    for decision in ["approved", "rejected"] {
        let inbox = call(&second, "approvals.inbox", serde_json::json!({})).await?;
        let step = inbox["rows"][0]["id"].clone();
        let said = serde_json::json!({ "step": step, "decision": decision, "reason": "So" });
        call(&second, "approvals.decide", said).await?;
    }
    let refused = if world.things().await? == ["W-1"] {
        "W-2,Two"
    } else {
        "W-1,One"
    };
    let first = serde_json::json!({ "job": id, "limit": 1 });
    let page = call(&manager, "imports.problems", first).await?;
    assert_eq!(page["rows"].as_array().map(Vec::len), Some(1), "{page}");
    assert_eq!(page["rows"][0]["code"], "imports.not_approved", "{page}");
    assert!(page["nextCursor"].is_null(), "{page}");

    let job = world.commit(&manager, &id).await?;
    let rejected = job["rejectedFile"].as_str().expect("a file handed back");
    let (_, bytes) = files::read(&world.handle, &world.store, rejected).await?;
    let text = String::from_utf8(bytes).expect("UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "a header and the refused row: {text}");
    assert!(lines[1].starts_with(refused), "{text}");
    assert!(
        files::read(&world.handle, &world.store, &file)
            .await
            .is_err(),
        "the file goes once nothing waits"
    );
    Ok(())
}

/// **What one company decided is not told to another** (review of 2026-12-26,
/// 16:55). A load is the workspace's, and each row asked in the company of the
/// person who loaded it: a manager of the second company, whose inbox is empty,
/// was told that the first one had refused a row. To them it waits still, in the
/// problems, the counts and the list, and the file handed back is not theirs. An
/// old request without a company is the first company's.
#[tokio::test]
async fn another_company_is_not_told_what_became_of_a_row() -> Result<()> {
    told_to_its_own_company_alone(false).await
}

#[tokio::test]
async fn an_old_request_is_told_to_the_first_company_alone() -> Result<()> {
    told_to_its_own_company_alone(true).await
}

async fn told_to_its_own_company_alone(old: bool) -> Result<()> {
    let world = World::new("acme").await?;
    let query = async |sql: &str| {
        let done = world.handle.conn().query(sql).await;
        done.and_then(|response| response.check())
            .map_err(AppError::from)
            .map(|_| ())
    };
    query(
        "CREATE company:south SET name = 'South';
         CREATE approval_policy SET subject = 'action:things.create', from_amount = 0dec,
             steps = ['manager']",
    )
    .await?;
    for (who, company) in [("manager", "the"), ("second", "the"), ("operator", "south")] {
        let context = world.as_(who).await?;
        identity::add_company_member(&world.handle, company, &context.principal().user).await?;
    }
    query("UPDATE app_user SET role = 'manager' WHERE email = 'operator@example.com'").await?;
    let manager = world.as_("manager").await?;
    let second = world.as_("second").await?;
    let south = world.as_("operator").await?;
    assert_eq!(south.companies(), ["south"]);
    let call = async |who: &Ctx, action: &str, input: serde_json::Value| {
        world.registry.call(who, action, input).await
    };
    let file = world
        .upload(&manager, "two.csv", "code,name\nW-1,One\nW-2,Two\n")
        .await?;
    let start = serde_json::json!({
        "file": file, "action": "things.create", "partial": true, "language": "en",
    });
    let id = id_of(&call(&manager, "imports.start", start).await?);
    world.commit(&manager, &id).await?;
    if old {
        query("UPDATE approval_request SET company = NONE").await?;
    }
    for decision in ["approved", "rejected"] {
        let inbox = call(&second, "approvals.inbox", serde_json::json!({})).await?;
        let step = inbox["rows"][0]["id"].clone();
        let said = serde_json::json!({ "step": step, "decision": decision, "reason": "So" });
        call(&second, "approvals.decide", said).await?;
    }
    let done = world.commit(&manager, &id).await?;
    assert!(done["rejectedFile"].is_string(), "{done}");

    let empty = call(&south, "approvals.inbox", serde_json::json!({})).await?;
    assert_eq!(empty["rows"].as_array().map(Vec::len), Some(0));
    for (who, codes, counts, handed_back) in [
        (&manager, vec!["imports.not_approved"], [0, 1, 1], true),
        (&south, vec!["imports.waits_approval"; 2], [2, 0, 0], false),
    ] {
        let about = serde_json::json!({ "job": id });
        let problems = call(who, "imports.problems", about.clone()).await?;
        let rows = problems["rows"].as_array().expect("rows");
        let said: Vec<_> = rows.iter().filter_map(|row| row["code"].as_str()).collect();
        assert_eq!(said, codes, "{problems}");
        assert_eq!(problems["rejectedFile"].is_string(), handed_back);
        let list = call(who, "imports.list", serde_json::json!({})).await?;
        let again = world.commit(who, &id).await?;
        for job in [&list["rows"][0], &again] {
            let found = ["awaitingApproval", "done", "failed"].map(|key| job[key].as_i64());
            assert_eq!(found, counts.map(Some), "{job}");
            assert_eq!(job["rejectedFile"].is_string(), handed_back, "{job}");
        }
        let printed = call(who, "imports.rejected", about).await;
        assert_eq!(printed.is_ok(), handed_back, "{printed:?}");
    }
    Ok(())
}

/// The same for a write sent again with its key, which is also how a card asks,
/// and at every step of the way: the approval the write asked for next may be
/// another company's.
#[tokio::test]
async fn a_repeat_is_not_told_what_another_company_decided() -> Result<()> {
    use xlarge_platform::registry::Became;
    let world = World::new("acme").await?;
    let query = async |sql: &str| {
        let done = world.handle.conn().query(sql).await;
        done.and_then(|response| response.check())
            .map_err(AppError::from)
            .map(|_| ())
    };
    query(
        "CREATE company:south SET name = 'South';
         CREATE approval_policy SET subject = 'action:things.create', from_amount = 0dec,
             steps = ['manager']",
    )
    .await?;
    for who in ["manager", "second"] {
        let context = world.as_(who).await?;
        identity::add_company_member(&world.handle, "the", &context.principal().user).await?;
    }
    let manager = world.as_("manager").await?;
    let press = async |key: &'static str| {
        let input = serde_json::json!({ "code": key, "name": "One" });
        let action = "things.create";
        xlarge_platform::once::dispatch(&world.registry, &manager, action, input, Some(key)).await
    };
    // A request is changed before it is decided: the table holds it afterwards.
    let decided = async |company: &str, key: &'static str| -> Result<(Became, String)> {
        let request = press(key).await?.approval.expect("a request");
        query(&format!(
            "UPDATE approval_request:⟨{request}⟩ SET company = company:{company};
             UPDATE approval_request:⟨{request}⟩ SET state = 'rejected'"
        ))
        .await?;
        Ok((press(key).await?.became, request))
    };
    let (ours, refused_here) = decided("the", "ours").await?;
    let (theirs, refused_there) = decided("south", "theirs").await?;
    assert_eq!((ours, theirs), (Became::Refused, Became::Waiting));
    for (key, next, became) in [
        ("then-ours", refused_here, Became::Refused),
        ("then-theirs", refused_there, Became::Waiting),
    ] {
        let request = press(key).await?.approval.expect("a request");
        query(&format!(
            "UPDATE approval_request:⟨{request}⟩ SET state = 'approved';
             UPDATE approval_request:⟨{request}⟩ SET ran = 'waiting', written = '{next}'"
        ))
        .await?;
        assert_eq!(press(key).await?.became, became, "{key}");
    }
    Ok(())
}

#[tokio::test]
async fn withdrawing_every_row_releases_the_file() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    world.handle.conn().query("CREATE approval_policy SET subject='action:things.create', from_amount=0dec, steps=['manager']").await?.check()?;
    let start = async || {
        let file = world
            .upload(&manager, "again.csv", "code,name\nW-1,One\n")
            .await?;
        world
            .registry
            .call(
                &manager,
                "imports.start",
                serde_json::json!({"file":file,"action":"things.create","partial":true}),
            )
            .await
    };
    let id = id_of(&start().await?);
    world.commit(&manager, &id).await?;
    let steps: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_step")
        .await?
        .take(0)?;
    world
        .registry
        .call(
            &manager,
            "approvals.decide",
            serde_json::json!({"step":steps[0],"decision":"rejected"}),
        )
        .await?;
    assert_ne!(id_of(&start().await?), id);
    Ok(())
}

/// **The same stored file is chosen again**, not a copy of it: the load that was
/// handed back lets go of it without taking it from the one that starts now.
/// That one loads from it, and the file goes when it is done.
#[tokio::test]
async fn a_stored_file_is_chosen_again_after_its_load_was_handed_back() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    world.handle.conn().query("CREATE approval_policy SET subject='action:things.create', from_amount=0dec, steps=['manager']").await?.check()?;
    let file = world
        .upload(&manager, "again.csv", "code,name\nW-1,One\n")
        .await?;
    let call = async |action: &str, input: serde_json::Value| {
        world.registry.call(&manager, action, input).await
    };
    let start = || serde_json::json!({"file":file,"action":"things.create","partial":true});
    let first = id_of(&call("imports.start", start()).await?);
    world.commit(&manager, &first).await?;
    let steps: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_step")
        .await?
        .take(0)?;
    call(
        "approvals.decide",
        serde_json::json!({"step":steps[0],"decision":"rejected"}),
    )
    .await?;
    world
        .handle
        .conn()
        .query("DELETE approval_policy")
        .await?
        .check()?;
    // A start that is refused does not cost the file either.
    let mut wrong = start();
    wrong["language"] = "xx".into();
    let refused = call("imports.start", wrong).await.expect_err("no language");
    assert_eq!(refused.code, "imports.unknown_language");

    let second = id_of(&call("imports.start", start()).await?);
    assert_ne!(second, first);
    files::get(&world.handle, &file)
        .await
        .expect("the file the second load reads");
    let done = world.commit(&manager, &second).await?;
    assert_eq!(done["done"], 1, "{done}");
    assert_eq!(world.things().await?, ["W-1"]);
    assert_eq!(
        files::get(&world.handle, &file)
            .await
            .expect_err("the file once the second load is done")
            .code,
        "files.not_found"
    );
    Ok(())
}

/// Giving the load up does not keep the file either, before or after the last
/// row was withdrawn. While one row still waits, it does.
#[tokio::test]
async fn a_load_given_up_and_withdrawn_releases_the_file() -> Result<()> {
    for given_up_first in [false, true] {
        let world = World::new("acme").await?;
        let manager = world.as_("manager").await?;
        world.handle.conn().query("CREATE approval_policy SET subject='action:things.create', from_amount=0dec, steps=['manager']").await?.check()?;
        let start = async || {
            let file = world
                .upload(&manager, "again.csv", "code,name\nW-1,One\nW-2,Two\n")
                .await?;
            world
                .registry
                .call(
                    &manager,
                    "imports.start",
                    serde_json::json!({"file":file,"action":"things.create","partial":true}),
                )
                .await
        };
        let id = id_of(&start().await?);
        world.commit(&manager, &id).await?;
        let steps: Vec<String> = world
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM approval_step ORDER BY id")
            .await?
            .take(0)?;
        assert_eq!(steps.len(), 2);
        let cancel = async || {
            world
                .registry
                .call(&manager, "imports.cancel", serde_json::json!({"id":id}))
                .await
        };
        if given_up_first {
            cancel().await?;
        }
        for step in &steps {
            let held = start().await.expect_err("a row still waits");
            assert_eq!(held.code, "imports.already_loaded");
            world
                .registry
                .call(
                    &manager,
                    "approvals.decide",
                    serde_json::json!({"step":step,"decision":"rejected"}),
                )
                .await?;
        }
        if !given_up_first {
            cancel().await?;
        }
        assert_ne!(
            id_of(&start().await?),
            id,
            "given up first: {given_up_first}"
        );
    }
    Ok(())
}
