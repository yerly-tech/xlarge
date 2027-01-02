//! Somebody asks; somebody else decides.
//!
//! The previous system kept that rule in one `if` in one route:
//! `existing.requested_by == Some(user.user_id)`. `approval_requests.
//! requested_by` was nullable, and `NULL == Some(anybody)` is false — so a
//! request with no named asker could be approved by the person who made it.
//! Nothing in the schema encoded the rule at all, and the old test mirrored the
//! handler's own predicate instead of calling the handler that refuses, so the
//! rule was never proved end to end. It is the one approvals row in
//! `docs/invariants.md` marked *medium* confidence, and this file is why.
//!
//! So these tests write to the database **directly**, never through an action.
//! A rule that only holds when somebody remembers to call the right function is
//! not a rule; the question here is what the database does when the handler is
//! gone round.

use xlarge_platform::approval;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

/// A workspace with the platform's tables and three people in it.
async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    // A registered workspace, not only a database: `Ctx` opens a door and a
    // door reads the tenant row. A fixture that skips this is testing a
    // workspace nobody could have created.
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
    // The modules whose work this file's requests run. A workspace may only be
    // written to through a module it was granted, and an approved request's
    // effect is a module's own write like any other — so a fixture with no
    // grants was a workspace where nothing in this file could really happen.
    for module in ["stock", "lab"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, Some("for a test".into()), None)
            .await?;
    }
    for (email, role) in [
        ("asker@example.com", Role::Operator),
        ("decider@example.com", Role::Manager),
        ("third@example.com", Role::Manager),
        // Every workspace has one, and a policy may ask for them.
        ("owner@example.com", Role::Owner),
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
    Ok((db, handle))
}

async fn person(handle: &Handle, email: &str) -> Result<String> {
    Ok(identity::get_user(handle, email).await?.id)
}

/// Who a context is acting as. A `Ctx` already knows; this is only shorter than
/// saying so at every call.
fn whoever(ctx: &Ctx) -> String {
    ctx.principal().user.clone()
}

/// The machine's own context for this workspace, for the reads that are about
/// configuration rather than about a person.
async fn system(db: &Db) -> Result<Ctx> {
    Ctx::system(db, &Store::in_memory(), "acme").await
}

/// A context acting as one person. The decider is the session and never
/// something a caller sent, so a test that wants somebody to decide has to be
/// that somebody.
async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::set_password(handle, email, "a long enough password").await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// A request, written straight to the table.
async fn a_request(handle: &Handle, asker: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "CREATE approval_request SET
                 subject = 'stock.adjustment',
                 about = 'stock_move:one',
                 requested_by = type::record('app_user', $asker),
                 action = 'stock.post_adjustment',
                 input = { move: 'stock_move:one' }
             RETURN record::id(id) AS id",
        )
        .bind(("asker", asker.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows[0]["id"].as_str().expect("an id").to_string())
}

/// A step of a request, written straight to the table.
async fn a_step(handle: &Handle, request: &str, position: i64, role: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "CREATE approval_step SET
                 request = type::record('approval_request', $request),
                 position = $position,
                 needs_role = $role
             RETURN record::id(id) AS id",
        )
        .bind(("request", request.to_string()))
        .bind(("position", position))
        .bind(("role", role.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows[0]["id"].as_str().expect("an id").to_string())
}

