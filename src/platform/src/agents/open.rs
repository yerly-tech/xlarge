//! `screen.open` (spec 150, parts A and B). The model names a surface and,
//! when the screen is about a record, a reference. It may also send a draft:
//! field ids to references, or to date words the person typed. The server
//! resolves those, checks the person may use the screen and may submit that
//! form, and tells the model `opened` or `refused` and the surface id. Rows,
//! field values and resolved ids stay off that line. Nothing is written.
//!
//! The tool is not an action and not a `not_a_tool` entry. The check is the
//! person's role and entitlement, not the lending: an agent was not lent a
//! screen.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::Serialize;

use super::guard;
use super::provider::Call;
use super::turn::{self, Outcome, References, Step};
use crate::context::Ctx;
use crate::registry::{ActionKind, Registry, ScreenFact};

/// The tool the model is offered.
pub const NAME: &str = "screen.open";

/// What the person is shown was opened. Never copied into what the model is
/// told: the token and the display name are the person's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForThePerson {
    /// `screen:<id>`, the mark the menu already uses.
    pub screen: String,
    /// What the door is asked with. An open token, or the record id a screen
    /// about one thing already reads. Never a raw filter the caller chose.
    pub context: serde_json::Value,
    /// The dictionary code of the screen's title.
    pub label: String,
    /// The display name, when the open is about one record, or the first
    /// record a draft named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The dialog form the draft fills, when there is one. The client opens
    /// it. The model is not told the form id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    /// Field id to the value the form shows. A record is its id. A time is
    /// the workspace's local `YYYY-MM-DDTHH:MM`. Never sent to the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<BTreeMap<String, String>>,
    /// Display names for the draft's record fields, so a picker can show a
    /// row it has not loaded. Never sent to the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_names: Option<BTreeMap<String, String>>,
}

/// One open the server bound: the person, the screen, the field the screen
/// named, and the record id. A later read of the same token is the next page
/// of that open. A token is not the id, so a stolen one fails the person check.
struct Bound {
    person: String,
    surface: String,
    field: String,
    value: String,
    name: Option<String>,
}

/// How many open tokens one process keeps. The oldest leaves first. A test
/// that opens a handful never reaches it.
const KEPT: usize = 1024;

fn opens() -> &'static Mutex<BTreeMap<String, Bound>> {
    static OPENS: Mutex<BTreeMap<String, Bound>> = Mutex::new(BTreeMap::new());
    &OPENS
}

/// Remember a resolved id and return the token the client sends back. The id
/// itself is not in the token.
pub fn remember(
    person: &str,
    surface: &str,
    field: &str,
    value: &str,
    name: Option<String>,
) -> String {
    let token = crate::ids::new_id();
    let mut map = match opens().lock() {
        Ok(map) => map,
        Err(poisoned) => poisoned.into_inner(),
    };
    while map.len() >= KEPT {
        let Some(oldest) = map.keys().next().cloned() else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(
        token.clone(),
        Bound {
            person: person.to_string(),
            surface: surface.to_string(),
            field: field.to_string(),
            value: value.to_string(),
            name,
        },
    );
    token
}

/// The record id a token stands for, when this person opened this screen's
/// field. Anything else is nothing: a guessed token, another person, another
/// screen.
pub fn bound(
    token: &str,
    person: &str,
    surface: &str,
    field: &str,
) -> Option<(String, Option<String>)> {
    let map = match opens().lock() {
        Ok(map) => map,
        Err(poisoned) => poisoned.into_inner(),
    };
    map.get(token).and_then(|bound| {
        (bound.person == person && bound.surface == surface && bound.field == field)
            .then(|| (bound.value.clone(), bound.name.clone()))
    })
}

/// The tool, with the surface ids this person may use. An empty list is still
/// the tool: a call is then refused, and a build that declared no screens
/// does not advertise a broken empty enum.
pub fn tool(registry: &Registry, person: &Ctx) -> super::provider::Tool {
    let ids: Vec<&str> = registry
        .screens()
        .filter(|screen| person_may_use(registry, person, screen))
        .map(|screen| screen.id.as_str())
        .collect();
    let surface = if ids.is_empty() {
        serde_json::json!({ "type": "string" })
    } else {
        serde_json::json!({ "type": "string", "enum": ids })
    };
    super::provider::Tool {
        name: NAME.to_string(),
        summary: "Open screens the person may see, or start one written guide. \
                  Send up to three surface ids from this list and, when a screen \
                  is about a record, a reference such as @n1. A fourth is refused \
                  and the three stay. Or send guide, such as invoice.first, and \
                  no screens. To fill a form, send draft: each field id to a \
                  reference, or to the date words the person typed. An invented \
                  value is refused, and nothing is written. You are told which \
                  opened, or the guide and its step count, never a row or a value."
            .to_string(),
        input: serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "guide": { "type": "string" },
                "screens": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 8,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "surface": surface,
                            "about": { "type": "string" },
                            "draft": {
                                "type": "object",
                                "additionalProperties": { "type": "string" },
                                "minProperties": 1
                            }
                        },
                        "required": ["surface"]
                    }
                }
            }
        }),
    }
}

