#![cfg(test)]

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{Value, json};
use xlarge_harbor::fleet::{self, FleetFile};
use xlarge_harbor::{Transport, writes};

use super::super::schema::FLEET_NAMES;
use super::super::{FleetDesk, fleet_tools};
use super::{ask, call, server, temp_folder, text_of};

/// Two servers and the fakes that answer for them. `lab` is the canary.
struct Pair {
    lab: Arc<xlarge_harbor::Fake>,
    live: Arc<xlarge_harbor::Fake>,
    desk: FleetDesk,
}

fn pair_with(live: Arc<xlarge_harbor::Fake>) -> Pair {
    let mut lab_server = fleet::Server::new("lab", "lab");
    lab_server.canary = true;
    lab_server.group = Some("test".into());
    let mut live_server = fleet::Server::new("live", "live");
    live_server.group = Some("live".into());
    let lab = Arc::new(xlarge_harbor::Fake::golden().expect("golden"));
    let transports: Vec<Arc<dyn Transport + Send + Sync>> = vec![
        Arc::clone(&lab) as Arc<dyn Transport + Send + Sync>,
        Arc::clone(&live) as Arc<dyn Transport + Send + Sync>,
    ];
    let desk = FleetDesk {
        file: FleetFile {
            thresholds: fleet::Thresholds::default(),
            servers: vec![lab_server, live_server],
        },
        transports,
        now: SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
    };
    Pair { lab, live, desk }
}

fn pair() -> Pair {
    let live = Arc::new(xlarge_harbor::Fake::golden().expect("golden"));
    pair_with(live)
}

fn overview_of(desk: &FleetDesk) -> fleet::Overview {
    fleet::read_fleet(
        &desk.file.servers,
        &desk.transports,
        desk.file.thresholds,
        desk.now,
        fleet::ReadBudget::default(),
    )
}

/// Spec 172: `fleet_status` and `xlarge fleet status --json` say the same.
/// `fleet check --json` prints that same overview.
#[test]
fn fleet_status_and_fleet_status_json_say_the_same() {
    let cases = [
        pair(),
        pair_with(Arc::new(xlarge_harbor::Fake::replaying(
            std::collections::BTreeMap::new(),
        ))),
    ];
    for (n, case) in cases.into_iter().enumerate() {
        let cli =
            crate::cli::fleet_status_json(&overview_of(&case.desk)).expect("the overview is JSON");
        let mut server =
            server(false, &temp_folder(&format!("fleet-status-{n}"))).with_fleet(case.desk);
        let answer = ask(&mut server, call("fleet_status", json!({})));
        assert_eq!(answer["result"]["isError"], false, "case {n}");
        assert_eq!(text_of(&answer), cli, "case {n}: the two faces diverged");
        let check = ask(&mut server, call("fleet_check", json!({})));
        assert_eq!(text_of(&check), cli, "case {n}: fleet_check diverged");
        assert!(text_of(&answer).contains("\"lab\""), "case {n}");
        assert!(text_of(&answer).contains("\"live\""), "case {n}");
    }
}

#[test]
fn the_fleet_tools_are_the_ones_the_spec_names() {
    let listed = fleet_tools();
    let names: Vec<&str> = listed
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, FLEET_NAMES);
    for tool in fleet_tools() {
        assert!(
            tool["inputSchema"]["properties"].get("confirm").is_none(),
            "{} has no confirm: the answer is the plan",
            tool["name"]
        );
        let writes = tool["annotations"]["destructiveHint"]
            .as_bool()
            .expect("a hint");
        assert_eq!(tool["annotations"]["readOnlyHint"], !writes);
    }
}

