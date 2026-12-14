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
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::{self, Role};

/// The subject of every write that acts on many records at once (spec 133):
/// a module's, whichever module it is, so the one subject may name another
/// module's work.
pub const BULK: &str = "platform.bulk";

/// What a subject that gates one write of the build begins with (spec 134,
/// decision 4): `action:products.archive`. The owner may put any write
/// behind a second person's yes, not only those a module offers; the work
/// approved is the write itself, run with what the asker sent.
pub const ANY_WRITE: &str = "action:";

/// Whether the owner may put this write behind a second person's yes.
///
/// Not deciding itself — a gate on `approvals.decide` would be a yes that
/// waits for a yes — nor signing in, nor what a person does to their own
/// things, nor what a stranger, a guest or a customer's link sends, nor the
/// machine's own housekeeping: none of those is somebody's work that a second
/// person could weigh.
pub fn may_be_gated(name: &str, permission: &str) -> bool {
    let module = crate::entitlement::module_of(name);
    !matches!(module, "approvals" | "auth" | "events" | "jobs")
        && crate::permission::Verb::of(permission) != crate::permission::Verb::Own
        && !crate::permission::is_public(permission)
        && !crate::permission::is_for_a_guest(permission)
        && !permission.ends_with(".portal")
        && permission != "platform.admin"
}

/// The subject that gates this write.
pub fn any_write(action: &str) -> String {
    format!("{ANY_WRITE}{action}")
}

/// The write a subject gates, when it gates one.
pub fn gated_write(subject: &str) -> Option<&str> {
    subject.strip_prefix(ANY_WRITE)
}

/// What has to be approved, and by whom.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
pub struct Policy {
    pub id: String,
    /// What kind of thing is gated: `stock.adjustment`.
    pub subject: String,
    /// One transition of it, or absent for the whole subject.
    pub transition: Option<String>,
    /// The tier this policy starts at.
    pub from_amount: Decimal,
    /// The roles that have to decide, in order.
    pub steps: Vec<String>,
    /// Whether one person may hold two of the steps.
    pub one_person_may_repeat: bool,
    /// A rule table whose answer is the role of the first step (spec 134,
    /// decision 3), asked with the request's amount, subject and transition.
    pub first_step_from: Option<String>,
}

/// What a module is asking to have approved.
#[derive(Debug, Clone)]
pub struct Asking<'a> {
    /// What kind of thing this is: `stock.adjustment`.
    pub subject: &'a str,
    /// Which transition of it, where the policy may care.
    pub transition: Option<&'a str>,
    /// The row it is about, for an inbox to name.
    pub about: Option<&'a str>,
    /// What it is worth, where there is such a thing.
    pub amount: Option<Decimal>,
    /// The action to run once it is approved, and what to call it with.
    pub action: &'a str,
    pub input: serde_json::Value,
}

/// Which policy applies here — and a refusal when nobody has said.
///
/// **A subject nobody configured is blocked, not free.** The previous system's
/// `required_role` answered `None` when no rule was found, and `None` meant "no
/// approval needed": a gate somebody had meant to configure and had not was a
/// gate that waved everything through, silently, for as long as nobody looked.
/// That is `docs/invariants.md` 134, and it is the one rule in this area that
/// this product deliberately inverts. A module asking this question has already
/// decided the thing is gated; if the workspace has not said who decides, the
/// answer is that nothing happens and somebody is told why.
///
/// Among the policies that do apply, the one chosen is **the most specific, then
/// the highest tier**: a policy naming this transition beats one naming the
/// whole subject, and among equals the highest `from_amount` that does not
/// exceed the amount wins (`docs/invariants.md` 135).
/// **And a gate nobody configured leaves a record.** A refusal is not written to
/// the audit chain — `Registry::call` records what happened, not what did not —
/// so this writes its own entry. Without it the one thing an unconfigured gate
/// produces is nothing at all: the previous system's version of this returned
/// "no approval needed" and left no trace either, so the only way to find out
/// was for somebody to wonder. An entry means the question "has anything been
/// waved through here?" has an answer.
/// Whether any of the workspace's tiers applies to this much of this subject,
/// asked without writing anything down: a module that approves on the spot
/// what no tier covers (a purchase below the first tier, spec 019) asks this
/// first, and asks for approval only when the answer is yes.
pub async fn applies(
    handle: &crate::db::Handle,
    subject: &str,
    transition: Option<&str>,
    amount: Decimal,
) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM approval_policy
                 WHERE subject = $subject
                       AND (transition = NONE OR transition = $transition)
                       AND from_amount <= $amount) > 0",
        )
        .bind(("subject", subject.to_string()))
        .bind(("transition", transition.map(str::to_string)))
        .bind(("amount", amount))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}

