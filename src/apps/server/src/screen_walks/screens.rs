//! What a screen offers: confirmations, the overview, drawable screens, the dictionary, cards, search, the palette's records, today.
#![cfg(test)]

use crate::walk_helpers::*;

/// An action the registry says asks to be confirmed is confirmed on a
/// screen too: the button or form that sends it carries `confirm`, and
/// the renderer asks before it sends. One that does not ask carries
/// nothing (the phase-3 audit).
#[tokio::test]
async fn a_screen_says_which_of_its_actions_ask_to_be_confirmed() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, partner) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                "context": { "name": "Confirm Ltd" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{partner}");
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "screen:partners.partner",
                                "context": { "id": partner["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    // Every object anywhere in the screen that sends an action, and
    // whether it says to ask first.
    fn senders(value: &serde_json::Value, found: &mut Vec<(String, bool)>) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(action) = map
                    .get("submit")
                    .or_else(|| map.get("action"))
                    .and_then(|v| v.as_str())
                {
                    found.push((
                        action.to_string(),
                        map.get("confirm") == Some(&serde_json::json!(true)),
                    ));
                }
                map.values().for_each(|v| senders(v, found));
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| senders(v, found)),
            _ => {}
        }
    }
    let mut found = vec![];
    senders(&body, &mut found);
    // Archiving hides a partner everywhere, so it asks; putting one back is
    // the undo, and does not.
    assert!(
        found.contains(&("partners.archive".to_string(), true)),
        "{found:?}"
    );
    assert!(
        found.contains(&("partners.restore".to_string(), false)),
        "{found:?}"
    );
}

/// The management overview (spec 038): the owner's and the managers',
/// read for a period, each module's card hung in its slot with its own
/// figures for that period; staff are refused it.
#[tokio::test]
async fn the_management_overview_is_each_module_s_figures_for_a_period() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, screen) = server
        .post(
            serde_json::json!({
                "surfaceId": "", "action": "screen:shell.overview",
                "context": { "period": "last_30_days" },
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    let model = screen
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|message| message.get("updateDataModel"))
        .expect("the data model");
    let value = &model["value"];
    assert_eq!(value["_period"]["preset"], "last_30_days", "{value}");
    for (key, figure) in [
        ("quality_overview", "openComplaints"),
        ("calibration_overview", "dueSoon"),
    ] {
        assert!(value[key][figure].is_u64(), "{key}.{figure}: {value}");
    }
    let drawn = screen.to_string();
    for card in [
        "accounting_overview_card__root",
        "stock_overview_card__root",
        "quality_overview_card__root",
        "calibration_overview_card__root",
    ] {
        assert!(drawn.contains(card), "{card} is not hung");
    }

    let staff = server.joins(Role::Staff).await;
    let (status, refused) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "screen:shell.overview", "context": {} }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
}

#[tokio::test]
async fn every_screen_in_this_build_is_drawable_and_points_at_real_work() {
    // The platform ships screens now, not only modules, so the check that
    // used to live in one module belongs to the build as a whole. The
    // scripts product's screens are compiled in whether or not it is offered,
    // so its actions must be in the registry this test reads.
    let actions: Vec<&str> = modules::registry_with_scripts(true)
        .expect("a registry")
        .iter()
        .map(|def| def.name)
        .collect();
    let screens: Vec<&str> = modules::surfaces().iter().map(|(name, _)| *name).collect();
    // A picker into a module a vertical brings is real work where the
    // vertical is built in, and left off where it is not (spec 207 step 2.5).
    let verticals = modules::not_carried_but_used();
    let a_vertical_s = |reference: &str| {
        reference
            .split_once('.')
            .is_some_and(|(module, _)| verticals.contains(module))
    };

    for (name, text) in modules::surfaces() {
        let def = SurfaceDef::parse(text).unwrap_or_else(|err| panic!("{name}: {err}"));
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
        for reference in def.references() {
            if a_vertical_s(&reference) {
                continue;
            }
            let found = match (
                xlarge_catalog::screen_of(&reference),
                xlarge_catalog::export_of(&reference),
            ) {
                (Some(screen), _) => screens.contains(&screen),
                // A download names a screen and a shape, and both have to
                // be there: a button that asks for a shape nobody offers
                // is as dead as one that names no screen.
                (None, Some((screen, shape))) => {
                    screens.contains(&screen)
                        && shape.parse::<xlarge_platform::report::Shape>().is_ok()
                }
                // A request in words is the door's (spec 033): answered
                // where the registry is, and not an action of it.
                (None, None) => {
                    actions.contains(&reference.as_str())
                        || crate::auth::is_public(&reference)
                        || reference == xlarge_platform::agents::ASK
                }
            };
            assert!(found, "{name} points at '{reference}', which nobody wrote");
        }
    }
}

