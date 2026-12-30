//! The state a screen draws and a key changes, with no terminal in it.
//!
//! Only `KeyEventKind::Press` is acted on: Windows sends a release event beside
//! every press, and handling both makes one keystroke two (ADR 0044).

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use xlarge_harbor::backup::{self, BackupPlan, BackupRequest, Backups, RestorePlan};
use xlarge_harbor::check::{self, CheckReport};
use xlarge_harbor::doctor::{self, Fix, Fixer};
use xlarge_harbor::home::{self, BackupAt, DoorReading, ShownPlan, Tonight};
use xlarge_harbor::office::{self, Settings};
use xlarge_harbor::status::{self, StatusReport};
use xlarge_harbor::strings;
use xlarge_harbor::{Answers, CheckRequest, Docker, Language, System, VERSION};

use crate::wizard::{Step, Wizard};

/// Which screen is in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// The eight lines and the live numbers.
    Status,
    /// Service logs.
    Logs,
    /// The backups in the folder, and the restore a person confirms twice.
    Backups,
    /// A release, and when it will be installed.
    Update,
    /// What doctor found.
    Doctor,
    /// Language, folders, mail, alarms, how long logs are kept.
    Settings,
    /// Spec 172's fleet, when its file is on disk.
    Fleet,
    /// The install wizard's five questions and its plan. Not a tab.
    Wizard,
}

/// What an open plan will do on yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanKind {
    /// Nothing is open.
    None,
    /// Apply the fix in [`App::pending`].
    Fix,
    /// Take a backup.
    Take,
    /// Switch the screen language.
    Language,
}

/// Everything a screen needs, and the keys it answers.
pub struct App {
    system: Box<dyn System>,
    docker: Box<dyn Docker>,
    fixer: Box<dyn Fixer>,
    /// The folder the stack lives in.
    pub install_dir: PathBuf,
    /// The folder backups are read from and written to.
    pub backup_dir: PathBuf,
    /// Which screen is shown.
    pub screen: Screen,
    /// The preflight's answer, refreshed with `r`.
    pub checks: CheckReport,
    /// The stack's answer, refreshed with `r`. The home lines are drawn from this.
    pub status: StatusReport,
    /// The wizard, with the answers made so far.
    pub wizard: Wizard,
    /// The backups in the folder, newest first.
    pub backups: Backups,
    /// Which of them is selected. Also the selected row on the other screens.
    pub selected: usize,
    /// How many times the restore on the backups screen has been confirmed:
    /// one Enter asks, the second does it.
    pub confirmed: u8,
    /// A line under a screen, such as "nothing is installed yet".
    pub notice: Option<String>,
    /// Whether the loop should end.
    pub quit: bool,
    /// The health door's last reading. Empty until something reads the door.
    pub door: DoorReading,
    /// Tonight's update, when one is scheduled and has not been cancelled.
    pub tonight: Option<Tonight>,
    /// A release that is signed and waiting.
    pub ready_version: Option<String>,
    /// The installed product release, shown beside the tabs.
    pub installed_release: String,
    /// Twelve CPU bar heights. A snapshot replaces this after `new`.
    pub cpu_levels: Vec<u8>,
    /// Twelve memory bar heights.
    pub memory_levels: Vec<u8>,
    /// CPU percent from the operating system.
    pub cpu_percent: u8,
    /// Bytes the data disk gains in a day.
    pub disk_per_day: u64,
    /// Days since a backup was opened and counted.
    pub verified_days: Option<u32>,
    /// The newest backup, when the screen should name one.
    pub last_backup: Option<BackupAt>,
    /// Fixed "now" for a snapshot. Empty means the clock.
    pub now_unix: Option<i64>,
    /// What doctor found.
    pub doctor: doctor::Report,
    /// Bits status does not carry. Quiet until a test or the door fills them.
    pub extras: doctor::Extras,
    /// When doctor last looked, `08:41`.
    pub scanned: String,
    /// The plan box. Nothing runs while this is open, until a yes.
    pub plan: Option<ShownPlan>,
    plan_kind: PlanKind,
    pending: Option<Fix>,
    /// Fixes a yes applied, in order.
    pub applied: Vec<String>,
    /// The Filo tab. A snapshot sets this false so a real fleet file cannot change it.
    pub show_fleet: bool,
    /// The help overlay.
    pub help: bool,
    /// The log text.
    pub logs_text: String,
    /// Whether new log lines would be followed.
    pub follow: bool,
    /// The search box is open.
    filtering: bool,
    /// The search text.
    pub filter: String,
    /// Enter on Update, or `e`, was accepted as install-now.
    pub install_accepted: bool,
    /// `xlarge config`, without the password.
    pub settings: Settings,
    /// Backup targets the backups screen names.
    pub backup_targets: Vec<String>,
}

