#![cfg(test)]

mod fleet;

use std::path::Path;

use super::schema::FLEET_NAMES;
use super::*;
use xlarge_harbor::backup;
use xlarge_harbor::docker::ContainerHealth;
use xlarge_harbor::fake::{FakeDocker, FakeSystem};
use xlarge_harbor::status;

fn server(allow_writes: bool, folder: &Path) -> Server {
    Server::new(
        Box::new(FakeSystem::default()),
        Box::new(FakeDocker::default()),
        folder.join("install"),
        allow_writes,
    )
}

/// A folder no other test uses, emptied first.
fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "harbor-mcp-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp folder");
    folder
}

fn call(name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
}

fn ask(server: &mut Server, request: Value) -> Value {
    server.handle(&request).expect("a request is answered")
}

fn text_of(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"]
        .as_str()
        .expect("a tool answers with text")
}

/// The test the spec asks for: an action in the core with no command, or
/// with no MCP tool, is red here rather than a gap a reader of three files
/// would find.
/// The install tool reads its manifest as update does. A forged or
/// missing signature, or a build without a key, is refused at the plan
/// and again at `apply`; `unsigned_manifest` is the one way past it, and
/// the plan's first step says what it skips.
#[test]
fn install_plans_only_a_manifest_whose_signature_is_accepted() {
    use xlarge_harbor::fake::{SIGNED_MANIFEST, release_keys, write_signed_manifest};
    let folder = temp_folder("install-signature");
    let path = folder.join("release.json");
    let signature = folder.join("release.json.sig");
    let mut server = server(true, &folder);
    server.set_release_keys(release_keys());

    write_signed_manifest(&path).expect("signed");
    let good = ask(&mut server, call("install", json!({ "manifest": path })));
    assert_eq!(good["result"]["isError"], false, "{}", text_of(&good));
    let plan: Value = serde_json::from_str(text_of(&good)).expect("a plan");
    assert_eq!(plan["action"], "install");
    let id = plan["id"].as_str().expect("an id").to_string();

    std::fs::write(&path, SIGNED_MANIFEST.replace("0.1.0", "0.1.1")).expect("forged");
    let forged = ask(&mut server, call("install", json!({ "manifest": path })));
    assert_eq!(forged["result"]["isError"], true, "{}", text_of(&forged));
    assert!(
        text_of(&forged).contains("signature"),
        "{}",
        text_of(&forged)
    );
    let applied = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "approval": "yes" })),
    );
    assert_eq!(applied["result"]["isError"], true, "{}", text_of(&applied));
    assert!(
        !folder.join("install").join("compose.yml").exists(),
        "a manifest forged after the plan is refused at apply"
    );

    std::fs::write(&path, SIGNED_MANIFEST).expect("manifest");
    std::fs::remove_file(&signature).expect("no signature");
    let missing = ask(&mut server, call("install", json!({ "manifest": path })));
    assert_eq!(missing["result"]["isError"], true, "{}", text_of(&missing));
    assert!(
        text_of(&missing).contains("signature"),
        "{}",
        text_of(&missing)
    );

    write_signed_manifest(&path).expect("signed");
    let mut built_in = self::server(true, &folder);
    if ReleaseKeys::built_in().is_empty() {
        let keyless = ask(&mut built_in, call("install", json!({ "manifest": path })));
        assert_eq!(keyless["result"]["isError"], true, "{}", text_of(&keyless));
        assert!(
            text_of(&keyless).contains("--unsigned-manifest"),
            "{}",
            text_of(&keyless)
        );
    }

    std::fs::remove_file(&signature).expect("no signature");
    let unsigned = ask(
        &mut built_in,
        call(
            "install",
            json!({ "manifest": path, "unsigned_manifest": true }),
        ),
    );
    assert_eq!(
        unsigned["result"]["isError"],
        false,
        "{}",
        text_of(&unsigned)
    );
    let plan: Value = serde_json::from_str(text_of(&unsigned)).expect("a plan");
    let first = plan["steps"][0].as_str().expect("a step");
    assert!(first.contains("was not checked"), "{first}");
    assert!(
        !folder.join("install").join("compose.yml").exists(),
        "a plan writes nothing"
    );
}

