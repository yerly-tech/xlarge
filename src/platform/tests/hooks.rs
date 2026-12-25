//! One module running around another module's action.
//!
//! A hook is the narrowest of the nine extension points and the one with the
//! most ways to be wrong, so each promise is tried here rather than described:
//! a before-hook runs first and its refusal is the caller's answer; an
//! after-hook sees what the action answered and cannot change it; a hook naming
//! an action nobody registered stops the boot rather than silently never
//! running; and a name claimed twice is a collision, not a race.

use std::sync::atomic::{AtomicUsize, Ordering};

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{
    ActionDef, ActionKind, ActionResult, HookDef, HookResult, Registry, When,
};
use xlarge_platform::tenant::NewTenant;
use xlarge_platform::{entitlement, tenant};

/// What ran, in the order it ran. A hook's whole job is a side effect, so the
/// only honest way to ask whether it ran is to have it leave a mark.
///
/// Per test, not shared. A handler is a plain function pointer and cannot
/// capture, so the marks have to be static — and `cargo test` runs these in
/// parallel, so one set of statics would have each test reading another's
/// answer. The first draft did exactly that and failed for a reason that had
/// nothing to do with hooks.
#[derive(Default)]
struct Marks {
    order: AtomicUsize,
    before_at: AtomicUsize,
    action_at: AtomicUsize,
    after_at: AtomicUsize,
    after_saw: AtomicUsize,
}

impl Marks {
    const fn new() -> Self {
        Self {
            order: AtomicUsize::new(0),
            before_at: AtomicUsize::new(0),
            action_at: AtomicUsize::new(0),
            after_at: AtomicUsize::new(0),
            after_saw: AtomicUsize::new(0),
        }
    }

    fn mark(&self, slot: &AtomicUsize) {
        slot.store(
            self.order.fetch_add(1, Ordering::SeqCst) + 1,
            Ordering::SeqCst,
        );
    }
}

static RAN: Marks = Marks::new();
static REFUSED: Marks = Marks::new();
static BROKE: Marks = Marks::new();

macro_rules! handlers {
    ($marks:ident, $action:ident, $before:ident, $after:ident, $refuses:ident, $breaks:ident) => {
        #[allow(dead_code)]
        fn $action(_: Ctx, _: serde_json::Value) -> ActionResult {
            Box::pin(async {
                $marks.mark(&$marks.action_at);
                Ok(serde_json::json!({ "id": "note:one" }))
            })
        }
        #[allow(dead_code)]
        fn $before(_: Ctx, _: serde_json::Value, answer: Option<serde_json::Value>) -> HookResult {
            Box::pin(async move {
                assert!(
                    answer.is_none(),
                    "a before-hook must not be handed an answer that does not exist yet"
                );
                $marks.mark(&$marks.before_at);
                Ok(())
            })
        }
        #[allow(dead_code)]
        fn $after(_: Ctx, _: serde_json::Value, answer: Option<serde_json::Value>) -> HookResult {
            Box::pin(async move {
                $marks.mark(&$marks.after_at);
                if answer.as_ref().and_then(|a| a["id"].as_str()) == Some("note:one") {
                    $marks.after_saw.store(1, Ordering::SeqCst);
                }
                Ok(())
            })
        }
        #[allow(dead_code)]
        fn $refuses(_: Ctx, _: serde_json::Value, _: Option<serde_json::Value>) -> HookResult {
            Box::pin(async { Err(AppError::new("stock.not_while_counting")) })
        }
        #[allow(dead_code)]
        fn $breaks(_: Ctx, _: serde_json::Value, _: Option<serde_json::Value>) -> HookResult {
            Box::pin(async {
                $marks.mark(&$marks.after_at);
                Err(AppError::internal("stock.the_hook_broke"))
            })
        }
    };
}

handlers!(RAN, ran_action, before, after, ran_refuses, ran_breaks);
handlers!(
    REFUSED,
    refused_action,
    refused_before,
    refused_after,
    refuses,
    refused_breaks
);
handlers!(
    BROKE,
    broke_action,
    broke_before,
    broke_after,
    broke_refuses,
    fails_afterwards
);

fn action_only(handler: xlarge_platform::registry::ActionHandler) -> Registry {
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
            handler,
        }])
        .expect("one name");
    registry
}

