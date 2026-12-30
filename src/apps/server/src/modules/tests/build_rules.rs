#![cfg(test)]
//! Rules the build holds together: two lines per module, names, effects, dependencies, extended tables, actions, forms and jobs.

use super::*;

/// Opening a module costs two lines, and this is what keeps it two.
///
/// It was seven: a workspace alias, a server dependency, and five separate
/// functions in this file, each of which a contributor had to find. The
/// contract promised two and nothing enforced it, so the number grew every
/// time somebody added a step. The five functions are now
/// `modules_in_this_build!`, and the alias is gone, because a path
/// dependency inside one repository has no version to unify.
///
/// If a sixth thing ever needs doing per module, it belongs in the macro.
#[test]
fn opening_a_module_costs_two_lines_and_no_more() {
    use std::path::Path;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let whole =
        std::fs::read_to_string(root.join("src/apps/server/src/modules.rs")).expect("this file");
    // Not counting this test's own mention of them, which would make every
    // module look like two.
    let wiring = &whole[..whole.find("#[cfg(test)]").unwrap_or(whole.len())];
    let server = std::fs::read_to_string(root.join("src/apps/server/Cargo.toml"))
        .expect("the server manifest");
    let workspace =
        std::fs::read_to_string(root.join("Cargo.toml")).expect("the workspace manifest");

    // Read from the folders, not from a list here. A hand-written list is
    // a list somebody has to remember to extend, and the first module added
    // after this test was written was already invisible to it: the check
    // was green and no longer looking. Now a module folder that nobody
    // wired in fails, which is the other half of the promise — two lines,
    // and both of them.
    let mut folders: Vec<String> = std::fs::read_dir(root.join("src/modules"))
        .expect("src/modules")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| path.file_name()?.to_str().map(str::to_string))
        .filter(|name| name != "_template")
        .collect();
    folders.sort();
    assert!(
        folders.len() >= 2,
        "only {} module folder(s) found; this test would pass by looking at nothing",
        folders.len()
    );

    for folder in &folders {
        let module = format!("xlarge_module_{folder}");
        let module = module.as_str();
        let named = wiring.matches(module).count();
        assert_eq!(
            named, 1,
            "{module} is named {named} times in modules.rs; it belongs in \
                 `modules_in_this_build!` and nowhere else"
        );
        let dashed = module.replace('_', "-");
        assert_eq!(
            server.matches(&dashed).count(),
            1,
            "{dashed} should be one line of the server's manifest"
        );
        assert!(
            !workspace.contains(&dashed),
            "{dashed} is aliased in the workspace manifest, which is a third \
                 place to edit. A module has one crate that depends on it"
        );
    }
}

/// A module only extends a table something in this build owns.
///
/// `DEFINE FIELD OVERWRITE x ON sometable` against a table nobody defined
/// does not fail — it brings the table into being, schemaless and empty.
/// So a typo, or an extension of a table owned by a module this edition
/// does not compile in, produces a ghost table, a version row saying the
/// extension was applied, and a green build; every later boot skips it, and
/// the author believes the field is on the owner's table.
///
/// `depends_on` answers a different question — which modules a module
/// reaches — and is derived and enforced elsewhere; what owns a table is
/// what defines it, so this reads the definitions.
/// A workspace takes a module only after everything it depends on.
///
/// `depends_on` was declared in every manifest and read by no code at all,
/// and the build listed its modules alphabetically — so `uom` came after
/// `products`, which counts in it. A record link does not need its table to
/// exist when the field is defined, so nothing broke; an event that asked
/// the other module's table would have, the first time it ran on a new
/// workspace. The order of `modules_in_this_build!` is now a promise, and
/// this is what holds it: every dependency is a module this build carries,
/// it comes earlier in the list, and there is no cycle — a cycle has no
/// order to be earlier in.
/// No module is named what the platform is.
///
/// The platform's own names — `identity`, `auth`, `jobs` and the rest — are
/// let through the entitlement gate unasked, and `identity` writes its
/// schema version under its own name. A module keyed `identity` would be
/// entitled by default and would share the platform's version row, so a
/// schema change of one would read as the other's. The parser cannot refuse
/// these, because the platform's own manifest is parsed by it too.
#[test]
fn no_module_is_named_what_the_platform_is() {
    let manifests = manifests().expect("manifests");
    assert!(
        manifests.len() >= 5,
        "only {} manifests read",
        manifests.len()
    );
    let taken: Vec<String> = manifests
        .into_iter()
        .map(|m| m.key)
        .filter(|key| xlarge_platform::entitlement::PLATFORM.contains(&key.as_str()))
        .collect();
    assert!(taken.is_empty(), "named what the platform is: {taken:?}");
}

