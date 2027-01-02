//! A product outside this workspace mounts a set of `xlarge-module-*` crates
//! (spec 166, ADR 0048).
//!
//! The server's own `modules_in_this_build!` is xlarge's wiring: it knows
//! xlarge's extras, its dictionary and its faces. A product that depends on a
//! module by git at the same pin needs the same pieces without copying that
//! macro, so the door builds them from a named set. The product adds its own
//! actions on top and never edits a module.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use xlarge_platform::approval::EffectDef;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event::SubscriberDef;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::permission;
use xlarge_platform::registry::{ActionDef, HookDef, Registry, SubjectDef};

use crate::BoxFuture;

/// One module crate as the mount helper needs it: the conventions every
/// module folder already follows (`docs/module-contract.md`), named once here
/// rather than copied by each product.
pub struct Module {
    pub manifest: fn() -> Result<ModuleManifest>,
    pub actions: fn() -> Vec<ActionDef>,
    pub hooks: fn() -> Vec<HookDef>,
    pub events: fn() -> Vec<SubscriberDef>,
    pub approvals: fn() -> Vec<EffectDef>,
    pub subjects: &'static [SubjectDef],
    pub schema: &'static str,
    pub extends: &'static str,
    pub backfill_indexes: &'static str,
    pub surfaces: &'static [(&'static str, &'static str)],
    pub help: &'static [&'static str],
    pub dictionary: fn(&str) -> &'static str,
    pub migrate: for<'a> fn(&'a Handle) -> BoxFuture<'a, Result<bool>>,
    pub extend: for<'a> fn(&'a Handle) -> BoxFuture<'a, Result<bool>>,
    pub seed: for<'a> fn(&'a Handle) -> BoxFuture<'a, Result<Option<usize>>>,
}

/// The named modules a product mounts, with its optional gate and heading.
pub struct Mount {
    modules: Vec<Module>,
    /// Modules this set compiles but does not mount: a dependency the product
    /// names at the pin but shows no screen or action of (spec 166). They keep
    /// the dependency rule honest without putting a sales screen in the books.
    carried: Vec<Module>,
    keys: HashSet<String>,
    // A product can rebuild its registry for each request. Warn once per screen.
    unavailable: Mutex<HashSet<String>>,
    gate: Option<&'static str>,
    group_as: Option<&'static str>,
}

impl std::fmt::Debug for Mount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mount")
            .field("modules", &self.keys)
            .field("carried", &self.carried.len())
            .field("gate", &self.gate)
            .field("group_as", &self.group_as)
            .finish()
    }
}

impl Mount {
    /// A set of modules, refused when it leaves out something one of them
    /// declares in `depends_on`: a module that needs another still says so.
    /// `carried` names a dependency the product compiles but does not mount.
    pub fn new(modules: Vec<Module>, carried: Vec<Module>) -> Result<Self> {
        let mut manifests = Vec::with_capacity(modules.len());
        for module in modules.iter().chain(&carried) {
            manifests.push((module.manifest)()?);
        }
        let keys: HashSet<String> = manifests.iter().map(|m| m.key.clone()).collect();
        for manifest in &manifests {
            for dependency in &manifest.depends_on {
                if !keys.contains(dependency.as_str()) {
                    return Err(AppError::internal("mount.missing_dependency")
                        .with("module", manifest.key.clone())
                        .with("needs", dependency.clone()));
                }
            }
        }
        Ok(Self {
            modules,
            carried,
            keys,
            unavailable: Mutex::default(),
            gate: None,
            group_as: None,
        })
    }

    /// Gate every action and screen of the mounted set on one permission of
    /// the product's own, asked after the normal role check (spec 166).
    pub fn with_gate(mut self, permission: &'static str) -> Self {
        self.gate = Some(permission);
        self
    }

    /// Show every mounted screen under one heading of the product's own. The
    /// module files keep their own vocabulary; this is the overlay the product
    /// declares (spec 166).
    pub fn with_group_as(mut self, group: &'static str) -> Self {
        self.group_as = Some(group);
        self
    }

