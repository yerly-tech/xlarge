//! Formats, charts, tables, tones and the other shapes a component carries.

use super::*;

const LIST: &str = r#"
        surface = "partners.list"
        title = "partners.title.list"

        [query]
        action = "partners.list"
        page_size = 50

        [[components]]
        id = "root"
        type = "Card"
        title = "partners.title.list"

        [[components]]
        id = "table"
        type = "Table"
        parent = "root"
        rows = "/partners"
        row_action = "screen:partners.detail"

        [[components.columns]]
        field = "code"
        label = "partners.field.code"
    "#;

/// A component's own format is checked, not only a column's.
///
/// The loop read `columns` and `rows`, the two array properties, and a
/// `Metric` does not have either: it carries its format as a plain property
/// the renderer reads directly. So the one component whose whole job is to
/// show a single number was the one component whose format nobody checked,
/// and `format = "decimel"` validated green, reached the browser, fell
/// through the renderer's default and printed `1000.000000` to a person —
/// the regression this function was written to close, arriving by the door
/// it left open.
/// A chart is one of the kinds the client draws, of points read from the
/// data model; a metric's change is read from it too and says which way
/// is good with one of two words (spec 038).
#[test]
fn a_chart_and_a_change_are_checked() {
    let screen = |extra: &str| {
        format!(
            r#"
surface = "shell.dashboard"
title = "shell.title.dashboard"

[[components]]
id = "root"
type = "Card"

[[components]]
id = "drawn"
parent = "root"
{extra}
"#
        )
    };
    let good = screen("type = \"Chart\"\nkind = \"donut\"\ndata = \"/figures/byState\"");
    SurfaceDef::parse(&good)
        .expect("parses")
        .validate()
        .expect("a donut of points in the data model");
    for (extra, says) in [
        ("type = \"Chart\"\nkind = \"pie\"\ndata = \"/x\"", "'pie'"),
        ("type = \"Chart\"\ndata = \"/x\"", "kind"),
        (
            "type = \"Chart\"\nkind = \"line\"\ndata = \"byDay\"",
            "data",
        ),
        (
            "type = \"Metric\"\nlabel = \"m\"\nvalue = \"/v\"\nchange = \"7\"",
            "change",
        ),
        (
            "type = \"Metric\"\nlabel = \"m\"\nvalue = \"/v\"\nbetter = \"sideways\"",
            "'sideways'",
        ),
    ] {
        let complaint = refused(&screen(extra));
        assert!(complaint.contains(says), "{extra}: {complaint}");
    }
}

/// A screen read for a period opens on one the catalog names, and is
/// about no record besides (spec 038).
#[test]
fn a_screen_read_for_a_period_opens_on_one_the_catalog_names() {
    let screen = |head: &str| {
        format!(
            r#"
surface = "accounting.profitability"
title = "t"
{head}

[[components]]
id = "root"
type = "Card"
"#
        )
    };
    SurfaceDef::parse(&screen("period = \"this_month\""))
        .expect("parses")
        .validate()
        .expect("this month");
    for head in [
        "period = \"fortnight\"",
        "period = \"between\"",
        "period = \"today\"\nabout = \"id\"",
    ] {
        assert!(refused(&screen(head)).contains("period"), "{head}");
    }
}

