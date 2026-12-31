//! The walks of delegations and added permissions on the person's screen (spec 149).
#![cfg(test)]

use crate::walk_helpers::*;

/// A delegation and an added permission, on the person's screen (spec 149).
const ZONE: &str = "Europe/Istanbul";

/// Half past three in the afternoon, thirty days from today. A day written
/// down here would be past one morning, and its delegation refused.
fn an_afternoon_to_come() -> String {
    let today = xlarge_platform::clock::Clock::System.today(ZONE).date;
    format!("{}T15:30", today + chrono::Days::new(30))
}

fn piece(screen: &serde_json::Value, id: &str) -> serde_json::Value {
    screen
        .get(1)
        .and_then(|message| message.get("updateComponents"))
        .and_then(|update| update.get("components"))
        .and_then(|components| components.as_array())
        .and_then(|components| components.iter().find(|component| component["id"] == id))
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

fn shown(screen: &serde_json::Value) -> &serde_json::Value {
    &screen[2]["updateDataModel"]["value"]
}

async fn call(
    server: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> serde_json::Value {
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {body}");
    body
}

async fn account(server: &Fixture, token: &str, email: &str) -> String {
    let listed = call(
        server,
        token,
        "identity.list",
        serde_json::json!({ "limit": 200 }),
    )
    .await;
    listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["email"] == email)
        .unwrap_or_else(|| panic!("{email} is not here: {listed}"))["id"]
        .as_str()
        .expect("an id")
        .to_string()
}

async fn person(server: &Fixture, token: &str, id: &str) -> serde_json::Value {
    call(
        server,
        token,
        "screen:identity.person",
        serde_json::json!({ "id": id }),
    )
    .await
}

fn controls_are(screen: &serde_json::Value, there: bool) {
    for id in [
        "until_date",
        "until_time",
        "no_end",
        "recall",
        "add",
        "remove",
    ] {
        assert_eq!(!piece(screen, id).is_null(), there, "{id} on {screen}");
    }
}

/// On a manager's screen an owner gives a delegation until a date, until a
/// time, or with no end (spec 149). Until a date ends at that day's end
/// where the workspace is.
#[tokio::test]
async fn an_owner_gives_a_delegation_until_a_date_a_time_or_with_no_end() {
    let server = ready().await;
    let owner = server.owner().await;
    let _manager = server.joins(Role::Manager).await;
    let id = account(&server, &owner, "manager@example.com").await;
    let screen = person(&server, &owner, &id).await;
    let one = &shown(&screen)["person"];
    assert_eq!(one["mayGrant"], true, "{one}");
    assert_eq!(piece(&screen, "until_date")["submit"], "identity.delegate");
    assert_eq!(piece(&screen, "until_time")["submit"], "identity.delegate");
    assert_eq!(piece(&screen, "no_end")["action"], "identity.delegate");
    assert_eq!(
        piece(&screen, "delegate")["title"],
        "identity.action.delegate"
    );

    let today = xlarge_platform::clock::Clock::System.today(ZONE);
    let date = today.to_string();
    let given = call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "date": date }),
    )
    .await;
    let end = serde_json::to_value(today.ends_at()).expect("the day's end");
    assert_eq!(given["until"], end, "until a date is that day's end");
    let held = xlarge_platform::identity::Delegation {
        owner: String::new(),
        until: Some(today.ends_at()),
    };
    assert!(
        xlarge_platform::identity::still_holds(&held, today.starts_at()),
        "it still holds that day"
    );
    assert!(
        !xlarge_platform::identity::still_holds(&held, today.ends_at()),
        "it does not hold the next day"
    );
    let screen = person(&server, &owner, &id).await;
    assert_eq!(shown(&screen)["person"]["delegationDate"], date);

    let typed = an_afternoon_to_come();
    let moment = xlarge_platform::clock::instant(&typed, ZONE).expect("a moment");
    let given = call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "until": typed }),
    )
    .await;
    assert_eq!(
        given["until"],
        serde_json::to_value(moment).expect("written")
    );
    let screen = person(&server, &owner, &id).await;
    assert_eq!(
        shown(&screen)["person"]["delegationWhen"],
        xlarge_platform::clock::stamp(moment, ZONE)
    );
    assert!(shown(&screen)["person"].get("delegationDate").is_none());

    let given = call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert!(given.get("until").is_none() || given["until"].is_null());
    let screen = person(&server, &owner, &id).await;
    assert_eq!(shown(&screen)["person"]["delegationOpen"], true);
    assert!(shown(&screen)["person"].get("delegationWhen").is_none());
}

