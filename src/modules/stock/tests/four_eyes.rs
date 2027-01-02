//! A stocktake difference is posted by a second person, or it is not posted.
//!
//! The one move a person can make that has nothing behind it: no delivery note,
//! no work order, no customer — just a figure and an assertion that the shelf
//! disagrees with the books. The previous system had a four-eyes rule for
//! sensitive user and permission changes and none at all for stock, so the one
//! write that needed a witness was the one that had none.
//!
//! These tests go through the action, because what is under test here is the
//! *path*: a caller who can raise a request must not be able to reach the
//! ledger any other way. What the database refuses on its own — the asker
//! deciding, one person holding two steps — is proved in
//! `src/platform/tests/approvals.rs` against direct writes.

use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

use xlarge_module_stock::actions;
use xlarge_module_stock::model::Moving;

/// A workspace with stock, two people, and a gate that says who decides.
async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    // A registered workspace, not only a database: `Ctx` opens a door and a
    // door reads the tenant row.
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
    // And a workspace that may use this module. An approval runs the module's
    // own effect, and the platform refuses to run the work of a module a
    // workspace has no grant for — so without this every decision here is
    // `entitlement.not_enabled` before any rule of stock's is reached.
    xlarge_platform::entitlement::grant(&db, "acme", "stock", Some("the fixture".into()), None)
        .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    actions::seed_locations(&handle).await?;

    for (email, role) in [
        ("keeper@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
        // A second manager, so that a manager asking can still be asked about.
        ("other@example.com", Role::Manager),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                // Somebody who could decide: an invitation alone is nobody.
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }

    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID-1".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;

    // The workspace says who decides. Without this nothing can even be asked:
    // a subject nobody configured is blocked rather than free.
    handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'stock.adjustment',
                 steps = ['manager']",
        )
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

fn adjusting(qty: &str) -> Moving {
    Moving {
        sku: "ACID-1".into(),
        lot: None,
        from: "COUNT".into(),
        to: "STOCK".into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    }
}

async fn on_hand(handle: &Handle) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT <string>math::sum(qty) AS q FROM stock_move
             WHERE location.kind = 'internal' GROUP ALL",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|r| r["q"].as_str())
        .unwrap_or("0")
        .to_string())
}

/// The step somebody is waiting on, for this request.
async fn step_of(handle: &Handle, request: &str) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $r) AND decision = NONE
             ORDER BY position ASC LIMIT 1",
        )
        .bind(("r", request.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|r| r.as_str())
        .unwrap_or_default()
        .to_string())
}

/// Asking changes nothing; a second person approving is what writes the ledger.
// invariant 1125
#[tokio::test]
async fn a_stocktake_difference_reaches_the_ledger_only_when_a_second_person_says_so() -> Result<()>
{
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;

    let request = actions::ask_to_adjust(&keeper, adjusting("2")).await?;

    // Nothing yet. Not a line, not a balance.
    assert_eq!(on_hand(&handle).await?, "0", "asking wrote to the ledger");

    let step = step_of(&handle, &request).await?;
    let outcome = approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(outcome, Outcome::Approved);

    // Two lines, and the counting place carries the other side.
    assert_eq!(on_hand(&handle).await?, "2");
    let lines: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT location.code AS place, <string>qty AS qty, reason, reference,
                    by.email AS by
             FROM stock_move ORDER BY place",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["place"], "COUNT");
    assert_eq!(lines[0]["qty"], "-2");
    assert_eq!(lines[1]["place"], "STOCK");
    assert_eq!(lines[1]["qty"], "2");
    assert!(
        lines.iter().all(|l| l["reason"] == "adjustment"),
        "{lines:?}"
    );

    // Who asked is on the line; who allowed it is at the end of the reference.
    assert!(
        lines.iter().all(|l| l["by"] == "keeper@example.com"),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|l| l["reference"] == request.as_str()),
        "a posted adjustment does not point at the request that allowed it: {lines:?}"
    );
    Ok(())
}

