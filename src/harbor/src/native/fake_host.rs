//! The fake host a test runs the native runtime on: systemd, launchd, the
//! Service Control Manager and the server's admin commands, answered in memory.

use std::cell::{Cell, RefCell};

use super::*;

/// systemd, useradd and the server's admin commands, answered in memory.
#[derive(Debug)]
pub struct FakeHost {
    commands: RefCell<Vec<(String, Vec<String>)>>,
    units: RefCell<BTreeMap<String, bool>>,
    user: Cell<bool>,
    /// What `tenant export` writes.
    pub database: RefCell<Vec<u8>>,
    pub ledger: crate::fake::FakeLedger,
    /// The server's files folder. A failed start rewrites `note.txt` here,
    /// which is the release that changed data and then did not come up.
    pub files_dir: RefCell<Option<PathBuf>>,
    /// The next start of `xlarge-server` fails once, and rewrites the data.
    pub fail_server_once: Cell<bool>,
    /// The workspace was deleted: only an import that says `--over-deleted`
    /// lands on its key, as on the real server.
    pub deleted: Cell<bool>,
    /// How many of the next imports stop half way.
    pub failing_imports: Cell<usize>,
    logs: RefCell<BTreeMap<String, String>>,
}

impl Default for FakeHost {
    fn default() -> Self {
        Self {
            commands: RefCell::new(Vec::new()),
            units: RefCell::new(BTreeMap::new()),
            user: Cell::new(false),
            ledger: crate::fake::FakeLedger::default(),
            database: RefCell::new(b"rows\n".to_vec()),
            files_dir: RefCell::new(None),
            fail_server_once: Cell::new(false),
            deleted: Cell::new(false),
            failing_imports: Cell::new(0),
            logs: RefCell::new(BTreeMap::new()),
        }
    }
}

impl FakeHost {
    /// Every command, in order.
    pub fn commands(&self) -> Vec<(String, Vec<String>)> {
        self.commands.borrow().clone()
    }

    /// Whether `program` was run with `args` as its whole argument list.
    pub fn ran(&self, program: &str, args: &[&str]) -> bool {
        let wanted: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        self.commands
            .borrow()
            .iter()
            .any(|(ran, got)| ran == program && got == &wanted)
    }
}

impl Host for FakeHost {
    fn platform_sql(&self, _: &Path, query: &str) -> Result<String, String> {
        self.ledger.simulate_sql(query)
    }
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.commands.borrow_mut().push((
            program.to_string(),
            args.iter().map(|arg| (*arg).to_string()).collect(),
        ));
        if is_server_program(program) {
            return self.server(args);
        }
        match program {
            "systemctl" => self.systemctl(args),
            "journalctl" => self.journalctl(args),
            "id" => self.id(args),
            "useradd" => {
                self.user.set(true);
                Ok(String::new())
            }
            "chown" | "icacls.exe" | "reg.exe" | "certutil.exe" | "powershell.exe" => {
                Ok(String::new())
            }
            "sc.exe" => self.sc(args),
            "wevtutil.exe" => Ok("the server is ready\n".into()),
            "dscl" => self.dscl(args),
            "launchctl" => self.launchctl(args),
            "security" => {
                if args.first() == Some(&"add-trusted-cert") {
                    Ok(String::new())
                } else {
                    Err(format!("security {}", args.join(" ")))
                }
            }
            other => Err(format!("unexpected program {other}")),
        }
    }
}

fn is_server_program(program: &str) -> bool {
    // A Windows path keeps its backslashes when the test runs on Unix, so the
    // separator is either one.
    program.rsplit(['/', '\\']).next() == Some("xlarge-server")
}

impl FakeHost {
    fn id(&self, args: &[&str]) -> Result<String, String> {
        if args == ["-u", SERVICE_USER] && self.user.get() {
            Ok("999\n".into())
        } else {
            Err(format!("no user {SERVICE_USER}"))
        }
    }

    fn sc(&self, args: &[&str]) -> Result<String, String> {
        let name = args.get(1).copied().unwrap_or("");
        match args.first().copied() {
            Some("create") => {
                if self.units.borrow().contains_key(name) {
                    return Err("The specified service already exists.".into());
                }
                self.units.borrow_mut().insert(name.to_string(), false);
                Ok(String::new())
            }
            Some("failure") | Some("config") => Ok(String::new()),
            Some("start") => {
                self.mark(name, true);
                Ok(String::new())
            }
            Some("stop") | Some("delete") => {
                self.mark(name, false);
                if args.first() == Some(&"delete") {
                    self.units.borrow_mut().remove(name);
                }
                Ok(String::new())
            }
            Some("query") => match self.units.borrow().get(name).copied() {
                None => Err(format!("the service {name} is not installed")),
                Some(true) => Ok("STATE              : 4  RUNNING\n".into()),
                Some(false) => Ok("STATE              : 1  STOPPED\n".into()),
            },
            other => Err(format!("sc.exe {}", other.unwrap_or(""))),
        }
    }

