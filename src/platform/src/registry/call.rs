use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::{
    ASKED, ActionKind, CALLING, DECIDE, DECLARED, Dispatched, Gate, Registry, When,
    complain_if_it_remembered, conceal, is_unnamed, record, record_a_read, redact,
    said_it_changed_nothing, said_it_is_a_preference, the_guest_s_record,
};

impl Registry {
    /// Run an action. The one place a call enters the product, whoever sent it.
    ///
    /// Called from inside a handler, a write that asks for an approval makes
    /// the handler's own call wait for that request too: a handler that hands
    /// its input on has made nothing while its child only asked. One that goes
    /// on by itself says so by calling [`Registry::dispatch`].
    pub async fn call(
        &self,
        ctx: &Ctx,
        name: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.dispatch(ctx, name, input)
            .await
            .map(|did| did.handed_on(ctx))
    }
    /// Run an action and say whether the write was made or waits for an
    /// approval. From inside a handler this is the explicit way: the caller is
    /// told that its child waits, and its own outcome is its own.
    pub async fn dispatch(
        &self,
        ctx: &Ctx,
        name: &str,
        input: serde_json::Value,
    ) -> Result<Dispatched> {
        // A collision a write did not retry, or retried past its time, is
        // nobody's mistake and changed nothing: busy, try again (spec 141).
        // What a hook or a rule asks for on the way is not the handler's that
        // made this call, so its slot is out of reach until a handler runs.
        ASKED
            .scope(Default::default(), self.call_once(ctx, name, input, None))
            .await
            .map_err(crate::db::spent)
    }
    /// `approved` is a write an approval's last yes runs (spec 134): asked
    /// once already, so not asked again.
    async fn call_once(
        &self,
        ctx: &Ctx,
        name: &str,
        input: serde_json::Value,
        approved: Option<&str>,
    ) -> Result<Dispatched> {
        // The door streams the list this call returns. A list this call asks
        // for itself stays a value, so the caller can read its rows (spec 176).
        let _entered = crate::page::enter_call();
        let def = self.authorize(ctx, name)?;
        // A sensitive act asks a person to prove themselves again when their
        // password or their app's code was not entered in the last ten minutes
        // (spec 178, task 3). The door turns the named code into a prompt; the
        // act itself is not run until `auth.step_up` has answered it.
        // A principal that is not a person cannot answer that prompt: a key,
        // an agent, a stream, a scheduled draw, a script, a guest, a portal or
        // the machine itself is refused before the action runs (security
        // review 2026-11-27, finding 3). The operator at the server's own
        // command line is the one exception: it already holds the database,
        // has no session to prove itself on, and is named as the operator in
        // the chain.
        if crate::identity::needs_step_up(def.name)
            && !(ctx.principal().is_person() || ctx.principal().is_operator())
        {
            tracing::warn!(
                action = def.name,
                actor = ctx.principal().user,
                kind = ctx.principal().kind,
                "refused: a sensitive act asked for a person"
            );
            return Err(AppError::forbidden("identity.person_only").with("action", def.name));
        }
        // Asked of a read on the list too: taking the workspace's takeout is
        // a read, and an old session downloaded everything.
        // The export route reads it through this call.
        if crate::identity::needs_step_up(def.name)
            && let Some(session) = ctx.principal().session.as_deref()
            && !crate::identity::recently_proven(ctx.handle(), session).await?
        {
            tracing::warn!(
                action = def.name,
                actor = ctx.principal().user,
                "refused: a sensitive act asked for the person to prove themselves again"
            );
            return Err(AppError::forbidden("identity.step_up_needed").with("action", def.name));
        }
        // Harbor's maintenance flag (ADR 0049). The door reads it on each
        // request. A write is refused; a read is this function's other path
        // and is left alone. The admin import a rollback runs does not come
        // through here.
        if def.kind == ActionKind::Write && ctx.files().maintenance() {
            return Err(AppError::busy("updating"));
        }
        // Said before the first thing this call may save: a lending spent, a
        // proposal kept, what a hook or the handler writes.
        if def.kind == ActionKind::Write {
            crate::db::writing();
        }
        // Each call an agent under a lending makes spends one of the
        // lending's, after the lending is read again, so one taken back stops
        // it here. Of several, the one whose set names the action is spent,
        // and the call goes on under it alone, so the chain names the lending
        // used.
        let narrowed;
        let ctx = if ctx.principal().lendings.is_empty() {
            ctx
        } else {
            // A read open to anybody names no set, and spends the first, as
            // it did when an agent held only one.
            let lent = self
                .lending_for(ctx, def.name)
                .or_else(|| ctx.principal().lendings.first())
                .cloned()
                .ok_or_else(|| AppError::forbidden("agent.not_lent").with("action", def.name))?;
            crate::lending::spend(ctx, &lent).await?;
            narrowed = ctx.under_lending(lent);
            &narrowed
        };
        // An agent never runs what asks to be confirmed, nor a write in an
        // approval class (spec 211 §3): its call is kept as a proposal, and
        // nothing of the action runs. A person with the action's permission
        // approves it, and it runs as them. Any agent, by its kind: one on
        // this machine holds no lending and its person's whole authority, and
        // ran them by itself.
        if ctx.principal().is_agent() && self.is_gated(def) {
            // What an agent may hold is its person's to give, at their own
            // keyboard: lending it rights is never even proposed (spec 033).
            // A lent agent never reaches here with one: the `agents.`
            // prefix is never lent.
            if crate::entitlement::module_of(def.name) == "agents" {
                return Err(AppError::forbidden("agent.person_only").with("action", def.name));
            }
            let gate = match self.gate(def.name) {
                Gate::None => "confirm",
                class => class.as_str(),
            };
            crate::db::writing();
            return crate::proposal::propose(ctx, def, gate, input)
                .await
                .map(Dispatched::done)
                .map_err(AppError::of_a_write);
        }
        // A script never answers the question a confirm is. The person who
        // approved the script is not sitting at that call.
        if ctx.principal().is_script() && def.confirm {
            tracing::warn!(
                action = def.name,
                script = ctx.principal().user.as_str(),
                "refused: a script asked for something that needs a person"
            );
            return Err(AppError::forbidden("scripts.needs_the_person").with("action", def.name));
        }
        // A press on an assistant's card is refused when what the module
        // works out for it is no longer what the card showed (`crate::review`):
        // before a second person is asked, and before the action runs. The
        // action checks once more with the values it writes.
        if let Some(review) = self.review_of(def.name)
            && let Some(shown) = crate::review::seen(def.name)
        {
            let now = Box::pin(self.call_once(ctx, &review.reads, input.clone(), None)).await?;
            if crate::review::digest(&now.answer) != shown {
                return Err(crate::review::moved());
            }
        }
        // What an agent's write does decides the rest: whatever it reaches
        // that posts, pays, sends or publishes refuses at that line, though no
        // module named the action (`crate::gate::reached`).
        if def.kind == ActionKind::Write && ctx.principal().is_agent() {
            return crate::gate::fenced(def.name, self.run(ctx, def, input, approved)).await;
        }
        self.run(ctx, def, input, approved).await
    }

