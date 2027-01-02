//! What a screen points at, and the checks that span the whole screen:
//! its tree, its boards and where its tables read their rows.

use super::*;

impl SurfaceDef {
    /// Every action and surface this screen points at. A button that names
    /// something nobody wrote is a dead button, and it should be caught here.
    pub fn references(&self) -> Vec<String> {
        let mut names = Vec::new();
        if let Some(query) = &self.query {
            names.push(query.action.clone());
        }
        for read in &self.reads {
            names.push(read.action.clone());
        }
        for component in &self.components {
            // `from` is a record picker's list action: a picker over a module
            // nobody built should be a failing test, not an empty dropdown.
            //
            // `cancel` and `back` are here because the renderer dispatches them
            // exactly like `action`: a Confirm's cancel button and a Refusal's
            // way out are both `ctx.dispatch(...)`. Left out, they were two
            // screen names nothing checked — the one kind of dead button this
            // function exists to catch.
            //
            // `update` is the action a detail's corrected value is saved
            // through (spec 009), and a row corrected with a picker names its
            // list the way a form's picker does.
            for key in [
                "action",
                "submit",
                "row_action",
                "row_opens",
                "after",
                "from",
                "cancel",
                "back",
                "update",
                // What an arranged list is kept and put back with (spec 038).
                "save",
                "reset",
                // Dragging a card calls the record's own action (spec 178).
                "move",
                // A text box that offers places for what was typed asks this
                // action (spec 192). Left out, it would be a box that calls
                // something nobody checked.
                "suggest",
            ] {
                if let Some(toml::Value::String(name)) = component.properties.get(key) {
                    // Going back names no screen (spec 080).
                    if key == "after" && name == crate::BACK {
                        continue;
                    }
                    names.push(name.clone());
                }
            }
            if let Some(toml::Value::Array(buttons)) = component.properties.get("buttons") {
                names.extend(
                    buttons
                        .iter()
                        .filter_map(|button| button.get("action")?.as_str().map(str::to_owned)),
                );
            }
            for edit in edits(component) {
                if let Some(toml::Value::String(from)) = edit.get("from") {
                    names.push(from.clone());
                }
            }
        }
        names
    }