pub async fn policy_for(
    ctx: &Ctx,
    subject: &str,
    transition: Option<&str>,
    amount: Option<Decimal>,
) -> Result<Policy> {
    let handle = ctx.handle();
    // A subject with nothing to weigh is weighed as zero, so the policy that
    // starts at zero is the one that applies to it.
    let amount = amount.unwrap_or(Decimal::ZERO);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, subject, transition, from_amount, steps,
                    one_person_may_repeat, first_step_from
             FROM approval_policy
             WHERE subject = $subject
                   AND (transition = NONE OR transition = $transition)
                   AND from_amount <= $amount
             ORDER BY transition DESC, from_amount DESC
             LIMIT 1",
        )
        .bind(("subject", subject.to_string()))
        .bind(("transition", transition.map(str::to_string)))
        .bind(("amount", amount))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Policy> = response.take(0).map_err(AppError::from)?;
    if let Some(mut policy) = found.into_iter().next() {
        if let Some(table) = policy.first_step_from.clone() {
            policy.steps[0] =
                first_step_by_rule(handle, &table, subject, transition, amount).await?;
        }
        return Ok(policy);
    }

    // Nothing was waved through, and this is where that is written down.
    let noted = crate::audit::write(
        handle,
        crate::audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant: ctx.tenant().as_str(),
            action: "approvals.gate_not_configured",
            principal: ctx.principal(),
            input: Some(serde_json::json!({
                "subject": subject,
                "transition": transition,
                "amount": amount.to_string(),
            })),
            before: None,
            after: None,
        },
    )
    .await;
    if let Err(err) = noted {
        // The refusal still stands. A chain that could not be written is its
        // own problem and not a reason to let the gate open.
        tracing::error!(error = %err, subject, "a gate nobody configured could not be recorded");
    }

    let mut refusal = AppError::forbidden("approvals.nobody_has_said_who_decides")
        .with("subject", subject)
        .with("amount", amount);
    if let Some(transition) = transition {
        refusal = refusal.with("transition", transition);
    }
    Err(refusal)
}

/// The role a rule table answers for the first step (spec 134, decision 3):
/// asked with the request's `amount`, `subject` and `transition`. A table that
/// answers nothing, or a word that is not a deciding role, is a gate nobody
/// can open, and is refused now in words rather than left waiting.
async fn first_step_by_rule(
    handle: &Handle,
    table: &str,
    subject: &str,
    transition: Option<&str>,
    amount: Decimal,
) -> Result<String> {
    let mut inputs = serde_json::Map::new();
    inputs.insert("amount".into(), amount.to_string().into());
    inputs.insert("subject".into(), subject.into());
    if let Some(transition) = transition {
        inputs.insert("transition".into(), transition.into());
    }
    let answer = crate::rules::answer(handle, table, &inputs).await?;
    match answer {
        Some(role) if crate::tiers::DECIDERS.contains(&role.trim()) => Ok(role.trim().to_string()),
        Some(said) => Err(AppError::forbidden("approvals.rule_answered_no_role")
            .with("table", table)
            .with("answer", said)),
        None => Err(AppError::forbidden("approvals.rule_answered_nothing").with("table", table)),
    }
}

/// Everybody in this company who could decide a step needing this role.
///
/// "Could" is authority, not availability: a role that meets or exceeds what the
/// step needs (`docs/invariants.md` 127). The asker is left out here because
/// they are left out everywhere — that is the whole rule.
async fn who_could_decide(
    handle: &Handle,
    needs: Role,
    except: &str,
    company: &str,
) -> Result<Vec<String>> {
    let people = identity::people_of_company(handle, company).await?;
    Ok(identity::list_users(handle)
        .await?
        .into_iter()
        .filter(|user| user.id != except)
        .filter(|user| people.as_ref().is_none_or(|ids| ids.contains(&user.id)))
        .filter(|user| user.state().is_ok_and(|state| state.may_sign_in()))
        .filter(|user| user.role().is_ok_and(|role| role.stands_for(needs)))
        .map(|user| user.id)
        .collect())
}

