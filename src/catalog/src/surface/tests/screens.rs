//! Fills, a screen's reads, record screens, activities and boards.

use super::*;

const REPORT: &str = r#"
surface = "invoice.sheet"
title = "invoice.title.invoice"

[[components]]
id = "root"
type = "Card"
title = "invoice.title.invoice"

[[components]]
id = "marks"
type = "Card"
parent = "root"
slot = "marks"
title = "invoice.title.marks"
"#;

const MARK: &str = r#"
surface = "hello.report_mark"
title = "hello.title.mark"
fills = "invoice.sheet#marks"

[[components]]
id = "root"
type = "Text"
code = "hello.mark"
"#;

#[test]
fn whose_control_it_is_stays_with_the_door() {
    let written = |only: &str| {
        format!(
            "{MARK}\n[[components]]\nid = \"send\"\ntype = \"Form\"\nparent = \"root\"\nsubmit = \"hello.send\"\nowner_only = {only}\n"
        )
    };
    let def = SurfaceDef::parse(&written("true")).expect("a screen");
    let sent = serde_json::to_string(&def.to_messages(serde_json::json!({}))).expect("it is sent");
    assert!(sent.contains("hello.send"), "{sent}");
    assert!(!sent.to_lowercase().contains("owner"), "{sent}");
    let refused = SurfaceDef::parse(&written("\"yes\""))
        .expect("a file")
        .validate()
        .expect_err("not a yes or no");
    assert!(refused.contains("owner_only"), "{refused}");
}

#[test]
fn a_path_into_the_data_is_camel_case_after_its_key() {
    let written = |path: &str| {
        format!(
            "surface = \"x.one\"\ntitle = \"x.title\"\n[query]\naction = \"x.one\"\nkey = \"job\"\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\ntitle = \"x.title\"\nsubtitle = \"{path}\"\n"
        )
    };
    let refused = SurfaceDef::parse(&written("/job/partner_name"))
        .expect("it parses")
        .validate()
        .expect_err("snake case past the key");
    assert!(refused.contains("/job/partnerName"), "{refused}");
    SurfaceDef::parse(&written("/job/partnerName"))
        .expect("it parses")
        .validate()
        .expect("camel case");
    SurfaceDef::parse(&written("/talk_about/count"))
        .expect("it parses")
        .validate()
        .expect("the screen's own key may have one");
}

#[test]
fn a_fill_hangs_from_the_slot_it_names_under_its_own_name() {
    let report = SurfaceDef::parse(REPORT).expect("the report");
    let mark = SurfaceDef::parse(MARK).expect("the mark");
    assert_eq!(mark.fills_into(), Some(("invoice.sheet", "marks")));
    assert_eq!(report.fills_into(), None);

    let filled = report.clone().with_fill(&mark).expect("filled");
    filled
        .validate()
        .expect("still one root, every parent there");
    let hung = filled
        .components
        .iter()
        .find(|component| component.id == "hello_report_mark__root")
        .expect("the mark, under its module's name");
    assert_eq!(hung.parent.as_deref(), Some("marks"));
    assert_eq!(filled.components.len(), report.components.len() + 1);

    // A slot the screen does not have is refused by name, not dropped.
    let nowhere = SurfaceDef::parse(&MARK.replace("#marks", "#signatures")).expect("a fill");
    let refused = report.with_fill(&nowhere).expect_err("no such slot");
    assert!(refused.contains("signatures"), "{refused}");
}

