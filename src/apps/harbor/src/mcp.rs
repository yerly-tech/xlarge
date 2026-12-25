//! The MCP face: JSON-RPC 2.0 over stdio (spec 147, task 6).
//!
//! An agent starts `xlarge mcp` and writes one JSON object per line to it;
//! the answer is one JSON object per line on the other side. The tools are the
//! core's own [`ACTIONS`], named the same, so a face cannot offer a word the
//! other two do not have (ADR 0044).
//!
//! A reading is open: `check`, `status`, `logs` and `backup_list` change
//! nothing. A tool that changes the machine returns a plan and changes
//! nothing (spec 182, task 10). `apply` with that plan's id changes the
//! machine, and only with an approval (`yes`, or the token the person gave
//! for that one plan) on a server started with `--allow-writes`. A plan
//! expires after 15 minutes and is bound to the status it was made on.
//!
//! The fleet tools sit beside that list (spec 172, task 5). A reading
//! (`fleet_status`, `fleet_check`, `server_logs`, `server_backup_list`) is
//! open. A write (`fleet_backup`, `fleet_update`, `server_restore`) is a
//! refusal without `--allow-writes`. With the flag it answers with the plan
//! the command line would print, and does not run the write: a person
//! confirms that plan before anything is sent.

mod actions;
mod fleet;
mod schema;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{Map, Value, json};
use xlarge_harbor::actions::ACTIONS;
use xlarge_harbor::approval::{self, Offer};
use xlarge_harbor::fleet::FleetFile;
use xlarge_harbor::office;
use xlarge_harbor::signature::ReleaseKeys;
use xlarge_harbor::{Answers, Docker, System, Transport};

use schema::is_fleet;
pub use schema::{fleet_tools, tools};

/// The version of the protocol this face speaks.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Serve MCP on this process's standard input and output.
pub fn serve(
    system: Box<dyn System>,
    docker: Box<dyn Docker>,
    install_dir: PathBuf,
    allow_writes: bool,
) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    Server::new(system, docker, install_dir, allow_writes).run(stdin.lock(), stdout.lock())
}

/// One fleet file and the transports that reach its servers, in the same order.
///
/// The command line does not pass one: each call reads
/// `~/.config/xlarge/fleet.toml` and reaches the servers with `ssh`. A test
/// passes the file and fake transports, so the fleet tools are proven with no
/// SSH and no Docker.
pub struct FleetDesk {
    /// The thresholds and the servers.
    pub file: FleetFile,
    /// `transports[i]` is how `file.servers[i]` is asked.
    pub transports: Vec<Arc<dyn Transport + Send + Sync>>,
    /// The clock the overview's ages are measured from.
    pub now: SystemTime,
}

/// One connection: the machine it acts on, the folder, and what it may do.
pub struct Server {
    system: Box<dyn System>,
    docker: Box<dyn Docker>,
    install_dir: PathBuf,
    backup_dir: PathBuf,
    allow_writes: bool,
    fleet: Option<FleetDesk>,
    /// Plans waiting for `apply`. A plan lives in this process.
    desk: approval::Desk,
    /// The arguments a plan will run with. They are not part of the plan an
    /// agent reads.
    pending: BTreeMap<String, Map<String, Value>>,
    /// The import door. A call counts. `apply` is the only commit.
    import_door: Box<dyn office::ImportDoor>,
    /// The public keys a release manifest's two signatures are checked
    /// against, for install and update alike: the ones this binary carries. A
    /// test passes its own.
    release_keys: ReleaseKeys,
}

impl Server {
    /// A server over one install folder. `allow_writes` is `--allow-writes`.
    pub fn new(
        system: Box<dyn System>,
        docker: Box<dyn Docker>,
        install_dir: PathBuf,
        allow_writes: bool,
    ) -> Self {
        let answers = Answers {
            install_dir: install_dir.clone(),
            ..Answers::default()
        };
        Self {
            system,
            docker,
            backup_dir: answers.backup_dir,
            install_dir,
            allow_writes,
            fleet: None,
            desk: approval::Desk::default(),
            pending: BTreeMap::new(),
            import_door: Box::new(office::FolderDoor::default()),
            release_keys: ReleaseKeys::built_in(),
        }
    }

    /// Check releases against a test's own keys instead of the built-in ones.
    #[cfg(test)]
    fn set_release_keys(&mut self, keys: ReleaseKeys) {
        self.release_keys = keys;
    }

    /// Swap the Docker a test's status is read from, so a plan can be shown
    /// to go stale when the status changes.
    #[cfg(test)]
    fn replace_docker(&mut self, docker: Box<dyn Docker>) {
        self.docker = docker;
    }

    /// Read `desk` instead of the fleet file. See [`FleetDesk`].
    #[must_use]
    pub fn with_fleet(mut self, desk: FleetDesk) -> Self {
        self.fleet = Some(desk);
        self
    }

    /// Read one request per line and answer each on its own line.
    pub fn run(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(answer) = self.handle_line(&line) {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// Answer one line of input, or nothing when it is a notification.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(request) => request,
            Err(error) => {
                return Some(failure(Value::Null, -32700, &format!("not JSON: {error}")));
            }
        };
        self.handle(&request)
    }