/// While a delegation holds, the owner takes it back on that screen.
#[tokio::test]
async fn an_owner_takes_a_delegation_back_on_the_persons_screen() {
    let server = ready().await;
    let owner = server.owner().await;
    let _manager = server.joins(Role::Manager).await;
    let id = account(&server, &owner, "manager@example.com").await;
    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    assert_eq!(shown(&screen)["person"]["mayRecall"], true);
    assert_eq!(piece(&screen, "recall")["action"], "identity.recall");
    assert_eq!(piece(&screen, "recall")["label"], "identity.action.recall");
    call(
        &server,
        &owner,
        "identity.recall",
        serde_json::json!({ "id": id }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    let one = &shown(&screen)["person"];
    assert_eq!(one["mayRecall"], false, "{one}");
    assert!(one.get("delegationOpen").is_none(), "{one}");
    assert!(one.get("delegationDate").is_none(), "{one}");
    assert!(one.get("delegationWhen").is_none(), "{one}");
    assert!(
        one.get("delegation").is_none() || one["delegation"].is_null(),
        "{one}"
    );
}

/// The person's screen says that a delegation holds, and until when.
#[tokio::test]
async fn the_persons_screen_shows_a_delegation_and_until_when() {
    let server = ready().await;
    let owner = server.owner().await;
    let _manager = server.joins(Role::Manager).await;
    let id = account(&server, &owner, "manager@example.com").await;
    let today = xlarge_platform::clock::Clock::System.today(ZONE);
    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "date": today.to_string() }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    let one = &shown(&screen)["person"];
    assert_eq!(one["delegationDate"], today.to_string());
    assert_eq!(
        piece(&screen, "delegation_date")["code"],
        "identity.text.delegation_until_date"
    );
    assert!(!piece(&screen, "delegation_time").is_null());
    assert!(one.get("delegationWhen").is_none());
    assert!(one.get("delegationOpen").is_none());

    let typed = an_afternoon_to_come();
    let moment = xlarge_platform::clock::instant(&typed, ZONE).expect("a moment");
    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "until": typed }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    assert_eq!(
        shown(&screen)["person"]["delegationWhen"],
        xlarge_platform::clock::stamp(moment, ZONE)
    );
    assert_eq!(
        piece(&screen, "delegation_time")["code"],
        "identity.text.delegation_until_time"
    );

    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    assert_eq!(shown(&screen)["person"]["delegationOpen"], true);
    assert_eq!(
        piece(&screen, "delegation_open")["code"],
        "identity.text.delegation_no_end"
    );
}