/// Whether this person may use the screen: open it, and send one of its forms
/// when it only holds forms. The same rule as the door's `may_use`, read off
/// the facts rather than the surface file, and without the agent's lending.
/// A module the workspace does not have is refused.
pub fn person_may_use(registry: &Registry, ctx: &Ctx, screen: &ScreenFact) -> bool {
    if ctx.principal().view_only && screen.only_writes {
        return false;
    }
    if !crate::entitlement::is_platform(&screen.module)
        && !ctx.may_use(&format!("{}.x", screen.module))
    {
        return false;
    }
    let opened = match &screen.permission {
        Some(permission) => crate::permission::allows_for(ctx.principal(), permission),
        None => ctx.principal().portal.is_none() && !ctx.principal().is_stranger(),
    };
    if !opened {
        return false;
    }
    if screen.has_query {
        return true;
    }
    screen.submits.is_empty()
        || screen.submits.iter().any(|action| {
            registry.get(action).is_ok_and(|def| {
                crate::permission::allows_for(ctx.principal(), def.permission)
                    && ctx.may_use(def.name)
                    && !(def.kind == ActionKind::Write
                        && ctx.is_read_only(crate::entitlement::module_of(def.name)))
                    && !(ctx.principal().view_only && def.kind == ActionKind::Write)
            })
        })
}

/// How many panels one open may draw. A fourth in the same call is refused
/// and the first three stay (spec 150, part C).
const MOST_PANELS: usize = 3;

fn panel_counts() -> &'static Mutex<BTreeMap<String, u32>> {
    static COUNTS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());
    &COUNTS
}

/// The client says how many panels are on the person's screen. The next
/// `screen.open` of screens is refused while this is already three. A guide
/// is not refused. Absent, on a turn a test calls directly, is none.
pub fn note_panels(actor: &str, count: u32) {
    let mut map = match panel_counts().lock() {
        Ok(map) => map,
        Err(poisoned) => poisoned.into_inner(),
    };
    if count == 0 {
        map.remove(actor);
    } else {
        map.insert(actor.to_string(), count);
    }
}

fn panels_noted(actor: &str) -> u32 {
    let map = match panel_counts().lock() {
        Ok(map) => map,
        Err(poisoned) => poisoned.into_inner(),
    };
    map.get(actor).copied().unwrap_or(0)
}

/// One call. `already` is set after the first, so a second call in the same
/// ask is refused and the first result stays.
pub fn perform(
    registry: &Registry,
    agent: &Ctx,
    references: &mut References,
    run: &guard::Run,
    call: &Call,
    already: &mut bool,
    words: &str,
) -> (Option<Step>, serde_json::Value) {
    if *already {
        return refused_step(&call.input, None);
    }
    *already = true;
    let Some(asked) = shaped(&call.input) else {
        return refused_step(&call.input, None);
    };
    match asked {
        Request::Guide(id) => open_guide(registry, agent, call, id),
        Request::Screens(screens) => {
            if panels_noted(agent.actor()) >= MOST_PANELS as u32 {
                // The three already open stay. The told line does not name
                // the screens this call asked for.
                return refused_step(&call.input, None);
            }
            open_screens(registry, agent, references, run, call, screens, words)
        }
    }
}