    /// The call, once it is let in: guards, hooks, the handler, the chain.
    async fn run(
        &self,
        ctx: &Ctx,
        def: &super::ActionDef,
        input: serde_json::Value,
        approved: Option<&str>,
    ) -> Result<Dispatched> {
        let input = the_guest_s_record(ctx, input)?;

        // One sent without a name (spec 129) says nobody's, here too.
        tracing::debug!(
            action = def.name,
            tenant = ctx.tenant().as_str(),
            actor = if is_unnamed(def.name) {
                ""
            } else {
                ctx.principal().user.as_str()
            },
            "action"
        );
        let ctx = ctx.for_action(def.name);
        if let Some(expected) = approved {
            // Before even a guard or before-hook can write, compare the
            // destination as it stands now with the company that said yes.
            let source = self.write_source(def.name);
            let owner = crate::approval::write_destination(&ctx, &input, source).await?;
            let destination = owner
                .or_else(|| ctx.current_company())
                .unwrap_or_else(|| crate::identity::DEFAULT_COMPANY.to_owned());
            if destination != expected {
                return Err(AppError::forbidden("approvals.write_company_changed"));
            }
            crate::company::write_company(ctx.handle(), Some(expected))?;
            crate::identity::company_of(ctx.handle(), expected).await?;
        }

        // What a hook is shown, which is not what the handler is given.
        //
        // A hook is another module reaching into this call, and it was handed
        // the caller's raw body: `identity.set_password` and
        // `auth.change_password` carried a plaintext password to every module
        // in the build, redacted one function later on its way into the audit
        // chain. The same `redact` the chain uses runs first now, so a hook
        // sees what an auditor would see. A hook decides whether a write may
        // happen; it has never needed the secret inside it.
        //
        // The action's personal fields are hidden the same way and for the
        // same reason: a hook decides on a phone having changed, never on the
        // number.
        let shown = conceal(def.personal, redact(input.clone()));

        // A before-hook may refuse, and its refusal is the caller's answer.
        // That is the point of the phase: a module that needs to stop another
        // module's write stops it here, before the handler runs.
        //
        // Before the *handler*, not before anything at all. Two before-hooks
        // are two calls, not one transaction: if the first one wrote something
        // and the second refuses, what the first wrote is still there. A hook
        // that writes before it knows the action will happen is writing on a
        // guess, and the contract says a before-hook decides rather than does.
        // Guards first, for every module in the build: what they protect is
        // in this workspace's database whether or not its module is granted
        // now, and a guard of a module this workspace never had finds none.
        for hook in self.hooks_for(def.name, When::Guard) {
            let hook_ctx = ctx.for_action(hook.name);
            (hook.handler)(hook_ctx.clone(), shown.clone(), None)
                .await
                .map_err(|err| err.with("hook", hook.name).with("because", hook.summary))?;
            complain_if_it_remembered(&hook_ctx, hook.name, def.name);
        }
        for hook in self.hooks_for(def.name, When::Before) {
            if !self.may_run(&ctx, hook) {
                continue;
            }
            // Its own before-image slot. Every hook and the handler used to
            // share one, and `remember` keeps the *first* value it is given, so
            // a before-hook that remembered anything took the slot and the
            // handler's real before-image was dropped on the floor: the audit
            // chain then certified, by hash, a "before" that no record ever
            // had, with nothing in the entry to say a third module supplied it.
            let hook_ctx = ctx.for_action(hook.name);
            (hook.handler)(hook_ctx.clone(), shown.clone(), None)
                .await
                // The summary says, in words, what this hook is for. It was
                // declared "for whoever is reading why their write was refused"
                // and read by nothing, so a refusal named a hook and left the
                // person to guess what it does.
                .map_err(|err| err.with("hook", hook.name).with("because", hook.summary))?;
            complain_if_it_remembered(&hook_ctx, hook.name, def.name);
        }

        // The chain hears of a write before its handler runs, and the entry
        // that says how it ended closes it in one transaction (ADR 0011). A
        // call that stops in between — dropped, its entry refused, its server
        // gone — leaves the write open, and the chain takes it in as one that
        // began and was not seen to end. A write that cannot be opened does not
        // happen.
        let opened = if def.kind == ActionKind::Write {
            Some(super::audit::open(self, &ctx, def, &input).await?)
        } else {
            None
        };
        let answer = self
            .run_opened(&ctx, def, input, approved.is_some(), shown, opened.as_ref())
            .await;
        if let Some(opened) = &opened {
            opened.ended().await;
        }
        answer
    }

