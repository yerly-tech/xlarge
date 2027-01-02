//! The walks of screens, lists and their pages, pickers, the palette, what a screen offers (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::walk_helpers::*;

mod every_field;
mod list_actions;
mod notifications;
mod pages;
mod screens;

#[test]
fn a_cross_module_refusal_can_fetch_just_its_module() {
    for language in ["en", "de", "tr"] {
        let words = modules::dictionary_for(language, Some("module:calibration")).unwrap();
        assert!(words["calibration.retired"].is_string());
        assert!(words.get("partners.field.name").is_none());
    }
}

/// The deals screen as any A2UI 1.0 renderer reads it (spec 208): the type
/// under `component`, the properties beside it, the tree hung from `root` by
/// its `children`, the rows bound as `{"@path": …}`. Run with `--nocapture`,
/// it prints what it was sent: the fixture a2ui-nsh validates is that output.
#[tokio::test]
async fn the_deals_screen_is_one_any_a2ui_renderer_reads() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, screen) = server
        .post(server.action("screen:crm.deals"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{screen}");
    let components = screen[1]["updateComponents"]["components"]
        .as_array()
        .expect("components");
    let by_id = |id: &str| {
        components
            .iter()
            .find(|component| component["id"] == id)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(by_id("root")["component"], "Card", "{screen}");
    assert!(
        by_id("root")["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(|child| child == "table")),
        "{screen}"
    );
    assert_eq!(by_id("table")["component"], "Table");
    assert_eq!(
        by_id("table")["rows"],
        serde_json::json!({ "@path": "/deals" })
    );
    assert!(
        components
            .iter()
            .all(|component| component.get("componentType").is_none()
                && component.get("properties").is_none()
                && component.get("parent").is_none()),
        "{screen}"
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&screen).expect("the screen is json")
    );
}

/// One real screen for every component of the catalog, as any A2UI 1.0
/// renderer reads it (spec 208): what a2ui-nsh validates its renderer
/// against, captured the way the deals walk above asks for its screen.
/// Each screen is asked by the owner, with the rows it needs planted first
/// so that its lists, charts, calendar and conversation are not empty, and
/// written to `target/a2ui-captures/<screen>.json` as
/// `{"source", "catalog", "messages"}`. `index.json` names, for each
/// component, the file that shows it, or why none does. Not part of
/// `just test`: `just a2ui-captures` runs it.
#[tokio::test]
#[ignore = "writes the a2ui-nsh captures; run with just a2ui-captures"]
async fn one_real_screen_shows_each_component_of_the_catalog() {
    let server = ready().await;
    let owner = server.owner().await;
    let call = |action: &'static str, context: serde_json::Value| {
        let server = &server;
        let owner = owner.clone();
        async move {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        }
    };
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();

    // A customer, changed once and talked about: their screen has a card,
    // a history and a conversation.
    let partner = call(
        "partners.create",
        serde_json::json!({ "name": "Acme Kimya" }),
    )
    .await;
    for text in ["Is the order sealed?", "Sealed, on the second shelf."] {
        call(
            "talk.write",
            serde_json::json!({ "kind": "partner", "id": partner["id"],
                                "screen": "partners.partner", "label": "Acme Kimya",
                                "text": text, "tell": [] }),
        )
        .await;
    }
    // A department with its head and its history, for the screen that
    // lays one out in columns.
    let department = call(
        "departments.create",
        serde_json::json!({ "code": "QC", "name": "Quality control" }),
    )
    .await;
    // An instrument under calibration, so the first screen's chart of
    // instruments by state has a slice.
    call(
        "equipment.create",
        serde_json::json!({ "code": "CAP-1", "name": "A balance" }),
    )
    .await;
    call(
        "calibration.enrol",
        serde_json::json!({ "equipment": "CAP-1", "intervalDays": 365 }),
    )
    .await;

    // A bank account that prints prenumbered cheques, and one cheque
    // printed on it: the cheque book has a leaf.
    let account = call(
        "bank.add_account",
        serde_json::json!({ "name": "Main", "bank": "Ziraat",
                            "iban": "TR420001000000000000000001", "ledgerAccount": "102" }),
    )
    .await;
    let mut settings = serde_json::json!({
        "id": account["id"], "version": account["version"],
        "prenumberedCheques": true, "nextChequeNumber": 100, "chequePrintStub": false,
    });
    for place in ["Date", "Payee", "Amount", "Words", "Memo"] {
        for side in ["Top", "Left"] {
            let key = format!("cheque{place}{side}");
            settings[&key] = account[&key].clone();
        }
    }
    call("bank.change_cheque_settings", settings).await;
    let cheque = call(
        "bank.add_cheque",
        serde_json::json!({ "kind": "issued", "bank": "Ziraat", "account": account["id"],
                            "amount": "100", "dueOn": today }),
    )
    .await;
    call(
        "bank.print_prenumbered",
        serde_json::json!({ "id": account["id"], "cheques": [cheque["id"]],
                            "firstNumber": "100" }),
    )
    .await;

    // Two events this month, for the calendar.
    for (title, hour) in [("Fire drill", "09:00"), ("Open day", "14:00")] {
        call(
            "company_events.create",
            serde_json::json!({ "title": title, "startsAt": format!("{today}T{hour}") }),
        )
        .await;
    }

    // An import whose file was checked and one row of it refused: the job's
    // screen asks before it carries the rest on.
    let (status, file) = server
        .send_json(a_sheet(
            &owner,
            "partners.csv",
            "name,email\nNorth,north@example.com\n,somebody@example.com\n",
        ))
        .await;
    assert_eq!(status, 200, "{file}");
    let job = call(
        "imports.start",
        serde_json::json!({ "action": "partners.create", "file": file["id"] }),
    )
    .await;

    // The screens, the ones that show the most first. Every one is a
    // screen this build ships, asked exactly as the client asks for it,
    // with the rows planted above where its data model says they are.
    let screens: [(&str, serde_json::Value, &[&str]); 11] = [
        (
            "shell.overview",
            serde_json::json!({ "period": "last_30_days" }),
            &[],
        ),
        (
            "shell.dashboard",
            serde_json::json!({}),
            &["/calibration/byStatus"],
        ),
        (
            "partners.partner",
            serde_json::json!({ "id": partner["id"] }),
            &["/talk", "/history"],
        ),
        (
            "departments.department",
            serde_json::json!({ "id": department["id"] }),
            &["/history"],
        ),
        ("workspace.menu", serde_json::json!({}), &[]),
        (
            "bank.cheque_book",
            serde_json::json!({ "id": account["id"] }),
            &["/leaves"],
        ),
        (
            "calendar.month",
            serde_json::json!({}),
            &["/calendar/items"],
        ),
        (
            "imports.job",
            serde_json::json!({ "id": job["id"] }),
            &["/problems/rows"],
        ),
        ("stock.adjust_form", serde_json::json!({}), &[]),
        ("agents.assistant", serde_json::json!({}), &[]),
        ("auth.own-second-step", serde_json::json!({}), &[]),
    ];

    let catalog: serde_json::Value =
        serde_json::from_str(xlarge_catalog::CATALOG).expect("the catalog is json");
    let names: Vec<String> = catalog["components"]
        .as_object()
        .expect("the catalog's components")
        .keys()
        .cloned()
        .collect();
    assert_eq!(names.len(), 22, "{names:?}");
    let out =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/a2ui-captures");
    std::fs::create_dir_all(&out).expect("the captures' folder");
    let commit = std::env::var("XLARGE_A2UI_COMMIT").unwrap_or_else(|_| "unknown".into());

    let mut shown: std::collections::BTreeMap<String, String> = Default::default();
    for (screen, context, planted) in screens {
        let action = format!("screen:{screen}");
        let (status, messages) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {messages}");
        let model = messages
            .as_array()
            .expect("messages")
            .iter()
            .find_map(|message| message.get("updateDataModel"))
            .map(|update| update["value"].clone())
            .unwrap_or_default();
        for pointer in planted {
            assert!(
                model
                    .pointer(pointer)
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|rows| !rows.is_empty()),
                "{action}: nothing at {pointer}: {model}"
            );
        }
        let used: std::collections::BTreeSet<String> = messages
            .as_array()
            .expect("messages")
            .iter()
            .filter_map(|message| message["updateComponents"]["components"].as_array())
            .flatten()
            .filter_map(|component| component["component"].as_str())
            .map(String::from)
            .collect();
        let file = format!("{screen}.json");
        for component in &used {
            assert!(
                names.contains(component),
                "{action} sent a {component}, which is not in the catalog"
            );
            shown
                .entry(component.clone())
                .or_insert_with(|| file.clone());
        }
        let capture = serde_json::json!({
            "source": format!(
                "xlarge, one_real_screen_shows_each_component_of_the_catalog, {action}, {commit}, {today}"
            ),
            "catalog": catalog,
            "messages": messages,
        });
        std::fs::write(
            out.join(&file),
            serde_json::to_string_pretty(&capture).expect("json") + "\n",
        )
        .expect("a capture written");
        println!(
            "{file}: {}",
            used.into_iter().collect::<Vec<_>>().join(", ")
        );
    }

    // What no capture shows, and why: a component no screen of this build
    // declares has nothing real to capture. One a screen declares and no
    // capture shows is this walk's fault, and stops it. A vertical's own
    // screens are captured where the vertical is (spec 207 step 2.4).
    let verticals: std::collections::BTreeSet<String> = modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect();
    let mut declared: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (surface, text) in modules::surfaces() {
        let module = surface
            .split_once('.')
            .map_or(surface, |(module, _)| module);
        if verticals.contains(module) {
            continue;
        }
        let Ok(def) = SurfaceDef::parse(text) else {
            continue;
        };
        for component in def.components {
            declared
                .entry(component.component_type)
                .or_default()
                .push(surface.to_string());
        }
    }
    let mut index = serde_json::Map::new();
    for name in &names {
        let entry = match shown.get(name) {
            Some(file) => serde_json::json!({ "file": file }),
            None => {
                assert!(
                    !declared.contains_key(name),
                    "a screen of this build declares a {name}, and no capture shows one: {:?}",
                    declared.get(name)
                );
                serde_json::json!({
                    "file": "none",
                    "reason": format!("no core screen of this build declares the {name} component"),
                })
            }
        };
        index.insert(name.clone(), entry);
    }
    std::fs::write(
        out.join("index.json"),
        serde_json::to_string_pretty(&serde_json::Value::Object(index)).expect("json") + "\n",
    )
    .expect("the index written");
}

