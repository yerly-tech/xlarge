#![cfg(test)]
//! The tests of `modules.rs`, beside it rather than inside it (spec 087):
//! the file was 3,600 lines, most of them these.
//!
//! Split by subject into the files under `tests/` (spec 053); what stays
//! here is the screens' words, the extends parser, the labels, the menu and
//! the articles, and the helpers more than one of the files reads.

use super::{effects, manifests, migrate_all, registry, subscribers};
use xlarge_platform::error::{AppError, Result};
// The files under `tests/` call this module's parent as `super::name`, as
// they did when they were written here; these let that path find it.
use super::{
    dictionary, help, import_targets, modules_on, not_carried_but_used, read_personal,
    read_reportable, surface, surfaces,
};

mod alert_rules;
mod build_rules;
mod declarations;
mod extension_points;
mod help_articles;
mod jobs;
mod reach;
mod rule_tables;
mod stored_numbers;
mod test_loops;
mod web_client;
mod words_in_every_language;

/// This product names itself in every language it speaks, from its own
/// words rather than the client's (spec 012).
#[test]
fn the_product_names_itself_in_every_language() {
    for language in ["en", "tr", "de"] {
        let words = super::dictionary(language).expect("a dictionary");
        assert_eq!(words["shell.product"], "Yerly XL", "{language}");
        assert_eq!(words["shell.product_mark"], "XL", "{language}");
    }
}

/// A fill is hung in its screen when the workspace has the module that
/// ships it, and is not there at all when it does not (ADR 0025).
#[test]
fn a_fill_is_on_the_screen_only_for_a_workspace_with_its_module() {
    let report =
        xlarge_catalog::SurfaceDef::parse(super::surface("invoice.invoice").expect("the invoice"))
            .expect("a screen");
    let mark = r#"
surface = "hello.report_mark"
title = "hello.title.mark"
fills = "invoice.invoice#sending"

[[components]]
id = "mark"
type = "Text"
code = "hello.mark"
"#;
    let fills = [("hello.report_mark", mark)];
    let has_the_mark = |def: &xlarge_catalog::SurfaceDef| {
        def.components
            .iter()
            .any(|component| component.id == "hello_report_mark__mark")
    };
    let granted = super::hang(report.clone(), &fills, |_| true).expect("hung");
    assert!(has_the_mark(&granted));
    let revoked =
        super::hang(report, &fills, |module| module != "hello.report_mark").expect("not hung");
    assert!(!has_the_mark(&revoked));
}

/// A screen's dictionary is the shell's plus its own module's words: another
/// screen's labels are not in it, and every word its title names is (spec 170).
#[test]
fn a_screen_carries_its_own_words_and_not_another_screens() {
    let partners = super::dictionary_for("tr", Some("partners.list")).expect("partners words");
    assert_eq!(partners["partners.title.list"], "Cariler");
    assert!(
        partners.get("shell.sign_out").is_some(),
        "the shell travels"
    );
    assert!(
        partners.get("action.save").is_some(),
        "a shared action travels"
    );
    assert!(
        partners.get("payroll.title.runs").is_none(),
        "another module's label came along"
    );
    assert!(
        partners.get("stock.title.list").is_none(),
        "another module's label came along"
    );
    // The menu is drawn before a screen is opened, so its entries travel with
    // every screen and are not another screen's words.
    assert!(
        partners.get("payroll.nav.runs").is_some(),
        "the menu travels"
    );

    let door = super::dictionary_for("tr", Some("auth.sign-in")).expect("door words");
    assert!(door.get("auth.action.sign_in").is_some());
    assert!(door.get("partners.title.list").is_none());
}