    /// Check what a definition promises before a browser finds out the hard
    /// way: every component type must be in the catalog, every parent must
    /// exist, and there must be exactly one root.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen_open = Vec::new();
        for open in &self.open {
            if open.field.is_empty()
                || !open
                    .field
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                || !seen_open.iter().all(|other| other != &open.field)
            {
                return Err(format!(
                    "{}: `open` field {:?} is a plain word, named once",
                    self.surface, open.field
                ));
            }
            seen_open.push(open.field.clone());
        }
        // A screen read for a period opens on one the catalog names, and is
        // about the period rather than a record.
        if let Some(period) = &self.period
            && (!crate::period::ALL.contains(&period.as_str())
                || period == "between"
                || self.about.is_some())
        {
            return Err(format!(
                "{}: `period = {period:?}`; a screen read for a period opens on one of {:?} \
                 other than two chosen days, and is about no record",
                self.surface,
                crate::period::ALL
            ));
        }
        if let Some(subject) = &self.subject
            && (self.about.is_none()
                || subject.is_empty()
                || !subject
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return Err(format!(
                "{}: `subject = {subject:?}`; the record a screen opens on is a plain word, \
                 on a screen with an `about`",
                self.surface
            ));
        }
        if self.follows && (self.about.is_none() || self.query.is_none()) {
            return Err(format!(
                "{}: a screen that follows its record needs an `about` and a `query`",
                self.surface
            ));
        }
        let roots: Vec<&ComponentDef> = self
            .components
            .iter()
            .filter(|c| c.parent.is_none())
            .collect();
        if roots.len() != 1 {
            return Err(format!(
                "{}: expected one root component, found {}",
                self.surface,
                roots.len()
            ));
        }
        // A2UI 1.0 draws a surface from the component called `root` (spec
        // 208). A fill's root hangs in another screen, and is checked there.
        if self.fills.is_none() && roots[0].id != crate::ROOT {
            return Err(format!(
                "{}: the root component is called '{}'; A2UI draws a surface from one \
                 called '{}'",
                self.surface,
                roots[0].id,
                crate::ROOT
            ));
        }
        for component in &self.components {
            if !component_id(&component.id) {
                return Err(format!(
                    "{}: component id '{}' is not an identifier (letters, digits and \
                     underscores, not starting with a digit)",
                    self.surface, component.id
                ));
            }
            if !crate::component::ALL.contains(&component.component_type.as_str()) {
                return Err(format!(
                    "{}: component '{}' is not in the catalog {CATALOG_ID}",
                    self.surface, component.component_type
                ));
            }
            if let Some(parent) = &component.parent
                && !self.components.iter().any(|c| &c.id == parent)
            {
                return Err(format!(
                    "{}: component '{}' names a parent '{parent}' that does not exist",
                    self.surface, component.id
                ));
            }
            self.check_shapes(component)?;
            self.check_rows_land(component)?;
            self.check_board(component)?;
        }
        Ok(())
    }

    /// A list that shows a `stage` or a `state` is a board (spec 178).
    ///
    /// Called once, after a screen is filled and before it is checked, so a
    /// drag is still taken off for someone who may not make that change. It
    /// is not called again when the messages are built: doing it there would
    /// put the drag back. An authored `group` stays. `stage` wins over
    /// `state`; `stage_name` is a label, not the field. A drag is the one
    /// form on this screen that writes that field of the list itself and
    /// sends the version the screen read. A filter is not that form, and a
    /// list of another record (the activities on a card) is not that list.
    ///
    /// Only a group the surface **wrote** opens as a board (`board_first`).
    /// A board inferred from a state is the same rows grouped, and a person
    /// looking for one order reads rows first; the board stays one press
    /// away. That is a deliberate choice, not a guess from a column: a
    /// pipeline opens as a board and a list of sales orders as a list.
    pub fn infer_boards(&mut self) {
        let writes = self.field_writes();
        let listed = self.query.as_ref().map(|query| query.key().to_string());
        for component in &mut self.components {
            if component.component_type != crate::component::TABLE {
                continue;
            }
            let authored = component.properties.contains_key("group");
            let field = if let Some(name) = component
                .properties
                .get("group")
                .and_then(toml::Value::as_str)
            {
                name.to_string()
            } else if let Some(column) = board_column(&component.properties) {
                let BoardColumn {
                    field,
                    prefix,
                    options,
                } = column;
                component
                    .properties
                    .insert("group".into(), toml::Value::String(field.clone()));
                if let Some(prefix) = prefix
                    && !component.properties.contains_key("group_prefix")
                {
                    component
                        .properties
                        .insert("group_prefix".into(), toml::Value::String(prefix));
                }
                if let Some(options) = options
                    && !component.properties.contains_key("group_options")
                {
                    component.properties.insert(
                        "group_options".into(),
                        toml::Value::Array(options.into_iter().map(toml::Value::String).collect()),
                    );
                }
                field
            } else {
                continue;
            };
            if authored {
                // A screen that names its own group is a pipeline or a
                // project: its board is what its reader came for.
                component
                    .properties
                    .insert("board_first".into(), toml::Value::Boolean(true));
            }
            if component.properties.contains_key("move") {
                continue;
            }
            let Some(key) = listed.as_deref() else {
                continue;
            };
            let rows = component
                .properties
                .get("rows")
                .and_then(toml::Value::as_str)
                .unwrap_or("");
            if rows.trim_start_matches('/') != key {
                continue;
            }
            let Some(action) = writes
                .iter()
                .find(|(name, _)| name == &field)
                .map(|(_, action)| action.clone())
            else {
                continue;
            };
            component
                .properties
                .insert("move".into(), toml::Value::String(action));
            if !component.properties.contains_key("move_field") {
                component
                    .properties
                    .insert("move_field".into(), toml::Value::String(field));
            }
        }
    }

    /// The first form that writes a field of an existing row: not a filter,
    /// an action rather than a screen, and it sends the version it read.
    fn field_writes(&self) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for form in &self.components {
            if form.component_type != crate::component::FORM
                || form.properties.contains_key("filters")
            {
                continue;
            }
            let Some(action) = form.properties.get("submit").and_then(toml::Value::as_str) else {
                continue;
            };
            if !action.contains('.') || action.starts_with("screen:") {
                continue;
            }
            let versioned = form
                .properties
                .get("version")
                .and_then(toml::Value::as_str)
                .is_some_and(|path| path.starts_with('/'));
            if !versioned {
                continue;
            }
            for child in &self.components {
                if child.component_type != crate::component::FIELD
                    || child.parent.as_deref() != Some(form.id.as_str())
                {
                    continue;
                }
                let Some(field) = child.properties.get("field").and_then(toml::Value::as_str)
                else {
                    continue;
                };
                if found.iter().any(|(known, _)| known == field) {
                    continue;
                }
                found.push((field.to_string(), action.to_string()));
            }
        }
        found
    }

    /// A table whose cards are grouped by one field (spec 178).
    ///
    /// `group` is that field. `move` is the record's own action a drag calls,
    /// so the rules of that action still apply. A screen is not an action, and
    /// a field name that is not a plain word would not be a key of the row.
    fn check_board(&self, component: &ComponentDef) -> Result<(), String> {
        let group = component.properties.get("group");
        let move_to = component.properties.get("move");
        if group.is_none() && move_to.is_none() {
            return Ok(());
        }
        if component.component_type != crate::component::TABLE {
            return Err(format!(
                "{}: component '{}' is not a table and names a board (`group` / `move`)",
                self.surface, component.id
            ));
        }
        if group
            .and_then(toml::Value::as_str)
            .is_none_or(|name| !plain_word(name))
        {
            return Err(format!(
                "{}: table '{}' has `group = {group:?}`; the field cards are grouped by is a \
                 plain word, `group = \"stage\"`",
                self.surface, component.id
            ));
        }
        if let Some(action) = move_to {
            let names_an_action = action
                .as_str()
                .is_some_and(|name| name.contains('.') && !name.starts_with("screen:"));
            if !names_an_action {
                return Err(format!(
                    "{}: table '{}' has `move = {action}`; dragging a card calls the record's \
                     own action, `move = \"crm.move\"`, not a screen",
                    self.surface, component.id
                ));
            }
        }
        for key in [
            "group_label",
            "move_field",
            "card",
            "group_column_value",
            "group_column_label",
        ] {
            if let Some(value) = component.properties.get(key)
                && value.as_str().is_none_or(|name| !plain_word(name))
            {
                return Err(format!(
                    "{}: table '{}' has `{key} = {value}`; that names a field, a plain word",
                    self.surface, component.id
                ));
            }
        }
        if let Some(options) = component.properties.get("group_options") {
            let listed = options.as_array().is_some_and(|items| {
                !items.is_empty()
                    && items
                        .iter()
                        .all(|item| item.as_str().is_some_and(plain_word))
            });
            if !listed {
                return Err(format!(
                    "{}: table '{}' has `group_options = {options}`; a list of the stored \
                     values, `group_options = [\"todo\", \"doing\", \"done\"]`",
                    self.surface, component.id
                ));
            }
        }
        if let Some(prefix) = component.properties.get("group_prefix")
            && prefix.as_str().is_none_or(str::is_empty)
        {
            return Err(format!(
                "{}: table '{}' has `group_prefix = {prefix}`; a dictionary prefix, \
                 `group_prefix = \"project.task_state.\"`",
                self.surface, component.id
            ));
        }
        if let Some(columns) = component.properties.get("group_columns")
            && columns.as_str().is_none_or(|path| !path.starts_with('/'))
        {
            return Err(format!(
                "{}: table '{}' has `group_columns = {columns}`; a path into the data, \
                 `group_columns = \"/leadStages\"`",
                self.surface, component.id
            ));
        }
        Ok(())
    }

    /// A table reads its rows from where the server puts them.
    ///
    /// The server fills the data model under the screen's query key and under
    /// each picker's action, and nowhere else. A table bound anywhere else is
    /// drawn empty, with nothing refused and nothing in the log: `stock.list`
    /// bound `/stock.list` while its rows landed under `/stock`, so the batch
    /// list showed no batches from the day it was written.
    fn check_rows_land(&self, component: &ComponentDef) -> Result<(), String> {
        if component.component_type != crate::component::TABLE {
            return Ok(());
        }
        let Some(toml::Value::String(rows)) = component.properties.get("rows") else {
            return Ok(());
        };
        let key = rows.trim_start_matches('/').split('/').next().unwrap_or("");
        let mut filled: Vec<String> = self.pickers().into_iter().map(|p| p.key).collect();
        if let Some(query) = &self.query {
            filled.push(query.key().to_string());
        }
        filled.extend(self.reads.iter().map(|read| read.key().to_string()));
        if filled.iter().any(|k| k == key) {
            return Ok(());
        }
        Err(format!(
            "{}: table '{}' reads its rows from '{rows}', but the server fills only \
             {filled:?}. Bind it to the query's key, or set `key` in [query]",
            self.surface, component.id
        ))
    }
}
