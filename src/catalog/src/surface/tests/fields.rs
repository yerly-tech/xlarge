//! Boxes, record pickers and values corrected in place.

use super::*;

#[test]
fn a_field_that_does_not_say_what_it_asks_for_is_refused() {
    // It used to be a text box whatever it was for, and nobody was told.
    let complaint = refused(&form(""));
    assert!(
        complaint.contains("does not say what it asks for"),
        "{complaint}"
    );
    SurfaceDef::parse(&form(r#"input = "text""#))
        .expect("parses")
        .validate()
        .expect("a field that says what it is");
}

#[test]
fn a_check_the_catalog_does_not_define_is_refused() {
    // A misspelled check was not a check, and nothing said so.
    let complaint = refused(&form("input = \"text\"\nchecks = [\"requird\"]"));
    assert!(complaint.contains("requird"), "{complaint}");
    assert!(complaint.contains("does not define"), "{complaint}");
    let complaint = refused(&form("input = \"text\"\nchecks = \"required\""));
    assert!(complaint.contains("a list of names"), "{complaint}");
    SurfaceDef::parse(&form(
        "input = \"email\"\nchecks = [\"required\", \"email\"]",
    ))
    .expect("parses")
    .validate()
    .expect("the checks the catalog has");
}

#[test]
fn a_draft_is_offered_only_on_a_box_that_holds_text() {
    let complaint = refused(&form("input = \"number\"\ndraft = true"));
    assert!(complaint.contains("not on 'number'"), "{complaint}");
    let complaint = refused(&form("input = \"note\"\ndraft = \"yes\""));
    assert!(
        complaint.contains("`draft = true` or nothing"),
        "{complaint}"
    );
    for good in [
        "input = \"note\"\ndraft = true",
        "input = \"text\"\ndraft = true",
    ] {
        SurfaceDef::parse(&form(good))
            .expect("parses")
            .validate()
            .expect(good);
    }
}

#[test]
fn a_box_is_filled_by_a_password_manager_only_with_what_fits_it() {
    let complaint = refused(&form("input = \"text\"\nautofill = \"credit-card\""));
    assert!(complaint.contains("credit-card"), "{complaint}");
    assert!(complaint.contains("does not define"), "{complaint}");
    let complaint = refused(&form("input = \"text\"\nautofill = [\"username\"]"));
    assert!(complaint.contains("one name from"), "{complaint}");
    // The person's own password into a box that shows what is typed, or a
    // code into a password box: the wrong thing, where nobody looks.
    let complaint = refused(&form("input = \"text\"\nautofill = \"current-password\""));
    assert!(complaint.contains("not on 'text'"), "{complaint}");
    let complaint = refused(&form("input = \"password\"\nautofill = \"one-time-code\""));
    assert!(complaint.contains("not on 'password'"), "{complaint}");
    for good in [
        "input = \"email\"\nautofill = \"username\"",
        "input = \"password\"\nautofill = \"current-password\"",
        "input = \"password\"\nautofill = \"new-password\"",
        "input = \"text\"\nautofill = \"one-time-code\"",
    ] {
        SurfaceDef::parse(&form(good))
            .expect("parses")
            .validate()
            .unwrap_or_else(|complaint| panic!("{good}: {complaint}"));
    }
}

#[test]
fn an_input_the_catalog_does_not_define_is_refused() {
    let complaint = refused(&form(r#"input = "colour-wheel""#));
    assert!(complaint.contains("colour-wheel"), "{complaint}");
    assert!(
        complaint.contains("does not define"),
        "the refusal must say why: {complaint}"
    );
}

/// A field may name a help article (spec 153). The shape is checked here;
/// that the id exists is `just module check`.
#[test]
fn a_field_article_id_is_a_module_slug() {
    let complaint = refused(&form("input = \"text\"\narticle = \"no such\""));
    assert!(
        complaint.contains("article id is `module.slug`"),
        "{complaint}"
    );
    let complaint = refused(&form("input = \"text\"\narticle = 3"));
    assert!(
        complaint.contains("article id is `module.slug`"),
        "{complaint}"
    );
    SurfaceDef::parse(&form("input = \"text\"\narticle = \"partners.create\""))
        .expect("parses")
        .validate()
        .expect("a well-shaped article id");
}

#[test]
fn a_record_picker_says_where_the_rows_come_from_and_that_name_is_checked() {
    let complaint = refused(&form(r#"input = "record""#));
    assert!(complaint.contains("from where"), "{complaint}");

    let half = form("input = \"record\"\n            from = \"uom.list\"");
    let complaint = refused(&half);
    assert!(complaint.contains("what to show"), "{complaint}");

    let shown =
        form("input = \"record\"\n            from = \"uom.list\"\n            show = \"code\"");
    let complaint = refused(&shown);
    assert!(complaint.contains("what to store"), "{complaint}");

    let good = form(
        "input = \"record\"\n            from = \"uom.list\"\n            show = \"code\"\n            value = \"code\"",
    );
    let def = SurfaceDef::parse(&good).expect("parses");
    def.validate().expect("a picker that says where and what");
    assert!(
        def.references().contains(&"uom.list".to_string()),
        "a picker's list action must be checked like every other action a screen names, \
             or a picker over a module nobody built is an empty dropdown rather than a \
             failing test"
    );

    // And the server can find it, so the rows are there before the screen is.
    let pickers = def.pickers();
    assert_eq!(pickers.len(), 1);
    assert_eq!(pickers[0].id, "one");
    assert_eq!(pickers[0].from, "uom.list");
    assert_eq!(
        pickers[0].key, "uom.list",
        "a picker's rows land under the whole action, not under its module"
    );
}

#[test]
fn a_multi_record_picker_is_filled_and_checked_like_a_single_record_picker() {
    let text = form(
        "input = \"records\"\n            from = \"sales.orders\"\n            show = \"code\"\n            value = \"id\"",
    );
    let def = SurfaceDef::parse(&text).expect("parses");
    def.validate().expect("a multi-record picker");
    assert!(def.references().contains(&"sales.orders".to_string()));
    assert_eq!(def.pickers().len(), 1);
    assert_eq!(def.pickers()[0].from, "sales.orders");
}

#[test]
fn a_surface_hangs_from_a_root_with_an_identifier_for_an_id() {
    // A2UI 1.0 draws a surface from the component called `root`, and a
    // component id is an identifier (spec 208).
    let screen = |root: &str, child: &str| {
        format!(
            "surface = \"x.one\"\ntitle = \"x.title\"\n\n[[components]]\nid = \"{root}\"\n\
                 type = \"Card\"\n\n[[components]]\nid = \"{child}\"\ntype = \"Text\"\n\
                 parent = \"{root}\"\ncode = \"x.said\"\n"
        )
    };
    let ok = SurfaceDef::parse(&screen("root", "said_1")).expect("parses");
    ok.validate()
        .expect("a root called root, a child with a plain id");
    let misnamed = SurfaceDef::parse(&screen("card", "said")).expect("parses");
    let err = misnamed.validate().expect_err("a root called card");
    assert!(err.contains("'card'"), "{err}");
    let dashed = SurfaceDef::parse(&screen("root", "on-hand")).expect("parses");
    let err = dashed.validate().expect_err("an id with a dash");
    assert!(err.contains("'on-hand'"), "{err}");
    assert_eq!(
        fill_id("accounting.receivables", "root"),
        "accounting_receivables__root"
    );
    assert_eq!(fill_id("auth.sign-in", "x"), "auth_sign_in__x");
}

/// Two pickers on one screen over two lists get two dropdowns.
///
/// They used to get one. The key was the module, so a screen picking a lot
/// and a location — both of `stock` — asked for the same place in the data
/// model; the server's fill loop skips a key it has already filled, so the
/// second action never ran and both selects read the first one's rows. No
/// refusal, no empty dropdown, nothing to see: one list of lots labelled
/// "location", and a save refused for a reason nobody could read off the
/// screen — or not refused, because both are strings.
#[test]
fn two_pickers_of_one_module_do_not_share_a_dropdown() {
    let text = r#"
surface = "stock.move"
title = "screen.stock.move"

[[components]]
id = "root"
type = "Form"
submit = "stock.move"

[[components]]
id = "lot"
type = "Field"
parent = "root"
label = "field.lot"
field = "lot"
input = "record"
from = "stock.lots"
show = "code"
value = "code"

[[components]]
id = "where"
type = "Field"
parent = "root"
label = "field.location"
field = "location"
input = "record"
from = "stock.locations"
show = "code"
value = "code"
"#;
    let def = SurfaceDef::parse(text).expect("parses");
    def.validate().expect("two pickers are not an error");

    let pickers = def.pickers();
    assert_eq!(pickers.len(), 2);
    let keys: Vec<&str> = pickers.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        ["stock.lots", "stock.locations"],
        "each picker reads its own action's rows; sharing a key is how one \
             dropdown ends up drawn twice under two labels"
    );
    assert_ne!(
        pickers[0].key, pickers[1].key,
        "the fill loop skips a key it has already filled, so two pickers sharing one \
             key means the second action is never called"
    );
}

/// A card whose values are corrected where they are shown (spec 009).
fn card(detail: &str, row: &str) -> String {
    format!(
        r#"
surface = "employees.card"
title = "employees.title.card"
about = "id"

[query]
action = "employees.get"
key = "employee"

[[components]]
id = "root"
type = "Card"

[[components]]
id = "card"
type = "{detail}"
parent = "root"
record = "/employee"
update = "employees.update"
rows = [
  {{ field = "name", label = "employees.field.name", edit = {{ input = "text", checks = ["required"] }} }},
  {row},
]
"#
    )
}

#[test]
fn a_value_is_corrected_in_the_box_a_form_would_ask_for_it_in() {
    let department = r#"{ field = "department_name", label = "employees.field.department", edit = { field = "department", input = "record", from = "departments.list", show = "name", value = "code" } }"#;
    let def = SurfaceDef::parse(&card("Detail", department)).expect("parses");
    def.validate()
        .expect("a detail whose rows say how they are corrected");

    // The action it saves through and the list its picker offers are
    // checked like every other name the screen has, and the picker is
    // filled before the screen goes out.
    let names = def.references();
    assert!(names.contains(&"employees.update".to_string()), "{names:?}");
    assert!(names.contains(&"departments.list".to_string()), "{names:?}");
    let pickers = def.pickers();
    assert_eq!(pickers.len(), 1);
    assert_eq!(pickers[0].from, "departments.list");

    // On the wire the names of data are the rows' own spelling.
    let detail = components_of(&def)
        .into_iter()
        .find(|component| component.id == "card")
        .expect("the detail");
    assert_eq!(detail.properties["update"], "employees.update");
    let rows = detail.properties["rows"].as_array().expect("rows");
    assert_eq!(rows[1]["field"], "departmentName");
    assert_eq!(rows[1]["edit"]["field"], "department");
    assert_eq!(rows[1]["edit"]["show"], "name");
    assert_eq!(rows[1]["edit"]["value"], "code");
    let with = |row: &str| card("Detail", row);
    let snake = r#"{ field = "hired_at", label = "x.hired", edit = { field = "hired_at", input = "date" } }"#;
    let def = SurfaceDef::parse(&with(snake)).expect("parses");
    let detail = components_of(&def)
        .into_iter()
        .find(|component| component.id == "card")
        .expect("the detail");
    assert_eq!(detail.properties["rows"][1]["edit"]["field"], "hiredAt");
    let choice = r#"{ field = "collar", label = "x.collar", edit = { input = "choice", options = ["white", "in_between"], option_prefix = "x.collar." } }"#;
    let def = SurfaceDef::parse(&with(choice)).expect("parses");
    def.validate().expect("a choice");
    let detail = components_of(&def)
        .into_iter()
        .find(|component| component.id == "card")
        .expect("the detail");
    assert_eq!(
        detail.properties["rows"][1]["edit"]["options"][1], "in_between",
        "a choice's values are stored values and cross as written"
    );
    assert_eq!(
        detail.properties["rows"][1]["edit"]["optionPrefix"],
        "x.collar."
    );
}

#[test]
fn a_value_corrected_in_place_says_how_and_where_it_is_saved() {
    let plain = r#"{ field = "phone", label = "employees.field.phone" }"#;
    // No action to save through: a click that goes nowhere.
    let complaint = refused(&card("Detail", plain).replace("update = \"employees.update\"\n", ""));
    assert!(complaint.contains("names no action"), "{complaint}");
    // A screen rather than an action, and an action on anything but a detail.
    let complaint = refused(&card("Detail", plain).replace(
        "update = \"employees.update\"",
        "update = \"screen:employees.form\"",
    ));
    assert!(complaint.contains("update"), "{complaint}");
    // A list is for finding.
    let listed = r#"
surface = "x.list"
title = "x.title"
[query]
action = "x.list"
[[components]]
id = "root"
type = "Card"
[[components]]
id = "table"
type = "Table"
parent = "root"
rows = "/x"
[[components.columns]]
field = "name"
label = "x.name"
edit = { input = "text" }
"#;
    assert!(refused(listed).contains("in a list"));
    // The box is a form's box, held to the same words.
    for (row, says) in [
        (
            r#"{ field = "phone", label = "x.phone", edit = { checks = ["required"] } }"#,
            "does not say what it asks for",
        ),
        (
            r#"{ field = "phone", label = "x.phone", edit = { input = "telepathy" } }"#,
            "telepathy",
        ),
        (
            r#"{ field = "phone", label = "x.phone", edit = { input = "text", checks = ["requird"] } }"#,
            "requird",
        ),
        (
            r#"{ field = "boss", label = "x.boss", edit = { input = "record", from = "employees.list", show = "name" } }"#,
            "what to store",
        ),
        (
            r#"{ field = "secret", label = "x.secret", edit = { input = "password" } }"#,
            "password box",
        ),
        (
            r#"{ field = "phone", label = "x.phone", edit = true }"#,
            "the box it is corrected in",
        ),
        (
            r#"{ field = "phone", label = "x.phone", edit = { input = "text", field = 3 } }"#,
            "the name the action takes",
        ),
    ] {
        let complaint = refused(&card("Detail", row));
        assert!(complaint.contains(says), "{row}: {complaint}");
    }
}

/// A form may take its boxes from a read: the read lists one
/// `{ name, label, input, example, checks }` per box, and the client draws a
/// `Field` for each.
#[test]
fn a_form_takes_its_boxes_from_a_read_on_the_screen() {
    let screen = |boxes: &str| {
        format!(
            r#"
surface = "lab.formula"
title = "lab.title.formula"

[[reads]]
action = "lab.formula_inputs"
key = "inputs"

[[components]]
id = "root"
type = "Form"
submit = "lab.formula_save"
boxes = "{boxes}"
"#
        )
    };
    let def = SurfaceDef::parse(&screen("/inputs")).expect("parses");
    def.validate().expect("boxes from the read");
    let root = components_of(&def)
        .into_iter()
        .find(|component| component.id == "root")
        .expect("the form");
    assert_eq!(
        root.properties["boxes"],
        serde_json::json!({ "@path": "/inputs" }),
        "a form names the read as a path into the data model"
    );
    let grouped = format!("{}\nboxes_field = 'readings'", screen("/inputs"));
    let def = SurfaceDef::parse(&grouped).unwrap();
    def.validate().unwrap();
    assert_eq!(components_of(&def)[0].properties["boxesField"], "readings");
    assert!(
        refused(&grouped.replace("boxes_field = 'readings'", "boxes_field = ''"))
            .contains("field name")
    );
    let complaint = refused(&screen("/nowhere"));
    assert!(complaint.contains("fills only"), "{complaint}");
    assert!(complaint.contains("/nowhere"), "{complaint}");

    let not_a_form = r#"
surface = "lab.card"
title = "lab.title.card"
[[components]]
id = "root"
type = "Card"
boxes = "/inputs"
"#;
    let complaint = refused(not_a_form);
    assert!(complaint.contains("only a form"), "{complaint}");
}

#[test]
fn numbered_choices_keep_one_dialog_and_one_value() {
    let screen = SurfaceDef::parse(
        r#"
surface = "shop.order"
title = "shop.order"
[[components]]
id = "root"
type = "Card"
[[components]]
id = "finish"
parent = "root"
type = "Form"
when = "/order/available"
version = "/order/version"
submit = "shop.finish"
submit_label = "shop.finish"
dialog = true
[[components]]
id = "line"
type = "Field"
parent = "finish"
field = "line"
label = "shop.line"
input = "choice"
options_at = "/order/available"
checks = ["required"]
[[components]]
id = "value"
parent = "finish"
type = "Field"
field = "amount"
label = "shop.amount"
input = "decimal"
"#,
    )
    .expect("valid screen fixture");
    for values in [serde_json::json!([]), serde_json::json!([2, 5])] {
        let messages =
            screen.to_messages(serde_json::json!({"order":{"available":values,"version":7}}));
        let crate::ServerMessage::UpdateComponents { components, .. } = &messages[1] else {
            panic!("components")
        };
        let forms: Vec<_> = components
            .iter()
            .filter(|c| c.component_type == "Form")
            .collect();
        assert_eq!(forms.len(), 1);
        assert_eq!(forms[0].properties["dialog"], true);
        assert_eq!(
            forms[0].properties["children"],
            serde_json::json!(["line", "value"])
        );
        assert_eq!(forms[0].properties["version"]["@path"], "/order/version");
    }
}