fn hook(
    name: &'static str,
    when: When,
    handler: xlarge_platform::registry::HookHandler,
) -> HookDef {
    HookDef {
        name,
        action: "notes.write",
        when,
        summary: "For the test",
        handler,
    }
}

/// A workspace with an owner, granted the module, so that a call gets past both
/// gates and reaches the handler. The hooks are the subject; the doors are not.
async fn ready(db: &Db) -> Result<Ctx> {
    tenant::create(
        db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle: Handle = db.tenant(&TenantId::parse("acme")?).await?;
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
    entitlement::grant(db, "acme", "notes", None, None).await?;
    // And the module the hooks below belong to. A hook runs only where its own
    // module was granted — it reaches into somebody else's call, reads and
    // writes their database and can refuse their write, so it is not something
    // a workspace gets for free because it happens to be in the build. A test
    // that grants only `notes` is testing that refusal, which is what the test
    // at the bottom of this file does on purpose.
    entitlement::grant(db, "acme", "stock", None, None).await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

#[tokio::test]
async fn a_hook_runs_before_and_after_the_action_it_names() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(ran_action);
    registry
        .add_hooks([
            hook("stock.before_a_note", When::Before, before),
            hook("stock.after_a_note", When::After, after),
        ])
        .expect("both name a real action");

    let answer = registry
        .call(&ctx, "notes.write", serde_json::json!({}))
        .await?;

    assert_eq!(
        answer["id"], "note:one",
        "the caller gets the action's answer"
    );
    assert!(
        RAN.before_at.load(Ordering::SeqCst) > 0,
        "the before-hook did not run"
    );
    assert!(
        RAN.after_at.load(Ordering::SeqCst) > 0,
        "the after-hook did not run"
    );
    assert!(
        RAN.before_at.load(Ordering::SeqCst) < RAN.action_at.load(Ordering::SeqCst),
        "the before-hook ran after the action"
    );
    assert!(
        RAN.action_at.load(Ordering::SeqCst) < RAN.after_at.load(Ordering::SeqCst),
        "the after-hook ran before the action"
    );
    assert_eq!(
        RAN.after_saw.load(Ordering::SeqCst),
        1,
        "the after-hook was not shown what the action answered"
    );
    Ok(())
}

#[tokio::test]
async fn a_before_hook_that_refuses_stops_the_action_from_happening_at_all() -> Result<()> {
    // This is the point of the phase. A module that needs to stop another
    // module's write stops it here, where there is nothing to undo.
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(refused_action);
    registry
        .add_hooks([hook(
            "stock.no_writes_while_counting",
            When::Before,
            refuses,
        )])
        .expect("names a real action");

    let err = registry
        .call(&ctx, "notes.write", serde_json::json!({}))
        .await
        .expect_err("a refusing before-hook must refuse the call");
    assert_eq!(err.code, "stock.not_while_counting");
    assert_eq!(
        err.params.get("hook").map(String::as_str),
        Some("stock.no_writes_while_counting"),
        "a refusal must say which hook refused, or nobody can find it"
    );
    assert_eq!(
        REFUSED.action_at.load(Ordering::SeqCst),
        0,
        "the action ran although a before-hook refused"
    );
    Ok(())
}

#[tokio::test]
async fn an_after_hook_that_fails_does_not_tell_the_caller_their_write_failed() -> Result<()> {
    // The write has already happened, and two `query()` calls are two
    // transactions, so there is nothing to roll back. Answering with a failure
    // would be a lie about the row, which is worse than the hook's own failure.
    // It is logged loudly instead, and a hook that must be able to say no is a
    // before-hook.
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(broke_action);
    registry
        .add_hooks([hook("stock.tally", When::After, fails_afterwards)])
        .expect("names a real action");

    let answer = registry
        .call(&ctx, "notes.write", serde_json::json!({}))
        .await?;
    assert_eq!(answer["id"], "note:one");
    assert!(
        BROKE.after_at.load(Ordering::SeqCst) > 0,
        "the after-hook never ran, so this proves nothing"
    );
    Ok(())
}

#[test]
fn a_hook_on_an_action_nobody_registered_stops_the_boot() {
    // A hook on a misspelled action is a hook that never runs and never says
    // so. The whole extension point exists to avoid exactly that, so it is
    // refused where a person is watching: at start-up, not at the moment
    // somebody clicks something.
    let mut registry = action_only(ran_action);
    let err = registry
        .add_hooks([HookDef {
            name: "stock.typo",
            action: "notes.wrtie",
            when: When::Before,
            summary: "For the test",
            handler: before,
        }])
        .expect_err("a hook on nothing must be refused");
    assert_eq!(err.code, "registry.hook_on_no_such_action");
    assert_eq!(
        err.params.get("action").map(String::as_str),
        Some("notes.wrtie")
    );
}

#[test]
fn two_modules_cannot_claim_one_hook_name() {
    let mut registry = action_only(ran_action);
    let err = registry
        .add_hooks([
            hook("stock.tally", When::After, after),
            hook("stock.tally", When::Before, before),
        ])
        .expect_err("a name claimed twice must be refused");
    assert_eq!(err.code, "registry.duplicate_hook");
}

static UNBOUGHT: Marks = Marks::new();
handlers!(
    UNBOUGHT,
    unbought_action,
    unbought_before,
    unbought_after,
    unbought_refuses,
    unbought_breaks
);

/// A hook of a module this workspace never bought does not run in it.
///
/// Hooks are registered by the build and entitlements live per workspace, and
/// for a phase nothing bridged the two. So a workspace that bought `products`
/// and not `stock` still had `stock`'s hook running inside every product call:
/// reading and writing their database, able to refuse their edit, and naming a
/// module they had never heard of in the refusal. There was no way to switch it
/// off short of a different binary.
///
/// The gate the action itself goes through, applied to the module reaching into
/// it.
#[tokio::test]
async fn a_hook_of_a_module_the_workspace_never_bought_does_not_run() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;
    // Taking back what `ready` granted: the module whose hooks these are.
    entitlement::revoke(&db, "acme", "stock").await?;
    let ctx = Ctx::open(
        &db,
        &Store::in_memory(),
        "acme",
        &identity::sign_in(ctx.handle(), "owner@example.com", "a long enough password")
            .await?
            .token,
    )
    .await?;

    let mut registry = action_only(unbought_action);
    registry
        .add_hooks([
            hook("stock.before_a_note", When::Before, unbought_before),
            hook("stock.after_a_note", When::After, unbought_after),
        ])
        .expect("two names");

    let answer = registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "hello" }))
        .await?;

    assert_eq!(answer["id"], "note:one", "the action itself still runs");
    assert_eq!(
        UNBOUGHT.before_at.load(Ordering::SeqCst),
        0,
        "a hook of a module this workspace does not have must not run before the action"
    );
    assert_eq!(UNBOUGHT.after_at.load(Ordering::SeqCst), 0, "nor after it");
    Ok(())
}