/// What one screen became, and the reference the model is told it is about.
struct OpenedOne {
    person: ForThePerson,
    about: Option<String>,
}

/// Why one screen was not drawn. A known surface is named. A URL or a bare
/// name is quiet, so the told line does not repeat it.
enum Miss {
    Known(String),
    Quiet,
}

fn open_screens(
    registry: &Registry,
    agent: &Ctx,
    references: &mut References,
    run: &guard::Run,
    call: &Call,
    screens: Vec<Asked<'_>>,
    words: &str,
) -> (Option<Step>, serde_json::Value) {
    let mut opened: Vec<OpenedOne> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    for asked in &screens {
        if opened.len() >= MOST_PANELS {
            if let Some(screen) = registry.screen(asked.surface) {
                refused.push(screen.id.clone());
            }
            continue;
        }
        match open_one(registry, agent, references, run, asked, words) {
            Ok(one) => opened.push(one),
            Err(Miss::Known(id)) => refused.push(id),
            Err(Miss::Quiet) => {}
        }
    }
    if opened.is_empty() {
        return match refused.as_slice() {
            [id] => refused_step(&call.input, Some(id)),
            _ => {
                let mut told = serde_json::json!({ "refused": "screen.refused" });
                if !refused.is_empty() {
                    told["surfaces"] = serde_json::json!(refused);
                }
                refused_with(&call.input, told)
            }
        };
    }
    let pairs: Vec<(String, Option<String>)> = opened
        .iter()
        .map(|one| {
            (
                one.person.screen.trim_start_matches("screen:").to_string(),
                one.about.clone(),
            )
        })
        .collect();
    let told = told_line(&pairs, &refused);
    let people: Vec<ForThePerson> = opened.into_iter().map(|one| one.person).collect();
    let (open, panels) = if people.len() == 1 {
        (people.into_iter().next(), Vec::new())
    } else {
        (None, people)
    };
    let step = Step {
        review: None,
        preview: Default::default(),
        blocked: None,
        shown: None,
        action: NAME.to_string(),
        input: crate::registry::redact(call.input.clone()),
        outcome: Outcome::Done {
            answer: told.clone(),
        },
        record: None,
        open,
        panels,
        guide: None,
    };
    (Some(step), told)
}

fn told_line(opened: &[(String, Option<String>)], refused: &[String]) -> serde_json::Value {
    if opened.len() == 1 && refused.is_empty() {
        let mut told = serde_json::json!({ "opened": [opened[0].0.clone()] });
        if let Some(token) = &opened[0].1 {
            told["about"] = serde_json::Value::String(token.clone());
        }
        return told;
    }
    let mut told = serde_json::json!({
        "opened": opened.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
    });
    let about = opened.first().and_then(|(_, token)| token.clone());
    if let Some(token) = about
        && opened
            .iter()
            .all(|(_, one)| one.as_deref() == Some(token.as_str()))
    {
        told["about"] = serde_json::Value::String(token);
    }
    if !refused.is_empty() {
        told["refused"] = serde_json::json!(refused);
    }
    told
}

