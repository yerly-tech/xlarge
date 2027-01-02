//! The approval tiers the owner sets on a screen (spec 009).
//!
//! Through the registry, as the screen calls them, so the permission on each
//! action is part of what is tested: the owner changes the tiers, a manager
//! reads them and changes nothing, an operator does not see them. And the
//! schema's own rules underneath, written round the actions: one tier per
//! subject, transition and amount, and a tier changed only at the version it
//! was read at.

use rust_decimal::Decimal;
use xlarge_platform::approval;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::permission::{Verb, allows};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

/// Two gated subjects in the build, of which this workspace has one module.
static EFFECTS: &[approval::EffectDef] = &[
    approval::EffectDef {
        action: "stock.post_adjustment",
        subject: "stock.adjustment",
        summary: "Post the adjustment that was approved",
        body: "CREATE posted SET what = $input.move;",
        stopped: "",
    },
    approval::EffectDef {
        action: "lab.release_result",
        subject: "lab.result",
        summary: "Release the result that was approved",
        body: "CREATE posted SET what = $input.move;",
        stopped: "",
    },
];

struct World {
    db: Db,
    handle: Handle,
    registry: Registry,
}

/// A workspace with stock and no laboratory, and one person of each of the
/// three roles that matter here.
async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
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
    xlarge_platform::entitlement::grant(&db, "acme", "stock", Some("for a test".into()), None)
        .await?;
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("manager@example.com", Role::Manager),
        ("operator@example.com", Role::Operator),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: None,
            },
        )
        .await?;
    }
    let mut registry = Registry::new();
    registry.add(approval::definitions(EFFECTS))?;
    Ok(World {
        db,
        handle,
        registry,
    })
}

impl World {
    async fn as_(&self, email: &str) -> Result<Ctx> {
        identity::set_password(&self.handle, email, "a long enough password").await?;
        let grant = identity::sign_in(&self.handle, email, "a long enough password").await?;
        Ctx::open(&self.db, &Store::in_memory(), "acme", &grant.token).await
    }

    async fn call(
        &self,
        ctx: &Ctx,
        action: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.registry.call(ctx, action, input).await
    }
}

fn refused(outcome: Result<serde_json::Value>, why: &str) -> AppError {
    match outcome {
        Ok(answer) => panic!("{why}: it went through: {answer}"),
        Err(err) => err,
    }
}

/// A verb nobody has given a meaning to is what keeps changing the tiers the
/// owner's alone; reading them is `admin`, which the managers hold too. The
/// day somebody gives `configure` a meaning, this goes red and the question
/// is asked again on purpose.
#[test]
fn the_tiers_are_the_owners_to_change() {
    assert_eq!(Verb::of("approvals.configure"), Verb::Unknown);
    assert!(allows(Role::Owner, "approvals.configure"));
    for role in [Role::Manager, Role::Operator, Role::Accountant, Role::Staff] {
        assert!(
            !allows(role, "approvals.configure"),
            "{role:?} may change a tier"
        );
    }
    assert!(allows(Role::Manager, "approvals.admin"));
    for role in [Role::Operator, Role::Accountant, Role::Staff] {
        assert!(
            !allows(role, "approvals.admin"),
            "{role:?} may read the tiers"
        );
    }
}

