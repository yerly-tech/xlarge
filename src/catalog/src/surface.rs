//! Screens as data.
//!
//! A module ships `surfaces/*.toml`, not components. The server reads one and
//! produces A2UI messages; the browser draws them. Adding a screen is adding a
//! file, not editing a router and a navigation list and hoping they agree, the
//! way the previous system required two manual edits per screen with nothing
//! checking that they matched.
//!
//! The same messages carry a screen an agent composed. A client cannot tell the
//! two apart, and does not need to.

use serde::Deserialize;

use crate::{CATALOG_ID, Component, ServerMessage};

mod boxes;
mod checks;
mod compose;
mod shapes;
#[cfg(test)]
mod tests;

/// The kinds of record a box may offer ready texts of (spec 122), each the
/// one whose placeholders `content_templates` fills.
pub const READY_KINDS: [&str; 6] = ["partner", "quote", "order", "invoice", "sample", "person"];

/// The card of the workspace's own fields on a screen about one record (spec
/// 134), and where what it reads lands in the data model.
pub const OWN_FIELDS: &str = "own_fields";
pub const OWN_FIELDS_KEY: &str = "custom";

/// The activities panel on a screen about one record (spec 178), and where
/// what it reads lands in the data model. The id is not `activities`: a CRM
/// lead already uses that for its own table.
pub const RECORD_ACTIVITIES: &str = "record_activities";
pub const RECORD_ACTIVITIES_LIST: &str = "record_activities_list";
pub const RECORD_ACTIVITIES_KEY: &str = "recordActivities";
/// A form, a button or a detail that only the owner of the workspace works
/// (`docs/module-contract.md`). The door asks it; a client never hears of it.
pub const OWNER_ONLY: &str = "owner_only";
/// A record picker whose command also takes the record's code. The door makes
/// it a plain text field for somebody who may not read the list; a client
/// never hears of it.
pub const ACCEPTS_CODE: &str = "accepts_code";

#[derive(Debug, Clone, Deserialize)]
pub struct SurfaceDef {
    /// `module.screen`, the name a navigation entry and an action both use.
    pub surface: String,
    /// A code, translated by the client. Never a sentence.
    pub title: String,
    /// `full` or `compact`. Declared from the first screen so that the switch
    /// can be turned on later without rewriting every definition.
    #[serde(default = "full_profile")]
    pub profile: String,
    /// Where the data comes from, when the screen has any.
    #[serde(default)]
    pub query: Option<QueryDef>,
    /// That this screen is **about one record**, and the field its id arrives
    /// as.
    ///
    /// A table row leads here by sending its own id. What the screen does with
    /// it: its query is asked about it under this name — `about = "job"` turns
    /// the id a row sent into `{"job": "<id>"}` for `imports.problems` — and
    /// its forms and buttons act on it without the person naming it again, so
    /// "where has this sample gone now" is one box and a button rather than a
    /// box, a button and the sample's number typed a second time. A screen
    /// whose only reader is a form says `about = "id"`, which is what the
    /// action behind it reads.
    ///
    /// One named field, not the whole context: a screen that merged whatever
    /// it was opened with would let a caller put fields of their choosing into
    /// an action that never expected them.
    #[serde(default)]
    pub about: Option<String>,
    /// That this is not a screen of its own but a **fill** for another
    /// screen's slot (ADR 0025): `"<screen>#<slot>"`. Its components are hung
    /// from the component of that screen that carries `slot = "<slot>"`, when
    /// the workspace has the module that ships it.
    #[serde(default)]
    pub fills: Option<String>,
    /// Where a fill stands among the others in its slot, lowest first; a
    /// fill that names none comes after those that do (spec 038: the
    /// overview reads samples, results, quality, calibration).
    #[serde(default)]
    pub order: Option<i64>,
    /// What else a screen about one record reads, beside its `query` (spec
    /// 007): a sample's own details, the tests booked on it and the path it
    /// took are three actions, and a screen that could ask only one of them
    /// showed the path and nothing of the sample. Each is asked about the same
    /// subject and lands under its own `key`. A fill (ADR 0025) brings its
    /// reads with it, so the module that owns the rows is the one that asks
    /// for them.
    #[serde(default)]
    pub reads: Vec<QueryDef>,
    /// That this screen **follows the record it is about** (spec 032): read
    /// again whenever the record changes, so a table's order grows on the
    /// waiter's screen as the guests add to it. The record must be one a
    /// module lets somebody follow through this screen's `query`; it needs an
    /// `about` and a `query`.
    #[serde(default)]
    pub follows: bool,
    /// The one record a screen about one is opened on when it is opened
    /// about none, from the menu (spec 126): the crisis board is always
    /// `crisis_board:the`, so it can follow it. A plain word, and only on a
    /// screen with an `about`.
    #[serde(default)]
    pub subject: Option<String>,
    /// That this screen is **read for a period** (spec 038), and the one it
    /// opens on: `period = "this_month"`. The period it was opened for — a
    /// preset of `period::ALL`, or two days — is handed to its query and
    /// every read as `period`, and kept in the data model at `/_period`.
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default)]
    pub components: Vec<ComponentDef>,
    /// Filters an open may set (spec 150). The menu sets none of them. A
    /// posted value is not one of these: the server binds the id on its own
    /// open path.
    #[serde(default)]
    pub open: Vec<OpenField>,
}