fn open_one(
    registry: &Registry,
    agent: &Ctx,
    references: &mut References,
    run: &guard::Run,
    asked: &Asked<'_>,
    words: &str,
) -> Result<OpenedOne, Miss> {
    let Some(screen) = registry.screen(asked.surface) else {
        return Err(Miss::Quiet);
    };
    let known = || Miss::Known(screen.id.clone());
    if !person_may_use(registry, agent, screen) {
        return Err(known());
    }
    let filled = match asked.draft {
        Some(draft) => match fill_draft(registry, agent, references, screen, draft, words) {
            Some(filled) => Some(filled),
            None => return Err(known()),
        },
        None => None,
    };
    let about = match asked.about {
        Some(token) if !turn::is_record_reference(token) => return Err(known()),
        Some(token) => match references.record_of(token) {
            Ok(record) => Some((token, record)),
            Err(_) => return Err(known()),
        },
        None if screen.needs_record => return Err(known()),
        None => None,
    };
    if about.is_some() && !screen.needs_record && screen.open_fields.is_empty() {
        return Err(known());
    }
    let (context, name) = match &about {
        Some((_, (id, name))) => {
            run.record(NAME, &serde_json::Value::String(id.clone()));
            if screen.needs_record {
                (serde_json::json!({ "id": id }), name.clone())
            } else {
                let field = screen
                    .open_fields
                    .first()
                    .map(String::as_str)
                    .unwrap_or("id");
                let token = remember(agent.actor(), &screen.id, field, id, name.clone());
                (serde_json::json!({ "open": token }), name.clone())
            }
        }
        None => (serde_json::json!({}), None),
    };
    let (dialog, draft, draft_names, chip) = match filled {
        Some(filled) => {
            for id in &filled.records {
                run.record(NAME, &serde_json::Value::String(id.clone()));
            }
            (
                Some(filled.form),
                Some(filled.values),
                (!filled.names.is_empty()).then_some(filled.names),
                filled.chip,
            )
        }
        None => (None, None, None, None),
    };
    let about_token = about.map(|(token, _)| token.to_string());
    Ok(OpenedOne {
        person: ForThePerson {
            screen: format!("screen:{}", screen.id),
            context,
            label: screen.title.clone(),
            name: name.or(chip),
            dialog,
            draft,
            draft_names,
        },
        about: about_token,
    })
}

fn open_guide(
    registry: &Registry,
    agent: &Ctx,
    call: &Call,
    id: &str,
) -> (Option<Step>, serde_json::Value) {
    let Some(guide) = registry.guide(id) else {
        return refused_step(&call.input, None);
    };
    if !guide_allowed(registry, agent, guide) {
        return refused_with(
            &call.input,
            serde_json::json!({ "refused": "screen.refused", "guide": guide.id }),
        );
    }
    let Some(first) = guide.steps.first() else {
        return refused_step(&call.input, None);
    };
    let Some(screen) = registry.screen(&first.screen) else {
        return refused_step(&call.input, None);
    };
    let shown = super::guide::Shown {
        id: guide.id.clone(),
        title: guide.title.clone(),
        steps: guide
            .steps
            .iter()
            .filter_map(|step| {
                let screen = registry.screen(&step.screen)?;
                Some(super::guide::StepShown {
                    screen: format!("screen:{}", step.screen),
                    label: screen.title.clone(),
                    dialog: step.dialog.clone(),
                    highlight: step.highlight.clone(),
                    sentence: step.sentence.clone(),
                    needs_draft: step.needs_draft,
                })
            })
            .collect(),
    };
    let told = serde_json::json!({ "guide": guide.id, "steps": shown.steps.len() });
    let step = Step {
        review: None,
        preview: Default::default(),
        blocked: None,
        shown: None,
        action: NAME.to_string(),
        input: crate::registry::redact(call.input.clone()),
        outcome: Outcome::Done {
            answer: told.clone(),
        },
        record: None,
        open: Some(ForThePerson {
            screen: format!("screen:{}", screen.id),
            context: serde_json::json!({}),
            label: screen.title.clone(),
            name: None,
            dialog: first.dialog.clone(),
            draft: None,
            draft_names: None,
        }),
        panels: Vec::new(),
        guide: Some(shown),
    };
    (Some(step), told)
}

/// Every screen, and every form the steps highlight. One the person may not
/// use or may not submit refuses the whole guide, before step one.
fn guide_allowed(registry: &Registry, agent: &Ctx, guide: &super::guide::Guide) -> bool {
    guide.steps.iter().all(|step| {
        let Some(screen) = registry.screen(&step.screen) else {
            return false;
        };
        person_may_use(registry, agent, screen)
            && submits_of(screen, step)
                .iter()
                .all(|action| may_submit(registry, agent, action))
    })
}

