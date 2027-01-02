use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::super::provider::{Asked, Call, Provider, Reply, Said};
use super::super::{Level, company, effective_model, guard, load, open, prompt, redact};
use super::card;
use super::references::References;
use super::told::{records_in, refused, report_told, told};
use super::tools::{allow_tools, apply_load, tools_for_loaded};
use super::{
    Answered, Before, CHOOSE, MOST_TURNS, Made, Outcome, PromptUsed, SentRecord, Step, level_of,
    max_steps,
};
use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::lending::Lent;
use crate::registry::{ActionDef, ActionKind, Registry};

/// Only in the application. Outside callers use the registry directly.
pub fn waits(def: &ActionDef) -> bool {
    def.kind == ActionKind::Write
}

/// Carry out one request in words, under the person's lending of `rights`.
///
/// Nothing is called, the provider included, unless the workspace has a model
/// and the person has lent this set. Every tool is an action called through
/// the registry as the person, holding the lending, so the chain names the
/// person, that an agent acted and the lending it spent; the model is sent
/// the set's actions the person may call, and the registry refuses the rest.
pub async fn ask(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
) -> Result<Answered> {
    ask_after(registry, ctx, provider, words, rights, Before::default()).await
}

/// `ask`, after the person chose one of several records with the same name:
/// the same words, with the chosen record and no new card.
pub async fn ask_choosing(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
    choices: Vec<String>,
) -> Result<Answered> {
    ask_after(
        registry,
        ctx,
        provider,
        words,
        rights,
        Before {
            choices,
            ..Before::default()
        },
    )
    .await
}