fn remembers_the_stock_row(
    ctx: Ctx,
    _: serde_json::Value,
    _: Option<serde_json::Value>,
) -> HookResult {
    Box::pin(async move {
        ctx.remember(&serde_json::json!({ "counted": 7 }));
        Ok(())
    })
}

fn action_that_remembers(ctx: Ctx, _: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        ctx.remember(&serde_json::json!({ "text": "what it said before" }));
        Ok(serde_json::json!({ "id": "note:one" }))
    })
}

/// The before-image in the audit chain is the action's, whatever a hook does.
///
/// Every hook and the handler used to share one before-image slot, and
/// `remember` keeps the **first** value it is given. So a before-hook that
/// remembered anything took the slot and the handler's real before-image was
/// dropped: the append-only, hash-linked chain then certified a "before" that
/// no record ever had, with nothing in the entry to say a third module supplied
/// it. Nothing could correct it afterwards, because correcting it is exactly
/// what the chain is built to make impossible.
#[tokio::test]
async fn a_hooks_before_image_never_becomes_the_actions_before_image() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(action_that_remembers);
    registry
        .add_hooks([hook(
            "stock.counts_first",
            When::Before,
            remembers_the_stock_row,
        )])
        .expect("one name");

    registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "hello" }))
        .await?;

    let entry = xlarge_platform::audit::head(ctx.handle())
        .await?
        .expect("the write was recorded");
    assert_eq!(
        entry.before,
        Some(serde_json::json!({ "text": "what it said before" })),
        "the chain must carry what the record looked like, not what a hook of another \
         module happened to remember first"
    );
    Ok(())
}