/// The shell draws its menu, its palette and its bell before any module's
/// screen is opened, so those words travel with it; the rest of a module's
/// labels still wait for that module's screen (spec 170).
#[test]
fn the_shell_carries_its_menu_palette_and_bell_but_not_every_module_label() {
    for screen in ["shell.dashboard", "auth.sign-in"] {
        let words = super::dictionary_for("tr", Some(screen)).expect("the shell's words");
        assert_eq!(words["partners.nav.partners"], "Cariler");
        assert!(words.get("country.nav").is_some());
        assert!(
            words.get("partners.title.new").is_some(),
            "{screen} cannot offer the palette's form"
        );
        assert!(
            words.get("equipment.alert.fault_stops_use").is_some(),
            "{screen} cannot say what the bell was told"
        );
        assert!(
            words.get("partners.field.name").is_none(),
            "{screen} downloaded a label only the partners screen draws"
        );
    }
}

/// The workspace's setup lists every module, so it reads every module's words
/// rather than showing their names as codes; it is not the first open, so the
/// door and the home stay light (spec 170).
#[test]
fn the_workspace_setup_names_every_module() {
    let words = super::dictionary_for("tr", Some("workspace.modules")).expect("the setup's words");
    assert!(
        words.get("quality.module_about").is_some(),
        "the setup cannot say what a module is for"
    );
    assert!(
        words.get("partners.field.name").is_some(),
        "the setup lost another module's words"
    );
}

/// The shell's answer covers the door and the other shell screens, never a
/// platform screen that is answered the whole dictionary: claiming those made
/// the client skip their words (spec 170).
#[test]
fn the_shell_answer_covers_only_the_door_and_the_shell() {
    let shared = super::screens_sharing("shell.dashboard");
    assert!(shared.contains(&"auth.sign-in"));
    assert!(
        shared.contains(&"workspace.menu"),
        "the menu editor is light and shares the shell's answer"
    );
    for whole in ["imports.new", "audit.log", "workspace.modules"] {
        assert!(
            !shared.contains(&whole),
            "the shell's answer claims {whole}, which it does not carry"
        );
        assert!(
            super::screens_sharing(whole).is_empty(),
            "{whole} claims to share words it did not carry"
        );
    }
}

/// Every screen this build serves has its own title, and no screen's answer is
/// missing a word the shell or its module owns (spec 170).
#[test]
fn every_screen_answers_with_its_own_title() {
    for (name, source) in super::surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(source).expect("a screen");
        let words = super::dictionary_for("tr", Some(name)).expect("words");
        assert!(
            words.get(&def.title).is_some(),
            "{name} does not answer its own title {}",
            def.title
        );
    }
}

/// A screen this build does not serve — one a product built on this one may
/// have — answers the whole dictionary, never a missing word (spec 170).
#[test]
fn an_unknown_screen_falls_back_to_the_whole_dictionary() {
    // The registry names each write that can be gated (spec 134) once per
    // process, and the whole dictionary carries those names. Built first, so
    // a test beside this one cannot add them between the two answers.
    super::registry().expect("the registry");
    let whole = super::dictionary("tr").expect("the whole dictionary");
    assert_eq!(
        super::dictionary_for("tr", Some("yerly_plus.unknown")).expect("words"),
        whole
    );
    assert_eq!(
        super::dictionary_for("tr", Some("screen:yerly_plus.unknown")).expect("words"),
        whole
    );
    assert_eq!(super::dictionary_for("tr", None).expect("words"), whole);
}

