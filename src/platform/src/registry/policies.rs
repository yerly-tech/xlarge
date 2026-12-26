use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::{ActionDef, ActionKind, PolicyGate, ReadPolicy, Registry};

/// The keys of `value`, at any depth, set to nothing.
fn masked(value: &mut serde_json::Value, fields: &[String]) {
    crate::json_out::hide_in_value(value, fields);
}

/// A policy with no gate always applies. One with gates applies only while
/// some gate says so, and a gate that is off skips that policy alone.
async fn policy_applies(policy: &ReadPolicy, ctx: &Ctx) -> bool {
    if policy.gates.is_empty() {
        return true;
    }
    for gate in &policy.gates {
        if gate(ctx).await {
            return true;
        }
    }
    false
}

/// Whether any of the keys holds something, at any depth.
fn holds(value: &serde_json::Value, fields: &[String]) -> bool {
    match value {
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(key, inner)| (fields.contains(key) && !inner.is_null()) || holds(inner, fields)),
        serde_json::Value::Array(items) => items.iter().any(|item| holds(item, fields)),
        _ => false,
    }
}

impl Registry {
    /// Add a module's read policy (its `module.toml`). Each action must be a
    /// read this build has, and each role one there is.
    pub fn guard_reads(&mut self, decl: &crate::manifest::ReadPolicyDecl) -> Result<()> {
        let hidden_from = decl
            .hidden_from
            .iter()
            .map(|role| role.parse())
            .collect::<Result<Vec<crate::identity::Role>>>()?;
        for action in &decl.actions {
            if self.get(action)?.kind != ActionKind::Read {
                return Err(AppError::internal("registry.policy_on_a_write")
                    .with("action", action.as_str()));
            }
            let recorded = match (&decl.recorded_on, &decl.kind, &decl.id) {
                (Some(on), Some(kind), Some(id)) if on == action => {
                    Some((kind.clone(), id.clone()))
                }
                _ => None,
            };
            self.tables_mut()
                .policies
                .entry(action.clone())
                .or_default()
                .push(ReadPolicy {
                    name: decl.name.clone(),
                    fields: decl.fields.clone(),
                    hidden_from: hidden_from.clone(),
                    recorded,
                    gates: Vec::new(),
                });
        }
        Ok(())
    }

    /// This policy hides its fields only while `gate` says so.
    ///
    /// A policy with no gate hides them always, which is what a tax number
    /// does. A name no policy has stops the boot: a gate on a typo would
    /// never run and never say so.
    pub fn when_policy(&mut self, name: &str, gate: PolicyGate) -> Result<()> {
        let mut found = false;
        for policies in self.tables_mut().policies.values_mut() {
            for policy in policies.iter_mut() {
                if policy.name == name {
                    policy.gates.push(gate);
                    found = true;
                }
            }
        }
        if !found {
            return Err(AppError::internal("registry.no_such_policy").with("policy", name));
        }
        Ok(())
    }

    /// The answer as this caller may see it, and a read that showed a guarded
    /// field put in the chain when its policy says so — or always, for a
    /// file taken away (`exported`).
    pub(super) async fn through_policies(
        &self,
        ctx: &Ctx,
        def: &ActionDef,
        mut answer: serde_json::Value,
        exported: bool,
    ) -> serde_json::Value {
        for policy in self.tables.policies.get(def.name).into_iter().flatten() {
            if !policy_applies(policy, ctx).await {
                continue;
            }
            if policy.hidden_from.contains(&ctx.principal().role) {
                masked(&mut answer, &policy.fields);
                // A streamed list is the page's bytes and null here (spec 176).
                // The same fields are cleared in the page, or the role sees them.
                if answer.is_null() {
                    crate::page::hide_in_the_page(&policy.fields);
                }
                continue;
            }
            if !(exported || policy.recorded.is_some()) || !holds(&answer, &policy.fields) {
                continue;
            }
            let subject = policy.recorded.as_ref().and_then(|(kind, at)| {
                answer
                    .get(at.as_str())
                    .and_then(serde_json::Value::as_str)
                    .map(|id| crate::audit::Subject {
                        kind: kind.to_string(),
                        id: id.to_string(),
                    })
            });
            let entry = crate::audit::Record {
                tenant: ctx.tenant().as_str(),
                action: def.name,
                principal: ctx.principal(),
                input: None,
                before: None,
                after: Some(serde_json::json!({
                    "policy": policy.name,
                    "shown": policy.fields,
                    "exported": exported,
                })),
                subject,
            };
            if let Err(err) = crate::audit::write(ctx.handle(), entry).await {
                tracing::error!(
                    action = def.name,
                    policy = policy.name.as_str(),
                    error = %err,
                    "AUDIT NOT WRITTEN: a guarded field was shown and the chain does not say so"
                );
            }
        }
        answer
    }

    /// Whether a read has a policy that hides something from somebody: what
    /// an export asks before it says what it took.
    pub fn has_policies(&self, action: &str) -> bool {
        self.tables.policies.contains_key(action)
    }

    /// Every field a policy guards in a read's answer, whoever it is hidden
    /// from: what a model at *masked* is never shown (spec 033), the owner's
    /// own agent included.
    pub fn guarded_fields(&self, action: &str) -> Vec<String> {
        self.tables
            .policies
            .get(action)
            .into_iter()
            .flatten()
            .flat_map(|policy| policy.fields.iter().cloned())
            .collect()
    }

    /// The fields these reads hide from this person now: what their own card
    /// of a prepared write leaves hidden (ADR 0033).
    pub(crate) async fn hidden_from(&self, ctx: &Ctx, reads: impl Fn(&str) -> bool) -> Vec<String> {
        let mut hidden = Vec::new();
        for (action, policies) in &self.tables.policies {
            if !reads(action) {
                continue;
            }
            for policy in policies {
                if policy.hidden_from.contains(&ctx.principal().role)
                    && policy_applies(policy, ctx).await
                {
                    hidden.extend(policy.fields.iter().cloned());
                }
            }
        }
        hidden
    }

    /// One read of a file taken away, through its policies: what the export
    /// asks once for the whole file, after masking every page.
    pub async fn record_export(&self, ctx: &Ctx, action: &str, shown: &serde_json::Value) {
        if let Ok(def) = self.get(action) {
            self.through_policies(ctx, def, shown.clone(), true).await;
        }
    }
}