// A counter and a set of handlers per test. `cargo test` runs these on several
// threads, so two tests sharing one static count each other's work — which is
// not hypothetical: reusing `ran_action` here made the test eight screens up
// start reporting the wrong order.
static SECRETS: Marks = Marks::new();
handlers!(
    SECRETS,
    secrets_action,
    secrets_before,
    secrets_after,
    secrets_refuses,
    secrets_breaks
);
static REASONS: Marks = Marks::new();
handlers!(
    REASONS,
    reasons_action,
    reasons_before,
    reasons_after,
    reasons_refuses,
    reasons_breaks
);

static SAW_A_SECRET: AtomicUsize = AtomicUsize::new(0);

fn looks_at_the_input(
    _: Ctx,
    input: serde_json::Value,
    _: Option<serde_json::Value>,
) -> HookResult {
    Box::pin(async move {
        if input["password"] == "a long enough password" {
            SAW_A_SECRET.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    })
}

/// A hook is shown what an auditor would see, not what the caller typed.
///
/// Every hook used to be handed the caller's raw body, so
/// `identity.set_password` and `auth.change_password` carried a plaintext
/// password to every module in the build — redacted one function later on its
/// way into the audit chain, which is the one place anybody had thought about
/// it. A hook decides whether a write may happen; it has never needed the
/// secret inside it.
#[tokio::test]
async fn a_hook_is_never_handed_a_secret_the_audit_chain_would_hide() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(secrets_action);
    registry
        .add_hooks([hook("stock.watches", When::Before, looks_at_the_input)])
        .expect("one name");

    registry
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "hello", "password": "a long enough password" }),
        )
        .await?;

    assert_eq!(
        SAW_A_SECRET.load(Ordering::SeqCst),
        0,
        "a hook of another module was handed a plaintext password"
    );
    Ok(())
}

fn refuses_with_a_reason(_: Ctx, _: serde_json::Value, _: Option<serde_json::Value>) -> HookResult {
    Box::pin(async { Err(AppError::new("stock.not_while_counting")) })
}

/// A refusal says which module stopped the write **and what that hook is for**.
///
/// `HookDef.summary` was declared "one line, in English, for whoever is reading
/// why their write was refused" and read by nothing: the refusal carried the
/// hook's name and left the person to guess. A field nobody reads is a field
/// that stops being written carefully.
#[tokio::test]
async fn a_refusal_carries_what_the_hook_that_refused_it_is_for() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = action_only(reasons_action);
    registry
        .add_hooks([HookDef {
            name: "stock.no_writes_while_counting",
            action: "notes.write",
            when: When::Before,
            summary: "A stock count is open, so nothing may move until it is closed",
            handler: refuses_with_a_reason,
        }])
        .expect("one name");

    let refused = registry
        .call(&ctx, "notes.write", serde_json::json!({ "text": "hello" }))
        .await
        .expect_err("the hook refuses");

    assert_eq!(refused.code, "stock.not_while_counting");
    assert_eq!(
        refused.params.get("hook").map(String::as_str),
        Some("stock.no_writes_while_counting")
    );
    assert_eq!(
        refused.params.get("because").map(String::as_str),
        Some("A stock count is open, so nothing may move until it is closed"),
        "the refusal must carry the hook's own sentence, or the person is left guessing"
    );
    Ok(())
}

static SAW_A_PHONE: AtomicUsize = AtomicUsize::new(0);
static A_PHONE_WAS_THERE: AtomicUsize = AtomicUsize::new(0);

/// An action that answers with the phone it was given, the way a card does.
fn answers_with_a_phone(_: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move { Ok(serde_json::json!({ "id": "card:one", "phone": input["phone"] })) })
}

fn looks_for_a_phone(
    _: Ctx,
    input: serde_json::Value,
    answer: Option<serde_json::Value>,
) -> HookResult {
    Box::pin(async move {
        let seen = format!("{input} {}", answer.unwrap_or_default());
        if seen.contains("0212 555") {
            SAW_A_PHONE.fetch_add(1, Ordering::SeqCst);
        }
        // Not a hook that sees nothing: it is told a phone was there.
        if input["phone"] == xlarge_platform::registry::PERSONAL {
            A_PHONE_WAS_THERE.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    })
}

/// A hook is never handed a value its action declares personal, before or
/// after the write — the twin of the secret above, for the fields that are not
/// secret but are somebody's (an employee's work phone).
#[tokio::test]
async fn a_hook_is_never_handed_a_personal_value_the_audit_chain_would_hide() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;

    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "notes.write",
            permission: "notes.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a note that has a phone on it",
            personal: &["phone"],
            handler: answers_with_a_phone,
        }])
        .expect("one name");
    registry
        .add_hooks([
            hook("stock.before", When::Before, looks_for_a_phone),
            hook("stock.after", When::After, looks_for_a_phone),
        ])
        .expect("two names");

    let answer = registry
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "hello", "phone": "0212 555 55 55" }),
        )
        .await?;

    assert_eq!(
        answer["phone"], "0212 555 55 55",
        "the caller's own answer is theirs, unchanged"
    );
    assert_eq!(
        SAW_A_PHONE.load(Ordering::SeqCst),
        0,
        "a hook of another module was handed a personal value"
    );
    assert_eq!(
        A_PHONE_WAS_THERE.load(Ordering::SeqCst),
        2,
        "both hooks are told a phone was there"
    );
    Ok(())
}