/// Every fill a module ships is declared in its `slots`, every one declared
/// is a fill, and every fill names a screen and a slot that exist.
#[test]
fn every_fill_is_declared_and_fits_the_screen_it_names() {
    let shipped = super::surfaces();
    for manifest in manifests().expect("the manifests") {
        for declared in &manifest.extends.slots {
            let (_, text) = shipped
                .iter()
                .find(|(name, _)| name == declared)
                .unwrap_or_else(|| {
                    panic!(
                        "{} declares {declared}, which it does not ship",
                        manifest.key
                    )
                });
            let def = xlarge_catalog::SurfaceDef::parse(text).expect("a fill");
            assert!(
                def.fills_into().is_some(),
                "{declared} is declared a fill and is not one"
            );
        }
    }
    for (name, text) in &shipped {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a screen");
        let Some((into, _)) = def.fills_into() else {
            continue;
        };
        let owner = name.split('.').next().unwrap_or_default();
        let manifest = manifests()
            .expect("the manifests")
            .into_iter()
            .find(|manifest| manifest.key == owner)
            .expect("the module that ships it");
        assert!(
            manifest
                .extends
                .slots
                .iter()
                .any(|declared| declared == name),
            "{name} fills {into} and its module does not say so"
        );
        // A fill for a screen of a module it uses that this build does not
        // carry hangs where a vertical's build brings that screen (spec 207
        // step 2.5: a test panel's price, a method's training evidence).
        let host = into.split('.').next().unwrap_or_default();
        if manifest.uses.iter().any(|used| used == host)
            && super::not_carried_but_used().contains(host)
        {
            continue;
        }
        let screen =
            xlarge_catalog::SurfaceDef::parse(super::surface(into).expect("the screen it fills"))
                .expect("a screen");
        screen.with_fill(&def).expect("the fill fits");
    }
}

/// One addition in an `extends.surql`: a field, on a table.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Addition {
    table: String,
    field: String,
}

/// The words of a SurrealQL file, with comments and quoted text removed.
///
/// Both removals are the point. A scan that reads `--` only when it starts
/// a line misses the half of one written after a statement, and a scan that
/// does not drop string literals reads the words inside an `ASSERT` message
/// as if they were syntax — which is how a table called `ON` gets invented
/// out of an error sentence.
fn words(surql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = surql.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(closing) = quote {
            // Inside a literal. Nothing in here is syntax.
            if ch == closing {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                quote = Some(ch);
            }
            '-' if chars.peek() == Some(&'-') => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        break;
                    }
                }
            }
            ch if ch.is_whitespace() || ch == ';' => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            ch => word.push(ch),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The table a `ON …` names, allowing for the `ON TABLE x` spelling.
///
/// `DEFINE INDEX … ON TABLE partner FIELDS …` is legal and is what a person
/// writes half the time. Read a word at a time, the old scan answered
/// `TABLE` — so a module really extending `partner` was recorded as
/// extending a table called `TABLE`, and the declaration it was compared
/// against could not possibly match.
fn table_after_on(words: &[String], at: usize) -> Option<&str> {
    let next = words.get(at + 1)?;
    if next.eq_ignore_ascii_case("TABLE") {
        words.get(at + 2).map(String::as_str)
    } else {
        Some(next.as_str())
    }
}

/// Every table an `extends.surql` touches.
fn tables_touched(surql: &str) -> std::collections::BTreeSet<String> {
    let words = words(surql);
    words
        .iter()
        .enumerate()
        .filter(|(_, word)| word.eq_ignore_ascii_case("ON"))
        .filter_map(|(at, _)| table_after_on(&words, at))
        .map(str::to_string)
        .collect()
}

/// Every field an `extends.surql` defines, and the table it puts it on.
fn fields_added(surql: &str) -> Vec<Addition> {
    let words = words(surql);
    let mut out = Vec::new();
    for (at, word) in words.iter().enumerate() {
        if !word.eq_ignore_ascii_case("FIELD") {
            continue;
        }
        // `DEFINE FIELD [OVERWRITE | IF NOT EXISTS] <name> ON …`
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
        let Some(field) = words.get(cursor) else {
            continue;
        };
        let on = cursor + 1;
        if !words.get(on).is_some_and(|w| w.eq_ignore_ascii_case("ON")) {
            continue;
        }
        if let Some(table) = table_after_on(&words, on) {
            out.push(Addition {
                table: table.to_string(),
                field: field.to_string(),
            });
        }
    }
    out
}