/// `ask`, continuing a conversation: its earlier words are sent first, and
/// the workspace's instructions after the product's own.
pub async fn ask_after(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
    before: Before,
) -> Result<Answered> {
    // A person asks; an agent, a key or the MCP door's session does not ask
    // another agent.
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("agent.person_only"));
    }
    // Held until the turn ends, including the wait on the model. A turn in
    // flight is not an idle workspace (spec 154).
    let _busy = ctx.handle().stay();
    let model = effective_model(ctx.handle())
        .await?
        .ok_or_else(|| AppError::new("agents.no_model"))?;
    let level = level_of(&model);
    // The guard's run: on the company's model every check always runs, and
    // on a workspace's own model at blind too. At masked and full the tool
    // answers that level shows by design are exempt (spec 148, part H).
    let company = company::available(ctx.handle()).await?;
    let run = guard::Run::start(ctx.handle(), level, company, ctx.now()).await?;
    let set = registry.rights(rights).ok_or_else(|| {
        AppError::new("agent.no_such_rights")
            .with("rights", rights)
            .on_field("rights")
    })?;
    let lending = crate::lending::live(ctx, rights)
        .await?
        .ok_or_else(|| AppError::forbidden("agent.not_lent").with("rights", rights))?;
    let agent = ctx.lent_to_an_agent(Lent {
        id: lending.id,
        rights: rights.to_string(),
    });
    // Loaded modules are this ask's. The next ask starts from the three tools.
    let mut loaded: BTreeSet<_> = before
        .completed
        .iter()
        .filter(|step| {
            step.outcome == "done" && step.action != open::NAME && step.action != load::NAME
        })
        .map(|step| crate::entitlement::module_of(&step.action).to_owned())
        .collect();
    let tools = tools_for_loaded(registry, &agent, set, &loaded);
    // The tool list is this build's own text, never a workspace's value. The
    // provider's wire exempts it too; saying it here keeps a scripted or
    // in-process provider's run honest about what it was allowed to see.
    allow_tools(&run, &tools);
    // Part C: the person's words, and the earlier words of the conversation,
    // become references before any model is called (spec 148). One reference
    // table for the whole run: a tool given @n1 gets the record with the
    // person's authority, exactly as it gets one for a tool's own answer.
    let mut references = References::for_a_run();
    let mut said = before.said;
    for turn in &mut said {
        let Said::Person { words } = turn else {
            continue;
        };
        match redact::rewrite(run.known_names(), words, &before.choices, &mut references) {
            redact::Rewrite::Words(rewritten) => *words = rewritten,
            redact::Rewrite::Choose(candidates) => {
                return Ok(Answered {
                    words: None,
                    steps: vec![choosing(candidates)],
                    stopped: None,
                    conversation: None,
                    resume: None,
                    sent: None,
                    sent_record: None,
                    labels: None,
                });
            }
        }
    }
    let sent = match redact::rewrite(run.known_names(), words, &before.choices, &mut references) {
        redact::Rewrite::Words(words) => words,
        redact::Rewrite::Choose(candidates) => {
            return Ok(Answered {
                words: None,
                steps: vec![choosing(candidates)],
                stopped: None,
                conversation: None,
                resume: None,
                sent: None,
                sent_record: None,
                labels: None,
            });
        }
    };
    said.push(Said::Person {
        words: sent.clone(),
    });
    // Reissue references from verified records only. Never replay old inputs,
    // display values, provider state or an answer from a more permissive level.
    let mut blocked = None;
    let mut unnamed: Vec<Unnamed> = Vec::new();
    for step in &before.completed {
        let decision = match step.outcome.as_str() {
            "approval_waiting" => {
                blocked = Some("agents.approval_waiting");
                Some(
                    serde_json::json!({"waiting":"another person must approve this write; it has not run"}),
                )
            }
            "approval_refused" => {
                blocked.get_or_insert("agents.approval_refused");
                Some(serde_json::json!({"refused":"the requested write did not run"}))
            }
            "approval_unknown" => {
                blocked.get_or_insert("shell.write_unknown");
                Some(
                    serde_json::json!({"unknown":"nobody knows whether the write ran; the person has to look"}),
                )
            }
            "done" => None,
            _ => continue,
        };
        if step.action == open::NAME
            || step.action == load::NAME
            || step.action == crate::report_run::NAME
            || crate::similar::is_set(&step.action)
        {
            continue;
        }
        let def = registry.authorize(&agent, &step.action)?;
        let reported = match decision {
            Some(decision) => decision,
            None => {
                let answer = serde_json::json!({"id":step.record});
                let reference = references.keep(def.name, &answer);
                // Its name was not kept with the conversation. To read it again
                // is to ask every table whose record this is, once a step, and
                // the last step's turn shows none of them: a card asks for the
                // names on it (`card::prepare`), and `name_mentioned` for the
                // rest.
                if let Some(id) = &step.record {
                    unnamed.push(Unnamed {
                        reference: reference.clone(),
                        id: id.clone(),
                        from: def.name,
                    });
                }
                told(registry, def, Level::Blind, &answer, &reference)
            }
        };
        let call = format!("call_step_{}", said.len());
        run.allow_call_id(&call);
        said.push(Said::Model {
            words: None,
            calls: vec![Call {
                id: call.clone(),
                tool: step.action.clone(),
                input: serde_json::json!({}),
                carried: None,
            }],
        });
        said.push(Said::Tool {
            call,
            told: reported,
        });
    }
    // The person's own words (after part C) are already the model's: a tool
    // answer that repeats one is not a value the model learned from the tool.
    run.seen(&sent);
    // Earlier turns are history: not an exemption, but a refusal can say the
    // value overlapped them.
    for turn in &said {
        match turn {
            Said::Person { words } => run.history(words),
            Said::Model {
                words: Some(words), ..
            } => run.history(words),
            Said::Tool { told, .. } => run.told(told),
            _ => {}
        }
    }
    let language = before.language.as_deref().unwrap_or("en");
    let spoken = prompt::of(level, language);
    let prompt_used = PromptUsed {
        version: spoken.version.to_string(),
        language: spoken.language.to_string(),
    };
    let mut asked = Asked {
        instructions: spoken.text,
        workspace: before.workspace,
        tools,
        said,
        guard: Some(run.clone()),
    };
    // A status report cannot start another tool call. Use the product's
    // own words on the card even if the provider claims success.
    if let Some(code) = blocked {
        asked.tools.clear();
        let sent_record = Some(SentRecord::of(&asked, prompt_used));
        called(provider, &asked).await?;
        return Ok(Answered {
            words: None,
            steps: Vec::new(),
            stopped: Some(code.into()),
            conversation: None,
            resume: None,
            sent: Some(sent),
            sent_record,
            labels: Some(references.labels()),
        });
    }
    let mut steps = Vec::new();
    let mut review_company = None;
    // One screen.open per ask (spec 150). A second call, even on a later
    // turn of the same ask, is refused and the first result stays.
    let mut opened = before
        .completed
        .iter()
        .any(|step| step.action == open::NAME);
    let mut sent_record = None;
    let max_steps = max_steps().saturating_sub(before.completed.len());
    // The same call with the same input failing twice ends the ask: retrying
    // a refusal that cannot change spends the person's time and money, and a
    // model that cannot tell why will keep trying (spec 148, test 3).
    let mut failed: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut stopped: Option<String> = None;
    let mut lending_ended = false;
    'turns: for _ in 0..MOST_TURNS {
        // What this call carries, exactly: the same value the provider is
        // handed below. Part F keeps it for the person, never the wire's
        // private shape.
        sent_record = Some(SentRecord::of(&asked, prompt_used.clone()));
        let reply = match called(provider, &asked).await {
            Ok(reply) => reply,
            // A refusal names the tools already called, so the harness can say
            // what the ask reached before it stopped. Action names are the
            // product's, never a workspace value.
            Err(mut err) => {
                if !steps.is_empty() {
                    err.params.insert(
                        "called".into(),
                        steps
                            .iter()
                            .map(|step: &Step| step.action.as_str())
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                }
                return Err(err);
            }
        };
        if let Some(words) = &reply.words {
            run.history(words);
        }
        if reply.calls.is_empty() {
            if let Some(words) = &reply.words {
                name_mentioned(registry, ctx, &mut references, &mut unnamed, words).await;
            }
            return Ok(Answered {
                words: reply.words,
                steps,
                stopped: None,
                conversation: None,
                resume: None,
                sent: Some(sent),
                sent_record,
                labels: Some(references.labels()),
            });
        }
        // The model may answer in words after the last tool it was allowed:
        // only a further call ends the ask. What it drew stays on the screen.
        if steps.len() >= max_steps {
            stopped = Some("agent.too_many_steps".into());
            break;
        }
        for call in &reply.calls {
            // The call's id is the provider's own text, echoed on the next
            // request. Exempt it only when it has a provider id's shape and is
            // not a recorded tool value or a display name; an arbitrary string
            // a model put there is not an exemption.
            run.allow_call_id(&call.id);
            run.seen_call(&call.input.to_string());
        }
        asked.said.push(Said::Model {
            words: reply.words.clone(),
            calls: reply.calls.clone(),
        });
        // Finish this batch of independent calls only. A dependent call
        // needs the reference that exists only after a successful press.
        for call in reply.calls {
            if steps.len() >= max_steps {
                stopped = Some("agent.too_many_steps".into());
                break 'turns;
            }
            // The lending first, live: one taken back or ended stops the run
            // here, before a reference is put back or anything is called.
            if let Err(err) = still_lent(&agent).await {
                stopped = Some(err.code);
                lending_ended = true;
                break 'turns;
            }
            let refused_call = call.tool.clone();
            let refused_input = serde_json::to_string(&call.input).unwrap_or_default();
            // `tools.load` is not an action. A success rebuilds the list for
            // the next request of this turn; a refusal loads nothing.
            let (step, told, refresh) = if call.tool == load::NAME {
                let (step, told, refresh) =
                    apply_load(registry, &agent, set, &mut loaded, &run, &call);
                (Some(step), told, refresh)
            } else {
                // A form opened with a record of an earlier step says its name.
                if call.tool == open::NAME {
                    let input = call.input.to_string();
                    name_mentioned(registry, ctx, &mut references, &mut unnamed, &input).await;
                }
                let (step, told) = one_tool(
                    registry,
                    ctx,
                    &agent,
                    level,
                    &mut references,
                    &run,
                    &call,
                    &mut opened,
                    words,
                )
                .await;
                (step, told, false)
            };
            let refused = told.get("refused").is_some();
            if let Some(mut step) = step {
                if matches!(step.outcome, Outcome::Waiting) {
                    if review_company.is_none() {
                        let company = ctx
                            .current_company()
                            .ok_or_else(|| AppError::conflict("agents.review_ended"))?;
                        let name = if crate::identity::companies(ctx.handle()).await?.len() > 1 {
                            Some(
                                crate::identity::company_of(ctx.handle(), &company)
                                    .await?
                                    .name,
                            )
                        } else {
                            None
                        };
                        review_company = Some((company, name));
                    }
                    let (company, company_name) = review_company.clone().expect("prepared company");
                    let key = crate::once::review_key(ctx.now(), &company, &crate::ids::new_id());
                    step.review = Some(super::Review {
                        review_key: step.key_of(&key),
                        company,
                        company_name,
                    });
                }
                steps.push(step);
            }
            run.told(&told);
            asked.said.push(Said::Tool {
                call: call.id,
                told,
            });
            if refresh {
                asked.tools = tools_for_loaded(registry, &agent, set, &loaded);
                allow_tools(&run, &asked.tools);
            }
            if refused {
                let seen = failed
                    .entry((refused_call, refused_input))
                    .or_insert(0usize);
                *seen += 1;
                if *seen >= 2 {
                    stopped = Some("agent.repeated_failure".into());
                    break 'turns;
                }
            }
        }
        if steps.iter().any(waiting) {
            break;
        }
    }
    // Nothing could continue a card whose lending has ended: it is not shown.
    if lending_ended {
        steps.retain(|step| !waiting(step));
    }
    // A batch that prepared a write ends with the person, however it ended:
    // no model is asked again before they press, so a limit reached or a call
    // refused twice in it stops nothing further. The cards are whole ones,
    // with a key the conversation can check and a time limit.
    if steps.iter().any(waiting) {
        return Ok(Answered {
            words: None,
            steps,
            stopped: None,
            conversation: None,
            resume: None,
            sent: Some(sent),
            sent_record,
            labels: Some(references.labels()),
        });
    }
    let code = stopped.unwrap_or_else(|| "agent.too_many_turns".into());
    tracing::warn!(
        steps = steps.len(),
        code,
        "a model was still asking for tools and was stopped"
    );
    Ok(Answered {
        words: None,
        steps,
        stopped: Some(code),
        conversation: None,
        resume: None,
        sent: Some(sent),
        sent_record,
        labels: Some(references.labels()),
    })
}