    pub fn gate(&self) -> Option<&'static str> {
        self.gate
    }

    pub fn modules(&self) -> &[Module] {
        &self.modules
    }

    /// Whether an action belongs to a module in this set.
    pub fn covers_action(&self, action: &str) -> bool {
        action
            .split_once('.')
            .is_some_and(|(module, _)| self.keys.contains(module))
    }

    /// Whether a screen belongs to a module in this set.
    pub fn covers_surface(&self, surface: &str) -> bool {
        surface
            .split_once('.')
            .is_some_and(|(module, _)| self.keys.contains(module))
    }

    /// Whether this person passes the product's gate. No gate is no refusal;
    /// a gate is never asked instead of the role check.
    pub fn permits(&self, ctx: &Ctx) -> bool {
        self.gate
            .is_none_or(|permission| permission::allows_for(ctx.principal(), permission))
    }

    /// Every module in this set, as its manifest, with the product's heading
    /// over the mounted screens.
    pub fn manifests(&self) -> Result<Vec<ModuleManifest>> {
        let mut all = Vec::with_capacity(self.modules.len());
        for module in &self.modules {
            let mut manifest = (module.manifest)()?;
            if let Some(group) = self.group_as {
                for entry in &mut manifest.extends.nav {
                    entry.group = group.to_string();
                }
                manifest.group = group.to_string();
            }
            all.push(manifest);
        }
        Ok(all)
    }

    /// Add this set's actions, subjects, hooks, approvals and `events.drain`
    /// to a product's registry.
    pub fn add_to(&self, registry: &mut Registry) -> Result<()> {
        // Publish the set only after all its screen and action checks pass.
        let mut staged = registry.clone();
        self.register(&mut staged)?;
        *registry = staged;
        Ok(())
    }

    fn register(&self, registry: &mut Registry) -> Result<()> {
        for module in &self.modules {
            registry.add((module.actions)())?;
        }
        for module in &self.modules {
            registry.about(module.subjects)?;
        }
        for module in &self.modules {
            registry.add_hooks((module.hooks)())?;
        }
        registry.add([self.drain_events()])?;
        // The product's gate is a permission of its own, and `identity.give`
        // may hand it to one Manager only if this build declares it.
        if let Some(gate) = self.gate {
            registry.declare_permission(gate);
        }
        // An approval's effects are a function pointer held for the life of
        // the process, so they are added once the product that owns this mount
        // is installed. A registry built before `install` gets the rest.
        if crate::installed() {
            registry.add(xlarge_platform::approval::definitions(effects()))?;
        }
        let manifests = self.manifests()?;
        for manifest in &manifests {
            registry.gate_actions(&manifest.key, &manifest.gates)?;
            registry.declare_reviews(&manifest.key, &manifest.reviews)?;
            registry.declare_approval_labels(&manifest.key, &manifest.approval_labels)?;
            registry.declare_records(&manifest.key, &manifest.records)?;
        }
        // Some queries are supplied by the host. Omit their screens when
        // absent, before checking the promises made by spoken declarations.
        crate::screens::declare_with(
            registry,
            self.surfaces(),
            |screen| {
                let first = self
                    .unavailable
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(screen.to_owned());
                if first {
                    tracing::warn!(
                        module = %xlarge_platform::entitlement::module_of(screen),
                        %screen,
                        "omitting mounted screen because its query action is unavailable"
                    );
                }
                true
            },
            Some(self),
        )?;
        for manifest in &manifests {
            registry.declare_spoken(manifest)?;
        }
        Ok(())
    }

    /// Everything in this set that is listening for something.
    pub fn subscribers(&self) -> Vec<SubscriberDef> {
        let mut all = Vec::new();
        for module in &self.modules {
            all.extend((module.events)());
        }
        all
    }

    /// The action that drains the outbox: the product's job declares it on a
    /// schedule, and the handler walks this set's subscribers.
    pub fn drain_events(&self) -> ActionDef {
        ActionDef {
            name: "events.drain",
            permission: "platform.admin",
            kind: xlarge_platform::registry::ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hand every waiting event to whoever subscribed",
            personal: &[],
            handler: |ctx, _| {
                Box::pin(async move {
                    let subscribers = crate::product()
                        .mount()
                        .map(Mount::subscribers)
                        .unwrap_or_default();
                    let pass = xlarge_platform::event::drain(
                        &ctx,
                        ctx.handle(),
                        &subscribers,
                        &xlarge_platform::jobs::runner_name(),
                    )
                    .await?;
                    let answer = serde_json::json!({
                        "delivered": pass.delivered,
                        "unheard": pass.unheard,
                        "failed": pass.failed,
                        "abandoned": pass.abandoned,
                    });
                    if pass.delivered == 0 && pass.unheard == 0 && pass.failed == 0 {
                        return Ok(xlarge_platform::registry::unchanged(answer));
                    }
                    Ok(answer)
                })
            },
        }
    }

    /// Every schema and extension file this set applies to a workspace.
    ///
    /// A carried dependency is in here too. Accounting's posting run reads
    /// invoice's tables, so those tables have to exist; the product still
    /// mounts no screen of invoice's.
    pub fn schema_texts(&self) -> Vec<&'static str> {
        let mut all = Vec::with_capacity((self.modules.len() + self.carried.len()) * 2);
        for module in self.carried.iter().chain(&self.modules) {
            all.push(module.schema);
            all.push(module.extends);
            if !module.backfill_indexes.is_empty() {
                all.push(module.backfill_indexes);
            }
        }
        all
    }

    /// The platform's rules for the records of this set that wait on an
    /// approval, which each module applies behind its own file.
    pub fn taken_back_rules(&self) -> Result<String> {
        let mut all = String::new();
        for module in self.carried.iter().chain(&self.modules) {
            all.push_str(&(module.manifest)()?.taken_back_rules());
        }
        Ok(all)
    }

    /// Each carried or mounted module's key, build schema version and own
    /// schema file, so boot can leave a newer module's tables alone.
    pub fn module_schemas(&self) -> Result<Vec<(String, u32, &'static str)>> {
        let mut all = Vec::with_capacity(self.modules.len() + self.carried.len());
        for module in self.carried.iter().chain(&self.modules) {
            let manifest = (module.manifest)()?;
            all.push((manifest.key, manifest.schema_version, module.schema));
        }
        Ok(all)
    }

    /// Bring one workspace up to this set: every module's own schema, then
    /// every module's additions to another's table, then every seed and job
    /// of what is mounted.
    ///
    /// A carried dependency is migrated and not sown. Its tables are what a
    /// mounted module reads (the posting run reads invoice). Its jobs and
    /// starting rows stay out, because the product did not mount it.
    pub async fn migrate_all(&self, handle: &Handle) -> Result<usize> {
        let mut applied = 0;
        for module in self.carried.iter().chain(&self.modules) {
            if (module.migrate)(handle).await? {
                applied += 1;
            }
        }
        for module in self.carried.iter().chain(&self.modules) {
            if (module.extend)(handle).await? {
                applied += 1;
            }
        }
        for module in &self.modules {
            (module.seed)(handle).await?;
        }
        Ok(applied)
    }

    /// Make one mounted module usable on one workspace: its tables, its
    /// starting rows once ever, and the work it runs by itself. Answers
    /// whether this set carries the module at all.
    pub async fn enable(&self, handle: &Handle, key: &str) -> Result<bool> {
        let Some(module) = self
            .modules
            .iter()
            .find(|module| (module.manifest)().is_ok_and(|manifest| manifest.key == key))
        else {
            return Ok(false);
        };
        (module.migrate)(handle).await?;
        (module.extend)(handle).await?;
        (module.seed)(handle).await?;
        remember_granted(handle, key).await?;
        Ok(true)
    }

    /// Sow every mounted module's starting rows and declare its jobs again.
    pub async fn seed(&self, handle: &Handle) -> Result<()> {
        for module in &self.modules {
            (module.seed)(handle).await?;
        }
        Ok(())
    }

    /// Every screen in this set.
    pub fn surfaces(&self) -> Vec<(&'static str, &'static str)> {
        let mut all = Vec::new();
        for module in &self.modules {
            all.extend(module.surfaces.iter().copied());
        }
        all
    }

    /// Every help article in this set.
    pub fn help(&self) -> Vec<&'static str> {
        let mut all = Vec::new();
        for module in &self.modules {
            all.extend(module.help.iter().copied());
        }
        all
    }

    /// One language's dictionaries, one text each, for the product to merge.
    pub fn dictionary(&self, language: &str) -> Vec<&'static str> {
        self.modules
            .iter()
            .map(|module| (module.dictionary)(language))
            .collect()
    }
}