/// Decide a step, straight to the table, going round any handler there might be.
async fn decide(handle: &Handle, step: &str, who: &str, decision: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('approval_step', $step) SET
                 decided_by = type::record('app_user', $who),
                 decision = $decision,
                 decided_at = time::now()",
        )
        .bind(("step", step.to_string()))
        .bind(("who", who.to_string()))
        .bind(("decision", decision.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The person who asked cannot be the person who decides — in the database.
///
/// Written straight to the table, because that is the whole point. The previous
/// system's rule lived above the data: a caller that reached the row by any
/// other path was not refused at all, and the test that was supposed to prove
/// it never called the code that refuses.
// invariant 128
#[tokio::test]
async fn the_person_who_asked_cannot_be_the_person_who_decides() -> Result<()> {
    let (_db, handle) = ready().await?;
    let asker = acting_as(&_db, &handle, "asker@example.com").await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;

    let request = a_request(&handle, &whoever(&asker)).await?;
    let step = a_step(&handle, &request, 0, "manager").await?;

    let refused = decide(&handle, &step, &whoever(&asker), "approved")
        .await
        .expect_err("the asker must not be able to decide their own request");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");
    assert_eq!(refused.field.as_deref(), Some("decidedBy"));

    // And somebody else may.
    decide(&handle, &step, &whoever(&decider), "approved").await?;
    Ok(())
}

/// A decision is given once, a resolved request stays resolved, and neither is
/// removed — in the database, written straight to the tables.
///
/// The decision's own transaction only ever moves a step from undecided to
/// decided and a request from pending to settled. Nothing said so to any other
/// writer, so a rejection could be rewritten as an approval afterwards, a
/// settled request put back in somebody's inbox, or either deleted from the
/// record the effect it ran is answerable to.
#[tokio::test]
async fn a_decision_is_given_once_and_what_was_decided_is_kept() -> Result<()> {
    let (db, handle) = ready().await?;
    let asker = acting_as(&db, &handle, "asker@example.com").await?;
    let decider = acting_as(&db, &handle, "decider@example.com").await?;
    let request = a_request(&handle, &whoever(&asker)).await?;
    let step = a_step(&handle, &request, 0, "manager").await?;
    decide(&handle, &step, &whoever(&decider), "rejected").await?;
    handle
        .conn()
        .query("UPDATE type::record('approval_request', $id) SET state = 'rejected'")
        .bind(("id", request.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let refused = |sql: &'static str, id: String| {
        let handle = handle.clone();
        async move {
            let answer = handle
                .conn()
                .query(sql)
                .bind(("id", id))
                .await
                .map_err(AppError::from)?
                .check();
            Ok::<_, AppError>(AppError::from(answer.expect_err(sql)))
        }
    };
    for (sql, id, code) in [
        (
            "UPDATE type::record('approval_step', $id) SET decision = 'approved'",
            step.clone(),
            "approvals.decision_is_final",
        ),
        (
            "DELETE type::record('approval_step', $id)",
            step.clone(),
            "approvals.kept",
        ),
        (
            "UPDATE type::record('approval_request', $id) SET state = 'pending'",
            request.clone(),
            "approvals.already_resolved",
        ),
        (
            "DELETE type::record('approval_request', $id)",
            request.clone(),
            "approvals.kept",
        ),
    ] {
        assert_eq!(refused(sql, id).await?.code, code, "{sql}");
    }
    Ok(())
}

/// A request with no named asker is refused before it is stored.
///
/// `requested_by` is `TYPE record<app_user>`, never `option<…>`. The legacy's
/// column was nullable, and that one nullable column was the whole hole:
/// `NULL == Some(anybody)` is false, so the `if` that refused a self-approval
/// let a request with no asker through to whoever made it.
// invariant 130
#[tokio::test]
async fn a_request_with_no_named_requester_is_refused_before_it_is_stored() -> Result<()> {
    let (_db, handle) = ready().await?;

    let refused = handle
        .conn()
        .query(
            "CREATE approval_request SET
                 subject = 'stock.adjustment',
                 action = 'stock.post_adjustment',
                 input = {}",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a request with no asker must not exist");
    assert_eq!(
        refused.code, "db.unexpected",
        "a TYPE refusing a value is ours to answer for: {refused:?}"
    );
    assert_eq!(
        refused.field.as_deref(),
        Some("requestedBy"),
        "the refusal must name the column: {refused:?}"
    );

    // And NONE is not a way round it either.
    let asker = person(&handle, "asker@example.com").await?;
    let request = a_request(&handle, &asker).await?;
    let refused = handle
        .conn()
        .query("UPDATE type::record('approval_request', $id) SET requested_by = NONE")
        .bind(("id", request))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a request cannot lose its asker afterwards either");
    assert_eq!(
        refused.code, "db.unexpected",
        "a TYPE refusing a value is ours to answer for: {refused:?}"
    );
    assert_eq!(
        refused.field.as_deref(),
        Some("requestedBy"),
        "the refusal must name the column: {refused:?}"
    );
    Ok(())
}

/// The same person cannot hold two of three steps.
// invariant 128
#[tokio::test]
async fn the_same_person_cannot_hold_two_of_three_steps() -> Result<()> {
    let (_db, handle) = ready().await?;
    let asker = acting_as(&_db, &handle, "asker@example.com").await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;
    let third = acting_as(&_db, &handle, "third@example.com").await?;

    let request = a_request(&handle, &whoever(&asker)).await?;
    let one = a_step(&handle, &request, 0, "manager").await?;
    let two = a_step(&handle, &request, 1, "manager").await?;

    decide(&handle, &one, &whoever(&decider), "approved").await?;
    let refused = decide(&handle, &two, &whoever(&decider), "approved")
        .await
        .expect_err("one person may not hold two steps of one request");
    assert_eq!(refused.code, "approvals.one_person_one_step");

    // A third person may.
    decide(&handle, &two, &whoever(&third), "approved").await?;
    Ok(())
}

/// A policy, written straight to the table.
async fn a_policy(
    handle: &Handle,
    subject: &str,
    transition: Option<&str>,
    from_amount: &str,
    steps: &[&str],
) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE approval_policy SET
                 subject = $subject, transition = $transition,
                 from_amount = type::decimal($from_amount), steps = $steps",
        )
        .bind(("subject", subject.to_string()))
        .bind(("transition", transition.map(str::to_string)))
        .bind(("from_amount", from_amount.to_string()))
        .bind((
            "steps",
            steps.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

fn amount(text: &str) -> Option<rust_decimal::Decimal> {
    Some(text.parse().expect("a decimal"))
}

/// A policy can name a row's kind and one transition of it, not only a
/// document with a total.
///
/// The previous system's rules were keyed on an organisation and a *document
/// type*, so the only thing that could be gated was a document with an amount
/// on it. Phase 3 needs a laboratory result moving from `reviewed` to
/// `released` — no document, no total — and phase 2 needs a stock adjustment
/// being posted. A policy that named the whole subject would gate every edit of
/// it; one that names the transition gates the moment that matters.
// invariant 135
#[tokio::test]
async fn a_policy_can_name_a_row_and_a_transition() -> Result<()> {
    let (_db, handle) = ready().await?;
    a_policy(&handle, "stock.adjustment", None, "0", &["manager"]).await?;
    a_policy(
        &handle,
        "stock.adjustment",
        Some("counted->posted"),
        "0",
        &["manager", "owner"],
    )
    .await?;

    // The whole subject, when nothing more specific is asked for.
    let general =
        approval::policy_for(&system(&_db).await?, "stock.adjustment", None, None).await?;
    assert_eq!(general.steps, vec!["manager"]);

    // And the transition, when it is. More specific beats more general: a
    // policy written about this moment is not overruled by one written about
    // the kind of thing in general.
    let posting = approval::policy_for(
        &system(&_db).await?,
        "stock.adjustment",
        Some("counted->posted"),
        None,
    )
    .await?;
    assert_eq!(posting.steps, vec!["manager", "owner"]);

    // A transition nobody wrote a policy about falls back to the subject's.
    let other = approval::policy_for(
        &system(&_db).await?,
        "stock.adjustment",
        Some("posted->reversed"),
        None,
    )
    .await?;
    assert_eq!(other.steps, vec!["manager"]);
    Ok(())
}

/// The tier is the highest one whose minimum does not exceed the amount.
// invariant 135
#[tokio::test]
async fn the_tier_is_the_highest_one_whose_minimum_does_not_exceed_the_amount() -> Result<()> {
    let (_db, handle) = ready().await?;
    a_policy(&handle, "stock.adjustment", None, "0", &["operator"]).await?;
    a_policy(&handle, "stock.adjustment", None, "1000", &["manager"]).await?;
    a_policy(&handle, "stock.adjustment", None, "50000", &["owner"]).await?;

    let steps_for = async |value: &str| -> Result<Vec<String>> {
        Ok(approval::policy_for(
            &system(&_db).await?,
            "stock.adjustment",
            None,
            amount(value),
        )
        .await?
        .steps)
    };

    assert_eq!(steps_for("0").await?, vec!["operator"]);
    assert_eq!(steps_for("999.99").await?, vec!["operator"]);
    // Exactly at a tier's minimum is inside it, not below it.
    assert_eq!(steps_for("1000").await?, vec!["manager"]);
    assert_eq!(steps_for("49999.99").await?, vec!["manager"]);
    assert_eq!(steps_for("50000").await?, vec!["owner"]);
    assert_eq!(steps_for("1000000").await?, vec!["owner"]);

    // And a subject with nothing to weigh is weighed as nothing.
    assert_eq!(
        approval::policy_for(&system(&_db).await?, "stock.adjustment", None, None)
            .await?
            .steps,
        vec!["operator"]
    );
    Ok(())
}

/// A gated subject with no policy is blocked, not free.
///
/// The previous system answered `None` when no rule was configured, and `None`
/// meant "no approval needed" (`docs/invariants.md` 134). So a gate somebody
/// meant to set up and did not was a gate that waved everything through, for as
/// long as nobody looked — and there was nothing to look at, because the
/// absence of a rule produced no record of anything. A module asking this
/// question has already decided the thing is gated.
// invariant 134
#[tokio::test]
async fn a_gated_subject_with_no_policy_is_blocked_not_free() -> Result<()> {
    let (_db, handle) = ready().await?;
    // A policy for something else entirely, so the table is not empty: an empty
    // table and a table with the wrong row in it must answer the same way.
    a_policy(&handle, "purchase.order", None, "0", &["manager"]).await?;

    let refused = approval::policy_for(
        &system(&_db).await?,
        "stock.adjustment",
        None,
        amount("5000"),
    )
    .await
    .expect_err("a gate nobody configured must not pass");
    assert_eq!(refused.code, "approvals.nobody_has_said_who_decides");
    assert_eq!(refused.status, 403);
    assert_eq!(
        refused.params.get("subject").map(String::as_str),
        Some("stock.adjustment"),
        "the refusal must say what was gated, or nobody can configure it"
    );

    // And an amount below every tier is the same answer: a policy starting at
    // 1000 does not mean "below 1000 is free", it means nobody has said.
    a_policy(&handle, "stock.adjustment", None, "1000", &["manager"]).await?;
    let below = approval::policy_for(
        &system(&_db).await?,
        "stock.adjustment",
        None,
        amount("999"),
    )
    .await
    .expect_err("below every tier is still nobody having said");
    assert_eq!(below.code, "approvals.nobody_has_said_who_decides");
    Ok(())
}

/// A request nobody in this workspace could decide is refused at the moment it
/// is asked for.
///
/// Narrower than it first looks, and worth having for exactly that reason.
/// Every workspace keeps at least one owner — the schema refuses to demote the
/// last one — and an owner's authority exceeds every step's, so almost any
/// request has somebody who could decide it. The case that is left is the small
/// workspace where **the owner is the person asking**: they cannot decide their
/// own request, and there is nobody above them.
///
/// Waiting for ever is the alternative, and it is worse: the work is locked and
/// nothing on any screen says why. So the person is told while they can still
/// do something about it — give somebody the role, or let them make the
/// request.
#[tokio::test]
async fn a_request_nobody_could_decide_is_refused_rather_than_left_waiting() -> Result<()> {
    let (_db, handle) = ready().await?;
    a_policy(&handle, "stock.adjustment", None, "0", &["manager"]).await?;

    // A manager asks while another manager is here: fine.
    let manager = acting_as(&_db, &handle, "decider@example.com").await?;
    approval::ask(
        &manager,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: Some("stock_move:one"),
            amount: amount("5000"),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": "stock_move:one" }),
        },
    )
    .await?;

    // The small workspace: everybody but the owner does the work, and the owner
    // is the one asking.
    handle
        .conn()
        .query(
            "UPDATE app_user SET role = 'operator'
             WHERE email IN ['decider@example.com', 'third@example.com']",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let owner = acting_as(&_db, &handle, "owner@example.com").await?;

    let refused = approval::ask(
        &owner,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: Some("stock_move:two"),
            amount: amount("5000"),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": "stock_move:two" }),
        },
    )
    .await
    .expect_err("the owner asked, and nobody is senior enough but the owner");
    assert_eq!(refused.code, "approvals.nobody_could_decide_this");
    assert_eq!(
        refused.params.get("role").map(String::as_str),
        Some("manager"),
        "the refusal must say which role is missing, or nobody can fix it"
    );

    // And nothing was written on the way to finding that out.
    let waiting: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT about, created_at FROM approval_request ORDER BY created_at")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(waiting.len(), 1, "the refused ask left a request behind");
    Ok(())
}

/// A table the effect writes into, so that "the effect ran" is a row and not a
/// flag this test sets itself.
const POSTED: &str = "
DEFINE TABLE OVERWRITE posted SCHEMAFULL;
DEFINE FIELD OVERWRITE what ON posted TYPE string;
DEFINE FIELD OVERWRITE at ON posted TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE on_day ON posted TYPE option<string>;
";

/// The one effect this file's requests run: a row saying the work happened.
///
/// A `&'static str`, like a module's own, and it reads `$input` the way a
/// module's would.
///
/// One effect per subject, because an effect is bound to the subject whose
/// policy decides it: a request raised as a released result cannot run the
/// work of a stock adjustment, however many managers say yes.
static EFFECTS: [approval::EffectDef; 5] = [
    approval::EffectDef {
        action: "stock.post_adjustment",
        subject: "stock.adjustment",
        summary: "Post the adjustment that was approved",
        body: "CREATE posted SET what = $input.move, on_day = $today;",
        stopped: "",
    },
    approval::EffectDef {
        action: "stock.post_transfer",
        subject: "stock.transfer",
        summary: "Post the transfer that was approved",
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
    approval::EffectDef {
        action: "things.many",
        subject: approval::BULK,
        summary: "Record who asked for the batch",
        body: "CREATE thing SET code = 'bulk', name = 'Bulk', created_by = $decider,
                   asked = array::map($asked_by, |$one| record::id($one));",
        stopped: "",
    },
    // `asked_by.rs`'s: the effects are kept once for the whole test process.
    approval::EffectDef {
        action: "things.post",
        subject: "things.adjustment",
        summary: "Make the thing that was approved",
        body: "CREATE thing SET code = $input.code, name = 'Posted', created_by = $decider,
                   asked = array::map($asked_by, |$one| record::id($one));",
        stopped: "",
    },
];

pub fn effects() -> &'static [approval::EffectDef] {
    &EFFECTS
}

/// A workspace with the effect's table, a policy, and a request waiting.
async fn asked(steps: &[&str]) -> Result<(Db, Handle, String, Vec<String>)> {
    let (db, handle) = ready().await?;
    handle
        .conn()
        .query(POSTED)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    a_policy(&handle, "stock.adjustment", None, "0", steps).await?;

    let asker = acting_as(&db, &handle, "asker@example.com").await?;
    let request = approval::ask(
        &asker,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: Some("stock_move:one"),
            amount: amount("5000"),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": "stock_move:one" }),
        },
    )
    .await?;

    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position FROM approval_step
             WHERE request = type::record('approval_request', $request)
             ORDER BY position ASC",
        )
        .bind(("request", request.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let ids = rows
        .iter()
        .map(|row| row["id"].as_str().expect("an id").to_string())
        .collect();
    Ok((db, handle, request, ids))
}

async fn how_many_posted(handle: &Handle) -> Result<usize> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT what FROM posted")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows.len())
}

async fn state_of(handle: &Handle, request: &str) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT state FROM type::record('approval_request', $id)")
        .bind(("id", request.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows[0]["state"].as_str().unwrap_or_default().to_string())
}

/// A pending request has changed nothing yet.
// invariant 160
#[tokio::test]
async fn a_pending_request_has_changed_nothing_yet() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager"]).await?;
    assert_eq!(steps.len(), 1);
    assert_eq!(state_of(&handle, &request).await?, "pending");
    assert_eq!(
        how_many_posted(&handle).await?,
        0,
        "asking is not doing: the module's work must not have happened"
    );
    Ok(())
}

/// An approved request runs its action exactly once.
// invariant 159 141 143
#[tokio::test]
async fn an_approved_request_runs_its_action_exactly_once() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager"]).await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;

    let outcome = approval::decide(&decider, effects(), &steps[0], "approved").await?;
    assert_eq!(outcome, approval::Outcome::Approved);
    assert_eq!(state_of(&handle, &request).await?, "approved");
    assert_eq!(how_many_posted(&handle).await?, 1, "the effect ran");
    assert_eq!(
        approval::outcomes(&handle, std::slice::from_ref(&request)).await?[&request],
        approval::RequestOutcome::Ran { record: None },
        "the effect ran inside the decision and returned no record id"
    );

    // And deciding again does nothing at all: the request is resolved.
    let third = acting_as(&_db, &handle, "third@example.com").await?;
    let again = approval::decide(&third, effects(), &steps[0], "approved")
        .await
        .expect_err("a resolved request accepts no further decision");
    assert_eq!(again.code, "approvals.already_resolved");
    assert_eq!(
        how_many_posted(&handle).await?,
        1,
        "the effect ran a second time"
    );
    Ok(())
}