/// A write tool without the flag is a refusal, and nothing is asked of a
/// server. `confirm` does not override the missing flag.
#[test]
fn a_fleet_write_without_the_flag_is_a_refusal() {
    let case = pair();
    let mut server = server(false, &temp_folder("fleet-refuse")).with_fleet(case.desk);
    let calls = [
        (
            "fleet_backup",
            json!({ "confirm": true, "servers": ["lab"] }),
        ),
        (
            "fleet_update",
            json!({ "confirm": true, "manifest": "release.json" }),
        ),
        (
            "server_restore",
            json!({ "confirm": true, "server": "lab", "id": "20260601T120000Z" }),
        ),
    ];
    for (name, arguments) in calls {
        let answer = ask(&mut server, call(name, arguments));
        assert_eq!(answer["result"]["isError"], true, "{name}");
        let text = text_of(&answer);
        assert!(text.contains("refused"), "{name}: {text}");
        assert!(text.contains("--allow-writes"), "{name}: {text}");
        assert!(!text.contains("\"order\""), "{name} must not be a plan");
    }
    assert!(case.lab.calls().is_empty(), "a refusal sends nothing");
    assert!(case.live.calls().is_empty(), "a refusal sends nothing");
}

/// With the flag the answer is the plan the command line prints, and the
/// write is not run.
#[test]
fn a_fleet_write_with_the_flag_is_the_plan() {
    let case = pair();
    let backup = writes::backup_plan(
        &writes::choose(&case.desk.file.servers, &case.desk.transports, None, &[])
            .expect("both servers"),
    );
    let update = writes::update_plan(
        &writes::choose(&case.desk.file.servers, &case.desk.transports, None, &[])
            .expect("both servers"),
        "release.json",
        writes::parse_pause("5m").expect("5m"),
    )
    .expect("the update plan");
    let restore = writes::restore_plan(
        &writes::choose(
            &case.desk.file.servers,
            &case.desk.transports,
            None,
            &["lab".to_string()],
        )
        .expect("lab"),
        "20260601T120000Z",
    )
    .expect("the restore plan");
    let grouped = writes::update_plan(
        &writes::choose(
            &case.desk.file.servers,
            &case.desk.transports,
            Some("test"),
            &[],
        )
        .expect("the test group"),
        "release.json",
        writes::parse_pause("5m").expect("5m"),
    )
    .expect("the grouped plan");
    let mut server = server(true, &temp_folder("fleet-plan")).with_fleet(case.desk);

    let answer = ask(&mut server, call("fleet_backup", json!({})));
    assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
    assert_eq!(
        text_of(&answer),
        crate::cli::fleet_plan_json(&backup).expect("plan JSON")
    );

    let answer = ask(
        &mut server,
        call("fleet_update", json!({ "manifest": "release.json" })),
    );
    assert_eq!(
        text_of(&answer),
        crate::cli::fleet_plan_json(&update).expect("plan JSON")
    );
    assert!(text_of(&answer).contains("\"lab\""));
    assert!(text_of(&answer).contains("\"live\""));
    assert!(text_of(&answer).contains("5m"));

    let answer = ask(
        &mut server,
        call(
            "server_restore",
            json!({ "server": "lab", "id": "20260601T120000Z" }),
        ),
    );
    assert_eq!(
        text_of(&answer),
        crate::cli::fleet_plan_json(&restore).expect("plan JSON")
    );

    let answer = ask(
        &mut server,
        call(
            "fleet_update",
            json!({ "manifest": "release.json", "group": "test" }),
        ),
    );
    assert_eq!(
        text_of(&answer),
        crate::cli::fleet_plan_json(&grouped).expect("plan JSON")
    );

    assert!(case.lab.calls().is_empty(), "a plan sends nothing");
    assert!(case.live.calls().is_empty(), "a plan sends nothing");
}

