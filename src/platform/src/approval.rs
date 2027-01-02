//! Somebody asks; somebody else decides.
//!
//! One primitive, in the platform, because every module that ever needs an
//! approval needs the same one. A module says *this is gated* and what it is
//! worth; this decides who has to agree, records the request, and runs the
//! module's own action once — and only once — when they have.
//!
//! The rules that matter are in `schema/tenant.surql`, not here. A rule kept in
//! Rust is a rule a second caller can go round, and the previous system proved
//! it: separation of duties was one `if` in one route, over a nullable column,
//! and the test that was supposed to hold it mirrored the handler's own
//! predicate instead of calling the handler. This file is the path a module
//! takes; `tests/approvals.rs` writes straight to the database to show that the
//! path is not what makes the rules true.

use rust_decimal::Decimal;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

mod definitions;
mod policy;
mod request;
mod standing;
mod waiting;

pub use definitions::definitions;
pub use policy::{
    ANY_WRITE, BULK, Policy, any_write, applies, ensure_default_policy, gated_write, may_be_gated,
    policy_for,
};
pub use request::{
    ApprovedWrite, Asking, RequestOutcome, Requests, WaitingRequest, approved_write, ask,
    asked_for_any, assign_companies, belongs_to, outcomes, ran, requests_in, waiting_under,
    waiting_under_with_company,
};
pub(crate) use request::{asked_again, ran_with_record};
pub(crate) use standing::{Standing, standings};
pub use waiting::{
    Pending, Waiting, current_role, inbox, inbox_page, pending_asked_by, waiting_for, waiting_on,
};

use request::checked;
pub(crate) use request::{asked_for_write, write_destination};
use waiting::of_their_companies;

/// Every row of `$asks` written as a request and its steps.
const WRITE_REQUESTS: &str = "
    FOR $ask IN $asks {
        IF record::exists(type::record('company', $ask.company)) = false {
            THROW '{\"code\":\"identity.not_in_company\"}'
        };
        LET $request = type::record('approval_request', $ask.id);
        CREATE type::record('approval_request', $ask.id) SET
            subject = $ask.subject,
            created_at = type::datetime($ask.received),
            -- `?? NONE`, because a Rust `None` crosses the driver as NULL and an
            -- `option<string>` column takes NONE and refuses NULL. Two words for
            -- absence, and the column only knows one of them.
            about = $ask.about ?? NONE,
            transition = $ask.transition ?? NONE,
            -- Cast, because a decimal crosses the driver as text: bound raw it
            -- reaches a `decimal` column as a string and is refused there.
            -- The brackets are load-bearing. `??` binds **looser** than `=` in
            -- SurrealQL, which is the opposite of most languages, so
            -- `$amount ?? NONE = NONE` parses as `$amount ?? (NONE = NONE)` and
            -- takes the NONE branch exactly when there *is* a value. This
            -- stored every amount as nothing for an afternoon, silently,
            -- because nothing read one back.
            amount = IF ($ask.amount ?? NONE) = NONE THEN NONE
                     ELSE type::decimal($ask.amount) END,
            requested_by = type::record('app_user', $ask.asker),
            company = type::record('company', $ask.company),
            action = $ask.action, input = $ask.input,
            reviewed = $ask.reviewed ?? NONE,
            approval_chain = $ask.approval_chain, triggered_by = $ask.trigger ?? NONE, automated = $ask.automated ?? NONE,
            on_delivery = $ask.on_delivery ?? NONE, unknown_origin = $ask.unknown_origin ?? NONE,
            -- An explicit empty list needs no legacy link recovery.
            asked_before = $ask.asked_before.map(|$one| type::record('app_user', $one));
        FOR $at IN $ask.steps {
            -- The id is the server's, and sortable (ADR 0007): lexicographic
            -- order is creation order. The inbox pages by it, so what has
            -- waited longest is the first page and a cursor can say where it
            -- stopped. A bare `CREATE` takes whatever random key the database
            -- draws, which orders by nothing at all.
            CREATE type::record('approval_step', $at.id) SET
                request = $request,
                position = $at.position,
                needs_role = $at.needs_role
        }
    };
";