/// An arranged list says where its items are, where its draft goes and
/// how it is kept; a preview draws a printed page of fields edited on its
/// own screen (spec 038).
#[test]
fn an_arranged_list_and_its_preview_are_checked() {
    let screen = |arrange: &str, preview: &str| {
        format!(
            r#"
surface = "invoice.sheet_layout"
title = "invoice.title.sheet_layout"

[[components]]
id = "root"
type = "Card"

[[components]]
id = "blocks"
type = "Arrange"
parent = "root"
{arrange}

[[components]]
id = "invoice"
type = "Field"
parent = "root"
field = "invoice"
label = "x"
input = "text"

[[components]]
id = "drawn"
type = "Preview"
parent = "root"
{preview}
"#
        )
    };
    let arrange = "items = \"/layout/blocks\"\nversion = \"/layout/version\"\nfield = \"blocks\"\nsave = \"invoice.arrange_sheet\"";
    let preview =
        "action = \"export:invoice.sheet?shape=pdf\"\ndraft = [\"blocks\"]\nabout = \"invoice\"";
    let good = SurfaceDef::parse(&screen(arrange, preview)).expect("parses");
    good.validate().expect("an arranged list and its preview");
    // Only a side of a Columns stays in view.
    let sticky = screen(arrange, &format!("{preview}\nsticky = true"));
    assert!(refused(&sticky).contains("sticky"));
    assert!(
        good.references()
            .contains(&"invoice.arrange_sheet".to_string())
    );
    for (arrange_with, preview_with, says) in [
        (
            "items = \"blocks\"\nversion = \"/v\"\nfield = \"blocks\"\nsave = \"x.y\"",
            preview,
            "items",
        ),
        (
            "items = \"/b\"\nversion = \"/v\"\nfield = \"blocks\"",
            preview,
            "save",
        ),
        (
            arrange,
            "action = \"export:invoice.sheet?shape=csv\"\ndraft = [\"blocks\"]",
            "printed page",
        ),
        (
            arrange,
            "action = \"export:invoice.sheet?shape=pdf\"",
            "draft",
        ),
        (
            arrange,
            "action = \"export:invoice.sheet?shape=pdf\"\ndraft = [\"layout\"]",
            "\"layout\"",
        ),
        (
            arrange,
            "action = \"export:invoice.sheet?shape=pdf\"\ndraft = [\"blocks\"]\nabout = \"customer\"",
            "\"customer\"",
        ),
    ] {
        let complaint = refused(&screen(arrange_with, preview_with));
        assert!(complaint.contains(says), "{preview_with}: {complaint}");
    }
}

#[test]
fn a_format_a_component_carries_itself_is_checked_too() {
    let metric = |format: &str| {
        format!(
            r#"
surface = "stock.dashboard"
title = "screen.stock.dashboard"

[[components]]
id = "root"
type = "Card"

[[components]]
id = "on_hand"
type = "Metric"
parent = "root"
label = "metric.on_hand"
field = "onHand"
format = "{format}"
"#
        )
    };
    let complaint = refused(&metric("decimel"));
    assert!(complaint.contains("decimel"), "{complaint}");
    SurfaceDef::parse(&metric("decimal"))
        .expect("parses")
        .validate()
        .expect("a metric whose format the catalog defines");
}