    /// Answer one parsed request. `None` means the request was a notification,
    /// which gets no answer at all.
    pub fn handle(&mut self, request: &Value) -> Option<Value> {
        let id = request.get("id").cloned();
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            return id.map(|id| failure(id, -32600, "a request needs a method"));
        };
        // A notification carries no `id` and is answered by silence, including
        // `notifications/initialized`, which every client sends after
        // `initialize`.
        let id = id?;
        let answer = match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": {
                    "name": "xlarge",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": listed_tools() })),
            "tools/call" => self.call_tool(request.get("params")),
            other => Err((-32601, format!("no method {other}"))),
        };
        Some(match answer {
            Ok(result) => success(id, result),
            Err((code, message)) => failure(id, code, &message),
        })
    }

    /// `tools/call`: the tool's own answer, or a protocol error when there is
    /// no such tool. A tool that fails after it was found answers with
    /// `isError` in its result, as the protocol asks.
    fn call_tool(&mut self, params: Option<&Value>) -> Result<Value, (i64, String)> {
        let Some(params) = params else {
            return Err((-32602, "tools/call needs params".into()));
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err((-32602, "tools/call needs a name".into()));
        };
        let empty = Map::new();
        let arguments = match params.get("arguments") {
            Some(Value::Object(arguments)) => arguments,
            Some(Value::Null) | None => &empty,
            Some(_) => return Err((-32602, "arguments must be an object".into())),
        };
        if name == "apply" {
            return tool_text(self.apply_plan(arguments));
        }
        if name == "import" {
            return tool_text(self.plan_import(arguments));
        }
        let Some(action) = ACTIONS.iter().find(|action| action.name == name) else {
            if is_fleet(name) {
                return self.call_fleet(name, arguments);
            }
            return Err((-32602, format!("no tool named {name}")));
        };
        if action.writes {
            return tool_text(self.remember_plan(name, arguments));
        }
        tool_text(self.perform(name, arguments))
    }

    /// Remember a plan and return it. The machine is not changed.
    fn remember_plan(
        &mut self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<String, String> {
        let draft = self.draft(name, arguments)?;
        let fingerprint = self.status_fingerprint()?;
        let plan = self
            .desk
            .offer(
                Offer {
                    action: name.to_string(),
                    steps: draft.steps,
                    changes: draft.changes,
                    undo: draft.undo,
                    risk: draft.risk,
                    fingerprint,
                    token: text(arguments, "token"),
                },
                self.system.clock(),
            )
            .map_err(|error| error.to_string())?;
        self.pending.insert(plan.id.clone(), arguments.clone());
        pretty(&plan)
    }

    /// Dry-run an export from another ERP and remember the plan. The folder is counted.
    /// Nothing is committed.
    fn plan_import(&mut self, arguments: &Map<String, Value>) -> Result<String, String> {
        let folder = required(arguments, "folder")?;
        let counts = self
            .import_door
            .call(&office::Call {
                action: office::PREVIEW_ACTION.into(),
                folder: PathBuf::from(&folder),
                digest: None,
            })
            .map_err(|error| error.to_string())?;
        let mut stored = arguments.clone();
        stored.insert("digest".into(), Value::String(counts.digest.clone()));
        let fingerprint = self.status_fingerprint()?;
        let plan = self
            .desk
            .offer(
                Offer {
                    action: "import".into(),
                    steps: vec![
                        "count the export with erp_import.preview and write nothing".into(),
                        "commit those counts only when apply repeats this plan".into(),
                    ],
                    changes: format!(
                        "{} partners, {} products, {} invoices",
                        counts.partners, counts.products, counts.invoices
                    ),
                    undo: "a dry run writes no row".into(),
                    risk: "apply commits the rows the dry run counted".into(),
                    fingerprint,
                    token: text(arguments, "token"),
                },
                self.system.clock(),
            )
            .map_err(|error| error.to_string())?;
        self.pending.insert(plan.id.clone(), stored);
        pretty(&plan)
    }

    /// Commit the dry run this plan counted. The digest is the one stored
    /// with the plan, not one the agent sends at apply time.
    fn commit_import(&mut self, arguments: &Map<String, Value>) -> Result<String, String> {
        let folder = required(arguments, "folder")?;
        let digest = required(arguments, "digest")?;
        let counts = self
            .import_door
            .call(&office::Call {
                action: office::COMMIT_ACTION.into(),
                folder: PathBuf::from(folder),
                digest: Some(digest),
            })
            .map_err(|error| error.to_string())?;
        pretty(&office::ImportOutcome {
            committed: true,
            counts,
        })
    }

    /// `apply`: run the plan when the approval, the age and the status hold.
    fn apply_plan(&mut self, arguments: &Map<String, Value>) -> Result<String, String> {
        let id = required(arguments, "plan_id")?;
        let approval_word = text(arguments, "approval");
        let token_word = text(arguments, "token");
        let approval = approval::presented(approval_word.as_deref(), token_word.as_deref());
        if approval.is_none() {
            return Err(approval::Refusal::NoApproval.say(xlarge_harbor::Language::En));
        }
        if !self.allow_writes {
            return Err(xlarge_harbor::strings::say(
                xlarge_harbor::Language::En,
                "harbor.plan.writes_off",
                &[],
            ));
        }
        let who = text(arguments, "who").unwrap_or_else(|| "agent".to_string());
        if who.trim().is_empty() || who.len() > 128 || who.chars().any(|letter| letter.is_control())
        {
            return Err("who is one line of at most 128 characters".into());
        }
        let fingerprint = self.status_fingerprint()?;
        let plan = match self
            .desk
            .take(&id, self.system.clock(), &fingerprint, approval)
        {
            Ok(plan) => plan,
            Err(refusal) => {
                if matches!(
                    refusal,
                    approval::Refusal::Expired | approval::Refusal::Stale
                ) {
                    self.pending.remove(&id);
                }
                return Err(refusal.say(xlarge_harbor::Language::En));
            }
        };
        let stored = self
            .pending
            .remove(&plan.id)
            .ok_or_else(|| approval::Refusal::Missing.say(xlarge_harbor::Language::En))?;
        let outcome = if plan.action == "import" {
            self.commit_import(&stored)
        } else {
            self.perform(&plan.action, &stored)
        };
        let result = match &outcome {
            Ok(_) => "ok".to_string(),
            Err(error) => error.replace(['\n', '\r'], " "),
        };
        let line = approval::HistoryLine {
            who,
            when: approval::stamp_time(self.system.clock()),
            result,
            plan_id: plan.id,
        };
        approval::append_history(&approval::history_path(&self.install_dir), &line)
            .map_err(|error| error.to_string())?;
        outcome
    }

    fn status_fingerprint(&self) -> Result<String, String> {
        let report = xlarge_harbor::status::run(
            self.docker.as_ref(),
            self.system.as_ref(),
            &self.install_dir,
        );
        let bytes = serde_json::to_vec(&report).map_err(|error| error.to_string())?;
        Ok(approval::fingerprint(&bytes))
    }
}