/// Ask for something to be approved.
///
/// Writes the request and its steps, and answers with the request's id. Nothing
/// of the module's own work happens here: a pending request has changed nothing
/// yet, and that is what makes it safe to ask before doing.
///
/// **A request nobody in this workspace could decide is refused now, not left
/// waiting.** "Could" means authority that meets or exceeds what the step asks
/// for, so an owner can decide a manager's step — that part is the ordinary
/// rule (`docs/invariants.md` 127) and not a compromise. What is refused is the
/// case where nobody at all is left: a policy asking for a manager in a
/// workspace whose only people senior enough are the person asking. That
/// request could never be resolved, and the alternative is worse — it would sit
/// for ever, locking the work, with nothing on any screen to say why. So the
/// person is told at the moment they ask, when they can still do something
/// about it.
///
/// **A request belongs to one company** (specs 189 and 199): the company of
/// the record it is about, when that record has one, and otherwise the one the
/// asker is working in. Only that company's people see it and decide it.
pub async fn ask(ctx: &Ctx, asking: Asking<'_>) -> Result<String> {
    let owner = match asking.about {
        Some(about) => company_about(ctx.handle(), about).await?,
        None => None,
    };
    ask_in(ctx, asking, owner.as_deref()).await
}

/// The company of the record a request is about: `table:id`, or the bare id
/// most modules name theirs by. None where the record has no company, and in a
/// workspace with one company, where there is nothing to tell apart.
async fn company_about(handle: &Handle, about: &str) -> Result<Option<String>> {
    if identity::companies(handle).await?.len() <= 1 {
        return Ok(None);
    }
    match about.split_once(':') {
        Some((table, id)) => crate::company::of_record(handle, table, id).await,
        None => crate::company::of_bare_id(handle, about).await,
    }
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

/// Requests that passed every check and are not written yet: the statement
/// and what it binds, for a module to run in the one transaction that also
/// writes the document they come from.
///
/// [`ask_in`] commits a request of its own, so a module that asked first and
/// moved its document on second could be overtaken between the two: the
/// document moved on once and the requests of both callers stayed.
#[derive(Debug, Clone)]
#[must_use = "the requests are not written until the statement is run"]
pub struct Requests {
    /// The ids the requests will have, in the order they were asked.
    pub ids: Vec<String>,
    /// Writes every request and its steps; every value is in `binds`.
    pub statement: &'static str,
    /// What `statement` reads: `$asks`, and nothing else.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

/// [`ask_in`] for several requests at once, each with the company its work
/// lands in, checked here and written by the caller's own transaction
/// ([`Requests`]). One that could not be asked refuses them all.
pub async fn requests_in(ctx: &Ctx, asked: Vec<(Asking<'_>, Option<&str>)>) -> Result<Requests> {
    let mut ids = Vec::with_capacity(asked.len());
    let mut rows = Vec::with_capacity(asked.len());
    for (asking, company) in asked {
        let (id, row) = checked(ctx, asking, company).await?;
        ids.push(id);
        rows.push(row);
    }
    Ok(Requests {
        ids,
        statement: WRITE_REQUESTS,
        binds: vec![("asks", serde_json::Value::Array(rows))],
    })
}

/// Every row of `$asks` written as a request and its steps.
const WRITE_REQUESTS: &str = "
    FOR $ask IN $asks {
        LET $request = type::record('approval_request', $ask.id);
        CREATE $request SET
            subject = $ask.subject,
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
            action = $ask.action, input = $ask.input;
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

/// One request, checked and not written: its id and its row of `$asks`.
async fn checked(
    ctx: &Ctx,
    asking: Asking<'_>,
    company: Option<&str>,
) -> Result<(String, serde_json::Value)> {
    // A request asks for its own module's work: the subject and the action
    // start with the same module key. The subject chooses the policy and the
    // action chooses the work, so a request whose two halves belonged to
    // different modules would be one module's people approving another
    // module's work. A mistake in code, never a person's, hence internal.
    // A write gated as itself (spec 134) asks for that write and no other.
    let module_of = |name: &str| name.split('.').next().unwrap_or_default().to_string();
    let as_itself = gated_write(asking.subject).is_some_and(|write| write == asking.action);
    if asking.subject != BULK && !as_itself && module_of(asking.subject) != module_of(asking.action)
    {
        return Err(AppError::internal("approvals.action_of_another_module")
            .with("subject", asking.subject)
            .with("action", asking.action));
    }
    let handle = ctx.handle();
    let asker = &ctx.principal().user;
    let company = crate::company::write_company(handle, company)?;
    let policy = policy_for(ctx, asking.subject, asking.transition, asking.amount).await?;

    for (position, needs) in policy.steps.iter().enumerate() {
        let needs: Role = needs.parse()?;
        if who_could_decide(handle, needs, asker, &company)
            .await?
            .is_empty()
        {
            return Err(AppError::forbidden("approvals.nobody_could_decide_this")
                .with("subject", asking.subject)
                .with("step", position + 1)
                .with("role", needs.as_str()));
        }
    }

    let steps: Vec<serde_json::Value> = policy
        .steps
        .iter()
        .enumerate()
        .map(|(position, needs)| {
            serde_json::json!({
                "id": crate::ids::new_id(),
                "position": position,
                "needs_role": needs,
            })
        })
        .collect();

    let id = crate::ids::new_id();
    let row = serde_json::json!({
        "id": id,
        "subject": asking.subject,
        "about": asking.about,
        "transition": asking.transition,
        "amount": asking.amount,
        "asker": asker,
        "company": company,
        "action": asking.action,
        "input": asking.input,
        "steps": steps,
    });
    Ok((id, row))
}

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
    Ok(Some(serde_json::json!({
        "request": request,
        "waiting": true,
        "count": count,
        "said": {
            "code": if count == 1 { "approvals.one_waiting" } else { "approvals.many_waiting" },
            "params": { "count": count.to_string() }
        },
    })))
}

/// A write asked rather than done (spec 134, decision 4), when the owner put
/// it behind a second person's yes: the request waits in the approvers'
/// inbox, and the write runs with what the asker sent once it is approved.
/// None when no tier gates it, and the write runs now.
pub async fn asked_for_any(
    ctx: &Ctx,
    action: &str,
    input: &serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    let subject = any_write(action);
    if !applies(ctx.handle(), &subject, None, Decimal::ZERO).await? {
        return Ok(None);
    }
    // What the write is about, for the inbox to name, where it says.
    let about = input
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let request = ask(
        ctx,
        Asking {
            subject: &subject,
            transition: None,
            about: about.as_deref(),
            amount: None,
            action,
            input: input.clone(),
        },
    )
    .await?;
    Ok(Some(serde_json::json!({
        "request": request,
        "waiting": true,
        "said": { "code": "approvals.write_waiting", "params": { "action": action } },
    })))
}

/// The write an approved request gates as itself, and what it was asked
/// with: what the registry runs once the last step said yes (spec 134). None
/// for a request of any other kind, one not approved, and one that ran.
pub async fn approved_write(
    handle: &Handle,
    request: &str,
) -> Result<Option<(String, serde_json::Value)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT subject, action, input FROM type::record('approval_request', $request)
             WHERE state = 'approved' AND ran = NONE",
        )
        .bind(("request", request.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(|row| {
        let subject = row["subject"].as_str()?;
        let action = row["action"].as_str()?;
        (gated_write(subject) == Some(action)).then(|| (action.to_string(), row["input"].clone()))
    }))
}

/// Say on an approved request how its write went: `done`, or the code it
/// was refused with. Once; the schema lets nothing else of it change.
pub async fn ran(handle: &Handle, request: &str, how: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('approval_request', $request) SET ran = $how
             WHERE state = 'approved' AND ran = NONE",
        )
        .bind("request", request)
        .bind("how", how)
        .run()
        .await?;
    Ok(())
}

/// Give every request still waiting from before requests had a company its
/// company (identity schema 102): its record's, else its asker's only company,
/// else `company:the`. A resolved one is sealed and is never decided again.
/// Run on the machine's open handle by the upgrade; a second run finds none.
pub async fn assign_companies(handle: &Handle) -> Result<()> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Old {
        id: String,
        about: Option<String>,
        requested_by: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, about, record::id(requested_by) AS requested_by
             FROM approval_request WHERE state = 'pending' AND company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = response.take(0).map_err(AppError::from)?;
    for row in old {
        let owner = match row.about.as_deref() {
            Some(about) => company_about(handle, about).await?,
            None => None,
        };
        let company = match owner {
            Some(company) => company,
            None => match identity::companies_of(handle, &row.requested_by)
                .await?
                .as_slice()
            {
                [only] => only.clone(),
                _ => identity::DEFAULT_COMPANY.to_string(),
            },
        };
        belongs_to(handle, &row.id, &company).await?;
    }
    Ok(())
}

/// The requests still waiting under one subject: each one's id and what it was
/// asked with. For the module whose subject it is, to say where one belongs.
pub async fn waiting_under(
    handle: &Handle,
    subject: &str,
) -> Result<Vec<(String, serde_json::Value)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, input FROM approval_request
             WHERE state = 'pending' AND subject = $subject",
        )
        .bind(("subject", subject.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .filter_map(|row| Some((row["id"].as_str()?.to_string(), row["input"].clone())))
        .collect())
}