#[test]
fn every_action_in_the_core_has_a_tool() {
    let tools = tools();
    assert_eq!(
        tools.len(),
        ACTIONS.len(),
        "a tool is missing for one of the core's actions"
    );
    for action in ACTIONS {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == action.name)
            .unwrap_or_else(|| panic!("{} has no MCP tool", action.name));
        assert!(
            tool["inputSchema"]["properties"].get("confirm").is_none(),
            "{}: a write returns a plan; apply is the approval",
            action.name
        );
        let has_token = tool["inputSchema"]["properties"].get("token").is_some();
        assert_eq!(
            has_token, action.writes,
            "{}: a token belongs on a write tool and nowhere else",
            action.name
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], !action.writes);
    }
}

#[test]
fn initialize_names_the_protocol_and_this_server() {
    let mut server = server(false, &temp_folder("init"));
    let answer = ask(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    assert_eq!(answer["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(answer["result"]["serverInfo"]["name"], "xlarge");
    assert_eq!(
        answer["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
}

#[test]
fn a_notification_gets_no_answer() {
    let mut server = server(false, &temp_folder("notification"));
    assert!(
        server
            .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_none()
    );
    assert!(
        server
            .handle_line("not a request at all")
            .is_some_and(|answer| answer["error"]["code"] == -32700)
    );
}

#[test]
fn a_method_nobody_has_is_an_error() {
    let mut server = server(false, &temp_folder("method"));
    let answer = ask(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" }),
    );
    assert_eq!(answer["error"]["code"], -32601);
    assert_eq!(answer["id"], 2);
}

#[test]
fn a_tool_nobody_has_is_a_protocol_error() {
    let mut server = server(false, &temp_folder("tool"));
    let answer = ask(&mut server, call("nonesuch", json!({})));
    assert_eq!(answer["error"]["code"], -32602);
}

/// Spec 147: `xlarge status --json` and the MCP `status` tool say the same.
/// Both print [`crate::cli::status_json`] of the one report the core reads.
#[test]
fn status_json_and_the_mcp_tool_say_the_same() {
    let cases = [
        FakeDocker::default(),
        FakeDocker {
            containers: Ok(vec![ContainerHealth {
                service: "server".into(),
                state: "exited".into(),
                health: None,
                image: "server@sha256:bb".into(),
            }]),
            ..FakeDocker::default()
        },
        FakeDocker {
            containers: Err("no such file: compose.yml".into()),
            ..FakeDocker::default()
        },
    ];
    for (n, docker) in cases.into_iter().enumerate() {
        let install = PathBuf::from("/opt/yerly-xl");
        let system = FakeSystem::default();
        let cli = crate::cli::status_json(&status::run(&docker, &system, &install))
            .expect("status is JSON");
        let mut server = Server::new(Box::new(system), Box::new(docker), install, false);
        let answer = ask(&mut server, call("status", json!({})));
        assert_eq!(answer["result"]["isError"], false, "case {n}");
        assert_eq!(text_of(&answer), cli, "case {n}: the two faces diverged");
    }
}

#[test]
fn a_reading_is_open_and_answers_with_the_report() {
    let mut server = server(false, &temp_folder("reading"));
    let answer = ask(&mut server, call("status", json!({})));
    assert_eq!(answer["result"]["isError"], false);
    let status: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("status is JSON");
    assert_eq!(status["services"].as_array().expect("services").len(), 3);

    let answer = ask(&mut server, call("check", json!({})));
    let check: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("check is JSON");
    assert_eq!(check["checks"].as_array().expect("checks").len(), 7);

    let answer = ask(&mut server, call("backup_list", json!({})));
    assert_eq!(answer["result"]["isError"], false);
}

#[test]
fn a_write_returns_a_plan_and_changes_nothing() {
    for allow_writes in [false, true] {
        let folder = temp_folder(&format!("plan-{allow_writes}"));
        let mut server = server(allow_writes, &folder);
        let answer = ask(
            &mut server,
            call("backup", json!({ "backup_dir": folder.join("backups") })),
        );
        assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
        let plan: serde_json::Value =
            serde_json::from_str(text_of(&answer)).expect("a plan is JSON");
        for field in [
            "id",
            "steps",
            "changes",
            "undo",
            "risk",
            "fingerprint",
            "expires",
        ] {
            assert!(plan.get(field).is_some(), "{field}");
        }
        assert_eq!(plan["action"], "backup");
        assert!(!folder.join("backups").exists(), "a plan takes no backup");
    }
}

/// `import` counts and returns a plan. The receipt appears only when
/// `apply` is approved. Without `--allow-writes`, even `yes` writes nothing.
#[test]
fn an_import_returns_a_plan_and_apply_is_the_commit() {
    let folder = temp_folder("import");
    let export = folder.join("export");
    std::fs::create_dir_all(&export).expect("export");
    std::fs::write(export.join("partners.csv"), b"a").expect("csv");
    std::fs::write(export.join("products.csv"), b"b").expect("csv");
    std::fs::write(export.join("invoices.csv"), b"c").expect("csv");

    let mut quiet = server(false, &folder);
    let answer = ask(&mut quiet, call("import", json!({ "folder": export })));
    assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a plan");
    assert_eq!(plan["action"], "import");
    let id = plan["id"].as_str().expect("an id").to_string();
    let refused = ask(
        &mut quiet,
        call("apply", json!({ "plan_id": id, "approval": "yes" })),
    );
    assert_eq!(refused["result"]["isError"], true);
    assert!(
        !export.join(".harbor-import").exists(),
        "without the flag, apply writes nothing"
    );

    let mut server = server(true, &folder);
    let answer = ask(&mut server, call("import", json!({ "folder": export })));
    assert_eq!(answer["result"]["isError"], false, "{}", text_of(&answer));
    assert!(
        !export.join(".harbor-import").exists(),
        "a plan writes nothing"
    );
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a plan");
    let id = plan["id"].as_str().expect("an id").to_string();
    let waiting = ask(&mut server, call("apply", json!({ "plan_id": id })));
    assert_eq!(waiting["result"]["isError"], true);
    assert!(
        !export.join(".harbor-import").exists(),
        "no approval writes nothing"
    );
    let applied = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "approval": "yes" })),
    );
    assert_eq!(applied["result"]["isError"], false, "{}", text_of(&applied));
    assert!(export.join(".harbor-import").is_file());
    assert_eq!(
        std::fs::read(export.join("partners.csv")).expect("csv"),
        b"a"
    );
    let names: Vec<String> = tools()
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name").to_string())
        .collect();
    assert!(!names.iter().any(|name| name == "import"));
}

/// `apply` without an approval is refused. With `yes`, the same core
/// function the command line calls runs, against the fake machine.
#[test]
fn apply_without_an_approval_is_refused_and_yes_runs() {
    let folder = temp_folder("apply");
    let backups = folder.join("backups");
    let mut server = server(true, &folder);
    let answer = ask(
        &mut server,
        call("backup", json!({ "backup_dir": backups })),
    );
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a plan is JSON");
    let id = plan["id"].as_str().expect("an id").to_string();

    let refused = ask(&mut server, call("apply", json!({ "plan_id": id })));
    assert_eq!(refused["result"]["isError"], true);
    assert!(
        text_of(&refused).contains("approval"),
        "{}",
        text_of(&refused)
    );
    assert!(!backups.exists(), "no approval takes no backup");

    server.replace_docker(Box::new(FakeDocker {
        containers: Ok(vec![ContainerHealth {
            service: "server".into(),
            state: "exited".into(),
            health: None,
            image: "server@sha256:bb".into(),
        }]),
        ..FakeDocker::default()
    }));
    let stale = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "approval": "yes" })),
    );
    assert_eq!(stale["result"]["isError"], true, "{}", text_of(&stale));
    assert!(text_of(&stale).contains("Status"), "{}", text_of(&stale));
    assert!(!backups.exists(), "a stale plan takes no backup");

    let answer = ask(
        &mut server,
        call("backup", json!({ "backup_dir": backups })),
    );
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a fresh plan");
    let id = plan["id"].as_str().expect("an id");
    let ran = ask(
        &mut server,
        call(
            "apply",
            json!({ "plan_id": id, "approval": "yes", "who": "ada" }),
        ),
    );
    assert_eq!(ran["result"]["isError"], false, "{}", text_of(&ran));
    let taken: serde_json::Value = serde_json::from_str(text_of(&ran)).expect("a backup is JSON");
    let backup_id = taken["id"].as_str().expect("an id");
    assert!(
        backups.join(backup_id).is_dir(),
        "the backup is in the folder"
    );
    let listed = backup::list(&backups).expect("list");
    assert_eq!(listed.entries.len(), 1);
    let history =
        approval::read_history(&approval::history_path(&folder.join("install"))).expect("history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].who, "ada");
    assert_eq!(history[0].plan_id, id);
    assert_eq!(history[0].result, "ok");
}