/// The counting place is not a place an ordinary move can reach.
///
/// The rule was held only by which action the caller chose to call: a keeper
/// with `stock.write` picked COUNT on the ordinary issue screen — it is on the
/// same unfiltered list of places — and moved 999 kilograms out of it into the
/// warehouse with `stock.transfer`, `stock.issue` or `stock.scrap`. No request
/// was raised, nobody approved anything, and the ledger is append-only, so the
/// invented stock could not even be taken out again. That is precisely the
/// shape the schema's own comment calls the previous system's mistake: the
/// exemption is a property of the place, never of the caller. So the rule is
/// the guard's now, and it holds for every writer.
// invariant 1125
#[tokio::test]
async fn an_ordinary_move_cannot_reach_the_counting_place() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let who = keeper.principal().user.clone();

    // Every ordinary reason: 999 kilograms out of the counting place and into
    // the warehouse, which is stock from nowhere.
    let ordinary = async |reason: &str, from: &str, to: &str, qty: &str| -> Result<AppError> {
        Ok(actions::move_stock(
            &handle,
            &who,
            reason,
            Moving {
                from: from.into(),
                to: to.into(),
                ..adjusting(qty)
            },
            "2026-09-21",
        )
        .await
        .expect_err("stock was moved at the counting place by an ordinary move"))
    };
    for reason in ["transfer", "issue", "scrap", "receipt"] {
        let refused = ordinary(reason, "COUNT", "STOCK", "999").await?;
        assert_eq!(
            refused.code, "stock.counting_place_moves_only_by_approval",
            "{reason} COUNT->STOCK: {refused:?}"
        );
        assert_eq!(refused.field.as_deref(), Some("from"), "{refused:?}");
        assert_eq!(
            refused.params.get("place").map(String::as_str),
            Some("COUNT")
        );
        assert_eq!(on_hand(&handle).await?, "0", "{reason} moved stock");
    }

    // And the other way, which is how stock is made to disappear: ten arrive
    // from the supplier the ordinary way, and none of them go into the count.
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            ..adjusting("10")
        },
        "2026-09-21",
    )
    .await?;
    assert_eq!(on_hand(&handle).await?, "10");
    let refused = ordinary("transfer", "STOCK", "COUNT", "10").await?;
    assert_eq!(
        refused.code, "stock.counting_place_moves_only_by_approval",
        "{refused:?}"
    );
    assert_eq!(refused.field.as_deref(), Some("to"), "{refused:?}");
    assert_eq!(on_hand(&handle).await?, "10", "stock went into the count");

    // And not by calling it an adjustment either: a line that says adjustment
    // and names no approved request is a line nobody allowed. Written straight
    // to the table, because the question is what happens when the handler is
    // not there.
    //
    // The third reference is the one somebody would really try: their own
    // request, raised properly and still waiting for a manager. Asking is free;
    // it is the yes that writes the ledger.
    let waiting = actions::ask_to_adjust(&keeper, adjusting("999")).await?;
    let still_waiting = format!("'{waiting}'");
    for reference in ["NONE", "'not-a-request'", still_waiting.as_str()] {
        let direct = handle
            .guarded(format!(
                "CREATE stock_move SET
                     product = (SELECT VALUE id FROM product ORDER BY id LIMIT 1)[0],
                     location = (SELECT VALUE id FROM stock_location
                                 WHERE code = 'COUNT')[0],
                     qty = -999dec, reason = 'adjustment', reference = {reference},
                     by = type::record('app_user', $by)"
            ))
            .bind("by", who.clone())
            .run()
            .await;
        let direct = match direct {
            Ok(_) => panic!("an adjustment was posted with reference {reference}"),
            Err(err) => err,
        };
        assert_eq!(
            direct.code, "stock.adjustment_needs_approval",
            "reference {reference}: {direct:?}"
        );
        assert_eq!(on_hand(&handle).await?, "10");
    }

    // The approved path still works, which is the whole point of refusing the
    // others: there is one way in and it is somebody else's yes.
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let request = actions::ask_to_adjust(&keeper, adjusting("2")).await?;
    let step = step_of(&handle, &request).await?;
    approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(on_hand(&handle).await?, "12");
    Ok(())
}