/// An effect is handed the day it was decided on — the workspace's day, on
/// the clock the server tells time by — so the work it writes is dated the way
/// every other writer dates it.
#[tokio::test]
async fn an_effect_is_handed_the_day_it_was_decided_on() -> Result<()> {
    let (db, handle, _request, steps) = asked(&["manager"]).await?;
    let decider = acting_as(&db, &handle, "decider@example.com").await?;
    approval::decide(&decider, effects(), &steps[0], "approved").await?;
    let days: Vec<Option<String>> = handle
        .conn()
        .query("SELECT VALUE on_day FROM posted")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(days, vec![Some(decider.today().to_string())]);
    Ok(())
}

/// A rejected request never runs its action.
// invariant 158 145
#[tokio::test]
async fn a_rejected_request_never_runs_its_action() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager"]).await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;

    let outcome = approval::decide(&decider, effects(), &steps[0], "rejected").await?;
    assert_eq!(outcome, approval::Outcome::Rejected);
    assert_eq!(state_of(&handle, &request).await?, "rejected");
    assert_eq!(how_many_posted(&handle).await?, 0);
    Ok(())
}

/// A step can only be decided while it is the current one, and rejecting one
/// step resolves the whole request.
// invariant 144
#[tokio::test]
async fn a_step_can_only_be_decided_while_it_is_the_current_one() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager", "owner"]).await?;
    assert_eq!(steps.len(), 2);
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;
    // The second step asks for an owner, so it takes one. A manager deciding it
    // is refused for a different reason, and that reason has its own test.
    let third = acting_as(&_db, &handle, "owner@example.com").await?;

    // Reaching past somebody who has not spoken.
    let refused = approval::decide(&third, effects(), &steps[1], "approved")
        .await
        .expect_err("the second step is not the current one");
    assert_eq!(refused.code, "approvals.not_the_current_step");
    assert_eq!(state_of(&handle, &request).await?, "pending");

    // In turn, it works — and the first yes is not the last word.
    let outcome = approval::decide(&decider, effects(), &steps[0], "approved").await?;
    assert_eq!(outcome, approval::Outcome::StillWaiting { steps_left: 1 });
    assert_eq!(state_of(&handle, &request).await?, "pending");
    assert_eq!(
        how_many_posted(&handle).await?,
        0,
        "the effect must wait for the last step"
    );

    let outcome = approval::decide(&third, effects(), &steps[1], "approved").await?;
    assert_eq!(outcome, approval::Outcome::Approved);
    assert_eq!(how_many_posted(&handle).await?, 1);
    Ok(())
}

/// Rejecting one step resolves the whole request: the steps after it are never
/// asked.
// invariant 142
#[tokio::test]
async fn rejecting_one_step_resolves_the_whole_instance() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager", "owner"]).await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;
    let third = acting_as(&_db, &handle, "owner@example.com").await?;

    approval::decide(&decider, effects(), &steps[0], "rejected").await?;
    assert_eq!(state_of(&handle, &request).await?, "rejected");

    let refused = approval::decide(&third, effects(), &steps[1], "approved")
        .await
        .expect_err("a rejected request is over");
    assert_eq!(refused.code, "approvals.already_resolved");
    assert_eq!(how_many_posted(&handle).await?, 0);
    Ok(())
}