#[test]
fn apply_with_the_persons_token_runs_and_another_token_does_not() {
    let folder = temp_folder("token");
    let backups = folder.join("backups");
    let mut server = server(true, &folder);
    let answer = ask(
        &mut server,
        call(
            "backup",
            json!({ "backup_dir": backups, "token": "office-7" }),
        ),
    );
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a plan");
    let id = plan["id"].as_str().expect("an id").to_string();
    let wrong = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "token": "nope" })),
    );
    assert_eq!(wrong["result"]["isError"], true);
    assert!(!backups.exists());
    let ran = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "token": "office-7" })),
    );
    assert_eq!(ran["result"]["isError"], false, "{}", text_of(&ran));
    assert!(backups.exists(), "the token applied the backup");
}

#[test]
fn apply_without_the_flag_is_refused() {
    let folder = temp_folder("flag");
    let mut server = server(false, &folder);
    let answer = ask(
        &mut server,
        call("backup", json!({ "backup_dir": folder.join("backups") })),
    );
    let plan: serde_json::Value = serde_json::from_str(text_of(&answer)).expect("a plan");
    let id = plan["id"].as_str().expect("an id");
    let refused = ask(
        &mut server,
        call("apply", json!({ "plan_id": id, "approval": "yes" })),
    );
    assert_eq!(refused["result"]["isError"], true);
    assert!(
        text_of(&refused).contains("--allow-writes"),
        "{}",
        text_of(&refused)
    );
    assert!(!folder.join("backups").exists());
}