/// Say which company a waiting request belongs to.
pub async fn belongs_to(handle: &Handle, request: &str, company: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('approval_request', $request)
             SET company = type::record('company', $company)
             WHERE state = 'pending' AND company != type::record('company', $company)",
        )
        .bind("request", request)
        .bind("company", company)
        .run()
        .await?;
    Ok(())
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
/// Inside the body, `$input` is what the request was asked with and `$about` is
/// the row it names.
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
    // The decider is the session, never something the caller sent. An approval
    // whose approver could be named in the request body is not an approval.
    let handle = ctx.handle();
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
    let asked = waiting_on(handle, step).await?;
    if !of_their_companies(handle, &asked) {
        return Err(AppError::forbidden("approvals.of_another_company").on_field("step"));
    }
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
        return Err(AppError::internal("approvals.nothing_to_run").with("action", asked.action));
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
    // Only approving. A rejection runs nothing of the module's: it marks the
    // step and resolves the request, both of them the platform's own rows, so a
    // manager can still clear work that a lapsed module left waiting. That is
    // also why the inbox goes on showing it.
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
            .with("subject", asked.subject));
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
        -- Bound out here: SurrealDB 4 refuses a LET of this name in a block.
        LET $input = $r.input;
        -- One block, so a RETURN below ends the decision: on SurrealDB 4 a
        -- RETURN in an IF of the transaction itself ends only that IF, and the
        -- effect ran after the first of two approvals.
        {{
        IF $r.state != 'pending' {{
            THROW '{{\"code\":\"approvals.already_resolved\"}}'
        }};
        -- The current step is the lowest one nobody has decided. Naming any
        -- other is reaching past somebody who has not spoken.
        LET $current = (SELECT VALUE id FROM approval_step
                        WHERE request = $request AND decision = NONE
                        ORDER BY position ASC LIMIT 1)[0];
        IF $current != $step {{
            THROW '{{\"code\":\"approvals.not_the_current_step\",\"field\":\"step\"}}'
        }};
        UPDATE $step SET
            decided_by = type::record('app_user', $decider_id),
            on_behalf_of = IF ($on_behalf ?? NONE) = NONE THEN NONE
                           ELSE type::record('app_user', $on_behalf) END,
            decision = $decision,
            decided_at = time::now();
        LET $left = array::len((SELECT VALUE id FROM approval_step
                                WHERE request = $request AND decision = NONE));
        IF $decision = 'rejected' {{
            UPDATE $request SET state = 'rejected', resolved_at = time::now();
            RETURN {{ outcome: 'rejected', left: $left }};
        }};
        IF $left > 0 {{
            RETURN {{ outcome: 'waiting', left: $left }};
        }};
        UPDATE $request SET state = 'approved', resolved_at = time::now();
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
        -- $input, $about, $asker, $request_id, $decider, $today, and its own
        -- LETs. $today is the workspace's day on the server's clock, a
        -- `YYYY-MM-DD` string, so an effect that dates a row dates it the way
        -- every other writer does (ADR 0014, idiom 19).
        -- The names above this line are this function's working, and an effect
        -- that reached for them would break the day they were renamed — with a
        -- 500 inside the approving transaction and no check to say why.
        LET $about = $r.about;
        LET $asker = $r.requested_by;
        LET $request_id = record::id($request);
        -- A record, like $asker: an effect that writes it into a
        -- `record<app_user>` field would fail inside the approving
        -- transaction if it were handed the bare id.
        LET $decider = type::record('app_user', $decider_id);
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
        IF $books_kind != NONE AND $books_amount > 0dec {{
            {books};
        }};
        RETURN {{ outcome: 'approved', left: 0 }};
        }};
        ",
        effect = effect.map(|def| def.body).unwrap_or(""),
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
        delegations_cleared_by(handle, &asked).await?
    } else {
        Vec::new()
    };
    let on_behalf = crate::delegation::lender_for(handle, decider, step).await?;
    let mut committed = handle
        .guarded(body)
        .bind("step_id", step)
        .bind("decider_id", decider)
        .bind("on_behalf", on_behalf)
        .bind("today", ctx.today().to_string())
        .bind("decision", decision)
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
            Ok(Outcome::Approved)
        }
        Some("rejected") => Ok(Outcome::Rejected),
        Some("waiting") => Ok(Outcome::StillWaiting { steps_left: left }),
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