/// Every word a screen names is in every language's dictionary. A column
/// headed `manufacturing.field.sku` was drawn as its code at both widths,
/// and every walk passed (spec 117).
#[test]
fn every_word_a_screen_names_is_in_every_dictionary() {
    fn named(value: &toml::Value, words: &mut Vec<String>) {
        match value {
            toml::Value::Table(table) => {
                for (key, inner) in table {
                    let word = inner.as_str().filter(|text| {
                        !text.starts_with('/') && text.contains('.') && text.parse::<f64>().is_err()
                    });
                    match (key.as_str(), word) {
                        ("label" | "title" | "submit_label" | "example", Some(word)) => {
                            words.push(word.to_string());
                        }
                        _ => named(inner, words),
                    }
                }
                if let (Some(toml::Value::Array(options)), Some(prefix)) = (
                    table.get("options"),
                    table.get("option_prefix").and_then(toml::Value::as_str),
                ) {
                    words.extend(
                        options
                            .iter()
                            .filter_map(toml::Value::as_str)
                            .map(|option| format!("{prefix}{option}")),
                    );
                }
            }
            toml::Value::Array(items) => items.iter().for_each(|item| named(item, words)),
            _ => {}
        }
    }
    let mut missing = Vec::new();
    for language in ["en", "tr", "de"] {
        let dictionary = modules::dictionary(language).expect("a dictionary");
        for (name, text) in modules::surfaces() {
            let screen: toml::Value =
                toml::from_str(text).unwrap_or_else(|err| panic!("{name}: {err}"));
            let mut words = Vec::new();
            named(&screen, &mut words);
            for word in words {
                if dictionary[word.as_str()]
                    .as_str()
                    .is_none_or(|text| text.trim().is_empty())
                {
                    missing.push(format!("{language}: {name}: {word}"));
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "words no dictionary holds:\n{}",
        missing.join("\n")
    );
}

/// A card's values are corrected where they are read, by whoever may
/// change the card (spec 009). The screen names the action and each
/// value's box, and has the rows of every picker those boxes offer before
/// it goes out. Somebody who may not read a card is not shown one, and the
/// directory leads an owner to the card while everybody else only reads it.
/// Two people correcting one value at the version they both read: the
/// second is told, on the version, and nothing of the first is lost.
#[tokio::test]
async fn a_card_is_corrected_where_it_is_read_by_whoever_may_change_it() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, card) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.create",
                                "context": { "name": "Ayla Demir" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{card}");
    let open = |token: String| {
        let id = card["id"].clone();
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": "screen:employees.card",
                                        "context": { "id": id } }),
                    Some(&token),
                )
                .await
        }
    };
    let component = |screen: &serde_json::Value, id: &str| {
        screen[1]["updateComponents"]["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["id"] == id)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };

    let (status, screen) = open(owner.clone()).await;
    assert_eq!(status, 200, "{screen}");
    let detail = component(&screen, "card");
    assert_eq!(detail["update"], "employees.update");
    let rows = detail["rows"].as_array().expect("rows");
    let row = |field: &str| {
        rows.iter()
            .find(|row| row["field"] == field)
            .cloned()
            .unwrap_or_else(|| panic!("no row {field}: {detail}"))
    };
    assert_eq!(row("name")["edit"]["input"], "text");
    assert_eq!(row("managerName")["edit"]["field"], "manager");
    assert_eq!(row("departmentName")["edit"]["value"], "code");
    assert!(
        row("userEmail").get("edit").is_none(),
        "the account is linked by its own act, never typed over"
    );
    let data = &screen[2]["updateDataModel"]["value"];
    for list in [
        "employees.positions",
        "departments.list",
        "employees.available",
    ] {
        assert!(data[list].is_array(), "the {list} picker is empty: {data}");
    }
    // Leaving is offered to somebody here and coming back to somebody who
    // has left; the screen says which by what it read.
    assert_eq!(
        component(&screen, "leave")["unless"],
        serde_json::json!({ "@path": "/employee/archived" })
    );
    assert_eq!(
        component(&screen, "rehire")["when"],
        serde_json::json!({ "@path": "/employee/archived" })
    );
    assert_eq!(
        component(&screen, "leave")["version"],
        serde_json::json!({ "@path": "/employee/version" })
    );

    let operator = server.joins(Role::Operator).await;
    let (status, refused) = open(operator).await;
    assert_eq!(
        status, 403,
        "an operator reads the directory, not the cards: {refused}"
    );

    let directory = |token: String| {
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": "screen:employees.directory",
                                        "context": {} }),
                    Some(&token),
                )
                .await
        }
    };
    let staff = server.joins(Role::Staff).await;
    let (status, for_staff) = directory(staff).await;
    assert_eq!(status, 200, "{for_staff}");
    assert!(
        component(&for_staff, "table").get("rowAction").is_none(),
        "a row that leads to a padlock is not a row to click"
    );
    let (_, for_owner) = directory(owner.clone()).await;
    assert_eq!(
        component(&for_owner, "table")["rowAction"],
        "screen:employees.card"
    );

    let manager = server.joins(Role::Manager).await;
    let correct = |token: String, name: &str| {
        let context = serde_json::json!({ "id": card["id"], "version": card["version"],
                                          "name": name });
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "employees.card",
                                        "action": "employees.update", "context": context }),
                    Some(&token),
                )
                .await
        }
    };
    let (status, first) = correct(owner.clone(), "Ayla Demirci").await;
    assert_eq!(status, 200, "{first}");
    let (status, second) = correct(manager, "Ayla Kaya").await;
    assert_eq!(status, 400, "{second}");
    assert_eq!(second["code"], "employees.stale");
    assert_eq!(
        second["field"], "version",
        "the screen offers the card as it is now"
    );
    let (status, now) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.get",
                                "context": { "id": card["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{now}");
    assert_eq!(now["name"], "Ayla Demirci");
    assert_eq!(
        now["version"],
        card["version"].as_i64().expect("a version") + 1
    );
}