/// A record of an earlier step, which this turn has read no name of.
struct Unnamed {
    reference: String,
    id: String,
    from: &'static str,
}

/// Read, as this person, the names of the earlier steps' records that `text`
/// refers to: what the model says about one, or a form it opens with one, is
/// drawn by name.
async fn name_mentioned(
    registry: &Registry,
    person: &Ctx,
    references: &mut References,
    unnamed: &mut Vec<Unnamed>,
    text: &str,
) {
    // `@a.1` does not stand in `@a.12`.
    let mentioned = |record: &Unnamed| {
        text.match_indices(&record.reference).any(|(at, found)| {
            !text[at + found.len()..].starts_with(|next: char| next.is_ascii_digit())
        })
    };
    let (asked, rest) = std::mem::take(unnamed).into_iter().partition(mentioned);
    *unnamed = rest;
    let asked: Vec<Unnamed> = asked;
    for record in asked {
        if references.named(&record.id).is_none()
            && let Some(name) = card::name_of(registry, person, &record.id, Some(record.from)).await
        {
            references.learn(&record.id, &name);
        }
    }
}

fn waiting(step: &Step) -> bool {
    matches!(step.outcome, Outcome::Waiting)
}

/// The card that asks the person which record they meant (spec 148, part C):
/// a step in the answer, as a confirm is, and no model was called.
fn choosing(candidates: Vec<redact::Candidate>) -> Step {
    Step {
        review: None,
        preview: Default::default(),
        blocked: None,
        shown: None,
        action: CHOOSE.to_string(),
        input: serde_json::json!({}),
        outcome: Outcome::Choosing { candidates },
        record: None,
        open: None,
        panels: Vec::new(),
        guide: None,
    }
}

