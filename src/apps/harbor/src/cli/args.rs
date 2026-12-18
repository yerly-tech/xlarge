//! What the command line accepts: the commands and their flags.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use xlarge_harbor::DEFAULT_INSTALL_DIR;
use xlarge_harbor::backup;

/// Install and run Yerly XL from a terminal.
#[derive(Debug, Parser)]
#[command(
    name = "xlarge",
    version,
    about = "Install and run Yerly XL from a terminal"
)]
pub struct Cli {
    /// The folder the stack lives in.
    #[arg(
        long,
        global = true,
        value_name = "FOLDER",
        default_value_os_t = std::path::PathBuf::from(DEFAULT_INSTALL_DIR)
    )]
    pub install_dir: PathBuf,
    /// The person who asked, when a fleet laptop called this server.
    #[arg(long, global = true)]
    pub operator: Option<String>,
    /// This server's name in the fleet file, when a fleet laptop called.
    #[arg(long, global = true)]
    pub server: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// What a script or a person can ask for.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check that this machine can run Yerly XL.
    Check {
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// Also check this name's DNS.
        #[arg(long)]
        domain: Option<String>,
    },
    /// Show every service's health, the disk and the memory.
    Status {
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write the stack, bring it up, and offer the firewall rules.
    Install {
        /// The release manifest: the version and three images by digest. Its
        /// signature, `<manifest>.sig` beside it, is checked as an update
        /// checks it, before anything is written.
        #[arg(long, value_name = "FILE")]
        manifest: PathBuf,
        /// Install a manifest you built yourself without checking its
        /// signature. Prints what it skips.
        #[arg(long)]
        unsigned_manifest: bool,
        /// Apply the firewall rules as well as showing them.
        #[arg(long)]
        yes: bool,
        /// The name people will reach the stack at.
        #[arg(long)]
        domain: Option<String>,
        /// The address the certificate is registered to.
        #[arg(long)]
        email: Option<String>,
        /// Where backups go.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// `en` or `tr`.
        #[arg(long)]
        language: Option<String>,
        /// Print what was written as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print a service's log.
    Logs {
        /// The service's name in `compose.yml`.
        service: String,
        /// How many lines from the end.
        #[arg(long, default_value_t = 200)]
        lines: usize,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
        /// Keep writing new lines until the watcher leaves. The output is the
        /// log itself, even when `--json` is also set: a stream is not one
        /// document.
        #[arg(long)]
        follow: bool,
    },
    /// Take the database's export and the data folder into the backup folder.
    Backup {
        /// Where backups go.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// How many are kept, newest first.
        #[arg(long, default_value_t = backup::KEEP)]
        keep: usize,
        /// The workspace whose database is exported.
        #[arg(long, default_value = backup::TENANT)]
        tenant: String,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        command: Option<BackupCommand>,
    },
    /// The backups in the folder, newest first. The same as `backup list`,
    /// under the action's own name, so a remote Harbor runs
    /// `xlarge backup_list --json`.
    #[command(name = "backup_list")]
    BackupList {
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Put a backup back over the stack as it is, after backing it up.
    Restore {
        /// The backup's name, as `backup list` prints it.
        id: String,
        /// Where backups go.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// Do it. Without this, the plan is printed and nothing changes.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Serve the MCP tools on standard input and output, one JSON object a line.
    Mcp {
        /// Let `apply` change the machine. Without it a write returns a plan
        /// and `apply` is refused.
        #[arg(long)]
        allow_writes: bool,
    },
    /// Check a signed release and install it. A backup is taken and checked
    /// first. If the new version does not come up healthy, that backup is
    /// restored and the previous version is started again.
    /// `--check` reads the signed manifest and changes nothing.
    Update {
        /// The release manifest, as a file or an https address.
        #[arg(long, value_name = "FILE|URL")]
        manifest: String,
        /// Where the backup taken before the attempt goes.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// Read the signed manifest and change nothing.
        #[arg(long)]
        check: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace this binary with a signed one. Both signatures, Ed25519 and
    /// ML-DSA-87, must hold; otherwise it is left as it is.
    SelfUpdate {
        /// The new binary.
        binary: PathBuf,
        /// The Ed25519 (Minisign) signature file. The binary's path plus
        /// `.sig`, when left out.
        #[arg(long)]
        signature: Option<PathBuf>,
        /// The ML-DSA-87 signature file. The binary's path plus `.mldsa`,
        /// when left out.
        #[arg(long)]
        mldsa: Option<PathBuf>,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// A weekly update check. Off until this is asked, and the timer stays off
    /// without `--yes`.
    Schedule {
        #[command(subcommand)]
        command: UpdateScheduleCommand,
    },
    /// Put one of the last updates back: its backup, and the version it was
    /// taken from. Without `--yes`, the plan is printed and nothing changes.
    Rollback {
        /// A backup from the last updates. The newest, when left out.
        id: Option<String>,
        /// Where backups go.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// Do it. Without this, the plan is printed and nothing changes.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The writes this install has applied: who, when, the result, the plan id.
    History {
        /// Print the log as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write the internal root and a one-page guide for the other office PCs.
    Trust {
        /// The folder the root and the guides are written to.
        #[arg(long, value_name = "FOLDER")]
        export: PathBuf,
        /// The internal root certificate to copy.
        #[arg(long, value_name = "FILE")]
        root: PathBuf,
        /// Print what was written as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Choose the certificate for a name. An office that controls its DNS
    /// uses DNS-01. The Active Directory command is printed, and the record
    /// is accepted only with `--yes`. This does not contact a DNS server.
    Name {
        /// The name, such as `xl.example.com`.
        domain: String,
        /// The name is reached from the internet, so the certificate is public.
        #[arg(long)]
        internet: bool,
        /// This office publishes DNS for the name. DNS-01, with no open port.
        #[arg(long)]
        dns: bool,
        /// The address the name should resolve to.
        #[arg(long)]
        address: Option<String>,
        /// Accept the Active Directory record. Without this, it is only printed.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// SMTP, alarms, the outbound proxy, and how long logs are kept.
    /// The password is a file path, never a value.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Bring an export in. A dry run until `--yes`.
    Import {
        #[command(subcommand)]
        command: ImportCommand,
    },
    /// What is wrong, in sentences. `--fix` shows each fix's plan.
    /// `--fix --yes` applies those fixes. Without `--yes`, nothing changes.
    Doctor {
        /// Print the findings as JSON.
        #[arg(long)]
        json: bool,
        /// Show each fix's plan. Apply them only together with `--yes`.
        #[arg(long)]
        fix: bool,
        /// Apply the fixes `--fix` showed.
        #[arg(long)]
        yes: bool,
    },
    /// The servers in `fleet.toml`: the screen, or add, status and check.
    Fleet {
        #[command(subcommand)]
        command: Option<FleetCommand>,
    },
}

/// `xlarge config`. No subcommand stores a password.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the settings. The password file is not read.
    Show {
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The SMTP host, port, user, and the password file's path.
    Smtp {
        /// The SMTP host.
        #[arg(long)]
        host: String,
        /// The SMTP port.
        #[arg(long, default_value_t = 587)]
        port: u16,
        /// The SMTP user.
        #[arg(long)]
        user: String,
        /// The file that holds the password. The password is not an argument.
        #[arg(long)]
        password_file: PathBuf,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Where a failed backup or a full disk is reported.
    Alarms {
        /// The address that receives the alarm.
        #[arg(long)]
        email: Option<String>,
        /// An optional webhook. An empty value clears it.
        #[arg(long)]
        webhook: Option<String>,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// An outbound HTTP proxy. An empty value clears it.
    Proxy {
        /// The proxy, such as `http://proxy.example.com:3128`.
        #[arg(long)]
        http: String,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// How many days a log is kept. Zero is refused. The default is 90.
    Retention {
        /// The number of days.
        #[arg(long)]
        days: u32,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// `xlarge import erp`. Commit is `--yes` after the dry run.
#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Count an export from another ERP, and commit it only with `--yes`.
    Erp {
        /// The export folder.
        folder: PathBuf,
        /// Commit the dry run. Without this, nothing is written.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// `xlarge schedule update weekly`.
#[derive(Debug, Subcommand)]
pub enum UpdateScheduleCommand {
    /// Check for a signed release once a week.
    Update {
        /// `weekly`. Anything else is refused: the schedule stays off.
        cadence: String,
        /// A day and a time, such as `Sun 03:00`.
        #[arg(long)]
        window: String,
        /// The manifest `update --check` reads. A file, not fetched here.
        #[arg(long, default_value = "release.json")]
        manifest: String,
        /// Turn the timer on as well as writing it.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// What is asked of the fleet file rather than of this machine.
#[derive(Debug, Subcommand)]
pub enum FleetCommand {
    /// Check the connection and remember the server. A missing Harbor is
    /// copied only with `--yes`, after its signature checks.
    Add {
        /// The name the overview prints.
        name: String,
        /// An SSH destination, usually an alias from `~/.ssh/config`.
        host: String,
        /// Copy the signed release binary when Harbor is not there.
        #[arg(long)]
        yes: bool,
    },
    /// Read every server. The exit code stays 0.
    Status {
        /// Print the overview as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The same reading as `status`. The exit code is 1 when any server is
    /// red and 2 when any server is unreachable.
    Check {
        /// Print the overview as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Back up every server in the selection at the same time.
    Backup {
        /// Only the servers in this group.
        #[arg(long)]
        group: Option<String>,
        /// Do it. Without this, the plan is printed and nothing changes.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
        /// The servers, when the selection is not the whole group or file.
        servers: Vec<String>,
    },
    /// Update one server at a time. The canary goes first.
    Update {
        /// Only the servers in this group.
        #[arg(long)]
        group: Option<String>,
        /// The release manifest's file name on the server, such as `release.json`.
        #[arg(long)]
        manifest: String,
        /// How long to wait after the canary. `5m` when this is left out.
        #[arg(long, default_value = "5m")]
        pause: String,
        /// Do it. Without this, the plan is printed and nothing changes.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
        /// The servers, when the selection is not the whole group or file.
        servers: Vec<String>,
    },
    /// Put one backup back on one server. `--yes` then `--confirm`.
    Restore {
        /// The server's name in the fleet file.
        server: String,
        /// The backup's name, as `backup list` prints it.
        id: String,
        /// The first yes. Without it, the plan is printed and nothing changes.
        #[arg(long)]
        yes: bool,
        /// The second yes. `--yes` alone still does not restore.
        #[arg(long)]
        confirm: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Who this process was asked to act as. A fleet laptop sends both; a person
/// at the keyboard sends neither.
pub struct ActedAs {
    /// `--operator`, when the fleet laptop sent one.
    pub operator: Option<String>,
    /// `--server`, when the fleet laptop sent one.
    pub server: Option<String>,
}

/// The two things that are asked of the backups rather than of the stack.
#[derive(Debug, Subcommand)]
pub enum BackupCommand {
    /// The backups in the folder, newest first.
    List {
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Copy the backup into a throwaway folder, check it, and count.
    Verify {
        /// The backup's name, as `backup list` prints it.
        id: String,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// A nightly run: a systemd timer, or a cron line where there is no systemd.
    Schedule {
        /// Turn the timer on as well as writing it.
        #[arg(long)]
        yes: bool,
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
}