/// `;`, a space or `$(` never reaches a transport.
#[test]
fn an_unsafe_fleet_argument_never_reaches_the_transport() {
    let case = pair();
    let mut server = server(true, &temp_folder("fleet-unsafe")).with_fleet(case.desk);
    let calls = [
        ("server_logs", json!({ "server": "lab", "service": ";" })),
        ("server_logs", json!({ "server": "lab", "service": "a b" })),
        ("fleet_backup", json!({ "servers": ["a$(b)"] })),
        ("fleet_update", json!({ "manifest": "$(" })),
        ("server_restore", json!({ "server": "lab", "id": "a;b" })),
        (
            "server_logs",
            json!({ "server": "a b", "service": "server" }),
        ),
    ];
    for (name, arguments) in calls {
        let answer = ask(&mut server, call(name, arguments));
        assert_eq!(answer["result"]["isError"], true, "{name}");
        assert!(
            text_of(&answer).contains("not safe"),
            "{name}: {}",
            text_of(&answer)
        );
    }
    assert!(case.lab.calls().is_empty(), "{:?}", case.lab.calls());
    assert!(case.live.calls().is_empty(), "{:?}", case.live.calls());
}

#[test]
fn server_logs_and_backup_list_read_that_server() {
    let case = pair();
    let mut server = server(false, &temp_folder("fleet-read")).with_fleet(case.desk);
    let answer = ask(
        &mut server,
        call(
            "server_logs",
            json!({ "server": "lab", "service": "server", "lines": 40 }),
        ),
    );
    assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
    let logs: Value = serde_json::from_str(text_of(&answer)).expect("logs are JSON");
    assert_eq!(logs["service"], "server");
    assert!(
        logs["logs"]
            .as_str()
            .expect("text")
            .contains("the server is ready")
    );
    assert_eq!(
        case.lab.calls(),
        vec![
            ("status".to_string(), vec![]),
            (
                "logs".to_string(),
                vec![
                    "server".to_string(),
                    "--lines".to_string(),
                    "40".to_string()
                ]
            ),
        ]
    );
    assert!(
        case.live.calls().is_empty(),
        "the other server is not asked"
    );

    let answer = ask(
        &mut server,
        call("server_backup_list", json!({ "server": "live" })),
    );
    assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
    let backups: Value = serde_json::from_str(text_of(&answer)).expect("a list is JSON");
    assert!(backups["entries"].is_array());
    assert_eq!(case.live.calls()[0].0, "status");
    assert_eq!(case.live.calls()[1].0, "backup_list");
}

/// A server whose Harbor is another month is not asked for logs or a
/// backup list. Only status (and update) may run there.
#[test]
fn a_skewed_server_is_not_asked_for_logs_or_backups() {
    let mut answers = std::collections::BTreeMap::new();
    answers.insert(
        "status".to_string(),
        json!({ "harbor": "2026.10.0", "services": [] }),
    );
    answers.insert(
        "logs".to_string(),
        json!({ "service": "server", "logs": "no", "harbor": "2026.10.0" }),
    );
    answers.insert(
        "backup_list".to_string(),
        json!({ "entries": [], "harbor": "2026.10.0" }),
    );
    let skewed = Arc::new(xlarge_harbor::Fake::replaying(answers));
    let mut only = fleet::Server::new("old", "old");
    only.canary = false;
    let transport = Arc::clone(&skewed) as Arc<dyn Transport + Send + Sync>;
    let desk = FleetDesk {
        file: FleetFile {
            thresholds: fleet::Thresholds::default(),
            servers: vec![only],
        },
        transports: vec![transport],
        now: SystemTime::UNIX_EPOCH,
    };
    let mut server = server(false, &temp_folder("fleet-skew")).with_fleet(desk);
    for (name, arguments) in [
        (
            "server_logs",
            json!({ "server": "old", "service": "server" }),
        ),
        ("server_backup_list", json!({ "server": "old" })),
    ] {
        let answer = ask(&mut server, call(name, arguments));
        assert_eq!(answer["result"]["isError"], true, "{name}");
        assert_eq!(text_of(&answer), fleet::UPDATE_HARBOR);
    }
    let actions: Vec<String> = skewed
        .calls()
        .into_iter()
        .map(|(action, _)| action)
        .collect();
    assert_eq!(actions, vec!["status".to_string(), "status".to_string()]);
}
