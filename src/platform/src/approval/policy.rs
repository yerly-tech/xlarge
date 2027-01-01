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
pub(super) async fn who_could_decide(
    handle: &Handle,
    needs: Role,
    direct: Option<&str>,
    prior: &[String],
    company: &str,
) -> Result<Vec<String>> {
    let people = identity::people_of_company(handle, company).await?;
    let users = identity::list_users(handle).await?;
    // The company-scoped list may show only one of several accounts.
    let solo = !prior.is_empty()
        && handle
            .conn()
            .query("RETURN fn::sole_account()")
            .await?
            .check()?
            .take::<Option<bool>>(0)?
            == Some(true);
    Ok(users
        .into_iter()
        .filter(|user| Some(user.id.as_str()) != direct && (solo || !prior.contains(&user.id)))
        .filter(|user| people.as_ref().is_none_or(|ids| ids.contains(&user.id)))
        .filter(|user| user.state().is_ok_and(|state| state.may_sign_in()))
        .filter(|user| user.role().is_ok_and(|role| role.stands_for(needs)))
        .map(|user| user.id)
        .collect())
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
            "LET $has = (SELECT VALUE id FROM approval_policy WHERE subject = $subject ORDER BY id LIMIT 1);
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