#[test]
fn a_tool_that_fails_says_so_in_its_result() {
    let folder = temp_folder("failing");
    let mut server = server(true, &folder);
    let answer = ask(
        &mut server,
        call(
            "restore",
            json!({
                "id": "20260601T120000Z",
                "confirm": true,
                "backup_dir": folder.join("backups"),
            }),
        ),
    );
    assert_eq!(answer["result"]["isError"], true);
    assert!(text_of(&answer).contains("20260601T120000Z"));
}

#[test]
fn the_line_loop_answers_each_request_and_stays_quiet_for_a_notification() {
    let folder = temp_folder("loop");
    let mut server = server(false, &folder);
    let input = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }).to_string(),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string(),
        String::new(),
    ]
    .join("\n");
    let mut output: Vec<u8> = Vec::new();
    server
        .run(std::io::Cursor::new(input), &mut output)
        .expect("the loop runs");
    let answers: Vec<Value> = String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    assert_eq!(answers.len(), 2, "the notification has no answer");
    assert_eq!(answers[0]["id"], 1);
    let listed = answers[1]["result"]["tools"].as_array().expect("tools");
    assert_eq!(listed.len(), ACTIONS.len() + FLEET_NAMES.len() + 2);
    let names: Vec<&str> = listed
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    assert!(names.contains(&"apply"));
    assert!(names.contains(&"import"));
    for action in ACTIONS {
        assert!(names.contains(&action.name), "{}", action.name);
    }
    for name in FLEET_NAMES {
        assert!(names.contains(name), "{name}");
    }
}

/// The core's tools stay exactly the core's actions. Each write tool's
/// `confirm` is a boolean. The fleet tools are listed beside them.
#[test]
fn the_tool_list_is_the_core_list() {
    let names: Vec<String> = tools()
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name").to_string())
        .collect();
    let core: Vec<&str> = ACTIONS.iter().map(|action| action.name).collect();
    assert_eq!(names, core);
    for tool in tools() {
        let confirm = &tool["inputSchema"]["properties"]["confirm"];
        if confirm.is_null() {
            continue;
        }
        assert_eq!(confirm["type"], "boolean", "{}", tool["name"]);
    }
}
