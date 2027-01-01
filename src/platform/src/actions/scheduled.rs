use serde::Deserialize;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::gate::Gate;
use crate::identity::Role;
use crate::jobs;
use crate::page::Page;
use crate::registry::{ActionDef, ActionKind};

use super::shared::{out, read};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByKey {
    key: String,
}

/// Authority over a job, beyond what a permission can say.
///
/// `jobs.write` says whether a role may touch the schedule at all. It cannot
/// say what the job will *do*, because that is a fact about the row rather than
/// about the action: the key names an action, and the runner calls that action
/// as the machine, whose role is owner (`jobs::tick`). So asking for a job to
/// run is asking for a call at the machine's authority, and that is checked
/// here.
///
/// Two halves, the same two the door itself applies:
///
/// * the workspace has to be allowed to use the job's action at all — the
///   check `Registry::authorize` makes first, and the one `jobs::tick` will
///   make when the run comes round, so a job of a revoked module is refused
///   when it is asked for rather than an hour later in a log line;
/// * the caller has to be an owner, because an owner is what the machine is
///   when it runs. `jobs` is not about the workspace and `write` reaches
///   everybody who does the work, so an operator holds `jobs.write` — and
///   without this could press `events.drain`, an action whose own permission
///   is `platform.admin` and the owner's alone, or, the day a module ships a
///   `Schedule::Manual` job, a period close.
///
/// This is coarser than authorising the caller against the job's own action,
/// which is what the door does. Coarser in the safe direction: it refuses
/// where the action's own permission might have allowed, and never the other
/// way round.
///
/// And an agent asks for no job a person must press.
/// The run is the machine's, where no agent's fence is, so an agent asking for
/// `accounting.post` had the ledger posted that its own call of the action
/// would only have proposed. The registry running this call
/// (`crate::registry::calling`) says whether the job's action is in an
/// approval class or asks to be confirmed; if so, this is the line before money
/// moves, and `crate::gate::reached` refuses an agent's write here and says
/// nothing for a person or the machine. A handler asked with no registry (the
/// tests and the bench that call `definitions` bare) cannot tell, so an agent
/// is refused outright there.
fn guard_asking_for_a_job(ctx: &Ctx, job: &jobs::Job) -> Result<()> {
    if !ctx.may_use(&job.action) {
        return Err(AppError::forbidden("entitlement.not_enabled")
            .with("action", &job.action)
            .with("module", crate::entitlement::module_of(&job.action))
            .on_field("key"));
    }
    if ctx.role() != Role::Owner {
        return Err(AppError::forbidden("action.not_allowed")
            .with("action", &job.action)
            .with(
                "because",
                "a job runs as the machine, so only an owner may ask for one",
            )
            .on_field("key"));
    }
    match crate::registry::calling() {
        Some(registry) => {
            let gate = registry.gate(&job.action);
            let confirm = registry.get(&job.action).is_ok_and(|def| def.confirm);
            if gate != Gate::None || confirm {
                // A confirm with no class is said as the agent branch of the
                // registry says it.
                crate::gate::reached(gate).map_err(|err| {
                    let err = err.with("job", &job.key);
                    if gate == Gate::None {
                        err.with("gate", "confirm")
                    } else {
                        err
                    }
                })?;
            }
        }
        None if ctx.principal().is_agent() => {
            return Err(AppError::forbidden("agent.needs_the_person")
                .with("action", "jobs.run_now")
                .with("job", &job.key));
        }
        None => {}
    }
    Ok(())
}

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "jobs.list",
            permission: "jobs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What runs by itself, and when it last did",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&jobs::list_page(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "jobs.run_now",
            permission: "jobs.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for a job to run at the next opportunity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ByKey = read(input)?;
                    // Read it before moving it: what may be asked for depends
                    // on what the row says this job runs.
                    let job = jobs::get(ctx.handle(), &args.key).await?.ok_or_else(|| {
                        AppError::not_found("jobs.unknown")
                            .with("job", &args.key)
                            .on_field("key")
                    })?;
                    guard_asking_for_a_job(&ctx, &job)?;
                    let job =
                        jobs::request_run(ctx.handle(), &args.key, ctx.set_going_by()).await?;
                    out(&job)
                })
            },
        },
    ]
}
