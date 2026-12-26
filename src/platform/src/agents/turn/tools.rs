use std::collections::{BTreeMap, BTreeSet};

use super::super::provider::{Call, Tool};
use super::super::{guard, load, open};
use super::told::refused;
use super::{Outcome, Step};
use crate::context::Ctx;
use crate::registry::{ActionDef, Registry};

/// The tool list one person is offered on the first request of a turn
/// (spec 148, test 3; spec 193): `report.run`, `screen.open`, and
/// `tools.load`. Action tools arrive on a later request of the same turn,
/// after `tools.load` names their module.
pub fn tools_for(registry: &Registry, agent: &Ctx, set: &crate::lending::Rights) -> Vec<Tool> {
    tools_for_loaded(registry, agent, set, &BTreeSet::new())
}

/// The same list once `loaded` modules are in for this turn (spec 193).
///
/// The filter is unchanged: the lending's actions, `authorize`, and
/// `answers_records` (so a manifest's `not_a_tool` stays out). `report.run`
/// is always first when the lending names it, with only the loaded modules'
/// sources. `screen.open` and `tools.load` follow. Loaded action tools come
/// last, by name. `report.run` is not listed again with them.
pub fn tools_for_loaded(
    registry: &Registry,
    agent: &Ctx,
    set: &crate::lending::Rights,
    loaded: &BTreeSet<String>,
) -> Vec<Tool> {
    let offered = offered(registry, agent, set);
    let mut tools = Vec::new();
    if let Some(def) = offered
        .iter()
        .find(|def| def.name == crate::report_run::NAME)
    {
        let tool = match crate::report_run::tool_loaded(
            agent.role(),
            &|action| agent.may_use(action),
            loaded,
        ) {
            Ok((summary, input)) => Tool {
                name: def.name.to_string(),
                summary,
                input,
            },
            Err(_) => Tool {
                name: def.name.to_string(),
                summary: def.summary.to_string(),
                input: serde_json::json!({ "type": "object" }),
            },
        };
        tools.push(tool);
    }
    tools.push(open::tool(registry, agent));
    tools.push(load::tool(&module_lines(&offered)));
    let mut actions: Vec<Tool> = offered
        .iter()
        .filter(|def| def.name != crate::report_run::NAME)
        .filter(|def| loaded.contains(crate::entitlement::module_of(def.name)))
        .map(|def| Tool {
            name: def.name.to_string(),
            summary: if super::waits(def) {
                format!(
                    "Prepare only. Wait for the person to press. {}",
                    def.summary
                )
            } else {
                def.summary.to_string()
            },
            input: serde_json::json!({ "type": "object" }),
        })
        .collect();
    actions.sort_by(|left, right| left.name.cmp(&right.name));
    tools.extend(actions);
    tools
}

/// The actions this lending lets this person call, less `not_a_tool`.
fn offered<'a>(
    registry: &'a Registry,
    agent: &Ctx,
    set: &crate::lending::Rights,
) -> Vec<&'a ActionDef> {
    set.actions
        .iter()
        .filter_map(|name| registry.authorize(agent, name).ok())
        .filter(|def| registry.answers_records(def.name))
        .collect()
}

/// One line per module those actions belong to, in module order.
fn module_lines(offered: &[&ActionDef]) -> BTreeMap<String, String> {
    let mut lines = BTreeMap::new();
    for def in offered {
        let module = crate::entitlement::module_of(def.name);
        lines
            .entry(module.to_string())
            .or_insert_with(|| load::line(module));
    }
    lines
}

/// The tool list is this build's own text. Exempt every byte of it.
pub(super) fn allow_tools(run: &guard::Run, tools: &[Tool]) {
    for tool in tools {
        run.allow(&tool.name);
        run.allow(&tool.summary);
        run.allow(&tool.input.to_string());
    }
}

/// `tools.load`: not an action. On success the names join `loaded` and the
/// next request of this turn offers those modules. A refusal loads nothing.
pub(super) fn apply_load(
    registry: &Registry,
    agent: &Ctx,
    set: &crate::lending::Rights,
    loaded: &mut BTreeSet<String>,
    run: &guard::Run,
    call: &Call,
) -> (Step, serde_json::Value, bool) {
    let allowed = offered(registry, agent, set)
        .into_iter()
        .map(|def| crate::entitlement::module_of(def.name).to_string())
        .collect();
    let input = crate::registry::redact(call.input.clone());
    match load::take(&allowed, loaded, &call.input) {
        Ok(names) => {
            for name in &names {
                loaded.insert(name.clone());
                run.allow(name);
            }
            let told = serde_json::json!({ "loaded": names });
            // The acknowledgement names modules, which are product words.
            // It is not a workspace value, so it is not recorded.
            run.allow(&told.to_string());
            let step = Step {
                review: None,
                preview: Default::default(),
                blocked: None,
                shown: None,
                action: load::NAME.to_string(),
                input,
                outcome: Outcome::Done {
                    answer: told.clone(),
                },
                record: None,
                open: None,
                panels: Vec::new(),
                guide: None,
            };
            (step, told, true)
        }
        Err(err) => {
            let step = Step {
                review: None,
                preview: Default::default(),
                blocked: None,
                shown: None,
                action: load::NAME.to_string(),
                input,
                outcome: Outcome::Refused {
                    code: err.code.clone(),
                },
                record: None,
                open: None,
                panels: Vec::new(),
                guide: None,
            };
            (step, refused(run, &err), false)
        }
    }
}