    fn dscl(&self, args: &[&str]) -> Result<String, String> {
        let account = crate::macos_native::account_path();
        if args.len() >= 3 && args[0] == "." && args[1] == "-create" && args[2] == account.as_str()
        {
            // The bare create is the account existing. The attribute writes
            // that follow are the same account, not a second one.
            if args.len() == 3 {
                self.user.set(true);
            }
            return Ok(String::new());
        }
        Err(format!("dscl {}", args.join(" ")))
    }

    fn launchctl(&self, args: &[&str]) -> Result<String, String> {
        match args {
            ["bootstrap", "system", plist] => {
                let key = unit_key(plist).to_string();
                if self.units.borrow().contains_key(&key) {
                    return Err("service already loaded".into());
                }
                self.units.borrow_mut().insert(key, false);
                Ok(String::new())
            }
            ["enable", _target] => Ok(String::new()),
            ["kickstart", "-k", target] => {
                self.mark(target, true);
                Ok(String::new())
            }
            ["bootout", target] => {
                let key = unit_key(target).to_string();
                self.units.borrow_mut().remove(&key);
                Ok(String::new())
            }
            ["print", target] => match self.units.borrow().get(unit_key(target)).copied() {
                None => Err(format!("could not find service {target}")),
                Some(true) => Ok("state = running\n".into()),
                Some(false) => Ok("state = waiting\n".into()),
            },
            other => Err(format!("launchctl {}", other.join(" "))),
        }
    }

    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        match args {
            ["daemon-reload"] => Ok(String::new()),
            ["enable", "--now", unit] | ["start", unit] | ["restart", unit] => {
                self.mark(unit, true);
                Ok(String::new())
            }
            ["stop", unit] | ["disable", "--now", unit] => {
                self.mark(unit, false);
                Ok(String::new())
            }
            ["is-active", unit] => {
                let active = self
                    .units
                    .borrow()
                    .get(unit_key(unit))
                    .copied()
                    .unwrap_or(false);
                Ok(if active {
                    "active\n".into()
                } else {
                    "inactive\n".into()
                })
            }
            other => Err(format!("systemctl {}", other.join(" "))),
        }
    }

    fn mark(&self, unit: &str, active: bool) {
        let name = unit_key(unit).to_string();
        if name == "xlarge-server" && active && self.fail_server_once.get() {
            self.fail_server_once.set(false);
            if let Some(dir) = self.files_dir.borrow().clone() {
                let _ = std::fs::write(dir.join("note.txt"), b"rewritten\n");
            }
            *self.database.borrow_mut() = b"rewritten\n".to_vec();
            self.units.borrow_mut().insert(name, false);
            return;
        }
        self.units.borrow_mut().insert(name, active);
    }

    fn journalctl(&self, args: &[&str]) -> Result<String, String> {
        let unit = args
            .windows(2)
            .find(|pair| pair[0] == "-u")
            .map(|pair| unit_key(pair[1]))
            .unwrap_or("");
        Ok(self
            .logs
            .borrow()
            .get(unit)
            .cloned()
            .unwrap_or_else(|| "the server is ready\n".into()))
    }

    fn server(&self, args: &[&str]) -> Result<String, String> {
        if args.contains(&"export") {
            let out = flag(args, "--out").ok_or("export needs --out")?;
            if let Some(parent) = Path::new(out).parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(out, self.database.borrow().as_slice())
                .map_err(|error| error.to_string())?;
            return Ok(String::new());
        }
        if args.contains(&"list") {
            let state = if self.deleted.get() {
                "deleted"
            } else {
                "active"
            };
            return Ok(format!("acme                 {state}\n"));
        }
        if args.contains(&"restore-check") {
            let file = flag(args, "--file").ok_or("restore-check needs --file")?;
            let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
            return crate::fake::replayable(&bytes).map(|()| String::new());
        }
        if args.contains(&"import") {
            if !self.deleted.get() || !args.contains(&"--over-deleted") {
                return Err("tenant.exists".into());
            }
            self.deleted.set(false);
            if self.failing_imports.get() > 0 {
                self.failing_imports.set(self.failing_imports.get() - 1);
                *self.database.borrow_mut() = b"half".to_vec();
                return Err("the database went away".into());
            }
            let file = flag(args, "--file").ok_or("import needs --file")?;
            let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
            *self.database.borrow_mut() = bytes;
            return Ok(String::new());
        }
        if args.contains(&"delete") {
            self.database.borrow_mut().clear();
            self.deleted.set(true);
            return Ok(String::new());
        }
        Ok(String::new())
    }
}

fn unit_key(unit: &str) -> &str {
    let name = unit.rsplit(['/', '\\']).next().unwrap_or(unit);
    let name = name.strip_suffix(".plist").unwrap_or(name);
    let name = name.strip_suffix(".service").unwrap_or(name);
    match name {
        "tech.yerly.xlarge.database" => "xlarge-database",
        "tech.yerly.xlarge.server" => "xlarge-server",
        "tech.yerly.xlarge.caddy" => "xlarge-caddy",
        other => other,
    }
}

fn flag<'a>(args: &'a [&str], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1])
}