/// The person who asked cannot be the person who decides — through the door,
/// and the door is the only way in.
///
/// The asker here is a **manager**, senior enough to decide this on any other
/// request. That is deliberate: with an operator asking, the refusal could come
/// from the rank rule and the test would pass without the separation of duties
/// existing at all. Two rules that refuse the same call are two rules only if a
/// test can tell them apart.
// invariant 1125
#[tokio::test]
async fn whoever_asked_for_an_adjustment_cannot_approve_it() -> Result<()> {
    let (db, handle) = ready().await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let request = actions::ask_to_adjust(&manager, adjusting("2")).await?;
    let step = step_of(&handle, &request).await?;

    let refused = approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("the asker approved their own adjustment");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");
    assert_eq!(on_hand(&handle).await?, "0");

    // And the other manager, who asked nothing, can.
    let other = acting_as(&db, &handle, "other@example.com").await?;
    approval::decide(
        &other,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(on_hand(&handle).await?, "2");
    Ok(())
}

/// And the work itself is not a door. `stock.adjust` exists so the request can
/// name it; calling it is going round the approval rather than through it.
// invariant 1125
#[tokio::test]
async fn the_posting_action_refuses_anybody_who_calls_it_directly() -> Result<()> {
    let (db, handle) = ready().await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let action = actions::definitions()
        .into_iter()
        .find(|def| def.name == "stock.adjust")
        .expect("the posting action is in the build");
    let refused = (action.handler)(manager, serde_json::json!({}))
        .await
        .expect_err("the posting action let a caller in");
    assert_eq!(refused.code, "stock.adjustment_needs_approval");
    assert_eq!(on_hand(&handle).await?, "0");
    Ok(())
}

/// A rejected adjustment leaves the shelf where it was, and cannot be decided
/// again.
// invariant 1125
#[tokio::test]
async fn a_rejected_adjustment_writes_nothing_and_is_over() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;

    let request = actions::ask_to_adjust(&keeper, adjusting("2")).await?;
    let step = step_of(&handle, &request).await?;
    let effects = xlarge_module_stock::approvals::definitions();
    assert_eq!(
        approval::decide(&manager, &effects, &step, "rejected").await?,
        Outcome::Rejected
    );
    assert_eq!(on_hand(&handle).await?, "0");

    let again = approval::decide(&manager, &effects, &step, "approved")
        .await
        .expect_err("a resolved request was decided a second time");
    assert_eq!(again.code, "approvals.already_resolved");
    assert_eq!(on_hand(&handle).await?, "0");
    Ok(())
}

/// The machine cannot approve anything, and neither can a job somebody
/// scheduled.
///
/// The fourth door the spec worries about: an asker who cannot approve their
/// own adjustment schedules work that approves it for them. In this product a
/// job runs as `Principal::system` — user `system`, role `owner` — so the
/// question is what `approvals.decide` does when the decider is the machine,
/// and the answer has to be no. An owner-shaped principal with no person behind
/// it would satisfy every rank rule there is, and it is not the asker, so
/// separation of duties would not catch it either.
// invariant 1125
#[tokio::test]
async fn the_machine_cannot_approve_what_a_person_asked_for() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let request = actions::ask_to_adjust(&keeper, adjusting("2")).await?;
    let step = step_of(&handle, &request).await?;

    let machine = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    assert_eq!(machine.principal().user, "system");
    assert_eq!(machine.principal().role, Role::Owner);

    let refused = approval::decide(
        &machine,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("the machine approved a person's adjustment");
    assert_eq!(on_hand(&handle).await?, "0", "the machine moved stock");

    // And the refusal has to be about who it is, not about something that
    // happened to be in the way. It used to be a 500 out of `fn::role_rank`
    // failing to coerce NONE.
    assert_eq!(
        refused.code, "approvals.a_person_decides",
        "the machine was refused by an accident rather than by a rule"
    );
    assert_eq!(refused.status, 403);

    // The same thing under the door: a step written straight to the table
    // cannot name a decider who is not there either.
    let direct = handle
        .conn()
        .query(
            "UPDATE type::record('approval_step', $s)
                 SET decided_by = app_user:system, decision = 'approved',
                     decided_at = time::now()",
        )
        .bind(("s", step.clone()))
        .await
        .map_err(AppError::from)?
        .check();
    let direct = AppError::from(
        direct.expect_err("a decider who is not a person was written straight to the table"),
    );
    // The field's own assertion, by its code: without it the write is still
    // refused — by `fn::role_rank` failing to coerce NONE inside the event —
    // and that is the accident this replaced. A 400 saying the value is wrong
    // is a rule; a 500 out of a function's argument types is a coincidence that
    // holds until somebody widens the function.
    assert_eq!(direct.code, "db.invalid_value", "{direct:?}");
    assert_eq!(direct.status, 400);
    assert_eq!(on_hand(&handle).await?, "0");
    Ok(())
}