/// The parser these checks stand on, read against the shapes it has to
/// survive.
///
/// It used to be `line.split(" ON ")` and the first word after. That reads
/// `ON TABLE partner` as a table called `TABLE`, misses an `ON` that a line
/// break separates from what follows it, and picks words out of the middle
/// of an error message. Three ways to record the wrong reach, and every one
/// of them makes the declaration check compare two things that were never
/// the same.
#[test]
fn the_extends_parser_reads_the_shapes_a_person_writes() {
    let surql = r#"
-- A comment naming DEFINE FIELD ghost ON nowhere, which is prose.
DEFINE FIELD OVERWRITE stock_bin ON partner TYPE option<string>;
DEFINE FIELD IF NOT EXISTS stock_note ON TABLE partner TYPE option<string>;
DEFINE INDEX OVERWRITE partner_bin ON TABLE partner FIELDS stock_bin;
DEFINE EVENT OVERWRITE partner_is_binned ON
    partner WHEN $event = "CREATE" THEN {
        THROW 'a bin ON a partner must exist';  -- trailing comment
    };
"#;
    assert_eq!(
        tables_touched(surql),
        ["partner".to_string()].into_iter().collect(),
        "one table, however the statements spell it — not `TABLE`, not `nowhere`, \
             and not a word out of the THROW"
    );
    assert_eq!(
        fields_added(surql),
        vec![
            Addition {
                table: "partner".into(),
                field: "stock_bin".into()
            },
            Addition {
                table: "partner".into(),
                field: "stock_note".into()
            },
        ],
        "the fields, not the index and not the event"
    );
}

use std::collections::BTreeSet;
use std::path::Path;

/// Every label a screen shows, in every language.
///
/// An error code with no words shows the code; a *label* with no words
/// shows the label, which is worse, because it is on the screen every day
/// rather than on a bad day. `partners.field.tax_number` in a table header
/// reads as a mistake to anybody who sees it, and the person who added the
/// column is the last person who would notice.
///
/// Four kinds are checked, because the previous version checked only the
/// first and the other three are where the labels actually are: a
/// navigation entry's label, the group it sits in, a screen's title, and
/// every column header on it.
#[test]
fn every_label_a_screen_shows_has_words_in_every_language() {
    use std::path::Path;
    // The code the web client asks for a group heading by
    // (`src/apps/web/src/main.tsx`). A module that declares a group nobody
    // has named yet puts the words in its own dictionary; they all merge.
    const GROUP_LABEL: &str = "shell.group.";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut labels: BTreeSet<String> = BTreeSet::new();

    // Navigation: the label and the group, from every manifest in this
    // build plus the shell's own entries.
    for manifest in super::manifests().expect("the manifests") {
        for entry in &manifest.extends.nav {
            labels.insert(entry.label.clone());
            labels.insert(format!("{GROUP_LABEL}{}", entry.group));
            // A home screen's tour step is words on the screen too.
            if let Some(tour) = &entry.tour {
                labels.insert(tour.clone());
            }
        }
    }
    for (_, label, group, _, _) in crate::shell::PLATFORM_NAV {
        labels.insert((*label).to_string());
        labels.insert(format!("{GROUP_LABEL}{group}"));
    }

    // Screens: the title, and every column header. A surface is TOML, and
    // reading it as text rather than as a type is deliberate — a key
    // somebody adds tomorrow is found without this test being edited.
    for (_, text) in super::surfaces() {
        let table: toml::Table = toml::from_str(text).expect("a surface is TOML");
        collect_labels(&toml::Value::Table(table), &mut labels);
    }

    assert!(
        labels.len() > 10,
        "the scan found suspiciously few labels: {}",
        labels.len()
    );
    let _ = root;
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let missing: Vec<&String> = labels
            .iter()
            .filter(|label| words.get(label.as_str()).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "{language} has no words for these labels, which a person would \
                 see on the screen exactly as written: {missing:#?}"
        );
    }
}