/// One step, and the request it belongs to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
// The database reads by the Rust names and the wire writes camel case, which is
// the product's rule everywhere else. `SurrealValue` is not serde, so the two
// do not collide.
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub id: String,
    pub request: String,
    pub position: i64,
    pub needs_role: String,
    pub subject: String,
    pub about: Option<String>,
    pub amount: Option<Decimal>,
    pub action: String,
    pub requested_by: String,
    /// The company the request belongs to.
    pub company: String,
}

/// What one step is waiting on, with the request's own details beside it.
pub async fn waiting_on(handle: &Handle, step: &str) -> Result<Waiting> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(request) AS request, position, needs_role,
                    request.subject AS subject, request.about AS about,
                    request.amount AS amount, request.action AS action,
                    record::id(request.requested_by) AS requested_by,
                    record::id(request.company ?? type::record('company', 'the')) AS company
             FROM type::record('approval_step', $step)",
        )
        .bind(("step", step.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("approvals.no_such_step").on_field("step"))
}

/// One line of somebody's inbox.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// The step to decide.
    pub id: String,
    pub request: String,
    pub subject: String,
    pub about: Option<String>,
    pub amount: Option<Decimal>,
    pub needs_role: String,
    /// Who asked, so that a person can see at a glance why this is theirs.
    pub requested_by: String,
    pub requested_at: chrono::DateTime<chrono::Utc>,
}

