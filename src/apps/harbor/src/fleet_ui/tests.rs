use super::*;
use crossterm::event::KeyEventState;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use xlarge_harbor::Fake;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press_of(kind: KeyEventKind, code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind,
        state: KeyEventState::NONE,
    }
}

fn status(healthy: bool) -> Value {
    json!({
        "harbor": xlarge_harbor::VERSION,
        "install_dir": "/opt/yerly-xl",
        "services": [{
            "service": "server",
            "state": if healthy { "running" } else { "exited" },
            "health": if healthy { "healthy" } else { "unhealthy" },
            "image": "server",
            "healthy": healthy
        }],
        "disk": {"total_bytes": 100, "available_bytes": 50},
        "memory": {"total_bytes": 8, "available_bytes": 4},
        "error": null
    })
}

fn backups() -> Value {
    json!({
        "folder": "/var/backups/yerly-xl",
        "entries": [],
        "harbor": xlarge_harbor::VERSION
    })
}

fn logs() -> Value {
    json!({
        "service": "server",
        "logs": "the server is ready\n",
        "harbor": xlarge_harbor::VERSION
    })
}

fn answering(status: Value, backups: Value, logs: Value) -> Arc<Fake> {
    let mut answers = BTreeMap::new();
    answers.insert("status".to_string(), status);
    answers.insert("backup_list".to_string(), backups);
    answers.insert("logs".to_string(), logs);
    Arc::new(Fake::replaying(answers))
}

/// A red server and one that does not answer, each behind a fake transport.
fn sample() -> (FleetUi, Arc<Fake>, Arc<Fake>) {
    let red = answering(status(false), backups(), logs());
    let down = Arc::new(Fake::replaying(BTreeMap::new()));
    let servers = vec![
        Server::new("redlab", "redlab"),
        Server::new("downhost", "downhost"),
    ];
    let transports: Vec<Arc<dyn Transport + Send + Sync>> = vec![
        Arc::clone(&red) as Arc<dyn Transport + Send + Sync>,
        Arc::clone(&down) as Arc<dyn Transport + Send + Sync>,
    ];
    let ui = FleetUi::new(Language::En, servers, transports, Thresholds::default());
    (ui, red, down)
}

fn drawn(ui: &FleetUi) -> Buffer {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal.draw(|frame| draw(frame, ui)).expect("draw");
    terminal.backend().buffer().clone()
}

fn text_of(buffer: &Buffer) -> String {
    let width = buffer.area.width;
    let mut out = String::new();
    for (index, cell) in buffer.content.iter().enumerate() {
        if index > 0 && index % width as usize == 0 {
            out.push('\n');
        }
        out.push_str(cell.symbol());
    }
    out
}

fn fg_of(buffer: &Buffer, word: &str) -> Option<Color> {
    let width = buffer.area.width;
    for y in 0..buffer.area.height {
        let mut row = String::new();
        let mut starts = Vec::new();
        for x in 0..width {
            starts.push((row.len(), x));
            row.push_str(buffer[(x, y)].symbol());
        }
        if let Some(found) = row.find(word) {
            let x = starts
                .iter()
                .rev()
                .find(|(byte, _)| *byte <= found)
                .map(|(_, x)| *x)
                .expect("a cell");
            return Some(buffer[(x, y)].fg);
        }
    }
    None
}

#[test]
fn a_red_row_is_red_and_an_unreachable_row_says_so() {
    let (mut ui, _, _) = sample();
    let buffer = drawn(&ui);
    let text = text_of(&buffer);
    assert!(text.contains("redlab"), "{text}");
    assert!(text.contains("downhost"), "{text}");
    assert!(text.contains("unreachable"), "{text}");
    assert_eq!(fg_of(&buffer, "redlab"), Some(Color::Red));
    assert_eq!(fg_of(&buffer, "downhost"), Some(Color::Yellow));
    ui.handle_key(press(KeyCode::Char(' ')));
    let marked = text_of(&drawn(&ui));
    assert!(marked.contains('*'), "{marked}");
}