/// One field an open may set on a list. A plain word, the action's own name
/// for it (`partner`), never a value.
#[derive(Debug, Clone, Deserialize)]
pub struct OpenField {
    pub field: String,
}

fn full_profile() -> String {
    "full".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct QueryDef {
    /// The action that fills this screen. A screen never carries a query.
    pub action: String,
    /// Where the rows land in the data model. Defaults to the module's name,
    /// so `partners.list` fills `/partners` and the table can bind to it.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub page_size: Option<u32>,
    /// The name the subject is asked about under, where it is not the
    /// screen's own `about`: a sample's details are read by `id`, the tests
    /// booked on it by `sample`.
    #[serde(default)]
    pub about: Option<String>,
    /// Values the action is always asked with, beside the subject: a record's
    /// history is asked for with `with = { kind = "sample" }` (spec 008).
    #[serde(default)]
    pub with: Option<toml::Table>,
    /// Whether a file of this screen is asked for in the language it is
    /// printed in, as `language` (spec 133): a document whose own words or
    /// layout the workspace keeps for each language.
    #[serde(default)]
    pub language: bool,
}

impl QueryDef {
    pub fn key(&self) -> &str {
        match &self.key {
            Some(key) => key,
            None => data_key(&self.action),
        }
    }
}

/// The id a fill's component takes on the screen it hangs in (ADR 0025): the
/// fill's name, then its own id, so two modules filling one slot cannot
/// collide and a reader can see whose component it is. Joined with `__` and
/// with the name's dots and dashes as underscores, because an A2UI 1.0
/// component id is an identifier (spec 208): `accounting.receivables` and
/// `root` hang as `accounting_receivables__root`.
pub fn fill_id(fill: &str, id: &str) -> String {
    format!("{}__{id}", fill.replace(['.', '-'], "_"))
}

/// Whether an id is one A2UI 1.0 accepts for a component: a letter or an
/// underscore, then letters, digits and underscores (the ASCII part of UAX
/// #31, which is all a surface file writes).
fn component_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the rows of a list action land in the data model.
///
/// One rule in one place: a screen's own query and a record picker's list both
/// use it, so `uom.list` fills `/uom` whichever of the two asked for it. Two
/// copies of this would be two answers the day somebody changed one.
pub fn data_key(action: &str) -> &str {
    action.split('.').next().unwrap_or("rows")
}

/// A field that picks a row of another module's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRef {
    /// The component's id, for a refusal that can name it.
    pub id: String,
    /// The list action whose rows may be chosen.
    pub from: String,
    /// Where those rows land in the data model.
    pub key: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ComponentDef {
    pub id: String,
    #[serde(rename = "type")]
    pub component_type: String,
    /// Which component this one sits inside. Absent for the root.
    #[serde(default)]
    pub parent: Option<String>,
    /// Everything else the component needs, passed through to the renderer.
    #[serde(flatten)]
    pub properties: toml::Table,
}

#[must_use]
#[derive(Debug, thiserror::Error)]
#[error("surface definition is invalid: {0}")]
pub struct SurfaceError(#[from] toml::de::Error);

impl SurfaceDef {
    pub fn parse(text: &str) -> Result<Self, SurfaceError> {
        Ok(toml::from_str(text)?)
    }

    /// The screen and the slot this fills, when it is a fill (ADR 0025).
    pub fn fills_into(&self) -> Option<(&str, &str)> {
        self.fills.as_deref()?.split_once('#')
    }

    /// Every record picker on this screen.
    ///
    /// The server reads these before it sends the screen: a picker with nothing
    /// in it is a dropdown nobody can use, and the rows come from the module
    /// that owns them rather than from a copy this one keeps.
    ///
    /// The key is the **whole action**, not the module it belongs to. Keying by
    /// the module meant two pickers on one screen over two lists of the same
    /// module — a lot and a location, say — asked for the same place in the
    /// data model; the fill loop skipped the second because the first had
    /// already filled it, and both dropdowns showed the first one's rows under
    /// the second one's label. Nothing refused it and nothing looked wrong
    /// until a save was refused, or worse, was not.
    pub fn pickers(&self) -> Vec<PickerRef> {
        let picks = |c: &&ComponentDef| {
            c.component_type == crate::component::FIELD
                && matches!(
                    c.properties.get("input"),
                    Some(toml::Value::String(k))
                        if matches!(k.as_str(), crate::input::RECORD | crate::input::RECORDS)
                )
        };
        let mut found: Vec<PickerRef> = self
            .components
            .iter()
            .filter(picks)
            .filter_map(|c| match c.properties.get("from") {
                Some(toml::Value::String(from)) => Some(PickerRef {
                    id: c.id.clone(),
                    from: from.clone(),
                    key: from.clone(),
                }),
                _ => None,
            })
            .collect();
        // A value corrected in place with a picker (spec 009) offers the same
        // rows a form's picker would, put there the same way. Only while the
        // detail still names its action: the server takes that away from
        // somebody who may not save through it, and their screen then asks
        // for no list it has no use for.
        for component in &self.components {
            if !component.properties.contains_key("update") {
                continue;
            }
            for edit in edits(component) {
                let record =
                    edit.get("input").and_then(toml::Value::as_str) == Some(crate::input::RECORD);
                if let (true, Some(toml::Value::String(from))) = (record, edit.get("from")) {
                    found.push(PickerRef {
                        id: component.id.clone(),
                        from: from.clone(),
                        key: from.clone(),
                    });
                }
            }
        }
        found
    }

    /// Turn the definition and its data into what the wire carries.
    pub fn to_messages(&self, data: serde_json::Value) -> Vec<ServerMessage> {
        let components = self
            .components
            .iter()
            .map(|def| {
                let mut component = Component::new(def.id.clone(), def.component_type.clone());
                // A2UI 1.0 hangs the tree from the parent: it lists its
                // children, in the order the file writes them, which is the
                // order they are drawn in (spec 208). A child that named its
                // parent was a tree only our own renderer could read.
                let children: Vec<serde_json::Value> = self
                    .components
                    .iter()
                    .filter(|child| child.parent.as_deref() == Some(def.id.as_str()))
                    .map(|child| serde_json::Value::String(child.id.clone()))
                    .collect();
                if !children.is_empty() {
                    component = component.prop("children", children);
                }
                if def.parent.is_none() && !def.properties.contains_key("page_title") {
                    // The screen's own title, on the component a client draws
                    // the page from (spec 007). A root card has carried one of
                    // its own; a root form or wizard had nowhere to say what
                    // the screen was called, and its page had no heading.
                    component = component.prop("pageTitle", self.title.clone());
                }
                // Which of this component's properties name a key of the data
                // rather than carrying a value of their own. `field` always
                // does. A record picker's `show` and `value` do too: both name
                // a column of the rows it offers, and those rows reach the
                // browser camel case like every other row. Passed through as
                // written, `show = "tax_number"` read nothing from a row whose
                // key is `taxNumber`, and the picker fell back to showing an
                // id — the failure `value` was made mandatory to prevent,
                // arriving by a different door.
                let picks_a_record = def.component_type == crate::component::FIELD
                    && matches!(
                        def.properties.get("input"),
                        Some(toml::Value::String(k)) if k == crate::input::RECORD
                    );
                for (key, value) in &def.properties {
                    // Whose control it is, and what a picker becomes without
                    // its list, the door settles before a screen is sent
                    // (`owner_only`, `accepts_code`): a client is not told of
                    // a question it cannot answer.
                    if matches!(key.as_str(), OWNER_ONLY | ACCEPTS_CODE) {
                        continue;
                    }
                    // `group`, `card` and the rest name a key of the row, which
                    // arrives camel case. `move` is an action and `group_prefix`
                    // is a dictionary code, so neither is translated: that would
                    // call `project.updateTask` and look up `project.taskState.`.
                    let names_data = key == "field"
                        || (picks_a_record && matches!(key.as_str(), "show" | "value"))
                        || matches!(
                            key.as_str(),
                            "group"
                                | "group_label"
                                | "move_field"
                                | "card"
                                | "group_column_value"
                                | "group_column_label"
                        );
                    // A state's values are stored as written, `in_progress`,
                    // and the tones are looked up by them: their keys cross
                    // the wire untouched. So does the input a list was asked
                    // with, which the client sends back as it came (spec 008).
                    let carried = if key == "tones" || key == "search_input" || key == "list_input"
                    {
                        as_written(value)
                    } else {
                        wire(value, names_data)
                    };
                    let key = camel_case(key);
                    let carried = bound(&def.component_type, &key, carried);
                    component = component.prop(key, carried);
                }
                component
            })
            .collect();

        // Three messages, in the order A2UI describes: the surface, then what
        // is on it, then what it is bound to. One message carrying all three
        // was refused by the specification, and a renderer that starts drawing
        // before the last one arrives is the reason the split exists.
        let mut messages = vec![
            ServerMessage::CreateSurface {
                surface_id: self.surface.clone(),
                catalog_id: CATALOG_ID.to_string(),
            },
            ServerMessage::UpdateComponents {
                surface_id: self.surface.clone(),
                components,
            },
        ];
        if !data.is_null() {
            messages.push(ServerMessage::UpdateDataModel {
                surface_id: self.surface.clone(),
                // The whole model, not a branch of it. A path of "/" is how
                // A2UI says "the root".
                path: "/".to_string(),
                value: data,
            });
        }
        messages
    }
}

/// A detail's rows that may be corrected in place, as the box each is
/// corrected in (spec 009). A row whose `edit` is not a table is not one of
/// them; `validate` refuses it by name.
fn edits(component: &ComponentDef) -> Vec<&toml::Table> {
    if component.component_type != crate::component::DETAIL {
        return Vec::new();
    }
    let Some(toml::Value::Array(rows)) = component.properties.get("rows") else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| row.get("edit").and_then(toml::Value::as_table))
        .collect()
}

/// The `stage` or `state` column a list can be a board of. `stage` wins.
struct BoardColumn {
    field: String,
    prefix: Option<String>,
    options: Option<Vec<String>>,
}

fn board_column(properties: &toml::Table) -> Option<BoardColumn> {
    let columns = properties.get("columns")?.as_array()?;
    let mut state = None;
    for column in columns {
        let Some(table) = column.as_table() else {
            continue;
        };
        let Some(field) = table.get("field").and_then(toml::Value::as_str) else {
            continue;
        };
        if field != "stage" && field != "state" {
            continue;
        }
        let built = BoardColumn {
            field: field.to_string(),
            prefix: table
                .get("enum_prefix")
                .and_then(toml::Value::as_str)
                .filter(|prefix| !prefix.is_empty())
                .map(str::to_string),
            options: tone_words(table.get("tones")),
        };
        if field == "stage" {
            return Some(built);
        }
        state = Some(built);
    }
    state
}

/// Stored values a board can name as its columns. One that is not a plain
/// word is left out of the whole list: the rows still make the columns.
fn tone_words(tones: Option<&toml::Value>) -> Option<Vec<String>> {
    let table = tones?.as_table()?;
    if table.is_empty() {
        return None;
    }
    let mut words: Vec<String> = table.keys().cloned().collect();
    if !words.iter().all(|word| plain_word(word)) {
        return None;
    }
    words.sort();
    Some(words)
}

/// A field name as a surface writes it: `stage`, `stage_name`, `in_progress`.
fn plain_word(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && name.len() <= 41
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// TOML is written in snake case because that is how TOML reads; A2UI is camel
/// case because that is how JSON reads. The translation happens here, once.
pub fn camel_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper_next = false;
    for ch in key.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.extend(ch.to_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// A property as the wire carries it. A property that *names a key* of the data
/// the screen reads or the action it sends is translated with the keys, because
/// that data is camel case. Passed through as written, a form sent `tax_number`
/// to an action that reads `taxNumber`, which dropped what was typed without a
/// word.
///
/// The caller says which properties those are, because it depends on the
/// component: `field` everywhere, and `show` and `value` on a record picker.
fn wire(value: &toml::Value, names_data: bool) -> serde_json::Value {
    match value {
        toml::Value::String(name) if names_data => serde_json::Value::String(camel_case(name)),
        other => to_json(other),
    }
}

fn to_json(value: &toml::Value) -> serde_json::Value {
    match value {
        toml::Value::String(text) => serde_json::Value::String(text.clone()),
        toml::Value::Integer(number) => serde_json::Value::from(*number),
        toml::Value::Float(number) => serde_json::Value::from(*number),
        toml::Value::Boolean(flag) => serde_json::Value::Bool(*flag),
        toml::Value::Datetime(stamp) => serde_json::Value::String(stamp.to_string()),
        toml::Value::Array(items) => serde_json::Value::Array(items.iter().map(to_json).collect()),
        toml::Value::Table(table) => serde_json::Value::Object(
            table
                .iter()
                .map(|(key, value)| {
                    // A column's `until` and `unit_field` name keys of the
                    // row, as `field` does (spec 007), and so does the field
                    // holding a code's parameters (spec 008).
                    let carried = if key == "tones" {
                        as_written(value)
                    } else if key == "edit" {
                        corrected_with(value)
                    } else {
                        wire(
                            value,
                            matches!(
                                key.as_str(),
                                "field"
                                    | "until"
                                    | "unit_field"
                                    | "tone_field"
                                    | "below"
                                    | "params_field"
                            ),
                        )
                    };
                    (camel_case(key), carried)
                })
                .collect(),
        ),
    }
}

/// A property that reads the data model, as A2UI 1.0 spells a binding:
/// `{"@path": "/deals"}` rather than the bare pointer (spec 208). Which
/// properties read the model is the catalog's word (`crate::binds`); one of
/// them holding a literal — a dictionary code, a default of its own — crosses
/// as that literal.
fn bound(component: &str, key: &str, value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(path)
            if path.starts_with('/') && crate::binds(component, key) =>
        {
            serde_json::json!({ "@path": path })
        }
        other => other,
    }
}

/// The box a detail row is corrected in (spec 009), as the wire carries it.
///
/// Its `field` names what the action takes, and a picker's `show` and `value`
/// name keys of the rows it offers: all three are keys of camel-case data, as
/// they are on a form's `Field`. Its `options` are stored values and cross as
/// written.
fn corrected_with(value: &toml::Value) -> serde_json::Value {
    let Some(table) = value.as_table() else {
        return to_json(value);
    };
    serde_json::Value::Object(
        table
            .iter()
            .map(|(key, value)| {
                let carried = if key == "options" {
                    as_written(value)
                } else {
                    wire(value, matches!(key.as_str(), "field" | "show" | "value"))
                };
                (camel_case(key), carried)
            })
            .collect(),
    )
}

/// A value exactly as the file writes it, keys included: a `tones` table is
/// keyed by stored values, and `in_progress` turned into `inProgress` would
/// find no state at all.
fn as_written(value: &toml::Value) -> serde_json::Value {
    match value {
        toml::Value::Table(table) => serde_json::Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), as_written(value)))
                .collect(),
        ),
        toml::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(as_written).collect())
        }
        other => to_json(other),
    }
}