/// What an inbox line selects, in one place, because three readers ask the same
/// question: the screen's page, the dashboard's count, and the whole list the
/// count is still taken from.
const PENDING_FIELDS: &str = "record::id(id) AS id,
     record::id(request) AS request,
     request.subject AS subject,
     request.about AS about,
     request.amount AS amount,
     needs_role,
     request.requested_by.email AS requested_by,
     request.created_at AS requested_at";

/// What `WAITING` compares a request's company with: whether the caller sees
/// every company, the companies they are in, and the one they are working in.
fn companies_here(handle: &Handle) -> (bool, Vec<String>, String) {
    let (every, mine) = crate::company::bound(handle);
    let here = handle.company_scope().current.unwrap_or_default();
    (every, mine, here)
}

/// Whether the caller's companies let them decide this request (specs 189,
/// 199): it belongs to one of theirs. A write gated as itself runs as the
/// person who approves it, in the company they are working in, so that one is
/// decided there alone, as a proposal is (`proposal.rs`).
fn of_their_companies(handle: &Handle, asked: &Waiting) -> bool {
    let (every, mine, here) = companies_here(handle);
    every
        || (mine.contains(&asked.company)
            && (gated_write(&asked.subject).is_none() || asked.company == here))
}

/// What makes a step this person's to decide right now. Bind `$every`, `$mine`
/// and `$here` from [`companies_here`].
///
/// **Only what they could decide**, which is four conditions and not one: the
/// request belongs to a company of theirs ([`of_their_companies`]), the
/// step is the current one of a request that is still pending, their role — or
/// a role lent to them now, by somebody other than the asker (spec 025) — meets
/// or exceeds what it asks for, and they are not the person who asked
/// (`docs/invariants.md` 129). An inbox that listed anything else would be an
/// inbox of things somebody presses and is refused for — and the refusal would
/// be correct, which is the worst kind of screen.
///
/// The role filter is in the query rather than in Rust. The previous system
/// selected the rows and filtered them afterwards, which is the same answer and
/// a different amount of work travelling; it also meant the rule lived in two
/// places, and the one in the inbox was the one that could quietly disagree.
///
/// **The current step is asked for per row, with `$parent`.** It used to be a
/// `LET` holding one row per pending request and a `{ request, at } IN $current`
/// membership test: that reads the whole table into an array and then searches
/// the array once per row, which is quadratic, and a `LET` cannot go through
/// `page::read` — so the list it belonged to could not page at all.
/// `$parent.request` inside a sub-select **does** correlate with the row being
/// filtered, against the comment that used to stand here saying it does not.
/// But read there it reads the whole table on SurrealDB 3.3.4, so the row's
/// fields are copied into parameters first, `{ LET $request = $this.request;
/// … }` (spec 138).
///
/// `position = 0 OR` is not an optimisation somebody can take out. It says the
/// same thing — an undecided step at position 0 is the lowest undecided
/// position of its request, because there is nothing below 0 — and it is what
/// keeps the sub-select from running for the one-step requests that are nearly
/// all of them. Measured on surrealdb 3.2.4 (memory engine, the development machine), pending
/// steps against the whole list, a page of fifty, and the dashboard's count:
///
/// | steps | old, whole | this, whole | this, a page | this, counted |
/// |---|---|---|---|---|
/// | 1,000 | 200 ms | 13 ms | 1.0 ms | 13 ms |
/// | 2,000 | 764 ms | 27 ms | 1.1 ms | 26 ms |
/// | 3,000 | 1,707 ms | 41 ms | 1.1 ms | 39 ms |
///
/// Without the short circuit the same sub-select costs 891 ms, 3.6 s and 8.0 s
/// for the whole list: a per-row correlated read is only cheap while something
/// keeps it from being per row.
const WAITING: &str = "decision = NONE
     AND request.state = 'pending'
     AND request.requested_by != type::record('app_user', $person)
     AND ($every = true
          OR (record::id(request.company ?? type::record('company', 'the')) IN $mine
              AND (string::starts_with(request.subject, 'action:') = false
                   OR record::id(request.company ?? type::record('company', 'the')) = $here)))
     AND (fn::role_rank(needs_role)
              <= fn::role_rank((SELECT * FROM type::record('app_user', $person))[0].role)
          OR { LET $requested_by = $this.request.requested_by;
               LET $needs_role = $this.needs_role;
               LET $company = $this.request.company ?? type::record('company', 'the');
               (SELECT VALUE id FROM approval_delegation
                WHERE delegate = type::record('app_user', $person) AND ended_at = NONE
                      AND starts_at <= time::now() AND ends_at > time::now()
                      AND lender != $requested_by
                      AND lender.state NOT IN ['disabled', 'deleted']
                      AND fn::in_company(lender, $company)
                      AND fn::role_rank(lender.role) >= fn::role_rank($needs_role))[0] != NONE })
     AND (position = 0
          OR position = { LET $request = $this.request;
                          (SELECT VALUE math::min(position) FROM approval_step
                           WHERE request = $request AND decision = NONE GROUP ALL)[0] })";