#[test]
fn enter_opens_the_server_and_escape_comes_back() {
    let (mut ui, red, down) = sample();
    let before = red
        .calls()
        .iter()
        .filter(|(action, _)| action == "status")
        .count();
    let down_before = down.calls().len();
    ui.handle_key(press(KeyCode::Enter));
    let text = text_of(&drawn(&ui));
    assert!(text.contains("Not healthy"), "{text}");
    assert!(!text.contains("downhost"), "{text}");
    assert!(
        red.calls()
            .iter()
            .filter(|(action, _)| action == "status")
            .count()
            > before
    );
    assert_eq!(
        down.calls().len(),
        down_before,
        "an unreachable server is not opened"
    );
    ui.handle_key(press(KeyCode::Esc));
    let back = text_of(&drawn(&ui));
    assert!(back.contains("redlab"), "{back}");
    assert!(back.contains("downhost"), "{back}");
    assert!(!back.contains("Not healthy"), "{back}");
}

#[test]
fn slash_filters_the_list_to_the_typed_name() {
    let (mut ui, _, _) = sample();
    ui.handle_key(press(KeyCode::Char('/')));
    for character in ['d', 'o', 'w', 'n'] {
        ui.handle_key(press(KeyCode::Char(character)));
    }
    let text = text_of(&drawn(&ui));
    assert!(text.contains("downhost"), "{text}");
    assert!(!text.contains("redlab"), "{text}");
    ui.handle_key(press(KeyCode::Esc));
    let all = text_of(&drawn(&ui));
    assert!(all.contains("redlab") && all.contains("downhost"), "{all}");
}

#[test]
fn f_pauses_the_live_log() {
    let (mut ui, red, _) = sample();
    ui.handle_key(press(KeyCode::Char(':')));
    for character in ['l', 'o', 'g', 's'] {
        ui.handle_key(press(KeyCode::Char(character)));
    }
    ui.handle_key(press(KeyCode::Enter));
    assert!(
        red.calls()
            .iter()
            .any(|(action, args)| action == "logs" && args == &["server".to_string()])
    );
    let open = text_of(&drawn(&ui));
    assert!(open.contains("the server is ready"), "{open}");
    assert!(open.contains("following"), "{open}");
    ui.stream
        .as_ref()
        .expect("a stream")
        .push("after the pause\n");
    ui.handle_key(press(KeyCode::Char('f')));
    ui.tick();
    let paused = text_of(&drawn(&ui));
    assert!(paused.contains("paused"), "{paused}");
    assert!(!paused.contains("after the pause"), "{paused}");
    ui.handle_key(press(KeyCode::Char('f')));
    let live = text_of(&drawn(&ui));
    assert!(live.contains("after the pause"), "{live}");
}

#[test]
fn only_a_press_is_a_key_and_the_help_opens() {
    let (mut ui, _, _) = sample();
    ui.handle_key(press(KeyCode::Char('/')));
    assert!(!ui.handle_key(press_of(KeyEventKind::Release, KeyCode::Char('x'))));
    assert!(!ui.handle_key(press_of(KeyEventKind::Repeat, KeyCode::Char('y'))));
    assert!(ui.filter.is_empty(), "a release is not a letter");
    ui.handle_key(press(KeyCode::Esc));
    ui.handle_key(press(KeyCode::Char('?')));
    let help = text_of(&drawn(&ui));
    assert!(help.contains("later command"), "{help}");
    ui.handle_key(press(KeyCode::Esc));
    let back = text_of(&drawn(&ui));
    assert!(!back.contains("later command"), "{back}");
}

#[test]
fn the_overview_speaks_turkish_at_eighty_by_twenty_four() {
    let (mut ui, _, _) = sample();
    ui.language = Language::Tr;
    let buffer = drawn(&ui);
    assert_eq!(buffer.area.width, 80);
    assert_eq!(buffer.area.height, 24);
    let text = text_of(&buffer);
    let health = say(Language::Tr, "harbor.fleet.column.health", &[]);
    assert_ne!(health, "harbor.fleet.column.health");
    assert!(text.contains(&health), "{text}");
    assert!(text.contains("redlab"), "{text}");
}