/// An adjustment is posted only under the adjustment's own policy.
///
/// Found by the design review of contract rule 10, 2026-09-18: an effect was
/// chosen by its action name alone, and nothing tied that action to the
/// subject the request was raised under. So a request could be raised under a
/// subject with a gentler policy — one step, anybody — and still name
/// `stock.adjust` as the work to run, and approving it posted a stocktake
/// difference that the adjustment policy never saw. Four eyes, gone round by
/// choosing which door to knock on.
// invariant 1125
#[tokio::test]
async fn an_adjustment_cannot_be_posted_under_another_subjects_policy() -> Result<()> {
    let (db, handle) = ready().await?;

    // A subject whose policy anyone may satisfy: one step, operator.
    handle
        .conn()
        .query("CREATE approval_policy SET subject = 'errands.coffee', steps = ['operator']")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    // Raised by the manager under the gentle subject, naming the stock effect,
    // with input it chose — a hundred drums out of nowhere.
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let product: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM product ORDER BY id LIMIT 1;
             ",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let places: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code, record::id(id) AS id FROM stock_location")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let id_of = |code: &str| {
        places
            .iter()
            .find(|p| p["code"] == code)
            .and_then(|p| p["id"].as_str())
            .expect("a seeded place")
            .to_string()
    };
    let asking = serde_json::json!({
        "product": product[0],
        "lot": null,
        "from": id_of("COUNT"),
        "to": id_of("STOCK"),
        "qty": "100",
    });

    // The first door: a request's subject and action belong to one module, so
    // stock's work cannot be asked for under an errand's name at all.
    let refused = approval::ask(
        &manager,
        approval::Asking {
            subject: "errands.coffee",
            transition: None,
            about: None,
            amount: None,
            action: "stock.adjust",
            input: asking.clone(),
        },
    )
    .await
    .expect_err("stock's work was asked for under an errand's name");
    assert_eq!(refused.code, "approvals.action_of_another_module");

    // The second, for a request that went round the first — written straight to
    // the table, the way every rule in this product is proved: the question is
    // what happens when the handler is not there.
    let manager_id: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM app_user WHERE email = 'manager@example.com'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let written: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "LET $request = (CREATE approval_request SET
                 subject = 'errands.coffee',
                 requested_by = type::record('app_user', $asker),
                 action = 'stock.adjust',
                 input = $input
             RETURN VALUE id)[0];
             CREATE approval_step SET request = $request, position = 1,
                 needs_role = 'operator';
             RETURN record::id($request);",
        )
        .bind((
            "asker",
            manager_id[0].as_str().unwrap_or_default().to_string(),
        ))
        .bind(("input", asking))
        .await
        .map_err(AppError::from)?
        .take(2)
        .map_err(AppError::from)?;
    let request = written[0].as_str().expect("a request").to_string();
    let step = step_of(&handle, &request).await?;

    // Anybody may decide an errand; nobody may post an adjustment by one.
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let refused = approval::decide(
        &keeper,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("an adjustment was posted under an errand's policy");
    assert_eq!(refused.code, "approvals.effect_not_for_this_subject");
    assert_eq!(on_hand(&handle).await?, "0", "the ledger moved");
    Ok(())
}

/// An agent cannot approve anything, whose token it carries.
///
/// Found by the attack of 2026-09-18. The machine was refused by name, and an
/// agent was not: `issue_agent_session` opens a session with the full authority
/// of the person it was issued for, and the agent server offers every action as
/// a tool — `approvals.decide` among them. So a manager's agent could approve
/// what a keeper asked for, and four eyes were two eyes and a model. A second
/// pair of eyes is a person's, which is the whole of what the rule is for.
// invariant 1125
#[tokio::test]
async fn an_agent_cannot_approve_even_with_a_manager_s_authority() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let request = actions::ask_to_adjust(&keeper, adjusting("2")).await?;
    let step = step_of(&handle, &request).await?;

    let grant = identity::issue_agent_session(&handle, "manager@example.com").await?;
    let agent = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let refused = approval::decide(
        &agent,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("an agent approved an adjustment");
    assert_eq!(refused.code, "approvals.a_person_decides");
    assert_eq!(
        on_hand(&handle).await?,
        "0",
        "the agent's approval moved stock"
    );

    // And the manager, in person, can.
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(on_hand(&handle).await?, "2");
    Ok(())
}

/// Asked in tonnes, decided in kilograms. The request carries the quantity in
/// the product's own unit, so a policy judging size is not slipped under by
/// typing `2` and `TON`, and the approved move posts what the request said.
#[tokio::test]
async fn an_adjustment_asked_for_in_another_unit_is_decided_on_the_stock_unit_s_amount()
-> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;

    let request = actions::ask_to_adjust(
        &keeper,
        Moving {
            unit: Some("TON".into()),
            ..adjusting("2")
        },
    )
    .await?;
    let asked: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT <string>amount AS amount, input.qty AS qty
             FROM type::record('approval_request', $request)",
        )
        .bind(("request", request.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["amount"], "2000", "{asked:?}");
    assert_eq!(asked[0]["qty"], "2000", "{asked:?}");

    let step = step_of(&handle, &request).await?;
    approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(on_hand(&handle).await?, "2000");
    Ok(())
}