/// Send the browser's extra field through each actual handler. Each example
/// deliberately fails a business rule *after* decoding, without making a write.
#[tokio::test]
async fn every_once_form_accepts_the_browser_key() {
    use serde_json::json;
    let server = ready().await;
    let owner = server.owner().await;
    let mut checked = 0;
    for (surface, source) in modules::surfaces() {
        let def = xlarge_catalog::SurfaceDef::parse(source).expect("a surface");
        for form in def.components {
            let props = &form.properties;
            if form.component_type != "Form"
                || props.get("once").and_then(|v| v.as_bool()) != Some(true)
            {
                continue;
            }
            let action = props["submit"].as_str().expect("once form submit");
            let (mut context, expected) = match action {
                "calibration.record" => (
                    json!({"equipment":"missing-instrument","calibratedOn":"2026-01-01","outcome":"pass"}),
                    "calibration.no_such_equipment",
                ),
                "payment.charge_card" => (
                    json!({"card":"missing-card","amountKurus":0}),
                    "payment.card_bad_amount",
                ),
                "accounting.post_accrual" => (
                    json!({"id":"invalid","journal":"missing"}),
                    "accounting.accrual_request_invalid",
                ),
                _ => panic!("{surface}: supply a decoding example for {action}"),
            };
            context["idempotencyKey"] = json!("once-form-example");
            let (_, body) = server
                .post(
                    json!({"surfaceId":surface,"action":action,"context":context}),
                    Some(&owner),
                )
                .await;
            assert_eq!(body["code"], expected, "{surface}: {action}: {body}");
            checked += 1;
        }
    }
    assert!(checked > 0);
}