/// Three steps can be required to be three different people.
// invariant 128
#[tokio::test]
async fn three_steps_can_be_required_to_be_three_different_people() -> Result<()> {
    let (_db, handle) = ready().await?;
    handle
        .conn()
        .query(POSTED)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // A fourth person, so three deciders exist beside the asker.
    identity::create_user(
        &handle,
        NewUser {
            email: "fourth@example.com".into(),
            name: "Fourth".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    a_policy(
        &handle,
        "lab.result",
        Some("reviewed->released"),
        "0",
        &["manager", "manager", "manager"],
    )
    .await?;

    let asker = acting_as(&_db, &handle, "asker@example.com").await?;
    let request = approval::ask(
        &asker,
        approval::Asking {
            subject: "lab.result",
            transition: Some("reviewed->released"),
            about: Some("result:one"),
            amount: None,
            action: "lab.release_result",
            input: serde_json::json!({ "move": "result:one" }),
        },
    )
    .await?;
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position FROM approval_step
             WHERE request = type::record('approval_request', $r) ORDER BY position ASC",
        )
        .bind(("r", request.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let steps: Vec<String> = rows
        .iter()
        .map(|row| row["id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(steps.len(), 3, "three steps, from one policy");

    let one = acting_as(&_db, &handle, "decider@example.com").await?;
    let two = acting_as(&_db, &handle, "third@example.com").await?;
    let three = acting_as(&_db, &handle, "fourth@example.com").await?;

    approval::decide(&one, effects(), &steps[0], "approved").await?;

    // The same person cannot take the second, whatever their role.
    let refused = approval::decide(&one, effects(), &steps[1], "approved")
        .await
        .expect_err("one person may not hold two of three steps");
    assert_eq!(refused.code, "approvals.one_person_one_step");

    approval::decide(&two, effects(), &steps[1], "approved").await?;
    let outcome = approval::decide(&three, effects(), &steps[2], "approved").await?;
    assert_eq!(outcome, approval::Outcome::Approved);
    assert_eq!(state_of(&handle, &request).await?, "approved");
    Ok(())
}

/// A step is decided by somebody whose role meets or exceeds what it asks for.
///
/// The previous system had this in one Rust function, and its own invariant
/// list says so in as many words: *no DB constraint enforces role rank*. So the
/// rule held on the path through that function and nowhere else — and the path
/// is exactly what a second caller, an import, or a fixed-up row goes round.
// invariant 127
#[tokio::test]
async fn a_step_is_decided_by_somebody_senior_enough_for_it() -> Result<()> {
    let (_db, handle, _request, steps) = asked(&["owner"]).await?;
    let manager = acting_as(&_db, &handle, "decider@example.com").await?;
    let owner = acting_as(&_db, &handle, "owner@example.com").await?;

    let refused = approval::decide(&manager, effects(), &steps[0], "approved")
        .await
        .expect_err("a manager is not senior enough for a step asking for an owner");
    assert_eq!(refused.code, "approvals.not_senior_enough");
    assert_eq!(refused.field.as_deref(), Some("decidedBy"));
    assert_eq!(how_many_posted(&handle).await?, 0);

    // Writing straight to the table is no way round it either: the rule is in
    // the database, not in the function above it.
    let straight = decide(&handle, &steps[0], &whoever(&manager), "approved")
        .await
        .expect_err("the rule is not in the path, it is in the table");
    assert_eq!(straight.code, "approvals.not_senior_enough");

    // And somebody senior enough may. Exceeding is enough; matching exactly is
    // not required (docs/invariants.md 127).
    approval::decide(&owner, effects(), &steps[0], "approved").await?;
    assert_eq!(how_many_posted(&handle).await?, 1);
    Ok(())
}

/// An inbox lists only what this person could decide.
///
/// Three conditions, not one: the step is the current one of a pending request,
/// their role meets or exceeds what it asks for, and they are not the person
/// who asked. Anything else on the list is something they press and are refused
/// for — and the refusal would be correct, which is the worst kind of screen.
// invariant 129
#[tokio::test]
async fn an_inbox_lists_only_what_this_person_could_decide() -> Result<()> {
    let (_db, handle) = ready().await?;
    handle
        .conn()
        .query(POSTED)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    a_policy(&handle, "stock.adjustment", None, "0", &["manager"]).await?;
    a_policy(&handle, "stock.write_off", None, "0", &["owner"]).await?;
    a_policy(&handle, "stock.transfer", None, "0", &["owner", "manager"]).await?;

    let asker = acting_as(&_db, &handle, "asker@example.com").await?;
    let manager = acting_as(&_db, &handle, "decider@example.com").await?;
    let owner = acting_as(&_db, &handle, "owner@example.com").await?;

    let ask_for = async |who: &Ctx, subject: &'static str, about: &'static str| -> Result<String> {
        // The work that belongs to the subject: an effect runs only under the
        // subject it was written for.
        let action = match subject {
            "stock.transfer" => "stock.post_transfer",
            "lab.result" => "lab.release_result",
            _ => "stock.post_adjustment",
        };
        approval::ask(
            who,
            approval::Asking {
                subject,
                transition: None,
                about: Some(about),
                amount: None,
                action,
                input: serde_json::json!({ "move": about }),
            },
        )
        .await
    };

    ask_for(&asker, "stock.adjustment", "a").await?; // a manager may
    ask_for(&asker, "stock.write_off", "b").await?; // only an owner may
    ask_for(&asker, "stock.transfer", "c").await?; // owner first, then a manager
    ask_for(&manager, "stock.adjustment", "d").await?; // the manager's own ask

    let mine = approval::inbox(&handle, &whoever(&manager)).await?;
    let about: Vec<&str> = mine.iter().filter_map(|row| row.about.as_deref()).collect();
    assert_eq!(
        about,
        vec!["a", "c"],
        "a manager may refuse a transfer while its owner step waits: {mine:?}"
    );

    // The owner sees more: their rank meets both, and the transfer's first step
    // is the current one.
    let theirs = approval::inbox(&handle, &whoever(&owner)).await?;
    let mut about: Vec<&str> = theirs
        .iter()
        .filter_map(|row| row.about.as_deref())
        .collect();
    about.sort();
    assert_eq!(about, vec!["a", "b", "c", "d"]);

    // Once the transfer's owner step is decided, the manager's step becomes
    // current and appears — and the owner's is gone.
    let transfer = theirs
        .iter()
        .find(|row| row.about.as_deref() == Some("c"))
        .expect("the transfer");
    approval::decide(&owner, effects(), &transfer.id, "approved").await?;

    let mine = approval::inbox(&handle, &whoever(&manager)).await?;
    let mut about: Vec<&str> = mine.iter().filter_map(|row| row.about.as_deref()).collect();
    about.sort();
    assert_eq!(
        about,
        vec!["a", "c"],
        "the transfer's second step is the current one now"
    );

    // And a request somebody rejected is gone from every inbox, although its
    // later steps were never decided and are still the current ones by
    // position. A resolved request is over; its steps are not work.
    // Another two-step transfer, rejected at its **first** step. Its second
    // step is still undecided and is still the lowest undecided position of its
    // request, so every other condition here would let it through. The request
    // is over, and a resolved request's steps are not work.
    ask_for(&asker, "stock.transfer", "e").await?;
    let theirs = approval::inbox(&handle, &whoever(&owner)).await?;
    let first = theirs
        .iter()
        .find(|row| row.about.as_deref() == Some("e"))
        .expect("the second transfer's first step");
    approval::decide(&owner, effects(), &first.id, "rejected").await?;

    let mine = approval::inbox(&handle, &whoever(&manager)).await?;
    let mut about: Vec<&str> = mine.iter().filter_map(|row| row.about.as_deref()).collect();
    about.sort();
    assert_eq!(
        about,
        vec!["a", "c"],
        "a rejected request's later steps are not work anybody should be shown: {mine:?}"
    );
    Ok(())
}

/// Every decision lands in the chain, with the decider named.
///
/// Not because this code writes one: because a decision is an action, and an
/// action is recorded by `Registry::call` — the same door, the same gate, the
/// same entry as a button press. The previous system recorded the *approver*
/// of a purchase order and nothing about the step that was decided; here the
/// chain carries what was asked as well as what was answered.
// invariant 126
#[tokio::test]
async fn every_decision_lands_in_the_chain_with_the_decider_named() -> Result<()> {
    let (_db, handle, _request, steps) = asked(&["manager"]).await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry
        .add(approval::definitions(effects()))
        .expect("the approval actions");
    xlarge_platform::entitlement::grant(&_db, "acme", "approvals", None, None).await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;

    let before = xlarge_platform::audit::all(&handle).await?.len();
    let answer = registry
        .call(
            &decider,
            "approvals.decide",
            serde_json::json!({ "step": steps[0], "decision": "approved" }),
        )
        .await?;
    assert_eq!(answer["outcome"], "approved");

    let entries = xlarge_platform::audit::all(&handle).await?;
    assert_eq!(entries.len(), before + 1, "one decision, one entry");
    let head = entries.last().expect("the entry");
    assert_eq!(head.action, "approvals.decide");
    assert_eq!(
        identity::get_by_id(&handle, &head.actor).await?.email,
        "decider@example.com",
        "the chain names who decided, not who asked"
    );
    // What was asked is in the entry as well as what was answered: an entry
    // that says only "approved" cannot be read a year later.
    let before_image = head.before.as_ref().expect("the step as it was");
    assert_eq!(before_image["subject"], "stock.adjustment");
    assert_eq!(before_image["needsRole"], "manager");
    assert!(
        xlarge_platform::audit::verify(&handle).await?.is_whole(),
        "the chain still verifies"
    );
    Ok(())
}

/// Several requests written by the caller's own transaction: both are there
/// with their steps when it commits, neither is when it stops after them, and
/// one that nobody could decide refuses them all before anything is written.
#[tokio::test]
async fn requests_are_written_by_the_callers_transaction_or_not_at_all() -> Result<()> {
    let (db, handle) = ready().await?;
    let asker = acting_as(&db, &handle, "asker@example.com").await?;
    for (subject, steps) in [
        ("stock.adjustment", vec!["manager", "owner"]),
        ("stock.write_off", vec!["owner"]),
    ] {
        approval::ensure_default_policy(&handle, subject, &steps).await?;
    }
    let asking = |subject: &'static str, of: &'static str| approval::Asking {
        subject,
        transition: None,
        about: Some("stock_move:one"),
        amount: amount(of),
        action: "stock.post_adjustment",
        input: serde_json::json!({ "qty": of, "lot": null }),
    };
    let written = async || -> Result<Vec<serde_json::Value>> {
        handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, subject, amount, input, state,
                        record::id(requested_by) AS asker, record::id(company) AS company,
                        (SELECT VALUE needs_role FROM approval_step
                         WHERE request = $parent.id ORDER BY position) AS steps
                 FROM approval_request ORDER BY id",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)
    };
    let both = async || {
        approval::requests_in(
            &asker,
            vec![
                (asking("stock.adjustment", "2"), None),
                (asking("stock.write_off", "3"), Some("the")),
            ],
        )
        .await
    };

    let stopped = both().await?;
    let mut stopping = handle
        .guarded(stopped.statement)
        .and("THROW '{\"code\":\"stock.count_is_closed\"}';");
    for (key, value) in stopped.binds {
        stopping = stopping.bind(key, value);
    }
    assert!(stopping.run().await.is_err());
    assert!(
        written().await?.is_empty(),
        "a stopped transaction left one"
    );

    let kept = both().await?;
    let mut keeping = handle.guarded(kept.statement);
    for (key, value) in kept.binds {
        keeping = keeping.bind(key, value);
    }
    keeping.run().await?;
    let rows = written().await?;
    assert_eq!(rows.len(), 2, "{rows:?}");
    for ((row, id), (subject, of, steps)) in rows.iter().zip(&kept.ids).zip([
        ("stock.adjustment", "2", vec!["manager", "owner"]),
        ("stock.write_off", "3", vec!["owner"]),
    ]) {
        assert_eq!(row["id"], *id);
        assert_eq!(row["subject"], subject);
        assert_eq!(row["amount"], of);
        assert_eq!(row["input"]["qty"], of);
        assert_eq!(row["state"], "pending");
        assert_eq!(row["asker"], asker.principal().user);
        assert_eq!(row["company"], "the");
        assert_eq!(row["steps"], serde_json::json!(steps));
    }

    let refused = approval::requests_in(
        &asker,
        vec![
            (asking("stock.adjustment", "2"), None),
            (asking("stock.unheard_of", "1"), None),
        ],
    )
    .await
    .expect_err("nobody has said who decides the second");
    assert_eq!(refused.code, "approvals.nobody_has_said_who_decides");
    assert_eq!(written().await?.len(), 2);
    Ok(())
}

/// A gate nobody configured is recorded as such rather than passed over.
///
/// A refusal is not written to the chain — `Registry::call` records what
/// happened, not what did not — so the gate writes its own entry. Without it
/// the one thing an unconfigured gate produces is nothing at all, which is what
/// the previous system did: it answered "no approval needed" and left no trace,
/// so the only way to find out was for somebody to wonder.
#[tokio::test]
async fn a_gate_nobody_configured_is_recorded_as_such_rather_than_passed_over() -> Result<()> {
    let (db, handle) = ready().await?;
    let asker = acting_as(&db, &handle, "asker@example.com").await?;

    let before = xlarge_platform::audit::all(&handle).await?.len();
    let refused = approval::ask(
        &asker,
        approval::Asking {
            subject: "stock.write_off",
            transition: None,
            about: Some("stock_move:one"),
            amount: amount("9000"),
            action: "stock.post_adjustment",
            input: serde_json::json!({}),
        },
    )
    .await
    .expect_err("nobody has said who decides a write-off");
    assert_eq!(refused.code, "approvals.nobody_has_said_who_decides");

    let entries = xlarge_platform::audit::all(&handle).await?;
    assert_eq!(
        entries.len(),
        before + 1,
        "a gate nobody configured must leave a trace, or nobody can find it"
    );
    let head = entries.last().expect("the entry");
    assert_eq!(head.action, "approvals.gate_not_configured");
    assert_eq!(
        identity::get_by_id(&handle, &head.actor).await?.email,
        "asker@example.com"
    );
    let input = head.input.as_ref().expect("what was asked");
    assert_eq!(input["subject"], "stock.write_off");
    assert_eq!(
        input["amount"], "9000",
        "the amount is in the entry: a tier nobody configured is a different \
         thing from a subject nobody configured"
    );
    assert!(xlarge_platform::audit::verify(&handle).await?.is_whole());
    Ok(())
}

/// A policy can also name an amount tier, and one that does not applies to
/// everything.
///
/// The two shapes side by side, because a policy with no tier is not a policy
/// with a tier of nothing — it is the one that applies when no tier does, and
/// the difference is what makes "nobody has said" possible at all.
// invariant 135
#[tokio::test]
async fn a_policy_can_also_name_an_amount_tier() -> Result<()> {
    let (_db, handle) = ready().await?;
    let ctx = system(&_db).await?;

    // A tier and nothing below it.
    a_policy(&handle, "stock.adjustment", None, "1000", &["manager"]).await?;
    assert!(
        approval::policy_for(&ctx, "stock.adjustment", None, amount("999"))
            .await
            .is_err(),
        "a policy that starts at a thousand says nothing about nine hundred"
    );
    assert_eq!(
        approval::policy_for(&ctx, "stock.adjustment", None, amount("1000"))
            .await?
            .steps,
        vec!["manager"]
    );

    // And a policy with no tier of its own starts at nothing, so it covers
    // what the tiered one does not.
    a_policy(&handle, "stock.adjustment", None, "0", &["operator"]).await?;
    assert_eq!(
        approval::policy_for(&ctx, "stock.adjustment", None, amount("999"))
            .await?
            .steps,
        vec!["operator"]
    );
    assert_eq!(
        approval::policy_for(&ctx, "stock.adjustment", None, amount("1000"))
            .await?
            .steps,
        vec!["manager"],
        "the tiered one still wins above its minimum"
    );
    Ok(())
}

/// Two decisions arriving together leave exactly one.
///
/// Both write the same step row, and that is what makes them collide:
/// SurrealDB notices two transactions writing one key, not one reading what the
/// other wrote (ADR 0014). Whoever loses finds the step already decided.
///
/// The two are run against the same workspace rather than raced, because an
/// in-memory database is not an oracle for concurrency — it misses about one
/// collision in fifty, so a racing test would be green most of the time, which
/// is worse than no test. What is asked here is the question a race would ask:
/// after two decisions, how many are recorded, and how many times did the
/// effect run?
// invariant 136 147
#[tokio::test]
async fn two_decisions_arriving_together_leave_exactly_one() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager"]).await?;
    let one = acting_as(&_db, &handle, "decider@example.com").await?;
    let two = acting_as(&_db, &handle, "third@example.com").await?;

    let first = approval::decide(&one, effects(), &steps[0], "approved").await?;
    let second = approval::decide(&two, effects(), &steps[0], "approved").await;

    assert_eq!(first, approval::Outcome::Approved);
    let refused = second.expect_err("the second decision must find it already decided");
    assert_eq!(refused.code, "approvals.already_resolved");

    // One decision on the row, one effect, one resolved request.
    let decided: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT decision, record::id(decided_by) AS by FROM approval_step
             WHERE request = type::record('approval_request', $r)",
        )
        .bind(("r", request.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(decided.len(), 1);
    assert_eq!(decided[0]["decision"], "approved");
    assert_eq!(
        decided[0]["by"].as_str(),
        Some(whoever(&one).as_str()),
        "the first decider is the one on the row"
    );
    assert_eq!(how_many_posted(&handle).await?, 1, "one effect, not two");
    assert_eq!(state_of(&handle, &request).await?, "approved");
    Ok(())
}

/// A resolved request accepts no further decision, whichever way it was
/// resolved and whichever step is named.
// invariant 140
#[tokio::test]
async fn a_resolved_instance_accepts_no_further_decision() -> Result<()> {
    for (how, expect_posted) in [("approved", 1usize), ("rejected", 0usize)] {
        let (_db, handle, request, steps) = asked(&["manager", "owner"]).await?;
        let manager = acting_as(&_db, &handle, "decider@example.com").await?;
        let owner = acting_as(&_db, &handle, "owner@example.com").await?;

        // Resolve it: either by rejecting the first step, or by taking both.
        if how == "rejected" {
            approval::decide(&manager, effects(), &steps[0], "rejected").await?;
        } else {
            approval::decide(&manager, effects(), &steps[0], "approved").await?;
            approval::decide(&owner, effects(), &steps[1], "approved").await?;
        }

        // Every step of it, named again, by somebody senior enough.
        for step in &steps {
            let refused = approval::decide(&owner, effects(), step, "approved")
                .await
                .expect_err("a resolved request is over");
            assert_eq!(
                refused.code, "approvals.already_resolved",
                "{how}: naming step {step} again"
            );
        }
        assert_eq!(how_many_posted(&handle).await?, expect_posted, "{how}");
        assert_eq!(state_of(&handle, &request).await?, how);
    }
    Ok(())
}

/// A server that dies between the decision and the effect leaves neither.
///
/// It cannot die between them: they are one transaction, and that is the whole
/// design. So the way to ask the question is to make the **effect** fail — the
/// nearest thing to the server stopping half way — and see what is left. The
/// step must be undecided, the request pending, and nothing posted.
///
/// This is why an effect is SurrealQL and not a Rust handler. A handler cannot
/// be inside a database transaction, so a product whose approved work ran after
/// the decision would have a window where the decision is recorded and the work
/// is not, and no way to tell that from work that simply has not happened yet.
#[tokio::test]
async fn a_server_that_dies_between_the_decision_and_the_effect_leaves_neither() -> Result<()> {
    let (_db, handle, request, steps) = asked(&["manager"]).await?;
    let decider = acting_as(&_db, &handle, "decider@example.com").await?;

    // An effect that cannot finish: the table it writes to demands a field the
    // request does not carry. Whatever the reason, the transaction stops in the
    // middle, which is the shape of a server stopping in the middle.
    static BROKEN: [approval::EffectDef; 1] = [approval::EffectDef {
        action: "stock.post_adjustment",
        subject: "stock.adjustment",
        summary: "An effect that fails half way",
        body: "CREATE posted SET what = $input.move; THROW 'the machine stopped';",
        stopped: "",
    }];

    let stopped = approval::decide(&decider, &BROKEN, &steps[0], "approved")
        .await
        .expect_err("the effect failed, so the decision must not stand");

    assert_ne!(
        stopped.code, "approvals.already_resolved",
        "it failed for the effect's reason, not for having been decided"
    );
    assert_eq!(
        state_of(&handle, &request).await?,
        "pending",
        "the request was resolved although its effect never finished"
    );
    assert_eq!(
        how_many_posted(&handle).await?,
        0,
        "half of the effect survived"
    );
    let decided: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT decision FROM approval_step WHERE decision != NONE")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        decided.is_empty(),
        "the step was marked decided although the effect never finished: {decided:?}"
    );

    // And afterwards, with an effect that works, the same step decides
    // normally: nothing was left in a state that blocks a second attempt.
    approval::decide(&decider, effects(), &steps[0], "approved").await?;
    assert_eq!(how_many_posted(&handle).await?, 1);
    Ok(())
}

/// A module hears that its request ended without a yes in the transaction that
/// ends it, by one road: refused by a decider or withdrawn by the asker, at the
/// first step or a later one. A yes never runs it, and a module that cannot
/// let go takes the decision with it.
#[tokio::test]
async fn a_request_that_ends_without_a_yes_tells_its_module_in_the_same_write() -> Result<()> {
    static HEARS: [approval::EffectDef; 1] = [approval::EffectDef {
        action: "stock.post_adjustment",
        subject: "stock.adjustment",
        summary: "Say how the request ended",
        body: "CREATE posted SET what = 'approved';",
        stopped: "CREATE posted SET what = string::join(' ', 'stopped', $about, $input.move,
                      $request_id, record::id($asker), record::id($decider)), on_day = $today;",
    }];
    static CANNOT: [approval::EffectDef; 1] = [approval::EffectDef {
        stopped: "CREATE posted SET what = 'half'; THROW 'the document is stuck';",
        ..HEARS[0]
    }];
    for (route, signed_first) in [
        ("refused", false),
        ("refused", true),
        ("withdrawn", false),
        ("withdrawn", true),
        ("approved", false),
    ] {
        let (db, handle, request, steps) = asked(&["manager", "manager"]).await?;
        let first = acting_as(&db, &handle, "decider@example.com").await?;
        let second = acting_as(&db, &handle, "third@example.com").await?;
        let asker = acting_as(&db, &handle, "asker@example.com").await?;
        let mut step = &steps[0];
        if signed_first || route == "approved" {
            approval::decide(&first, &HEARS, step, "approved").await?;
            assert_eq!(how_many_posted(&handle).await?, 0, "one yes ends nothing");
            step = &steps[1];
        }
        let (who, decision) = match route {
            "refused" => (&second, "rejected"),
            "withdrawn" => (&asker, "rejected"),
            _ => (&second, "approved"),
        };
        if decision == "rejected" {
            assert!(
                approval::decide(who, &CANNOT, step, decision)
                    .await
                    .is_err()
            );
            assert_eq!(state_of(&handle, &request).await?, "pending");
            assert_eq!(how_many_posted(&handle).await?, 0);
        }
        approval::decide(who, &HEARS, step, decision).await?;
        let told: Vec<String> = handle
            .conn()
            .query("SELECT VALUE what FROM posted")
            .await?
            .take(0)?;
        let wanted = if decision == "approved" {
            "approved".to_owned()
        } else {
            format!(
                "stopped stock_move:one stock_move:one {request} {} {}",
                asker.actor(),
                who.actor()
            )
        };
        assert_eq!(told, [wanted], "{route}, signed first: {signed_first}");
    }
    Ok(())
}

/// What a request was asked with reaches the row, whole.
///
/// It did not, for an afternoon, and nothing noticed: `amount` was written as
/// `IF $amount ?? NONE = NONE THEN NONE ELSE …`, and `??` binds **looser** than
/// `=` in SurrealQL — so that parses as `$amount ?? (NONE = NONE)` and takes the
/// NONE branch exactly when there *is* a value. Every amount was stored as
/// nothing. Every test passed, because every one of them wrote an amount and
/// none of them read one back.
///
/// The tier a request was matched against is the thing that most needs to be on
/// the row: the policy that applied when it was asked is what a decision has to
/// be judged by, and a price that moves afterwards must not change who was
/// allowed to approve it.
#[tokio::test]
async fn what_a_request_was_asked_with_is_what_the_row_carries() -> Result<()> {
    let (_db, handle) = ready().await?;
    a_policy(&handle, "stock.adjustment", None, "0", &["manager"]).await?;
    let asker = acting_as(&_db, &handle, "asker@example.com").await?;

    let request = approval::ask(
        &asker,
        approval::Asking {
            subject: "stock.adjustment",
            transition: Some("counted->posted"),
            about: Some("stock_move:one"),
            amount: amount("1234.56"),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": "stock_move:one", "why": "a recount" }),
        },
    )
    .await?;

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT subject, transition, about, <string>amount AS amount, action, input,
                    record::id(requested_by) AS asked_by
             FROM type::record('approval_request', $r)",
        )
        .bind(("r", request))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let row = &rows[0];

    assert_eq!(row["subject"], "stock.adjustment");
    assert_eq!(row["transition"], "counted->posted");
    assert_eq!(row["about"], "stock_move:one");
    assert_eq!(
        row["amount"], "1234.56",
        "the amount the tier was chosen by is not on the row"
    );
    assert_eq!(row["action"], "stock.post_adjustment");
    assert_eq!(row["input"]["why"], "a recount");
    assert_eq!(row["asked_by"].as_str(), Some(whoever(&asker).as_str()));

    // And a request with nothing to weigh carries nothing, which is a different
    // thing from carrying zero: a policy starting at zero applies to it, and a
    // tier of 1000 does not.
    let free = approval::ask(
        &asker,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: None,
            amount: None,
            action: "stock.post_adjustment",
            input: serde_json::json!({}),
        },
    )
    .await?;
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT amount, about FROM type::record('approval_request', $r)")
        .bind(("r", free))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(rows[0]["amount"].is_null(), "{:?}", rows[0]);
    assert!(rows[0]["about"].is_null(), "{:?}", rows[0]);
    Ok(())
}

/// A module's default policy is written once, and never over a policy the
/// workspace already has.
#[tokio::test]
async fn a_default_policy_is_written_only_where_there_is_none() -> Result<()> {
    let (_db, handle) = ready().await?;
    assert!(approval::ensure_default_policy(&handle, "stock.adjustment", &["manager"]).await?);
    assert!(!approval::ensure_default_policy(&handle, "stock.adjustment", &["owner"]).await?);
    a_policy(&handle, "lab.result", None, "0", &["owner", "manager"]).await?;
    assert!(!approval::ensure_default_policy(&handle, "lab.result", &["manager"]).await?);
    let steps: Vec<Vec<String>> = handle
        .conn()
        .query("SELECT VALUE steps FROM approval_policy ORDER BY subject")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        steps,
        vec![
            vec!["owner".to_string(), "manager".to_string()],
            vec!["manager".to_string()],
        ],
        "the workspace's own policy is untouched and the default is the default"
    );
    Ok(())
}