/// A write of many records asked rather than done (spec 133), when the
/// owner gave `BULK` a tier as high as the records it names (`ids`): the
/// request waits in the approvers' inbox, and its work runs when it is
/// approved. None when no tier covers it, and the write runs now.
pub async fn asked_for_many(
    ctx: &Ctx,
    action: &str,
    input: &serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    let count = input
        .get("ids")
        .and_then(|ids| ids.as_array())
        .map_or(0, Vec::len);
    let amount = Decimal::from(count);
    if !applies(ctx.handle(), BULK, None, amount).await? {
        return Ok(None);
    }
    let request = ask(
        ctx,
        Asking {
            subject: BULK,
            transition: None,
            about: None,
            amount: Some(amount),
            action,
            input: input.clone(),
        },
    )
    .await?;
    Ok(Some(waiting_answer(
        ctx,
        &request,
        serde_json::json!({
            "count": count,
            "said": {
                "code": if count == 1 { "approvals.one_waiting" } else { "approvals.many_waiting" },
                "params": { "count": count.to_string() }
            },
        }),
    )))
}

/// The answer of a write that asked for an approval instead of being made:
/// `answer` with the request on it. It also tells the call (`ctx`) so, and that
/// is what makes the write a pending one (`registry::Dispatched`): the fields
/// are for whoever reads the answer, and a record may have its own of the same
/// name.
pub fn waiting_answer(
    ctx: &Ctx,
    request: &str,
    mut answer: serde_json::Value,
) -> serde_json::Value {
    ctx.waits_for(request);
    answer["request"] = request.into();
    answer["waiting"] = true.into();
    answer
}

/// [`ask`], by a module that knows whose company the work lands in: a stock
/// difference is about a product, which every company shares, and changes one
/// company's shelf.
pub async fn ask_in(ctx: &Ctx, asking: Asking<'_>, company: Option<&str>) -> Result<String> {
    let (id, row) = checked(ctx, asking, company).await?;
    ctx.handle()
        .guarded(WRITE_REQUESTS)
        .bind("asks", vec![row])
        .run()
        .await?;
    Ok(id)
}

/// What a module wants done when one of its requests is approved.
///
/// **SurrealQL, and `&'static str`, and both for the same reason.** The spec
/// asks that the decision and its effect be one transaction: a server that dies
/// between them must leave neither, and the only way to mean that is for the
/// effect to run inside the decision's own transaction. A Rust handler cannot
/// be inside a database transaction, so the effect is the module's own body,
/// declared in its source like a hook or a subscriber and collected by the
/// build.
///
/// `&'static str` because it is spliced into a query body: a `String` could
/// carry a caller's words, and that batch could carry `USE DB` into another
/// workspace. The compiler is what says so, as it does for `page::Source`.
///
/// Inside the body, `$input` is what the request was asked with, `$about` is
/// the row it names and `$asked_by` is everybody who asked, as
/// `Ctx::asked_by` says it.
#[derive(Debug, Clone, Copy)]
pub struct EffectDef {
    /// The action name the request carries, `<module>.<verb>`.
    pub action: &'static str,
    /// The one subject this work may be approved under.
    ///
    /// An effect used to be chosen by its action name alone, and nothing tied
    /// that name to the subject the request was raised under — so a request
    /// raised under a subject with a gentler policy could still name this work
    /// and have it run. Found by the design review of contract rule 10: an
    /// operator approved a hundred-drum stock adjustment through an errand's
    /// one-step policy. The policy is chosen by the subject, so the subject is
    /// what the work has to be bound to.
    pub subject: &'static str,
    /// One line, in English, for whoever reads why something happened.
    pub summary: &'static str,
    /// The work itself.
    pub body: &'static str,
    /// What the module lets go of when its request ends without a yes: refused
    /// by somebody who could decide it, or withdrawn by whoever asked. It runs
    /// in the transaction that ends the request, so a document never waits on
    /// a request that is gone. Empty when nothing of the module's waits.
    ///
    /// Inside it `$input`, `$about`, `$asker`, `$request_id`, `$decider` (who
    /// ended it) and `$today` are what they are in `body`; there is no
    /// `$asked_by`. It names the request in its own `WHERE`, because the
    /// document may have moved on and be waiting on a newer one. It does not run
    /// when the document itself is taken back: that write moves the document and
    /// ends the request with it ([`note_taken_back`]).
    pub stopped: &'static str,
}