/// A screen's further reads are checked like its query: the actions they
/// name, and that a table reads rows from where one of them lands. A fill
/// brings its reads into the screen it hangs in.
#[test]
fn a_screens_reads_are_checked_and_a_fill_brings_its_own() {
    let invoice = r#"
surface = "invoice.invoice"
title = "invoice.title.invoice"
about = "invoice"

[query]
action = "invoice.history"
key = "history"

[[reads]]
action = "invoice.get"
key = "invoice"
about = "id"

[[components]]
id = "root"
type = "Card"
title = "invoice.title.invoice"
heading = "/invoice/number"

[[components]]
id = "analytic"
type = "Card"
parent = "root"
slot = "analytic"
title = "invoice.title.analytic"

[[components]]
id = "chain"
type = "Table"
parent = "root"
rows = "/history"
"#;
    let analytic = r#"
surface = "accounting.invoice_analytic"
title = "accounting.title.invoice_analytic"
fills = "invoice.invoice#analytic"

[[reads]]
action = "accounting.analytic_of_invoice"
key = "analytic"
about = "invoice"

[[components]]
id = "root"
type = "Table"
rows = "/analytic"
"#;
    let host = SurfaceDef::parse(invoice).expect("parses");
    host.validate().expect("a screen with a query and a read");
    assert!(host.references().contains(&"invoice.get".to_string()));
    assert_eq!(host.reads[0].about.as_deref(), Some("id"));

    let fill = SurfaceDef::parse(analytic).expect("parses");
    let filled = host.with_fill(&fill).expect("fits its slot");
    filled
        .validate()
        .expect("the fill's table reads where its own read lands");
    let keys: Vec<&str> = filled.reads.iter().map(QueryDef::key).collect();
    assert_eq!(keys, ["invoice", "analytic"]);
    assert!(
        filled
            .references()
            .contains(&"accounting.analytic_of_invoice".to_string())
    );

    // And the root carries the screen's title for the page, whatever the
    // root is, unless it names one of its own.
    let root = components_of(&filled)
        .into_iter()
        .find(|component| component.id == "root")
        .expect("the root");
    assert_eq!(root.properties["pageTitle"], "invoice.title.invoice");
}

/// What is offered on a record's screen follows what the screen read, and
/// a change to the record carries the version it was read at (spec 009).
#[test]
fn what_a_record_screen_offers_and_sends_is_read_from_the_record() {
    let screen = |extra: &str| {
        format!(
            "surface = \"x.one\"\ntitle = \"x.title\"\nabout = \"id\"\n\
                 [query]\naction = \"x.get\"\nkey = \"one\"\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\n\
                 [[components]]\nid = \"leave\"\ntype = \"Form\"\nparent = \"root\"\n\
                 submit = \"x.leave\"\n{extra}\n"
        )
    };
    let good = SurfaceDef::parse(&screen(
        "version = \"/one/version\"\nunless = \"/one/archived\"",
    ))
    .expect("parses");
    good.validate()
        .expect("a form that sends the version, offered while it applies");
    let form = components_of(&good)
        .into_iter()
        .find(|component| component.id == "leave")
        .expect("the form");
    // Both read what the screen read, and say so as A2UI does (spec 208).
    assert_eq!(
        form.properties["version"],
        serde_json::json!({ "@path": "/one/version" })
    );
    assert_eq!(
        form.properties["unless"],
        serde_json::json!({ "@path": "/one/archived" })
    );

    for (extra, says) in [
        ("when = \"archived\"", "a path into what the screen read"),
        ("unless = true", "a path into what the screen read"),
        ("version = \"version\"", "a path into what the screen read"),
    ] {
        let complaint = refused(&screen(extra));
        assert!(complaint.contains(says), "{extra}: {complaint}");
    }
    let text = "surface = \"x.one\"\ntitle = \"x.title\"\n\
                    [[components]]\nid = \"root\"\ntype = \"Card\"\n\
                    [[components]]\nid = \"said\"\ntype = \"Text\"\nparent = \"root\"\n\
                    code = \"x.said\"\nversion = \"/one/version\"\n";
    assert!(refused(text).contains("not a form, a button or an arranged list"));
}

#[test]
fn a_component_outside_the_catalog_is_refused_before_a_browser_sees_it() {
    let def = SurfaceDef::parse(
        r#"
            surface = "x.list"
            title = "x"
            [[components]]
            id = "root"
            type = "Hologram"
            "#,
    )
    .unwrap();
    let err = def.validate().expect_err("must be refused");
    assert!(err.contains("Hologram"), "{err}");
}

#[test]
fn a_missing_parent_is_refused() {
    let def = SurfaceDef::parse(
        r#"
            surface = "x.list"
            title = "x"
            [[components]]
            id = "root"
            type = "Card"
            [[components]]
            id = "lost"
            type = "Text"
            parent = "nowhere"
            "#,
    )
    .unwrap();
    assert!(
        def.validate().is_err(),
        "a component cannot hang from nothing"
    );
}