/// An approved request's effect is a module's own write, and a module nobody
/// granted may not be written to.
///
/// The one live path where a module's write went round the entitlement gate. A
/// hook asks it (`Registry::may_run`), a subscriber asks it (`event::drain`),
/// and an effect asked nothing: `approvals.decide` passes `authorize` on its
/// own name, because `approvals` is the platform's, and the effect it then ran
/// was `stock`'s. So a workspace whose stock grant was revoked — or whose trial
/// simply ran out — still had rows written into its stock ledger by a manager
/// pressing approve, rows `stock.moves` then refused to show it.
///
/// Rejecting is still allowed on purpose: it runs nothing of the module's, so a
/// manager can clear what a lapsed module left waiting.
// invariant 9 11
#[tokio::test]
async fn an_effect_of_a_module_the_workspace_may_not_use_is_refused_and_writes_nothing()
-> Result<()> {
    let (db, handle, request, steps) = asked(&["manager"]).await?;

    // The grant goes while the request waits.
    xlarge_platform::entitlement::revoke(&db, "acme", "stock").await?;
    // A context reads what the workspace may use once, at the door, so this is
    // the next request after the revoke.
    let decider = acting_as(&db, &handle, "decider@example.com").await?;

    let refused = approval::decide(&decider, effects(), &steps[0], "approved")
        .await
        .expect_err("stock is not a module this workspace may use any more");
    assert_eq!(refused.code, "entitlement.not_enabled");
    assert_eq!(
        refused.params.get("module").map(String::as_str),
        Some("stock"),
        "the refusal names the module, so a person can be told what to buy back: {refused:?}"
    );
    assert_eq!(
        refused.params.get("action").map(String::as_str),
        Some("stock.post_adjustment")
    );

    // Nothing happened: no row in the module's table, the request still
    // pending, the step still nobody's answer.
    assert_eq!(how_many_posted(&handle).await?, 0, "the effect ran anyway");
    assert_eq!(state_of(&handle, &request).await?, "pending");
    let decisions: Vec<Option<String>> = handle
        .conn()
        .query("SELECT VALUE decision FROM approval_step")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(decisions, vec![None], "the step was decided: {decisions:?}");

    // A trial that ran out on its own is the same answer, with nobody involved:
    // the row is there and enabled, and it is not live.
    xlarge_platform::entitlement::grant(
        &db,
        "acme",
        "stock",
        Some("a trial".into()),
        Some(chrono::Utc::now() - chrono::Duration::days(1)),
    )
    .await?;
    let decider = acting_as(&db, &handle, "decider@example.com").await?;
    let lapsed = approval::decide(&decider, effects(), &steps[0], "approved")
        .await
        .expect_err("a grant that has run out is still a no");
    assert_eq!(lapsed.code, "entitlement.not_enabled");
    assert_eq!(how_many_posted(&handle).await?, 0);

    // And a manager can still say no, because saying no runs nothing of the
    // module's and leaving the step for ever is not a kindness.
    let outcome = approval::decide(&decider, effects(), &steps[0], "rejected").await?;
    assert_eq!(outcome, approval::Outcome::Rejected);
    assert_eq!(state_of(&handle, &request).await?, "rejected");
    assert_eq!(how_many_posted(&handle).await?, 0);
    Ok(())
}