/// Every menu entry has an icon, and it is one the client draws (spec 007).
///
/// The menu is laid out on the server and drawn by a client that knows
/// sixty icons by name. An entry with none, or with a name the client does
/// not know, is drawn with a dot — nothing fails, and the menu looks broken
/// in exactly one place nobody tests.
/// No screen reads `/<key>/rows` of its own query or of one of its reads: the
/// door keeps an answer's `rows` as the whole of what lands under the key, so
/// `/<key>/rows` is never there and the table it fills is always empty, and a
/// `when` beside it on the same answer is never set. (Where a screen reads a
/// field beside the rows, the door itself sends the table to `/<key>/rows`; the
/// screen still says `/<key>`.) It was so for three
/// slots of three specs (091, 094, 110) before this said so; answer
/// `items` beside other fields instead.
#[test]
fn no_screen_reads_rows_inside_an_answer_the_door_keeps_as_its_rows() {
    let mut wrong = Vec::new();
    for (surface, text) in super::surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a surface");
        let mut keys: Vec<String> = def
            .reads
            .iter()
            .map(|read| read.key().to_string())
            .collect();
        if let Some(query) = &def.query {
            keys.push(query.key().to_string());
        }
        for component in &def.components {
            for value in component.properties.values() {
                let Some(path) = value.as_str() else { continue };
                for key in &keys {
                    if path == format!("/{key}/rows") || path.starts_with(&format!("/{key}/rows/"))
                    {
                        wrong.push(format!(
                            "{surface}: component '{}' reads {path}",
                            component.id
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A list whose screen also reads a field beside the rows lies under its key
/// as an object, `{rows, …}`, and the door tells the table where the rows went
/// and nothing else. So on such a screen only a table may read the list
/// itself: a picker, a chart or a first row's `when` would find no array.
#[test]
fn only_a_table_reads_a_list_that_has_a_field_read_beside_its_rows() {
    let mut wrong = Vec::new();
    let mut lists = Vec::new();
    for (surface, text) in super::surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a surface");
        for read in def.query.iter().chain(&def.reads) {
            let (list, inside) = (format!("/{}", read.key()), format!("/{}/", read.key()));
            let (mut beside, mut tables, mut others) = (false, false, Vec::new());
            for component in &def.components {
                for (property, value) in &component.properties {
                    // A place in the list is the list: `/list/0/id`.
                    let reads_the_list = |path: &str| {
                        path == list
                            || path.strip_prefix(&inside).is_some_and(|rest| {
                                rest.split('/')
                                    .next()
                                    .is_some_and(|name| name.parse::<usize>().is_ok())
                            })
                    };
                    match (property.as_str(), value) {
                        ("rows", toml::Value::String(path))
                            if component.component_type == xlarge_catalog::component::TABLE
                                && *path == list =>
                        {
                            tables = true;
                        }
                        // One record, and not a list's rows.
                        ("record" | "pair" | "board", _) => {}
                        ("from", toml::Value::String(from)) if from == read.key() => {
                            others.push(format!("{surface}: {}.{property}", component.id));
                        }
                        (_, toml::Value::String(path)) if reads_the_list(path) => {
                            others.push(format!("{surface}: {}.{property}", component.id));
                        }
                        (_, toml::Value::String(path)) if path.starts_with(&inside) => {
                            beside = true;
                        }
                        ("default", toml::Value::Table(from)) => {
                            beside |= from.values().any(|path| {
                                path.as_str().is_some_and(|path| path.starts_with(&inside))
                            });
                        }
                        _ => {}
                    }
                }
            }
            if beside && tables {
                lists.push(surface);
            }
            if beside {
                wrong.append(&mut others);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for named in [
        "accounting.balance_sheet",
        "accounting.entries",
        "accounting.income_statement",
        "imports.job",
    ] {
        assert!(lists.contains(&named), "{named}: {lists:?}");
    }
}

/// Every entry a module puts on the month (spec 111) names a read of its own
/// that this build has, and words for what its items are in every language:
/// an entry naming an action nobody wrote would be a line on every month
/// saying the module did not answer.
#[test]
fn every_calendar_entry_names_a_read_of_its_own_module_this_build_has() {
    let registry = super::registry().expect("the registry");
    let mut wrong = Vec::new();
    let mut entries = 0;
    for manifest in super::manifests().expect("the manifests") {
        for entry in &manifest.calendar {
            entries += 1;
            if !entry.action.starts_with(&format!("{}.", manifest.key)) {
                wrong.push(format!(
                    "{} names {}, another module's",
                    manifest.key, entry.action
                ));
            }
            match registry.get(&entry.action) {
                Ok(def) if def.kind == xlarge_platform::registry::ActionKind::Read => {}
                Ok(_) => wrong.push(format!(
                    "{} names {}, which writes",
                    manifest.key, entry.action
                )),
                Err(_) => wrong.push(format!(
                    "{} names {}, which this build has not",
                    manifest.key, entry.action
                )),
            }
            for language in xlarge_platform::i18n::LANGUAGES {
                let words = super::dictionary(language).expect("a dictionary");
                if words.get(&entry.label).is_none() {
                    wrong.push(format!("{language} has no words for {}", entry.label));
                }
            }
        }
    }
    assert!(
        entries >= 5,
        "only {entries} calendar entries: the month would show very little"
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(super::calendar_entries().len(), entries);
}

#[test]
fn every_menu_entry_has_an_icon_the_client_draws() {
    let draws = |icon: &str| xlarge_catalog::icon::ALL.contains(&icon);
    let mut wrong = Vec::new();
    for manifest in super::manifests().expect("the manifests") {
        for entry in &manifest.extends.nav {
            match entry.icon.as_deref() {
                None => wrong.push(format!(
                    "{} puts {} in the menu with no `icon`",
                    manifest.key, entry.surface
                )),
                Some(icon) if !draws(icon) => wrong.push(format!(
                    "{} gives {} the icon {icon:?}, which the client cannot draw",
                    manifest.key, entry.surface
                )),
                Some(_) => {}
            }
        }
    }
    for (surface, _, _, _, icon) in crate::shell::PLATFORM_NAV {
        if !draws(icon) {
            wrong.push(format!("the shell gives {surface} the icon {icon:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "the icons are {:?} (src/catalog/src/lib.rs, drawn in \
             src/apps/web/src/icons.tsx): {wrong:#?}",
        xlarge_catalog::icon::ALL
    );
}

/// A field's `article` is one this build ships (spec 153).
///
/// The mark only points at an article that already exists. An id this build
/// does not ship fails here, the way an icon the client cannot draw fails
/// the menu check. `just module check` runs this.
#[test]
fn every_named_article_is_one_this_build_ships() {
    let shipped = shipped_article_ids();
    assert!(
        shipped.contains("partners.add"),
        "the help this build ships was not read"
    );
    let mut missing = Vec::new();
    for (surface, source) in super::surfaces() {
        let value: toml::Value = toml::from_str(source).expect("a surface");
        for id in article_ids(&value) {
            if !shipped.contains(&id) {
                missing.push(format!(
                    "{surface} names {id}, which this build does not ship"
                ));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
    assert!(
        !shipped.contains("no.such"),
        "an id this build does not ship is not treated as one"
    );
}

/// `just module check` runs the test above over every surface. This is the
/// refusal itself: an id this build does not ship is named, and it is missing.
#[test]
fn an_article_id_this_build_does_not_ship_is_refused() {
    let shipped = shipped_article_ids();
    let value: toml::Value =
        toml::from_str("[[components]]\nid = \"note\"\ntype = \"Field\"\narticle = \"no.such\"\n")
            .expect("a surface fragment");
    let ids = article_ids(&value);
    assert_eq!(ids, vec!["no.such".to_string()]);
    let missing: Vec<String> = ids
        .into_iter()
        .filter(|id| !shipped.contains(id))
        .map(|id| format!("names {id}, which this build does not ship"))
        .collect();
    assert_eq!(
        missing,
        vec!["names no.such, which this build does not ship".to_string()]
    );
}

fn shipped_article_ids() -> std::collections::BTreeSet<String> {
    let mut ids = std::collections::BTreeSet::new();
    for source in super::help() {
        for line in source.lines() {
            let Some(rest) = line.trim().strip_prefix("id = \"") else {
                continue;
            };
            let Some(id) = rest.strip_suffix('"') else {
                continue;
            };
            ids.insert(id.to_string());
        }
    }
    ids
}

fn article_ids(value: &toml::Value) -> Vec<String> {
    let mut ids = Vec::new();
    collect_articles(value, &mut ids);
    ids
}

fn collect_articles(value: &toml::Value, into: &mut Vec<String>) {
    match value {
        toml::Value::Table(table) => {
            for (key, inner) in table {
                if key == "article"
                    && let toml::Value::String(id) = inner
                {
                    into.push(id.clone());
                }
                collect_articles(inner, into);
            }
        }
        toml::Value::Array(items) => {
            for item in items {
                collect_articles(item, into);
            }
        }
        _ => {}
    }
}

/// Whether a surface names a dictionary code here, `partners.example.name`,
/// rather than writing text out.
fn is_a_code(text: &str) -> bool {
    text.contains('.')
        && text.split('.').all(|part| {
            part.starts_with(|ch: char| ch.is_ascii_lowercase())
                && part
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        })
}

/// Every `title` and `label` anywhere in a surface definition.
fn collect_labels(value: &toml::Value, into: &mut BTreeSet<String>) {
    match value {
        toml::Value::Table(table) => {
            for (key, inner) in table {
                if matches!(key.as_str(), "title" | "label")
                    && let toml::Value::String(code) = inner
                {
                    into.insert(code.clone());
                }
                // An example written as a code is words like any other
                // (spec 007); one written as it is shown is checked below.
                if key == "example"
                    && let toml::Value::String(example) = inner
                    && is_a_code(example)
                {
                    into.insert(example.clone());
                }
                collect_labels(inner, into);
            }
        }
        toml::Value::Array(items) => {
            for item in items {
                collect_labels(item, into);
            }
        }
        _ => {}
    }
}

/// A folder per module in this build, plus the platform's own.
fn module_folders() -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut folders = vec![root.join("src/platform")];
    for entry in std::fs::read_dir(root.join("src/modules")).expect("src/modules") {
        let path = entry.expect("a module folder").path();
        if path.is_dir() && !path.file_name().is_some_and(|n| n == "_template") {
            folders.push(path);
        }
    }
    assert!(
        folders.len() >= 3,
        "only {} module folders found; a check over this would pass by looking at nothing",
        folders.len()
    );
    folders
}

#[test]
fn a_server_screen_without_its_query_stops_startup() {
    let id = "accounting.accrual_start";
    let screen = surface(id).expect("the accrued orders screen");
    let mut incomplete = xlarge_platform::registry::Registry::new();
    let err = super::screens::declare(&mut incomplete, vec![(id, screen)], true)
        .expect_err("the main server must supply the query");
    assert_eq!(err.code, "action.unknown");
    assert_eq!(err.params["action"], id);
    assert!(registry().expect("the complete build").screen(id).is_some());
}

#[test]
fn disabled_scripts_omit_screens_missing_a_submit_or_review_lookup() {
    for (action, component) in [
        (
            "scripts.run",
            r#"
type = "Form"
submit = "scripts.run"
"#,
        ),
        (
            "scripts.script",
            r#"
type = "Table"
rows = "/lines"
review_action = "scripts.run"
[[components.columns]]
field = "name"
review_field = "id"
review_lookup = "scripts.script"
label = "scripts.title.list"
"#,
        ),
    ] {
        let id = "scripts.example";
        let text = format!(
            r#"
surface = "{id}"
title = "scripts.title.list"
profile = "full"
[[components]]
id = "root"
{component}"#
        );
        let mut empty = xlarge_platform::registry::Registry::new();
        super::screens::declare(&mut empty, vec![(id, &text)], false).expect("scripts are off");
        assert!(empty.screen(id).is_none());
        let err = super::screens::declare(&mut empty, vec![(id, &text)], true)
            .expect_err("a required action is missing");
        assert_eq!(err.code, "action.unknown");
        assert_eq!(err.params["action"], action);
        assert_eq!(err.params["surface"], id);
    }
}