/// The form submits a step would put in front of the person: the dialog it
/// names, the component it highlights, and the form that component sits in.
fn submits_of(screen: &ScreenFact, step: &super::guide::Step) -> Vec<String> {
    let mut starts = Vec::new();
    if let Some(dialog) = &step.dialog {
        starts.push(dialog.as_str());
    }
    starts.push(step.highlight.as_str());
    let mut submits = Vec::new();
    for start in starts {
        let mut current = screen
            .components
            .iter()
            .find(|component| component.id == start);
        let mut seen = 0usize;
        while let Some(component) = current {
            if let Some(submit) = &component.submit
                && !submits.contains(submit)
            {
                submits.push(submit.clone());
            }
            seen += 1;
            if seen > screen.components.len() {
                break;
            }
            current = component.parent.as_deref().and_then(|parent| {
                screen
                    .components
                    .iter()
                    .find(|component| component.id == parent)
            });
        }
    }
    submits
}

fn refused_with(
    input: &serde_json::Value,
    told: serde_json::Value,
) -> (Option<Step>, serde_json::Value) {
    let step = Step {
        review: None,
        preview: Default::default(),
        blocked: None,
        shown: None,
        action: NAME.to_string(),
        input: crate::registry::redact(input.clone()),
        outcome: Outcome::Refused {
            code: "screen.refused".to_string(),
        },
        record: None,
        open: None,
        panels: Vec::new(),
        guide: None,
    };
    (Some(step), told)
}

struct Asked<'a> {
    surface: &'a str,
    about: Option<&'a str>,
    draft: Option<&'a serde_json::Map<String, serde_json::Value>>,
}

enum Request<'a> {
    Screens(Vec<Asked<'a>>),
    Guide(&'a str),
}

/// `{ screens: [ { surface, about?, draft? }, ... ] }` or `{ guide }`.
/// Both, a URL in a field of its own, an empty draft or an extra field is
/// not this shape. A fourth screen is still this shape: the call refuses it
/// and keeps the first three.
fn shaped(input: &serde_json::Value) -> Option<Request<'_>> {
    let map = input.as_object()?;
    if map.len() != 1 {
        return None;
    }
    if let Some(guide) = map.get("guide") {
        let id = guide.as_str()?;
        if id.is_empty() || id.contains("://") || id.contains(' ') {
            return None;
        }
        return Some(Request::Guide(id));
    }
    let screens = map.get("screens")?.as_array()?;
    if screens.is_empty() {
        return None;
    }
    let mut asked = Vec::with_capacity(screens.len());
    for screen in screens {
        let screen = screen.as_object()?;
        if screen.len() > 3
            || screen
                .keys()
                .any(|key| key != "surface" && key != "about" && key != "draft")
        {
            return None;
        }
        let surface = screen.get("surface")?.as_str()?;
        if surface.is_empty() {
            return None;
        }
        let about = match screen.get("about") {
            None => None,
            Some(serde_json::Value::String(text)) if !text.is_empty() => Some(text.as_str()),
            Some(_) => return None,
        };
        let draft = match screen.get("draft") {
            None => None,
            Some(serde_json::Value::Object(fields)) if !fields.is_empty() => {
                let bad = fields.values().any(|value| match value.as_str() {
                    Some(text) => text.is_empty(),
                    None => true,
                });
                if bad {
                    return None;
                }
                Some(fields)
            }
            Some(_) => return None,
        };
        asked.push(Asked {
            surface,
            about,
            draft,
        });
    }
    Some(Request::Screens(asked))
}

/// A draft the server resolved. `values` are what the form shows. `records`
/// are the ids those record fields became, remembered for the leak guard.
struct Filled {
    form: String,
    values: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    chip: Option<String>,
    records: Vec<String>,
}