/// The same request while the module is read-only: the answer names the module,
/// the request waits as it was, and the same step is approved once it is open.
#[tokio::test]
async fn an_effect_of_a_read_only_module_waits_until_the_module_is_open() -> Result<()> {
    use xlarge_platform::entitlement;

    let (db, handle, request, steps) = asked(&["manager"]).await?;
    let platform = db.platform().await?;
    let stock = ["stock".to_string()];
    entitlement::mark_read_only(&platform, "acme", &stock).await?;
    let decider = acting_as(&db, &handle, "decider@example.com").await?;
    let refused = approval::decide(&decider, effects(), &steps[0], "approved")
        .await
        .expect_err("stock is read-only");
    assert_eq!(refused.code, "entitlement.read_only", "{refused:?}");
    assert_eq!(how_many_posted(&handle).await?, 0, "the effect ran anyway");
    assert_eq!(state_of(&handle, &request).await?, "pending");

    entitlement::clear_read_only_in(&platform, "acme", &stock).await?;
    let decider = acting_as(&db, &handle, "decider@example.com").await?;
    let outcome = approval::decide(&decider, effects(), &steps[0], "approved").await?;
    assert_eq!(outcome, approval::Outcome::Approved);
    assert_eq!(how_many_posted(&handle).await?, 1);
    Ok(())
}

