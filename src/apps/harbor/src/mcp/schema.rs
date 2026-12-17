//! Tool lists and JSON input schemas for the MCP face.

use serde_json::{Map, Value, json};
use xlarge_harbor::actions::ACTIONS;

/// Fleet tools, in the order a person meets them. The core's actions stay
/// [`tools`]; these are ways into the fleet file, the way `xlarge fleet` is.
pub(super) const FLEET_NAMES: &[&str] = &[
    "fleet_status",
    "fleet_check",
    "server_logs",
    "server_backup_list",
    "fleet_backup",
    "fleet_update",
    "server_restore",
];

/// Every tool the core has, with the same name as its action.
pub fn tools() -> Vec<Value> {
    ACTIONS
        .iter()
        .filter_map(|action| tool(action.name, action.writes))
        .collect()
}

/// The fleet tools (spec 172). A write tool has no `confirm`: the answer is
/// the plan, and the write runs from the command line on a yes.
pub fn fleet_tools() -> Vec<Value> {
    FLEET_NAMES
        .iter()
        .filter_map(|name| fleet_tool(name))
        .collect()
}

pub(super) fn is_fleet(name: &str) -> bool {
    FLEET_NAMES.contains(&name)
}

fn fleet_tool(name: &str) -> Option<Value> {
    let writes = matches!(name, "fleet_backup" | "fleet_update" | "server_restore");
    let (description, properties, required) = describe_fleet(name)?;
    Some(json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": !writes,
            "destructiveHint": writes,
        },
    }))
}

/// A fleet tool's words and arguments. `None` is a name nobody wrote a tool for.
fn describe_fleet(name: &str) -> Option<(String, Map<String, Value>, Vec<&'static str>)> {
    let mut properties = Map::new();
    let mut required: Vec<&'static str> = Vec::new();
    let description = match name {
        "fleet_status" => {
            "Read every server in the fleet file: version, health, disk, backup, certificate and an update that is waiting."
        }
        "fleet_check" => {
            "The same overview as fleet_status. A red row or an unreachable server is in that overview; the command line exits 1 or 2 for those."
        }
        "server_logs" => {
            properties.insert(
                "server".into(),
                json!({ "type": "string", "description": "The server's name in the fleet file." }),
            );
            properties.insert(
                "service".into(),
                json!({ "type": "string", "description": "The service's name in compose.yml." }),
            );
            properties.insert(
                "lines".into(),
                json!({ "type": "integer", "minimum": 1, "description": "How many lines from the end. 200 when nothing is said." }),
            );
            required.push("server");
            required.push("service");
            "One server's log, through that server's Harbor."
        }
        "server_backup_list" => {
            properties.insert(
                "server".into(),
                json!({ "type": "string", "description": "The server's name in the fleet file." }),
            );
            required.push("server");
            "The backups on one server, newest first."
        }
        "fleet_backup" => {
            selection(&mut properties);
            "The plan for backing up the selection at the same time. Needs --allow-writes. Returns the plan and does not run it."
        }
        "fleet_update" => {
            selection(&mut properties);
            properties.insert(
                "manifest".into(),
                json!({ "type": "string", "description": "The release manifest's file name on the server, such as release.json." }),
            );
            properties.insert(
                "pause".into(),
                json!({ "type": "string", "description": "How long to wait after the canary, such as 5m. 5m when nothing is said." }),
            );
            required.push("manifest");
            "The plan for a rolling update: the canary first, then a pause, then the rest. The first failure stops the run. Needs --allow-writes. Returns the plan and does not run it."
        }
        "server_restore" => {
            properties.insert(
                "server".into(),
                json!({ "type": "string", "description": "The one server the backup is put back on." }),
            );
            properties.insert(
                "id".into(),
                json!({ "type": "string", "description": "The backup's name, as backup_list prints it." }),
            );
            required.push("server");
            required.push("id");
            "The plan for putting one backup back on one server. Needs --allow-writes. Returns the plan and does not run it."
        }
        _ => return None,
    };
    Some((description.to_string(), properties, required))
}

/// `group` and `servers`, the selection a fleet write takes.
fn selection(properties: &mut Map<String, Value>) {
    properties.insert(
        "group".into(),
        json!({ "type": "string", "description": "Only the servers in this group." }),
    );
    properties.insert(
        "servers".into(),
        json!({
            "type": "array",
            "items": { "type": "string" },
            "description": "The servers, when the selection is not the whole group or file.",
        }),
    );
}