/// What a decision did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Decided, and more steps are waiting.
    StillWaiting { steps_left: usize },
    /// The last step said yes, and the effect ran.
    Approved,
    /// Somebody said no, and the whole request is resolved.
    Rejected,
}

/// Anyone who can open the card can stop their own request, so a yes asks for
/// its permission apart. The door's check alone: what the step itself needs is
/// the database's to refuse, with the reason.
pub(crate) fn may_say(ctx: &Ctx, decision: &str) -> Result<()> {
    if decision == "approved"
        && !crate::permission::allows_for(ctx.principal(), "approvals.approve")
    {
        return Err(AppError::forbidden("action.not_allowed")
            .with("action", "approvals.decide")
            .with("permission", "approvals.approve"));
    }
    Ok(())
}

/// Attach the request only to the write that performs its effect. A
/// registry-gated action has a separate call, with its own guards and entry.
pub(crate) async fn prepare_decision(ctx: &Ctx, step: &str, decision: &str) -> Result<Ctx> {
    let asked = waiting_on(ctx.handle(), step).await?;
    if !of_their_companies(ctx.handle(), &asked) {
        return Err(AppError::forbidden("approvals.of_another_company").on_field("step"));
    }
    let mut prepared =
        if decision == "approved" && gated_write(&asked.subject) != Some(&asked.action) {
            ctx.continuing(asked.askers.clone(), asked.approval_chain.clone())
                .with_missing_history(asked.unknown_origin)
        } else {
            ctx.clone()
        };
    prepared.decision = Some(asked.into());
    Ok(prepared)
}

/// Approve or reject one step.
///
/// Everything happens in one transaction: the step is marked, the request is
/// resolved if this was the last word, and the module's own effect runs — or
/// none of it does.
///
/// What this refuses, and why each one is here rather than in a handler:
///
/// - a request of a company the decider is not in (`of_their_companies`);
/// - a step that is not the current one, so an approver cannot reach past
///   somebody who has not decided yet;
/// - any step of a request that is already resolved;
/// - the asker deciding their own request, and one person holding two steps —
///   both of those in the schema, so a second caller cannot go round them.
///
/// Two decisions arriving together both write the same step row, which is what
/// makes them collide: SurrealDB notices two transactions writing one key, not
/// one reading what the other wrote (ADR 0014). One of them wins and the other
/// finds the step already decided.
pub async fn decide(
    ctx: &Ctx,
    effects: &[EffectDef],
    step: &str,
    decision: &str,
) -> Result<Outcome> {
    decide_with_lender(ctx, effects, step, decision, None)
        .await
        .map(|(outcome, ..)| outcome)
}