async fn still_lent(agent: &Ctx) -> Result<()> {
    let lendings = &agent.principal().lendings;
    if lendings.is_empty() {
        return Err(AppError::forbidden("agent.not_lent"));
    }
    for lent in lendings {
        crate::lending::still_lent(agent, lent).await?;
    }
    Ok(())
}

/// One call to the provider, logged by its shape: how long, how many tokens
/// each way, how it ended. Never the words of either side.
async fn called(provider: &dyn Provider, asked: &Asked) -> Result<Reply> {
    let started = Instant::now();
    let reply = provider.reply(asked).await;
    let millis = started.elapsed().as_millis() as u64;
    match &reply {
        Ok(reply) => tracing::info!(
            millis,
            tokens_in = reply.tokens_in,
            tokens_out = reply.tokens_out,
            tools = reply.calls.len(),
            outcome = "answered",
            "a model was called"
        ),
        Err(err) => tracing::warn!(
            millis,
            outcome = "failed",
            code = err.code,
            "a model was called"
        ),
    }
    reply
}

/// One tool the model asked for: the step for the person, if anything was
/// asked of the registry, and what the model is told.
///
/// `person` is who asked, without the lending: only what their own card shows
/// is read with it. `words` are theirs, before a name became a reference. A
/// draft is judged against them. They are not put on the model's wire.
#[allow(clippy::too_many_arguments)]
async fn one_tool(
    registry: &Registry,
    person: &Ctx,
    agent: &Ctx,
    level: Level,
    references: &mut References,
    run: &guard::Run,
    call: &Call,
    opened: &mut bool,
    words: &str,
) -> (Option<Step>, serde_json::Value) {
    // Not an action: the person's screens, checked without the lending
    // (spec 150). A second one in this ask is refused inside.
    if call.tool == open::NAME {
        return open::perform(registry, agent, references, run, call, opened, words);
    }
    // Asked of the registry before anything else, as every call is: an action
    // the lending does not name, or one the person may not call, is refused
    // here, and the person is shown that the model asked for it.
    let def = match registry.authorize(agent, &call.tool) {
        Ok(def) => def,
        Err(err) => {
            let step = Step {
                review: None,
                preview: Default::default(),
                blocked: None,
                shown: None,
                action: call.tool.clone(),
                input: crate::registry::redact(call.input.clone()),
                outcome: Outcome::Refused {
                    code: err.code.clone(),
                },
                record: None,
                open: None,
                panels: Vec::new(),
                guide: None,
            };
            return (Some(step), refused(run, &err));
        }
    };
    let input = match references.put_in(call.input.clone(), &|action| {
        registry.authorize(agent, action).map(|_| ())
    }) {
        Ok(input) => input,
        Err(err) => return (None, refused(run, &err)),
    };
    let shown_input = crate::registry::redact(input.clone());
    if waits(def) {
        let input = card::as_its_form_sends(registry, def, input);
        let card = card::prepare(registry, person, def, &input, references).await;
        let step = Step {
            review: None,
            preview: card.preview,
            blocked: card.blocked,
            shown: card.shown,
            action: def.name.to_string(),
            input: card.input,
            outcome: Outcome::Waiting,
            record: None,
            open: None,
            panels: Vec::new(),
            guide: None,
        };
        let told = serde_json::json!({ "waiting": "prepared, awaiting the person’s press" });
        return (Some(step), told);
    }
    match registry.call(agent, def.name, input).await {
        Ok(answer) => {
            // A report's or a similar's answer is a surface: its column
            // labels and kinds are the product's words, not a record's value,
            // and the model is told only a reference and a count. Record the
            // rows alone, so a column called `name` is not mistaken for a
            // value that must not leave.
            let report = def.name == crate::report_run::NAME;
            let set = report || crate::similar::is_set(def.name);
            let recorded = if set {
                answer
                    .get("rows")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null)
            } else {
                answer.clone()
            };
            // Every workspace value this tool answered is now one the guard
            // must not let out again in this run (spec 148, part H). An
            // answer the build itself wrote is exempt: a model may rightly
            // write a manifest's or an article's words in its next call. A
            // mixed answer is split, so a workspace's name and custom fields
            // are still recorded and only the product's part is exempt
            // (spec 148, test 3).
            let (workspace, product) = registry
                .answers(def.name)
                .split(&recorded, registry.product_text());
            run.record(def.name, &workspace);
            run.allow_answer(&product);
            // A report answers a set, and the model is told its own kind of
            // reference (`@r1`) and nothing else, whatever the level: the
            // answer is drawn on the person's screen, not read by a model.
            let reference = if set {
                let rows = answer
                    .get("rows")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let title = answer
                    .get("title")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                references.keep_set(&rows, title)
            } else {
                references.keep(def.name, &answer)
            };
            let told = if set {
                report_told(&reference, records_in(&answer).unwrap_or(0))
            } else {
                told(registry, def, level, &answer, &reference)
            };
            // At masked and full on a workspace's own model, what the level
            // shows is exempt; at blind and on the company's model nothing is.
            run.allow_shown(&told);
            let record = registry.subject_of(def.name).and_then(|subject| {
                answer
                    .get(subject.id)
                    .and_then(serde_json::Value::as_str)
                    .map(|id| Made {
                        kind: subject.kind.to_string(),
                        id: id.to_string(),
                    })
            });
            let step = Step {
                review: None,
                preview: Default::default(),
                blocked: None,
                shown: None,
                action: def.name.to_string(),
                input: shown_input,
                outcome: Outcome::Done { answer },
                record,
                open: None,
                panels: Vec::new(),
                guide: None,
            };
            (Some(step), told)
        }
        Err(err) => {
            let told = refused(run, &err);
            let step = Step {
                review: None,
                preview: Default::default(),
                blocked: None,
                shown: None,
                action: def.name.to_string(),
                input: shown_input,
                outcome: Outcome::Refused {
                    code: err.code.clone(),
                },
                record: None,
                open: None,
                panels: Vec::new(),
                guide: None,
            };
            (Some(step), told)
        }
    }
}