/// Every field of one dialog, or nothing. An unknown field, two forms, a
/// value the person did not give, or a form they may not submit refuses the
/// whole draft.
fn fill_draft(
    registry: &Registry,
    agent: &Ctx,
    references: &mut References,
    screen: &ScreenFact,
    draft: &serde_json::Map<String, serde_json::Value>,
    words: &str,
) -> Option<Filled> {
    let mut form_id = None;
    let mut submit = None;
    let mut values = BTreeMap::new();
    let mut names = BTreeMap::new();
    let mut chip = None;
    let mut records = Vec::new();
    let today = agent.today().date;
    let timezone = agent.timezone();
    let mut keys: Vec<&String> = draft.keys().collect();
    keys.sort();
    for key in keys {
        let value = draft.get(key)?.as_str()?;
        let field = screen
            .draft_fields
            .iter()
            .find(|field| field.field == *key)?;
        if form_id.as_ref().is_some_and(|id| id != &field.form) {
            return None;
        }
        form_id = Some(field.form.clone());
        if submit
            .as_ref()
            .is_some_and(|action| action != &field.submit)
        {
            return None;
        }
        submit = Some(field.submit.clone());
        let stored = match field.input.as_str() {
            "record" => {
                if !turn::is_record_reference(value) {
                    return None;
                }
                let (id, name) = references.record_of(value).ok()?;
                if chip.is_none() {
                    chip.clone_from(&name);
                }
                if let Some(name) = name.clone() {
                    names.insert(field.field.clone(), name);
                }
                records.push(id.clone());
                id
            }
            "datetime" => resolve_clock(words, value, today, timezone)?,
            "date" => resolve_day(words, value, today)?,
            _ => {
                if !plain_ok(words, value) {
                    return None;
                }
                value.to_string()
            }
        };
        values.insert(field.field.clone(), stored);
    }
    let form = form_id?;
    let submit = submit?;
    if !may_submit(registry, agent, &submit) {
        return None;
    }
    Some(Filled {
        form,
        values,
        names,
        chip,
        records,
    })
}

/// The same bar as a form the door would have drawn: the action exists, the
/// person may call it, and a read-only module or a view-only person does not
/// write.
fn may_submit(registry: &Registry, ctx: &Ctx, action: &str) -> bool {
    registry.get(action).is_ok_and(|def| {
        crate::permission::allows_for(ctx.principal(), def.permission)
            && ctx.may_use(def.name)
            && !(def.kind == ActionKind::Write
                && ctx.is_read_only(crate::entitlement::module_of(def.name)))
            && !(ctx.principal().view_only && def.kind == ActionKind::Write)
    })
}

/// Day words, longest first. Matched on a folded word, so tomorrow's
/// Turkish spelling folds to `yarin` and a suffix on that word still
/// counts. Two different days in one sentence refuse it.
const DAY_WORDS: &[(&str, i64)] = &[
    ("yesterday", -1),
    ("tomorrow", 1),
    ("gestern", -1),
    ("morgen", 1),
    ("bugun", 0),
    ("heute", 0),
    ("today", 0),
    ("yarin", 1),
    ("dun", -1),
];

/// The day the words name, as a shift from today. A word is folded the way
/// the guard folds, and the longest day word it starts with wins, so the
/// folded form of yesterday (`dun`) is not found inside a longer word.
fn day_offset(text: &str) -> Option<i64> {
    let mut found = None;
    for word in text.split(|ch: char| !ch.is_alphabetic()) {
        let folded = guard::normalized(word);
        if folded.is_empty() {
            continue;
        }
        let Some((_, offset)) = DAY_WORDS
            .iter()
            .filter(|(day, _)| folded == *day || folded.starts_with(day))
            .max_by_key(|(day, _)| day.len())
        else {
            continue;
        };
        if found.is_some_and(|had| had != *offset) {
            return None;
        }
        found = Some(*offset);
    }
    found
}

