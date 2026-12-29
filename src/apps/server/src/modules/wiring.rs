//! The registry of every action in this build, and the effects and subscribers
//! that run beside it.

/// The part of `modules_in_this_build!` that registers actions, effects and
/// subscribers.
macro_rules! wiring_in_this_build {
    ($($module:ident),* $(,)?) => {
        /// Every action in this build, keyed by name.
        pub fn registry() -> Result<Registry> {
            registry_with_scripts(xlarge_scripts::offered())
        }

        // Use one decision for both the actions and the screens that query them.
        pub(crate) fn registry_with_scripts(scripts: bool) -> Result<Registry> {
            #[cfg(test)]
            REGISTRIES_BUILT.with(|built| built.set(built.get() + 1));
            install();
            // Sales asks for a unit cost through its own port. Stock answers
            // with the moving average it already keeps (ADR 0050). Named in
            // `cost_port`, so this file still names each module once.
            crate::cost_port::wire();
            // A deal's meetings are asked through CRM's port. Meetings answers
            // (spec 196, ADR 0050). Named in `meetings_port`, so this file
            // still names each module once.
            crate::meetings_port::wire();
            // An invoice asks what was bought. Purchase answers from its
            // receipts (spec 178, ADR 0050). Named in `purchase_port`, so
            // this file still names each module once.
            crate::purchase_port::wire();
            // A company is given the partner that is that company. Invoice
            // writes it (spec 189, ADR 0050). Named in `company_partner_port`,
            // so this file still names each module once.
            crate::company_partner_port::wire();
            // Incoming mail asks this host to open a lead or a ticket (ADR
            // 0050). Named in `incoming_port`, so this file still names each
            // module once.
            crate::incoming_port::wire();
            // An automation rule sends an SMS through the communication
            // module's gateway (spec 195, ADR 0050). Named in `sms_port`.
            crate::sms_port::wire();
            // A granted install request turns the module on here, where the
            // tables are sown (ADR 0050). Named in `install_port`.
            crate::install_port::wire();
            // A draft order asks what its delivery line should cost. Stock
            // answers with the carrier's rule (spec 178, A35, ADR 0050).
            // Named in `delivery_port`, so this file still names each module once.
            crate::delivery_port::wire();
            // An order asks how much of a line has been delivered. The host
            // answers from the delivery notes (spec 191, ADR 0050). Named in
            // `delivered_port`, so this file still names each module once.
            crate::delivered_port::wire();
            // Accrued orders ask for delivery, invoice, return and credit-note
            // quantities at a cutoff (spec 203). Named in `accrued_port`.
            crate::accrued_port::wire();
            // A prepayment asks the payment engine to take it (spec 191, ADR
            // 0050). Named in `prepay_port`, so this file still names each
            // module once.
            crate::prepay_port::wire();
            // An invoice asks for the one euro account, and for the company
            // account it is issued with, through its own ports. Bank answers
            // with that IBAN, or with nothing when there is not exactly one
            // (ADR 0050). Named in `euro_port`, so this
            // file still names each module once.
            crate::euro_port::wire();
            // A make-to-order request stays in stock. Purchase and
            // manufacturing take it through the port stock owns (ADR 0050).
            // Named in `fulfil_port`, so this file still names each module once.
            crate::fulfil_port::wire();
            // The figures mail asks this host what a person may see (ADR 0050).
            // Named in `digest_port`, so this file still names each module once.
            crate::digest_port::wire();
            // A workspace's checkout talks to iyzico through the port the
            // payment module owns (ADR 0050). Named in `pay_port`, so this
            // file still names each module once. The door reads the process
            // egress when a checkout runs, not while the registry is built.
            crate::pay_port::wire();
            // The translation platform: Weblate when the operator set it up
            // (spec 210, step 9), and nothing otherwise, which is what a
            // server without one answered before.
            xlarge_platform::weblate::wire_from_env();
            // The till asks for a pay link through the port it owns. Payment
            // answers with its own link (spec 178, ADR 0050). Named in
            // `pos_pay_port`, so this file still names each module once.
            crate::pos_pay_port::wire();
            // A website lead is offered to a reseller. Dealers reads the lead
            // through the port it owns; CRM answers (spec 178, ADR 0050).
            // Named in `lead_port`, so this file still names each module once.
            crate::lead_port::wire();
            // CRM asks for the partners that share a lead's details. Partners
            // answers from its own table (spec 196, ADR 0050).
            crate::partner_duplicates_port::wire();
            // A member's public profile reads gamification points through the
            // port website owns (spec 178, ADR 0050). Named in
            // `standing_port`, so this file still names each module once.
            crate::standing_port::wire();
            // A shop code is a loyalty code. Website asks through the port it
            // owns; loyalty answers (spec 178, ADR 0050). Named in
            // `coupon_port`, so this file still names each module once.
            crate::coupon_port::wire();
            // A dashboard tile asks for an account figure through the port
            // the platform owns. Accounting answers from the trial balance
            // (spec 178, ADR 0050). Named in `figures_port`, so this file
            // still names each module once.
            crate::figures_port::wire();
            // The door tells the browser how many places each currency has.
            // Currency answers by name (ADR 0050). Named in `places_port`, so
            // this file still names each module once.
            crate::places_port::wire();
            xlarge_module_employees::published::wire();
            // A mail is written from a ready text through the port the
            // platform owns. Content templates answers, filling its subject
            // and body from the record (spec 178, ADR 0050). Named in
            // `mail_port`, so this file still names each module once.
            crate::mail_port::wire();
            // A session's quiz is read from the published course. Trainings
            // answers, without the correct index and without writing an
            // attempt (spec 190, ADR 0050). Named in `quiz_port`, so this
            // file still names each module once.
            crate::quiz_port::wire();
            // The instrument door's readings port, the report port (a
            // report's number and printed marks) and the lookups by name
            // (the portal's samples and reports, sales' test panels,
            // trainings' methods, content templates' sample words) are the
            // platform's (spec 207 steps 1.1, 1.4, 1.6). No module of this
            // build answers them: the laboratory that did is a vertical's,
            // and a build that carries it wires its answers itself.
            xlarge_platform::po::install(word_bundles);
            let mut registry = crate::budgets::registry();
            // The platform's own actions first: who is here, and who may be.
            // They are declared exactly like a module's, so nothing downstream
            // treats them differently.
            registry.add(xlarge_platform::actions::definitions())?;
            registry.add(xlarge_platform::po::definitions())?;
            registry.about(xlarge_platform::actions::SUBJECTS)?;
            // Who is told what, at which address (spec 023).
            registry.add(xlarge_platform::webhooks::definitions())?;
            registry.add(xlarge_platform::apikeys::definitions())?;
            // A short link and how often it was opened (spec 178). The count
            // is a number. Nothing of who opened it is kept.
            registry.add(xlarge_platform::links::definitions())?;
            // A rating of a record (spec 178): a link in a mail, one score, a report.
            registry.add(xlarge_platform::rating::definitions())?;
            // An activity on a record, and a person's own to-do (spec 178).
            registry.add(xlarge_platform::activities::definitions())?;
            registry.about(xlarge_platform::activities::SUBJECTS)?;
            // A member asks a manager to turn a module on (spec 178).
            registry.add(xlarge_platform::install::definitions())?;
            // A workspace's PEM signing certificates (spec 178). The private
            // key is sealed; PKCS#12 is not read.
            registry.add(xlarge_platform::certificate::definitions())?;
            // A rule that runs an action when something happens (spec 178).
            registry.add(xlarge_platform::automation::definitions())?;
            // Who is here (spec 178). Nothing is written down.
            registry.add(xlarge_platform::presence::definitions())?;
            // Goals, challenges, badges and a leaderboard (spec 178).
            registry.add(xlarge_platform::gamification::definitions())?;
            // Which model the workspace's agent talks to (spec 033).
            registry.add(xlarge_platform::agents::definitions())?;
            // Which provider the workspace's people sign in with (spec 074).
            registry.add(xlarge_platform::sso::definitions())?;
            // A report somebody asks for, and how a leader answers (spec 038).
            registry.add(xlarge_platform::report_requests::definitions())?;
            registry.about(xlarge_platform::report_requests::SUBJECTS)?;
            // A report sent on a schedule, with its data (spec 133).
            registry.add(xlarge_platform::report_schedules::definitions())?;
            registry.add(xlarge_door::schedules::definitions())?;
            // A structured question drawn by the product (spec 148, part D):
            // the server builds the query from this build's reportable sources.
            registry.add(xlarge_platform::report_run::definitions(
                xlarge_platform::report_run::Build {
                    catalog: crate::modules::reportable,
                },
            ))?;
            // The nearest records by what they say they are (spec 148, part
            // E): each module that declares a `[[similar]]` adds the tool
            // from its own actions; this says where the declarations are.
            xlarge_platform::similar::know(xlarge_platform::similar::Build {
                catalog: crate::modules::similar,
            });
            // A quote's and an invoice's own words, by language (spec 133).
            registry.add(xlarge_platform::document_words::definitions())?;
            // The mail a workspace sends, through one outbox (spec 076).
            registry.add(xlarge_platform::outgoing::definitions())?;
            registry.declare_write_companies(xlarge_platform::outgoing::WRITE_COMPANIES)?;
            registry.about(xlarge_platform::outgoing::SUBJECTS)?;
            // Its own mail server, entered by the owner (spec 076).
            registry.add(xlarge_platform::mail_server::definitions())?;
            // A mailbox the workspace reads, and the aliases a message is
            // filed by (spec 178).
            registry.add(xlarge_platform::incoming::definitions())?;
            // A webhook letter: an alias opens a record, a signed token files
            // a reply (spec 195). The same host wires the document keeper.
            registry.add(xlarge_platform::inbound::definitions())?;
            // A mailing list whose members each receive every post (spec 178).
            registry.add(xlarge_platform::mail_group::definitions())?;
            // A mail written from one of the workspace's ready texts (spec
            // 178). Named in `mail_port`, so this file still names each module
            // once.
            registry.add(xlarge_platform::mail_templates::definitions())?;
            // A rule that archives or deletes old rows, and its dry run (spec 178).
            registry.add(xlarge_platform::recycle::definitions())?;
            // A directory people sign in with (spec 178, B53).
            registry.add(xlarge_platform::ldap::definitions())?;
            // Web Push for a person's own browser (spec 178, B47).
            registry.add(xlarge_platform::web_push::definitions())?;
            // What a person lends an agent, and takes back (spec 033).
            registry.add(xlarge_platform::lending::definitions())?;
            // A workspace as a connector for agents outside (spec 036): the
            // owner's switch, a person's consent and their connectors.
            registry.add(xlarge_platform::connector::definitions())?;
            // An agent's proposal of a gated action, and a person's yes or no
            // to it (spec 211 §3).
            registry.add(xlarge_platform::proposal::definitions())?;
            registry.about(xlarge_platform::proposal::SUBJECTS)?;
            // The shell is the server's own: it reads the manifests this build
            // was compiled with, which is something the platform cannot see.
            registry.add(crate::shell::definitions())?;
            // Why a person can or cannot open a module (spec 037), named as
            // the menu names them.
            registry.add(xlarge_door::access::definitions())?;
            // The owner sets the workspace up (spec 081): its modules, its
            // kind and its bundles, from this build's declarations.
            registry.add(crate::workspace::definitions())?;
            registry.about(crate::workspace::SUBJECTS)?;
            // And the owner's own takeout of the whole workspace (spec 082),
            // and a group of workspaces (spec 083).
            registry.add(crate::takeout::definitions())?;
            registry.add(crate::group::definitions())?;
            // YerlyBot's help articles (spec 036), answered only where the
            // server was started with the bubble on.
            registry.add(xlarge_door::helper::definitions())?;
            registry.about(xlarge_door::helper::SUBJECTS)?;
            // The chain read back: the audit log and a record's history, which
            // need to know which module a kind of record belongs to.
            registry.add(crate::chain::definitions())?;
            // People talking (spec 077): a record's conversation is for whoever
            // may read its history, which only this registry can say.
            registry.add(crate::talk::definitions())?;
            registry.add([drain_events()])?;
            // Somebody asks; somebody else decides. The platform's, not a
            // module's: every module that gates anything gates it through the
            // same primitive.
            //
            // The effects are the modules', collected the way hooks and
            // subscribers are. `approval::definitions` wants them for the life
            // of the process because a handler is a function pointer and cannot
            // capture, so they live in a `OnceLock` here rather than being
            // leaked at every call.
            registry.add(xlarge_platform::approval::definitions(effects()))?;
            // Fields of the workspace's own on a kind of record, and the
            // tables of rules that answer them and the tiers (spec 134).
            registry.add(xlarge_platform::fields::definitions(
                xlarge_platform::fields::Build {
                    kinds: crate::modules::own_field_kinds,
                },
            ))?;
            registry.add(xlarge_platform::rules::definitions())?;
            // The stage robot calls through this door even when the owner
            // has not switched scripts on (spec 174).
            let _ = xlarge_scripts::know(xlarge_scripts::Build {
                registry: crate::modules::registry,
                now: crate::budgets::script_clock(),
            });
            if scripts {
                registry.add(xlarge_scripts::definitions(xlarge_scripts::Build {
                    registry: crate::modules::registry,
                    now: crate::budgets::script_clock(),
                }))?;
                registry.about(xlarge_scripts::SUBJECTS)?;
            }
            // And which writes act on many records at once (spec 133).
            registry.acting_on_many(effects());
            // Loading a spreadsheet: the platform's, handed the whole registry
            // to call an owner's action and the forms that take a file.
            registry.add(xlarge_platform::import::definitions(
                xlarge_platform::import::Build {
                    registry: crate::modules::registry,
                    targets: crate::modules::import_targets,
                    words: crate::modules::dictionary,
                },
            ))?;
            // One month of every dated thing (spec 111): the platform's,
            // handed the whole registry to ask each module's entry as the
            // person, and every manifest's entries.
            registry.add(xlarge_platform::calendar::definitions(
                xlarge_platform::calendar::Build {
                    registry: crate::modules::registry,
                    entries: crate::modules::calendar_entries,
                },
            ))?;
            // Erasing a person's data (spec 030): the platform's, handed this
            // build's catalog of who is a person where.
            registry.add(xlarge_platform::erasure::definitions(
                xlarge_platform::erasure::Build {
                    catalog: crate::modules::personal,
                },
            ))?;
            // Accrued orders are composed here: accounting owns the pair, while
            // sales and purchase own their cutoff quantities (spec 203).
            registry.add(crate::accrued::definitions())?;
            $(registry.add($module::actions::definitions())?;)*
            for extra in crate::extras::all() {
                registry.add(extra.actions())?;
            }
            // Grouping a list, and the filters a person saves (spec 178).
            registry.add(xlarge_platform::filters::definitions())?;
            registry.add(xlarge_platform::arrange::definitions())?;
            registry.add(xlarge_platform::dashboards::definitions(
                crate::dashboards::ready(),
            ))?;
            // The customer has paid, whatever the workspace may write now, and a
            // provider that is refused only says so again.
            registry.hears_while_read_only("payment.iyzico_webhook")?;
            // What a model is not offered (spec 148, test 3): each manifest says
            // which of its actions navigate or configure the product rather than
            // answer a question about records. The platform's own manifest names
            // its actions and the door's; every module's names its own.
            // And which of its writes only a person may run, by approval class
            // (spec 211 §3): a name that is no write of that module stops the
            // boot.
            for manifest in std::iter::once(xlarge_platform::manifest()?).chain(manifests()?) {
                registry.declare_not_tools(&manifest.agent.not_a_tool)?;
                registry.gate_actions(&manifest.key, &manifest.gates)?;
                registry.declare_reviews(&manifest.key, &manifest.reviews)?;
                registry.declare_approval_labels(&manifest.key, &manifest.approval_labels)?;
                registry.declare_records(&manifest.key, &manifest.records)?;
                registry.declare_stage(&manifest.key, manifest.stage.map(|stage| stage.as_str()));
                // The tables an automation rule may name (spec 178), once the
                // classes of the actions that change them are in.
                registry.open_to_rules(&manifest.key, &manifest.automation)?;
                // Special categories (spec 211 §6), masked to an outside
                // agent at every level, and what a module masks to one
                // beyond its personal fields.
                registry.declare_special(&manifest.personal);
                registry.mask_outside(&manifest.key, &manifest.agent.masked_outside)?;
            }
            // Where an answer is the build's own text rather than a
            // workspace's records (spec 148, test 3). The model may rightly
            // write a manifest's module, action or field name in its next
            // call; recording those as tool values refused 74 safe asks in
            // the fourth evaluation run. A mixed answer is split: shell.describe
            // still records the workspace's name and person, shell.search its
            // found records, and a partner its own values. `kind` is the
            // build's vocabulary (`customer`, `supplier`), not a record's.
            use xlarge_platform::registry::Answers;
            for action in ["help.home", "help.search", "help.article", "help.ask"] {
                registry.declare_answers(action, Answers::Product)?;
            }
            // The build's catalogs, not this workspace's rows.
            for action in ["fields.kinds", "reports.sendable"] {
                registry.declare_answers(action, Answers::Product)?;
            }
            registry.declare_answers(
                "shell.describe",
                Answers::Mixed(&[
                    "languages", "nav", "palette", "helper", "menuMode", "opened", "stars",
                    "suggested", "tour", "tourDue",
                ]),
            )?;
            registry.declare_answers(
                "shell.search",
                Answers::Mixed(&["screen", "list", "icon"]),
            )?;
            for action in [
                "partners.create",
                "partners.get",
                "partners.list",
                "partners.suppliers",
                "partners.update",
                "partners.archive",
                "partners.restore",
            ] {
                registry.declare_answers(action, Answers::Mixed(&["kind"]))?;
            }
            // What each write is about, for the chain (spec 008), once every
            // action is in: a subject names an action, and one naming nobody's
            // is refused here rather than being a history that stays empty.
            $(registry.about($module::actions::SUBJECTS)?;)*
            registry.declare_write_companies(xlarge_module_payment::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_bank::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_stock::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_pos::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_equipment::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_manufacturing::actions::WRITE_COMPANIES)?;
            registry.declare_write_companies(xlarge_module_loyalty::actions::WRITE_COMPANIES)?;
            for extra in crate::extras::all() {
                registry.about(extra.subjects())?;
            }
            // What some roles do not see of a read (spec 023), as each
            // module's manifest says, once every read is in.
            for manifest in manifests()? {
                for policy in &manifest.read_policies {
                    registry.guard_reads(policy)?;
                }
                // What a person may lend an agent of their rights here
                // (spec 033), once every action it names is in.
                registry.lendable(&manifest.key, &manifest.depends_on, &manifest.lends)?;
            }
            // A policy hides only while its own gate says so (spec 099).
            // Attached after every policy is in, and only for a policy that
            // was declared: a gate on a typo stops the boot.
            for extra in crate::extras::all() {
                for (name, gate) in extra.policy_gates() {
                    registry.when_policy(name, gate)?;
                }
            }
            // And the set a connector is lent unless its person chooses
            // another (spec 036): every read, once every read is in.
            registry.lend_reading()?;
            // And each module's writes, which a connector holds only where
            // its person ticked that module (spec 211, `xl.write.<module>`).
            let modules: Vec<String> = manifests()?.into_iter().map(|manifest| manifest.key).collect();
            registry.lend_writing(modules.iter().map(String::as_str))?;
            // Hooks last, and only once every action in the build is in: a hook
            // names the action it runs around, and a hook on a name nobody
            // registered is refused here rather than being a hook that never
            // runs and never says so.
            $(registry.add_hooks($module::hooks::definitions())?;)*
            // And the vectors that follow a record as it is made or changed
            // (spec 148, part E): the modules that declare a `[[similar]]`.
            // Only those whose write this build carries: the samples' two are
            // a laboratory's, which a vertical's build brings (spec 207 step
            // 2.5).
            let similar: Vec<_> = xlarge_platform::similar::hooks()
                .into_iter()
                .filter(|hook| registry.get(hook.action).is_ok())
                .collect();
            registry.add_hooks(similar)?;
            for extra in crate::extras::all() {
                registry.add_hooks(extra.hooks())?;
            }
            // A spreadsheet is an upload too: where uploads are off, imports
            // are refused before anything is kept (spec 028).
            registry.add_hooks([crate::uploads::import_guard()])?;
            // Which writes the owner may put behind a second person's yes as
            // themselves (spec 134), once every write is in.
            xlarge_platform::tiers::know_writes(registry.gateable_writes());
            // The events this build raises, so a script can subscribe only to
            // one of them. A dotted name that nobody raises is not an event.
            registry.declare_events(xlarge_platform::event::RAISED);
            // The strings this build wrote itself, for the leak guard's mixed
            // answers (spec 148, test 4): a product key may exempt one of
            // these, and nothing else.
            registry.declare_product_text(product_text());
            // The screens a turn may open (spec 150), once every action is in
            // so a query's permission can be read.
            screens::declare(&mut registry, surfaces(), scripts)?;
            // A spoken action needs both its approval class and its screen.
            for manifest in std::iter::once(xlarge_platform::manifest()?).chain(manifests()?) {
                registry.declare_spoken(&manifest)?;
            }
            // Written guides (spec 150, part D), once the screens they name
            // are in. A bad highlight stops the boot.
            let guides = guide_files()?;
            let mut guide_words = Vec::new();
            for guide in &guides {
                guide_words.push(guide.id.clone());
                guide_words.push(guide.title.clone());
                for step in &guide.steps {
                    guide_words.push(step.screen.clone());
                    guide_words.push(step.highlight.clone());
                    guide_words.push(step.sentence.clone());
                }
            }
            registry.declare_product_text(guide_words);
            registry.declare_guides(guides)?;
            Ok(registry)
        }

        /// Every effect in this build, for the life of the process.
        ///
        /// An effect is the work a module wants run inside the transaction that
        /// approves it, so it must outlive any one call — and a registry
        /// handler is a function pointer, which cannot carry one. A module with
        /// no gated action returns an empty list and costs nothing.
        pub fn effects() -> &'static [xlarge_platform::approval::EffectDef] {
            static EFFECTS: std::sync::OnceLock<Vec<xlarge_platform::approval::EffectDef>> =
                std::sync::OnceLock::new();
            EFFECTS.get_or_init(|| {
                let mut all = Vec::new();
                $(all.extend($module::approvals::definitions());)*
                for extra in crate::extras::all() {
                    all.extend(extra.approvals());
                }
                // The platform's one: an approved erasure, built from this
                // build's declarations (spec 030). A catalog that does not
                // hold leaves it out, and an erasure request then cannot be
                // approved; `every_personal_declaration_holds` keeps that from
                // shipping.
                if let Ok(catalog) = personal() {
                    all.push(xlarge_platform::erasure::effect(catalog));
                }
                // The changes to people an owner may put behind a second
                // person's yes (spec 037).
                all.extend(xlarge_platform::actions::sensitive_effects());
                all
            })
        }

        /// Everything in this build that is listening for something.
        ///
        /// A flat list rather than a map: the outbox is drained by walking the
        /// waiting events, and an event with nobody listening has to be dealt
        /// with too, so the drain asks the list rather than the list telling it
        /// what may be published.
        pub fn subscribers() -> Vec<xlarge_platform::event::SubscriberDef> {
            let mut all = xlarge_platform::erasure::subscribers();
            if xlarge_scripts::offered() {
                all.push(xlarge_scripts::subscriber());
            }
            $(all.extend($module::events::definitions());)*
            for extra in crate::extras::all() {
                all.extend(extra.events());
            }
            all
        }

        /// Hand every waiting event to whoever subscribed, once.
        ///
        /// An action rather than a loop of its own, because a job in this
        /// product is an action on a schedule and there is no second way to run
        /// work: whatever drains the outbox is entitled, permission-checked and
        /// audited exactly like a button press.
        pub fn drain_events() -> xlarge_platform::registry::ActionDef {
            xlarge_platform::registry::ActionDef {
                name: "events.drain",
                permission: "platform.admin",
                kind: xlarge_platform::registry::ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "Hand every waiting event to whoever subscribed",
                personal: &[],
                handler: |ctx, _| {
                    Box::pin(async move {
                        let subscribers = subscribers();
                        // The runner names itself, so two drains running at
                        // once take disjoint sets of events rather than the
                        // same ones twice. This is a registered action, so the
                        // second drain needs no second server.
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
                            // What this pass is leaving behind for good.
                            // Without it a workspace whose events had all been
                            // abandoned reported zeros, which is what an empty
                            // outbox reports.
                            "abandoned": pass.abandoned,
                        });
                        // Nothing was claimed, so nothing was written. Every
                        // event a pass claims is counted in exactly one of the
                        // three, and the claim is the only statement on the way
                        // in that writes; `abandoned` and `waiting` are counted
                        // by reading. This runs every fifteen seconds in every
                        // served workspace, so an empty outbox drained all year
                        // used to be five and a half thousand chain entries a
                        // day saying the machine had looked.
                        if pass.delivered == 0 && pass.unheard == 0 && pass.failed == 0 {
                            return Ok(xlarge_platform::registry::unchanged(answer));
                        }
                        Ok(answer)
                    })
                },
            }
        }
    };
}
pub(super) use wiring_in_this_build;