// Return the lender selected for this transaction with its answer. No
// post-commit read may turn a committed decision into a failed call.
async fn decide_with_lender(
    ctx: &Ctx,
    effects: &[EffectDef],
    step: &str,
    decision: &str,
    reason: Option<&str>,
) -> Result<(Outcome, Option<String>, bool)> {
    // The decider is the session, never something the caller sent. An approval
    // whose approver could be named in the request body is not an approval.
    // A person decides, and the machine is not one.
    //
    // A scheduled job, a migration and the command line all run as
    // `Principal::system`: user `system`, role **owner**, and no row behind it.
    // That satisfies every rank rule there is and it is not the asker, so
    // neither the seniority check nor the separation of duties would catch it —
    // the asker who cannot approve their own adjustment would only have to
    // arrange for something to run. What refused it before this line was
    // `fn::role_rank` failing to coerce NONE, which is an accident rather than
    // a rule: it reached the caller as a 500, and a later `role_rank` that took
    // an option would have opened the door quietly. The schema asserts the same
    // thing, so a direct write cannot go round this.
    //
    // And an agent is not one either. `issue_agent_session` opens a session
    // with the full authority of the person it was issued for, and the agent
    // server offers every action as a tool — this one among them — so a
    // manager's agent could approve what a keeper asked for, and the second
    // pair of eyes would have been a model's. Found by the attack of
    // 2026-09-18. Only a person's own session decides.
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("approvals.a_person_decides")
            .with("kind", ctx.principal().kind.clone()));
    }
    let decider = &ctx.principal().user;
    if decision != "approved" && decision != "rejected" {
        return Err(AppError::internal("approvals.unknown_decision").with("decision", decision));
    }

    // The action this request runs when it is approved, and the body that runs
    // it. Read before the transaction, because what a module declared is part
    // of the build and not of the workspace.
    // Direct platform callers do not come through the registry.
    let prepared;
    let ctx = if ctx.decision.as_ref().is_some_and(|row| row.id == step) {
        ctx
    } else {
        prepared = prepare_decision(ctx, step, decision).await?;
        &prepared
    };
    let handle = ctx.handle();
    let asked = ctx
        .decision
        .as_deref()
        .ok_or_else(|| AppError::internal("approvals.not_decided"))?;
    let effect = effects.iter().find(|def| def.action == asked.action);
    // A write gated as itself (spec 134) has no effect of its own: the
    // registry runs the write once this says yes, as the person who said it.
    let as_itself = gated_write(&asked.subject) == Some(asked.action.as_str());
    if decision == "approved" && as_itself && !ctx.may_use(&asked.action) {
        return Err(AppError::forbidden("entitlement.not_enabled")
            .with("action", asked.action.clone())
            .with("module", crate::entitlement::module_of(&asked.action)));
    }
    let effect = if as_itself { None } else { effect };
    if decision == "approved" && effect.is_none() && !as_itself {
        // A request naming work no module in this build knows how to do. It
        // cannot be approved, because approving it would mean recording that
        // something happened when nothing did.
        return Err(
            AppError::internal("approvals.nothing_to_run").with("action", asked.action.clone())
        );
    }
    // A module whose grant has gone may not be written to, whoever presses the
    // button.
    //
    // The effect is the third way one module's work reaches into another's
    // call, and the two others already ask this: `Registry::may_run` for a hook
    // and `event::drain` for a subscriber, each on the *reaching* module rather
    // than on the action that was called. Without it this one was the way
    // round. `approvals` is the platform's, so `approvals.decide` passes
    // `authorize` on its own name; the effect it then runs is a module's, and a
    // workspace whose `stock` grant was revoked or ran out still had two
    // `stock_move` rows written into its ledger by a manager saying yes — rows
    // `stock.moves` then refuses to show it, which is ADR 0011's "no row means
    // denied" broken in the one direction nobody looks.
    //
    // Only approving. A rejection does none of the module's work: it marks the
    // step, resolves the request and lets go of what waited on it
    // (`EffectDef::stopped`), so a manager can still clear work that a lapsed
    // module left waiting. That is also why the inbox goes on showing it.
    if decision == "approved"
        && let Some(def) = effect
        && !ctx.may_use(def.action)
    {
        tracing::warn!(
            action = def.action,
            tenant = ctx.tenant().as_str(),
            "refused: the effect's module is not one this workspace may use"
        );
        return Err(AppError::forbidden("entitlement.not_enabled")
            .with("action", def.action)
            .with("module", crate::entitlement::module_of(def.action)));
    }

    // The work is held to the read-only modules as the action it names is. The
    // refusal leaves the step and the request as they were, so the same yes is
    // given again once the module is open. A no only lets go of what waited.
    let working = if decision == "approved" {
        ctx.for_approved_work(&asked.action)?
    } else {
        handle.clone()
    };

    // The work is bound to one subject, because the subject is what chose the
    // policy that is deciding now. A request raised under another subject was
    // decided by the wrong people, however many of them said yes. Checked here
    // for a readable refusal, and again inside the transaction below, because
    // a request row is not something this function wrote.
    if let Some(def) = effect
        && def.subject != asked.subject
    {
        return Err(AppError::forbidden("approvals.effect_not_for_this_subject")
            .with("action", def.action)
            .with("subject", asked.subject.clone()));
    }

    // Read into plain objects first, and never dereference a record link with a
    // dot. Inside a transaction `$r.state`, where `$r` holds a record id,
    // answers "Specify a database to use" — measured, and written down as idiom
    // 15 in ADR 0014. A `SELECT` into an object, and then fields of that
    // object, is the shape that works.
    let body = format!(
        "
        LET $step = type::record('approval_step', $step_id);
        LET $s = (SELECT * FROM $step)[0];
        LET $request = $s.request;
        LET $r = (SELECT * FROM $request)[0];
        -- Bind the effect's input at transaction scope. It is protected
        -- inside a 4.1 block. Keep each decision in one RETURN statement.
        LET $input = $r.input;
        RETURN {{
        IF !type::is_record($request, 'approval_request') OR $r.state != 'pending'
            OR record::id($request) != $expected_request
            OR record::id($r.company ?? company:the) != $expected_company
            OR record::id($r.requested_by) != $expected_asker OR $r.action != $expected_action {{
            THROW '{{\"code\":\"approvals.already_resolved\"}}'
        }};
        -- The current step is the lowest one nobody has decided. Naming any
        -- other is reaching past somebody who has not spoken.
        LET $current = (SELECT VALUE id FROM approval_step
                        WHERE request = $request AND decision = NONE
                        ORDER BY position ASC LIMIT 1)[0];
        LET $actor = type::record('app_user', $decider_id);
        -- A withdrawal is for the whole request. Never move a yes or
        -- a refusal by a decider to a different step.
        IF $current != $step AND !($decision = 'rejected' AND $s.decision = 'approved'
            AND $actor IN fn::behind($request)) {{
            THROW '{{\"code\":\"approvals.not_the_current_step\",\"field\":\"step\"}}'
        }};
        LET $only = $decision = 'approved' AND $actor IN fn::behind($request) AND $actor IN fn::step_choices($request, $step, false, fn::approval_roster()).choices.person;
        UPDATE type::record('approval_step', record::id($current)) SET
            reason = $reason ?? NONE,
            only_decider = $only,
            decided_by = type::record('app_user', $decider_id),
            on_behalf_of = IF ($on_behalf ?? NONE) = NONE THEN NONE
                           ELSE type::record('app_user', $on_behalf) END,
            decision = $decision,
            decided_at = time::now();
        LET $left = array::len((SELECT VALUE id FROM approval_step
                                WHERE request = $request AND decision = NONE));
        -- What a module's own statements are handed, whichever way this ends.
        LET $about = $r.about;
        LET $asker = $r.requested_by;
        LET $request_id = record::id($request);
        -- A record, like $asker: an effect that writes it into a
        -- `record<app_user>` field would fail inside the approving
        -- transaction if it were handed the bare id.
        LET $decider = type::record('app_user', $decider_id);
        IF $decision = 'rejected' {{
            UPDATE type::record('approval_request', record::id($request)) SET
                state = 'rejected', resolved_at = time::now();
            -- The module hears of it here, in this transaction, whether the
            -- request was refused or withdrawn.
            {stopped}
            RETURN {{ only: $only, outcome: 'rejected', left: $left }};
        }};
        IF $left > 0 {{
            RETURN {{ only: $only, outcome: 'waiting', left: $left }};
        }};
        UPDATE type::record('approval_request', record::id($request)) SET
            state = 'approved', resolved_at = time::now();
        -- The work runs only under the subject it was written for. Read again
        -- here, from the row, inside the transaction that runs it: the check
        -- before this statement list read the same row outside it.
        IF $r.subject != $effect_subject {{
            THROW '{{\"code\":\"approvals.effect_not_for_this_subject\"}}'
        }};
        -- The module's own work, in this transaction. A server that stops here
        -- leaves neither the decision nor the effect.
        --
        -- What an effect is handed, and all it may use (contract rule 10):
        -- $input, $about, $asker, $asked_by, $request_id, $decider, $today,
        -- and its own LETs. $today is the workspace's day on the server's clock, a
        -- `YYYY-MM-DD` string, so an effect that dates a row dates it the way
        -- every other writer does (ADR 0014, idiom 19).
        -- The names above this line are this function's working, and an effect
        -- that reached for them would break the day they were renamed — with a
        -- 500 inside the approving transaction and no check to say why.
        -- Everybody who had a hand in asking, records too, the first to ask
        -- first and without the decider: `Ctx::asked_by` for an effect.
        LET $asked_by = $effect_askers.map(|$one| type::record('app_user', $one));
        -- An effect may say the books are owed something, by setting these.
        -- Left as they are, nothing is written, which is every effect but a
        -- stocktake difference (spec 143). The statement is the platform's,
        -- so the module never names the outbox.
        LET $books_kind = NONE;
        LET $books_amount = 0dec;
        LET $books_document = '';
        LET $books_day = $today;
        LET $books_reference = '';
        LET $books_partner = NONE;
        LET $books_lines = [];
        {effect}
        IF $books_kind != NONE AND $books_amount != 0dec {{
            {books};
        }};
        RETURN {{ only: $only, outcome: 'approved', left: 0 }};
        }};
        ",
        effect = effect.map(|def| def.body).unwrap_or(""),
        stopped = effect.map(|def| def.stopped).unwrap_or(""),
        books = crate::books::statement()
    );

    // Whose lent authority this decision stands on, when the decider's own
    // does not reach (spec 025). The database checks it again as the step is
    // written.
    // A role change off manager clears a delegation in the effect below, and
    // an owner closed or demoted clears every delegation that named them. The
    // lapses are written after that transaction commits, by the person who
    // approved, and only for delegations that were held (spec 149).
    let lapses = if decision == "approved" {
        delegations_cleared_by(handle, asked).await?
    } else {
        Vec::new()
    };
    let on_behalf =
        crate::delegation::lender_for(handle, decider, step, decision == "rejected").await?;
    let lender = match &on_behalf {
        Some(id) => Some(crate::identity::get_by_id(handle, id).await?.email),
        None => None,
    };
    let mut committed = working
        .guarded(body)
        .bind("step_id", step)
        .bind("expected_request", &asked.request)
        .bind("expected_company", &asked.company)
        .bind("expected_action", &asked.action)
        .bind("expected_asker", &asked.requested_by)
        .bind("effect_askers", ctx.asked_by())
        .bind("decider_id", decider)
        .bind("on_behalf", on_behalf)
        // An owner who stops being one leaves somebody who can get in, and a
        // code by the operator's mail is a way in.
        .bind("mails", crate::mail::configured())
        .bind("today", ctx.today().to_string())
        .bind("decision", decision)
        .bind("reason", reason.map(str::trim).filter(|s| !s.is_empty()))
        .bind(
            "effect_subject",
            if as_itself {
                asked.subject.as_str()
            } else {
                effect.map(|def| def.subject).unwrap_or("")
            },
        )
        .run()
        .await?;
    let answer: Option<serde_json::Value> = committed.answer()?;
    let answer = answer.ok_or_else(|| AppError::internal("approvals.not_decided"))?;
    let only = answer["only"] == true;
    let left = answer["left"].as_u64().unwrap_or(0) as usize;
    match answer["outcome"].as_str() {
        Some("approved") => {
            for (manager, before) in lapses {
                crate::identity::note_delegation_lapsed(
                    handle,
                    ctx.principal(),
                    ctx.tenant().as_str(),
                    &manager,
                    &before,
                    None,
                )
                .await?;
            }
            // A closed account keeps no mail grant, as the direct action
            // takes it (spec 178). A host port, so it cannot join the
            // approving transaction.
            if asked.action == "identity.disable"
                && let Some(about) = asked.about.as_deref()
            {
                crate::person_account::revoke(handle, about).await?;
            }
            Ok((Outcome::Approved, lender, only))
        }
        Some("rejected") => Ok((Outcome::Rejected, lender, only)),
        Some("waiting") => Ok((Outcome::StillWaiting { steps_left: left }, lender, only)),
        _ => Err(AppError::internal("approvals.not_decided")),
    }
}

