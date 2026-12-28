use std::collections::BTreeSet;

use crate::error::{AppError, Result};

use super::{
    ActionDef, ActionKind, Answers, Gate, HookDef, Registry, ScreenFact, SubjectDef, When,
};

impl Registry {
    /// Another deadline for read actions, for a test: a short one to see a
    /// read cut off, `db::TEST_BUDGET` so a busy machine cuts none.
    #[must_use]
    pub fn with_read_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.tables_mut().read_deadline = Some(deadline);
        self
    }

    /// How long a read through this registry may run: `production`, unless a
    /// test gave the registry a deadline of its own.
    pub fn read_budget(&self, production: std::time::Duration) -> std::time::Duration {
        self.tables.read_deadline.unwrap_or(production)
    }

    /// Mark the writes that act on many records at once (spec 133): every
    /// action an approval's work names under `approval::BULK`. Where the
    /// owner gave that subject a tier, such a write of as many records as
    /// the tier starts at waits for a second person's yes, and the work
    /// declared runs in the approving transaction.
    pub fn acting_on_many(&mut self, effects: &[crate::approval::EffectDef]) {
        self.tables_mut().many.extend(
            effects
                .iter()
                .filter(|effect| effect.subject == crate::approval::BULK)
                .map(|effect| effect.action),
        );
    }

    /// Whether a write acts on many records at once.
    pub fn acts_on_many(&self, action: &str) -> bool {
        self.tables.many.contains(action)
    }

    /// A write that says what already happened outside, such as a provider's
    /// signed notice that a customer paid: it is taken in while its own module
    /// is read-only, because refusing it does not undo it. Any other read-only
    /// module stays closed to it, as to every call.
    pub fn hears_while_read_only(&mut self, action: &'static str) -> Result<()> {
        self.get(action)?;
        self.tables_mut().heard.insert(action);
        Ok(())
    }

    /// Name the events this build raises.
    pub fn declare_events(&mut self, names: &[&'static str]) {
        self.tables_mut().events.extend(names.iter().copied());
    }

    /// Name a module's stage, as its manifest says. Absent is stable, and
    /// nothing is stored for it: the API document says a module not listed is
    /// stable, so removing the line from `module.toml` removes it from the
    /// document too.
    pub fn declare_stage(&mut self, module: &str, stage: Option<&str>) {
        if let Some(stage) = stage {
            self.tables_mut()
                .stages
                .insert(module.to_string(), stage.to_string());
        }
    }

    /// Name a permission this build offers beyond its actions' own: the gate a
    /// product puts over a mounted set (spec 166). `identity.give` reads this
    /// list too, so the owner may hand it to one Manager by that exact string.
    pub fn declare_permission(&mut self, permission: &'static str) {
        self.tables_mut().declared.insert(permission);
    }

    /// Say where an action's answer comes from (spec 148, test 3). An action
    /// this build does not have stops the boot: a declaration on a typo would
    /// otherwise exempt nothing and say nothing.
    pub fn declare_answers(&mut self, action: &'static str, answers: Answers) -> Result<()> {
        self.get(action)?;
        self.tables_mut().answers.insert(action, answers);
        Ok(())
    }

    /// Name the strings this build wrote itself: module and screen names, the
    /// words in its manifests, the enum choices its screens offer and its
    /// dictionary keys. A mixed answer's product key may exempt only these.
    pub fn declare_product_text<I, S>(&mut self, texts: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tables_mut().product_text.extend(
            texts
                .into_iter()
                .map(Into::into)
                .filter(|text: &String| !text.is_empty()),
        );
    }

    /// The build's own strings, for [`Answers::split`].
    pub fn product_text(&self) -> &BTreeSet<String> {
        &self.tables.product_text
    }

    /// Name the actions an agent's tool list leaves out (spec 148, test 3).
    /// A name this build does not have stops the boot, so a manifest cannot
    /// quietly stop filtering the day an action is renamed.
    pub fn declare_not_tools(&mut self, actions: &[String]) -> Result<()> {
        for action in actions {
            self.get(action)?;
            self.tables_mut().not_tools.insert(action.clone());
        }
        Ok(())
    }

    /// Remember the fields a module's `[[personal]]` entries mark special
    /// (spec 211 §6). The manifest's reader already refused a category this
    /// build does not know.
    pub fn declare_special(&mut self, personal: &[crate::manifest::PersonalDecl]) {
        for decl in personal {
            if let Some(category) = decl.special() {
                self.tables_mut()
                    .special
                    .extend(decl.fields.iter().map(|field| (field.clone(), category)));
            }
        }
    }

    /// Every field marked special in this build, with its category.
    pub fn special_fields(&self) -> &[(String, crate::special::Special)] {
        &self.tables.special
    }

    /// Name, by action, the fields of its answer an outside agent sees as a
    /// mark at the masked level (spec 211 §6), as a module's
    /// `[agent.masked_outside]` says. Every action must be one this build
    /// registered, of that module; anything else stops the boot, so a renamed
    /// action cannot quietly stop masking a salary.
    pub fn mask_outside(
        &mut self,
        module: &str,
        masked: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        for (name, fields) in masked {
            let def = self.get(name).map_err(|_| {
                AppError::internal("registry.masked_on_no_action")
                    .with("module", module)
                    .with("action", name.as_str())
            })?;
            let action = def.name;
            if module != "platform" && crate::entitlement::module_of(action) != module {
                return Err(AppError::internal("registry.masked_of_another_module")
                    .with("module", module)
                    .with("action", action));
            }
            self.tables_mut()
                .masked_outside
                .entry(action)
                .or_default()
                .extend(fields.iter().cloned());
        }
        Ok(())
    }

    /// The fields of this action's answer an outside agent sees as a mark at
    /// the masked level, beyond its personal and guarded ones.
    pub fn masked_outside(&self, action: &str) -> &[String] {
        self.tables
            .masked_outside
            .get(action)
            .map_or(&[], Vec::as_slice)
    }

    /// A description can only point to a read, never another write.
    pub fn declare_approval_labels(
        &mut self,
        module: &str,
        labels: &[crate::manifest::ApprovalLabel],
    ) -> Result<()> {
        for label in labels {
            let read = self.get(&label.reads)?;
            if read.kind != ActionKind::Read || read.name.starts_with("approvals.") {
                return Err(AppError::internal("registry.bad_review").with("action", read.name));
            }
            for action in &label.actions {
                let write = self.get(action)?;
                let name = write.name;
                if write.kind != ActionKind::Write
                    || crate::entitlement::module_of(name) != module
                    || self.tables.approval_labels.contains_key(name)
                {
                    return Err(AppError::internal("registry.bad_review").with("action", name));
                }
                self.tables_mut()
                    .approval_labels
                    .insert(name, label.clone());
            }
        }
        Ok(())
    }

    pub(crate) fn approval_label(&self, action: &str) -> Option<&crate::manifest::ApprovalLabel> {
        self.tables.approval_labels.get(action)
    }

    /// Name the read behind the card of a module's prepared write (ADR 0033),
    /// as its `[[reviews]]` entries say: one per write, both of that module.
    /// Anything else stops the boot, so a renamed read cannot quietly leave a
    /// card with a raw id.
    pub fn declare_reviews(
        &mut self,
        module: &str,
        reviews: &[crate::manifest::ReviewDecl],
    ) -> Result<()> {
        for review in reviews {
            let refused = || {
                AppError::internal("registry.bad_review")
                    .with("module", module)
                    .with("action", review.action.as_str())
            };
            let write = self.get(&review.action)?;
            let read = self.get(&review.reads)?;
            let action = write.name;
            let ours = |name: &str| crate::entitlement::module_of(name) == module;
            if write.kind != ActionKind::Write
                || read.kind != ActionKind::Read
                || !ours(action)
                || !ours(read.name)
                || self.review_of(action).is_some()
            {
                return Err(refused());
            }
            self.tables_mut().reviews.insert(action, review.clone());
        }
        Ok(())
    }

    /// Name the fields of a module's writes that hold a record where no form
    /// says so, as its `[records]` table does (ADR 0033). A name that is not
    /// one of the module's writes stops the boot, so a renamed action cannot
    /// quietly leave its card with a raw id.
    pub fn declare_records(
        &mut self,
        module: &str,
        records: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        for (action, fields) in records {
            let write = self.get(action)?;
            let (name, kind) = (write.name, write.kind);
            if kind != ActionKind::Write
                || super::spoken::owner(name) != module
                || fields.is_empty()
            {
                return Err(AppError::internal("registry.bad_records")
                    .with("module", module)
                    .with("action", action.as_str()));
            }
            for field in fields {
                self.tables_mut().records.insert((name, field.clone()));
            }
        }
        Ok(())
    }

    /// What the card of this write shows beside its input, when its module
    /// said.
    pub fn review_of(&self, action: &str) -> Option<&crate::manifest::ReviewDecl> {
        self.tables.reviews.get(action)
    }

    /// Put a module's writes in their approval classes (spec 211 §3), as its
    /// `[gates]` table says. Every name must be a write this build registered,
    /// of this module (the platform's manifest names the platform's own), not
    /// marked script-safe, and in one class only. Anything else stops the
    /// boot: a gate on a typo would ungate the action it meant and never say so.
    pub fn gate_actions(&mut self, module: &str, decl: &crate::manifest::GatesDecl) -> Result<()> {
        for (gate, names) in [
            (Gate::Money, &decl.money),
            (Gate::Legal, &decl.legal),
            (Gate::Outgoing, &decl.outgoing),
        ] {
            for name in names {
                let def = self.get(name).map_err(|_| {
                    AppError::internal("registry.gate_on_no_action")
                        .with("module", module)
                        .with("action", name.as_str())
                })?;
                let action = def.name;
                let refused =
                    if module != "platform" && crate::entitlement::module_of(action) != module {
                        Some("registry.gate_of_another_module")
                    } else if def.kind != ActionKind::Write {
                        Some("registry.gate_on_a_read")
                    } else if def.script_safe {
                        Some("registry.gated_script_safe")
                    } else {
                        None
                    };
                if let Some(code) = refused {
                    return Err(AppError::internal(code)
                        .with("module", module)
                        .with("action", action));
                }
                if self.tables_mut().gates.insert(action, gate).is_some() {
                    return Err(AppError::internal("registry.gated_twice")
                        .with("module", module)
                        .with("action", action));
                }
            }
        }
        Ok(())
    }

    /// The approval class a manifest gave this action (spec 211 §3).
    pub fn gate(&self, action: &str) -> Gate {
        self.tables.gates.get(action).copied().unwrap_or_default()
    }

    /// Open a module's tables to automation rules (spec 178), as its
    /// `[[automation]]` entries say, once its actions and their classes are in.
    pub fn open_to_rules(
        &mut self,
        module: &str,
        decls: &[crate::manifest::AutomationDecl],
    ) -> Result<()> {
        for decl in decls {
            let table = crate::automation::OpenTable::read(self, module, decl)?;
            if self
                .tables_mut()
                .rule_tables
                .insert(decl.table.clone(), table)
                .is_some()
            {
                return Err(AppError::internal("registry.bad_rule_table")
                    .with("module", module)
                    .with("table", decl.table.as_str())
                    .with("because", "it is opened twice"));
            }
        }
        Ok(())
    }

    /// A table a rule may name, or none.
    pub fn rule_table(&self, table: &str) -> Option<&crate::automation::OpenTable> {
        self.tables.rule_tables.get(table)
    }

    /// Every table a rule may name.
    pub fn rule_tables(&self) -> impl Iterator<Item = (&str, &crate::automation::OpenTable)> {
        self.tables
            .rule_tables
            .iter()
            .map(|(name, table)| (name.as_str(), table))
    }

    /// Whether only a person may run this action: it is in an approval class,
    /// or it asks to be confirmed (spec 211 §3: `confirm` actions are gated
    /// too).
    pub fn is_gated(&self, def: &ActionDef) -> bool {
        def.confirm || self.gate(def.name) != Gate::None
    }

    /// Whether this action answers a question about records, and so belongs in
    /// the model's tool list. Navigation and catalogs say no, in their
    /// manifest (spec 148, test 3).
    pub fn answers_records(&self, action: &str) -> bool {
        !self.tables.not_tools.contains(action)
    }

    /// Remember the screens this build draws (spec 150). A surface id named
    /// twice stops the boot: two files for one screen would open whichever
    /// was registered last and never say so.
    pub fn declare_screens(&mut self, screens: Vec<ScreenFact>) -> Result<()> {
        for screen in screens {
            if self.tables.screens.contains_key(&screen.id) {
                return Err(AppError::internal("surface.invalid").with("surface", &screen.id));
            }
            self.tables_mut().screens.insert(screen.id.clone(), screen);
        }
        Ok(())
    }

    /// One screen, by its surface id.
    pub fn screen(&self, id: &str) -> Option<&ScreenFact> {
        self.tables.screens.get(id)
    }

    /// Every screen, in surface-id order.
    pub fn screens(&self) -> impl Iterator<Item = &ScreenFact> {
        self.tables.screens.values()
    }

    /// Whether this build says a field of a write holds a record, so that a card
    /// may show it by the record's name (ADR 0033). `path` is the field, or
    /// `rows.field` for a field of each row. The screens' forms decide. Where
    /// none has the field, it is the one the write's subject is in. A field
    /// nobody describes, or two screens describe differently, holds words.
    pub fn holds_record(&self, action: &str, path: &str) -> bool {
        self.field_holds(action, path).is_a_record()
    }

    /// What the build says a field of a write holds: a record, words, or
    /// nothing at all. Its module's own `[records]` first, then the forms.
    pub fn field_holds(&self, action: &str, path: &str) -> super::Holds {
        let at = (action.to_string(), path.to_string());
        if self
            .get(action)
            .is_ok_and(|def| self.tables.records.contains(&(def.name, at.1.clone())))
        {
            return super::Holds::Record;
        }
        let mut said = self
            .screens()
            .filter_map(|screen| screen.review_fields.get(&at))
            .peekable();
        if said.peek().is_some() {
            let mut coded = false;
            return if said.all(|field| {
                coded |= field.coded || field.lookup.is_some();
                field.is_record()
            }) {
                if coded {
                    super::Holds::Coded
                } else {
                    super::Holds::Record
                }
            } else {
                super::Holds::Words
            };
        }
        match self.subject_of(action) {
            Some(subject) if subject.id == path => super::Holds::Record,
            _ => super::Holds::Unsaid,
        }
    }

    /// Whether the build knows a field of this write by this path: it says
    /// what the field holds, or what a field of each of its rows does.
    pub(crate) fn knows_field(&self, action: &str, path: &str) -> bool {
        self.field_holds(action, path) != super::Holds::Unsaid || self.has_rows(action, path)
    }

    /// Whether the build says what a field of each row under `path` holds.
    pub(crate) fn has_rows(&self, action: &str, path: &str) -> bool {
        let of_a_row = |known: &str| {
            known
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('.'))
        };
        let forms = self
            .screens()
            .flat_map(|screen| screen.review_fields.keys())
            .map(|(of, known)| (of.as_str(), known));
        let own = self.tables.records.iter().map(|(of, known)| (*of, known));
        forms
            .chain(own)
            .any(|(of, known)| of == action && of_a_row(known))
    }

    /// Remember the written guides (spec 150, part D). A screen the build
    /// does not have, a highlight that is not a component on that screen, or
    /// a dialog that is not a dialog form stops the boot. A step's action is
    /// refused earlier, when the file is read.
    pub fn declare_guides(&mut self, guides: Vec<crate::agents::guide::Guide>) -> Result<()> {
        for guide in guides {
            if guide.id.is_empty()
                || guide.steps.is_empty()
                || guide.steps.len() > crate::agents::guide::MOST
                || self.tables.guides.contains_key(&guide.id)
            {
                return Err(AppError::internal("guide.invalid").with("guide", &guide.id));
            }
            for step in &guide.steps {
                let Some(screen) = self.tables.screens.get(&step.screen) else {
                    return Err(AppError::internal("guide.invalid")
                        .with("guide", &guide.id)
                        .with("surface", &step.screen));
                };
                if !screen.components.iter().any(|c| c.id == step.highlight) {
                    return Err(AppError::internal("guide.invalid")
                        .with("guide", &guide.id)
                        .with("highlight", &step.highlight));
                }
                if let Some(dialog) = &step.dialog {
                    let found = screen
                        .components
                        .iter()
                        .any(|c| c.id == *dialog && c.dialog);
                    if !found {
                        return Err(AppError::internal("guide.invalid")
                            .with("guide", &guide.id)
                            .with("dialog", dialog));
                    }
                }
            }
            self.tables_mut().guides.insert(guide.id.clone(), guide);
        }
        Ok(())
    }

    /// One guide, by its id.
    pub fn guide(&self, id: &str) -> Option<&crate::agents::guide::Guide> {
        self.tables.guides.get(id)
    }

    /// Where an action's answer comes from. The workspace's unless declared.
    pub fn answers(&self, action: &str) -> Answers {
        self.tables.answers.get(action).copied().unwrap_or_default()
    }

    /// Whether this build raises `name`.
    pub fn event_declared(&self, name: &str) -> bool {
        self.tables.events.contains(name)
    }

    /// Add a module's actions. Two modules claiming the same name is a bug that
    /// must stop the boot, not something to discover in production.
    pub fn add(&mut self, defs: impl IntoIterator<Item = ActionDef>) -> Result<()> {
        for def in defs {
            // Open to anybody means a read (spec 032). A write a stranger could
            // send would be a write nobody made; such a registry is not built,
            // so the server does not start and every test of it fails.
            if crate::permission::is_public(def.permission) && def.kind != ActionKind::Read {
                return Err(AppError::internal("registry.public_write").with("action", def.name));
            }
            if self
                .tables_mut()
                .actions
                .insert(def.name, def.clone())
                .is_some()
            {
                return Err(
                    AppError::internal("registry.duplicate_action").with("action", def.name)
                );
            }
        }
        Ok(())
    }

    /// Say what each of these writes is about (spec 008). Every name must be a
    /// write in this build, and named once: a subject for an action nobody
    /// registered, or for a read, is an entry that never names its record and
    /// nothing that says so.
    pub fn about(&mut self, subjects: &[SubjectDef]) -> Result<()> {
        for subject in subjects {
            let def = self.get(subject.action)?;
            if def.kind != ActionKind::Write {
                return Err(
                    AppError::internal("registry.subject_of_a_read").with("action", subject.action)
                );
            }
            if self
                .tables_mut()
                .subjects
                .insert(subject.action, *subject)
                .is_some()
            {
                return Err(
                    AppError::internal("registry.duplicate_subject").with("action", subject.action)
                );
            }
        }
        Ok(())
    }
    /// What this write is about, when its module said.
    pub fn subject_of(&self, action: &str) -> Option<&SubjectDef> {
        self.tables.subjects.get(action)
    }

    /// Every write's subject this build knows, by action.
    pub fn subjects(&self) -> impl Iterator<Item = &SubjectDef> {
        self.tables.subjects.values()
    }

    /// Add a module's hooks.
    ///
    /// Two checks, both at boot rather than at the moment somebody clicks
    /// something: a hook name may not be claimed twice, and a hook must name an
    /// action this build actually has. The second is why this is called after
    /// every module's actions are in — a hook on a misspelled action would
    /// otherwise be a hook that never runs and never says so, which is the
    /// failure this whole extension point exists to avoid.
    pub fn add_hooks(&mut self, defs: impl IntoIterator<Item = HookDef>) -> Result<()> {
        for def in defs {
            if !self.tables.actions.contains_key(def.action) {
                return Err(AppError::internal("registry.hook_on_no_such_action")
                    .with("hook", def.name)
                    .with("action", def.action));
            }
            if self
                .tables
                .hooks
                .values()
                .flatten()
                .any(|existing| existing.name == def.name)
            {
                return Err(AppError::internal("registry.duplicate_hook").with("hook", def.name));
            }
            self.tables_mut()
                .hooks
                .entry(def.action)
                .or_default()
                .push(def);
        }
        Ok(())
    }

    /// The hooks that run around one action, at one phase, in order.
    pub fn hooks_for(&self, action: &str, when: When) -> impl Iterator<Item = &HookDef> {
        self.tables
            .hooks
            .get(action)
            .into_iter()
            .flatten()
            .filter(move |hook| hook.when == when)
    }

    /// Every hook in this build, for the checks that read them.
    pub fn hooks(&self) -> impl Iterator<Item = &HookDef> {
        self.tables.hooks.values().flatten()
    }

    pub fn get(&self, name: &str) -> Result<&ActionDef> {
        self.tables
            .actions
            .get(name)
            .ok_or_else(|| AppError::not_found("action.unknown").with("action", name))
    }
    pub fn names(&self) -> impl Iterator<Item = &&'static str> {
        self.tables.actions.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ActionDef> {
        self.tables.actions.values()
    }

    pub fn len(&self) -> usize {
        self.tables.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tables.actions.is_empty()
    }
}