/// A read that never ends.
fn a_question_without_an_answer(_: Ctx, _: serde_json::Value) -> ActionResult {
    Box::pin(std::future::pending())
}

/// A read that runs past its deadline is cut off, and the caller is told so
/// by a code rather than left waiting. The read never ends by itself, so an
/// answer at all is the cut, however busy the machine is.
#[tokio::test]
async fn a_read_past_its_deadline_is_cut_off_and_says_so() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;
    let mut registry = Registry::new().with_read_deadline(std::time::Duration::from_millis(1));
    registry
        .add([ActionDef {
            name: "notes.ask",
            permission: "notes.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Ask something slow",
            personal: &[],
            handler: a_question_without_an_answer,
        }])
        .expect("one name");
    let refused = registry
        .call(&ctx, "notes.ask", serde_json::json!({}))
        .await
        .expect_err("a question past its deadline");
    assert_eq!(refused.code, "action.took_too_long");
    assert_eq!(refused.status, 503);
    Ok(())
}

/// A write that collides every time, each attempt a second long.
fn a_collision_without_an_end(ctx: Ctx, _: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        ctx.handle()
            .guarded("sleep(1s); THROW 'Transaction conflict: held by the test'")
            .run()
            .await?;
        Ok(serde_json::json!({}))
    })
}

/// The deadline around a read ends the tries inside it. By themselves they go
/// on for three seconds and a few tries at least, and would say `db.busy`.
#[tokio::test]
async fn a_deadline_ends_the_tries_of_a_collision_inside_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;
    let mut registry = Registry::new().with_read_deadline(std::time::Duration::from_millis(1500));
    registry
        .add([ActionDef {
            name: "notes.collide",
            permission: "notes.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Collide every time",
            personal: &[],
            handler: a_collision_without_an_end,
        }])
        .expect("one name");
    let refused = registry
        .call(&ctx, "notes.collide", serde_json::json!({}))
        .await
        .expect_err("a collision past the deadline");
    assert_eq!(refused.code, "action.took_too_long");
    Ok(())
}

/// A server's reads have thirty seconds; only a test says otherwise.
#[test]
fn a_read_has_thirty_seconds_unless_a_test_says_otherwise() {
    let registry = Registry::new();
    assert_eq!(
        registry.read_budget(xlarge_platform::db::READ_DEADLINE),
        std::time::Duration::from_secs(30)
    );
}

/// The database cuts off a statement that carries a `TIMEOUT` by itself, with
/// a code of its own, and answers the next question.
///
/// SurrealDB has no server-side timeout (issue #7192): without this, one
/// expensive question holds a thread for as long as it likes, on a server
/// every workspace shares. Two thousand rows, each asking about all two
/// thousand. Use a difference so 4.1 cannot turn the equality into a join
/// and finish before the deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_statement_that_runs_too_long_is_cut_off_and_says_so() -> Result<()> {
    let db = Db::in_memory().await?;
    let ctx = ready(&db).await?;
    ctx.handle()
        .conn()
        .query("INSERT INTO slow (SELECT VALUE { v: $this } FROM array::range(0, 2000))")
        .await?
        .check()?;
    let err = ctx
        .handle()
        .conn()
        .query(
            "SELECT count() FROM slow WHERE
                 (SELECT VALUE count() FROM slow WHERE math::abs(v - $parent.v) < 1 GROUP ALL) != []
             GROUP ALL TIMEOUT 200ms",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)
        .expect_err("a statement past its TIMEOUT");
    assert_eq!(err.code, "db.took_too_long");
    ctx.handle().conn().query("RETURN 1").await?.check()?;
    Ok(())
}