    /// The rest of the call, once a write is open: the second person's yes,
    /// the handler, the after-hooks and the entry.
    async fn run_opened(
        &self,
        ctx: &Ctx,
        def: &super::ActionDef,
        input: serde_json::Value,
        approved: bool,
        shown: serde_json::Value,
        opened: Option<&crate::audit::Opened>,
    ) -> Result<Dispatched> {
        // What was asked for, by this call and no other: `ctx` is this call's.
        let asked = |answer| Dispatched::first(answer, ctx.waiting_for());
        // A write of many records at once waits for a second person's yes
        // where the owner gave `platform.bulk` a tier (spec 133): asked here,
        // once every guard and before-hook agreed, so what is asked is what
        // would have run. How many is the records it names, `ids`.
        if def.kind == ActionKind::Write
            && !approved
            && self.tables.many.contains(def.name)
            && let Some(opened) = opened
            && let Some(waiting) = crate::approval::asked_for_many(ctx, def.name, &input).await?
        {
            record(self, ctx, def, input, &waiting, opened).await;
            return Ok(asked(waiting));
        }
        // Any write the owner put behind a second person's yes (spec 134):
        // asked here, after the guards and the before-hooks, as a write of
        // many is. Not the machine's own work, and not the write an approval
        // is running now. Not the operator's command line either: it already
        // holds the database, and a second person cannot weigh it.
        if def.kind == ActionKind::Write
            && !approved
            && !ctx.principal().is_system()
            && !ctx.principal().is_operator()
            && crate::approval::may_be_gated(def.name, def.permission)
            && let Some(opened) = opened
            && let Some(waiting) =
                crate::approval::asked_for_write(ctx, def.name, &input, self.write_source(def.name))
                    .await?
        {
            record(self, ctx, def, input, &waiting, opened).await;
            return Ok(asked(waiting));
        }

        // A read that runs past its deadline is cut off and says so. A write is
        // not: abandoned half way it can still commit, and then it has happened
        // with no entry in the chain (`db::READ_DEADLINE` says why).
        // The permissions this registry declares, so a handler can refuse a
        // string no action of this build names (spec 149) without a catalog
        // that would have to be the same in every test.
        let declared: Vec<&'static str> = self
            .iter()
            .map(|def| def.permission)
            .chain(self.tables.declared.iter().copied())
            .collect();
        let handler = ASKED.scope(ctx.asking(), async {
            if def.kind == ActionKind::Read {
                let deadline = self.read_budget(crate::db::READ_DEADLINE);
                match tokio::time::timeout(deadline, (def.handler)(ctx.clone(), input.clone()))
                    .await
                {
                    Ok(result) => result.map_err(AppError::of_a_read),
                    Err(_) => {
                        tracing::warn!(
                            action = def.name,
                            tenant = ctx.tenant().as_str(),
                            millis = deadline.as_millis() as u64,
                            "a read ran past its deadline and was cut off"
                        );
                        Err(AppError::took_too_long("action.took_too_long")
                            .with("action", def.name)
                            .with("seconds", deadline.as_secs()))
                    }
                }
            } else {
                // A statement of a write whose reply was lost may have been
                // saved, whichever statement it was.
                (def.handler)(ctx.clone(), input.clone())
                    .await
                    .map_err(AppError::of_a_write)
            }
        });
        let result = CALLING
            .scope(self.clone(), DECLARED.scope(declared, handler))
            .await?;
        // Read now: what an after-hook or a rule asks for below is not what
        // this write waits for.
        let waits = ctx.waiting_for();
        // A yes that ran a module's own work in its transaction is the write
        // somebody asked for: its hooks, its entry and the rules it sets off
        // name them. A write gated as itself has a call and an entry of its
        // own below.
        let answered;
        let ctx = if def.name == DECIDE && result["outcome"] == "approved" {
            answered = ctx.also_asked_by(asked_for_the_effect(ctx, &result).await);
            &answered
        } else {
            ctx
        };
        // What this caller may see of it (spec 023).
        let result = if def.kind == ActionKind::Read && self.tables.policies.contains_key(def.name)
        {
            self.through_policies(ctx, def, result, false).await
        } else {
            result
        };

        // An after-hook cannot refuse, because the write has already happened
        // and two `query()` calls are two transactions — there is nothing to
        // roll back. Telling the caller their write failed when it did not
        // would be worse than the hook's own failure, so it is logged loudly
        // and the call succeeds. A hook that must be able to say no is a
        // before-hook, and the contract says so.
        for hook in self.hooks_for(def.name, When::After) {
            if !self.may_run(ctx, hook) {
                continue;
            }
            let hook_ctx = ctx.for_action(hook.name);
            if let Err(err) = (hook.handler)(
                hook_ctx.clone(),
                shown.clone(),
                Some(conceal(def.personal, redact(result.clone()))),
            )
            .await
            {
                tracing::error!(
                    hook = hook.name,
                    action = def.name,
                    tenant = ctx.tenant().as_str(),
                    actor = ctx.principal().user,
                    code = err.code,
                    "an after-hook failed; the action it followed had already happened"
                );
            }
            complain_if_it_remembered(&hook_ctx, hook.name, def.name);
        }

        if def.kind == ActionKind::Write
            && let Some(opened) = opened
            && !said_it_changed_nothing(ctx, def, &result)
            && !said_it_is_a_preference(ctx, def, &result)
        {
            record(self, ctx, def, input, &result, opened).await;
        } else if def.kind == ActionKind::Read && ctx.principal().connector.is_some() {
            // A read by an agent from outside is in the chain too (spec 036):
            // what it is shown leaves the workspace, so which read, asked how,
            // and how many records it answered — never what they said.
            record_a_read(ctx, def, input, &result).await;
        }
        if def.name == DECIDE && result["outcome"] == "approved" {
            return self
                .run_the_approved_write(ctx, result)
                .await
                .map(Dispatched::done)
                .map_err(AppError::of_a_write);
        }
        if def.name == crate::proposal::APPROVE {
            return self
                .run_the_proposal(ctx, result)
                .await
                .map(Dispatched::done)
                .map_err(AppError::of_a_write);
        }
        Ok(Dispatched::first(result, waits))
    }

