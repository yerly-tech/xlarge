#![cfg(test)]
//! What the web client names, draws and asks for.

use super::*;

/// The web client names no module: no screen, no action, no word of one.
///
/// One client draws every sector and both editions (ADR 0005), so what a
/// menu entry is, which screen comes first and how a state is coloured are
/// all the server's (ADR 0028). A module's name written into the client —
/// `screen:partners.list` once was — is a workspace without that module
/// landing on a padlock. Read from the client's source with its comments
/// taken out, since a comment may name an example; a string may not.
#[test]
fn the_web_client_names_no_module() {
    use std::path::Path;
    // The one place it must: a customer's link arrives in the address bar,
    // before there is a session, a menu or a screen to ask, and it is
    // opened by the action that turns it into a portal session. The
    // subcontractor's link and an applicant's survey link arrive the same way
    // (spec 178, C27/C46); their public actions and the survey's own words
    // are the client's.
    const EXCEPTIONS: [(&str, &str); 9] = [
        ("main.tsx", "customer_portal.open"),
        ("main.tsx", "subcontracting.portal_open"),
        ("main.tsx", "screen:subcontracting.portal"),
        ("survey.tsx", "recruitment.survey_open"),
        ("survey.tsx", "recruitment.survey_answer"),
        ("survey.tsx", "recruitment.no_such_survey_link"),
        ("survey.tsx", "recruitment.survey_unreadable"),
        ("survey.tsx", "recruitment.action.answer_survey"),
        ("survey.tsx", "recruitment.survey_thank_you"),
    ];
    let keys: Vec<String> = super::manifests()
        .expect("the manifests")
        .into_iter()
        .map(|manifest| manifest.key)
        .collect();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src");
    let mut named = Vec::new();
    for file in std::fs::read_dir(&source).expect("the client's source") {
        let path = file.expect("a file").path();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        if !(file_name.ends_with(".ts") || file_name.ends_with(".tsx")) {
            continue;
        }
        let code = without_comments(&std::fs::read_to_string(&path).expect("readable"));
        for key in &keys {
            for quote in ['"', '\'', '`'] {
                for opening in [format!("{quote}{key}."), format!("{quote}screen:{key}.")] {
                    for (at, _) in code.match_indices(&opening) {
                        let rest = &code[at + 1..];
                        let named_here: String = rest
                            .chars()
                            .take_while(|ch| !matches!(ch, '"' | '\'' | '`' | '?' | ' '))
                            .collect();
                        if !EXCEPTIONS.contains(&(file_name.as_str(), named_here.as_str())) {
                            named.push(format!("{file_name}: {named_here}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        named.is_empty(),
        "the web client names a module; that belongs to the server: {named:#?}"
    );
}

/// Source with its `//` and `/* */` comments taken out. Rough — a `//`
/// inside a string ends the line early — which can only hide a name, never
/// invent one.
fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while !rest.is_empty() {
        let line = rest.find("//");
        let block = rest.find("/*");
        match (line, block) {
            (Some(line), Some(block)) if block < line => {
                out.push_str(&rest[..block]);
                rest = rest[block..]
                    .find("*/")
                    .map_or("", |end| &rest[block + end + 2..]);
            }
            (Some(line), _) => {
                out.push_str(&rest[..line]);
                rest = rest[line..]
                    .find('\n')
                    .map_or("", |end| &rest[line + end..]);
            }
            (None, Some(block)) => {
                out.push_str(&rest[..block]);
                rest = rest[block..]
                    .find("*/")
                    .map_or("", |end| &rest[block + end + 2..]);
            }
            (None, None) => {
                out.push_str(rest);
                rest = "";
            }
        }
    }
    out
}

/// Leads and project tasks are boards. A drag calls the action the surface
/// names, with the version the screen read, and somebody who may not call
/// that action is not offered the drag (spec 178).
#[test]
fn leads_and_project_tasks_are_boards_moved_by_their_own_action() {
    use std::path::Path;
    let leads = super::surface("crm.leads").expect("the leads screen");
    let leads_def = xlarge_catalog::SurfaceDef::parse(leads).expect("leads parse");
    leads_def.validate().expect("the leads board");
    assert!(leads_def.references().contains(&"crm.move".to_string()));
    assert!(leads.contains("group = \"stage\""), "{leads}");
    assert!(leads.contains("group_columns = \"/leadStages\""), "{leads}");
    let project = super::surface("project.project").expect("the project screen");
    let project_def = xlarge_catalog::SurfaceDef::parse(project).expect("project parse");
    project_def.validate().expect("the project board");
    assert!(
        project_def
            .references()
            .contains(&"project.update_task".to_string())
    );
    assert!(project.contains("group = \"state\""), "{project}");
    assert!(
        project.contains("move = \"project.update_task\""),
        "{project}"
    );
    assert!(project.contains("rows = \"/project/items\""), "{project}");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = root.join("../web/src");
    let mut client = std::fs::read_to_string(web.join("renderer.tsx")).expect("the client");
    // The components split out of it (spec 213, 1D) are the same drawing layer.
    for part in std::fs::read_dir(web.join("components")).expect("components") {
        client += &std::fs::read_to_string(part.expect("component").path()).expect("component");
    }
    assert!(
        client.contains("props.ctx.send(String(p().move), body,"),
        "a card is moved by the action the surface names"
    );
    assert!(
        client.contains("version: card.version"),
        "the move carries the version the screen read"
    );
    let door =
        std::fs::read_to_string(root.join("../../door/src/http/drawn.rs")).expect("the door");
    assert!(
        door.contains("properties.remove(\"move\")"),
        "a person who may not move a card is not offered the drag"
    );
    let inferred = door
        .find("def.infer_boards()")
        .expect("a list with a stage or a state becomes a board when it is drawn");
    let checked = door.find("def.validate()").expect("the screen is checked");
    assert!(
        inferred < checked,
        "the board is inferred before the screen is checked, so a drag can still be taken off"
    );
}

/// Every list that shows a stage or a state is a board once it is drawn, and
/// the screen still checks. A drag is not hung on the activities of another
/// record. Quotes have a state and only a filter, so the board is for reading.
#[test]
fn every_list_with_a_stage_or_a_state_is_a_board_and_still_checks() {
    let mut gained = Vec::new();
    for (name, text) in super::surfaces() {
        let parsed = xlarge_catalog::SurfaceDef::parse(text)
            .unwrap_or_else(|err| panic!("{name} does not parse: {err}"));
        let authored: Vec<(String, Option<String>)> = parsed
            .components
            .iter()
            .filter(|component| component.component_type == "Table")
            .map(|component| {
                (
                    component.id.clone(),
                    component
                        .properties
                        .get("move")
                        .and_then(toml::Value::as_str)
                        .map(str::to_string),
                )
            })
            .collect();
        let mut def = parsed.with_activities();
        def.infer_boards();
        def.validate()
            .unwrap_or_else(|err| panic!("{name} does not check as a board: {err}"));
        for component in &def.components {
            if component.id == xlarge_catalog::surface::RECORD_ACTIVITIES_LIST {
                assert!(
                    component.properties.get("move").is_none(),
                    "{name} would drag an activity with another record's action"
                );
            }
            let Some(action) = component
                .properties
                .get("move")
                .and_then(toml::Value::as_str)
            else {
                continue;
            };
            let already = authored
                .iter()
                .any(|(id, move_to)| id == &component.id && move_to.as_deref() == Some(action));
            if !already {
                gained.push(format!("{name} {} -> {action}", component.id));
            }
        }
    }
    gained.sort();
    assert!(
        gained.is_empty(),
        "a drag was inferred where no list is changed by one versioned form:\n{}",
        gained.join("\n")
    );

    let mut quotes = xlarge_catalog::SurfaceDef::parse(
        super::surface("sales.quotes").expect("the quotes screen"),
    )
    .expect("quotes parse");
    quotes.infer_boards();
    let table = quotes
        .components
        .iter()
        .find(|component| component.id == "table")
        .expect("the quote list");
    assert_eq!(table.properties["group"].as_str(), Some("state"));
    assert_eq!(
        table.properties["group_prefix"].as_str(),
        Some("sales.quote_state.")
    );
    let options: Vec<&str> = table.properties["group_options"]
        .as_array()
        .expect("columns")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    assert_eq!(
        options,
        ["accepted", "draft", "rejected", "sent", "superseded"]
    );
    assert!(
        table.properties.get("move").is_none(),
        "a filter is not a drag"
    );

    let mut lead =
        xlarge_catalog::SurfaceDef::parse(super::surface("crm.lead").expect("the lead screen"))
            .expect("lead parse")
            .with_activities();
    lead.infer_boards();
    let activities = lead
        .components
        .iter()
        .find(|component| component.id == xlarge_catalog::surface::RECORD_ACTIVITIES_LIST)
        .expect("the activities");
    assert_eq!(activities.properties["group"].as_str(), Some("state"));
    assert!(activities.properties.get("move").is_none());
}

/// Every word the web client asks for by its code has words in every
/// language.
///
/// The client's own words — the menu's name, the theme switch, "close" on a
/// dialog — are asked for by code like every other, and a code with no
/// words is shown as the code. The screens' words are checked above from
/// the surfaces; these are in the client's source, so they are read from
/// there: every `t("…")` with a code written out whole.
#[test]
fn every_word_the_client_asks_for_has_words_in_every_language() {
    use std::path::Path;
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src");
    let mut codes: BTreeSet<String> = BTreeSet::new();
    // The folders under it too: the shell and the components moved into
    // `shell/` and `components/` (spec 213), and a word asked for there is
    // asked for all the same.
    let mut files = Vec::new();
    let mut folders = vec![source];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("the client's source") {
            let path = entry.expect("a file").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    for path in files {
        let named = path.extension().and_then(|ext| ext.to_str());
        if !matches!(named, Some("ts" | "tsx")) {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("readable");
        for opening in ["t(\"", "t(`"] {
            for piece in text.split(opening).skip(1) {
                let Some(code) = piece.split(['"', '`']).next() else {
                    continue;
                };
                // A code, `shell.sign_out`: words of small letters joined by
                // dots. `split(".")` also ends in `t(`, and is not one.
                let whole = code.contains('.')
                    && code.split('.').all(|part| {
                        part.starts_with(|ch: char| ch.is_ascii_lowercase())
                            && part.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_')
                    });
                if whole {
                    codes.insert(code.to_string());
                }
            }
        }
    }
    assert!(
        codes.contains("shell.sign_out"),
        "the scan found none of the shell's words: {codes:?}"
    );
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let missing: Vec<&String> = codes
            .iter()
            .filter(|code| words.get(code.as_str()).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "{language} has no words for these, which the web client shows: {missing:#?}"
        );
    }
}

/// The low findings of the spec 148 audit, read from the client: a missing
/// kind falls back to a word, the line's values are text, a filter is named
/// by its field, the mode switch is disabled, every period including
/// tomorrow can be picked again, and a bar row can shrink at a phone width.
#[test]
fn the_blind_mode_lows_are_in_the_client() {
    use std::path::Path;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src");
    let helper = std::fs::read_to_string(root.join("helper.tsx")).expect("helper");
    let report = std::fs::read_to_string(root.join("report.tsx")).expect("report");
    assert!(
        helper.contains("t(\"helper.kind.record\")"),
        "a missing kind falls back to a translated word"
    );
    let switch = helper
        .split("role=\"switch\"")
        .nth(1)
        .expect("the mode switch");
    let opening = &switch[..switch.find('>').expect("the switch tag")];
    assert!(
        opening.contains("disabled"),
        "the mode switch is disabled, not only marked aria-disabled: {opening}"
    );
    assert!(
        !report.contains("aria-label={t(\"report.chip.change\")}"),
        "a filter chip is labelled by its field, not the generic change word"
    );
    assert!(
        report.contains("aria-label={t(chip().label)}"),
        "a filter chip's input is labelled by its field"
    );
    assert!(
        report.contains("sr-only"),
        "the line report has an accessible text of its values"
    );
    assert!(
        report.contains("min-w-0"),
        "a bar row can shrink instead of overflowing"
    );
    for period in xlarge_platform::report_run::PERIODS {
        assert!(
            report.contains(&format!("\"{period}\"")),
            "{period} is missing from the period select"
        );
    }
}