/// A page nobody signed in to reads neither what waits for a yes nor what
/// became of it, whether or not a module of the workspace is read-only.
#[tokio::test]
async fn a_visitor_reads_no_approval_open_or_read_only() -> Result<()> {
    use xlarge_platform::context::for_a_visitor;

    let (db, handle, request, _) = asked(&["manager"]).await?;
    let platform = db.platform().await?;
    let ids = [request];
    assert_eq!(
        approval::waiting_under(&handle, "stock.adjustment")
            .await?
            .len(),
        1
    );
    assert_eq!(approval::outcomes(&handle, &ids).await?.len(), 1);
    for closed in [vec![], vec!["stock".to_string()]] {
        xlarge_platform::entitlement::mark_read_only(&platform, "acme", &closed).await?;
        let visitor = for_a_visitor(&db, &TenantId::parse("acme")?).await?;
        assert!(
            approval::waiting_under(&visitor, "stock.adjustment")
                .await?
                .is_empty()
        );
        assert!(approval::outcomes(&visitor, &ids).await?.is_empty());
    }
    Ok(())
}

/// The inbox is a page, and the page a caller asks for is the page they get.
///
/// It was a `SELECT` with no `LIMIT` behind an `ActionDef` that took `|ctx, _|`
/// — the input, and with it any limit or cursor, was thrown away — on a surface
/// that is a whole screen. So opening "what waits for me" shipped every
/// undecided step in the workspace, every time, and the client had no way to
/// ask for less or for more. The stocktake flow raises one request per
/// difference, so the set grows with use and never shrinks on its own.
#[tokio::test]
async fn the_inbox_pages_by_key_and_honours_the_limit_it_was_given() -> Result<()> {
    let (db, handle) = ready().await?;
    handle
        .conn()
        .query(POSTED)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    a_policy(&handle, "stock.adjustment", None, "0", &["manager"]).await?;
    let asker = acting_as(&db, &handle, "asker@example.com").await?;
    let manager = acting_as(&db, &handle, "decider@example.com").await?;

    // Nine things waiting, which is more than one page of two and not a
    // multiple of it.
    for n in 0..9 {
        approval::ask(
            &asker,
            approval::Asking {
                subject: "stock.adjustment",
                transition: None,
                about: Some(match n {
                    0 => "a",
                    1 => "b",
                    2 => "c",
                    3 => "d",
                    4 => "e",
                    5 => "f",
                    6 => "g",
                    7 => "h",
                    _ => "i",
                }),
                amount: None,
                action: "stock.post_adjustment",
                input: serde_json::json!({ "move": "stock_move:one" }),
            },
        )
        .await?;
    }

    let whole = approval::inbox(&handle, &whoever(&manager)).await?;
    assert_eq!(whole.len(), 9);
    assert_eq!(
        approval::waiting_for(&handle, &whoever(&manager)).await?,
        9,
        "the dashboard's number is the same list, counted in the database"
    );

    // Walked two at a time, by the cursor the page before handed back.
    for limit in [1, 2, 4, 9, 20] {
        let mut seen: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        // A ceiling, so a cursor that never advances fails rather than never
        // ends.
        for _ in 0..20 {
            let page = xlarge_platform::page::Page {
                cursor: cursor.clone(),
                limit: Some(limit),
                query: None,
            };
            let listing = approval::inbox_page(&handle, &whoever(&manager), &page).await?;
            assert!(
                listing.rows.len() <= limit as usize,
                "a page of {limit} came back with {} rows",
                listing.rows.len()
            );
            seen.extend(listing.rows.iter().map(|row| row.id.clone()));
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let mut unique = seen.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), seen.len(), "a row came back twice: {seen:?}");
        assert_eq!(
            seen,
            whole.iter().map(|row| row.id.clone()).collect::<Vec<_>>(),
            "paging {limit} at a time lost a row or changed the order"
        );
    }

    // And through the door the screen uses, which is where the limit was being
    // thrown away.
    let mut registry = xlarge_platform::registry::Registry::new();
    registry
        .add(approval::definitions(effects()))
        .expect("the approval actions");
    let answer = registry
        .call(
            &manager,
            "approvals.inbox",
            serde_json::json!({ "limit": 3 }),
        )
        .await?;
    assert_eq!(
        answer["rows"].as_array().map(Vec::len),
        Some(3),
        "the action answered {} rows to a caller asking for 3",
        answer["rows"].as_array().map(Vec::len).unwrap_or(0)
    );
    let cursor = answer["nextCursor"]
        .as_str()
        .expect("a page that is not the last one says where it stopped")
        .to_string();

    // The cursor a client hands back is the cursor that takes it further.
    let next = registry
        .call(
            &manager,
            "approvals.inbox",
            serde_json::json!({ "limit": 3, "cursor": cursor }),
        )
        .await?;
    assert_eq!(next["rows"].as_array().map(Vec::len), Some(3));
    assert_ne!(next["rows"][0]["id"], answer["rows"][0]["id"]);

    // The last page says nothing about a next one.
    let all = registry
        .call(
            &manager,
            "approvals.inbox",
            serde_json::json!({ "limit": 200 }),
        )
        .await?;
    assert_eq!(all["rows"].as_array().map(Vec::len), Some(9));
    assert!(
        all.get("nextCursor").is_none(),
        "the last page carried a cursor: {all}"
    );
    Ok(())
}

/// A dealer's order and a script's change wait for a yes as a person's do, and
/// neither asker has an account: the inbox is still read, and says who asked.
#[tokio::test]
async fn an_inbox_with_a_request_no_person_made_is_read() -> Result<()> {
    let (db, handle) = ready().await?;
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    for asker in ["dealer:abc", "script:abc", "system"] {
        let request = a_request(&handle, asker).await?;
        a_step(&handle, &request, 1, "owner").await?;
    }
    let mut asked_by: Vec<String> = approval::inbox(&handle, &whoever(&owner))
        .await?
        .into_iter()
        .map(|row| row.requested_by)
        .collect();
    asked_by.sort();
    assert_eq!(
        asked_by,
        [
            "identity.a_dealer",
            "identity.a_script",
            "identity.the_machine"
        ]
    );
    // Typed into, it is read too.
    let page = xlarge_platform::page::Page {
        query: Some("adjustment".into()),
        ..Default::default()
    };
    let found = approval::inbox_page(&handle, &whoever(&owner), &page).await?;
    assert_eq!(found.rows.len(), 3);
    Ok(())
}

/// Who a row names, for each who may write one: a word a screen can say, never
/// an empty text, and an address only where there is an account.
#[tokio::test]
async fn whoever_acted_has_a_name() -> Result<()> {
    let (_db, handle) = ready().await?;
    let owner = person(&handle, "owner@example.com").await?;
    for (id, name) in [
        (owner.as_str(), Some("owner@example.com")),
        ("system", Some("identity.the_machine")),
        ("operator", Some("identity.the_operator")),
        ("console:7", Some("identity.the_operator")),
        ("script:one", Some("identity.a_script")),
        ("dealer:one", Some("identity.a_dealer")),
        ("portal:one", Some("identity.a_visitor")),
        ("guest:one", Some("identity.a_visitor")),
        ("public", Some("identity.a_visitor")),
        ("nobody-we-know", None),
    ] {
        let mut response = handle
            .conn()
            .query("RETURN fn::named(type::record('app_user', $id))")
            .bind(("id", id.to_string()))
            .await
            .map_err(AppError::from)?;
        let named: Option<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(named.as_deref(), name, "{id}");
        for lang in ["en", "tr", "de"] {
            let Some(code) = name.filter(|name| name.starts_with("identity.")) else {
                continue;
            };
            let said = xlarge_platform::i18n::say(lang, code, &[]);
            assert!(!said.is_empty() && said != code, "{lang} {code}");
        }
    }
    let mut response = handle
        .conn()
        .query("RETURN fn::named(NONE)")
        .await
        .map_err(AppError::from)?;
    let nobody: Option<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(nobody, None);
    Ok(())
}