impl App {
    /// A terminal UI looking at one install folder.
    pub fn new(system: Box<dyn System>, docker: Box<dyn Docker>, install_dir: PathBuf) -> Self {
        let answers = Answers {
            install_dir: install_dir.clone(),
            ..Answers::default()
        };
        let settings = office::load_settings(&install_dir.join("office.toml")).unwrap_or_default();
        let show_fleet = xlarge_harbor::fleet::fleet_path()
            .ok()
            .is_some_and(|path| xlarge_harbor::fleet::fleet_reachable(&path));
        let mut app = Self {
            system,
            docker,
            fixer: Box::new(doctor::MemoryFixer::default()),
            install_dir,
            backup_dir: answers.backup_dir.clone(),
            screen: Screen::Status,
            checks: CheckReport::default(),
            status: StatusReport::default(),
            wizard: Wizard::new(answers),
            backups: Backups::default(),
            selected: 0,
            confirmed: 0,
            notice: None,
            quit: false,
            door: DoorReading::default(),
            tonight: None,
            ready_version: None,
            installed_release: VERSION.to_string(),
            cpu_levels: Vec::new(),
            memory_levels: Vec::new(),
            cpu_percent: 0,
            disk_per_day: 0,
            verified_days: None,
            last_backup: None,
            now_unix: None,
            doctor: doctor::Report {
                findings: Vec::new(),
                scanned: String::new(),
            },
            extras: doctor::Extras::default(),
            scanned: String::new(),
            plan: None,
            plan_kind: PlanKind::None,
            pending: None,
            applied: Vec::new(),
            show_fleet,
            help: false,
            logs_text: String::new(),
            follow: false,
            filtering: false,
            filter: String::new(),
            install_accepted: false,
            settings,
            backup_targets: Vec::new(),
        };
        app.refresh();
        app
    }

    /// The real binary's fixer. Tests keep the memory fixer, which writes nothing.
    pub fn use_system_fixer(&mut self) {
        self.fixer = Box::new(doctor::SystemFixer {
            backup_dir: self.backup_dir.clone(),
        });
    }

    /// Read the health door once. `new` does not connect.
    pub fn read_door(&mut self, door: &dyn home::HealthDoor) {
        self.door = door.read();
        if let Some(days) = self.door.certificate_days {
            self.extras.certificate_days = Some(days);
            self.extras.renewal_failed = self.door.renewal_failed;
        }
    }

    /// The schedule file, if one was written and has not started.
    pub fn load_tonight(&mut self) {
        self.tonight = home::load_tonight(&self.install_dir);
    }

    /// The request the backup and restore actions are made with.
    pub fn backup_request(&self) -> BackupRequest {
        BackupRequest::new(self.install_dir.clone(), self.backup_dir.clone())
    }

    /// Ask the machine and Docker again. Nothing is changed.
    pub fn refresh(&mut self) {
        self.checks = check::run(
            self.system.as_ref(),
            self.docker.as_ref(),
            &CheckRequest::new(self.install_dir.clone()),
        );
        self.status = status::run(
            self.docker.as_ref(),
            self.system.as_ref(),
            &self.install_dir,
        );
        self.cpu_percent = self.status.cpu_percent;
        self.disk_per_day = self.system.disk_bytes_per_day();
        push_level(&mut self.cpu_levels, self.cpu_percent);
        let memory = memory_percent(&self.status);
        push_level(&mut self.memory_levels, memory);
        self.scanned = doctor::scanned_label(self.system.clock());
        self.examine();
        self.logs_text = self
            .docker
            .logs(&self.install_dir, "server", 200)
            .unwrap_or_default();
    }

    /// Doctor, from the status report and the extras. Nothing is applied.
    pub fn examine(&mut self) {
        let signals = doctor::gather(&self.status, &self.extras);
        self.doctor = doctor::examine(self.language(), &signals, &self.scanned);
    }

