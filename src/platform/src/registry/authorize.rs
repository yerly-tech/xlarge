use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::{ActionDef, ActionKind, CHANGE_AGAIN, HookDef, Registry, When, product_refusal};

impl Registry {
    /// Whether this context may call this action at all, without calling it.
    ///
    /// `call` asks this first. A door that has to do something expensive before
    /// it can call an action, such as keeping the bytes of an upload, asks it
    /// before doing that, so a refusal costs nothing and leaves nothing behind.
    pub fn authorize(&self, ctx: &Ctx, name: &str) -> Result<&ActionDef> {
        let def = self.get(name)?;

        // What the tenant may use at all, before what this person may do with
        // it. No row means denied, so a module that ships in the binary is not
        // a module every customer suddenly has.
        if !ctx.may_use(def.name) {
            tracing::warn!(
                action = def.name,
                tenant = ctx.tenant().as_str(),
                "refused: the tenant does not have this module"
            );
            let module = crate::entitlement::module_of(def.name);
            // The workspace has it and this person was narrowed away from it
            // (spec 037): said as such, so nobody hunts for a missing grant.
            let code = if ctx.workspace_has(module) {
                "entitlement.not_for_this_person"
            } else {
                "entitlement.not_enabled"
            };
            return Err(AppError::forbidden(code)
                .with("action", def.name)
                .with("module", module));
        }

        // A module the trial left behind (spec 145): every write is refused,
        // whoever asks and however they arrive, and a read is not. Checked
        // before the early returns, so a public write and a script's write
        // are the same refusal.
        let module = crate::entitlement::module_of(def.name);
        if def.kind == ActionKind::Write && !self.tables.heard.contains(def.name) {
            ctx.refuse_read_only(module, def.name)?;
        }

        // A read opened to anybody (spec 032) answers anybody who is not a
        // script, the stranger with no session among them. A script is not a
        // stranger: its grant is checked below, so a public permission does
        // not skip it. A stranger is answered nothing else, and told what a
        // stranger is always told.
        // An agent under lendings is the exception for a write (spec 211): a
        // write it was not lent is refused it below, whoever else may make it.
        let unlent_write = def.kind == ActionKind::Write
            && !ctx.principal().lendings.is_empty()
            && self.lending_for(ctx, def.name).is_none();
        if crate::permission::is_public(def.permission)
            && ctx.principal().script_grants.is_none()
            && !unlent_write
        {
            return Ok(def);
        }
        if ctx.principal().is_stranger() {
            return Err(AppError::unauthorized("identity.no_session"));
        }

        // A guest's pass calls `.guest` actions and nothing else, and a
        // `.guest` action answers nobody but a pass, an owner included.
        let for_a_guest = crate::permission::is_for_a_guest(def.permission);
        if ctx.principal().guest.is_some() {
            if for_a_guest {
                return Ok(def);
            }
            tracing::warn!(
                action = def.name,
                "refused: a guest's pass asked outside what a guest may do"
            );
            return Err(AppError::forbidden("guest.not_allowed").with("action", def.name));
        }
        if for_a_guest {
            return Err(AppError::forbidden("guest.only_for_a_guest").with("action", def.name));
        }

        // A customer following a portal link reads what the portal offers and
        // nothing else, and the portal is nobody else's door: an action whose
        // permission is `<module>.portal` is for a portal session only, and a
        // portal session may call nothing else. Both ways closed, so a new
        // action is shut to a customer until somebody decides otherwise.
        let for_the_portal = def.permission.ends_with(".portal");
        if ctx.principal().portal.is_some() {
            if crate::permission::allows_for(ctx.principal(), def.permission) {
                return Ok(def);
            }
            tracing::warn!(
                action = def.name,
                "refused: a portal session asked outside the portal"
            );
            return Err(AppError::forbidden("portal.not_allowed").with("action", def.name));
        }
        if for_the_portal {
            return Err(AppError::forbidden("portal.only_for_a_customer").with("action", def.name));
        }

        // An agent holding a person's lending calls what the lent set names
        // and nothing else (ADR 0013), refused with a code of its own so that
        // "this agent was not lent that" never reads as "that person may not".
        // A connector holds several (spec 211): one of them must name it.
        // The role check below still runs, so a lending never widens a role.
        let lendings = &ctx.principal().lendings;
        if !lendings.is_empty() && self.lending_for(ctx, def.name).is_none() {
            tracing::warn!(
                action = def.name,
                rights = lendings
                    .iter()
                    .map(|lent| lent.rights.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                "refused: an agent asked outside what it was lent"
            );
            return Err(AppError::forbidden("agent.not_lent").with("action", def.name));
        }

        // A script calls only the actions granted to that version (spec 135).
        // The grant is the permission: the owner's role is never used.
        // An action not marked script-safe is refused here, even when a row
        // still names it. A confirm is the exception: the call below answers
        // `scripts.needs_the_person`, which is the refusal a confirm is.
        if let Some(grants) = &ctx.principal().script_grants {
            let granted = grants.iter().any(|action| action == def.name);
            if !granted || (!def.script_safe && !def.confirm) {
                tracing::warn!(
                    action = def.name,
                    script = ctx.principal().user.as_str(),
                    "refused: a script asked for something it is never granted, or outside its grants"
                );
                return Err(AppError::forbidden("scripts.not_granted").with("action", def.name));
            }
            return Ok(def);
        }

        // One check, for every way in. A handler cannot opt out of this because
        // there is no other path to a handler.
        // A person can also stop their own request. prepare_decision
        // checks ownership before hooks run, and the event checks it again.
        let personal = def.name == super::DECIDE && ctx.principal().is_person();
        if !personal && !crate::permission::allows_for(ctx.principal(), def.permission) {
            tracing::warn!(
                action = def.name,
                role = ctx.role().as_str(),
                actor = ctx.principal().user,
                "refused"
            );
            return Err(AppError::forbidden("action.not_allowed")
                .with("action", def.name)
                .with("permission", def.permission));
        }

        // The product's own gate over what it mounted (spec 166): a console's
        // `books.see` sits beside the role table, never inside it. Asked after
        // the role check, so a person the role already refuses stays refused
        // in the role's words.
        if let Some(permission) = product_refusal(ctx, def.name) {
            tracing::warn!(
                action = def.name,
                role = ctx.role().as_str(),
                actor = ctx.principal().user,
                permission,
                "refused by the product's gate"
            );
            return Err(AppError::forbidden("product.not_allowed")
                .with("action", def.name)
                .with("permission", permission));
        }

        // The owner looking without changing (spec 131): every write is
        // refused on that session, but the one that switches back, so a look
        // at the team's work changes nothing by a slip.
        if ctx.principal().view_only && def.kind == ActionKind::Write && def.name != CHANGE_AGAIN {
            return Err(AppError::forbidden("identity.view_only").with("action", def.name));
        }
        // A person's report drawn on a schedule (spec 133) reads, as the
        // screen it draws does, and writes nothing in their name.
        if ctx.principal().is_scheduled() && def.kind == ActionKind::Write {
            return Err(AppError::forbidden("identity.scheduled_reads").with("action", def.name));
        }

        Ok(def)
    }

    /// Whether a hook runs in this workspace at all.
    ///
    /// A hook belongs to a module, and a workspace runs the modules it was
    /// granted. Nothing bridged the two: hooks are registered by the build and
    /// entitlements live per tenant, so a workspace that bought `products` and
    /// not `stock` still had `stock`'s hook running inside every product call —
    /// reading and writing their database, able to refuse their edit, and
    /// naming a module they had never bought in the refusal. There was no way
    /// to switch it off short of a different binary.
    ///
    /// The same check the action itself went through, applied to the module
    /// that is reaching into it.
    pub(super) fn may_run(&self, ctx: &Ctx, hook: &HookDef) -> bool {
        if ctx.may_use(hook.name) {
            // An after-hook writes in its own module and cannot refuse. While
            // that module is read-only it leaves it as it was, as it would in
            // a workspace without the module: an order is confirmed though
            // nothing is held for it. A before-hook decides rather than
            // writes, so it still answers.
            let module = crate::entitlement::module_of(hook.name);
            if hook.when == When::After && ctx.is_read_only(module) {
                tracing::warn!(
                    hook = hook.name,
                    tenant = ctx.tenant().as_str(),
                    "a hook of a read-only module did not run"
                );
                return false;
            }
            return true;
        }
        tracing::debug!(
            hook = hook.name,
            tenant = ctx.tenant().as_str(),
            "a hook of a module this workspace does not have did not run"
        );
        false
    }
    /// The writes of this build the owner may put behind a second person's
    /// yes (spec 134), each with its module.
    pub fn gateable_writes(&self) -> Vec<(&'static str, &'static str)> {
        self.iter()
            .filter(|def| def.kind == ActionKind::Write)
            .filter(|def| crate::approval::may_be_gated(def.name, def.permission))
            .map(|def| (crate::entitlement::module_of(def.name), def.name))
            .collect()
    }
}
