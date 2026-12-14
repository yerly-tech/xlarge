//! The fleet overview: every server on one screen, a drill-in to the status,
//! logs and backups that server already has, and writes on the selection
//! (spec 172, tasks 3 and 4).
//!
//! The readings and the writes come through a [`Transport`]. The command line
//! passes [`Ssh`]; a test passes [`Fake`]. A backup, an update or a restore
//! is a plan first, and it runs when enter is pressed. A restore asks a
//! second time. Only [`KeyEventKind::Press`] is acted on.

mod commands;
mod draw;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
#[cfg(test)]
use ratatui::style::Color;
use xlarge_harbor::fleet::{self, Row, Server, Thresholds};
use xlarge_harbor::strings::say;
use xlarge_harbor::transport::{self, LogFollow, Transport};
use xlarge_harbor::writes::{self, UpdateRun};
use xlarge_harbor::{Backups, Language, StatusReport};

use draw::draw;

/// A write that is waiting for a yes, or for the pause after the canary.
enum Pending {
    /// The plan is on screen. Enter runs it. A restore asks twice.
    Confirm { names: Vec<String>, kind: Kind },
    /// The canary has finished. The rest wait until `until`.
    Pause { run: UpdateRun, until: Instant },
}

/// Which write the plan is for.
enum Kind {
    Backup,
    Update { manifest: String, pause: Duration },
    Restore { id: String, asked: bool },
}

/// Where the person is, and what they are typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    Keys,
    Filter,
    Command,
    Help,
}

/// Which screen of one server is in front.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Drill {
    Status,
    Logs { service: String },
    Backups,
}

/// The overview, or one server's screens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Overview,
    Server { name: String, screen: Drill },
}

/// Whether the log on screen follows the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    Live,
    Paused,
}

/// The fleet terminal. The servers and their transports stay in the file's
/// order: `transports[i]` is how `servers[i]` is asked.
pub struct FleetUi {
    language: Language,
    servers: Vec<Server>,
    transports: Vec<Arc<dyn Transport + Send + Sync>>,
    thresholds: Thresholds,
    rows: Vec<Row>,
    /// Index into the filtered list, not into `rows`.
    cursor: usize,
    /// Names marked with space. A write uses these, or the cursor when none
    /// are marked.
    selected: BTreeSet<String>,
    filter: String,
    command: String,
    input: Input,
    place: Place,
    /// The status of the server that is open, when it could be read.
    status: Option<StatusReport>,
    backups: Backups,
    backup_cursor: usize,
    /// The log text the screen shows. While the tail is paused this stays
    /// put, even though the stream behind it keeps reading.
    logs: String,
    tail: Tail,
    stream: Option<LogFollow>,
    notice: Option<String>,
    quit: bool,
    /// A plan or a pause. Enter runs the plan; escape drops it.
    pending: Option<Pending>,
    /// The laptop's fleet log. Unset uses [`writes::log_path`].
    log_path: Option<PathBuf>,
    /// The operator's local user, recorded on each write.
    operator: String,
}

impl FleetUi {
    /// Read every server once, so the first frame already has rows.
    pub fn new(
        language: Language,
        servers: Vec<Server>,
        transports: Vec<Arc<dyn Transport + Send + Sync>>,
        thresholds: Thresholds,
    ) -> Self {
        let mut ui = Self {
            language,
            servers,
            transports,
            thresholds,
            rows: Vec::new(),
            cursor: 0,
            selected: BTreeSet::new(),
            filter: String::new(),
            command: String::new(),
            input: Input::Keys,
            place: Place::Overview,
            status: None,
            backups: Backups::default(),
            backup_cursor: 0,
            logs: String::new(),
            tail: Tail::Live,
            stream: None,
            notice: None,
            quit: false,
            pending: None,
            log_path: None,
            operator: writes::operator_name(),
        };
        ui.refresh(SystemTime::now());
        ui
    }

    /// Ask every server again. The clock is the caller's: the red rules live
    /// in [`fleet::read_fleet`], which takes the time as a value.
    pub fn refresh(&mut self, now: SystemTime) {
        let keep = self.target_name();
        self.rows = fleet::read_fleet(
            &self.servers,
            &self.transports,
            self.thresholds,
            now,
            fleet::ReadBudget::default(),
        )
        .servers;
        if let Some(name) = keep
            && let Some(index) = self
                .visible()
                .iter()
                .position(|row| self.rows[*row].name == name)
        {
            self.cursor = index;
        }
        self.clamp();
    }

