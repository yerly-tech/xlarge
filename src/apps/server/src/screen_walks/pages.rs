//! Lists and their pages, a screen about one thing, pickers, the palette and the drag.
#![cfg(test)]

use crate::walk_helpers::*;

/// A list longer than its page says where the next one starts, and a list
/// that fits says nothing.
///
/// The server has sent a cursor since phase 1 and no line of the client read
/// it, so every list was one page long however many rows it had. What the
/// screen now carries is enough for the client to ask for the rest without
/// knowing a query: the action that filled the list, what it was asked
/// with, and the cursor — and asking with them returns exactly the rows the
/// first page did not, with none repeated.
#[tokio::test]
async fn a_list_longer_than_its_page_says_where_the_next_page_starts() {
    let server = ready().await;
    let owner = server.owner().await;

    let screen = |messages: &serde_json::Value| messages[2]["updateDataModel"]["value"].clone();

    // Nothing yet: one page holds everything, and nothing says otherwise.
    let (status, empty) = server
        .post(server.action("screen:departments.list"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{empty}");
    assert!(
        screen(&empty).get(xlarge_catalog::MORE).is_none(),
        "a list that fits its page offered more: {empty}"
    );

    // One more than the screen's page of fifty.
    for n in 0..51 {
        let (status, answer) = server
            .post(
                serde_json::json!({
                    "surfaceId": "", "action": "departments.create",
                    "context": { "code": format!("D{n:03}"), "name": format!("Department {n}") }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
    }

    let (_, full) = server
        .post(server.action("screen:departments.list"), Some(&owner))
        .await;
    let model = screen(&full);
    let first = model["departments"].as_array().expect("rows").clone();
    assert_eq!(first.len(), 50, "the screen's own page size is fifty");
    let more = &model[xlarge_catalog::MORE]["departments"];
    assert_eq!(more["action"], "departments.list", "{model}");
    assert_eq!(more["input"]["limit"], 50, "{model}");
    let cursor = more["cursor"].as_str().expect("a cursor");

    // Asked the way the client asks: the same action, the same input, and
    // the cursor handed back as it was given.
    let mut context = more["input"].clone();
    context["cursor"] = serde_json::Value::String(cursor.to_string());
    let (status, next) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "departments.list", "context": context }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{next}");
    let rest = next["rows"].as_array().expect("rows");
    assert_eq!(rest.len(), 1, "the fifty-first row, and only it: {next}");
    assert!(
        next.get("nextCursor")
            .is_none_or(serde_json::Value::is_null),
        "the last page said there was more: {next}"
    );
    let seen: std::collections::BTreeSet<&str> = first
        .iter()
        .chain(rest.iter())
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(
        seen.len(),
        51,
        "a row came back on both pages, or one on neither"
    );
}

#[tokio::test]
async fn one_name_asks_for_rows_and_another_asks_for_a_screen() {
    let server = ready().await;
    let token = server.owner().await;

    let (status, rows) = server
        .post(server.action("partners.list"), Some(&token))
        .await;
    assert_eq!(status, 200, "{rows}");
    assert!(rows["rows"].is_array(), "{rows}");

    let (status, screen) = server
        .post(server.action("screen:partners.list"), Some(&token))
        .await;
    assert_eq!(status, 200, "{screen}");
    // A2UI names a message by its key, not by a `type` field, and creates a
    // surface empty: the components arrive in the message after it.
    assert_eq!(
        screen[0]["createSurface"]["surfaceId"], "partners.list",
        "{screen}"
    );
    assert_eq!(
        screen[1]["updateComponents"]["surfaceId"], "partners.list",
        "{screen}"
    );

    // The prefix is not a way around the registry: a screen nobody wrote is
    // still nothing.
    let (status, body) = server
        .post(server.action("screen:nothing.here"), Some(&token))
        .await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["code"], "surface.unknown");
}

/// A screen can be opened **about** one thing.
///
/// Until this, a screen could only ask a question with no subject: its
/// query was called with a page size and nothing else, so a table row had
/// nowhere to lead and a screen about one record — the refused rows of one
/// import, the tests of one sample — could not be written at all. The
/// surface says which field its subject arrives as (`about = "job"`), and
/// that one field is all that is passed: a screen that merged whatever it
/// was opened with would let a caller put fields of their own choosing
/// into an action that never expected them.
#[tokio::test]
async fn a_screen_can_be_opened_about_one_thing() {
    let server = ready().await;
    let owner = server.owner().await;

    // A file with the columns a partner is made of, and a row that leaves
    // the name out: the check keeps the file and refuses that row, so this
    // screen has one thing to show about that one job.
    let (status, uploaded) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {owner}"))
                .header("content-type", "text/csv")
                .header("x-file-name", "partners.csv")
                .header("x-file-retention", "scratch")
                .body(Body::from("name,email\n,somebody@example.com\n"))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{uploaded}");
    let (status, checked) = server
        .post(
            serde_json::json!({
                "surfaceId": "imports.new",
                "action": "imports.start",
                "context": { "action": "partners.create", "file": uploaded["id"] },
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{checked}");
    assert_eq!(checked["failed"], 1, "{checked}");
    let job = checked["id"].as_str().expect("a job").to_string();

    // Opened about that job: the rows on the screen are its own.
    let (status, messages) = server
        .post(
            serde_json::json!({
                "surfaceId": "imports.jobs",
                "action": "screen:imports.job",
                "context": { "id": job },
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{messages}");
    let model = messages
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|message| message["updateDataModel"]["value"].as_object())
        .expect("a data model");
    // The screen reads two more things of the same answer, so the rows are
    // beside them, and the table is told where.
    let answer = &model["problems"];
    assert_eq!(
        answer
            .as_object()
            .expect("the rows and what is beside them")
            .keys()
            .collect::<Vec<_>>(),
        ["awaitingApproval", "rejectedFile", "rows"],
        "{answer}"
    );
    let table = messages[1]["updateComponents"]["components"]
        .as_array()
        .expect("components")
        .iter()
        .find(|component| component["id"] == "table")
        .expect("the table");
    assert_eq!(table["rows"]["@path"], "/problems/rows", "{table}");
    let problems = answer["rows"].as_array().expect("the refused rows");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0]["n"], 2, "the row a spreadsheet shows");
    assert_eq!(problems[0]["code"], "field.required", "{problems:?}");

    // And opened about nothing, it says so rather than answering about
    // somebody else's import.
    let (status, refused) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "screen:imports.job",
                "context": {},
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "surface.needs_a_subject");
    assert_eq!(refused["field"], "id");
}

/// A form reads nothing, and for that reason alone thirteen of them were
/// drawn for anybody who asked: the owner-only invite form with its closed
/// list of roles, and the forms of modules a workspace was never granted.
/// Opening a screen is an action (ADR 0012), so it is refused where its
/// action is.
#[tokio::test]
async fn a_screen_with_nothing_to_read_is_refused_where_its_action_is() {
    let server = ready().await;
    let staff = server.joins(Role::Staff).await;

    // Every screen in this build that has no rows of its own, asked for
    // with no token at all. The doors are drawn; nothing else is.
    let mut checked = 0;
    for (surface, text) in modules::surfaces() {
        let def = SurfaceDef::parse(text).expect("a surface");
        if def.query.is_some() {
            continue;
        }
        checked += 1;
        let (status, body) = server
            .post(server.action(&format!("screen:{surface}")), None)
            .await;
        if BEFORE_A_SESSION.contains(&surface) {
            assert_eq!(status, 200, "the door itself: {surface}: {body}");
        } else {
            assert_eq!(status, 401, "{surface} was drawn for a stranger: {body}");
            assert_eq!(body["code"], "identity.no_session", "{surface}");
        }
    }
    assert!(checked > 10, "this build has forms to check: {checked}");

    // With a session, and still not this person's to open.
    let (status, body) = server
        .post(server.action("screen:identity.invite"), Some(&staff))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "action.not_allowed");
    assert_eq!(body["params"]["permission"], "identity.write");

    // What they may do, they may still open: everybody may choose their own
    // password.
    let (status, body) = server
        .post(server.action("screen:auth.password"), Some(&staff))
        .await;
    assert_eq!(status, 200, "{body}");

    let owner = server.owner().await;
    let (status, body) = server
        .post(server.action("screen:identity.invite"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{body}");

    // A module nobody granted has no forms either. No row means denied.
    xlarge_platform::entitlement::revoke(&server.db, "acme", "partners")
        .await
        .expect("revoked");
    let owner = server.owner().await;
    let (status, body) = server
        .post(server.action("screen:partners.form"), Some(&owner))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "entitlement.not_enabled");
    assert_eq!(body["params"]["module"], "partners");
}

/// A record picker is a page like any other list. It used to ask for the
/// largest page there is and drop the cursor, which told the client "these
/// are all the rows there are": in a workspace with twenty thousand
/// products the two-hundred-and-first could not be chosen on any screen,
/// ever, and the dropdown looked whole.
///
/// What this proves is the wire: the screen now says where the picker
/// stopped and what to ask to go on. Drawing a control for it is the
/// client's half and is not in this crate.
#[tokio::test]
async fn a_picker_that_is_one_page_of_many_says_where_it_stopped() {
    let server = ready().await;
    let owner = server.owner().await;

    // One more than the largest page anybody may ask for.
    let page = xlarge_platform::page::MAX_LIMIT;
    for n in 0..=page {
        let (status, made) = server
            .post(
                serde_json::json!({
                    "surfaceId": "", "action": "departments.create",
                    "context": { "code": format!("D{n:04}"), "name": format!("Department {n}") }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{made}");
    }

    // A form with no rows of its own, whose department field is a picker
    // over `departments.list`.
    let (status, screen) = server
        .post(server.action("screen:employees.form"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{screen}");
    let model = screen[2]["updateDataModel"]["value"].clone();
    // A picker's rows land under the action that filled them, which is not
    // the key a screen's own query uses.
    let offered = model["departments.list"].as_array().expect("rows");
    assert_eq!(
        offered.len(),
        page as usize,
        "a picker is filled with one page"
    );

    let more = &model[xlarge_catalog::MORE]["departments.list"];
    assert_eq!(
        more["action"], "departments.list",
        "the picker stopped a page short and said nothing: {model}"
    );
    assert_eq!(more["input"]["limit"], page, "{model}");
    assert!(
        more["cursor"].as_str().is_some_and(|at| !at.is_empty()),
        "{model}"
    );

    // And the screen's own query still says where it stopped, which is the
    // entry this one had to be added beside rather than instead of.
    let (status, screen) = server
        .post(server.action("screen:departments.list"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{screen}");
    let model = screen[2]["updateDataModel"]["value"].clone();
    assert_eq!(
        model[xlarge_catalog::MORE]["departments"]["action"],
        "departments.list",
        "{model}"
    );
}

#[tokio::test]
async fn the_palette_offers_screens_that_finish_the_work_and_nothing_else() {
    let server = ready().await;
    let owner = server.owner().await;
    let (status, shell) = server
        .post(server.action("shell.describe"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{shell}");
    let palette = shell["palette"].as_array().expect("a palette");
    assert!(
        palette.iter().all(|entry| entry["screen"]
            .as_str()
            .is_some_and(|s| s.starts_with("screen:"))),
        "a bare action sent from a palette arrives with nothing filled in: {palette:?}"
    );
    let new_partner = palette
        .iter()
        .find(|entry| entry["does"] == "partners.create")
        .expect("an owner may add a partner");
    assert_eq!(new_partner["screen"], "screen:partners.form");
    assert_eq!(
        new_partner["label"], "partners.title.new",
        "a code, in the person's language"
    );
    // Nothing that needs a record: the palette has none to give, and a
    // record's screen opened bare refuses itself (the phase-3 audit, spec
    // 010). Each screen once, however many forms it holds.
    let mut seen = std::collections::BTreeSet::new();
    for entry in palette {
        let screen = entry["screen"].as_str().expect("a screen");
        let name = screen.trim_start_matches("screen:");
        let def = SurfaceDef::parse(modules::surface(name).expect("a screen")).expect("a surface");
        assert!(
            !crate::shell::needs_a_record(&def),
            "{screen} is offered with no record to open it about"
        );
        assert!(seen.insert(screen.to_string()), "{screen} is offered twice");
        let (status, body) = server.post(server.action(screen), Some(&owner)).await;
        assert_eq!(status, 200, "{screen} opened from the palette: {body}");
    }
    assert!(
        !seen.contains("screen:partners.partner"),
        "a partner's screen is opened from a partner"
    );

    // Somebody who may only look is not offered a form they cannot submit.
    let staff = server.joins(Role::Staff).await;
    let (_, shell) = server
        .post(server.action("shell.describe"), Some(&staff))
        .await;
    let offered = shell["palette"].as_array().expect("a palette");
    assert!(
        offered
            .iter()
            .all(|entry| entry["does"] != "partners.create"),
        "{offered:?}"
    );
}

/// A drag calls the same action as changing the field, so it is offered only
/// to somebody who may make that change (spec 178). The board stays.
#[tokio::test]
async fn a_drag_is_offered_only_to_whoever_may_change_the_field() {
    let server = ready().await;
    let owner = server.owner().await;
    let staff = server.joins(Role::Staff).await;
    let table = |token: &str| {
        let server = &server;
        let token = token.to_string();
        async move {
            let (status, screen) = server
                .post(server.action("screen:crm.leads"), Some(&token))
                .await;
            assert_eq!(status, 200, "{screen}");
            screen
                .as_array()
                .expect("messages")
                .iter()
                .find_map(|message| message.get("updateComponents"))
                .and_then(|update| update.get("components"))
                .and_then(|components| components.as_array())
                .expect("components")
                .iter()
                .find(|component| component["id"] == "table")
                .cloned()
                .unwrap_or(serde_json::Value::Null)
        }
    };

    let owner_table = table(&owner).await;
    assert_eq!(owner_table["group"], "stage");
    assert_eq!(
        owner_table["move"], "crm.move",
        "a drag is the lead's own move, the same act as changing its stage"
    );
    let staff_table = table(&staff).await;
    assert_eq!(staff_table["group"], "stage");
    assert!(
        staff_table.get("move").is_none(),
        "somebody who may not call crm.move is not offered the drag: {staff_table}"
    );
}