    /// The eight lines and the two live lines, from the same status report.
    pub fn home_picture(&self) -> home::Picture {
        let now = match self.now_unix {
            Some(secs) => home::time_from_unix(secs),
            None => home::time_from_system(self.system.clock()),
        };
        home::picture(&home::Input {
            language: self.language(),
            status: &self.status,
            door: &self.door,
            now,
            backup: self.last_backup.as_ref(),
            verified_days: self.verified_days,
            ready: self.ready_version.as_deref(),
            scheduled: self.tonight.as_ref(),
            cpu_percent: self.cpu_percent,
            cpu_levels: &self.cpu_levels,
            memory_levels: &self.memory_levels,
            disk_per_day: self.disk_per_day,
        })
    }

    /// Read the backup folder again, newest first.
    pub fn load_backups(&mut self) {
        self.backups = backup::list(&self.backup_dir).unwrap_or_else(|error| {
            self.notice = Some(error.words(self.language()));
            Backups {
                folder: self.backup_dir.clone(),
                ..Backups::default()
            }
        });
        self.selected = 0;
        self.confirmed = 0;
    }

    /// The language the screens speak, as chosen in the wizard.
    pub fn language(&self) -> Language {
        self.wizard.answers().language
    }

    /// One key. Returns whether the loop should end.
    /// The tabs, left to right. Filo is last, and only when its file is there.
    pub fn tabs(&self) -> Vec<Screen> {
        let mut tabs = vec![
            Screen::Status,
            Screen::Logs,
            Screen::Backups,
            Screen::Update,
            Screen::Doctor,
            Screen::Settings,
        ];
        if self.show_fleet {
            tabs.push(Screen::Fleet);
        }
        tabs
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return self.quit;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return true;
        }
        if self.help {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') => self.help = false,
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            }
            return self.quit;
        }
        if self.filtering {
            self.filter_key(key);
            return self.quit;
        }
        if self.plan_kind != PlanKind::None && self.screen != Screen::Backups {
            self.plan_key(key);
            return self.quit;
        }
        match self.screen {
            Screen::Status => self.status_key(key),
            Screen::Wizard => self.wizard_key(key),
            Screen::Backups => self.backups_key(key),
            Screen::Logs => self.logs_key(key),
            Screen::Update => self.update_key(key),
            Screen::Doctor => self.doctor_key(key),
            Screen::Settings => self.settings_key(key),
            Screen::Fleet => self.fleet_key(key),
        }
        self.quit
    }

    fn status_key(&mut self, key: KeyEvent) {
        if self.moved(key) {
            return;
        }
        match key.code {
            KeyCode::Char('r') => {
                self.notice = None;
                self.refresh();
            }
            KeyCode::Char('i') => self.home_i(),
            KeyCode::Char('b') => {
                self.load_backups();
                self.close_plan();
                self.screen = Screen::Backups;
                self.notice = None;
            }
            KeyCode::Char('d') => self.open_verify(),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                if self.selected + 1 < 8 {
                    self.selected += 1;
                }
            }
            KeyCode::Enter => {
                let picture = self.home_picture();
                if let Some(row) = picture.rows.get(self.selected) {
                    self.notice = Some(row.detail.clone());
                }
            }
            _ => {}
        }
    }

    /// `i` cancels a schedule that has not started. Otherwise it opens the wizard.
    fn home_i(&mut self) {
        match &self.tonight {
            Some(tonight) if !tonight.started => self.cancel_tonight(),
            Some(_) => {}
            None => {
                self.wizard.begin();
                self.screen = Screen::Wizard;
                self.notice = None;
            }
        }
    }

    /// The backups screen asks twice before it puts a backup back: one Enter
    /// asks, the second does it, and Esc or a moved selection forgets it.
    /// `r` restores. It does not refresh.
    fn backups_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.confirmed = 0;
                self.close_plan();
                self.screen = Screen::Status;
            }
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('a') => self.open_take(),
            KeyCode::Char('d') => self.open_verify(),
            KeyCode::Char('r') | KeyCode::Char('e') => self.backup_yes_or_arm(),
            KeyCode::Char('j') | KeyCode::Down => {
                if self.selected + 1 < self.backups.entries.len() {
                    self.selected += 1;
                    self.confirmed = 0;
                    self.close_plan();
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.selected > 0 {
                    self.selected -= 1;
                    self.confirmed = 0;
                    self.close_plan();
                }
            }
            KeyCode::Enter => self.backup_enter(),
            KeyCode::Left | KeyCode::Right
                if self.confirmed == 0 && self.plan_kind == PlanKind::None =>
            {
                self.cycle(key.code == KeyCode::Right);
            }
            _ => {}
        }
    }

    fn backup_enter(&mut self) {
        if self.plan_kind == PlanKind::Take || self.plan_kind == PlanKind::Fix {
            self.apply_open();
            return;
        }
        if self.backups.entries.is_empty() {
            return;
        }
        if self.confirmed == 0 {
            self.arm_restore();
        } else {
            self.restore_selected();
        }
    }

    fn backup_yes_or_arm(&mut self) {
        if self.plan_kind == PlanKind::Take || self.plan_kind == PlanKind::Fix {
            self.apply_open();
            return;
        }
        if self.confirmed == 0 {
            self.arm_restore();
        } else {
            self.restore_selected();
        }
    }

    fn arm_restore(&mut self) {
        if self.backups.entries.is_empty() {
            return;
        }
        let id = self.backups.entries[self.selected].id.clone();
        self.confirmed = 1;
        self.plan = Some(self.restore_plan(&id));
        self.plan_kind = PlanKind::None;
    }

    /// Put the selected backup back, which the core does after taking one of
    /// the stack as it is.
    fn restore_selected(&mut self) {
        let Some(chosen) = self.backups.entries.get(self.selected) else {
            return;
        };
        let id = chosen.id.clone();
        let request = self.backup_request();
        let done = RestorePlan::new(&request, &id, self.system.as_ref())
            .and_then(|plan| backup::restore(&plan, self.docker.as_ref(), self.system.as_ref()));
        self.confirmed = 0;
        self.close_plan();
        match done {
            Ok(restored) => {
                let language = self.language();
                self.notice = Some(strings::say(
                    language,
                    "harbor.backups.done",
                    &[("id", &restored.from), ("safety", &restored.safety)],
                ));
                self.refresh();
                self.screen = Screen::Status;
            }
            Err(error) => {
                self.notice = Some(strings::say(
                    self.language(),
                    "harbor.backups.failed",
                    &[("error", &error.words(self.language()))],
                ));
            }
        }
    }

    fn wizard_key(&mut self, key: KeyEvent) {
        if self.wizard.is_plan() {
            match key.code {
                KeyCode::Enter => {
                    self.screen = Screen::Status;
                    self.notice = Some(strings::say(
                        self.language(),
                        "harbor.status.plan_kept",
                        &[],
                    ));
                }
                KeyCode::Esc => self.wizard.back(),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                if self.wizard.step() == Step::Domain {
                    self.screen = Screen::Status;
                } else {
                    self.wizard.back();
                }
            }
            KeyCode::Enter => {
                // A bad answer stays on its question; the wizard keeps the
                // reason for the screen to show.
                let _ = self.wizard.advance();
            }
            KeyCode::Backspace => self.wizard.backspace(),
            KeyCode::Left | KeyCode::Right => {
                if self.wizard.step() == Step::Language {
                    self.wizard.toggle_language();
                }
            }
            KeyCode::Char(character) => {
                if self.wizard.step() == Step::Language {
                    match character.to_ascii_lowercase() {
                        't' => self.wizard.set_language(Language::Tr),
                        'e' => self.wizard.set_language(Language::En),
                        _ => {}
                    }
                } else {
                    self.wizard.type_char(character);
                }
            }
            _ => {}
        }
    }

    fn logs_key(&mut self, key: KeyEvent) {
        if self.moved(key) {
            return;
        }
        let lines = self.log_lines();
        match key.code {
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('f') => self.follow = !self.follow,
            KeyCode::Char('c') => {
                if let Some(line) = lines.get(self.selected) {
                    self.notice = Some(strings::say(
                        self.language(),
                        "harbor.logs.copied",
                        &[("line", line.as_str())],
                    ));
                }
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down if self.selected + 1 < lines.len() => {
                self.selected += 1;
            }
            _ => {}
        }
    }

    fn update_key(&mut self, key: KeyEvent) {
        if self.moved(key) {
            return;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char('z') => self.schedule_tonight(),
            KeyCode::Char('e') => {
                self.install_accepted = true;
                self.notice = Some(strings::say(
                    self.language(),
                    "harbor.update.accepted_now",
                    &[],
                ));
            }
            KeyCode::Char('i') => self.cancel_tonight(),
            KeyCode::Esc => {}
            _ => {}
        }
    }

    fn doctor_key(&mut self, key: KeyEvent) {
        if self.moved(key) {
            return;
        }
        match key.code {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                if self.selected + 1 < self.doctor.findings.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Char('f') => self.open_selected_fix(),
            KeyCode::Esc => {}
            _ => {}
        }
    }

    fn settings_key(&mut self, key: KeyEvent) {
        if self.moved(key) {
            return;
        }
        match key.code {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                if self.selected + 1 < 6 {
                    self.selected += 1;
                }
            }
            KeyCode::Enter if self.selected == 0 => self.open_language_plan(),
            _ => {}
        }
    }

    fn fleet_key(&mut self, key: KeyEvent) {
        let _ = self.moved(key);
    }

    fn moved(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => {
                self.quit = true;
                true
            }
            KeyCode::Char('?') => {
                self.help = true;
                true
            }
            KeyCode::Left => {
                self.cycle(false);
                true
            }
            KeyCode::Right => {
                self.cycle(true);
                true
            }
            _ => false,
        }
    }

    fn cycle(&mut self, next: bool) {
        if self.screen == Screen::Wizard {
            return;
        }
        let tabs = self.tabs();
        let len = tabs.len();
        if len == 0 {
            return;
        }
        let index = tabs
            .iter()
            .position(|screen| *screen == self.screen)
            .unwrap_or(0);
        let index = if next {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        };
        self.go(tabs[index]);
    }

    fn go(&mut self, screen: Screen) {
        self.notice = None;
        self.close_plan();
        self.confirmed = 0;
        self.filtering = false;
        self.selected = 0;
        self.screen = screen;
        if screen == Screen::Backups {
            self.load_backups();
        }
    }

    fn filter_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filtering = false;
                self.filter.clear();
            }
            KeyCode::Enter => self.filtering = false,
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(character) => self.filter.push(character),
            _ => {}
        }
    }

    fn plan_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.close_plan(),
            KeyCode::Enter | KeyCode::Char('e') => self.apply_open(),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn close_plan(&mut self) {
        self.plan = None;
        self.plan_kind = PlanKind::None;
        self.pending = None;
    }

    fn schedule_tonight(&mut self) {
        let version = self
            .ready_version
            .clone()
            .unwrap_or_else(|| self.installed_release.clone());
        let tonight = Tonight::at_three(version);
        match home::save_tonight(&self.install_dir, &tonight) {
            Ok(()) => {
                self.tonight = Some(tonight);
                self.notice = None;
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
    }

    fn cancel_tonight(&mut self) {
        let Some(tonight) = &self.tonight else {
            return;
        };
        if tonight.started {
            return;
        }
        match home::clear_tonight(&self.install_dir) {
            Ok(()) => self.tonight = None,
            Err(error) => self.notice = Some(error.to_string()),
        }
    }

    fn open_selected_fix(&mut self) {
        let Some(finding) = self.doctor.findings.get(self.selected) else {
            return;
        };
        let Some(fix) = finding.fix.clone() else {
            return;
        };
        self.open_fix(fix);
    }

    fn open_fix(&mut self, fix: Fix) {
        self.plan = Some(fix.plan.clone());
        self.pending = Some(fix);
        self.plan_kind = PlanKind::Fix;
    }

    fn open_verify(&mut self) {
        let id = if !self.extras.last_backup_id.is_empty() {
            self.extras.last_backup_id.clone()
        } else if let Some(entry) = self.backups.entries.first() {
            entry.id.clone()
        } else {
            return;
        };
        let signals = doctor::Signals {
            verified_age_days: Some(self.verified_days.unwrap_or(8).max(8)),
            last_backup_id: id,
            ..Default::default()
        };
        let report = doctor::examine(self.language(), &signals, &self.scanned);
        if let Some(fix) = report.fixes().into_iter().next() {
            self.open_fix(fix.clone());
        }
    }

    fn open_take(&mut self) {
        let language = self.language();
        self.plan = Some(ShownPlan {
            title: strings::say(language, "harbor.plan.plain", &[]),
            steps: vec![strings::say(language, "harbor.update.step1", &[])],
            changes: self.backup_dir.display().to_string(),
            undo: strings::say(language, "harbor.doctor.fix.verify.undo", &[]),
            why: strings::say(language, "harbor.doctor.fix.verify.why", &[]),
        });
        self.plan_kind = PlanKind::Take;
        self.pending = None;
        self.confirmed = 0;
    }

    fn open_language_plan(&mut self) {
        let language = self.language();
        let next = match language {
            Language::En => "tr",
            Language::Tr => "en",
        };
        self.plan = Some(ShownPlan {
            title: strings::say(language, "harbor.plan.plain", &[]),
            steps: vec![strings::say(
                language,
                "harbor.settings.language_plan",
                &[("language", next)],
            )],
            changes: next.to_string(),
            undo: strings::say(
                language,
                "harbor.settings.language_plan",
                &[("language", language.code())],
            ),
            why: strings::say(
                language,
                "harbor.settings.language_plan",
                &[("language", next)],
            ),
        });
        self.plan_kind = PlanKind::Language;
        self.pending = None;
    }

    fn apply_open(&mut self) {
        match self.plan_kind {
            PlanKind::None => {}
            PlanKind::Fix => self.apply_fix(),
            PlanKind::Take => self.apply_take(),
            PlanKind::Language => {
                self.wizard.toggle_language();
                self.examine();
                self.close_plan();
            }
        }
    }

    fn apply_fix(&mut self) {
        let Some(fix) = self.pending.clone() else {
            self.close_plan();
            return;
        };
        match self.fixer.apply(&fix) {
            Ok(()) => {
                self.applied.push(fix.id.clone());
                self.notice = Some(strings::say(
                    self.language(),
                    "harbor.doctor.applied",
                    &[("id", fix.id.as_str())],
                ));
            }
            Err(error) => self.notice = Some(error),
        }
        self.close_plan();
    }

    fn apply_take(&mut self) {
        let request = self.backup_request();
        let taken = BackupPlan::new(&request, self.system.as_ref())
            .and_then(|plan| backup::backup(&plan, self.docker.as_ref()));
        self.close_plan();
        match taken {
            Ok(taken) => {
                self.notice = Some(taken.id);
                self.load_backups();
            }
            Err(error) => self.notice = Some(error.words(self.language())),
        }
    }

    fn restore_plan(&self, id: &str) -> ShownPlan {
        let language = self.language();
        ShownPlan {
            title: strings::say(language, "harbor.plan.plain", &[]),
            steps: vec![strings::say(
                language,
                "harbor.backups.confirm",
                &[("id", id)],
            )],
            changes: id.to_string(),
            undo: strings::say(
                language,
                "harbor.backups.done",
                &[("id", id), ("safety", id)],
            ),
            why: strings::say(language, "harbor.update.downtime", &[]),
        }
    }

    /// Log lines that match the filter.
    pub fn log_lines(&self) -> Vec<String> {
        self.logs_text
            .lines()
            .filter(|line| self.filter.is_empty() || line.contains(&self.filter))
            .map(str::to_string)
            .collect()
    }
}

fn push_level(levels: &mut Vec<u8>, percent: u8) {
    let height = u16::from(percent.min(100)) * 7 / 100;
    let height = u8::try_from(height).unwrap_or(7).min(7);
    levels.push(height);
    if levels.len() > 12 {
        let extra = levels.len() - 12;
        levels.drain(0..extra);
    }
}

fn memory_percent(status: &StatusReport) -> u8 {
    if status.memory.total_bytes == 0 {
        return 0;
    }
    let used = status
        .memory
        .total_bytes
        .saturating_sub(status.memory.available_bytes);
    let percent = used.saturating_mul(100) / status.memory.total_bytes;
    u8::try_from(percent).unwrap_or(100).min(100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventState;
    use xlarge_harbor::fake::{FakeDocker, FakeSystem};

    fn app() -> App {
        App::new(
            Box::new(FakeSystem::default()),
            Box::new(FakeDocker::default()),
            PathBuf::from("/opt/yerly-xl"),
        )
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn key_of(kind: KeyEventKind, code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn the_status_screen_has_the_preflight_and_the_services() {
        let app = app();
        assert_eq!(app.screen, Screen::Status);
        assert_eq!(app.checks.checks.len(), 7);
        assert_eq!(app.status.services.len(), 3);
        assert!(app.status.all_healthy());
    }

    #[test]
    fn only_a_press_is_a_key() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        assert_eq!(app.screen, Screen::Wizard);
        let before = app.wizard.buffer().to_string();
        assert!(!app.handle_key(key_of(KeyEventKind::Release, KeyCode::Char('x'))));
        assert!(!app.handle_key(key_of(KeyEventKind::Repeat, KeyCode::Char('y'))));
        assert_eq!(app.wizard.buffer(), before);
        assert!(!app.quit);
    }

    #[test]
    fn i_opens_the_wizard_and_q_quits_the_status_screen() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        assert_eq!(app.screen, Screen::Wizard);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.quit, "q in a box is a letter");
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.screen, Screen::Status);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.quit);
    }

    #[test]
    fn ctrl_c_quits_from_any_screen() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert!(app.quit);
    }

    #[test]
    fn five_presses_of_enter_make_the_plan() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        for _ in 0..Step::TOTAL {
            app.handle_key(key(KeyCode::Enter));
        }
        assert!(app.wizard.is_plan());
        assert_eq!(app.screen, Screen::Wizard);
    }

    #[test]
    fn enter_on_the_plan_returns_to_the_status_screen_with_a_notice() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        for _ in 0..Step::TOTAL {
            app.handle_key(key(KeyCode::Enter));
        }
        assert!(app.wizard.is_plan());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.screen, Screen::Status);
        assert!(app.notice.is_some());
        assert!(!app.quit);
    }

    #[test]
    fn the_language_question_answers_to_arrows_and_to_t_and_e() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Enter));
        }
        assert_eq!(app.wizard.step(), Step::Language);
        assert_eq!(app.language(), Language::En);
        app.handle_key(key(KeyCode::Char('t')));
        assert_eq!(app.language(), Language::Tr);
        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.language(), Language::En);
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.language(), Language::Tr);
    }

    #[test]
    fn a_bad_answer_keeps_the_wizard_on_its_question() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('i')));
        for _ in 0.."xl.example.com".len() {
            app.handle_key(key(KeyCode::Backspace));
        }
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.wizard.step(), Step::Domain);
        assert_eq!(
            app.wizard.error().map(|error| error.code.as_str()),
            Some("domain.invalid")
        );
    }

    /// A backup folder with one backup in it, and an app that reads it.
    fn app_with_a_backup() -> (App, PathBuf) {
        let folder = std::env::temp_dir().join(format!(
            "harbor-app-backup-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let month_ago = FakeSystem {
            // 2026-05-01 at 09:00, from the first of June at noon.
            clock: FakeSystem::default().clock
                - std::time::Duration::from_secs(31 * 86_400 + 10_800),
            ..FakeSystem::default()
        };
        let request = BackupRequest::new(folder.join("install"), folder.clone());
        let plan = BackupPlan::new(&request, &month_ago).expect("plan");
        backup::backup(&plan, &FakeDocker::default()).expect("backup");
        let mut app = App::new(
            Box::new(FakeSystem::default()),
            Box::new(FakeDocker::default()),
            PathBuf::from("/opt/yerly-xl"),
        );
        app.backup_dir = folder.clone();
        (app, folder)
    }

    #[test]
    fn b_opens_the_backups_screen_with_the_newest_first() {
        let (mut app, folder) = app_with_a_backup();
        app.handle_key(key(KeyCode::Char('b')));
        assert_eq!(app.screen, Screen::Backups);
        assert_eq!(app.backups.entries.len(), 1);
        assert_eq!(app.backups.entries[0].id, "20260501T090000Z");
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.screen, Screen::Status);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_restore_asks_twice_before_it_puts_a_backup_back() {
        let (mut app, folder) = app_with_a_backup();
        app.handle_key(key(KeyCode::Char('b')));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.confirmed, 1, "the first Enter only asks");
        assert_eq!(app.screen, Screen::Backups);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.screen, Screen::Status, "the second Enter does it");
        let notice = app.notice.clone().unwrap_or_default();
        assert!(notice.contains("20260501T090000Z"), "{notice}");
        assert!(
            notice.contains("20260601T120000Z"),
            "the stack before it is named"
        );
        // The backup of the stack as it was is in the folder too.
        assert!(!app.backups.entries.is_empty());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn escape_or_a_moved_selection_forgets_the_first_enter() {
        let (mut app, folder) = app_with_a_backup();
        app.handle_key(key(KeyCode::Char('b')));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.confirmed, 1);
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.confirmed, 0);
        assert_eq!(app.screen, Screen::Status);
        app.handle_key(key(KeyCode::Char('b')));
        assert_eq!(app.confirmed, 0, "opening it again asks again");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn enter_on_an_empty_backup_folder_changes_nothing() {
        let mut app = App::new(
            Box::new(FakeSystem::default()),
            Box::new(FakeDocker::default()),
            PathBuf::from("/opt/yerly-xl"),
        );
        app.backup_dir = std::env::temp_dir().join("harbor-app-no-backups-here");
        app.handle_key(key(KeyCode::Char('b')));
        assert!(app.backups.is_empty());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.confirmed, 0);
        assert_eq!(app.screen, Screen::Backups);
    }

    fn temp_install() -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "harbor-tonight-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("install folder");
        let mut app = App::new(
            Box::new(FakeSystem::default()),
            Box::new(FakeDocker::default()),
            dir.clone(),
        );
        app.ready_version = Some("26.11.5".into());
        app.installed_release = "26.11.4".into();
        app.screen = Screen::Update;
        (app, dir)
    }

    #[test]
    fn enter_schedules_tonight_and_i_cancels_until_it_starts() {
        let (mut app, dir) = temp_install();
        app.handle_key(key(KeyCode::Esc));
        assert!(app.tonight.is_none(), "escape does not schedule");
        app.handle_key(key(KeyCode::Enter));
        let tonight = home::load_tonight(&dir).expect("the schedule is a file");
        assert_eq!(tonight.version, "26.11.5");
        assert_eq!(tonight.at, "03:00");
        assert!(!tonight.started);
        assert!(app.tonight.is_some());
        app.screen = Screen::Status;
        app.handle_key(key(KeyCode::Char('i')));
        assert!(app.tonight.is_none());
        assert!(home::load_tonight(&dir).is_none());
        assert_ne!(app.screen, Screen::Wizard, "cancel is not the wizard");
        app.tonight = Some(Tonight {
            version: "26.11.5".into(),
            at: "03:00".into(),
            started: true,
        });
        app.handle_key(key(KeyCode::Char('i')));
        assert!(app.tonight.as_ref().is_some_and(|night| night.started));
        assert_ne!(app.screen, Screen::Wizard);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn z_schedules_and_e_installs_now_without_removing_rollback() {
        let (mut app, dir) = temp_install();
        app.handle_key(key(KeyCode::Char('z')));
        assert!(home::load_tonight(&dir).is_some());
        app.handle_key(key(KeyCode::Char('e')));
        let notice = app.notice.clone().unwrap_or_default();
        assert!(notice.contains("xlarge rollback"), "{notice}");
        assert!(!notice.contains("rollback durur"), "{notice}");
        assert!(app.install_accepted);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_doctor_fix_is_a_plan_and_runs_only_on_yes() {
        let mut app = app();
        app.wizard.set_language(Language::Tr);
        app.extras.defender_scans_data = true;
        app.extras.data_dir = r"C:\ProgramData\xlarge\data".into();
        app.examine();
        app.screen = Screen::Doctor;
        app.selected = 0;
        app.handle_key(key(KeyCode::Char('f')));
        let plan = app.plan.clone().expect("the plan is open");
        let offer = plan.offer("doctor", "same");
        assert_eq!(offer.steps, plan.steps);
        assert!(
            plan.steps
                .iter()
                .any(|step| step.contains("Add-MpPreference"))
        );
        assert!(app.applied.is_empty());
        app.handle_key(key(KeyCode::Esc));
        assert!(app.plan.is_none());
        assert_eq!(app.screen, Screen::Doctor);
        assert!(app.applied.is_empty(), "escape does not apply");
        app.handle_key(key(KeyCode::Char('f')));
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.applied, vec!["defender".to_string()]);
        assert!(app.plan.is_none());
    }
}