#[test]
fn a_long_list_keeps_the_cursor_on_the_eighty_by_twenty_four_screen() {
    let mut servers = Vec::new();
    let mut transports: Vec<Arc<dyn Transport + Send + Sync>> = Vec::new();
    for index in 0..30 {
        let name = format!("lab{index:02}");
        servers.push(Server::new(name, "lab"));
        transports.push(Arc::clone(&answering(status(true), backups(), logs()))
            as Arc<dyn Transport + Send + Sync>);
    }
    let mut ui = FleetUi::new(Language::En, servers, transports, Thresholds::default());
    for _ in 0..29 {
        ui.handle_key(press(KeyCode::Char('j')));
    }
    let text = text_of(&drawn(&ui));
    assert!(text.contains("lab29"), "{text}");
    assert!(!text.contains("lab00"), "the window follows the cursor");
}

#[test]
fn enter_on_an_unreachable_server_stays_on_the_list() {
    let (mut ui, _, _) = sample();
    ui.handle_key(press(KeyCode::Char('j')));
    ui.handle_key(press(KeyCode::Enter));
    assert!(ui.on_overview());
    let text = text_of(&drawn(&ui));
    assert!(text.contains("downhost"), "{text}");
    assert!(text.contains("unreachable"), "{text}");
}

use std::collections::VecDeque;
use std::sync::Mutex;

