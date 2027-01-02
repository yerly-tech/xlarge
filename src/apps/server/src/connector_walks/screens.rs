//! A screen an outside agent opens shows no more than the tools it may call:
//! what `screen.open` answers a connector goes through the mask a tool's
//! answer goes through, at the same level (spec 211 §6 and §9).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use xlarge_platform::agents::Level;
use xlarge_platform::context::Ctx;
use xlarge_platform::registry::{ActionKind, ActionResult, Registry};

use super::*;
use crate::{mcp, modules};

/// The A2UI message a `screen_open` answer carries, or nothing when it was
/// refused.
fn message_of(answer: &Value) -> Option<Vec<Value>> {
    let content = answer["result"]["content"].as_array()?;
    let text = content
        .iter()
        .find(|item| item["type"] == "resource")?
        .pointer("/resource/text")?
        .as_str()?;
    serde_json::from_str(text).ok()
}

/// The data model of a drawn screen.
fn model_of(messages: &[Value]) -> Value {
    messages
        .iter()
        .find_map(|message| message.get("updateDataModel")?.get("value").cloned())
        .unwrap_or_else(|| panic!("the screen has no data model: {messages:?}"))
}

/// One screen about one record, opened by a program over `/mcp`.
async fn opened(fixture: &Fixture, access: &str, surface: &str, record: &str) -> Value {
    let (status, _, answer) = speak(
        fixture,
        Some(access),
        "tools/call",
        json!({ "name": mcp::SCREEN_OPEN_TOOL,
                "arguments": { "surface": surface, "record": record } }),
        true,
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    let messages = message_of(&answer).unwrap_or_else(|| panic!("{surface}: {answer}"));
    json!(messages)
}

/// **The run's screen shows an outside agent no salary**, as `payroll_run`
/// shows it none; and whole where the owner said whole.
#[tokio::test]
async fn a_connector_opening_the_payroll_run_sees_the_salary_fields_masked() {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let run = a_worked_run(&fixture, &owner).await;
    let connected = connect(&fixture, &owner).await;
    let drawn = opened(&fixture, &connected.access, "payroll.run", &run).await;
    let model = model_of(drawn.as_array().expect("messages"));
    let line = &model["run"]["items"][0];
    for field in ["gross", "net", "totalPay", "incomeTax", "employerCost"] {
        assert_eq!(line[field], "[masked]", "{field}: {model}");
    }
    assert_eq!(model["run"]["net"], "[masked]", "{model}");
    assert_eq!(model["run"]["month"], "2026-03", "{model}");
    assert_eq!(line["employeeName"], "Ayla Payroll", "{model}");
    assert!(!drawn.to_string().contains("40000"), "{drawn}");

    set_level(&fixture, &owner, "full").await;
    let whole = opened(&fixture, &connected.access, "payroll.run", &run).await;
    assert!(whole.to_string().contains("40000"), "{whole}");
}

/// **A person's card shows an outside agent no phone number**, as
/// `employees_get` shows it none, while their own session reads it.
#[tokio::test]
async fn a_connector_opening_an_employees_card_sees_the_phone_masked() {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let (status, made) = call(
        &fixture,
        &owner,
        "employees.create",
        json!({ "name": "Ayla Card", "phone": "+90 532 111 22 33" }),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let id = made["id"].as_str().expect("an id");
    let connected = connect(&fixture, &owner).await;
    let drawn = opened(&fixture, &connected.access, "employees.card", id).await;
    let text = drawn.to_string();
    assert!(text.contains("Ayla Card"), "{text}");
    assert!(text.contains("[masked]"), "{text}");
    assert!(!text.contains("111 22 33"), "{text}");
    let (_, own) = call(&fixture, &owner, "employees.get", json!({ "id": id })).await;
    assert_eq!(own["phone"], "+90 532 111 22 33", "{own}");
}

/// **An incident's screen shows an outside agent no health field at any
/// level**, "whole" included, and not whether there was one.
#[tokio::test]
async fn a_connector_opening_an_incident_sees_the_health_fields_masked_at_every_level() {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let (status, reported) = call(
        &fixture,
        &owner,
        "ohs.report",
        json!({ "kind": "injury", "occurredAt": "2020-03-04T10:30",
                "what": "A pallet slipped", "hurtOther": "A visiting driver",
                "injury": "A crushed left thumb" }),
    )
    .await;
    assert_eq!(status, 200, "{reported}");
    let id = reported["id"].as_str().expect("an id");
    let (status, named) = call(
        &fixture,
        &owner,
        "ohs.add_health_reader",
        json!({ "person": "owner@example.com" }),
    )
    .await;
    assert_eq!(status, 200, "{named}");
    let connected = connect(&fixture, &owner).await;
    for level in ["masked", "full"] {
        set_level(&fixture, &owner, level).await;
        let drawn = opened(&fixture, &connected.access, "ohs.incident", id).await;
        let text = drawn.to_string();
        assert!(text.contains("A pallet slipped"), "{level}: {text}");
        assert!(
            !text.contains("crushed") && !text.contains("visiting driver"),
            "{level}: {text}"
        );
        for field in ["injury", "hurtOther", "hurtEmployee"] {
            assert!(
                text.contains(&format!("\"{field}\":\"[masked]\"")),
                "{level} {field}: {text}"
            );
        }
    }
}

thread_local! {
    /// What every read of the planted build answers, set for each screen by
    /// [`plant`]. One for each walk: a test runs on one thread of its own.
    static PLANTED: RefCell<Value> = const { RefCell::new(Value::Null) };
}

fn planted(_: Ctx, _: Value) -> ActionResult {
    Box::pin(async { Ok(PLANTED.with_borrow(Value::clone)) })
}

/// One row holding every field any tool of this build masks, each with a
/// value that names it, and beside it everything in `beside`: a masked field
/// as its own value, anything else as rows holding every masked field too.
fn plant(row: &serde_json::Map<String, Value>, beside: &BTreeSet<String>) {
    let mut answer = serde_json::Map::new();
    for name in beside {
        let value = row.get(name).cloned().unwrap_or_else(|| {
            let mut inside = row.clone();
            inside.insert("beside".into(), json!(name));
            json!([inside])
        });
        answer.insert(name.clone(), value);
    }
    answer.insert("rows".into(), json!([row]));
    PLANTED.set(Value::Object(answer));
}

/// This build with every read answering [`PLANTED`]: the same actions,
/// screens, masks and lendings, and nothing that depends on a record being
/// there. Writes stay as they are; opening a screen makes none. With it, the
/// row every answer holds.
fn planted_build() -> (Registry, serde_json::Map<String, Value>) {
    let real = modules::registry().expect("a registry");
    let mut registry = Registry::new().with_read_deadline(xlarge_platform::db::TEST_BUDGET);
    registry
        .add(real.iter().cloned().map(|mut def| {
            if def.kind == ActionKind::Read {
                def.handler = planted;
            }
            def
        }))
        .expect("the actions");
    let platform = xlarge_platform::manifest().expect("the platform's manifest");
    for manifest in
        std::iter::once(platform).chain(modules::manifests().expect("the modules' manifests"))
    {
        registry.declare_special(&manifest.personal);
        registry
            .mask_outside(&manifest.key, &manifest.agent.masked_outside)
            .expect("the marks");
        for policy in &manifest.read_policies {
            registry.guard_reads(policy).expect("a policy");
        }
    }
    registry.lend_reading().expect("the reading set");
    registry
        .declare_screens(real.screens().cloned().collect())
        .expect("the screens");

    let mut fields: BTreeSet<String> = BTreeSet::from(["apiKey".to_string()]);
    for def in registry.iter() {
        fields.extend(registry.guarded_fields(def.name));
        fields.extend(def.personal.iter().map(|field| field.to_string()));
        fields.extend(registry.masked_outside(def.name).iter().cloned());
    }
    fields.extend(registry.special_fields().iter().map(|(f, _)| f.clone()));
    let mut row = serde_json::Map::new();
    for field in fields {
        row.insert(field.clone(), json!(format!("planted {field}.")));
    }
    row.insert("id".into(), json!("one"));
    (registry, row)
}

/// A screen as the door draws it, with its fills.
fn screen_of(surface: &str, ctx: &Ctx) -> xlarge_catalog::SurfaceDef {
    let def = xlarge_catalog::SurfaceDef::parse(modules::surface(surface).expect("a screen"))
        .expect("a screen's definition");
    modules::filled(def, Some(ctx)).expect("a filled screen")
}

/// Every name a screen reads inside what lies under each key, beside `rows`:
/// of `/problems/rejectedFile`, `rejectedFile` under `problems`.
fn beside_the_rows(
    def: &xlarge_catalog::SurfaceDef,
    reads: &BTreeMap<String, String>,
) -> BTreeMap<String, BTreeSet<String>> {
    fn texts<'a>(value: &'a toml::Value, out: &mut Vec<&'a str>) {
        match value {
            toml::Value::String(text) => out.push(text),
            toml::Value::Array(items) => items.iter().for_each(|item| texts(item, out)),
            toml::Value::Table(table) => table.values().for_each(|item| texts(item, out)),
            _ => {}
        }
    }
    let mut paths = Vec::new();
    for component in &def.components {
        component
            .properties
            .values()
            .for_each(|value| texts(value, &mut paths));
    }
    let mut beside: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for key in reads.keys() {
        for path in &paths {
            let inside = path
                .strip_prefix('/')
                .and_then(|path| path.strip_prefix(key.as_str()))
                .and_then(|path| path.strip_prefix('/'))
                .and_then(|path| path.split('/').next());
            if let Some(name) = inside
                && name != "rows"
                && name.parse::<usize>().is_err()
            {
                beside
                    .entry(key.clone())
                    .or_default()
                    .insert(name.to_string());
            }
        }
    }
    beside
}

/// What each key of a screen's data model was read with, as the door reads
/// it: its query, its other reads, its pickers.
fn reads_of(def: &xlarge_catalog::SurfaceDef) -> BTreeMap<String, String> {
    let mut reads = BTreeMap::new();
    for picker in def.pickers() {
        reads.insert(picker.key, picker.from);
    }
    for read in def.query.iter().chain(&def.reads) {
        reads.insert(read.key().to_string(), read.action.clone());
    }
    reads
}

/// **No field a tool masks is on a screen**, whichever screen: every screen
/// of the build is opened as an outside agent opens it, and each thing in its
/// data model is what the tool that reads it answers that same agent: the
/// rows, and each field the screen reads beside them under its own name.
#[tokio::test]
async fn every_screen_shows_an_outside_agent_what_its_tools_show_it() {
    every_screen_at(Level::Masked).await;
}

/// The same where the owner said whole: a secret and a special field are
/// still on no screen.
#[tokio::test]
async fn every_screen_shows_an_outside_agent_what_its_tools_show_it_at_whole() {
    every_screen_at(Level::Full).await;
}

async fn every_screen_at(level: Level) {
    offered();
    let fixture = ready().await;
    let owner = fixture.owner().await;
    open_it(&fixture, &owner).await;
    let connected = connect(&fixture, &owner).await;
    let ctx = Ctx::open(
        &fixture.db,
        &fixture.files,
        fixture.tenant.as_str(),
        &connected.access,
    )
    .await
    .expect("the connector's context");
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let (registry, row) = planted_build();
    let tools = mcp::Tools::new(registry);
    let ask = async |name: &str, arguments: Value| {
        // The hour's calls are another walk's (`connector_rate_walks.rs`).
        handle
            .conn()
            .query("DELETE lending_use")
            .await
            .expect("a query")
            .check()
            .expect("a fresh hour");
        tools
            .answer(
                &mcp::Caller::Connector { ctx: &ctx, level },
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": { "name": name, "arguments": arguments } }),
            )
            .await
            .expect("an answer")
    };

    // What each tool answered, asked again whenever something else is planted.
    let mut told: BTreeMap<String, Value> = BTreeMap::new();
    let mut lies: Option<BTreeSet<String>> = None;
    let mut with_more: BTreeSet<String> = BTreeSet::new();
    let mut drawn: BTreeSet<String> = BTreeSet::new();
    let mut wrong: Vec<String> = Vec::new();
    for screen in tools.registry.screens() {
        let def = screen_of(&screen.id, &ctx);
        let reads = reads_of(&def);
        let beside = beside_the_rows(&def, &reads);
        let names: BTreeSet<String> = beside.values().flatten().cloned().collect();
        if lies.as_ref() != Some(&names) {
            plant(&row, &names);
            told.clear();
            lies = Some(names);
        }
        let mut arguments = json!({ "surface": screen.id });
        if screen.needs_record {
            arguments["record"] = json!("one");
        }
        let answer = ask(mcp::SCREEN_OPEN_TOOL, arguments).await;
        let Some(messages) = message_of(&answer) else {
            assert_eq!(answer["result"]["isError"], true, "{answer}");
            continue;
        };
        drawn.insert(screen.id.clone());
        let model = model_of(&messages);
        for (key, shown) in model.as_object().expect("a model") {
            if key.starts_with('_') {
                // The door's own: no fingerprint of an unmasked answer.
                if !shown["seen"].is_null() {
                    wrong.push(format!("{}: {key} carries what was seen", screen.id));
                }
                continue;
            }
            let action = reads
                .get(key)
                .unwrap_or_else(|| panic!("{}: nothing reads {key}", screen.id));
            if !told.contains_key(action) {
                let answer = ask(&action.replace('.', "_"), json!({})).await;
                assert_eq!(answer["result"]["isError"], false, "{action}: {answer}");
                let data = answer["result"]["structuredContent"]["data"].clone();
                assert_eq!(data["rows"].as_array().map(Vec::len), Some(1), "{answer}");
                told.insert(action.clone(), data);
            }
            let tool = &told[action];
            // A plain list is its rows. One whose screen reads more of the
            // answer holds the rows and those fields, each under its name.
            let Some(fields) = shown.as_object() else {
                if *shown != tool["rows"] {
                    wrong.push(format!("{}: {key}, read by {action}", screen.id));
                }
                continue;
            };
            if fields.get("rows") != Some(&tool["rows"]) {
                wrong.push(format!("{}: {key}/rows, read by {action}", screen.id));
            }
            for (name, value) in fields.iter().filter(|(name, _)| *name != "rows") {
                if !beside.get(key).is_some_and(|read| read.contains(name)) {
                    wrong.push(format!("{}: {key}/{name}, which it never reads", screen.id));
                }
                if tool.get(name) != Some(value) {
                    wrong.push(format!("{}: {key}/{name}, read by {action}", screen.id));
                }
                with_more.insert(format!("{}: {key}/{name}", screen.id));
            }
        }
        // Nor anywhere else in the message, for what no tool shows.
        let text = json!(messages).to_string();
        let never = tools
            .registry
            .special_fields()
            .iter()
            .map(|(f, _)| f.as_str());
        for field in never.chain(["apiKey"]) {
            if text.contains(&format!("planted {field}.")) {
                wrong.push(format!("{}: {field} in clear", screen.id));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{level:?}: {} parts of {} screens show more than the tool does:\n{}",
        wrong.len(),
        drawn.len(),
        wrong.join("\n")
    );
    for named in ["payroll.run", "employees.card", "ohs.incident"] {
        assert!(drawn.contains(named), "{named} was not drawn: {drawn:?}");
    }
    // The walk reached what lies beside a list's rows, not the rows alone.
    // (The journal's year-end choices are read by its two forms, and an agent
    // lent only reading is drawn neither.)
    for named in [
        "accounting.balance_sheet: sheet/differences",
        "accounting.income_statement: income/excluded",
        "imports.job: problems/rejectedFile",
    ] {
        assert!(
            with_more.contains(named),
            "{named} was not compared: {with_more:?}"
        );
    }
}