/// A picture reads the attachment id it shows from the data model, never
/// from the screen (2026-09-29, the first screen to show one).
#[test]
fn an_image_reads_its_picture_from_the_data_model() {
    let shown = SurfaceDef::parse(
        r#"
surface = "shop.card"
title = "shop.title.card"
profile = "full"
about = "id"

[query]
action = "shop.get"
key = "shop"

[[components]]
id = "root"
type = "Card"
title = "shop.title.card"

[[components]]
id = "pictures"
type = "Image"
parent = "root"
src = "/shop/photos"
label = "shop.field.photos"
"#,
    )
    .expect("parses");
    shown.validate().expect("a picture from the data model");

    let literal = SurfaceDef::parse(
        r#"
surface = "shop.card"
title = "shop.title.card"
profile = "full"

[[components]]
id = "root"
type = "Image"
src = "01JXYZ000000000000000000FILE"
"#,
    )
    .expect("parses");
    let refused = literal
        .validate()
        .expect_err("an id written into the screen");
    assert!(
        refused.contains("Image") && refused.contains("src"),
        "{refused}"
    );
}

/// Every screen about one record gains the activities panel from the
/// catalog, including one that keeps no history (a CRM lead). A list and
/// an activity screen do not.
#[test]
fn a_record_screen_gains_an_activities_panel_without_the_module_writing_it() {
    let lead = SurfaceDef::parse(
        "surface = \"crm.lead\"\ntitle = \"x.title\"\nabout = \"id\"\n\
             [query]\naction = \"crm.lead\"\nkey = \"lead\"\n\
             [[components]]\nid = \"root\"\ntype = \"Card\"\n",
    )
    .expect("parses")
    .with_activities();
    lead.validate().expect("the panel is a real table");
    let read = lead
        .reads
        .iter()
        .find(|read| read.action == "activities.of")
        .expect("the read");
    assert_eq!(read.key(), "recordActivities");
    assert_eq!(read.about.as_deref(), Some("id"));
    assert_eq!(
        read.with
            .as_ref()
            .and_then(|with| with.get("table"))
            .and_then(|value| value.as_str()),
        Some("crm.lead")
    );
    let table = lead
        .components
        .iter()
        .find(|component| component.id == RECORD_ACTIVITIES_LIST)
        .expect("the table");
    assert_eq!(table.properties["rows"].as_str(), Some("/recordActivities"));
    assert_eq!(
        table.properties["row_action"].as_str(),
        Some("screen:activities.one")
    );
    assert_eq!(table.parent.as_deref(), Some(RECORD_ACTIVITIES));

    let list = SurfaceDef::parse(
        "surface = \"crm.leads\"\ntitle = \"x.title\"\n\
             [query]\naction = \"crm.leads\"\n\
             [[components]]\nid = \"root\"\ntype = \"Card\"\n",
    )
    .expect("parses")
    .with_activities();
    assert!(list.reads.iter().all(|read| read.action != "activities.of"));

    let one = SurfaceDef::parse(
        "surface = \"activities.one\"\ntitle = \"x.title\"\nabout = \"id\"\n\
             [query]\naction = \"activities.one\"\n\
             [[components]]\nid = \"root\"\ntype = \"Card\"\n",
    )
    .expect("parses")
    .with_activities();
    assert!(one.reads.iter().all(|read| read.action != "activities.of"));

    let partner = SurfaceDef::parse(
        "surface = \"partners.detail\"\ntitle = \"x.title\"\nabout = \"id\"\n\
             [query]\naction = \"partners.get\"\nkey = \"partner\"\n\
             [[reads]]\naction = \"audit.history\"\nabout = \"id\"\n\
             with = { kind = \"partner\" }\n\
             [[components]]\nid = \"root\"\ntype = \"Card\"\n",
    )
    .expect("parses")
    .with_activities();
    let kind = partner
        .reads
        .iter()
        .find(|read| read.action == "activities.of")
        .and_then(|read| read.with.as_ref())
        .and_then(|with| with.get("table"))
        .and_then(|value| value.as_str());
    assert_eq!(kind, Some("partner"));
}