/// What a write would change. Held until `apply`.
struct Draft {
    steps: Vec<String>,
    changes: String,
    undo: String,
    risk: String,
}

/// The core's tools, then `apply`, then `import`, then the fleet tools.
/// `tools/list` is this. [`tools`] stays the core list, so the 147 test that
/// the two faces share one list still has nothing extra in it. `import` is
/// the import dry run (spec 182, task 11b): it returns a plan and writes nothing.
fn listed_tools() -> Vec<Value> {
    let mut all = tools();
    all.push(apply_tool());
    all.push(import_tool());
    all.extend(fleet_tools());
    all
}

/// `import` is the import dry run, not one of the core's actions. `apply` commits it.
fn import_tool() -> Value {
    json!({
        "name": "import",
        "description": "Dry-run an export from another ERP (erp_import.preview). Returns a plan and changes nothing. apply with the plan id commits it (erp_import.commit) when the preview digest still matches.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "folder": { "type": "string", "description": "The export folder." },
                "token": { "type": "string", "description": "A token the person gave for this one plan. apply must send the same token, or approval \"yes\"." }
            },
            "required": ["folder"],
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": true
        }
    })
}

/// `apply` is the protocol, not one of the core's actions.
fn apply_tool() -> Value {
    json!({
        "name": "apply",
        "description": "Run a plan. Nothing changes without the plan id and an approval: \"yes\", or the token the person gave for that one plan.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "plan_id": { "type": "string", "description": "The id the write tool returned." },
                "approval": { "type": "string", "description": "The word yes. The person's approval for this plan." },
                "token": { "type": "string", "description": "The token the person gave for this one plan, when the plan was bound to one." },
                "who": { "type": "string", "description": "Who asked. Recorded in the history log. An agent, when left out." }
            },
            "required": ["plan_id"],
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": true
        }
    })
}

/// A string argument that must be there.
fn required(arguments: &Map<String, Value>, name: &str) -> Result<String, String> {
    text(arguments, name).ok_or_else(|| format!("{name} is needed"))
}

/// A string argument, when the call gave one.
/// `unsigned_manifest: true`, the MCP form of `--unsigned-manifest`.
fn unsigned_manifest(arguments: &Map<String, Value>) -> bool {
    arguments
        .get("unsigned_manifest")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn text(arguments: &Map<String, Value>, name: &str) -> Option<String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A tool result, or the reason as `isError`. A protocol error is not this:
/// the tool was found.
fn tool_text(text: Result<String, String>) -> Result<Value, (i64, String)> {
    match text {
        Ok(text) => Ok(content(&text, false)),
        Err(message) => Ok(content(&message, true)),
    }
}

/// A value as the text of a tool's answer, with the `harbor` calendar version.
fn pretty<T: serde::Serialize>(value: &T) -> Result<String, String> {
    xlarge_harbor::action_json_pretty(value).map_err(|error| error.to_string())
}

/// A successful `tools/call` answer.
fn content(text: &str, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}