/// No two effects answer to one action.
///
/// `approval::decide` takes the first effect whose action a request names,
/// so a second one with the same name would be work that never runs —
/// or, if the build's order changed, the other one's work instead.
#[test]
fn no_two_effects_answer_to_one_action() {
    let mut seen = std::collections::BTreeSet::new();
    let mut twice = Vec::new();
    for effect in effects() {
        if !seen.insert(effect.action) {
            twice.push(effect.action);
        }
    }
    assert!(
        !seen.is_empty(),
        "no effects in the build; this would pass by reading nothing"
    );
    assert!(twice.is_empty(), "declared twice: {twice:?}");
}

/// No module outside a vertical needs one of the vertical's own (spec 081,
/// spec 207): a shop given sales and quality, and everything they depend on,
/// is handed nothing a laboratory works with. What they reach of it they
/// `use`, where the workspace has it. A vertical's own modules are its own
/// group (`kinds::OwnKind::group`). `customer_portal` uses the laboratory's
/// samples and reports, asked through the platform's lookups by name, since
/// spec 207 step 1.4.
#[test]
fn no_module_outside_a_vertical_needs_one_of_its_modules() {
    let manifests = manifests().expect("manifests");
    let verticals: Vec<String> = manifests
        .iter()
        .filter(|m| crate::kinds::in_an_own_group(&m.group))
        .map(|m| m.key.clone())
        .collect();
    assert!(
        crate::kinds::all().is_empty() || !verticals.is_empty(),
        "a vertical with no module of its own: this would pass by looking at nothing"
    );
    let mut wrong = Vec::new();
    for manifest in manifests.iter().filter(|m| !verticals.contains(&m.key)) {
        let mut needed = manifest.depends_on.clone();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(key) = needed.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if verticals.contains(&key) {
                wrong.push(format!("{} needs {key}", manifest.key));
            }
            if let Some(next) = manifests.iter().find(|m| m.key == key) {
                needed.extend(next.depends_on.iter().cloned());
            }
        }
    }
    assert!(
        manifests.len() > verticals.len(),
        "no module outside a vertical; this would pass by looking at nothing"
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_build_migrates_a_module_after_everything_it_depends_on() {
    let order: Vec<String> = manifests()
        .expect("manifests")
        .into_iter()
        .map(|m| m.key)
        .collect();
    let mut wrong = Vec::new();
    for (at, manifest) in manifests().expect("manifests").iter().enumerate() {
        // What it uses where the workspace has it (spec 081) too: its
        // links name that module's tables all the same. A module it uses
        // may be one this build does not carry, a vertical's (spec 207 step
        // 2.5: a quote's test panel, the portal's samples); one it depends
        // on may not.
        for needed in manifest.depends_on.iter().chain(&manifest.uses) {
            match order.iter().position(|key| key == needed) {
                None if manifest.uses.contains(needed) => {}
                None => wrong.push(format!(
                    "{} depends on {needed:?}, which this build does not carry",
                    manifest.key
                )),
                Some(earlier) if earlier >= at => wrong.push(format!(
                    "{} is migrated before {needed:?}, which it depends on",
                    manifest.key
                )),
                Some(_) => {}
            }
        }
    }
    assert!(
        order.len() >= 5,
        "only {} modules in the build; this would pass by looking at nothing",
        order.len()
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn every_table_a_module_extends_is_one_something_in_this_build_owns() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");

    // Every table this build defines: each module's schema.surql, and the
    // platform's own schema files.
    let mut defined: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut schemas: Vec<std::path::PathBuf> = module_folders()
        .into_iter()
        .map(|folder| folder.join("schema.surql"))
        .collect();
    for entry in std::fs::read_dir(root.join("src/platform/schema")).expect("platform schema") {
        schemas.push(entry.expect("a schema file").path());
    }
    for path in &schemas {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let words = words(&text);
        for (at, word) in words.iter().enumerate() {
            if !word.eq_ignore_ascii_case("TABLE") {
                continue;
            }
            // `DEFINE TABLE [OVERWRITE | IF NOT EXISTS] <name>`
            let mut cursor = at + 1;
            while let Some(word) = words.get(cursor) {
                let skip = word.eq_ignore_ascii_case("OVERWRITE")
                    || word.eq_ignore_ascii_case("IF")
                    || word.eq_ignore_ascii_case("NOT")
                    || word.eq_ignore_ascii_case("EXISTS");
                if !skip {
                    break;
                }
                cursor += 1;
            }
            if at > 0
                && words[at - 1].eq_ignore_ascii_case("DEFINE")
                && let Some(name) = words.get(cursor)
            {
                defined.insert(name.clone());
            }
        }
    }
    assert!(
        defined.len() > 8,
        "only {} tables found across {} schema files; this would pass by looking at nothing",
        defined.len(),
        schemas.len()
    );

    let mut ghosts: Vec<String> = Vec::new();
    for folder in module_folders() {
        let key = folder
            .file_name()
            .and_then(|n| n.to_str())
            .expect("a folder name")
            .to_string();
        let additions = std::fs::read_to_string(folder.join("extends.surql")).unwrap_or_default();
        for table in tables_touched(&additions) {
            if !defined.contains(&table) {
                ghosts.push(format!(
                    "{key}/extends.surql adds to the table {table:?}, which no schema.surql \
                         in this build defines. That does not fail: it creates the table, \
                         schemaless and empty, and the field lands on a ghost"
                ));
            }
        }
    }
    assert!(ghosts.is_empty(), "{}", ghosts.join("\n"));
}

/// Every action in this build can actually be called.
///
/// The gate reads the module from the action's name and asks whether the
/// workspace was granted it; the platform's own actions are exempt by a
/// list. An action whose prefix is in neither — no module of that name, not
/// on the list — is refused for every workspace, for ever, and says
/// `entitlement.not_enabled` about a module nobody has ever heard of.
///
/// Nothing caught that. `events.drain`, the job that empties the outbox,
/// was written and registered and never ran once: the failure only appears
/// in a running server's log, and only if somebody is reading it.
/// The action key, as ADR 0022 settles it: a string, `module.verb`, and every
/// string checked when the registry is built rather than trusted.
///
/// Each module's own test ties its manifest to its own crate; this ties
/// every manifest to the registry the server actually serves, both ways,
/// so an action cannot be declared and missing, served and undeclared, or
/// spelled outside the one shape every door parses.
/// Every form offered for a file saves through a write that asks for no
/// confirmation, and every field it has is one a spreadsheet can fill.
///
/// A confirmation is one person saying yes to one thing; a thousand rows
/// are not a thousand yeses. A picker that stores an id cannot be filled
/// from a spreadsheet, which holds codes; a number, a flag or a password
/// are not filled by the import at all.
#[test]
fn every_form_offered_for_a_file_saves_through_a_write_that_asks_for_no_confirmation() {
    let targets = super::import_targets().expect("the targets");
    let registry = super::registry().expect("the registry");
    let offered: std::collections::BTreeSet<&str> =
        targets.iter().map(|t| t.action.as_str()).collect();
    for want in [
        "partners.create",
        "products.create",
        "employees.create",
        "employees.add_position",
    ] {
        assert!(offered.contains(want), "{want} is not offered for a file");
    }
    for target in &targets {
        let def = registry.get(&target.action).expect("a registered action");
        assert_eq!(
            def.kind,
            xlarge_platform::registry::ActionKind::Write,
            "{}",
            target.action
        );
        assert!(!def.confirm, "{} asks for a confirmation", target.action);
        for column in &target.columns {
            assert!(
                [
                    "text", "email", "note", "date", "choice", "record", "decimal", "money", "flag"
                ]
                .contains(&column.kind.as_str()),
                "{}: the import does not fill a `{}` field ({})",
                target.action,
                column.kind,
                column.field
            );
        }
    }
    for (surface, text) in super::surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a surface");
        let offered = def
            .components
            .iter()
            .any(|c| c.properties.get("import").and_then(toml::Value::as_bool) == Some(true));
        if !offered {
            continue;
        }
        for field in def
            .components
            .iter()
            .filter(|c| c.component_type == "Field")
        {
            assert_ne!(
                field.properties.get("value").and_then(|v| v.as_str()),
                Some("id"),
                "{surface}: a picker that stores an id cannot be filled from a file"
            );
        }
    }
}

/// A column whose values are a closed set is shown in words.
///
/// Four lists drew the raw value in front of a person reading Turkish —
/// `overdue`, `in_progress`, `preventive`, `white` — because nothing said a
/// state is a word to look up rather than text to print. The fields below
/// are the ones this product uses for a closed set; a column over one of
/// them names the dictionary prefix its words live under. A name added to
/// the product for a new closed set belongs in this list.
/// The client keeps a screen's components by their id: of two with one id the
/// last stands, and the first is never drawn, with nothing said.
#[test]
fn no_two_components_of_a_screen_share_an_id() {
    let mut twice = vec![];
    for (surface, text) in super::surfaces() {
        let screen = xlarge_catalog::SurfaceDef::parse(text).expect("a surface is TOML");
        let mut seen = std::collections::BTreeSet::new();
        for component in &screen.components {
            if !seen.insert(component.id.as_str()) {
                twice.push(format!("{surface}: `{}`", component.id));
            }
        }
    }
    assert!(
        twice.is_empty(),
        "of these only the last is drawn; give each its own id: {twice:?}"
    );
}

#[test]
fn a_column_holding_a_closed_set_is_shown_in_words() {
    const CLOSED: [&str; 8] = [
        "state",
        "status",
        "kind",
        "role",
        "outcome",
        "subject",
        "needsRole",
        "collar",
    ];
    let mut raw = vec![];
    for (surface, text) in super::surfaces() {
        let table: toml::Table = toml::from_str(text).expect("a surface is TOML");
        let Some(toml::Value::Array(components)) = table.get("components") else {
            continue;
        };
        for component in components {
            let Some(toml::Value::Array(columns)) = component.get("columns") else {
                continue;
            };
            for column in columns {
                let field = column.get("field").and_then(|v| v.as_str()).unwrap_or("");
                let words = column
                    .get("enum_prefix")
                    .or_else(|| column.get("enumPrefix"));
                if CLOSED.contains(&field) && words.is_none() {
                    raw.push(format!("{surface}: `{field}`"));
                }
            }
        }
    }
    assert!(
        raw.is_empty(),
        "these columns print a closed set's raw value; give each an `enum_prefix`: {raw:?}"
    );
}

#[test]
fn every_action_a_module_declares_exists_when_the_registry_is_built() {
    let built = registry().expect("the registry");
    let served: std::collections::BTreeSet<&str> = built.names().copied().collect();
    let manifests = manifests().expect("the manifests");
    assert!(served.len() > 50, "only {} actions served", served.len());

    let mut wrong = Vec::new();
    for name in &served {
        let shaped = name.split_once('.').is_some_and(|(module, verb)| {
            let word = |w: &str| {
                w.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && w.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            };
            word(module) && word(verb)
        });
        if !shaped {
            wrong.push(format!("{name} is not `module.verb` in lower case"));
        }
    }
    for manifest in &manifests {
        for declared in &manifest.extends.actions {
            if !served.contains(declared.as_str()) {
                wrong.push(format!(
                    "{} declares {declared}, which is not served",
                    manifest.key
                ));
            }
        }
        let prefix = format!("{}.", manifest.key);
        for name in served.iter().filter(|n| n.starts_with(&prefix)) {
            if !manifest.extends.actions.iter().any(|a| a == name) {
                wrong.push(format!(
                    "{name} is served and not declared by {}",
                    manifest.key
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_action_in_this_build_belongs_to_something_a_workspace_can_be_granted() {
    let built = registry().expect("the registry");
    let modules: std::collections::BTreeSet<String> = manifests()
        .expect("the manifests")
        .into_iter()
        .map(|m| m.key)
        .collect();
    assert!(!modules.is_empty(), "no modules, so this checks nothing");

    let mut stranded: Vec<String> = Vec::new();
    for def in built.iter() {
        let module = xlarge_platform::entitlement::module_of(def.name);
        if !modules.contains(module) && !xlarge_platform::entitlement::is_platform(module) {
            stranded.push(format!("{} (module {module:?})", def.name));
        }
    }
    assert!(
        stranded.is_empty(),
        "{} action(s) belong to a module no workspace can be granted, so they are \
             refused for everybody:\n{:#?}\n\
             Either name the action after a module in this build, or add its prefix to \
             `PLATFORM` in src/platform/src/entitlement.rs — with the reason, because that \
             list is what says an action is the product's own rather than a module's.",
        stranded.len(),
        stranded
    );
}

/// A module declares the work it runs by itself where it is re-applied.
///
/// `seed::once` runs its body once per workspace ever, so a `jobs::ensure`
/// inside one is a job frozen at the moment the module was first granted.
/// A retimed job, a corrected action name and a job a later build adds all
/// stop at the workspaces that did not exist yet, nothing says so, and the
/// only repair is editing a row by hand. `equipment` did exactly that for a
/// phase, invisibly: every development database is new, so the job was
/// always written fresh, and the platform's own two jobs are declared at
/// every boot and looked as though they proved the mechanism worked.
///
/// The body of a seed is a function in another file — `actions::seed` — so
/// the rule is scannable. A module declares its jobs in `src/lib.rs`, in
/// `seed`, above the `seed::once` it is not part of.
#[test]
fn no_module_declares_a_job_inside_its_seed() {
    use std::path::Path;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    // The template and the fixture with the real modules: both are what a
    // new module is copied from, so a job in the wrong half of either is
    // the next module's bug rather than this one's.
    let mut folders = vec![
        root.join("src/modules/_template"),
        root.join("docs/examples/module-hello"),
    ];
    for entry in std::fs::read_dir(root.join("src/modules")).expect("src/modules") {
        let path = entry.expect("a module folder").path();
        if path.is_dir() {
            folders.push(path);
        }
    }

    let mut wrong: Vec<String> = Vec::new();
    let mut looked_at = 0usize;
    for folder in folders {
        let mut stack = vec![folder.join("src")];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.ends_with(".rs") {
                    continue;
                }
                let whole = std::fs::read_to_string(&path).expect("a source file");
                // Without its tests and without its prose: this rule is
                // explained in the very files it is checking, and a scan
                // over raw text finds the paragraph saying not to.
                let text = xlarge_platform::scan::code_only(
                    &xlarge_platform::scan::without_its_tests(&whole),
                );
                looked_at += 1;
                let Some(declared) = text.find("jobs::ensure(") else {
                    continue;
                };
                if name != "lib.rs" {
                    wrong.push(format!(
                        "{}: a module declares its jobs in src/lib.rs, in `seed`. This file \
                             is where a seed's body lives, and a seed's body runs once per \
                             workspace ever",
                        path.display()
                    ));
                    continue;
                }
                if let Some(sown) = text.find("seed::once(")
                    && declared > sown
                {
                    wrong.push(format!(
                        "{}: the job is declared at or after `seed::once`, which reads as \
                             being inside it. Declare it above, where it is applied again every \
                             time `seed` is called",
                        path.display()
                    ));
                }
            }
        }
    }
    assert!(
        looked_at > 20,
        "only {looked_at} module source files read; this scan is looking at nothing"
    );
    assert!(
        wrong.is_empty(),
        "{}\n\nA job is a declaration and starting data is not. The server asks every \
             module it has been given for `seed` at a grant and again at every boot: what is \
             outside `seed::once` is re-applied, what is inside is sown once.",
        wrong.join("\n")
    );
}

#[test]
fn assistant_reviews_use_the_submitting_forms_words_and_formats() {
    let built = registry().expect("the registry");
    for (action, key, label, format) in [
        (
            "sales.create_quote",
            "partner",
            "sales.field.partner",
            "record",
        ),
        (
            "sales.create_quote",
            "validUntil",
            "sales.field.valid_until",
            "date",
        ),
        (
            "accounting.add_simple_entry",
            "amount",
            "accounting.field.amount",
            "amount",
        ),
        (
            "invoice.record_payment",
            "amount",
            "invoice.field.amount",
            "amount",
        ),
        (
            "accounting.add_entry",
            "lines.account",
            "accounting.field.account",
            "record",
        ),
        (
            "accounting.add_entry",
            "lines.debit",
            "accounting.field.debit",
            "money",
        ),
        (
            "accounting.add_entry",
            "lines.credit",
            "accounting.field.credit",
            "money",
        ),
    ] {
        let lookup = (action.to_string(), key.to_string());
        let field = built
            .screens()
            .find_map(|screen| screen.review_fields.get(&lookup));
        assert_eq!(
            field.map(|field| (field.label.as_str(), field.format.as_str())),
            Some((label, format)),
            "{action} {key}"
        );
        if key == "lines.account" {
            assert_eq!(
                field.and_then(|field| field.lookup.as_deref()),
                Some("accounting.account")
            );
        }
    }
}

/// Free text that happens to match another company must never choose
/// the people who can approve a write. Check the built registry, including
/// actions that have no form or accept arbitrary extra fields.
#[test]
fn gated_company_sources_only_receive_declared_fields() {
    let built = registry().expect("the registry");
    let input = serde_json::json!({"company":"south", "iban":"account"});
    let mut declared = Vec::new();
    for action in built.iter() {
        let Some(source) = built.write_company(action.name) else {
            continue;
        };
        declared.push(action.name);
        assert_eq!(source.action, action.name);
        let fields = source.inputs(&input);
        assert_eq!(
            fields.get("company").is_some(),
            action.name == "mail.set_reply_to",
            "{}",
            action.name
        );
        assert_eq!(fields.get("iban").is_some(), action.name == "payment.save");
    }
    for name in [
        "mail.set_reply_to",
        "payment.save",
        "bank.pay_intercompany",
        "stock.new_transfer",
        "pos.open_sale",
        "equipment.book",
        "manufacturing.make",
        "loyalty.issue_card",
    ] {
        assert!(declared.contains(&name), "{name}");
    }
}