/// Cards grouped by a field, moved by the record's own action (spec 178).
#[test]
fn a_table_may_group_its_cards_by_a_field() {
    let board = |extra: &str| {
        format!(
            "surface = \"x.list\"\ntitle = \"x.title\"\n\
                 [query]\naction = \"x.list\"\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\ntitle = \"x.title\"\n\
                 [[components]]\nid = \"table\"\ntype = \"Table\"\nparent = \"root\"\n\
                 rows = \"/x\"\n{extra}\n"
        )
    };
    let plain = SurfaceDef::parse(&board("")).expect("parses");
    plain.validate().expect("a table with no board");

    let good = SurfaceDef::parse(&board(
        "group = \"stage_name\"\nmove = \"crm.move\"\nmove_field = \"stage\"\n\
             card = \"title\"\ngroup_label = \"stage_name\"\n\
             group_prefix = \"crm.stage.\"\n\
             group_options = [\"todo\", \"in_progress\"]\n\
             group_columns = \"/leadStages\"",
    ))
    .expect("parses");
    good.validate().expect("a board");
    assert!(good.references().contains(&"crm.move".to_string()));

    let messages = good.to_messages(serde_json::Value::Null);
    let table = messages
        .iter()
        .find_map(|message| match message {
            ServerMessage::UpdateComponents { components, .. } => {
                components.iter().find(|component| component.id == "table")
            }
            _ => None,
        })
        .expect("the table");
    assert_eq!(
        table.properties.get("group").and_then(|v| v.as_str()),
        Some("stageName")
    );
    assert_eq!(
        table.properties.get("groupLabel").and_then(|v| v.as_str()),
        Some("stageName")
    );
    assert_eq!(
        table.properties.get("move").and_then(|v| v.as_str()),
        Some("crm.move"),
        "the action is not camel-cased"
    );
    assert_eq!(
        table.properties.get("groupPrefix").and_then(|v| v.as_str()),
        Some("crm.stage.")
    );
    assert_eq!(
        table
            .properties
            .get("groupOptions")
            .and_then(|v| v.as_array()),
        Some(&vec![
            serde_json::Value::String("todo".into()),
            serde_json::Value::String("in_progress".into()),
        ])
    );

    for bad in [
        "group = \"Stage\"",
        "group = \"stage name\"",
        "move = \"crm.move\"",
        "group = \"stage\"\nmove = \"screen:crm.lead\"",
        "group = \"stage\"\nmove = \"notanaction\"",
        "group = \"stage\"\ngroup_columns = \"leadStages\"",
        "group = \"stage\"\ngroup_columns = \"/stages/stage_id\"",
    ] {
        let complaint = refused(&board(bad));
        assert!(
            complaint.contains("table") || complaint.contains("group"),
            "{bad}: {complaint}"
        );
    }
}