#[tokio::test]
async fn approval_search_limits_description_reads_and_resumes_after_an_empty_page() -> Result<()> {
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
    static READS: AtomicUsize = AtomicUsize::new(0);
    let (db, handle) = ready().await?;
    let asker = person(&handle, "asker@example.com").await?;
    let manager = acting_as(&db, &handle, "decider@example.com").await?;
    for _ in 0..101 {
        let request = a_request(&handle, &asker).await?;
        a_step(&handle, &request, 0, "manager").await?;
    }
    let mut registry = Registry::new();
    registry.add(approval::definitions(effects()))?;
    registry.add([
        ActionDef {
            name: "stock.post_adjustment",
            kind: ActionKind::Write,
            permission: "stock.write",
            confirm: false,
            script_safe: false,
            summary: "Test write",
            personal: &[],
            handler: |_, _| Box::pin(async { unreachable!() }),
        },
        ActionDef {
            name: "stock.description",
            kind: ActionKind::Read,
            permission: "stock.read",
            confirm: false,
            script_safe: false,
            summary: "Count the reads",
            personal: &[],
            handler: |_, _| {
                Box::pin(async {
                    READS.fetch_add(1, Ordering::Relaxed);
                    Ok(json!({"name":"Bolt"}))
                })
            },
        },
    ])?;
    registry.declare_approval_labels(
        "stock",
        &[xlarge_platform::manifest::ApprovalLabel {
            actions: vec!["stock.post_adjustment".into()],
            reads: "stock.description".into(),
            fields: vec!["name".into()],
            money: None,
        }],
    )?;
    let first = registry
        .call(&manager, "approvals.inbox", json!({"query":"absent"}))
        .await?;
    assert_eq!(READS.load(Ordering::Relaxed), 100);
    assert_eq!(first["rows"], json!([]));
    assert!(first["nextCursor"].is_string());
    let rest = registry
        .call(
            &manager,
            "approvals.inbox",
            json!({"query":"absent", "cursor":first["nextCursor"]}),
        )
        .await?;
    assert_eq!(READS.load(Ordering::Relaxed), 101);
    for query in ["asker@", "adjustment"] {
        READS.store(0, Ordering::Relaxed);
        let direct = registry
            .call(
                &manager,
                "approvals.inbox",
                json!({"query":query,"limit":3}),
            )
            .await?;
        assert_eq!(direct["rows"].as_array().unwrap().len(), 3);
        assert_eq!(
            READS.load(Ordering::Relaxed),
            3,
            "only describe the rows returned by the database"
        );
    }
    assert!(rest.get("nextCursor").is_none());
    Ok(())
}

mod outcomes {
    use super::*;
    use approval::RequestOutcome::{Ran, Refused, Waiting};
    use serde_json::json;
    use xlarge_platform::registry::{ActionDef, ActionKind, Registry};

    #[tokio::test]
    async fn the_record_is_the_one_created_even_for_a_concurrent_reader() -> Result<()> {
        let (db, handle) = ready().await?;
        let reader = handle.own_session().await?;
        handle.conn().query(POSTED).await?.check()?;
        xlarge_platform::entitlement::grant(&db, "acme", "approvals", None, None).await?;
        a_policy(&handle, "action:stock.post", None, "0", &["manager"]).await?;
        let asker = acting_as(&db, &handle, "asker@example.com").await?;
        let decider = acting_as(&db, &handle, "decider@example.com").await?;
        let mut registry = Registry::new();
        registry.add(approval::definitions(effects()))?;
        registry.add([ActionDef {
            name: "stock.post",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Post a move",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if input["closed"] == true {
                        return Err(AppError::new("stock.closed"));
                    }
                    let rows: Vec<serde_json::Value> = ctx
                        .handle()
                        .conn()
                        .query("CREATE posted SET what = 'move' RETURN record::id(id) AS id")
                        .await?
                        .take(0)?;
                    Ok(rows[0].clone())
                })
            },
        }])?;

        for closed in [false, true] {
            let answer = registry
                .call(&asker, "stock.post", json!({"closed": closed}))
                .await?;
            let id = answer["request"].as_str().expect("gated").to_owned();
            let ids = std::slice::from_ref(&id);
            let step = &approval::inbox(decider.handle(), &whoever(&decider)).await?[0];
            assert_eq!(step.request, id);
            assert_eq!(approval::outcomes(&reader, ids).await?[&id], Waiting);
            let decide = registry.call(
                &decider,
                "approvals.decide",
                json!({"step": step.id, "decision": "approved"}),
            );
            let (decision, during) = tokio::try_join!(decide, async {
                let started = std::time::Instant::now();
                // bounded: every pending read checks TEST_BUDGET below.
                loop {
                    let observed = approval::outcomes(&reader, ids).await?;
                    if !matches!(
                        observed[&id],
                        Waiting | approval::RequestOutcome::ExecutionUnknown
                    ) {
                        break Ok(observed);
                    }
                    assert!(started.elapsed() < xlarge_platform::db::TEST_BUDGET);
                    tokio::task::yield_now().await;
                }
            })?;
            let expected = if closed {
                assert_eq!(decision["ran"], "stock.closed");
                Refused {
                    code: "stock.closed".into(),
                }
            } else {
                let made: Vec<String> = handle
                    .conn()
                    .query("SELECT VALUE record::id(id) FROM posted")
                    .await?
                    .take(0)?;
                assert_eq!(made.len(), 1);
                Ran {
                    record: Some(made[0].clone()),
                }
            };
            assert_eq!(during[&id], expected);
            assert_eq!(approval::outcomes(&reader, ids).await?[&id], expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn old_results_and_follow_up_requests_never_supply_a_guessed_record() -> Result<()> {
        let (_db, handle) = ready().await?;
        let asker = person(&handle, "asker@example.com").await?;
        handle.conn().query("
            FOR $row IN [{ key: 'old', ran: 'done' }, { key: 'next', ran: 'waiting', written: 'another' },
                         { key: 'running' }, {key:'another',ran:'waiting',written:'last'},
                         {key:'last',ran:'done',written:'made'}, {key:'loop',ran:'waiting',written:'loop'},
                         {key:'no',ran:'waiting',written:'rejected'}, {key:'rejected',state:'rejected'},
                         {key:'failed',ran:'waiting',written:'bad'}, {key:'bad',ran:'stock.closed'}] {
                CREATE type::record('approval_request', $row.key) SET
                    subject = 'action:stock.post', action = 'stock.post', input = { id: 'input' },
                    about = 'stock_move:one', requested_by = type::record('app_user', $asker),
                    state = $row.state ?? 'approved', ran = $row.ran, written = $row.written;
            }").bind(("asker", asker)).await?.check()?;
        let rows = approval::outcomes(
            &handle,
            &[
                "old".into(),
                "next".into(),
                "running".into(),
                "missing".into(),
                "no".into(),
                "failed".into(),
                "loop".into(),
            ],
        )
        .await?;
        assert_eq!(rows["old"], Ran { record: None });
        assert_eq!(
            rows["next"],
            Ran {
                record: Some("made".into())
            }
        );
        assert_eq!(rows["no"], approval::RequestOutcome::Rejected);
        assert_eq!(
            rows["failed"],
            Refused {
                code: "stock.closed".into()
            }
        );
        assert!(!rows.contains_key("loop"));
        assert!(!rows.contains_key("last"));
        // An exhausted budget must not follow even one more link.
        let mut full: Vec<_> = (0..199).map(|n| format!("missing{n}")).collect();
        full.push("no".into());
        assert!(approval::outcomes(&handle, &full).await?.is_empty());
        full.remove(0);
        assert_eq!(
            approval::outcomes(&handle, &full).await?["no"],
            approval::RequestOutcome::Rejected
        );
        assert_eq!(rows["running"], approval::RequestOutcome::ExecutionUnknown);
        assert!(!rows.contains_key("missing"));
        Ok(())
    }

    #[tokio::test]
    async fn a_batch_of_two_hundred_and_no_more() -> Result<()> {
        let (_db, handle) = ready().await?;
        let asker = person(&handle, "asker@example.com").await?;
        let mut ids: Vec<_> = (0..200).map(|i| format!("request{i}")).collect();
        handle
            .conn()
            .query(
                "FOR $key IN $keys {
            CREATE type::record('approval_request', $key) SET
                subject = 'stock.adjustment', action = 'stock.post_adjustment', input = {},
                requested_by = type::record('app_user', $asker);
        }",
            )
            .bind(("asker", asker))
            .bind(("keys", ids.clone()))
            .await?
            .check()?;
        let rows = approval::outcomes(&handle, &ids).await?;
        assert_eq!(rows.len(), 200);
        assert!(ids.iter().all(|id| rows[id] == Waiting));
        ids.push("extra".into());
        assert!(approval::outcomes(&handle, &ids).await.is_err());
        assert!(approval::outcomes(&handle, &[]).await?.is_empty());
        Ok(())
    }
}