    /// The action an agent proposed, run once a person approved it (spec 211
    /// §3): as the approver, with what the agent sent, through this same door
    /// (its guards, its hooks, its own entry in the chain, and a second
    /// person's yes where the owner asked for one, spec 134). After the
    /// approval, not inside it: the approval's entry is written first, naming
    /// the proposal's, and the proposal says how the run went (`ran`). A run
    /// refused now (the record changed since, say) is said to the approver
    /// and on the proposal.
    async fn run_the_proposal(
        &self,
        ctx: &Ctx,
        mut approved: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let Some(id) = approved["proposal"].as_str().map(str::to_string) else {
            return Ok(approved);
        };
        let Some(found) = crate::proposal::approved(ctx.handle(), &id).await? else {
            return Ok(approved);
        };
        let ctx = &ctx.also_asked_by(found.askers());
        let ran = Box::pin(self.call_once(ctx, &found.action, found.input, None)).await;
        let how = match &ran {
            Ok(did) if did.approval.is_some() => "waiting".to_string(),
            Ok(_) => "done".to_string(),
            Err(err) => err.code.to_string(),
        };
        if let Err(err) = crate::proposal::ran(ctx.handle(), &id, &how).await {
            tracing::error!(
                proposal = id,
                error = %err,
                "an approved proposal's outcome could not be written on it"
            );
        }
        approved["ran"] = serde_json::Value::String(how.clone());
        match ran {
            Ok(did) => approved["answer"] = did.answer,
            Err(err) if err.outcome_is_unknown() => {
                approved["said"] = serde_json::json!({ "code": "approvals.write_unknown" });
            }
            Err(_) => {
                approved["said"] = serde_json::json!({
                    "code": "agents.proposal_run_refused",
                    "params": { "code": how },
                });
            }
        }
        Ok(approved)
    }

