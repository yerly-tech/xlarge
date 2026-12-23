//! Screen facts shared by the server and mounted products.
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::Registry;

/// Gather direct form fields by submit action. Only dialog forms can also
/// supply draft fields.
fn draft_fields(
    registry: &mut Registry,
    def: &xlarge_catalog::SurfaceDef,
) -> Vec<xlarge_platform::registry::DraftField> {
    let forms: Vec<(&str, &str, bool)> = def
        .components
        .iter()
        .filter(|component| component.component_type == xlarge_catalog::component::FORM)
        .filter_map(|component| {
            let submit = component.properties.get("submit")?.as_str()?;
            let dialog = component
                .properties
                .get("dialog")
                .and_then(toml::Value::as_bool)
                == Some(true);
            Some((component.id.as_str(), submit, dialog))
        })
        .collect();
    let mut fields = Vec::new();
    for component in &def.components {
        if component.component_type != xlarge_catalog::component::FIELD {
            continue;
        }
        let Some(parent) = component.parent.as_deref() else {
            continue;
        };
        let Some((form, submit, dialog)) = forms.iter().find(|(id, _, _)| *id == parent) else {
            continue;
        };
        let Some(field) = component
            .properties
            .get("field")
            .and_then(toml::Value::as_str)
        else {
            continue;
        };
        if field.is_empty() {
            continue;
        }
        registry.declare_input(submit, field);
        if !dialog {
            continue;
        }
        let input = component
            .properties
            .get("input")
            .and_then(toml::Value::as_str)
            .unwrap_or("text");
        fields.push(xlarge_platform::registry::DraftField {
            field: field.to_string(),
            input: input.to_string(),
            form: (*form).to_string(),
            submit: (*submit).to_string(),
        });
    }
    fields
}

/// Every screen, as `screen.open` needs it (spec 150). A query that names an
/// action this build does not have stops the boot.
pub fn declare(
    registry: &mut Registry,
    surfaces: Vec<(&str, &str)>,
    optional: impl Fn(&str) -> bool,
) -> Result<()> {
    let mut facts = Vec::new();
    for (_, text) in surfaces {
        let def = xlarge_catalog::SurfaceDef::parse(text).map_err(|err| {
            tracing::error!(error = %err, "a screen is invalid");
            AppError::internal("surface.invalid")
        })?;
        let permission = match &def.query {
            Some(query) => match registry.get(&query.action) {
                Ok(action) => Some(action.permission.to_string()),
                // Scripts stay out of the registry until the server offers
                // them. Their screens are still compiled in; the menu already
                // hides them. A missing action on any other screen stops the
                // boot.
                Err(err) if err.code == "action.unknown" && optional(&def.surface) => {
                    continue;
                }
                Err(err) => return Err(err),
            },
            None => None,
        };
        let submits: Vec<String> = def
            .components
            .iter()
            .filter_map(|component| component.properties.get("submit"))
            .filter_map(|submit| submit.as_str())
            .map(str::to_string)
            .collect();
        let only_writes = def.query.is_none()
            && def.reads.is_empty()
            && !submits.is_empty()
            && submits.iter().all(|action| {
                registry
                    .get(action)
                    .is_ok_and(|def| def.kind == xlarge_platform::registry::ActionKind::Write)
            });
        let needs_record = def.about.is_some() || def.reads.iter().any(|read| read.about.is_some());
        let module = def.surface.split('.').next().unwrap_or("").to_string();
        if let Some(query) = &def.query {
            if let Some(field) = &def.about {
                registry.declare_input(&query.action, field);
            }
            // As in http::drawn, only a table with a search box receives query.
            if crate::http::searches(&def, query.key()) {
                registry.declare_input(&query.action, "query");
            }
            if query.page_size.is_some() && def.about.is_none() {
                registry.declare_list(&query.action);
            }
        }
        let draft_fields = draft_fields(registry, &def);
        let components = def
            .components
            .iter()
            .map(|component| xlarge_platform::registry::ComponentFact {
                id: component.id.clone(),
                kind: component.component_type.clone(),
                parent: component.parent.clone(),
                submit: component
                    .properties
                    .get("submit")
                    .and_then(toml::Value::as_str)
                    .map(str::to_string),
                dialog: component
                    .properties
                    .get("dialog")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false),
            })
            .collect();
        facts.push(xlarge_platform::registry::ScreenFact {
            id: def.surface,
            title: def.title,
            module,
            permission,
            has_query: def.query.is_some(),
            reads: !def.reads.is_empty(),
            only_writes,
            submits,
            needs_record,
            open_fields: def.open.into_iter().map(|open| open.field).collect(),
            draft_fields,
            components,
        });
    }
    registry.declare_screens(facts)
}