/// How many requests this person asked for that nobody has decided yet.
pub async fn pending_asked_by(handle: &Handle, person: &str) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM approval_request
                 WHERE requested_by = type::record('app_user', $person) AND state = 'pending')",
        )
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

/// A module's default policy for one of its gated subjects, written only when
/// the workspace has no policy for that subject at all.
///
/// A gated subject with no policy is blocked, not free — so a module whose
/// work waits on somebody's yes would be unusable on its first day unless
/// somebody wrote a policy, and there was no way for anybody to. A module's
/// seed calls this instead of writing the platform's table itself (contract
/// rule 10). A policy a workspace has set is never overwritten: the check and
/// the write are one transaction, and "none for this subject" is the only case
/// that writes. Answers whether it wrote one.
pub async fn ensure_default_policy(handle: &Handle, subject: &str, steps: &[&str]) -> Result<bool> {
    let mut committed = handle
        .guarded(
            "LET $has = (SELECT VALUE id FROM approval_policy WHERE subject = $subject LIMIT 1);
             LET $wrote = IF array::len($has) = 0 {
                 CREATE approval_policy SET subject = $subject, steps = $steps;
                 true
             } ELSE { false };
             RETURN $wrote",
        )
        .bind("subject", subject)
        .bind(
            "steps",
            steps.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
        )
        .run()
        .await?;
    let wrote: Option<bool> = committed.answer()?;
    Ok(wrote.unwrap_or(false))
}

