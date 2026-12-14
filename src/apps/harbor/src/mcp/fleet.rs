//! Fleet tool execution and remote transport helpers for the MCP face.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{Map, Value};
use xlarge_harbor::Transport;
use xlarge_harbor::fleet::{self, FleetFile};
use xlarge_harbor::writes;

use super::{Server, content, required, text, tool_text};

/// The fleet a call is reading, either the injected desk or the file on disk.
struct OpenedFleet {
    file: FleetFile,
    transports: Vec<Arc<dyn Transport + Send + Sync>>,
    now: SystemTime,
}

impl Server {
    /// A fleet tool. A write without the flag is a refusal, before any
    /// argument is read, so nothing is asked of a server. With the flag the
    /// answer is the plan and the write is not run.
    pub(super) fn call_fleet(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Value, (i64, String)> {
        match name {
            "fleet_status" | "fleet_check" => tool_text(self.fleet_overview_text()),
            "server_logs" => tool_text(self.server_logs(arguments)),
            "server_backup_list" => tool_text(self.server_backup_list(arguments)),
            "fleet_backup" | "fleet_update" | "server_restore" => self.fleet_write(name, arguments),
            other => Err((-32602, format!("no tool named {other}"))),
        }
    }

    fn fleet_write(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Value, (i64, String)> {
        if !self.allow_writes {
            return Ok(content(
                "refused: this server was started without --allow-writes",
                true,
            ));
        }
        tool_text(self.fleet_plan(name, arguments))
    }

    /// The overview `xlarge fleet status --json` prints. `fleet check --json`
    /// prints the same text; the command's exit code is the rows themselves.
    fn fleet_overview_text(&self) -> Result<String, String> {
        let opened = self.open_fleet()?;
        let overview = fleet::read_fleet(
            &opened.file.servers,
            &opened.transports,
            opened.file.thresholds,
            opened.now,
            fleet::ReadBudget::default(),
        );
        crate::cli::fleet_status_json(&overview).map_err(|error| error.to_string())
    }

    fn server_logs(&self, arguments: &Map<String, Value>) -> Result<String, String> {
        let name = server_name(arguments)?;
        let service = required(arguments, "service")?;
        safe(&service)?;
        let lines = match arguments.get("lines") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let count = value
                    .as_u64()
                    .ok_or_else(|| "lines is a whole number".to_string())?;
                let count =
                    usize::try_from(count).map_err(|_| "lines is a whole number".to_string())?;
                Some(count)
            }
        };
        let opened = self.open_fleet()?;
        let transport = one(&opened, &name)?;
        allow_remote(transport.as_ref(), "logs")?;
        let value = match lines {
            None => transport.run("logs", &[&service]),
            Some(count) => {
                let text = count.to_string();
                safe(&text)?;
                transport.run("logs", &[&service, "--lines", &text])
            }
        }
        .map_err(|error| error.to_string())?;
        pretty_remote(&value)
    }

    fn server_backup_list(&self, arguments: &Map<String, Value>) -> Result<String, String> {
        let name = server_name(arguments)?;
        let opened = self.open_fleet()?;
        let transport = one(&opened, &name)?;
        allow_remote(transport.as_ref(), "backup_list")?;
        let value = transport
            .run("backup_list", &[])
            .map_err(|error| error.to_string())?;
        pretty_remote(&value)
    }

    fn fleet_plan(&self, name: &str, arguments: &Map<String, Value>) -> Result<String, String> {
        let plan = match name {
            "fleet_backup" => {
                let group = group_arg(arguments)?;
                let names = servers_arg(arguments)?;
                let targets = self.targets(group.as_deref(), &names)?;
                writes::backup_plan(&targets)
            }
            "fleet_update" => {
                let manifest = required(arguments, "manifest")?;
                let pause = text(arguments, "pause").unwrap_or_else(|| "5m".to_string());
                let group = group_arg(arguments)?;
                let names = servers_arg(arguments)?;
                let targets = self.targets(group.as_deref(), &names)?;
                let pause = writes::parse_pause(&pause).map_err(|error| error.to_string())?;
                writes::update_plan(&targets, &manifest, pause)
                    .map_err(|error| error.to_string())?
            }
            "server_restore" => {
                let server = server_name(arguments)?;
                let id = required(arguments, "id")?;
                let targets = self.targets(None, &[server])?;
                writes::restore_plan(&targets, &id).map_err(|error| error.to_string())?
            }
            other => return Err(format!("no tool named {other}")),
        };
        crate::cli::fleet_plan_json(&plan).map_err(|error| error.to_string())
    }

