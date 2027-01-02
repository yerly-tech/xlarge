//! Lent approval authority (spec 025).
//!
//! A manager cannot decide an owner's step, and can while an owner's
//! delegation to them runs — also a step asked before it began — and cannot
//! once it is over; never above the lender's role, never a request the lender
//! or the delegate asked, and the step names both. The rules are the
//! database's, so the decisive ones are also written straight to the table.

use xlarge_platform::approval;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::delegation::{self, Lending};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

/// The effect's table, and one policy: an adjustment waits on an owner.
const POSTED: &str = "DEFINE TABLE posted SCHEMALESS;
     CREATE approval_policy SET subject = 'stock.adjustment', transition = NONE,
         from_amount = 0dec, steps = ['owner'];";

static EFFECTS: [approval::EffectDef; 1] = [approval::EffectDef {
    action: "stock.post_adjustment",
    subject: "stock.adjustment",
    summary: "Post the adjustment that was approved",
    body: "CREATE posted SET what = $input.move, by = $decider;",
    stopped: "",
}];

async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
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
    xlarge_platform::entitlement::grant(&db, "acme", "stock", Some("for a test".into()), None)
        .await?;
    for (email, role) in [
        ("asker@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
        ("owner@example.com", Role::Owner),
        // A second owner, so a request the first one asks is one somebody
        // could decide.
        ("partner@example.com", Role::Owner),
        ("clerk@example.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: (role == Role::Owner).then(|| "a long enough password".into()),
            },
        )
        .await?;
    }
    handle
        .conn()
        .query(POSTED)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok((db, handle))
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::set_password(handle, email, "a long enough password").await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn person(handle: &Handle, email: &str) -> Result<String> {
    Ok(identity::get_user(handle, email).await?.id)
}

/// A request asked by `asker`, waiting on one step for an owner.
async fn asked(db: &Db, handle: &Handle, asker: &str) -> Result<String> {
    let ctx = acting_as(db, handle, asker).await?;
    let request = approval::ask(
        &ctx,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: Some("stock_move:one"),
            amount: Some(rust_decimal::Decimal::from(5000)),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": "stock_move:one" }),
        },
    )
    .await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $request)",
        )
        .bind(("request", request))
        .await
        .map_err(AppError::from)?;
    let steps: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(steps[0].clone())
}

fn lending(to: &str, from: &str, until: &str) -> Lending {
    Lending {
        delegate: to.into(),
        starts_on: from.into(),
        ends_on: until.into(),
        reason: "On leave".into(),
    }
}

fn today(ctx: &Ctx) -> String {
    ctx.today().to_string()
}

// invariant 131
// invariant 132
// invariant 133
#[tokio::test]
async fn a_manager_decides_an_owner_s_step_only_while_the_owner_s_delegation_runs() -> Result<()> {
    let (db, handle) = ready().await?;
    // Asked before any delegation exists (161).
    let step = asked(&db, &handle, "asker@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let owner = acting_as(&db, &handle, "owner@example.com").await?;

    let err = approval::decide(&manager, &EFFECTS, &step, "approved")
        .await
        .expect_err("a manager on their own");
    assert_eq!(err.code, "approvals.not_senior_enough");
    let inbox = approval::inbox_page(&handle, &manager.principal().user, &Page::default()).await?;
    assert!(inbox.rows.is_empty(), "not in the manager's inbox yet");

    let lent = delegation::lend(
        &owner,
        lending("manager@example.com", &today(&owner), &today(&owner)),
    )
    .await?;
    assert!(lent.running);
    let inbox = approval::inbox_page(&handle, &manager.principal().user, &Page::default()).await?;
    assert_eq!(inbox.rows.len(), 1, "in the manager's inbox while it runs");

    approval::decide(&manager, &EFFECTS, &step, "approved").await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT decided_by.email AS decider, on_behalf_of.email AS lender
             FROM type::record('approval_step', $step)",
        )
        .bind(("step", step.clone()))
        .await
        .map_err(AppError::from)?;
    let named: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let named = named.expect("the step");
    // The delegate decided, on the owner's behalf: both are named (126).
    assert_eq!(named["decider"], "manager@example.com");
    assert_eq!(named["lender"], "owner@example.com");
    let mut response = handle
        .conn()
        .query("SELECT VALUE by.email FROM posted")
        .await
        .map_err(AppError::from)?;
    let by: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(
        by,
        vec!["manager@example.com".to_string()],
        "the effect's decider"
    );

    // Ended, it gives nothing.
    let ended = delegation::end(&owner, &lent.id).await?;
    assert!(!ended.running);
    let again = asked(&db, &handle, "asker@example.com").await?;
    let err = approval::decide(&manager, &EFFECTS, &again, "approved")
        .await
        .expect_err("a delegation that has ended");
    assert_eq!(err.code, "approvals.not_senior_enough");
    Ok(())
}