/// A request waits; the product's unit is changed meanwhile. The number it
/// carries was counted in the old unit, so approving it would book two
/// thousand kilograms as two thousand grams. The approval is refused, and
/// nothing reaches the ledger.
#[tokio::test]
async fn an_adjustment_is_refused_if_the_product_s_unit_changed_while_it_waited() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;

    let request = actions::ask_to_adjust(
        &keeper,
        Moving {
            unit: Some("TON".into()),
            ..adjusting("2")
        },
    )
    .await?;
    let acid = xlarge_module_products::published::by_sku(&handle, "ACID-1")
        .await?
        .expect("the product");
    let now = xlarge_module_products::actions::get(&handle, &acid.id).await?;
    xlarge_module_products::actions::update(
        &handle,
        &acid.id,
        serde_json::from_value(serde_json::json!({ "version": now.version, "unit": "G" }))
            .expect("a change"),
    )
    .await?;

    let step = step_of(&handle, &request).await?;
    let refused = approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("two tonnes booked as grams");
    assert_eq!(refused.code, "stock.unit_changed");
    assert_eq!(on_hand(&handle).await?, "0", "a refused approval posted");
    Ok(())
}

/// Stock given out above the owner's tier waits for a second person, and the
/// person who asked cannot approve it; below the tier it goes at once (spec
/// 133). With no tier at all an issue is what it always was.
#[tokio::test]
async fn stock_given_out_above_the_owner_s_tier_waits_for_a_second_person() -> Result<()> {
    let (db, handle) = ready().await?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    actions::move_stock(
        &handle,
        &keeper.principal().user,
        "receipt",
        Moving {
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            ..adjusting("30")
        },
        "2026-10-14",
    )
    .await?;
    let giving = |qty: &str| Moving {
        from: "STOCK".into(),
        to: "PRODUCTION".into(),
        ..adjusting(qty)
    };

    // No tier: given out at once.
    let given = actions::issue(&keeper, giving("12")).await?;
    assert!(given.is_array(), "{given}");
    assert_eq!(on_hand(&handle).await?, "18");

    // The owner's tier: from ten, a manager says yes.
    handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'stock.issuing', from_amount = 10dec,
                 steps = ['manager']",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    // Below it, at once.
    actions::issue(&keeper, giving("3")).await?;
    assert_eq!(on_hand(&handle).await?, "15");

    // Ten waits, and nothing has left the shelf: a manager asking too.
    let waiting = actions::issue(&manager, giving("10")).await?;
    assert_eq!(waiting["waiting"], true, "{waiting}");
    assert_eq!(on_hand(&handle).await?, "15", "asking gave stock out");
    let request = waiting["request"].as_str().expect("a request").to_string();
    let step = step_of(&handle, &request).await?;

    // The person who asked cannot say yes to it.
    let refused = approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await
    .expect_err("the asker approving their own");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");
    assert_eq!(on_hand(&handle).await?, "15");

    // Another manager does, and the two lines are written in that
    // transaction.
    let other = acting_as(&db, &handle, "other@example.com").await?;
    let outcome = approval::decide(
        &other,
        &xlarge_module_stock::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(outcome, Outcome::Approved);
    assert_eq!(on_hand(&handle).await?, "5");
    let lines: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT location.code AS place, <string>qty AS qty, by.email AS by FROM stock_move
             WHERE reference = $request ORDER BY place",
        )
        .bind(("request", request.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["place"], "PRODUCTION");
    assert_eq!(lines[0]["qty"], "10");
    assert_eq!(lines[1]["place"], "STOCK");
    assert_eq!(lines[1]["qty"], "-10");
    assert!(lines.iter().all(|line| line["by"] == "manager@example.com"));

    // To a customer, an issue under a tier is refused: that is a delivery.
    let to_a_customer = actions::issue(
        &keeper,
        Moving {
            to: "CUSTOMER".into(),
            ..giving("10")
        },
    )
    .await
    .expect_err("a delivery, not an issue");
    assert_eq!(to_a_customer.code, "stock.issue_to_a_customer");
    Ok(())
}