/// One page of what this person could decide right now, oldest first.
///
/// The screen's own read. It was a `SELECT` with no `LIMIT` and an `ActionDef`
/// that threw the caller's page away, on a surface that is a whole screen — so
/// opening "what waits for me" shipped every undecided step in the workspace,
/// every time, and the client had no way to ask for less or for more
/// (`docs/module-contract.md` rule 4).
///
/// **By the step's own id**, which is creation order because `ask` writes a
/// sortable one (ADR 0007) — the same key `notification` pages by. Not by
/// `requested_at`: that column is the *request's* `created_at` under an alias,
/// and a cursor condition is a `WHERE`, where an alias of the projection does
/// not exist. Ordering by one column and comparing the cursor against another
/// name for it is how a list quietly returns its first page for ever; this one
/// did, until a walk of the whole inbox two rows at a time came back with one.
pub async fn inbox_page(
    handle: &Handle,
    person: &str,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Pending>> {
    let mut filter = vec![WAITING];
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by who asked, or by what they asked about.
    if page.searched().is_some() {
        filter.push(
            "fn::fold_key(request.requested_by.email) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(request.subject) CONTAINS fn::fold_key($query)",
        );
    }
    let (every, mine, here) = companies_here(handle);
    let mut binds = vec![
        ("person", serde_json::Value::String(person.to_string())),
        ("every", serde_json::Value::Bool(every)),
        ("mine", serde_json::Value::from(mine)),
        ("here", serde_json::Value::String(here)),
    ];
    binds.extend(page.query_binds());
    crate::page::read(
        handle,
        crate::page::Source {
            table: "approval_step",
            fields: PENDING_FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &Pending| crate::page::Cursor::by_id(row.id.clone()),
    )
    .await
}

/// How many steps are waiting for this person.
///
/// The number the dashboard shows. It is a count in the database rather than
/// the length of a list that travelled: `shell::metrics` read the whole inbox
/// on every dashboard load to print one integer.
pub async fn waiting_for(handle: &Handle, person: &str) -> Result<usize> {
    let (every, mine, here) = companies_here(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN count(SELECT id FROM approval_step WHERE {WAITING})"
        ))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

/// The whole of what this person could decide, unpaged.
///
/// Nothing a person opens reads through this any more — the screen takes
/// `inbox_page` and the dashboard's number takes `waiting_for`. It is still
/// here because `shell::metrics` counts its length, and a list that grows with
/// use has no business being read for a count: that call is a one-line change
/// to `waiting_for`, and this goes with it.
pub async fn inbox(handle: &Handle, person: &str) -> Result<Vec<Pending>> {
    let (every, mine, here) = companies_here(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PENDING_FIELDS} FROM approval_step
             WHERE {WAITING}
             ORDER BY id ASC"
        ))
        .bind(("every", every))
        .bind(("mine", mine))
        .bind(("here", here))
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What a person may do with an approval, as actions.
///
/// Through the registry like everything else, and for the reason the registry
/// exists: the entitlement gate, the permission check and **the audit entry**
/// happen because there is no other way in. `every_decision_lands_in_the_chain`
/// is not a thing this code does — it is a thing it cannot avoid.
///
/// The effects are passed in because they come from the build: the platform
/// cannot name a module, and a module declares what its approved requests do
/// the way it declares a hook.
pub fn definitions(effects: &'static [EffectDef]) -> Vec<crate::registry::ActionDef> {
    // A function pointer cannot capture, so the build's effects reach the
    // handler through a static rather than through a closure.
    static EFFECTS: std::sync::OnceLock<&'static [EffectDef]> = std::sync::OnceLock::new();
    let _ = EFFECTS.set(effects);

    let mut all = vec![
        crate::registry::ActionDef {
            name: "approvals.decide",
            // The coarse gate. Which step this person may decide is the step's
            // own business, and the database's.
            permission: "approvals.approve",
            kind: crate::registry::ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve or reject one step of a request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args {
                        step: String,
                        decision: String,
                    }
                    let args: Args = crate::wire::read(input)?;
                    // What it looked like before, so the chain carries the
                    // question as well as the answer.
                    let before = waiting_on(ctx.handle(), &args.step).await?;
                    ctx.remember(&before);
                    let outcome = decide(
                        &ctx,
                        EFFECTS.get().copied().unwrap_or(&[]),
                        &args.step,
                        &args.decision,
                    )
                    .await?;
                    // A step decided on lent authority names both, here and
                    // so in the chain (spec 025).
                    let on_behalf_of =
                        crate::delegation::named_on(ctx.handle(), &args.step).await?;
                    Ok(serde_json::json!({
                        "step": args.step,
                        "request": before.request,
                        "subject": before.subject,
                        "decision": args.decision,
                        "onBehalfOf": on_behalf_of,
                        "outcome": match outcome {
                            Outcome::Approved => "approved",
                            Outcome::Rejected => "rejected",
                            Outcome::StillWaiting { .. } => "waiting",
                        },
                    }))
                })
            },
        },
        crate::registry::ActionDef {
            name: "approvals.inbox",
            permission: "approvals.read",
            kind: crate::registry::ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What this person could decide right now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // A list action takes a page and answers a `Listing`, like
                    // every other one. This took `|ctx, _|`: the limit and the
                    // cursor a caller sent were thrown away before they were
                    // read, and the answer carried no `nextCursor` for the
                    // client to ask again with.
                    let page: crate::page::Page = crate::wire::read(input)?;
                    let listing = inbox_page(ctx.handle(), &ctx.principal().user, &page).await?;
                    crate::page::answer(listing).await
                })
            },
        },
    ];
    // The tiers themselves, set by the owner on a screen (spec 009).
    all.extend(crate::tiers::definitions(effects));
    // Authority lent for a range of days (spec 025).
    all.extend(crate::delegation::definitions());
    all
}