/// Every effect the mounted set declares, for the life of the process. An
/// approval's effect is a function pointer and cannot capture, so it is kept
/// here as the server keeps its own.
pub fn effects() -> &'static [EffectDef] {
    static EFFECTS: OnceLock<Vec<EffectDef>> = OnceLock::new();
    EFFECTS.get_or_init(|| {
        let Some(mount) = crate::product().mount() else {
            return Vec::new();
        };
        let mut all = Vec::new();
        for module in mount.modules() {
            all.extend((module.approvals)());
        }
        all
    })
}

/// Leave the mark a boot reads, even when the module sows nothing and runs no
/// job (the server's own `remember_granted`).
async fn remember_granted(handle: &Handle, key: &str) -> Result<()> {
    if xlarge_platform::seed::already(handle, key).await? {
        return Ok(());
    }
    xlarge_platform::seed::once(handle, key, || async { Ok(0) }).await?;
    Ok(())
}

/// The module descriptors of a named set. Use `mount!` rather than this.
#[macro_export]
macro_rules! mounted_modules {
    ($($module:ident),* $(,)?) => {
        vec![$(
            $crate::mount::Module {
                manifest: $module::manifest,
                actions: $module::actions::definitions,
                hooks: $module::hooks::definitions,
                events: $module::events::definitions,
                approvals: $module::approvals::definitions,
                subjects: $module::actions::SUBJECTS,
                schema: $module::SCHEMA,
                extends: $module::EXTENDS,
                // A module can supply a separately versioned index file.
                // The inner import shadows the fallback even for a renamed crate.
                backfill_indexes: {
                    #[allow(dead_code)]
                    const BACKFILL_INDEXES: &str = "";
                    {
                        #[allow(unused_imports)]
                        use $module::*;
                        BACKFILL_INDEXES
                    }
                },
                surfaces: &$module::SURFACES,
                help: &$module::HELP,
                dictionary: $module::dictionary,
                migrate: |handle| Box::pin($module::migrate(handle)),
                extend: |handle| Box::pin($module::extend(handle)),
                seed: |handle| Box::pin($module::seed(handle)),
            }
        ),*]
    };
}

/// A set of module crates as a `Mount`.
///
/// ```ignore
/// let books = xlarge_door::mount![
///     xlarge_module_expense,
///     xlarge_module_partners,
///     xlarge_module_currency,
///     xlarge_module_tax,
/// ]?
/// .with_gate("books.see")
/// .with_group_as("Muhasebe");
/// ```
///
/// A module a set compiles but does not mount goes after a semicolon:
/// `mount![accounting, partners ; invoice, sales]`.
#[macro_export]
macro_rules! mount {
    ($($module:ident),* $(,)?) => {
        $crate::mount::Mount::new(
            $crate::mounted_modules![$($module),*],
            Vec::new(),
        )
    };
    ($($mounted:ident),* $(,)? ; $($carried:ident),* $(,)?) => {
        $crate::mount::Mount::new(
            $crate::mounted_modules![$($mounted),*],
            $crate::mounted_modules![$($carried),*],
        )
    };
}