#[tokio::test]
async fn the_owner_adds_changes_and_removes_a_tier_and_a_manager_only_reads_them() -> Result<()> {
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    let manager = world.as_("manager@example.com").await?;
    let operator = world.as_("operator@example.com").await?;

    // Only what this workspace can gate is offered for a new tier.
    let subjects = world
        .call(&owner, "approvals.subjects", serde_json::json!({}))
        .await?;
    assert_eq!(
        subjects["rows"],
        serde_json::json!([{ "subject": "stock.adjustment" }])
    );

    let tier = world
        .call(
            &owner,
            "approvals.add_policy",
            serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "1000",
                                "firstStep": "manager", "secondStep": "owner",
                                "thirdStep": "none" }),
        )
        .await?;
    assert_eq!(tier["steps"], serde_json::json!(["manager", "owner"]));
    assert_eq!(tier["secondStep"], "owner");
    assert_eq!(
        tier["thirdStep"], "none",
        "a step that is not there reads as the word for it"
    );
    assert_eq!(tier["fromAmount"], "1000");

    // The tier set here is the one the approval primitive decides by.
    let system = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let policy = approval::policy_for(
        &system,
        "stock.adjustment",
        None,
        Some(Decimal::new(1500, 0)),
    )
    .await?;
    assert_eq!(policy.steps, ["manager", "owner"]);

    // A manager reads it and changes nothing; an operator does not see it.
    let listed = world
        .call(
            &manager,
            "approvals.policies",
            serde_json::json!({ "limit": 50 }),
        )
        .await?;
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(1));
    for (action, input) in [
        (
            "approvals.add_policy",
            serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "9",
                                "firstStep": "manager" }),
        ),
        (
            "approvals.update_policy",
            serde_json::json!({ "id": tier["id"], "version": tier["version"], "fromAmount": "5" }),
        ),
        (
            "approvals.remove_policy",
            serde_json::json!({ "id": tier["id"], "version": tier["version"] }),
        ),
    ] {
        let err = refused(world.call(&manager, action, input).await, action);
        assert_eq!(err.status, 403, "{action}: {err:?}");
    }
    let err = refused(
        world
            .call(&operator, "approvals.policies", serde_json::json!({}))
            .await,
        "an operator reading the tiers",
    );
    assert_eq!(err.status, 403);

    // Changed in place, one field at a time, and the version moves.
    let changed = world
        .call(
            &owner,
            "approvals.update_policy",
            serde_json::json!({ "id": tier["id"], "version": tier["version"],
                                "secondStep": "none" }),
        )
        .await?;
    assert_eq!(changed["steps"], serde_json::json!(["manager"]));
    assert_eq!(changed["fromAmount"], "1000", "what was not named stays");
    assert_eq!(
        changed["version"],
        tier["version"].as_i64().expect("a version") + 1
    );

    let removed = world
        .call(
            &owner,
            "approvals.remove_policy",
            serde_json::json!({ "id": tier["id"], "version": changed["version"] }),
        )
        .await?;
    assert_eq!(removed["id"], tier["id"]);
    let err = refused(
        world
            .call(
                &owner,
                "approvals.policy",
                serde_json::json!({ "id": tier["id"] }),
            )
            .await,
        "a removed tier",
    );
    assert_eq!(err.code, "approvals.no_such_tier");
    Ok(())
}

// invariant 157
#[tokio::test]
async fn a_second_tier_for_the_same_subject_at_the_same_amount_is_refused() -> Result<()> {
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    let add = |amount: &str| {
        serde_json::json!({ "subject": "stock.adjustment", "fromAmount": amount,
                            "firstStep": "manager" })
    };
    world
        .call(&owner, "approvals.add_policy", add("1000"))
        .await?;
    let err = refused(
        world
            .call(&owner, "approvals.add_policy", add("1000.00"))
            .await,
        "the same amount twice",
    );
    assert_eq!(err.code, "approvals.tier_taken");
    assert_eq!(err.field.as_deref(), Some("fromAmount"));

    // Nor by moving another tier onto it.
    let other = world
        .call(&owner, "approvals.add_policy", add("5000"))
        .await?;
    let err = refused(
        world
            .call(
                &owner,
                "approvals.update_policy",
                serde_json::json!({ "id": other["id"], "version": other["version"],
                                    "fromAmount": "1000" }),
            )
            .await,
        "moved onto a tier already there",
    );
    assert_eq!(err.code, "approvals.tier_taken");

    // And round the actions, the index says the same.
    let raw = world
        .handle
        .guarded(
            "CREATE approval_policy SET subject = 'stock.adjustment',
                 from_amount = 1000dec, steps = ['owner']",
        )
        .run()
        .await;
    let err = raw.err().expect("a second tier written round the action");
    assert_eq!(err.code, "db.duplicate", "{err:?}");
    Ok(())
}

// invariant 156
#[tokio::test]
async fn a_tier_removed_can_be_defined_again() -> Result<()> {
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    let add = serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "2500",
                                  "firstStep": "owner" });
    let tier = world
        .call(&owner, "approvals.add_policy", add.clone())
        .await?;
    world
        .call(
            &owner,
            "approvals.remove_policy",
            serde_json::json!({ "id": tier["id"], "version": tier["version"] }),
        )
        .await?;
    let again = world.call(&owner, "approvals.add_policy", add).await?;
    assert_ne!(again["id"], tier["id"]);
    assert_eq!(again["fromAmount"], "2500");
    Ok(())
}

