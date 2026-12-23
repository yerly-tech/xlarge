//! The screens this build serves: the server's own, the fills hung in them, and
//! what the import, the calendar, the guides and `screen.open` read from them.

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{Registry, ReviewField};

use super::{dictionary, manifests, surfaces};

/// The part of `modules_in_this_build!` that lists the screens.
macro_rules! screens_in_this_build {
    ($($module:ident),* $(,)?) => {
        /// Every screen in this build: the platform's own, then each module's.
        pub fn surfaces() -> Vec<(&'static str, &'static str)> {
            let mut all: Vec<(&'static str, &'static str)> = Vec::new();
            all.extend(xlarge_platform::SURFACES.iter().copied());
            all.extend(WORKSPACE_SURFACES.iter().copied());
            $(all.extend($module::SURFACES.iter().copied());)*
            for extra in crate::extras::all() {
                all.extend(extra.surfaces().iter().copied());
            }
            all
        }
    };
}
pub(super) use screens_in_this_build;

/// The owner's screens for setting the workspace up (spec 081), beside their
/// actions in `crate::workspace`, for the owner's takeout (spec 082), beside
/// theirs in `crate::takeout`, and for a group of workspaces (spec 083), in
/// `crate::group`: the server's own.
pub(super) const WORKSPACE_SURFACES: [(&str, &str); 10] = [
    (
        "workspace.menu",
        include_str!("../../surfaces/workspace-menu.toml"),
    ),
    (
        "workspace.modules",
        include_str!("../../surfaces/workspace-modules.toml"),
    ),
    (
        "workspace.subscription",
        include_str!("../../surfaces/workspace-subscription.toml"),
    ),
    (
        "workspace.module",
        include_str!("../../surfaces/workspace-module.toml"),
    ),
    (
        "workspace.preset",
        include_str!("../../surfaces/workspace-preset.toml"),
    ),
    (
        "workspace.takeouts",
        include_str!("../../surfaces/workspace-takeouts.toml"),
    ),
    (
        "workspace.takeout",
        include_str!("../../surfaces/workspace-takeout.toml"),
    ),
    (
        "workspace.takeout_file",
        include_str!("../../surfaces/workspace-takeout-file.toml"),
    ),
    (
        "workspace.group",
        include_str!("../../surfaces/workspace-group.toml"),
    ),
    (
        "workspace.group_figures",
        include_str!("../../surfaces/workspace-group-figures.toml"),
    ),
];

/// How to set the workspace up, in three languages (spec 081), the hosted
/// service's sign-up, free and paid modules (spec 084), the owner's takeout
/// (spec 082) and a group of workspaces (spec 083).
pub(super) const WORKSPACE_HELP: [&str; 15] = [
    include_str!("../../help/workspace.en.md"),
    include_str!("../../help/workspace.tr.md"),
    include_str!("../../help/workspace.de.md"),
    include_str!("../../help/hosted.en.md"),
    include_str!("../../help/hosted.tr.md"),
    include_str!("../../help/hosted.de.md"),
    include_str!("../../help/subscription.en.md"),
    include_str!("../../help/subscription.tr.md"),
    include_str!("../../help/subscription.de.md"),
    include_str!("../../help/takeout.en.md"),
    include_str!("../../help/takeout.tr.md"),
    include_str!("../../help/takeout.de.md"),
    include_str!("../../help/group.en.md"),
    include_str!("../../help/group.tr.md"),
    include_str!("../../help/group.de.md"),
];

/// Every form that takes a file, as the import reads its columns.
///
/// A form says `import = true` beside its `submit`. Its fields become the
/// columns a spreadsheet may have, each known by its field name in either
/// spelling and by its label in every language this build speaks; a choice is
/// known by its value or its label. Built from the surfaces rather than
/// declared a second time, so a field added to a form is a column the next
/// file may carry.
/// Every module's calendar entries (spec 111), as its manifest declares
/// them.
pub fn calendar_entries() -> Vec<xlarge_platform::calendar::Entry> {
    manifests()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|manifest| {
            let module = manifest.key.clone();
            manifest
                .calendar
                .into_iter()
                .map(move |entry| xlarge_platform::calendar::Entry {
                    module: module.clone(),
                    action: entry.action,
                    label: entry.label,
                })
        })
        .collect()
}