/// A row that can be clicked opens a screen, not an action.
///
/// The renderer dispatches `row_action` the way it dispatches a button, and
/// a plain action name calls the action and hands the answer to nothing.
/// `products.list` had `row_action = "products.get"`, so every row of the
/// product list was a click that fetched a product and drew nothing — and
/// the check that a named action exists passed, because `products.get`
/// does exist. It is simply not a thing a row can open.
#[test]
fn a_row_click_opens_a_screen_rather_than_calling_an_action() {
    let table = |row_action: &str| {
        format!(
            r#"
surface = "products.list"
title = "products.title.list"

[query]
action = "products.list"

[[components]]
id = "root"
type = "Card"

[[components]]
id = "table"
type = "Table"
parent = "root"
rows = "/products"
{row_action}
"#
        )
    };
    let complaint = refused(&table(r#"row_action = "products.get""#));
    assert!(complaint.contains("rather than a screen"), "{complaint}");

    SurfaceDef::parse(&table(r#"row_action = "screen:products.detail""#))
        .expect("parses")
        .validate()
        .expect("a row click that draws something");

    // And a list with no detail screen yet leaves it out, which is honest.
    SurfaceDef::parse(&table(""))
        .expect("parses")
        .validate()
        .expect("a table whose rows are not clickable");

    // A row that points somewhere of its own asks an action where
    // (spec 008), and the action is checked like any other name.
    let def = SurfaceDef::parse(&table(r#"row_opens = "notify.open""#)).expect("parses");
    def.validate().expect("a row that asks where it points");
    assert!(def.references().contains(&"notify.open".to_string()));
    for wrong in [
        r#"row_opens = "screen:products.detail""#,
        "row_opens = true",
        "row_opens = \"notify.open\"\nrow_action = \"screen:products.detail\"",
    ] {
        let complaint = refused(&table(wrong));
        assert!(complaint.contains("row_opens"), "{wrong}: {complaint}");
    }
}

/// A confirmation says where cancelling goes, and that name is checked.
///
/// The renderer defaulted it to `screen:partners.list`: one module's screen
/// name compiled into the client, so anybody who backed out of any
/// confirmation anywhere landed on the partner list. And `cancel` was not
/// in `references()`, so the name a Confirm did give was the one screen
/// name on a surface that nothing checked.
#[test]
fn a_confirmation_says_where_cancelling_goes_and_that_name_is_checked() {
    let confirm = |cancel: &str| {
        format!(
            r#"
surface = "products.archive"
title = "screen.products.archive"

[[components]]
id = "root"
type = "Confirm"
question = "products.archive.sure"
action = "products.archive"
{cancel}
"#
        )
    };
    let complaint = refused(&confirm(""));
    assert!(complaint.contains("where cancelling goes"), "{complaint}");

    let def = SurfaceDef::parse(&confirm(r#"cancel = "screen:products.list""#)).expect("parses");
    def.validate().expect("a confirm that says where");
    assert!(
        def.references()
            .contains(&"screen:products.list".to_string()),
        "the renderer dispatches `cancel` exactly like `action`, so a cancel \
             pointing at a screen nobody wrote must be a failing test rather than a \
             button that does nothing"
    );
}

/// A picker's `show` and `value` name keys of the rows, so they are
/// translated like every other key.
///
/// `field` was translated and these two were not, although all three name a
/// key of camel-case data. `show = "tax_number"` read nothing from a row
/// whose key is `taxNumber`, and the picker fell back to showing an id —
/// which is the failure `value` was made mandatory to prevent, arriving by
/// a different door.
#[test]
fn a_table_bound_where_no_rows_land_is_refused() {
    let text = |rows: &str, key: &str| {
        format!(
            "surface = \"x.list\"\ntitle = \"x.title\"\n\
                 [query]\naction = \"x.list\"\n{key}\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\ntitle = \"x.title\"\n\
                 [[components]]\nid = \"table\"\ntype = \"Table\"\nparent = \"root\"\nrows = \"{rows}\"\n"
        )
    };
    let parse = |t: String| SurfaceDef::parse(&t).expect("parses");
    assert!(parse(text("/x", "")).validate().is_ok());
    assert!(parse(text("/mine", "key = \"mine\"")).validate().is_ok());
    let err = parse(text("/x.list", ""))
        .validate()
        .expect_err("bound where nothing lands");
    assert!(err.contains("x.list"), "{err}");
    assert!(parse(text("/x", "key = \"mine\"")).validate().is_err());
}

#[test]
fn a_pickers_show_and_value_are_translated_like_the_keys_they_name() {
    let text = form(
        "input = \"record\"\n            from = \"partners.list\"\n            \
             show = \"tax_number\"\n            value = \"customs_code\"",
    );
    let def = SurfaceDef::parse(&text).expect("parses");
    def.validate().expect("a picker that says where and what");

    let messages = def.to_messages(serde_json::Value::Null);
    let components = messages
        .iter()
        .find_map(|m| match m {
            ServerMessage::UpdateComponents { components, .. } => Some(components),
            _ => None,
        })
        .expect("components");
    let picker = components
        .iter()
        .find(|c| c.id == "one")
        .expect("the picker");
    assert_eq!(
        picker.properties.get("show").and_then(|v| v.as_str()),
        Some("taxNumber")
    );
    assert_eq!(
        picker.properties.get("value").and_then(|v| v.as_str()),
        Some("customsCode")
    );
}

#[test]
fn a_format_the_catalog_does_not_define_is_refused() {
    // `format = "decimal"` was exactly this: no renderer had it, so a
    // decimal was printed raw and nothing said so.
    let mut text = LIST.to_string();
    text.push_str("\n        format = \"hexadecimal\"\n");
    let complaint = refused(&text);
    assert!(complaint.contains("hexadecimal"), "{complaint}");

    for format in ["decimal", "tel", "whatsapp", "link"] {
        let mut good = LIST.to_string();
        good.push_str(&format!("\n        format = \"{format}\"\n"));
        SurfaceDef::parse(&good)
            .expect("parses")
            .validate()
            .expect("a format the catalog defines");
    }
}

#[test]
fn a_definition_becomes_the_three_messages_a_surface_needs() {
    let def = SurfaceDef::parse(LIST).expect("valid definition");
    def.validate().expect("valid structure");
    assert_eq!(
        def.profile, "full",
        "a screen carries its profile from the start"
    );
    assert_eq!(def.query.as_ref().unwrap().action, "partners.list");

    // The surface, then what is on it, then what it is bound to: A2UI
    // creates a surface empty and fills it.
    let messages = def.to_messages(serde_json::json!({ "partners": [] }));
    assert_eq!(messages.len(), 3);
    let json: Vec<String> = messages
        .into_iter()
        .map(|message| serde_json::to_string(&crate::Envelope::new(message)).unwrap())
        .collect();
    assert!(json[0].contains("\"createSurface\""), "{}", json[0]);
    assert!(json[0].contains("\"version\":\"1.0\""), "{}", json[0]);
    assert!(json[1].contains("\"updateComponents\""), "{}", json[1]);
    assert!(json[2].contains("\"updateDataModel\""), "{}", json[2]);
    // snake case in the file, camel case on the wire
    assert!(
        json[1].contains("\"rowAction\":\"screen:partners.detail\""),
        "{}",
        json[1]
    );
    assert!(!json[1].contains("row_action"), "{}", json[1]);
}

/// A list of samples, its state drawn in tones, with a range and a unit.
const TONED: &str = r#"
surface = "x.list"
title = "x.title"

[query]
action = "x.list"

[[components]]
id = "root"
type = "Card"
title = "x.title"

[[components]]
id = "table"
type = "Table"
parent = "root"
rows = "/x"

[[components.columns]]
field = "state"
label = "x.field.state"
enum_prefix = "x.state."
tones = { in_progress = "warning", rejected = "danger" }

[[components.columns]]
field = "min_value"
until = "max_value"
unit_field = "unit_code"
format = "range"
label = "x.field.limits"
"#;

/// A state's tones cross the wire keyed by the values as they are stored.
///
/// Everything else in a surface is turned into camel case on the way out,
/// and a `tones` table caught up in that would be keyed `inProgress` while
/// the rows say `in_progress`: every badge drawn neutral, nothing refused.
#[test]
fn a_states_tones_keep_the_values_as_they_are_stored() {
    let def = SurfaceDef::parse(TONED).expect("parses");
    def.validate().expect("tones from the catalog's list");
    let table = components_of(&def)
        .into_iter()
        .find(|component| component.id == "table")
        .expect("the table");
    let columns = table.properties["columns"].as_array().expect("columns");
    assert_eq!(columns[0]["tones"]["in_progress"], "warning");
    assert!(columns[0]["tones"].get("inProgress").is_none());
    // And the fields a range and a unit name are keys of the row, which
    // reach the browser in camel case like every other key.
    assert_eq!(columns[1]["field"], "minValue");
    assert_eq!(columns[1]["until"], "maxValue");
    assert_eq!(columns[1]["unitField"], "unitCode");
}

#[test]
fn a_tone_the_catalog_does_not_define_is_refused() {
    let complaint = refused(&TONED.replace("\"danger\"", "\"crimson\""));
    assert!(complaint.contains("crimson"), "{complaint}");
    let complaint = refused(&TONED.replace(
        "tones = { in_progress = \"warning\", rejected = \"danger\" }",
        "tones = \"warning\"",
    ));
    assert!(complaint.contains("a table of each value"), "{complaint}");
}

#[test]
fn a_range_says_where_it_ends() {
    let complaint = refused(&TONED.replace("until = \"max_value\"\n", ""));
    assert!(complaint.contains("where it ends"), "{complaint}");
}

/// An icon or a colour the client has no drawing for is refused here, not
/// drawn as a dot.
#[test]
fn an_icon_or_a_colour_the_client_cannot_draw_is_refused() {
    let metric = |extra: &str| {
        format!(
            "surface = \"x.today\"\ntitle = \"x.title\"\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\n\
                 [[components]]\nid = \"tile\"\ntype = \"Metric\"\nparent = \"root\"\n\
                 label = \"x.metric\"\nvalue = \"/x/count\"\n{extra}\n"
        )
    };
    let complaint = refused(&metric("icon = \"unicorn\""));
    assert!(complaint.contains("unicorn"), "{complaint}");
    let complaint = refused(&metric("accent = \"magenta\""));
    assert!(complaint.contains("magenta"), "{complaint}");
    SurfaceDef::parse(&metric("icon = \"test-tube\"\naccent = \"teal\""))
        .expect("parses")
        .validate()
        .expect("an icon and a colour the client has");
}

#[test]
fn only_a_form_opens_in_a_dialog() {
    let complaint = refused(&form("input = \"text\"").replace(
        "submit = \"partners.create\"",
        "submit = \"partners.create\"\ndialog = \"yes\"",
    ));
    assert!(complaint.contains("dialog = true"), "{complaint}");
    let text = "surface = \"x.one\"\ntitle = \"x.title\"\n\
                    [[components]]\nid = \"root\"\ntype = \"Card\"\n\
                    [[components]]\nid = \"go\"\ntype = \"Button\"\nparent = \"root\"\n\
                    label = \"x.go\"\naction = \"screen:x.list\"\ndialog = true\n";
    assert!(refused(text).contains("only a form"));
}

#[test]
fn columns_give_a_share_to_each_column_they_hold() {
    let columns = |widths: &str| {
        format!(
            "surface = \"x.one\"\ntitle = \"x.title\"\n\
                 [[components]]\nid = \"root\"\ntype = \"Card\"\n\
                 [[components]]\nid = \"side\"\ntype = \"Columns\"\nparent = \"root\"\n{widths}\n\
                 [[components]]\nid = \"left\"\ntype = \"Card\"\nparent = \"side\"\n\
                 [[components]]\nid = \"right\"\ntype = \"Card\"\nparent = \"side\"\n"
        )
    };
    SurfaceDef::parse(&columns("widths = [5, 7]"))
        .expect("parses")
        .validate()
        .expect("two shares for two columns");
    SurfaceDef::parse(&columns(""))
        .expect("parses")
        .validate()
        .expect("equal columns when no share is given");
    assert!(refused(&columns("widths = [5]")).contains("widths"));
    assert!(refused(&columns("widths = [5, 0]")).contains("widths"));
}

#[test]
fn row_buttons_name_an_action_a_label_and_an_id_field() {
    let table = |button: &str| {
        format!(
            r#"
surface = "products.list"
title = "products.title.list"
[query]
action = "products.list"
key = "products"
[[components]]
id = "root"
type = "Table"
rows = "/products"
buttons = [{{ {button} }}]
"#
        )
    };
    let good = r#"action = "products.save", field = "saveId", label = "products.save", input = {}"#;
    let def = SurfaceDef::parse(&table(good)).unwrap();
    def.validate().unwrap();
    assert!(def.references().contains(&"products.save".to_string()));
    for bad in [
        good.replace("saveId", ""),
        good.replace("action = \"products.save\"", "action = \"\""),
        good.replace("label = \"products.save\"", "label = \"\""),
        good.replace("input = {}", "input = false"),
    ] {
        assert!(refused(&table(&bad)).contains("buttons"));
    }
}