/// A list screen's table is told how its rows were asked for, so the
/// search box above it asks the same list again with what was typed; and
/// the list narrows on the server (spec 008).
#[tokio::test]
async fn a_list_screen_can_be_searched_on_the_server() {
    let server = ready().await;
    let owner = server.owner().await;
    for name in ["Acme Kimya", "Beta Foods", "Delta Kimya"] {
        let (status, body) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                    "context": { "name": name } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, screen) = server
        .post(server.action("screen:partners.list"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(drawn.contains(r#""search":true"#), "{drawn}");
    assert!(
        drawn.contains(r#""searchAction":"partners.list""#),
        "{drawn}"
    );
    assert!(drawn.contains(r#""searchInput":{"limit":200}"#), "{drawn}");

    // What the box sends: the same input, and what was typed.
    let (status, found) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.list",
                                "context": { "limit": 200, "query": "kim" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{found}");
    let mut names: Vec<&str> = found["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["Acme Kimya", "Delta Kimya"]);
}

/// The palette's record search (spec 008): a customer's number finds the
/// customer and opens their screen, as does their name (spec 009), a
/// position's name finds it on a list with no screen of its own and opens
/// the list narrowed to it, and nothing is ever offered from a list the
/// person may not open.
#[tokio::test]
async fn the_palette_finds_records_on_the_lists_a_person_may_open_and_no_others() {
    let server = ready().await;
    let owner = server.owner().await;
    let mut made = Vec::new();
    for name in ["Palette Chemicals", "Another Customer"] {
        let (status, body) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                    "context": { "name": name } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        made.push(body);
    }
    let palette = made[0].clone();
    let search = |query: &str| {
        serde_json::json!({ "surfaceId": "", "action": "shell.search",
                            "context": { "query": query } })
    };
    let code = palette["code"].as_str().expect("a number").to_string();

    let (status, found) = server.post(search(&code), Some(&owner)).await;
    assert_eq!(status, 200, "{found}");
    let rows = found["rows"].as_array().expect("rows").clone();
    let hit = rows
        .iter()
        .find(|row| row["title"] == code.as_str())
        .unwrap_or_else(|| panic!("the customer is not offered by number: {found}"));
    assert_eq!(hit["screen"], "screen:partners.partner", "{hit}");
    assert_eq!(hit["about"]["id"], palette["id"], "{hit}");
    assert_eq!(hit["list"], "partners.nav.partners", "{hit}");

    let (_, found) = server.post(search("palette chem"), Some(&owner)).await;
    let hit = found["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["detail"] == "Palette Chemicals")
        .cloned()
        .unwrap_or_else(|| panic!("the customer is not offered: {found}"));
    assert_eq!(hit["screen"], "screen:partners.partner", "{hit}");
    assert!(hit["about"]["id"].is_string(), "{hit}");

    // A list whose rows lead nowhere of their own opens narrowed to what
    // was typed: the positions.
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.add_position",
                                "context": { "code": "PALETTE_OP",
                                             "name": "Palette operator",
                                             "collar": "blue" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (_, found) = server.post(search("palette op"), Some(&owner)).await;
    let hit = found["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["title"] == "PALETTE_OP")
        .cloned()
        .unwrap_or_else(|| panic!("the position is not offered: {found}"));
    assert_eq!(hit["screen"], "screen:employees.positions", "{hit}");
    assert_eq!(hit["about"]["query"], "palette op", "{hit}");
    // Opened that way, the list is narrowed and its box says to what.
    let (status, screen) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "screen:employees.positions",
                                "context": hit["about"] }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(drawn.contains("Palette operator"), "{drawn}");
    assert!(!drawn.contains("ANALYST"), "{drawn}");
    assert!(drawn.contains(r#""searchText":"palette op""#), "{drawn}");

    // One letter finds everything, so it finds nothing.
    let (_, found) = server.post(search("w"), Some(&owner)).await;
    assert_eq!(found["rows"], serde_json::json!([]), "{found}");

    // A customer following a link finds nothing of the workspace's: the
    // lists in their menu are their own, and the partners are not one.
    let (_, issued) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.issue",
                                "context": { "partner": palette["id"] } }),
            Some(&owner),
        )
        .await;
    let (_, opened) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "customer_portal.open",
                                "context": { "link": issued["secretLink"] } }),
            None,
        )
        .await;
    let customer = opened["token"].as_str().expect("a portal session");
    let (status, found) = server.post(search(&code), Some(customer)).await;
    assert_eq!(status, 200, "{found}");
    assert_eq!(found["rows"], serde_json::json!([]), "{found}");

    // A workspace without the partners module is never offered a partner,
    // whoever asks.
    xlarge_platform::entitlement::revoke(&server.db, "acme", "partners")
        .await
        .expect("revoked");
    let owner = server.owner().await;
    let (status, found) = server.post(search(&code), Some(&owner)).await;
    assert_eq!(status, 200, "{found}");
    assert!(
        !found.to_string().contains("screen:partners.partner"),
        "a partner offered from a module this workspace does not have: {found}"
    );
}

/// Today opens on what waits for the person (spec 213, 3C), the owner's and
/// a staff member's alike: their own work is the first block, its three
/// figures a third of the row each; the modules' figures come after it, and
/// a module's chart after every module's figures. A person for whom nothing
/// waits is sent three zeros as numbers and the sentence that says so.
#[tokio::test]
async fn today_opens_on_the_persons_own_work_then_the_figures_then_the_charts() {
    let server = ready().await;
    let owner = server.owner().await;
    let staff = server.joins(Role::Staff).await;
    let idle = server
        .joins_as("nothing-waits@example.com", Role::Staff)
        .await;
    for (token, summary) in [(&owner, "Read the month"), (&staff, "Call the supplier")] {
        let (status, added) = server
            .post(
                serde_json::json!({
                    "surfaceId": "", "action": "activities.add_mine",
                    "context": { "type": "todo", "summary": summary, "dueOn": "2099-08-01" }
                }),
                Some(token),
            )
            .await;
        assert_eq!(status, 200, "{added}");
    }

    for (who, token, waits) in [
        ("owner", &owner, true),
        ("staff", &staff, true),
        ("idle", &idle, false),
    ] {
        let (status, screen) = server
            .post(server.action("screen:shell.dashboard"), Some(token))
            .await;
        assert_eq!(status, 200, "{who}: {screen}");
        let components = screen[1]["updateComponents"]["components"]
            .as_array()
            .expect("components")
            .clone();
        let by_id = |id: &str| {
            components
                .iter()
                .find(|component| component["id"] == id)
                .cloned()
                .unwrap_or_default()
        };
        let children = |id: &str| -> Vec<String> {
            by_id(id)["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|child| child.as_str().map(str::to_string))
                .collect()
        };

        // The person's work is the first block, and the modules' after it.
        assert_eq!(children("root"), ["work", "cards"], "{who}: {screen}");
        assert_eq!(
            children("work"),
            ["waiting", "asked", "activities", "nothing_waiting", "open"],
            "{who}"
        );
        for id in ["waiting", "asked", "activities"] {
            assert_eq!(by_id(id)["component"], "Metric", "{who}: {id}");
            assert_eq!(by_id(id)["span"], 4, "{who}: {id}");
        }
        assert_eq!(by_id("work")["plain"], true, "no card around the tiles");
        assert_eq!(by_id("cards")["plain"], true, "no card around the cards");

        // Of the modules' blocks, every chart comes after every figure.
        let draws_a_chart = |id: &str| {
            let mut stack = vec![id.to_string()];
            while let Some(id) = stack.pop() {
                let component = by_id(&id);
                if component["component"] == "Chart" && component["kind"] != "sparkline" {
                    return true;
                }
                stack.extend(children(&id));
            }
            false
        };
        let blocks: Vec<bool> = children("cards")
            .iter()
            .map(|id| draws_a_chart(id))
            .collect();
        assert!(
            blocks.iter().any(|chart| *chart) && blocks.iter().any(|chart| !*chart),
            "{who}: the walk's workspace has a module's figures and a module's chart: {blocks:?}"
        );
        assert!(
            blocks.windows(2).all(|pair| pair[0] <= pair[1]),
            "{who}: a chart before a figure: {:?} {blocks:?}",
            children("cards")
        );

        // The zero is a zero, and the words for it are on the screen.
        let model = screen
            .as_array()
            .expect("messages")
            .iter()
            .find_map(|message| message["updateDataModel"]["value"].get("metrics").cloned())
            .expect("the person's figures");
        for key in ["waitingForMe", "myPending", "myActivities"] {
            assert!(model[key].is_u64(), "{who}: {key} is a count: {model}");
        }
        assert_eq!(
            by_id("nothing_waiting")["code"],
            "shell.metric.nothing_waiting"
        );
        assert_eq!(
            by_id("nothing_waiting")["when"],
            serde_json::json!({ "@path": "/metrics/nothingWaiting" })
        );
        if waits {
            assert_eq!(model["myActivities"], 1, "{who}: {model}");
            assert_eq!(model["nothingWaiting"], false, "{who}: {model}");
        } else {
            assert_eq!(
                model,
                serde_json::json!({
                    "waitingForMe": 0, "myPending": 0, "myActivities": 0, "nothingWaiting": true
                }),
                "{who}"
            );
        }
    }
    for language in ["tr", "en", "de"] {
        let words = xlarge_platform::i18n::say(language, "shell.metric.nothing_waiting", &[]);
        assert_ne!(
            words, "shell.metric.nothing_waiting",
            "{language} has the words"
        );
    }
}

#[tokio::test]
async fn only_the_owner_gets_the_settings_controls() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    for (screen, id, property, action) in [
        (
            "accounting.periods",
            "close",
            "submit",
            "accounting.close_period",
        ),
        (
            "accounting.periods",
            "reopen",
            "submit",
            "accounting.reopen_period",
        ),
        (
            "accounting.periods",
            "grant",
            "submit",
            "accounting.grant_exception",
        ),
        (
            "appointment.types",
            "portal",
            "update",
            "appointment.set_settings",
        ),
        (
            "campaigns.consents",
            "switch",
            "update",
            "campaigns.set_settings",
        ),
        (
            "emergency.board",
            "thresholds",
            "submit",
            "emergency.set_thresholds",
        ),
        (
            "employees.settings",
            "details",
            "update",
            "employees.set_settings",
        ),
        (
            "helpdesk.settings",
            "details",
            "update",
            "helpdesk.set_settings",
        ),
        ("ohs.readers", "add", "submit", "ohs.add_health_reader"),
        (
            "ohs.readers",
            "remove",
            "submit",
            "ohs.remove_health_reader",
        ),
        ("payroll.rates", "accept", "submit", "payroll.accept"),
        (
            "payroll.settings",
            "details",
            "update",
            "payroll.set_settings",
        ),
        (
            "recruitment.stages",
            "keeping_details",
            "update",
            "recruitment.set_settings",
        ),
        (
            "visitors.list",
            "keeping_days",
            "update",
            "visitors.set_settings",
        ),
    ] {
        for (person, editable) in [(&owner, true), (&manager, false)] {
            let (status, answer) = server
                .post(server.action(&format!("screen:{screen}")), Some(person))
                .await;
            assert_eq!(status, 200, "{screen} {answer}");
            let components = answer[1]["updateComponents"]["components"]
                .as_array()
                .expect("components");
            let control = components.iter().find(|c| c["id"] == id);
            if property == "update" {
                let detail = control.expect("the values remain readable");
                let rows = detail["rows"].as_array().expect("screen rows");
                assert!(!rows.is_empty());
                assert_eq!(
                    rows.iter().any(|row| row.get("edit").is_some()),
                    editable,
                    "{screen}"
                );
            } else {
                assert_eq!(control.is_some(), editable, "{action}");
            }
            assert_eq!(
                control.and_then(|c| c[property].as_str()),
                editable.then_some(action),
                "{screen}"
            );
        }
    }
}