    fn targets(
        &self,
        group: Option<&str>,
        names: &[String],
    ) -> Result<Vec<writes::Target>, String> {
        let opened = self.open_fleet()?;
        writes::choose(&opened.file.servers, &opened.transports, group, names)
            .map_err(|error| error.to_string())
    }

    fn open_fleet(&self) -> Result<OpenedFleet, String> {
        if let Some(desk) = &self.fleet {
            if desk.file.servers.len() != desk.transports.len() {
                return Err("the fleet was given the wrong number of connections".into());
            }
            return Ok(OpenedFleet {
                file: desk.file.clone(),
                transports: desk.transports.clone(),
                now: desk.now,
            });
        }
        let path = fleet::fleet_path().map_err(|error| error.to_string())?;
        let file = fleet::load(&path).map_err(|error| error.to_string())?;
        let transports = file
            .servers
            .iter()
            .map(|server| {
                Arc::new(xlarge_harbor::Ssh::new(server.host.clone()))
                    as Arc<dyn Transport + Send + Sync>
            })
            .collect();
        Ok(OpenedFleet {
            file,
            transports,
            now: self.system.clock(),
        })
    }
}

/// An argument that may be sent. ssh joins the remote command into a shell
/// string, so a semicolon, a space or `$(` is refused here and never sent.
fn safe(argument: &str) -> Result<(), String> {
    xlarge_harbor::transport::check_argument(argument)
        .map_err(|_| format!("the argument is not safe to send: {argument}"))
}

fn server_name(arguments: &Map<String, Value>) -> Result<String, String> {
    let name = required(arguments, "server")?;
    safe(&name)?;
    Ok(name)
}

fn group_arg(arguments: &Map<String, Value>) -> Result<Option<String>, String> {
    match text(arguments, "group") {
        None => Ok(None),
        Some(group) => {
            safe(&group)?;
            Ok(Some(group))
        }
    }
}

fn servers_arg(arguments: &Map<String, Value>) -> Result<Vec<String>, String> {
    match arguments.get("servers") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                let name = item
                    .as_str()
                    .ok_or_else(|| "servers must be names".to_string())?;
                safe(name)?;
                names.push(name.to_string());
            }
            Ok(names)
        }
        Some(_) => Err("servers must be a list of names".into()),
    }
}

fn one<'a>(
    opened: &'a OpenedFleet,
    name: &str,
) -> Result<&'a Arc<dyn Transport + Send + Sync>, String> {
    let index = opened
        .file
        .servers
        .iter()
        .position(|server| server.name == name)
        .ok_or_else(|| format!("there is no server named {name} in this selection"))?;
    opened
        .transports
        .get(index)
        .ok_or_else(|| "the fleet was given the wrong number of connections".to_string())
}

/// Logs and the backup list need the same Harbor year and month. A skewed
/// server is told to update Harbor there, and the action is not sent.
fn allow_remote(transport: &dyn Transport, action: &str) -> Result<(), String> {
    let status = transport
        .run("status", &[])
        .map_err(|error| error.to_string())?;
    let version = status.get("harbor").and_then(Value::as_str).unwrap_or("");
    if fleet::action_allowed(version, action) {
        Ok(())
    } else {
        Err(fleet::UPDATE_HARBOR.to_string())
    }
}

/// The remote action's JSON, already stamped with that Harbor's version.
fn pretty_remote(value: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|error| error.to_string())
}