/// A list that shows a stage or a state is a board. The drag is the form
/// that writes that field of the list, at the version the screen read.
#[test]
fn a_list_with_a_stage_or_a_state_is_a_board() {
    let text = r#"
surface = "x.list"
title = "x.title"
[query]
action = "x.list"
key = "items"
[[reads]]
action = "x.other"
key = "other"
[[components]]
id = "root"
type = "Card"
title = "x.title"
[[components]]
id = "filter"
type = "Form"
parent = "root"
filters = "table"
submit = "x.list"
[[components]]
id = "filter_state"
type = "Field"
parent = "filter"
field = "state"
label = "x.field.state"
input = "text"
[[components]]
id = "earlier"
type = "Form"
parent = "root"
submit = "x.set_stage"
version = "/items/version"
[[components]]
id = "earlier_stage"
type = "Field"
parent = "earlier"
field = "stage"
label = "x.field.stage"
input = "text"
[[components]]
id = "later"
type = "Form"
parent = "root"
submit = "x.set_stage_again"
version = "/items/version"
[[components]]
id = "later_stage"
type = "Field"
parent = "later"
field = "stage"
label = "x.field.stage"
input = "text"
[[components]]
id = "fresh"
type = "Form"
parent = "root"
submit = "x.create"
[[components]]
id = "fresh_state"
type = "Field"
parent = "fresh"
field = "state"
label = "x.field.state"
input = "text"
[[components]]
id = "table"
type = "Table"
parent = "root"
rows = "/items"
[[components.columns]]
field = "name"
label = "x.field.name"
[[components.columns]]
field = "stage_name"
label = "x.field.stage"
[[components.columns]]
field = "state"
label = "x.field.state"
enum_prefix = "x.state."
tones = { open = "info", done = "success" }
[[components.columns]]
field = "stage"
label = "x.field.stage"
enum_prefix = "x.stage."
tones = { new = "neutral", in_progress = "info" }
[[components]]
id = "other"
type = "Table"
parent = "root"
rows = "/other"
[[components.columns]]
field = "state"
label = "x.field.state"
enum_prefix = "x.state."
"#;
    let mut listed = SurfaceDef::parse(text).expect("parses");
    listed.infer_boards();
    listed.validate().expect("an inferred board still checks");
    let table = listed
        .components
        .iter()
        .find(|component| component.id == "table")
        .expect("the list");
    assert_eq!(table.properties["group"].as_str(), Some("stage"));
    assert_eq!(table.properties["group_prefix"].as_str(), Some("x.stage."));
    assert_eq!(
        table.properties["group_options"].as_array().map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .collect::<Vec<_>>()
        }),
        Some(vec!["in_progress", "new"])
    );
    assert_eq!(table.properties["move"].as_str(), Some("x.set_stage"));
    assert_eq!(table.properties["move_field"].as_str(), Some("stage"));
    // The board was inferred from a state, so the rows open first: only an
    // authored group sets `board_first` (spec 178).
    assert!(
        table.properties.get("board_first").is_none(),
        "an inferred board opens as rows"
    );
    let other = listed
        .components
        .iter()
        .find(|component| component.id == "other")
        .expect("another record's list");
    assert_eq!(other.properties["group"].as_str(), Some("state"));
    assert!(other.properties.get("move").is_none());

    let messages = listed.to_messages(serde_json::Value::Null);
    let wire = messages
        .iter()
        .find_map(|message| match message {
            ServerMessage::UpdateComponents { components, .. } => {
                components.iter().find(|component| component.id == "table")
            }
            _ => None,
        })
        .expect("the table on the wire");
    assert_eq!(wire.properties["group"].as_str(), Some("stage"));
    assert_eq!(wire.properties["move"].as_str(), Some("x.set_stage"));
    assert!(
        wire.properties.get("boardFirst").is_none(),
        "the client opens an inferred board as rows"
    );
    wire.properties.get("move").expect("still there");
    // Building the messages does not put a drag back once it was taken off.
    listed
        .components
        .iter_mut()
        .find(|component| component.id == "table")
        .expect("the list")
        .properties
        .remove("move");
    let again = listed.to_messages(serde_json::Value::Null);
    let stripped = again.iter().find_map(|message| match message {
        ServerMessage::UpdateComponents { components, .. } => components
            .iter()
            .find(|component| component.id == "table")
            .and_then(|component| component.properties.get("move")),
        _ => None,
    });
    assert!(stripped.is_none());

    let mut only_state = SurfaceDef::parse(
        r#"
surface = "x.list"
title = "x.title"
[query]
action = "x.list"
key = "items"
[[components]]
id = "root"
type = "Card"
title = "x.title"
[[components]]
id = "table"
type = "Table"
parent = "root"
rows = "/items"
group = "lane"
[[components.columns]]
field = "state"
label = "x.field.state"
enum_prefix = "x.state."
tones = { open = "info", "Not a word" = "danger" }
"#,
    )
    .expect("parses");
    only_state.infer_boards();
    let kept = only_state
        .components
        .iter()
        .find(|component| component.id == "table")
        .expect("the list");
    assert_eq!(kept.properties["group"].as_str(), Some("lane"));
    assert_eq!(
        kept.properties["board_first"].as_bool(),
        Some(true),
        "a group the surface wrote opens as a board"
    );
    assert!(kept.properties.get("group_options").is_none());
    assert!(kept.properties.get("move").is_none());

    let written = only_state.to_messages(serde_json::Value::Null);
    let card = written
        .iter()
        .find_map(|message| match message {
            ServerMessage::UpdateComponents { components, .. } => components
                .iter()
                .find(|component| component.id == "table")
                .and_then(|component| component.properties.get("boardFirst")),
            _ => None,
        })
        .expect("the client is told to open the board first");
    assert_eq!(card.as_bool(), Some(true));
}