#[tokio::test]
async fn lent_authority_never_widens_and_never_decides_one_s_own_request() -> Result<()> {
    let (db, handle) = ready().await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    let clerk = acting_as(&db, &handle, "clerk@example.com").await?;

    // A manager's authority lent to a clerk reaches a manager's step, never an
    // owner's.
    delegation::lend(
        &manager,
        lending("clerk@example.com", &today(&manager), &today(&manager)),
    )
    .await?;
    let owners = asked(&db, &handle, "asker@example.com").await?;
    let err = approval::decide(&clerk, &EFFECTS, &owners, "approved")
        .await
        .expect_err("above the lender's role");
    assert_eq!(err.code, "approvals.not_senior_enough");

    // The owner lends to the manager; the manager asks; the manager cannot
    // take their own request on the owner's authority.
    delegation::lend(
        &owner,
        lending("manager@example.com", &today(&owner), &today(&owner)),
    )
    .await?;
    let theirs = asked(&db, &handle, "manager@example.com").await?;
    let err = approval::decide(&manager, &EFFECTS, &theirs, "approved")
        .await
        .expect_err("one's own request, lent authority or not");
    assert_eq!(err.code, "approvals.asker_cannot_decide");

    // Nor can a delegate decide what the lender asked on the lender's behalf:
    // the lender would be deciding their own request.
    let lenders = asked(&db, &handle, "owner@example.com").await?;
    let manager_id = person(&handle, "manager@example.com").await?;
    let owner_id = person(&handle, "owner@example.com").await?;
    let err = handle
        .conn()
        .query(
            "UPDATE type::record('approval_step', $step) SET
                 decided_by = type::record('app_user', $who),
                 on_behalf_of = type::record('app_user', $lender),
                 decision = 'approved', decided_at = time::now()",
        )
        .bind(("step", lenders))
        .bind(("who", manager_id.clone()))
        .bind(("lender", owner_id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("the lender's own request");
    assert_eq!(err.code, "approvals.asker_cannot_decide");
    Ok(())
}

// invariant 153
#[tokio::test]
async fn the_table_refuses_lent_authority_nobody_lent() -> Result<()> {
    let (db, handle) = ready().await?;
    let step = asked(&db, &handle, "asker@example.com").await?;
    let manager_id = person(&handle, "manager@example.com").await?;
    let owner_id = person(&handle, "owner@example.com").await?;
    // Naming an owner who lent nothing is no way round it.
    let err = handle
        .conn()
        .query(
            "UPDATE type::record('approval_step', $step) SET
                 decided_by = type::record('app_user', $who),
                 on_behalf_of = type::record('app_user', $lender),
                 decision = 'approved', decided_at = time::now()",
        )
        .bind(("step", step))
        .bind(("who", manager_id.clone()))
        .bind(("lender", owner_id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("no delegation runs");
    assert_eq!(err.code, "approvals.no_delegation_running");

    // Nobody lends to themselves, and a range does not end before it starts,
    // whoever writes the row.
    for (to, starts, ends, code) in [
        (
            &owner_id,
            "2026-10-03",
            "2026-10-04",
            "approvals.lend_to_oneself",
        ),
        (
            &manager_id,
            "2026-10-05",
            "2026-10-04",
            "approvals.ends_before_it_starts",
        ),
    ] {
        let err = handle
            .conn()
            .query(
                "CREATE approval_delegation SET
                     lender = type::record('app_user', $lender),
                     delegate = type::record('app_user', $to),
                     starts_on = $starts, ends_on = $ends,
                     starts_at = <datetime> ($starts + 'T00:00:00Z'),
                     ends_at = <datetime> ($ends + 'T00:00:00Z'),
                     reason = 'leave'",
            )
            .bind(("lender", owner_id.clone()))
            .bind(("to", to.clone()))
            .bind(("starts", starts.to_string()))
            .bind(("ends", ends.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)
            .expect_err(code);
        assert_eq!(err.code, code);
    }
    // A person of another workspace cannot be named at all: the link must
    // point at a person of this one (153).
    let err = handle
        .conn()
        .query(
            "CREATE approval_delegation SET
                 lender = type::record('app_user', $lender),
                 delegate = app_user:somebody_elsewhere,
                 starts_on = '2026-10-03', ends_on = '2026-10-04',
                 starts_at = d'2026-10-03T00:00:00Z', ends_at = d'2026-10-04T00:00:00Z',
                 reason = 'leave'",
        )
        .bind(("lender", owner_id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from);
    assert!(err.is_err(), "a delegate who is nobody here");

    // Through the action: oneself, and a day gone by.
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    let err = delegation::lend(
        &owner,
        lending("owner@example.com", "2026-10-03", "2026-10-04"),
    )
    .await
    .expect_err("to oneself");
    assert_eq!(err.code, "approvals.lend_to_oneself");
    let err = delegation::lend(
        &owner,
        lending("manager@example.com", "2020-01-01", "2020-01-02"),
    )
    .await
    .expect_err("gone by");
    assert_eq!(err.code, "approvals.day_gone_by");
    Ok(())
}

#[tokio::test]
async fn only_its_lender_or_an_owner_ends_a_delegation_and_only_once() -> Result<()> {
    let (db, handle) = ready().await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let clerk = acting_as(&db, &handle, "clerk@example.com").await?;
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    let lent = delegation::lend(
        &manager,
        lending("clerk@example.com", &today(&manager), &today(&manager)),
    )
    .await?;
    let err = delegation::end(&clerk, &lent.id)
        .await
        .expect_err("the delegate does not end it");
    assert_eq!(err.code, "approvals.not_your_delegation");
    delegation::end(&owner, &lent.id).await?;
    let err = delegation::end(&manager, &lent.id)
        .await
        .expect_err("ended twice");
    assert_eq!(err.code, "approvals.delegation_ended");
    // A clerk sees what they were lent; an owner sees every one.
    assert_eq!(
        delegation::list(&clerk, Page::default()).await?.rows.len(),
        1
    );
    assert_eq!(
        delegation::list(&owner, Page::default()).await?.rows.len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn promotion_keeps_only_the_approval_delegation_from_the_persons_own_session() -> Result<()> {
    let (db, handle) = ready().await?;
    let step = asked(&db, &handle, "asker@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let email = "clerk@example.com";
    let password = "a long enough password";
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry
        .call(
            &manager,
            "identity.set_password",
            serde_json::json!({
                "email": email, "password": password
            }),
        )
        .await?;

    // Both sessions are live when the person lends. Only one carries a mark.
    let marked = identity::sign_in(&handle, email, password).await?;
    let code = identity::request_code(&handle, email)
        .await?
        .expect("a mailed code");
    let own = identity::sign_in_with_code(&handle, email, &code.code).await?;
    let files = Store::in_memory();
    let marked = Ctx::open(&db, &files, "acme", &marked.token).await?;
    let own = Ctx::open(&db, &files, "acme", &own.token).await?;
    let day = today(&own);
    let ends = delegation::lend(&marked, lending("manager@example.com", &day, &day)).await?;
    let stays = delegation::lend(&own, lending("partner@example.com", &day, &day)).await?;
    assert!(ends.running && stays.running);
    identity::set_role(&handle, email, Role::Owner).await?;
    assert!(identity::sign_in(&handle, email, password).await.is_err());
    let refused = approval::decide(&manager, &EFFECTS, &step, "approved")
        .await
        .expect_err("the earlier delegation ended at promotion");
    assert_eq!(refused.code, "approvals.not_senior_enough");
    assert!(delegation::get(&handle, &ends.id).await?.ended_at.is_some());
    assert!(delegation::get(&handle, &stays.id).await?.running);
    Ok(())
}