    /// Copy new log lines onto the screen, unless the tail is paused, and
    /// continue a rolling update whose pause has elapsed.
    pub fn tick(&mut self) {
        let due = matches!(
            &self.pending,
            Some(Pending::Pause { until, .. }) if *until <= Instant::now()
        );
        if due && let Some(Pending::Pause { run, .. }) = self.pending.take() {
            self.advance(run);
        }
        if self.tail != Tail::Live {
            return;
        }
        if let Some(stream) = &self.stream {
            self.logs = stream.snapshot();
        }
    }

    /// One key. Returns whether the loop should end.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return self.quit;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return true;
        }
        match self.input {
            Input::Help => self.help_key(key),
            Input::Filter => self.filter_key(key),
            Input::Command => self.command_key(key),
            Input::Keys => self.screen_key(key),
        }
        self.quit
    }

    fn help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('?') => self.input = Input::Keys,
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn filter_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filter.clear();
                self.input = Input::Keys;
                self.cursor = 0;
            }
            KeyCode::Enter => {
                self.input = Input::Keys;
                self.cursor = 0;
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.cursor = 0;
            }
            KeyCode::Char(character) if self.filter.chars().count() < 128 && character != ' ' => {
                self.filter.push(character);
                self.cursor = 0;
            }
            _ => {}
        }
        self.clamp();
    }

    fn command_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.command.clear();
                self.input = Input::Keys;
            }
            KeyCode::Enter => self.run_command(),
            KeyCode::Backspace => {
                self.command.pop();
            }
            KeyCode::Char(character) if self.command.chars().count() < 128 => {
                self.command.push(character);
            }
            _ => {}
        }
    }

    fn screen_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.input = Input::Help,
            KeyCode::Char(':') => {
                self.command.clear();
                self.input = Input::Command;
            }
            KeyCode::Esc => {
                if self.pending.is_some() {
                    self.cancel_pending();
                } else {
                    self.escape();
                }
            }
            KeyCode::Char('/') if self.on_overview() => {
                self.filter.clear();
                self.input = Input::Filter;
                self.cursor = 0;
            }
            KeyCode::Char(' ') if self.on_overview() => self.toggle_select(),
            KeyCode::Char('r') => self.refresh_here(),
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(true),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(false),
            KeyCode::Enter if self.on_overview() => {
                if self.pending.is_some() {
                    self.confirm_pending();
                } else {
                    self.open(Drill::Status);
                }
            }
            KeyCode::Char('s') => self.open(Drill::Status),
            KeyCode::Char('l') => self.open(Drill::Logs {
                service: "server".to_string(),
            }),
            KeyCode::Char('b') => self.open(Drill::Backups),
            KeyCode::Char('f') => self.toggle_pause(),
            _ => {}
        }
    }

    fn escape(&mut self) {
        if !self.on_overview() {
            self.back();
            return;
        }
        if !self.filter.is_empty() {
            self.filter.clear();
            self.cursor = 0;
            self.clamp();
        }
    }

    fn back(&mut self) {
        self.stream = None;
        self.place = Place::Overview;
        self.notice = None;
        self.clamp();
    }

    fn on_overview(&self) -> bool {
        matches!(self.place, Place::Overview)
    }

    fn refresh_here(&mut self) {
        match &self.place {
            Place::Overview => self.refresh(SystemTime::now()),
            Place::Server { screen, .. } => {
                let screen = screen.clone();
                self.open(screen);
            }
        }
    }

    fn toggle_pause(&mut self) {
        if !matches!(
            self.place,
            Place::Server {
                screen: Drill::Logs { .. },
                ..
            }
        ) {
            return;
        }
        self.tail = match self.tail {
            Tail::Live => Tail::Paused,
            Tail::Paused => Tail::Live,
        };
        if self.tail == Tail::Live {
            self.tick();
        }
    }

    fn toggle_select(&mut self) {
        let Some(name) = self.target_name() else {
            return;
        };
        if !self.selected.remove(&name) {
            self.selected.insert(name);
        }
    }

    fn move_cursor(&mut self, down: bool) {
        match &self.place {
            Place::Overview => {
                let len = self.visible().len();
                if len == 0 {
                    return;
                }
                if down && self.cursor + 1 < len {
                    self.cursor += 1;
                } else if !down && self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            Place::Server {
                screen: Drill::Backups,
                ..
            } => {
                let len = self.backups.entries.len();
                if down && self.backup_cursor + 1 < len {
                    self.backup_cursor += 1;
                } else if !down && self.backup_cursor > 0 {
                    self.backup_cursor -= 1;
                }
            }
            _ => {}
        }
    }

    fn open(&mut self, screen: Drill) {
        let Some(name) = self.target_name() else {
            self.notice = Some(say(self.language, "harbor.fleet.no_match", &[]));
            return;
        };
        let reachable = self.row(&name).is_some_and(|row| row.reachable);
        if !reachable {
            let error = self
                .row(&name)
                .and_then(|row| row.error.clone())
                .unwrap_or_default();
            self.notice = Some(say(
                self.language,
                "harbor.fleet.unreachable",
                &[("error", &error)],
            ));
            return;
        }
        let skew = self.row(&name).is_some_and(|row| row.skew);
        if skew && !matches!(screen, Drill::Status) {
            let note = self
                .row(&name)
                .and_then(|row| row.note.clone())
                .unwrap_or_default();
            self.notice = Some(say(self.language, "harbor.fleet.skew", &[("note", &note)]));
            self.show(name, Drill::Status);
            return;
        }
        self.notice = None;
        self.show(name, screen);
    }

    fn show(&mut self, name: String, screen: Drill) {
        self.stream = None;
        match &screen {
            Drill::Status => self.load_status(&name),
            Drill::Logs { service } => {
                let service = service.clone();
                self.tail = Tail::Live;
                self.open_follow(&name, &service);
            }
            Drill::Backups => self.load_backups(&name),
        }
        self.place = Place::Server { name, screen };
    }

    fn load_status(&mut self, name: &str) {
        let Some(transport) = self.transport(name) else {
            return;
        };
        match transport.run("status", &[]) {
            Ok(value) => match serde_json::from_value::<StatusReport>(value) {
                Ok(report) => self.status = Some(report),
                Err(error) => self.fail(&error.to_string()),
            },
            Err(error) => self.fail(&error.to_string()),
        }
    }

    fn load_backups(&mut self, name: &str) {
        let Some(transport) = self.transport(name) else {
            return;
        };
        self.backup_cursor = 0;
        match transport.run("backup_list", &[]) {
            Ok(value) => match serde_json::from_value::<Backups>(value) {
                Ok(backups) => self.backups = backups,
                Err(error) => self.fail(&error.to_string()),
            },
            Err(error) => self.fail(&error.to_string()),
        }
    }

    fn open_follow(&mut self, name: &str, service: &str) {
        self.logs.clear();
        if transport::check_argument(service).is_err() {
            self.notice = Some(say(self.language, "harbor.fleet.unsafe", &[]));
            return;
        }
        let Some(transport) = self.transport(name) else {
            return;
        };
        match transport.open_logs(service) {
            Ok(stream) => {
                self.logs = stream.snapshot();
                self.stream = Some(stream);
            }
            Err(error) => self.fail(&error.to_string()),
        }
    }

    fn fail(&mut self, error: &str) {
        self.status = None;
        self.notice = Some(say(
            self.language,
            "harbor.fleet.error",
            &[("error", error)],
        ));
    }

    fn target_name(&self) -> Option<String> {
        match &self.place {
            Place::Server { name, .. } => Some(name.clone()),
            Place::Overview => self
                .visible()
                .get(self.cursor)
                .map(|index| self.rows[*index].name.clone()),
        }
    }

    fn row(&self, name: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.name == name)
    }

    fn transport(&self, name: &str) -> Option<Arc<dyn Transport + Send + Sync>> {
        let index = self.servers.iter().position(|server| server.name == name)?;
        self.transports.get(index).cloned()
    }

    fn visible(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| self.matches(row))
            .map(|(index, _)| index)
            .collect()
    }

    fn matches(&self, row: &Row) -> bool {
        let filter = self.filter.trim();
        if filter.is_empty() {
            return true;
        }
        let filter = filter.to_ascii_lowercase();
        row.name.to_ascii_lowercase().contains(&filter)
            || row.host.to_ascii_lowercase().contains(&filter)
            || row
                .group
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains(&filter)
    }

    fn clamp(&mut self) {
        let len = self.visible().len();
        if len == 0 {
            self.cursor = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }
}

/// Run until the person quits. The terminal is restored either way.
pub fn run(ui: &mut FleetUi) -> io::Result<()> {
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, ui);
    ratatui::restore();
    // Leaving the screen drops the log stream, which closes ssh.
    ui.stream = None;
    result
}

fn event_loop(terminal: &mut ratatui::DefaultTerminal, ui: &mut FleetUi) -> io::Result<()> {
    loop {
        terminal.draw(|frame| draw(frame, ui))?;
        if event::poll(Duration::from_millis(200))? {
            match event::read()? {
                Event::Key(key) => {
                    if ui.handle_key(key) {
                        return Ok(());
                    }
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        } else {
            ui.tick();
        }
    }
}