/// The people list says the same, and carries none of the controls.
#[tokio::test]
async fn the_people_list_shows_a_delegation_and_until_when() {
    let server = ready().await;
    let owner = server.owner().await;
    let _manager = server.joins(Role::Manager).await;
    let id = account(&server, &owner, "manager@example.com").await;
    let list = call(
        &server,
        &owner,
        "screen:identity.people",
        serde_json::json!({}),
    )
    .await;
    let column = piece(&list, "table")["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|column| column["field"] == "delegationKind")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(column["label"], "identity.field.delegation");
    assert_eq!(column["enumPrefix"], "");
    assert_eq!(column["paramsField"], "delegationParams");
    assert!(piece(&list, "until_date").is_null());
    assert!(piece(&list, "recall").is_null());

    let row = |screen: &serde_json::Value| {
        shown(screen)["people"]
            .as_array()
            .expect("people")
            .iter()
            .find(|row| row["email"] == "manager@example.com")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    assert!(row(&list).get("delegationKind").is_none(), "{}", row(&list));

    let today = xlarge_platform::clock::Clock::System.today(ZONE);
    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "date": today.to_string() }),
    )
    .await;
    let list = call(
        &server,
        &owner,
        "screen:identity.people",
        serde_json::json!({}),
    )
    .await;
    let manager = row(&list);
    assert_eq!(
        manager["delegationKind"],
        "identity.text.delegation_until_date"
    );
    assert_eq!(manager["delegationParams"]["date"], today.to_string());

    let typed = an_afternoon_to_come();
    let moment = xlarge_platform::clock::instant(&typed, ZONE).expect("a moment");
    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id, "until": typed }),
    )
    .await;
    let list = call(
        &server,
        &owner,
        "screen:identity.people",
        serde_json::json!({}),
    )
    .await;
    let manager = row(&list);
    assert_eq!(
        manager["delegationKind"],
        "identity.text.delegation_until_time"
    );
    assert_eq!(
        manager["delegationParams"]["when"],
        xlarge_platform::clock::stamp(moment, ZONE)
    );

    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id }),
    )
    .await;
    let list = call(
        &server,
        &owner,
        "screen:identity.people",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(
        row(&list)["delegationKind"],
        "identity.text.delegation_no_end"
    );
    let owner_row = shown(&list)["people"]
        .as_array()
        .expect("people")
        .iter()
        .find(|row| row["email"] == "owner@example.com")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert!(owner_row.get("delegationKind").is_none(), "{owner_row}");
}

