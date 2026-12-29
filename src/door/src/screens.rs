//! Screen facts shared by the server and mounted products.
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionKind, Registry, ReviewField};

#[derive(Default)]
struct FormFields<'a> {
    inputs: Vec<(&'a str, &'a str)>,
    drafts: Vec<xlarge_platform::registry::DraftField>,
    reviews: std::collections::BTreeMap<(String, String), ReviewField>,
}

/// A field as the browser sends it, which is not how a screen's file spells it.
fn wire(field: &str) -> String {
    xlarge_catalog::surface::camel_case(field)
}

/// Every submitting form can supply review labels. Only dialog forms
/// may be filled by a draft (spec 150, B).
fn form_fields<'a>(
    registry: &Registry,
    def: &'a xlarge_catalog::SurfaceDef,
    submits: &[String],
) -> Result<FormFields<'a>> {
    for submit in submits {
        // Navigation, public sign-in and requests in words bypass the registry.
        if xlarge_catalog::screen_of(submit).is_some()
            || submit == xlarge_platform::agents::ASK
            || (def.surface.starts_with("auth.") && submit.starts_with("auth."))
        {
            continue;
        }
        registry.get(submit)?;
    }
    let forms: Vec<_> = def
        .components
        .iter()
        .filter(|component| component.component_type == xlarge_catalog::component::FORM)
        .filter_map(|component| {
            let submit = component.properties.get("submit")?.as_str()?;
            Some((component, submit))
        })
        .collect();
    let mut fields = FormFields::default();
    for component in &def.components {
        // Only columns explicitly bound to this action describe its input rows.
        let props = &component.properties;
        if let Some(action) = props.get("review_action").and_then(toml::Value::as_str)
            && let Some(columns) = props.get("columns").and_then(toml::Value::as_array)
        {
            for column in columns {
                let Some(key) = column.get("review_field").and_then(toml::Value::as_str) else {
                    continue;
                };
                let label = column
                    .get("label")
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default();
                let format = column
                    .get("format")
                    .and_then(toml::Value::as_str)
                    .unwrap_or("record");
                fields.reviews.insert(
                    (
                        action.to_string(),
                        format!("{}.{}", component.id, wire(key)),
                    ),
                    ReviewField {
                        label: label.to_string(),
                        format: format.to_string(),
                        lookup: column
                            .get("review_lookup")
                            .and_then(toml::Value::as_str)
                            .map(str::to_owned),
                        coded: false,
                    },
                );
            }
        }
        if component.component_type != xlarge_catalog::component::FIELD {
            continue;
        }
        let Some(parent) = component.parent.as_deref() else {
            continue;
        };
        let Some((form, submit)) = forms.iter().find(|(form, _)| form.id == parent) else {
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
        fields.inputs.push((submit, field));
        let input = component
            .properties
            .get("input")
            .and_then(toml::Value::as_str)
            .unwrap_or("text");
        let label = component
            .properties
            .get("label")
            .and_then(toml::Value::as_str)
            .unwrap_or_default();
        fields.reviews.insert(
            (submit.to_string(), wire(field)),
            ReviewField {
                label: label.to_string(),
                // A money box says how its figure is typed, not which currency
                // it is in: the card names one only where the write does.
                format: if input == "money" { "amount" } else { input }.to_string(),
                lookup: None,
                coded: props
                    .get("value")
                    .and_then(toml::Value::as_str)
                    .is_some_and(|value| value != "id"),
            },
        );
        if form.properties.get("dialog").and_then(toml::Value::as_bool) != Some(true) {
            continue;
        }
        fields.drafts.push(xlarge_platform::registry::DraftField {
            field: field.to_string(),
            input: input.to_string(),
            form: form.id.clone(),
            submit: (*submit).to_string(),
        });
    }
    for lookup in fields
        .reviews
        .values()
        .filter_map(|field| field.lookup.as_deref())
    {
        if registry.get(lookup)?.kind != ActionKind::Read {
            return Err(AppError::internal("surface.invalid"));
        }
    }
    Ok(fields)
}

/// Register screens a turn can open. Only the host may allow a screen to
/// be omitted when a required action is missing.
pub fn declare(
    registry: &mut Registry,
    surfaces: Vec<(&str, &str)>,
    optional: impl Fn(&str) -> bool,
) -> Result<()> {
    declare_with(registry, surfaces, optional, None)
}

// A mounted product can lack a host query, but its forms must still be valid.
pub(crate) fn declare_with(
    registry: &mut Registry,
    surfaces: Vec<(&str, &str)>,
    optional: impl Fn(&str) -> bool,
    mount: Option<&crate::mount::Mount>,
) -> Result<()> {
    let mut facts = Vec::new();
    'screen: for (_, text) in surfaces {
        let mut def = xlarge_catalog::SurfaceDef::parse(text).map_err(|err| {
            tracing::error!(error = %err, "a screen is invalid");
            AppError::internal("surface.invalid")
        })?;
        let permission = match &def.query {
            Some(query) => match registry.get(&query.action) {
                Ok(action) => Some(action.permission.to_string()),
                Err(err) if err.code == "action.unknown" && optional(&def.surface) => {
                    continue;
                }
                Err(err) => return Err(err),
            },
            None => None,
        };
        // A mounted detail screen can also offer a host dialog (for example
        // erasure on a partner). Its absence does not remove the detail read.
        if let Some(mount) = mount {
            for component in &mut def.components {
                let props = &mut component.properties;
                if let Some(submit) = props.get("submit").and_then(toml::Value::as_str)
                    && xlarge_catalog::screen_of(submit).is_none()
                    && submit != xlarge_platform::agents::ASK
                    && !mount.covers_action(submit)
                    && registry.get(submit).is_err()
                {
                    if def.query.is_none() {
                        continue 'screen;
                    }
                    props.remove("submit");
                }
            }
        }
        let submits: Vec<String> = def
            .components
            .iter()
            .filter_map(|component| component.properties.get("submit"))
            .filter_map(|submit| submit.as_str())
            .map(str::to_string)
            .collect();
        let FormFields {
            inputs,
            drafts,
            reviews,
        } = match form_fields(registry, &def, &submits) {
            Ok(fields) => fields,
            Err(err)
                if err.code == "action.unknown" && mount.is_none() && optional(&def.surface) =>
            {
                continue;
            }
            Err(err) => return Err(err.with("surface", &def.surface)),
        };
        for (submit, field) in inputs {
            registry.declare_input(submit, field);
        }
        let only_writes = def.query.is_none()
            && def.reads.is_empty()
            && !submits.is_empty()
            && submits.iter().all(|action| {
                registry
                    .get(action)
                    .is_ok_and(|def| def.kind == ActionKind::Write)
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
            record: def
                .query
                .as_ref()
                .zip(def.about.as_ref())
                .map(|(query, about)| (query.action.clone(), about.clone())),
            reads: !def.reads.is_empty(),
            only_writes,
            submits,
            needs_record,
            open_fields: def.open.into_iter().map(|open| open.field).collect(),
            draft_fields: drafts,
            review_fields: reviews,
            components,
        });
    }
    registry.declare_screens(facts)
}