/// One tool, or `None` when the core's action has no schema here, which the
/// test below turns red.
fn tool(name: &str, writes: bool) -> Option<Value> {
    let (description, mut properties, required) = describe(name)?;
    let description = if writes {
        format!(
            "{description} Returns a plan and changes nothing. apply with the plan id is what changes the machine."
        )
    } else {
        description
    };
    if writes {
        properties.insert(
            "token".into(),
            json!({
                "type": "string",
                "description": "A token the person gave for this one plan. apply must send the same token, or approval \"yes\".",
            }),
        );
    }
    Some(json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": !writes,
            "destructiveHint": writes,
        },
    }))
}

/// A tool's words and arguments. `None` is an action nobody wrote a tool for.
#[allow(clippy::type_complexity)]
fn describe(name: &str) -> Option<(String, Map<String, Value>, Vec<&'static str>)> {
    let mut properties = Map::new();
    let mut required: Vec<&'static str> = Vec::new();
    let description = match name {
        "check" => {
            properties.insert(
                "domain".into(),
                json!({ "type": "string", "description": "Also check this name's DNS." }),
            );
            "Check that this machine can run Yerly XL."
        }
        "status" => "Show every service's health, the disk and the memory.",
        "install" => {
            properties.insert(
                "manifest".into(),
                json!({ "type": "string", "description": "The release manifest: the version and three images by digest. Its signature, <manifest>.sig beside it, is checked as an update checks it." }),
            );
            properties.insert(
                "unsigned_manifest".into(),
                json!({ "type": "boolean", "description": "Install a manifest the person built themselves without checking its signature. Only when the person asks for it by name; the plan says what is skipped." }),
            );
            properties.insert(
                "domain".into(),
                json!({ "type": "string", "description": "The name people will reach the stack at." }),
            );
            properties.insert(
                "email".into(),
                json!({ "type": "string", "description": "The address the certificate is registered to." }),
            );
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where backups go." }),
            );
            properties.insert(
                "language".into(),
                json!({ "type": "string", "enum": ["en", "tr"], "description": "The screens' language." }),
            );
            required.push("manifest");
            "Write the stack, bring it up, and offer the firewall rules."
        }
        "logs" => {
            properties.insert(
                "service".into(),
                json!({ "type": "string", "description": "The service's name in compose.yml." }),
            );
            properties.insert(
                "lines".into(),
                json!({ "type": "integer", "minimum": 1, "description": "How many lines from the end. 200 when nothing is said." }),
            );
            required.push("service");
            "Print a service's log."
        }
        "backup" => {
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where backups go." }),
            );
            properties.insert(
                "keep".into(),
                json!({ "type": "integer", "minimum": 1, "description": "How many are kept, newest first." }),
            );
            properties.insert(
                "tenant".into(),
                json!({ "type": "string", "description": "The workspace whose database is exported." }),
            );
            "Take the database's export and the data folder into the backup folder."
        }
        "backup_list" => {
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where backups go." }),
            );
            "The backups in the folder, newest first."
        }
        "restore" => {
            properties.insert(
                "id".into(),
                json!({ "type": "string", "description": "The backup's name, as backup_list prints it." }),
            );
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where backups go." }),
            );
            required.push("id");
            "Put a backup back over the stack as it is, after backing it up."
        }
        "update" => {
            properties.insert(
                "manifest".into(),
                json!({ "type": "string", "description": "The release manifest, as a file or an https address." }),
            );
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where the backup taken before the attempt goes." }),
            );
            required.push("manifest");
            "Check a signed release and install it. A backup is taken and checked first. If the new version does not come up healthy, that backup is restored and the previous version is started again."
        }
        "rollback" => {
            properties.insert(
                "id".into(),
                json!({ "type": "string", "description": "A backup from the last updates. The newest, when left out." }),
            );
            properties.insert(
                "backup_dir".into(),
                json!({ "type": "string", "description": "Where backups go." }),
            );
            "Put one of the last updates back: stop, restore its backup, and start the version it was taken from."
        }
        _ => return None,
    };
    Some((description.to_string(), properties, required))
}
