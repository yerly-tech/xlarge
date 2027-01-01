//! What each component says about the values it carries.

use super::*;

impl SurfaceDef {
    /// What a component says about the values it carries.
    ///
    /// A `format` nobody implements used to reach the browser and print the
    /// value raw, which for a decimal means `"1000.000000"` on the screen and
    /// nothing in the log. A `Field` with no kind used to be a text box
    /// whatever it was for. Both are caught here, where a module's own tests
    /// run.
    pub(super) fn check_shapes(&self, component: &ComponentDef) -> Result<(), String> {
        let named = |what: &str, name: &str, allowed: &[&str]| {
            if allowed.contains(&name) {
                Ok(())
            } else {
                Err(format!(
                    "{}: component '{}' asks for the {what} '{name}', which the catalog \
                     {CATALOG_ID} does not define. It has {allowed:?} — add one there, with a \
                     renderer that draws it, rather than a name only one screen knows",
                    self.surface, component.id
                ))
            }
        };

        // A table's columns and a detail's rows both carry a format.
        for list in ["columns", "rows"] {
            let Some(toml::Value::Array(entries)) = component.properties.get(list) else {
                continue;
            };
            for entry in entries {
                if let Some(toml::Value::String(format)) = entry.get("format") {
                    named("format", format, &crate::format::ALL)?;
                }
            }
        }
        // And a component can carry one of its own. A `Metric` does: its format
        // is a plain property the renderer reads directly, not an entry in a
        // list. Checking only the lists meant a dashboard could ship
        // `format = "decimel"`, validate green, reach the browser, fall through
        // the renderer's default and print `1000.000000` to a person — which is
        // the exact regression the paragraph above says this function closed.
        if let Some(toml::Value::String(format)) = component.properties.get("format") {
            named("format", format, &crate::format::ALL)?;
        }
        // A picture is drawn from where the server put its attachment's id:
        // `src` is a path into the data model, to one id or to a list of them.
        // An id written into a screen would be one picture for every record.
        if component.component_type == crate::component::IMAGE {
            match component.properties.get("src") {
                Some(toml::Value::String(path)) if path.starts_with('/') => {}
                other => {
                    return Err(format!(
                        "{}: component '{}' has `src = {other:?}`; an Image reads the attachment \
                         id it shows from a path into the data model, `src = \"/item/photo\"`",
                        self.surface, component.id
                    ));
                }
            }
        }
        // A chart draws the points the data model holds (spec 038), and is one
        // of the kinds the client draws.
        if component.component_type == crate::component::CHART {
            match component.properties.get("kind") {
                Some(toml::Value::String(kind)) => named("chart", kind, &crate::chart::ALL)?,
                other => {
                    return Err(format!(
                        "{}: component '{}' has `kind = {other:?}`; a Chart is one of {:?}",
                        self.surface,
                        component.id,
                        crate::chart::ALL
                    ));
                }
            }
            match component.properties.get("data") {
                Some(toml::Value::String(path)) if path.starts_with('/') => {}
                other => {
                    return Err(format!(
                        "{}: component '{}' has `data = {other:?}`; a Chart reads its points \
                         from a path into the data model, `data = \"/figures/byDay\"`",
                        self.surface, component.id
                    ));
                }
            }
        }
        // A metric's change against the period before is read from the data
        // model, and says which way is good (spec 038).
        if let Some(change) = component.properties.get("change")
            && !change.as_str().is_some_and(|path| path.starts_with('/'))
        {
            return Err(format!(
                "{}: component '{}' has `change = {change}`; a path into the data model, \
                 `change = \"/figures/receivedChange\"`",
                self.surface, component.id
            ));
        }
        match component.properties.get("better") {
            None => {}
            Some(toml::Value::String(way)) => named("direction", way, &crate::better::ALL)?,
            Some(other) => {
                return Err(format!(
                    "{}: component '{}' has `better = {other}`; one of {:?}",
                    self.surface,
                    component.id,
                    crate::better::ALL
                ));
            }
        }
        // A side of a `Columns` may stay in view while the other is scrolled
        // (spec 038); nothing else has sides.
        if let Some(sticky) = component.properties.get("sticky") {
            let in_columns = component.parent.as_ref().is_some_and(|parent| {
                self.components.iter().any(|other| {
                    &other.id == parent && other.component_type == crate::component::COLUMNS
                })
            });
            if !matches!(sticky, toml::Value::Boolean(_)) || !in_columns {
                return Err(format!(
                    "{}: '{}' has `sticky = {sticky}`; a side of a Columns stays in view with \
                     `sticky = true`",
                    self.surface, component.id
                ));
            }
        }
        // An arranged list reads its items from the data model, keeps what is
        // arranged in a draft field, and is kept at a version (spec 038).
        if component.component_type == crate::component::ARRANGE {
            let path = |key: &str| matches!(component.properties.get(key), Some(toml::Value::String(path)) if path.starts_with('/'));
            let named = |key: &str| matches!(component.properties.get(key), Some(toml::Value::String(name)) if !name.is_empty());
            for (key, ok, example) in [
                ("items", path("items"), "items = \"/layout/blocks\""),
                ("version", path("version"), "version = \"/layout/version\""),
                ("field", named("field"), "field = \"blocks\""),
                ("save", named("save"), "save = \"invoice.arrange_sheet\""),
            ] {
                if !ok {
                    return Err(format!(
                        "{}: arranged list '{}' needs `{key}`: {example}",
                        self.surface, component.id
                    ));
                }
            }
        }
        // A preview draws a file of this screen's draft (spec 038): a printed
        // page, from draft fields somebody on this screen edits.
        if component.component_type == crate::component::PREVIEW {
            let action = component.properties.get("action").and_then(|a| a.as_str());
            if !action
                .and_then(crate::export_of)
                .is_some_and(|(_, shape)| shape == "pdf")
            {
                return Err(format!(
                    "{}: preview '{}' has `action = {action:?}`; a printed page to draw, \
                     `action = \"export:<screen>?shape=pdf\"`",
                    self.surface, component.id
                ));
            }
            let edited: Vec<&str> = self
                .components
                .iter()
                .filter(|other| {
                    other.component_type == crate::component::FIELD
                        || other.component_type == crate::component::ARRANGE
                })
                .filter_map(|other| other.properties.get("field").and_then(|f| f.as_str()))
                .collect();
            let drafts: Option<Vec<&str>> = component
                .properties
                .get("draft")
                .and_then(|draft| draft.as_array())
                .map(|names| names.iter().filter_map(|name| name.as_str()).collect());
            let about = component
                .properties
                .get("about")
                .map(|about| about.as_str());
            let unedited = drafts
                .iter()
                .flatten()
                .copied()
                .chain(about.flatten())
                .find(|name| !edited.contains(name));
            if drafts.as_ref().is_none_or(|names| names.is_empty())
                || about.is_some_and(|about| about.is_none())
                || unedited.is_some()
            {
                return Err(format!(
                    "{}: preview '{}' draws a draft of fields edited on this screen: \
                     `draft = [\"blocks\"]`, and `about = \"sample\"` for the record it is \
                     about; {unedited:?} is not one",
                    self.surface, component.id
                ));
            }
        }
        // A record's conversation (spec 077) reads its messages and what is
        // around them from the data model, names its record's table, and
        // names this very screen, which a notice about it opens.
        if component.component_type == crate::component::CONVERSATION {
            let path = |key: &str| matches!(component.properties.get(key), Some(toml::Value::String(p)) if p.starts_with('/'));
            let kind = component
                .properties
                .get("kind")
                .and_then(|v| v.as_str())
                .is_some_and(|kind| {
                    !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                });
            let screen = component.properties.get("screen").and_then(|v| v.as_str());
            if !(path("rows") && path("around") && path("called") && kind)
                || screen != Some(self.surface.as_str())
            {
                return Err(format!(
                    "{}: conversation '{}' reads `rows = \"/talk\"` and `around = \"/talk_about\"`, \
                     names `kind = \"sample\"`, `called = \"/sample/code\"` and \
                     `screen = \"{}\"`, this screen",
                    self.surface, component.id, self.surface
                ));
            }
        }
        // A month reads what `calendar.month` answered, and opens on the
        // screen that asked for it (spec 111).
        if component.component_type == crate::component::CALENDAR {
            let month = component.properties.get("month").and_then(|v| v.as_str());
            let screen = component.properties.get("screen").and_then(|v| v.as_str());
            if !month.is_some_and(|path| path.starts_with('/'))
                || screen != Some(self.surface.as_str())
            {
                return Err(format!(
                    "{}: calendar '{}' reads `month = \"/calendar\"` and names `screen = \"{}\"`, \
                     this screen, which it opens again for the month before and after",
                    self.surface, component.id, self.surface
                ));
            }
        }
        // A QR code is the server's drawing of what it put in the data model,
        // never a picture written into the screen (spec 031).
        if component.component_type == crate::component::QR_CODE {
            match component.properties.get("src") {
                Some(toml::Value::String(path)) if path.starts_with('/') => {}
                other => {
                    return Err(format!(
                        "{}: component '{}' has `src = {other:?}`; a QrCode reads the SVG the \
                         server drew from a path into the data model, `src = \"/setup/qr\"`",
                        self.surface, component.id
                    ));
                }
            }
        }

        // How it looks (spec 007): an icon the client draws, a colour it has
        // classes for, and a tone for each state it shows. A name outside the
        // lists would reach the browser and be drawn as a dot, a grey, a plain
        // word — nothing refused and nothing right.
        for (key, what, allowed) in [
            ("icon", "icon", &crate::icon::ALL[..]),
            ("accent", "colour", &crate::accent::ALL[..]),
        ] {
            match component.properties.get(key) {
                None => {}
                Some(toml::Value::String(name)) => named(what, name, allowed)?,
                Some(other) => {
                    return Err(format!(
                        "{}: component '{}' has `{key} = {other}`; one name from {allowed:?}",
                        self.surface, component.id
                    ));
                }
            }
        }
        self.check_tones(component, component.properties.get("tones"))?;
        // A field may name one help article (spec 153). The id is checked
        // against the articles this build ships by `just module check`. A
        // shape that is not an id fails here, before it can reach a screen.
        if let Some(article) = component.properties.get("article") {
            let shaped = article.as_str().is_some_and(|id| {
                id.contains('.')
                    && id.split('.').all(|part| {
                        let mut chars = part.chars();
                        matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
                            && chars
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    })
            });
            if !shaped {
                return Err(format!(
                    "{}: component '{}' has `article = {article}`; an article id is `module.slug`",
                    self.surface, component.id
                ));
            }
        }
        // A path into the data names its keys as the data has them, and the
        // data is camel case: `field`, `show` and `value` are translated
        // (`wire`), a path is not. `/job/in_progress` read nothing, so a
        // Complete button never showed and a heading stayed blank, without a
        // word (spec 090). The first segment is the screen's own key for what
        // it read, which may have one.
        for key in [
            "heading",
            "subtitle",
            "state",
            "when",
            "unless",
            "rows",
            "record",
            "value",
            "version",
            "digest",
            "options_at",
            "group_columns",
        ] {
            if let Some(toml::Value::String(path)) = component.properties.get(key)
                && path.starts_with('/')
                && path.split('/').skip(2).any(|segment| segment.contains('_'))
            {
                return Err(format!(
                    "{}: component '{}' has `{key} = \"{path}\"`; the data is camel case, so a \
                     path names `{}`",
                    self.surface,
                    component.id,
                    path.split('/')
                        .enumerate()
                        .map(|(at, segment)| if at < 2 {
                            segment.to_string()
                        } else {
                            camel_case(segment)
                        })
                        .collect::<Vec<_>>()
                        .join("/")
                ));
            }
        }
        for list in ["columns", "rows"] {
            let Some(toml::Value::Array(entries)) = component.properties.get(list) else {
                continue;
            };
            for entry in entries {
                self.check_tones(component, entry.get("tones"))?;
                let ranges =
                    entry.get("format").and_then(toml::Value::as_str) == Some(crate::format::RANGE);
                if entry.get("tone_field").is_some() && entry.get("tones").is_none() {
                    return Err(format!(
                        "{}: component '{}' takes a tone from another field and names no \
                         tones. `tones = {{ true = \"danger\" }}`, what each of its values is \
                         drawn in",
                        self.surface, component.id
                    ));
                }
                if ranges && !matches!(entry.get("until"), Some(toml::Value::String(_))) {
                    return Err(format!(
                        "{}: component '{}' shows a range and does not say where it ends. \
                         `until = \"<field>\"`, the field that holds the upper end",
                        self.surface, component.id
                    ));
                }
            }
        }
        // A list that can be searched says so (spec 008), and a form that
        // narrows a list names a list of this screen.
        if let Some(search) = component.properties.get("search")
            && (component.component_type != crate::component::TABLE
                || !matches!(search, toml::Value::Boolean(_)))
        {
            return Err(format!(
                "{}: '{}' has `search = {search}`; only a table is searched, with `search = true`",
                self.surface, component.id
            ));
        }
        if let Some(target) = component.properties.get("filters") {
            let names_a_table = target.as_str().is_some_and(|target| {
                self.components.iter().any(|other| {
                    other.id == target && other.component_type == crate::component::TABLE
                })
            });
            if component.component_type != crate::component::FORM || !names_a_table {
                return Err(format!(
                    "{}: '{}' has `filters = {target}`; a form narrows a table of its own \
                     screen, `filters = \"<table id>\"`",
                    self.surface, component.id
                ));
            }
        }
        // A form's boxes may stand side by side (spec 038); only a form has
        // boxes to stand.
        if let Some(row) = component.properties.get("row")
            && (component.component_type != crate::component::FORM
                || !matches!(row, toml::Value::Boolean(_)))
        {
            return Err(format!(
                "{}: '{}' has `row = {row}`; a form's boxes stand side by side with `row = true`",
                self.surface, component.id
            ));
        }
        // A form may take its boxes from a read on the screen: the read lists
        // one `{ name, label, input, example, checks }` per box and the client
        // draws a `Field` for each. A path no read fills would draw a form with
        // no boxes and no word said, so it is refused here.
        if let Some(field) = component.properties.get("boxes_field")
            && (!component.properties.contains_key("boxes")
                || field.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return Err(format!(
                "{}: '{}' needs boxes and a field name to send them as a list",
                self.surface, component.id
            ));
        }
        if let Some(boxes) = component.properties.get("boxes") {
            if component.component_type != crate::component::FORM {
                return Err(format!(
                    "{}: '{}' has `boxes = {boxes}`; only a form takes its boxes from a read",
                    self.surface, component.id
                ));
            }
            let Some(path) = boxes.as_str().filter(|path| path.starts_with('/')) else {
                return Err(format!(
                    "{}: form '{}' has `boxes = {boxes}`; a path into what the screen read, `boxes = /inputs`",
                    self.surface, component.id
                ));
            };
            let key = path.trim_start_matches('/').split('/').next().unwrap_or("");
            let mut filled: Vec<String> = self
                .reads
                .iter()
                .map(|read| read.key().to_string())
                .collect();
            if let Some(query) = &self.query {
                filled.push(query.key().to_string());
            }
            if !filled.iter().any(|known| known == key) {
                return Err(format!(
                    "{}: form '{}' takes its boxes from '{path}', but the server fills only {filled:?}. Name a read key, or set `key` in [query]",
                    self.surface, component.id
                ));
            }
        }

        // A form opens in a dialog from its own button; nothing else does.
        if let Some(dialog) = component.properties.get("dialog") {
            if component.component_type != crate::component::FORM {
                return Err(format!(
                    "{}: '{}' asks to open in a dialog, and only a form does",
                    self.surface, component.id
                ));
            }
            if !matches!(dialog, toml::Value::Boolean(_)) {
                return Err(format!(
                    "{}: form '{}' has `dialog = {dialog}`; `dialog = true`",
                    self.surface, component.id
                ));
            }
        }
        if component.component_type == crate::component::COLUMNS {
            let children = self
                .components
                .iter()
                .filter(|child| child.parent.as_deref() == Some(component.id.as_str()))
                .count();
            if children == 0 {
                return Err(format!(
                    "{}: columns '{}' hold nothing",
                    self.surface, component.id
                ));
            }
            if let Some(widths) = component.properties.get("widths") {
                let shares = widths.as_array().map(|list| {
                    list.iter()
                        .all(|share| share.as_integer().is_some_and(|share| share > 0))
                        && list.len() == children
                });
                if shares != Some(true) {
                    return Err(format!(
                        "{}: columns '{}' have `widths = {widths}`; one whole share above nought \
                         for each of its {children} columns, such as [5, 7]",
                        self.surface, component.id
                    ));
                }
            }
        }

        if component.component_type == crate::component::FIELD {
            self.check_box(&component.id, &component.properties)?;
        }

        // The door reads anything but `true` as nothing asked.
        for key in [super::OWNER_ONLY, super::ACCEPTS_CODE] {
            if let Some(only) = component.properties.get(key)
                && only.as_bool().is_none()
            {
                return Err(format!(
                    "{}: '{}' has `{key} = {only}`; it is true or false",
                    self.surface, component.id
                ));
            }
        }

        // What a screen about one record reads decides what is offered on it
        // (spec 009): leaving is offered to somebody who is here, coming back
        // to somebody who has left. `when` shows a component while the value
        // at that path is set, `unless` while it is not. And a form or a
        // button that changes the record sends the version the screen read
        // (contract rule 5), from where the screen holds it.
        for key in ["when", "unless", "version", "digest"] {
            let Some(path) = component.properties.get(key) else {
                continue;
            };
            if !path.as_str().is_some_and(|path| path.starts_with('/')) {
                return Err(format!(
                    "{}: '{}' has `{key} = {path}`; a path into what the screen read, \
                     such as `{key} = \"/employee/{}\"`",
                    self.surface,
                    component.id,
                    if key == "version" || key == "digest" {
                        key
                    } else {
                        "archived"
                    }
                ));
            }
            if (key == "version" || key == "digest")
                && component.component_type != crate::component::FORM
                && component.component_type != crate::component::BUTTON
                && component.component_type != crate::component::ARRANGE
            {
                return Err(format!(
                    "{}: '{}' sends a {key} and is not a form, a button or an arranged list; only something \
                     that changes the record sends the {key} it read",
                    self.surface, component.id
                ));
            }
        }

        // A value corrected where it is shown (spec 009). The detail names the
        // action a corrected value is saved through — called with the record's
        // id, the version the screen read and the one field — and each row
        // that may be corrected says with which box. A row with a box on a
        // detail that names no action would be a click that goes nowhere.
        if let Some(update) = component.properties.get("update") {
            let names_an_action = update.as_str().is_some_and(|name| {
                name.contains('.')
                    && !name.starts_with(crate::SCREEN)
                    && !name.starts_with(crate::EXPORT)
            });
            if component.component_type != crate::component::DETAIL
                || !names_an_action
                || !matches!(
                    component.properties.get("record"),
                    Some(toml::Value::String(_))
                )
            {
                return Err(format!(
                    "{}: '{}' has `update = {update}`; a detail whose values are corrected in \
                     place names the action they are saved through, `update = \
                     \"<module>.update\"`, beside the `record` it shows",
                    self.surface, component.id
                ));
            }
        }
        for list in ["rows", "columns"] {
            let Some(toml::Value::Array(entries)) = component.properties.get(list) else {
                continue;
            };
            for entry in entries {
                let Some(edit) = entry.get("edit") else {
                    continue;
                };
                let row = entry
                    .get("field")
                    .and_then(toml::Value::as_str)
                    .unwrap_or("?");
                let id = format!("{}.{row}", component.id);
                // A list is for finding; a value is corrected on its record's
                // screen, as the previous panel did (spec 009, not doing).
                if component.component_type != crate::component::DETAIL {
                    return Err(format!(
                        "{}: '{id}' is corrected in a list; a value is corrected on its \
                         record's screen, in a detail",
                        self.surface
                    ));
                }
                if !component.properties.contains_key("update") {
                    return Err(format!(
                        "{}: detail '{}' has a row that may be corrected and names no action \
                         to save it through. `update = \"<module>.update\"` on the detail",
                        self.surface, component.id
                    ));
                }
                let Some(edit) = edit.as_table() else {
                    return Err(format!(
                        "{}: row '{id}' has `edit = {edit}`; the box it is corrected in, \
                         `edit = {{ input = \"text\" }}`",
                        self.surface
                    ));
                };
                // A password is never shown to be corrected, and a file goes
                // through its own door rather than being typed over.
                if let Some(toml::Value::String(kind)) = edit.get("input")
                    && (kind == crate::input::PASSWORD || kind == crate::input::FILE)
                {
                    return Err(format!(
                        "{}: row '{id}' is corrected with a {kind} box; a value shown on a \
                         record's screen is corrected with a box that shows it",
                        self.surface
                    ));
                }
                if let Some(field) = edit.get("field")
                    && !field.is_str()
                {
                    return Err(format!(
                        "{}: row '{id}' has `field = {field}` in its box; the name the action \
                         takes the value by, `field = \"department\"`",
                        self.surface
                    ));
                }
                self.check_box(&id, edit)?;
            }
        }

        if let Some(buttons) = component.properties.get("buttons") {
            let valid = |button: &toml::Value| {
                let word = |key: &str| button.get(key).and_then(toml::Value::as_str).unwrap_or("");
                word("action").contains('.')
                    && !word("action").contains(':')
                    && word("label").contains('.')
                    && !word("label").starts_with('/')
                    && component_id(word("field"))
                    && button.get("input").is_some_and(toml::Value::is_table)
            };
            if component.component_type != crate::component::TABLE
                || !buttons
                    .as_array()
                    .is_some_and(|list| list.iter().all(valid))
            {
                return Err(format!(
                    "{}: table '{}' buttons need an action, a row field, a label code and input",
                    self.surface, component.id
                ));
            }
        }
        // A row that can be clicked opens a screen.
        //
        // The renderer dispatches `row_action` the way it dispatches a button,
        // and a plain action name calls the action and hands the answer to
        // nothing: `products.list` had `row_action = "products.get"`, so every
        // row of the product list was a click that fetched a product and drew
        // nothing. The check that a named action exists passed, because it
        // does exist — it is simply not a thing a row can open.
        //
        // `screen:<surface>` is the only shape that draws, so it is the only
        // shape allowed. A list with no detail screen yet leaves `row_action`
        // out, as `partners.list` does, and its rows are honestly not
        // clickable.
        if let Some(toml::Value::String(row_action)) = component.properties.get("row_action")
            && !row_action.starts_with("screen:")
        {
            return Err(format!(
                "{}: table '{}' opens '{row_action}' when a row is clicked, which is an action                  rather than a screen. A row click draws something —                  `row_action = \"screen:<module>.detail\"` — or the table has no `row_action`                  and its rows are honestly not clickable",
                self.surface, component.id
            ));
        }
        // A row that is a pointer somewhere else (spec 008): a notice points at
        // the record it is about, which differs row by row, so the click asks
        // the action named here where to go, and goes there. The action is one
        // that answers with `next`; a screen is `row_action`'s, and a table
        // has one or the other.
        if let Some(row_opens) = component.properties.get("row_opens") {
            let names_an_action = row_opens
                .as_str()
                .is_some_and(|name| !name.starts_with("screen:") && name.contains('.'));
            if component.component_type != crate::component::TABLE
                || !names_an_action
                || component.properties.contains_key("row_action")
            {
                return Err(format!(
                    "{}: '{}' has `row_opens = {row_opens}`; a table whose rows point at \
                     different screens names the action that says where, \
                     `row_opens = \"<module>.open\"`, and no `row_action`",
                    self.surface, component.id
                ));
            }
        }

        // A Confirm says where its cancel button goes.
        //
        // The renderer used to default it to `screen:partners.list`, so a
        // confirmation on a product screen sent whoever backed out of it to the
        // partner list — one module's screen name compiled into the client, for
        // every module. No default, for the same reason a picker's `value` has
        // none: the wrong destination looks exactly like the right one until
        // somebody presses it.
        if component.component_type == crate::component::CONFIRM
            && !matches!(
                component.properties.get("cancel"),
                Some(toml::Value::String(_))
            )
        {
            return Err(format!(
                "{}: confirm '{}' does not say where cancelling goes. \
                 `cancel = \"screen:<module>.list\"`, which is checked like every other screen \
                 this one names",
                self.surface, component.id
            ));
        }
        Ok(())
    }
}