pub fn import_targets() -> Result<Vec<xlarge_platform::import::Target>> {
    use xlarge_platform::import::{Choice, Column, Target, fold};
    let words: Vec<serde_json::Value> = xlarge_platform::i18n::LANGUAGES
        .iter()
        .map(|language| dictionary(language))
        .collect::<Result<_>>()?;
    let said = |code: &str| -> Vec<String> {
        words
            .iter()
            .filter_map(|w| w.get(code).and_then(|v| v.as_str()))
            .map(fold)
            .collect()
    };
    let text = |table: &toml::Table, key: &str| -> String {
        table
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let mut targets = vec![];
    for (_, source) in surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(source)
            .map_err(|_| AppError::internal("imports.bad_surface"))?;
        let Some(form) = def.components.iter().find(|c| {
            c.component_type == xlarge_catalog::component::FORM
                && c.properties.get("import").and_then(toml::Value::as_bool) == Some(true)
        }) else {
            continue;
        };
        // Only the fields inside the import form: a screen may carry other
        // forms (a bank's lines: a bulk match beside the line form).
        let inside = |field: &xlarge_catalog::ComponentDef| {
            let mut at = field.parent.as_deref();
            // A tree is never deeper than it has components.
            for _ in 0..def.components.len() {
                let Some(parent) = at else { break };
                if parent == form.id {
                    return true;
                }
                at = def
                    .components
                    .iter()
                    .find(|c| c.id == parent)
                    .and_then(|c| c.parent.as_deref());
            }
            false
        };
        let mut columns = vec![];
        for field in def
            .components
            .iter()
            .filter(|c| c.component_type == xlarge_catalog::component::FIELD && inside(c))
        {
            let p = &field.properties;
            let raw = text(p, "field");
            let wire = xlarge_catalog::surface::camel_case(&raw);
            let label = text(p, "label");
            let checks: Vec<String> = p
                .get("checks")
                .and_then(toml::Value::as_array)
                .map(|all| {
                    all.iter()
                        .filter_map(|c| c.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let prefix = text(p, "option_prefix");
            let options = p
                .get("options")
                .and_then(toml::Value::as_array)
                .map(|all| {
                    all.iter()
                        .filter_map(|o| o.as_str())
                        .map(|value| {
                            let mut names = vec![fold(value)];
                            names.extend(said(&format!("{prefix}{value}")));
                            Choice {
                                value: value.to_string(),
                                names,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut names = vec![fold(&raw), fold(&wire)];
            names.extend(said(&label));
            columns.push(Column {
                field: wire,
                label,
                kind: text(p, "input"),
                required: checks.iter().any(|c| c == xlarge_catalog::check::REQUIRED),
                checks,
                options,
                names,
            });
        }
        targets.push(Target {
            action: text(&form.properties, "submit"),
            title: def.title.clone(),
            columns,
        });
    }
    Ok(targets)
}

/// Whether a fill draws a chart other than a sparkline, which sits beside the
/// figures as one of them (spec 038).
fn draws_a_chart(def: &xlarge_catalog::SurfaceDef) -> bool {
    def.components.iter().any(|component| {
        component.component_type == xlarge_catalog::component::CHART
            && component
                .properties
                .get("kind")
                .and_then(toml::Value::as_str)
                != Some("sparkline")
    })
}

/// The fills of one screen's slots (ADR 0025), by the screen they fill:
/// `(fill name, fill text)`. Worked out once per process, because the build
/// cannot change while it runs.
fn fills_of(surface: &str) -> &'static [(&'static str, &'static str)] {
    static FILLS: std::sync::OnceLock<
        std::collections::HashMap<String, Vec<(&'static str, &'static str)>>,
    > = std::sync::OnceLock::new();
    FILLS
        .get_or_init(|| {
            let mut by_screen: std::collections::HashMap<String, Vec<_>> =
                std::collections::HashMap::new();
            for (name, text) in surfaces() {
                let Ok(def) = xlarge_catalog::SurfaceDef::parse(text) else {
                    continue;
                };
                if let Some((into, _)) = def.fills_into() {
                    by_screen.entry(into.to_string()).or_default().push((
                        name,
                        text,
                        (def.order.unwrap_or(i64::MAX), draws_a_chart(&def)),
                    ));
                }
            }
            // In the order the fills ask for, and the build's otherwise; of
            // two that ask for the same place, the figures before the charts
            // (spec 213, 3C: a summary reads its numbers, then their shape).
            by_screen
                .into_iter()
                .map(|(screen, mut fills)| {
                    fills.sort_by_key(|(_, _, order)| *order);
                    (
                        screen,
                        fills
                            .into_iter()
                            .map(|(name, text, _)| (name, text))
                            .collect(),
                    )
                })
                .collect()
        })
        .get(surface)
        .map_or(&[], Vec::as_slice)
}

/// A screen with every fill of its slots hung in, from the modules this
/// workspace has been granted (ADR 0025). A fill from a module the workspace
/// does not have is not there at all — revoke the module and its mark leaves
/// every screen it was on.
pub fn filled(
    def: xlarge_catalog::SurfaceDef,
    ctx: Option<&xlarge_platform::context::Ctx>,
) -> Result<xlarge_catalog::SurfaceDef> {
    let Some(ctx) = ctx else {
        return Ok(def);
    };
    let surface = def.surface.clone();
    // And the card of the workspace's own fields, on a screen about one
    // record of a kind (spec 134): the platform's, so in every workspace.
    Ok(hang(def, fills_of(&surface), |name| ctx.may_use(name))?
        .with_own_fields()
        .with_activities())
}

/// The kinds of record a field of the workspace's own may be added to (spec
/// 134): each kind a screen about one record reads its history with, and
/// the module whose screen it is. Worked out once per process.
pub fn own_field_kinds() -> &'static [xlarge_platform::fields::Kind] {
    static KINDS: std::sync::OnceLock<Vec<xlarge_platform::fields::Kind>> =
        std::sync::OnceLock::new();
    KINDS.get_or_init(|| {
        let mut kinds: Vec<xlarge_platform::fields::Kind> = Vec::new();
        for (_, text) in surfaces() {
            let Ok(def) = xlarge_catalog::SurfaceDef::parse(text) else {
                continue;
            };
            let Some((kind, _)) = def.record_kind() else {
                continue;
            };
            if kinds.iter().any(|known| known.kind == kind) {
                continue;
            }
            let module = xlarge_platform::entitlement::module_of(&def.surface);
            kinds.push(xlarge_platform::fields::Kind {
                kind: Box::leak(kind.to_string().into_boxed_str()),
                module: Box::leak(module.to_string().into_boxed_str()),
            });
        }
        kinds.sort_by_key(|known| known.kind);
        kinds
    })
}

/// Hang these fills in a screen, each one only when its module may be used.
pub(super) fn hang(
    def: xlarge_catalog::SurfaceDef,
    fills: &[(&str, &str)],
    may_use: impl Fn(&str) -> bool,
) -> Result<xlarge_catalog::SurfaceDef> {
    let mut def = def;
    for (name, text) in fills {
        if !may_use(name) {
            continue;
        }
        let fill = xlarge_catalog::SurfaceDef::parse(text).map_err(|err| {
            tracing::error!(fill = %name, error = %err, "a fill is invalid");
            AppError::internal("surface.invalid")
        })?;
        def = def.with_fill(&fill).map_err(|err| {
            tracing::error!(fill = %name, %err, "a fill does not fit its screen");
            AppError::internal("surface.invalid")
        })?;
    }
    Ok(def)
}

#[derive(Default)]
struct FormFields {
    drafts: Vec<xlarge_platform::registry::DraftField>,
    reviews: std::collections::BTreeMap<(String, String), ReviewField>,
}

/// Every submitting form can supply review labels. Only dialog forms
/// may be filled by a draft (spec 150, B).
fn form_fields(def: &xlarge_catalog::SurfaceDef) -> FormFields {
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
                    (action.to_string(), format!("{}.{key}", component.id)),
                    ReviewField {
                        label: label.to_string(),
                        format: format.to_string(),
                        lookup: column
                            .get("review_lookup")
                            .and_then(toml::Value::as_str)
                            .map(str::to_owned),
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
            (submit.to_string(), field.to_string()),
            ReviewField {
                label: label.to_string(),
                format: input.to_string(),
                lookup: None,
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
    fields
}

/// The written guides this build ships (spec 150, part D). Each sentence is
/// a dictionary code in tr, en and de. A missing word stops the boot.
pub(super) fn guide_files() -> Result<Vec<xlarge_platform::agents::guide::Guide>> {
    // The file, not the crate name: a module is named once, in
    // `modules_in_this_build!`, and nowhere else.
    const FILES: [&str; 1] = [include_str!(
        "../../../../modules/invoice/guides/first.toml"
    )];
    let mut guides = Vec::new();
    for text in FILES {
        guides.push(xlarge_platform::agents::guide::parse(text)?);
    }
    for language in ["tr", "en", "de"] {
        let words = dictionary(language)?;
        let Some(map) = words.as_object() else {
            return Err(AppError::internal("guide.invalid").with("language", language));
        };
        for guide in &guides {
            if !map.contains_key(&guide.title) {
                return Err(AppError::internal("guide.invalid")
                    .with("language", language)
                    .with("code", &guide.title));
            }
            for step in &guide.steps {
                if !map.contains_key(&step.sentence) {
                    return Err(AppError::internal("guide.invalid")
                        .with("language", language)
                        .with("code", &step.sentence));
                }
            }
        }
    }
    Ok(guides)
}

/// Every screen, as `screen.open` needs it (spec 150). A query that names an
/// action this build does not have stops the boot.
pub(super) fn screen_facts(
    registry: &Registry,
    scripts: bool,
) -> Result<Vec<xlarge_platform::registry::ScreenFact>> {
    let mut facts = Vec::new();
    for (_, text) in surfaces() {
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
                Err(err)
                    if err.code == "action.unknown"
                        && !scripts
                        && def.surface.starts_with("scripts.") =>
                {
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
        let fields = form_fields(&def);
        for lookup in fields
            .reviews
            .values()
            .filter_map(|field| field.lookup.as_deref())
        {
            if registry.get(lookup)?.kind != xlarge_platform::registry::ActionKind::Read {
                return Err(AppError::internal("surface.invalid").with("surface", &def.surface));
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
            reads: !def.reads.is_empty(),
            only_writes,
            submits,
            needs_record,
            open_fields: def.open.into_iter().map(|open| open.field).collect(),
            draft_fields: fields.drafts,
            review_fields: fields.reviews,
            components,
        });
    }
    Ok(facts)
}

/// One screen definition, by name.
pub fn surface(name: &str) -> Result<&'static str> {
    surfaces()
        .into_iter()
        .find(|(surface, _)| *surface == name)
        .map(|(_, text)| text)
        .ok_or_else(|| AppError::not_found("surface.unknown").with("surface", name))
}