/// Adding or taking one exact permission is a small list on the same screen.
#[tokio::test]
async fn the_owner_adds_and_removes_one_permission_on_the_persons_screen() {
    let server = ready().await;
    let owner = server.owner().await;
    let _manager = server.joins(Role::Manager).await;
    let id = account(&server, &owner, "manager@example.com").await;
    let screen = person(&server, &owner, &id).await;
    assert_eq!(shown(&screen)["person"]["mayAdd"], true);
    assert_eq!(shown(&screen)["person"]["hasAdded"], false);
    assert_eq!(
        piece(&screen, "added_card")["title"],
        "identity.title.added"
    );
    let options = shown(&screen)["person"]["grantable"].as_array().unwrap();
    assert!(options.iter().any(|p| p == "employees.link"));
    assert!(
        !options
            .iter()
            .any(|p| p == "identity.admin" || p == "identity.write")
    );
    assert_eq!(piece(&screen, "add_permission")["input"], "choice");
    assert_eq!(piece(&screen, "add")["submit"], "identity.give");
    assert_eq!(
        piece(&screen, "added")["rows"],
        serde_json::json!({ "@path": "/person/addedRows" })
    );
    assert_eq!(
        piece(&screen, "remove")["when"],
        serde_json::json!({ "@path": "/person/hasAdded" })
    );

    call(
        &server,
        &owner,
        "identity.give",
        serde_json::json!({ "id": id, "permission": "employees.link" }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    let one = &shown(&screen)["person"];
    assert_eq!(one["hasAdded"], true);
    assert_eq!(one["added"], serde_json::json!(["employees.link"]));
    assert_eq!(
        one["addedRows"],
        serde_json::json!([{ "permission": "employees.link" }])
    );
    assert_eq!(piece(&screen, "remove")["submit"], "identity.take");

    call(
        &server,
        &owner,
        "identity.take",
        serde_json::json!({ "id": id, "permission": "employees.link" }),
    )
    .await;
    let screen = person(&server, &owner, &id).await;
    let one = &shown(&screen)["person"];
    assert_eq!(one["hasAdded"], false, "{one}");
    assert_eq!(one["addedRows"], serde_json::json!([]));
    assert!(
        one.get("added").is_none() || one["added"].is_null(),
        "{one}"
    );
}

/// The screen's words are the Turkish, English and German lines in Screens.
#[test]
fn the_delegation_screen_speaks_turkish_english_and_german() {
    // turkish-on-purpose: the sentences spec 149 names for this screen, in Turkish, English and German
    let lines = [
        (
            "identity.action.delegate",
            "Vekâlet ver",
            "Give a delegation",
            "Vollmacht erteilen",
        ),
        (
            "identity.choice.until_date",
            "Tarihe kadar",
            "Until a date",
            "Bis zu einem Datum",
        ),
        (
            "identity.choice.until_time",
            "Saate kadar",
            "Until a time",
            "Bis zu einer Uhrzeit",
        ),
        ("identity.choice.no_end", "Sonu yok", "No end", "Ohne Ende"),
        (
            "identity.action.recall",
            "Vekâleti geri al",
            "Take the delegation back",
            "Vollmacht zurücknehmen",
        ),
        (
            "identity.text.delegation_until_date",
            "Vekâlet var, {date} gününün sonuna kadar",
            "A delegation holds until the end of {date}",
            "Vollmacht bis zum Ende des {date}",
        ),
        (
            "identity.text.delegation_until_time",
            "Vekâlet var, {when}",
            "A delegation holds until {when}",
            "Vollmacht bis {when}",
        ),
        (
            "identity.text.delegation_no_end",
            "Vekâlet var, sonu yok",
            "A delegation holds, with no end",
            "Vollmacht, ohne Ende",
        ),
        (
            "identity.title.added",
            "Eklenen yetkiler",
            "Added permissions",
            "Hinzugefügte Berechtigungen",
        ),
        ("identity.action.add", "Ekle", "Add", "Hinzufügen"),
        ("identity.action.remove", "Kaldır", "Remove", "Entfernen"),
    ];
    for (code, tr, en, de) in lines {
        assert_eq!(xlarge_platform::i18n::say("tr", code, &[]), tr, "{code}");
        assert_eq!(xlarge_platform::i18n::say("en", code, &[]), en, "{code}");
        assert_eq!(xlarge_platform::i18n::say("de", code, &[]), de, "{code}");
    }
}

/// Nobody but an owner sees the delegation and the grant controls. A manager,
/// one who holds a delegation, an operator and a member of staff do not.
#[tokio::test]
async fn only_an_owner_sees_the_delegation_and_the_grant_controls() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let operator = server.joins(Role::Operator).await;
    let staff = server.joins(Role::Staff).await;
    let id = account(&server, &owner, "manager@example.com").await;

    let screen = person(&server, &owner, &id).await;
    controls_are(&screen, true);
    assert_eq!(shown(&screen)["person"]["mayGrant"], true);
    assert_eq!(shown(&screen)["person"]["mayAdd"], true);
    assert_eq!(shown(&screen)["person"]["mayRecall"], false);

    for (who, token) in [("manager", &manager), ("operator", &operator)] {
        let screen = person(&server, token, &id).await;
        controls_are(&screen, false);
        let one = &shown(&screen)["person"];
        assert_eq!(one["mayGrant"], false, "{who}: {one}");
        assert_eq!(one["mayRecall"], false, "{who}");
        assert_eq!(one["mayAdd"], false, "{who}");
    }
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "screen:identity.person",
                "context": { "id": id }
            }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 403, "{body}");

    call(
        &server,
        &owner,
        "identity.delegate",
        serde_json::json!({ "id": id }),
    )
    .await;
    let screen = person(&server, &manager, &id).await;
    controls_are(&screen, false);
    let one = &shown(&screen)["person"];
    assert_eq!(one["mayGrant"], false, "{one}");
    assert_eq!(one["mayAdd"], false, "{one}");
    assert_eq!(one["mayRecall"], false, "{one}");
    assert_eq!(one["delegationOpen"], true, "the line is not a control");
    assert!(!piece(&screen, "delegation_open").is_null());

    let screen = person(&server, &owner, &id).await;
    controls_are(&screen, true);
    assert_eq!(shown(&screen)["person"]["mayRecall"], true);
}