/// The first clock in `text`: an hour 0–23, and minutes when `:` or `.` is
/// followed by two digits. Three digits or more are not a clock (`118`). A
/// digit after a letter is not a clock (`@n1`).
fn clock_of(text: &str) -> Option<(u32, u32)> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let preceded = index > 0 && chars[index - 1].is_alphanumeric();
        let start = index;
        while index < chars.len() && chars[index].is_ascii_digit() {
            index += 1;
        }
        let digits: String = chars[start..index].iter().collect();
        if preceded || digits.len() > 2 {
            continue;
        }
        let Ok(hour) = digits.parse::<u32>() else {
            continue;
        };
        if hour > 23 {
            continue;
        }
        if chars
            .get(index)
            .is_some_and(|mark| *mark == ':' || *mark == '.')
        {
            let tens = chars.get(index + 1).copied();
            let ones = chars.get(index + 2).copied();
            let longer = chars.get(index + 3).is_some_and(char::is_ascii_digit);
            if let (Some(tens), Some(ones)) = (tens, ones)
                && tens.is_ascii_digit()
                && ones.is_ascii_digit()
                && !longer
            {
                let Ok(minute) = format!("{tens}{ones}").parse::<u32>() else {
                    continue;
                };
                if minute > 59 {
                    continue;
                }
                return Some((hour, minute));
            }
            // `10:` is an unfinished clock. `10.` at the end of a sentence is
            // the hour, with no minutes.
            if chars.get(index) == Some(&':') {
                continue;
            }
        }
        return Some((hour, 0));
    }
    None
}

fn when_of(text: &str, today: chrono::NaiveDate) -> Option<(chrono::NaiveDate, u32, u32)> {
    let offset = day_offset(text)?;
    let (hour, minute) = clock_of(text)?;
    let date = today.checked_add_signed(chrono::Duration::days(offset))?;
    Some((date, hour, minute))
}

/// `YYYY-MM-DDTHH:MM` in the workspace zone, when that local time exists.
fn local_form(date: chrono::NaiveDate, hour: u32, minute: u32, timezone: &str) -> Option<String> {
    use chrono::TimeZone;
    let zone: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::UTC);
    let naive = date.and_hms_opt(hour, minute, 0)?;
    zone.from_local_datetime(&naive).earliest()?;
    Some(format!("{date}T{hour:02}:{minute:02}"))
}

/// The start the person's words and the draft agree on, in the workspace's
/// zone. A timestamp is kept only when it is that same instant, and it is
/// stored in the local form, never as the model wrote it. A mismatch, or a
/// sentence with no date words, is nothing: the whole draft is refused.
fn resolve_clock(
    person: &str,
    value: &str,
    today: chrono::NaiveDate,
    timezone: &str,
) -> Option<String> {
    let (date, hour, minute) = when_of(person, today)?;
    let wanted = local_form(date, hour, minute, timezone)?;
    let trimmed = value.trim();
    if (trimmed.contains('T') || trimmed.contains('-'))
        && let Some(sent) = crate::clock::instant(trimmed, timezone)
    {
        let resolved = crate::clock::instant(&wanted, timezone)?;
        return (sent == resolved).then_some(wanted);
    }
    let (value_date, value_hour, value_minute) = when_of(trimmed, today)?;
    (value_date == date && value_hour == hour && value_minute == minute).then_some(wanted)
}

/// A date field: the day the words agree on, `YYYY-MM-DD`. A clock on both
/// sides must be the same clock. A timestamp is kept only for that day.
fn resolve_day(person: &str, value: &str, today: chrono::NaiveDate) -> Option<String> {
    let offset = day_offset(person)?;
    let date = today.checked_add_signed(chrono::Duration::days(offset))?;
    let wanted = format!("{date}");
    let trimmed = value.trim();
    if trimmed.contains('-') || trimmed.contains('T') {
        if trimmed == wanted || trimmed.starts_with(&format!("{wanted}T")) {
            return Some(wanted);
        }
        return None;
    }
    if day_offset(trimmed)? != offset {
        return None;
    }
    if let (Some(left), Some(right)) = (clock_of(person), clock_of(trimmed))
        && left != right
    {
        return None;
    }
    Some(wanted)
}