    /// The write a request gated as itself, run once its last step said yes
    /// (spec 134, decision 4): as the person who said it, with what the asker
    /// sent, through this same door — its guards, its hooks and its entry in
    /// the chain. After the decision, not inside it: a module's handler is
    /// not SurrealQL and cannot run in the deciding transaction, so the
    /// request says how it went (`ran`), and a write refused now — the record
    /// changed since, the approver may not do it — is said to the approver
    /// and on the request, and asked for again if it is still wanted. Two
    /// people saying the last yes at once are one decision, because the step
    /// is one row; only the one whose decision stood runs the write.
    ///
    /// Nobody else ever runs it. Where its reply was lost, or the server
    /// stopped after the decision, the decision stands and a second press is
    /// told that it was decided: asker and approver are told that nobody knows
    /// (`approval::Standing::Unknown`), and the asker asks again if it is not
    /// there.
    async fn run_the_approved_write(
        &self,
        ctx: &Ctx,
        mut decided: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let Some(request) = decided["request"].as_str().map(str::to_string) else {
            return Ok(decided);
        };
        let Some(write) = crate::approval::approved_write(ctx.handle(), &request).await? else {
            return Ok(decided);
        };
        let ctx = &ctx.also_asked_by(write.asked_by);
        let run = Box::pin(self.call_once(ctx, &write.action, write.input, Some(&write.company)));
        // Asked from an assistant's card: held to what that card showed, now
        // that somebody has decided on it.
        let ran = match &write.reviewed {
            Some(shown) => crate::review::pressed(&write.action, shown, run).await,
            None => run.await,
        };
        // It met a module that is read-only, which only its handler could know:
        // asked again, so the yes can be given once that module is open.
        if let Err(err) = &ran
            && err.is_read_only()
        {
            crate::approval::asked_again(ctx.handle(), &request).await?;
            decided["ran"] = "waiting".into();
            decided["said"] = serde_json::json!({
                "code": "approvals.write_waits_for_module",
                "params": err.params,
            });
            return Ok(decided);
        }
        // Allowed, and it asked for the next approval, such as the one its
        // module puts on what it changes: nothing is written until that one is
        // decided. The request names it, so the asker's retry follows it.
        let next = ran.as_ref().ok().and_then(|did| did.approval.as_deref());
        let how = match &ran {
            Ok(_) if next.is_some() => "waiting".to_string(),
            Ok(_) => "done".to_string(),
            Err(err) => err.code.to_string(),
        };
        let written = next.or_else(|| ran.as_ref().ok().and_then(|did| did.answer["id"].as_str()));
        if let Err(err) =
            crate::approval::ran_with_record(ctx.handle(), &request, &how, written).await
        {
            tracing::error!(
                request,
                error = %err,
                "an approved write's outcome could not be written on its request"
            );
        }
        decided["ran"] = serde_json::Value::String(how.clone());
        if next.is_some() {
            decided["said"] = serde_json::json!({ "code": "approvals.write_waits_again" });
        } else if ran.as_ref().is_err_and(AppError::outcome_is_unknown) {
            decided["said"] = serde_json::json!({ "code": "approvals.write_unknown" });
        } else if ran.is_err() {
            decided["said"] = serde_json::json!({
                "code": "approvals.write_refused",
                "params": { "code": how },
            });
        }
        Ok(decided)
    }
}

/// Everybody who asked for the work a decision just ran in its own
/// transaction; none where the request's write is the registry's to run. The
/// decision stands whatever this read says, so a failure is logged.
async fn asked_for_the_effect(ctx: &Ctx, decided: &serde_json::Value) -> Vec<String> {
    let Some(request) = decided["request"].as_str() else {
        return Vec::new();
    };
    crate::approval::asked_for_the_effect(ctx.handle(), request)
        .await
        .unwrap_or_else(|err| {
            tracing::error!(
                request,
                error = %err,
                "who asked for an approved request could not be read; its entry will not say"
            );
            Vec::new()
        })
}