/// Answers status and backup list from the golden shape, and queues the
/// writes. Each server has its own queue.
struct Steps {
    updates: Mutex<VecDeque<Value>>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl Steps {
    fn new(updates: Vec<Value>) -> Self {
        Self {
            updates: Mutex::new(updates.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn times(&self, action: &str) -> usize {
        self.calls()
            .iter()
            .filter(|(name, _)| name == action)
            .count()
    }
}

impl Transport for Steps {
    fn run(&self, action: &str, args: &[&str]) -> Result<Value, xlarge_harbor::Error> {
        self.calls
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((
                action.to_string(),
                args.iter().map(|arg| (*arg).to_string()).collect(),
            ));
        match action {
            "status" => Ok(status(true)),
            "backup_list" => Ok(backups()),
            "logs" => Ok(logs()),
            "backup" => Ok(json!({
                "id": "20260601T120000Z",
                "harbor": xlarge_harbor::VERSION
            })),
            "restore" => Ok(json!({
                "from": "20260601T120000Z",
                "safety": "20260602T120000Z",
                "harbor": xlarge_harbor::VERSION
            })),
            "update" => self
                .updates
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pop_front()
                .ok_or_else(|| xlarge_harbor::Error::Usage("no update was recorded".into())),
            other => Err(xlarge_harbor::Error::Usage(format!(
                "no answer for {other}"
            ))),
        }
    }
}

struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch() -> Scratch {
    let path = std::env::temp_dir().join(format!(
        "xlarge-fleet-ui-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch");
    Scratch(path)
}

fn type_command(ui: &mut FleetUi, text: &str) {
    ui.handle_key(press(KeyCode::Char(':')));
    for character in text.chars() {
        ui.handle_key(press(KeyCode::Char(character)));
    }
    ui.handle_key(press(KeyCode::Enter));
}

fn updated(rolled_back: bool) -> Value {
    let mut value = json!({
        "from": "0.1.0",
        "to": "0.2.0",
        "rolled_back": rolled_back,
        "harbor": xlarge_harbor::VERSION
    });
    if rolled_back {
        value["detail"] = json!("not healthy: server");
    }
    value
}

#[test]
fn a_rolling_update_pauses_after_the_canary_and_stops_on_the_second() {
    let hold = scratch();
    let canary = Arc::new(Steps::new(vec![updated(false)]));
    let second = Arc::new(Steps::new(vec![updated(true)]));
    let third = Arc::new(Steps::new(Vec::new()));
    let mut first = Server::new("canary", "canary");
    first.canary = true;
    let servers = vec![
        first,
        Server::new("two", "two"),
        Server::new("three", "three"),
    ];
    let transports: Vec<Arc<dyn Transport + Send + Sync>> = vec![
        Arc::clone(&canary) as Arc<dyn Transport + Send + Sync>,
        Arc::clone(&second) as Arc<dyn Transport + Send + Sync>,
        Arc::clone(&third) as Arc<dyn Transport + Send + Sync>,
    ];
    let mut ui = FleetUi::new(Language::Tr, servers, transports, Thresholds::default());
    ui.log_path = Some(hold.0.join("fleet.log"));
    ui.operator = "ada".to_string();
    ui.handle_key(press(KeyCode::Char(' ')));
    ui.handle_key(press(KeyCode::Char('j')));
    ui.handle_key(press(KeyCode::Char(' ')));
    ui.handle_key(press(KeyCode::Char('j')));
    ui.handle_key(press(KeyCode::Char(' ')));
    type_command(&mut ui, "update release.json 0s");
    let plan = text_of(&drawn(&ui));
    assert!(plan.contains("canary, two, three"), "{plan}");
    assert!(plan.contains("kanarya"), "{plan}");
    assert!(plan.contains("beklenir"), "{plan}");
    ui.handle_key(press(KeyCode::Esc));
    assert_eq!(canary.times("update"), 0, "escape leaves the plan unsent");

    ui.language = Language::En;
    type_command(&mut ui, "update release.json 0s");
    ui.handle_key(press(KeyCode::Enter));
    let pausing = text_of(&drawn(&ui));
    assert!(pausing.contains("Pausing"), "{pausing}");
    assert!(pausing.contains("canary"), "{pausing}");
    assert_eq!(canary.times("update"), 1);
    assert_eq!(second.times("update"), 0);
    assert_eq!(third.times("update"), 0);
    ui.handle_key(press(KeyCode::Enter));
    assert_eq!(second.times("update"), 0, "enter does not skip the pause");
    ui.tick();
    assert_eq!(second.times("update"), 1);
    assert_eq!(third.times("update"), 0, "the third server stays untouched");
    let stopped = text_of(&drawn(&ui));
    assert!(
        stopped.contains("not started") || stopped.contains("Stopped"),
        "{stopped}"
    );
    let log = std::fs::read_to_string(hold.0.join("fleet.log")).expect("log");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(lines[0].contains("\"operator\":\"ada\""), "{log}");
    assert!(lines[0].contains("\"server\":\"canary\""), "{log}");
    assert!(lines[0].contains("\"action\":\"update\""), "{log}");
    assert!(lines[0].contains("\"result\":\"ok\""), "{log}");
    assert!(lines[1].contains("\"server\":\"two\""), "{log}");
    assert!(lines[1].contains("not healthy: server"), "{log}");
    assert!(
        !log.contains("\"server\":\"three\""),
        "a server that was not asked has no line: {log}"
    );
}

#[test]
fn a_restore_asks_twice_before_it_is_sent() {
    let hold = scratch();
    let server = Arc::new(Steps::new(Vec::new()));
    let transports: Vec<Arc<dyn Transport + Send + Sync>> =
        vec![Arc::clone(&server) as Arc<dyn Transport + Send + Sync>];
    let mut ui = FleetUi::new(
        Language::En,
        vec![Server::new("lab", "lab")],
        transports,
        Thresholds::default(),
    );
    ui.log_path = Some(hold.0.join("fleet.log"));
    ui.operator = "ada".to_string();
    type_command(&mut ui, "restore 20260601T120000Z");
    assert_eq!(server.times("restore"), 0);
    let plan = text_of(&drawn(&ui));
    assert!(plan.contains("Press enter to run"), "{plan}");
    ui.handle_key(press(KeyCode::Enter));
    assert_eq!(
        server.times("restore"),
        0,
        "the first enter only asks again"
    );
    let again = text_of(&drawn(&ui));
    assert!(again.contains("20260601T120000Z"), "{again}");
    assert!(again.contains("once more"), "{again}");
    ui.handle_key(press(KeyCode::Enter));
    let calls = server.calls();
    assert!(
        calls.iter().any(|(action, args)| {
            action == "restore"
                && args.iter().any(|arg| arg == "--yes")
                && args.iter().any(|arg| arg == "20260601T120000Z")
        }),
        "{calls:?}"
    );
    let log = std::fs::read_to_string(hold.0.join("fleet.log")).expect("log");
    assert!(log.contains("\"action\":\"restore\""), "{log}");
    assert!(log.contains("\"server\":\"lab\""), "{log}");
    assert!(log.contains("\"result\":\"ok\""), "{log}");
}