/// The delegations an approved change to a person is about to drop (spec
/// 149): the account's own when a role change takes it off manager, and every
/// delegation naming the account when it is closed or stops being an owner.
/// Read before the approving transaction, because the
/// effect clears the fields.
async fn delegations_cleared_by(
    handle: &Handle,
    asked: &Waiting,
) -> Result<Vec<(String, crate::identity::Delegation)>> {
    let Some(about) = asked.about.clone() else {
        return Ok(Vec::new());
    };
    if asked.action == "identity.disable" {
        return crate::identity::delegations_held_for(handle, &about).await;
    }
    if asked.action != "identity.set_role" {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query("SELECT input.role AS role FROM type::record('approval_request', $id)")
        .bind(("id", asked.request.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(role) = found
        .as_ref()
        .and_then(|row| row.get("role"))
        .and_then(|role| role.as_str())
    else {
        return Ok(Vec::new());
    };
    let new_role: crate::identity::Role = role.parse()?;
    let user = crate::identity::get_by_id(handle, &about).await?;
    let mut dropped: Vec<_> = crate::identity::delegation_to_lapse(&user, new_role)
        .map(|before| (user.id.clone(), before))
        .into_iter()
        .collect();
    if new_role != crate::identity::Role::Owner {
        dropped.extend(crate::identity::delegations_held_for(handle, &about).await?);
    }
    Ok(dropped)
}

/// The rule behind a module's `[[taken_back]]`
/// (`manifest::ModuleManifest::schema`): the field the record's own write sets, and
/// the event that ends the request in that very write.
///
/// A change to this text raises the `schema_version` of every module that
/// declares one, as a change to its own file does.
pub(crate) fn taken_back_rule(record: &crate::manifest::TakenBackDecl) -> String {
    let crate::manifest::TakenBackDecl {
        table,
        waiting,
        to,
        action,
        permission,
    } = record;
    let to = to.join("', '");
    format!(
        "
DEFINE FIELD OVERWRITE taken_back ON {table} TYPE option<object>;
DEFINE FIELD OVERWRITE taken_back.request ON {table} TYPE option<string>;
DEFINE FIELD OVERWRITE taken_back.by ON {table} TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE taken_back.how ON {table} TYPE option<string>;
DEFINE EVENT OVERWRITE {table}_ends_its_request ON TABLE {table}
    WHEN $event != 'DELETE' AND $after.taken_back != NONE
        AND $after.taken_back != $before.taken_back
    THEN {{
        LET $step = fn::record_taken_back($before, $after,
            $before.state = '{waiting}' AND $after.state IN ['{to}'],
            '{action}', '{permission}');
        IF $step != NONE {{
            UPDATE type::record('approval_step', record::id($step)) SET
                decision = 'rejected', decided_by = $after.taken_back.by,
                decided_at = time::now(), taken_back = $after.id,
                taken_back_as = $after.taken_back.how;
            UPDATE type::record('approval_request', $after.taken_back.request) SET
                state = 'rejected', resolved_at = time::now();
        }};
    }};
"
    )
}

/// Write the chain's own entry of a request that ended because its record was
/// taken back or cancelled: which of the two, which record, and by whom. Call it
/// after the write that moved the record, with the request the record waited on.
///
/// The end itself is the database's, in the record's own write (`[[taken_back]]`
/// in `module.toml`). A request that had already ended gets no second entry, and an entry that
/// cannot be written does not fail a change already made.
pub async fn note_taken_back(ctx: &Ctx, request: &str) {
    if let Err(err) = write_taken_back(ctx, request).await {
        tracing::error!(request, code = %err.code, "a request taken back has no entry of its own");
    }
}

async fn write_taken_back(ctx: &Ctx, request: &str) -> Result<()> {
    let ended: Vec<serde_json::Value> = ctx
        .handle()
        .conn()
        .query(
            "SELECT taken_back_as AS how, request.about AS about, request.subject AS subject
             FROM approval_step
             WHERE request = type::record('approval_request', $request)
                   AND taken_back_as != NONE AND decided_by = type::record('app_user', $by)",
        )
        .bind(("request", request.to_owned()))
        .bind(("by", ctx.actor().to_owned()))
        .await?
        .take(0)?;
    let Some(ended) = ended.into_iter().next() else {
        return Ok(());
    };
    let action = match ended["how"].as_str() {
        Some("cancelled") => "approvals.cancelled",
        _ => "approvals.taken_back",
    };
    crate::audit::write_asked(
        ctx.handle(),
        crate::audit::Record {
            tenant: ctx.tenant().as_str(),
            action,
            principal: ctx.principal(),
            input: None,
            before: Some(serde_json::json!({ "state": "pending" })),
            after: Some(serde_json::json!({
                "state": ended["how"],
                "about": ended["about"],
                "subject": ended["subject"],
            })),
            subject: Some(crate::audit::Subject {
                kind: "approval_request".into(),
                id: request.to_owned(),
            }),
        },
        &ctx.asked_by(),
    )
    .await?;
    Ok(())
}
