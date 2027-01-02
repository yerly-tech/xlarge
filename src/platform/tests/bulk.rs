//! A write of many records at once waits for a second person's yes where the
//! owner gave `platform.bulk` a tier (spec 133): the registry asks rather than
//! runs, the person who asked cannot approve it, and the work the module
//! declared runs in the approving transaction. Below the tier, and with none,
//! the write runs as it always did.

use std::sync::atomic::{AtomicUsize, Ordering};

use xlarge_platform::approval::{self, EffectDef, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::NewTenant;
use xlarge_platform::{entitlement, tenant};

static RAN: AtomicUsize = AtomicUsize::new(0);

fn delete_many(_: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        RAN.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!({ "deleted": input["ids"].as_array().map_or(0, Vec::len) }))
    })
}

static EFFECTS: [EffectDef; 1] = [EffectDef {
    action: "notes.delete_many",
    subject: approval::BULK,
    summary: "Delete the notes the request named",
    body: "CREATE bulk_done SET ids = $input.ids, by = $asker;",
    stopped: "",
}];

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "notes.delete_many",
            permission: "notes.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Delete many notes at once",
            personal: &[],
            handler: delete_many,
        }])
        .expect("one name");
    registry.acting_on_many(&EFFECTS);
    registry
}

async fn ready(db: &Db) -> Result<Handle> {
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
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("manager@example.com", Role::Manager),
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
    entitlement::grant(db, "acme", "notes", None, None).await?;
    handle
        .conn()
        .query("DEFINE TABLE bulk_done SCHEMALESS;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(handle)
}

async fn as_person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

#[tokio::test]
async fn deleting_many_above_the_owner_s_tier_waits_for_a_second_person() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = ready(&db).await?;
    let owner = as_person(&db, &handle, "owner@example.com").await?;
    let manager = as_person(&db, &handle, "manager@example.com").await?;
    let registry = registry();
    assert!(registry.acts_on_many("notes.delete_many"));
    let ids = |n: usize| serde_json::json!({ "ids": (0..n).map(|i| format!("n{i}")).collect::<Vec<_>>() });

    // No tier: it runs.
    let ran = RAN.load(Ordering::SeqCst);
    let answer = registry.call(&owner, "notes.delete_many", ids(5)).await?;
    assert_eq!(answer["deleted"], 5);
    assert_eq!(RAN.load(Ordering::SeqCst), ran + 1);

    // The owner's tier: three or more, a manager says yes.
    handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'platform.bulk', from_amount = 3dec,
                 steps = ['manager']",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    // Two: below it, at once.
    registry.call(&owner, "notes.delete_many", ids(2)).await?;
    assert_eq!(RAN.load(Ordering::SeqCst), ran + 2);

    // Four: asked, and nothing ran.
    let waiting = registry.call(&owner, "notes.delete_many", ids(4)).await?;
    assert_eq!(waiting["waiting"], true, "{waiting}");
    assert_eq!(waiting["count"], 4);
    assert_eq!(
        RAN.load(Ordering::SeqCst),
        ran + 2,
        "the write ran while it waited"
    );
    let request = waiting["request"].as_str().expect("a request").to_string();
    let steps: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $r)",
        )
        .bind(("r", request))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let step = steps.first().expect("a step").clone();

    // The person who asked cannot say yes to it.
    let refused = approval::decide(&owner, &EFFECTS, &step, "approved")
        .await
        .expect_err("the asker deciding");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");

    // A manager does, and the declared work runs in that transaction.
    let outcome = approval::decide(&manager, &EFFECTS, &step, "approved").await?;
    assert_eq!(outcome, Outcome::Approved);
    let done: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT array::len(ids) AS count FROM bulk_done")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0]["count"], 4);
    Ok(())
}