#[tokio::test]
async fn a_tier_is_changed_and_removed_only_at_the_version_it_was_read_at() -> Result<()> {
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    let tier = world
        .call(
            &owner,
            "approvals.add_policy",
            serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "100",
                                "firstStep": "manager" }),
        )
        .await?;
    let at_first = |change: serde_json::Value| {
        let mut input = serde_json::json!({ "id": tier["id"], "version": tier["version"] });
        for (key, value) in change.as_object().expect("an object") {
            input[key] = value.clone();
        }
        input
    };
    world
        .call(
            &owner,
            "approvals.update_policy",
            at_first(serde_json::json!({ "fromAmount": "200" })),
        )
        .await?;
    let err = refused(
        world
            .call(
                &owner,
                "approvals.update_policy",
                at_first(serde_json::json!({ "fromAmount": "300" })),
            )
            .await,
        "a change at a version somebody else moved",
    );
    assert_eq!(err.code, "approvals.tier_stale");
    assert_eq!(err.field.as_deref(), Some("version"));
    let err = refused(
        world
            .call(
                &owner,
                "approvals.remove_policy",
                at_first(serde_json::json!({})),
            )
            .await,
        "a removal at an old version",
    );
    assert_eq!(err.code, "approvals.tier_stale");
    let now = world
        .call(
            &owner,
            "approvals.policy",
            serde_json::json!({ "id": tier["id"] }),
        )
        .await?;
    assert_eq!(
        now["fromAmount"], "200",
        "nothing of the first change is lost"
    );

    // Round the actions, a write that does not move the version is refused.
    let id = tier["id"].as_str().expect("an id");
    let raw = world
        .handle
        .guarded(format!(
            "UPDATE approval_policy:{id} SET from_amount = 999dec"
        ))
        .run()
        .await;
    let err = raw
        .err()
        .expect("a write that left the version where it was");
    assert_eq!(err.code, "approvals.tier_stale", "{err:?}");
    Ok(())
}

#[tokio::test]
async fn a_tier_asks_deciding_roles_in_order_about_something_this_workspace_can_gate() -> Result<()>
{
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    for (input, code, field) in [
        (
            serde_json::json!({ "subject": "stock.adjustment", "firstStep": "staff" }),
            "approvals.not_a_deciding_role",
            "firstStep",
        ),
        (
            serde_json::json!({ "subject": "stock.adjustment", "firstStep": "manager",
                                "secondStep": "none", "thirdStep": "owner" }),
            "approvals.step_skipped",
            "thirdStep",
        ),
        (
            serde_json::json!({ "subject": "stock.adjustment", "firstStep": "none" }),
            "approvals.no_step",
            "firstStep",
        ),
        (
            serde_json::json!({ "subject": "lab.result", "firstStep": "manager" }),
            "approvals.no_such_subject",
            "subject",
        ),
        (
            serde_json::json!({ "subject": "stock.adjustment", "firstStep": "manager",
                                "fromAmount": "-1" }),
            "approvals.amount_below_zero",
            "fromAmount",
        ),
    ] {
        let err = refused(
            world
                .call(&owner, "approvals.add_policy", input.clone())
                .await,
            code,
        );
        assert_eq!(err.code, code, "{input}");
        assert_eq!(err.field.as_deref(), Some(field), "{input}");
    }
    // Left out, the tier starts at zero and nobody else decides after the
    // first.
    let plain = world
        .call(
            &owner,
            "approvals.add_policy",
            serde_json::json!({ "subject": "stock.adjustment", "firstStep": "operator" }),
        )
        .await?;
    assert_eq!(plain["fromAmount"], "0");
    assert_eq!(plain["steps"], serde_json::json!(["operator"]));
    Ok(())
}

/// A workspace that carried tiers before they had a version brings them up to
/// date on its own (the recompute of `schema/tenant.surql`): each takes its
/// first version and the scope its unique index reads, and from then on the
/// index holds.
#[tokio::test]
async fn a_tier_written_before_tiers_had_a_version_takes_its_first() -> Result<()> {
    let world = ready().await?;
    let owner = world.as_("owner@example.com").await?;
    let tier = world
        .call(
            &owner,
            "approvals.add_policy",
            serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "700",
                                "firstStep": "manager" }),
        )
        .await?;
    // The database as it was the day before: no version, no scope, and the
    // file applied at the number before this one.
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT approval_policy_version_moves ON approval_policy;
             REMOVE INDEX approval_policy_subject ON approval_policy;
             REMOVE FIELD scope ON approval_policy;
             REMOVE FIELD version ON approval_policy;
             UPDATE approval_policy UNSET version, scope;
             UPDATE _schema_version:identity SET version = 12, fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    assert!(
        identity::migrate(&world.handle).await?,
        "the file is applied again"
    );
    let mut response = world
        .handle
        .conn()
        .query("SELECT version, scope FROM approval_policy")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(rows, [serde_json::json!({ "version": 1, "scope": "" })]);
    let err = refused(
        world
            .call(
                &owner,
                "approvals.add_policy",
                serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "700",
                                    "firstStep": "owner" }),
            )
            .await,
        "the same tier again, after the upgrade",
    );
    assert_eq!(err.code, "approvals.tier_taken");
    let read = world
        .call(
            &owner,
            "approvals.policy",
            serde_json::json!({ "id": tier["id"] }),
        )
        .await?;
    assert_eq!(read["version"], 1);
    Ok(())
}