/// A note, or any field that is not a record and not a date. An identity
/// pattern (a phone, an e-mail, an IBAN) refuses it even when the person
/// typed it. Anything else must be words the person actually typed.
fn plain_ok(person: &str, value: &str) -> bool {
    if guard::patterns(value, true)
        .iter()
        .any(|found| !super::redact::kept_as_condition(value, found))
    {
        return false;
    }
    let folded = guard::normalized(value);
    !folded.is_empty() && guard::normalized(person).contains(&folded)
}

fn refused_step(
    input: &serde_json::Value,
    surface: Option<&str>,
) -> (Option<Step>, serde_json::Value) {
    let told = match surface {
        Some(id) => serde_json::json!({ "refused": "screen.refused", "surface": id }),
        None => serde_json::json!({ "refused": "screen.refused" }),
    };
    let step = Step {
        review: None,
        preview: Default::default(),
        blocked: None,
        shown: None,
        action: NAME.to_string(),
        input: crate::registry::redact(input.clone()),
        outcome: Outcome::Refused {
            code: "screen.refused".to_string(),
        },
        record: None,
        open: None,
        panels: Vec::new(),
        guide: None,
    };
    (Some(step), told)
}

#[cfg(test)]
mod tests {
    use super::resolve_clock;

    fn day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 10, 27).expect("a day")
    }

    #[test]
    fn tomorrow_at_ten_is_the_next_morning_in_istanbul() {
        // turkish-on-purpose: the day word is the one the person typed.
        let person = "Yarın 10'a Brindle Quillworth randevu";
        assert_eq!(
            resolve_clock(person, "yarın 10", day(), "Europe/Istanbul").as_deref(),
            Some("2026-10-28T10:00")
        );
        assert_eq!(
            resolve_clock(person, "tomorrow 10", day(), "Europe/Istanbul").as_deref(),
            Some("2026-10-28T10:00")
        );
        assert_eq!(
            resolve_clock("morgen 10", "morgen 10", day(), "Europe/Istanbul").as_deref(),
            Some("2026-10-28T10:00")
        );
        // The same instant, kept as the local form, including a UTC stamp.
        assert_eq!(
            resolve_clock(person, "2026-10-28T10:00", day(), "Europe/Istanbul").as_deref(),
            Some("2026-10-28T10:00")
        );
        assert_eq!(
            resolve_clock(person, "2026-10-28T07:00:00Z", day(), "Europe/Istanbul").as_deref(),
            Some("2026-10-28T10:00")
        );
    }

    #[test]
    fn a_different_clock_or_no_date_words_is_not_a_start() {
        // turkish-on-purpose: the day word is the one the person typed.
        let person = "Yarın 10'a Brindle Quillworth randevu";
        assert_eq!(
            resolve_clock(person, "2026-10-28T11:00", day(), "Europe/Istanbul"),
            None
        );
        assert_eq!(
            resolve_clock(person, "yarın 11", day(), "Europe/Istanbul"),
            None
        );
        assert_eq!(
            resolve_clock("randevu aç", "yarın 10", day(), "Europe/Istanbul"),
            None
        );
        // `118` is three digits, `@n1` is a reference, `24` is not an hour.
        assert_eq!(
            resolve_clock("yarın 118'e bak", "yarın 118", day(), "Europe/Istanbul"),
            None
        );
        assert_eq!(
            resolve_clock("Yarın @n1 randevu", "yarın 1", day(), "Europe/Istanbul"),
            None
        );
        assert_eq!(
            resolve_clock("yarın 24'te", "yarın 24", day(), "Europe/Istanbul"),
            None
        );
    }

    #[test]
    fn a_phone_is_not_words_a_note_may_keep() {
        // turkish-on-purpose: the sentence is the appointment ask, with no phone in it.
        let person = "Yarın 10'a Brindle Quillworth randevu";
        assert!(!super::plain_ok(person, "+90 555 111 22 33"));
        assert!(!super::plain_ok(person, "bring the folder"));
        assert!(super::plain_ok("Yarın 10'a klasörü getir", "klasörü getir"));
    }
}
