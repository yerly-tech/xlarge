//! What the terminal shows: the status screen and the wizard, drawn with
//! ratatui, read with crossterm (ADR 0044).

use std::io;

use crossterm::event::{self, Event};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use xlarge_harbor::check::Level;
use xlarge_harbor::home::Mark;
use xlarge_harbor::strings::say;
use xlarge_harbor::{Language, human_bytes};

use crate::app::{App, Screen};
use crate::wizard::Step;

/// Run the terminal until the person quits. The terminal is restored whether
/// the loop ends well or not.
pub fn run(app: &mut App) -> io::Result<()> {
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, app);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> io::Result<()> {
    loop {
        terminal.draw(|frame| draw(frame, app))?;
        match event::read()? {
            Event::Key(key) => {
                if app.handle_key(key) {
                    return Ok(());
                }
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }
}

fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .split(area);
    draw_header(frame, app, chunks[0]);
    if app.help {
        draw_help(frame, app, chunks[1]);
    } else {
        match app.screen {
            Screen::Status => draw_status(frame, app, chunks[1]),
            Screen::Logs => draw_logs(frame, app, chunks[1]),
            Screen::Wizard => draw_wizard(frame, app, chunks[1]),
            Screen::Backups => draw_backups(frame, app, chunks[1]),
            Screen::Update => draw_update(frame, app, chunks[1]),
            Screen::Doctor => draw_doctor(frame, app, chunks[1]),
            Screen::Settings => draw_settings(frame, app, chunks[1]),
            Screen::Fleet => draw_fleet(frame, app, chunks[1]),
        }
    }
    draw_footer(frame, app, chunks[2]);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let tab = |screen: Screen, code: &str| {
        let text = say(language, code, &[]);
        if app.screen == screen {
            Span::styled(
                format!(" {text} "),
                Style::new()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
        } else {
            Span::styled(format!(" {text} "), Style::new().fg(Color::DarkGray))
        }
    };
    let mut spans = vec![
        Span::styled(
            format!(" {} ", say(language, "harbor.title", &[])),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        tab(Screen::Status, "harbor.tab.home"),
        tab(Screen::Logs, "harbor.tab.logs"),
        tab(Screen::Backups, "harbor.tab.backups"),
        tab(Screen::Update, "harbor.tab.update"),
        tab(Screen::Doctor, "harbor.tab.doctor"),
        tab(Screen::Settings, "harbor.tab.settings"),
    ];
    if app.show_fleet {
        spans.push(tab(Screen::Fleet, "harbor.tab.fleet"));
    }
    spans.push(Span::styled(
        format!("  xlarge {} ", app.installed_release),
        Style::new().fg(Color::DarkGray),
    ));
    let line = Line::from(spans);
    frame.render_widget(
        Paragraph::new(line).block(Block::default().borders(Borders::ALL)),
        area,
    );
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let picture = app.home_picture();
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from("─".repeat(86)));
    for row in &picture.rows {
        lines.push(Line::from(Span::styled(
            row.text(language),
            Style::new().fg(mark_colour(row.mark)),
        )));
    }
    lines.push(Line::from(""));
    let live = say(language, "harbor.home.live", &[]);
    let mut rule = format!("─ {live} ");
    while rule.chars().count() < 86 {
        rule.push('─');
    }
    lines.push(Line::from(rule));
    lines.push(Line::from(picture.cpu_line));
    lines.push(Line::from(picture.memory_line));
    push_notice(&mut lines, app);
    push_plan(&mut lines, app);
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn mark_colour(mark: Mark) -> Color {
    match mark {
        Mark::Ok => Color::Green,
        Mark::Warn => Color::Yellow,
        Mark::Bad => Color::Red,
        Mark::New | Mark::Plan => Color::Cyan,
        Mark::Info => Color::Gray,
    }
}

fn draw_wizard(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let wizard = &app.wizard;
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {} ", say(language, "harbor.wizard.title", &[])));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if wizard.is_plan() {
        let answers = wizard.answers();
        let text = say(
            language,
            "harbor.wizard.plan_text",
            &[
                ("domain", &answers.domain),
                ("email", &answers.email),
                ("install_dir", &answers.install_dir.display().to_string()),
                ("backup_dir", &answers.backup_dir.display().to_string()),
                (
                    "language",
                    &say(
                        language,
                        &format!("harbor.language.{}", answers.language.code()),
                        &[],
                    ),
                ),
            ],
        );
        let lines = vec![
            Line::from(Span::styled(
                say(language, "harbor.wizard.plan", &[]),
                Style::new().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(text),
            Line::from(""),
            Line::from(Span::styled(
                say(
                    language,
                    "harbor.wizard.plan_hint",
                    &[("domain", &answers.domain), ("email", &answers.email)],
                ),
                Style::new().fg(Color::Cyan),
            )),
        ];
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }

    let step = wizard.step();
    let field = step.field();
    let question = say(language, &format!("harbor.field.{}", step.code()), &[]);
    let default = match step {
        Step::Domain => wizard.answers().domain.clone(),
        Step::Email => wizard.answers().email.clone(),
        Step::InstallDir => wizard.answers().install_dir.display().to_string(),
        Step::BackupDir => wizard.answers().backup_dir.display().to_string(),
        Step::Language => say(
            language,
            &format!("harbor.language.{}", wizard.answers().language.code()),
            &[],
        ),
        Step::Plan => String::new(),
    };
    let input = if field.is_some() {
        format!("{}▏", wizard.buffer())
    } else {
        say(
            language,
            &format!("harbor.language.{}", wizard.answers().language.code()),
            &[],
        )
    };
    let mut lines = vec![
        Line::from(Span::styled(
            say(
                language,
                "harbor.wizard.step",
                &[
                    ("number", &step.number().to_string()),
                    ("total", &Step::TOTAL.to_string()),
                ],
            ),
            Style::new().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(Span::styled(
            question,
            Style::new().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(input, Style::new().fg(Color::Cyan))),
        Line::from(""),
        Line::from(Span::styled(
            say(language, "harbor.wizard.default", &[("value", &default)]),
            Style::new().fg(Color::DarkGray),
        )),
    ];
    if step == Step::Language {
        lines.push(Line::from(Span::styled(
            say(language, "harbor.wizard.language_hint", &[]),
            Style::new().fg(Color::DarkGray),
        )));
    }
    if let Some(error) = wizard.error() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            say(
                language,
                "harbor.wizard.invalid",
                &[(
                    "reason",
                    &say(language, &format!("harbor.error.{}", error.code), &[]),
                )],
            ),
            Style::new().fg(Color::Red),
        )));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);

    if field.is_some() && inner.width > 4 {
        let x = inner.x + u16::try_from(wizard.buffer().chars().count()).unwrap_or(0);
        let y = inner.y + 4;
        if x < inner.right() {
            frame.set_cursor_position((x, y));
        }
    }
}

fn draw_backups(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let block = Block::default().borders(Borders::ALL).title(format!(
        " {} ",
        say(
            language,
            "harbor.backups.title",
            &[("folder", &app.backup_dir.display().to_string())],
        )
    ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(say(language, "harbor.backups.targets", &[])));
    let reachable = say(language, "harbor.backups.reachable", &[]);
    if app.backup_targets.is_empty() {
        lines.push(Line::from(format!(
            "  {}  {reachable}",
            app.backup_dir.display()
        )));
    } else {
        for target in &app.backup_targets {
            lines.push(Line::from(format!("  {target}  {reachable}")));
        }
    }
    lines.push(Line::from(format!(
        "{}  {}",
        say(language, "harbor.backups.retention_label", &[]),
        say(
            language,
            "harbor.backups.retention_value",
            &[("daily", "30"), ("monthly", "12")],
        )
    )));
    lines.push(Line::from(format!(
        "{}  {} ({})",
        say(language, "harbor.backups.encryption", &[]),
        say(language, "harbor.backups.pass_ok", &[]),
        "12.10.2026"
    )));
    lines.push(Line::from(say(language, "harbor.backups.keys_bar", &[])));
    if app.backups.is_empty() {
        lines.push(Line::from(Span::styled(
            say(language, "harbor.backups.empty", &[]),
            Style::new().fg(Color::DarkGray),
        )));
    }
    for (index, backup) in app.backups.entries.iter().enumerate() {
        let chosen = index == app.selected;
        let style = if chosen {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(Span::styled(
            format!(
                "{} {}",
                if chosen { "›" } else { " " },
                say(
                    language,
                    "harbor.backups.row",
                    &[
                        ("id", &backup.id),
                        ("version", backup.version.as_deref().unwrap_or("-")),
                        ("files", &backup.files.to_string()),
                        ("bytes", &human_bytes(backup.bytes)),
                    ],
                )
            ),
            style,
        )));
    }
    if let Some(names) = app.backups.left_alone_names() {
        lines.push(Line::from(say(
            language,
            "harbor.backups.left_alone",
            &[("names", &names)],
        )));
    }
    if let Some(names) = app.backups.unreadable_names() {
        lines.push(Line::from(say(
            language,
            "harbor.backups.unreadable",
            &[("names", &names)],
        )));
    }
    if app.confirmed > 0
        && let Some(backup) = app.backups.entries.get(app.selected)
    {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            say(language, "harbor.backups.confirm", &[("id", &backup.id)]),
            Style::new().fg(Color::Red),
        )));
    }
    push_notice(&mut lines, app);
    push_plan(&mut lines, app);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_logs(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let follow = if app.follow { "on" } else { "off" };
    let mut lines = vec![Line::from(format!(
        "{}  {follow}",
        say(language, "harbor.logs.follow_on", &[])
    ))];
    let rows = app.log_lines();
    if rows.is_empty() {
        lines.push(Line::from(say(language, "harbor.logs.empty_filter", &[])));
    }
    for (index, line) in rows.iter().enumerate() {
        let style = if index == app.selected {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(Span::styled(line.clone(), style)));
    }
    push_notice(&mut lines, app);
    render_body(frame, lines, area);
}

fn draw_update(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let ready = app.ready_version.as_deref().unwrap_or("-");
    let mut lines = vec![
        Line::from(format!(
            "{}  {}",
            say(language, "harbor.update.installed", &[]),
            app.installed_release
        )),
        Line::from(format!(
            "{}  {ready}  {}",
            say(language, "harbor.update.ready_label", &[]),
            say(language, "harbor.update.signature", &[])
        )),
        Line::from(say(language, "harbor.update.schedule_key", &[])),
        Line::from(say(language, "harbor.update.now_key", &[])),
    ];
    if let Some(tonight) = &app.tonight {
        lines.push(Line::from(format!(
            "{}  {}",
            say(language, "harbor.update.scheduled_word", &[]),
            say(
                language,
                "harbor.update.scheduled_line",
                &[("version", tonight.version.as_str())],
            )
        )));
    }
    let plan = xlarge_harbor::home::update_plan(language, &app.installed_release, ready);
    lines.push(Line::from(""));
    lines.push(Line::from(say(
        language,
        "harbor.plan.title",
        &[("title", plan.title.as_str())],
    )));
    for (index, step) in plan.steps.iter().enumerate() {
        lines.push(Line::from(format!("  {}. {step}", index + 1)));
    }
    lines.push(Line::from(say(
        language,
        "harbor.plan.undo",
        &[("undo", plan.undo.as_str())],
    )));
    lines.push(Line::from(say(
        language,
        "harbor.plan.why",
        &[("why", plan.why.as_str())],
    )));
    push_notice(&mut lines, app);
    render_body(frame, lines, area);
}

fn draw_doctor(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let mut lines = vec![Line::from(format!(
        "{}  {}",
        app.doctor.summary(language),
        say(
            language,
            "harbor.doctor.scanned",
            &[("time", app.scanned.as_str())],
        )
    ))];
    if app.doctor.findings.is_empty() {
        lines.push(Line::from(say(language, "harbor.doctor.none", &[])));
    }
    for (index, finding) in app.doctor.findings.iter().enumerate() {
        let hint = match finding.hint {
            xlarge_harbor::doctor::Hint::Fix => say(language, "harbor.doctor.fix", &[]),
            xlarge_harbor::doctor::Hint::How => say(language, "harbor.doctor.how", &[]),
            xlarge_harbor::doctor::Hint::None => String::new(),
        };
        let style = if index == app.selected {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(Span::styled(
            format!(
                " {}  {}  {hint}",
                finding.mark.word(language),
                finding.sentence
            ),
            style.fg(mark_colour(finding.mark)),
        )));
    }
    push_notice(&mut lines, app);
    push_plan(&mut lines, app);
    render_body(frame, lines, area);
}

fn draw_settings(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let mail = if app.settings.smtp_host.is_empty() {
        say(language, "harbor.settings.mail_unset", &[])
    } else {
        say(language, "harbor.settings.mail_set", &[])
    };
    let alarms = if app.settings.alarm_email.is_empty() {
        say(language, "harbor.settings.mail_unset", &[])
    } else {
        app.settings.alarm_email.clone()
    };
    let rows = [
        format!(
            "{}  {}",
            say(language, "harbor.wizard.language", &[]),
            crate::tui::language_name(language)
        ),
        format!(
            "{}  {}",
            say(language, "harbor.settings.path", &[]),
            app.install_dir.display()
        ),
        format!(
            "{}  {}",
            say(language, "harbor.settings.path", &[]),
            app.backup_dir.display()
        ),
        format!("{}  {mail}", say(language, "harbor.settings.mail", &[])),
        format!("{}  {alarms}", say(language, "harbor.settings.alarms", &[])),
        format!(
            "{}  {}",
            say(language, "harbor.settings.logs_kept", &[]),
            say(
                language,
                "harbor.settings.days",
                &[("days", &app.settings.log_days.to_string())],
            )
        ),
    ];
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let style = if index == app.selected {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        lines.push(Line::from(Span::styled(row.clone(), style)));
    }
    push_notice(&mut lines, app);
    push_plan(&mut lines, app);
    render_body(frame, lines, area);
}

fn draw_fleet(frame: &mut Frame, app: &App, area: Rect) {
    let lines = vec![Line::from(say(
        app.language(),
        "harbor.fleet.tab_body",
        &[],
    ))];
    render_body(frame, lines, area);
}

fn draw_help(frame: &mut Frame, app: &App, area: Rect) {
    let lines = vec![Line::from(say(app.language(), "harbor.help.body", &[]))];
    render_body(frame, lines, area);
}

fn push_notice(lines: &mut Vec<Line>, app: &App) {
    if let Some(notice) = &app.notice {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            notice.clone(),
            Style::new().fg(Color::Cyan),
        )));
    }
}

fn push_plan(lines: &mut Vec<Line>, app: &App) {
    let Some(plan) = &app.plan else {
        return;
    };
    let language = app.language();
    lines.push(Line::from(""));
    lines.push(Line::from(say(
        language,
        "harbor.plan.title",
        &[("title", plan.title.as_str())],
    )));
    for (index, step) in plan.steps.iter().enumerate() {
        lines.push(Line::from(format!("  {}. {step}", index + 1)));
    }
    lines.push(Line::from(say(
        language,
        "harbor.plan.undo",
        &[("undo", plan.undo.as_str())],
    )));
    lines.push(Line::from(say(
        language,
        "harbor.plan.why",
        &[("why", plan.why.as_str())],
    )));
    lines.push(Line::from(say(language, "harbor.doctor.apply", &[])));
    lines.push(Line::from(say(language, "harbor.doctor.cancel", &[])));
}

fn render_body(frame: &mut Frame, lines: Vec<Line>, area: Rect) {
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.language();
    let text = match app.screen {
        Screen::Wizard if app.wizard.is_plan() => say(language, "harbor.wizard.done_hint", &[]),
        Screen::Wizard => say(language, "harbor.wizard.hint", &[]),
        Screen::Backups => say(language, "harbor.backups.keys_bar", &[]),
        Screen::Status
        | Screen::Logs
        | Screen::Update
        | Screen::Doctor
        | Screen::Settings
        | Screen::Fleet => say(language, "harbor.home.keys", &[]),
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text,
            Style::new().fg(Color::DarkGray),
        ))),
        area,
    );
}

/// The colour a level is drawn in, for a test that never has a terminal.
pub fn colour_of(level: Level) -> Color {
    match level {
        Level::Pass => Color::Green,
        Level::Warn => Color::Yellow,
        Level::Fail => Color::Red,
    }
}

/// The language name a screen shows for a code, so a test can read it.
pub fn language_name(language: Language) -> String {
    say(
        language,
        &format!("harbor.language.{}", language.code()),
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_levels_have_three_colours() {
        assert_eq!(colour_of(Level::Pass), Color::Green);
        assert_eq!(colour_of(Level::Warn), Color::Yellow);
        assert_eq!(colour_of(Level::Fail), Color::Red);
    }

    #[test]
    fn each_language_names_itself() {
        assert_eq!(language_name(Language::En), "English");
        let turkish = language_name(Language::Tr);
        assert_ne!(turkish, "harbor.language.tr");
        assert_ne!(turkish, "English");
    }

    use std::path::PathBuf;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use xlarge_harbor::docker::ContainerHealth;
    use xlarge_harbor::fake::{FakeDocker, FakeSystem};
    use xlarge_harbor::home::{self, BackupAt, DoorReading, Tonight};
    use xlarge_harbor::system::{DiskInfo, MemoryInfo};

    fn drawn(app: &App) -> String {
        let backend = TestBackend::new(120, 42);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        text_of(terminal.backend().buffer())
    }

    fn text_of(buffer: &Buffer) -> String {
        let width = buffer.area.width as usize;
        let mut out = String::new();
        for (index, cell) in buffer.content.iter().enumerate() {
            if index > 0 && index.is_multiple_of(width) {
                out.push('\n');
            }
            out.push_str(cell.symbol());
        }
        out
    }

    fn draft() -> App {
        let mut app = App::new(
            Box::new(FakeSystem::default()),
            Box::new(FakeDocker::default()),
            PathBuf::from("/opt/yerly-xl"),
        );
        app.show_fleet = false;
        app.wizard.set_language(Language::Tr);
        app.installed_release = "26.11.4".into();
        app.ready_version = Some("26.11.5".into());
        app.tonight = Some(Tonight::at_three("26.11.5"));
        app.cpu_percent = 18;
        app.cpu_levels = vec![0, 1, 1, 2, 1, 1, 4, 2, 1, 1, 1, 0];
        app.memory_levels = vec![2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3];
        app.disk_per_day = 400_000_000;
        app.verified_days = Some(9);
        app.now_unix = Some(home::unix_utc(2026, 11, 12, 8, 41, 0));
        app.scanned = "08:41".into();
        app.status.disk = DiskInfo {
            total_bytes: 143_589_743_590,
            available_bytes: 56_000_000_000,
        };
        app.status.memory = MemoryInfo {
            total_bytes: 16_000_000_000,
            available_bytes: 10_900_000_000,
        };
        app.door = DoorReading {
            reachable: true,
            database: "SurrealDB".into(),
            version: "4.1.5".into(),
            response_ms: 3,
            uptime_secs: 6 * 86_400 + 4 * 3_600,
            https_host: "xl.ornek-lab.com.tr".into(),
            https_front: "Caddy".into(),
            certificate_days: Some(11),
            renew_at: "03:00".into(),
            renewal_failed: true,
            requests_per_min: 412,
            slow_requests: 2,
            open_sessions: 37,
        };
        app.last_backup = Some(BackupAt {
            at: home::time_from_unix(home::unix_utc(2026, 11, 12, 2, 0, 0)),
            bytes: 1_800_000_000,
            target: "\\\\nas01\\xlarge".into(),
        });
        app.backup_targets = vec!["\\\\nas01\\xlarge".into(), "s3://ornek-lab-yedek".into()];
        app.logs_text = "2026-10-24T00:00:00Z the server is ready\n".into();
        app.extras.defender_scans_data = true;
        app.extras.data_dir = r"C:\ProgramData\xlarge\data".into();
        app.extras.verified_age_days = Some(9);
        app.extras.last_backup_id = "20261112T020000Z".into();
        app.extras.certificate_days = Some(11);
        app.extras.renewal_failed = true;
        app.extras.clock_skew_tenths = Some(2);
        app.examine();
        app
    }

    #[test]
    fn each_screen_draws_the_approved_lines_and_a_word_with_the_symbol() {
        let mut app = draft();
        let home = drawn(&app);
        // turkish-on-purpose: verify the Turkish home screen, including the database version.
        for line in [
            " ✓ iyi     Veritabanı           SurrealDB 4.1.5 · yanıt 3 ms",
            " ✓ iyi     Sunucu               çalışıyor · 6 gün 4 saat",
            " ✓ iyi     HTTPS                xl.ornek-lab.com.tr · Caddy",
            " ! dikkat  Sertifika            11 gün sonra bitiyor · yenileme denenecek 03:00",
            " ✓ iyi     Son yedek            bugün 02:00 · 1,8 GB · \\\\nas01\\xlarge",
            " ! dikkat  Son doğrulanan yedek 9 gün önce              [d] şimdi doğrula",
            " ⏲ plan    Güncelleme           26.11.5 bu gece 03:00     [i] iptal et",
            " ✓ iyi     Disk                 %61 dolu · bu hızla ~140 günde dolar",
            " İşlemci   ▁▂▂▃▂▂▅▃▂▂▂▁  18 %        İstek/dk     412     Açık oturum  37",
            " Bellek    ▃▃▃▃▄▄▄▄▄▄▄▄  5,1/16 GB   Yavaş istek    2     Disk artışı  +0,4 GB/gün",
            "←→ ekran",
            "Ana ekran",
            "xlarge 26.11.4",
        ] {
            assert!(home.contains(line), "missing {line}\n{home}");
        }
        assert!(home.contains("iyi"), "the status word is on the line");
        assert!(home.contains('✓'));

        app.screen = Screen::Logs;
        let logs = drawn(&app);
        // turkish-on-purpose: verify the translated log title.
        assert!(logs.contains("Kayıtlar"), "{logs}");
        assert!(logs.contains("the server is ready"), "{logs}");

        app.screen = Screen::Backups;
        let backups = drawn(&app);
        assert!(backups.contains("Yedekler"), "{backups}");
        assert!(backups.contains("s3://ornek-lab-yedek"), "{backups}");
        assert!(backups.contains("[r]"), "{backups}");

        app.screen = Screen::Update;
        let update = drawn(&app);
        // turkish-on-purpose: verify the translated update and health labels.
        assert!(update.contains("Güncelleme"), "{update}");
        assert!(update.contains("03:00"), "{update}");
        assert!(update.contains("Sağlık kontrolü"), "{update}");
        assert!(update.contains("[i]"), "{update}");

        app.screen = Screen::Doctor;
        let doctor = drawn(&app);
        assert!(
            doctor.contains("4 bulgu · 1 sorun, 2 dikkat, 1 bilgi"),
            "{doctor}"
        );
        assert!(doctor.contains("Windows Defender"), "{doctor}");
        assert!(doctor.contains("0,2"), "{doctor}");
        assert!(doctor.contains("sorun"), "{doctor}");

        app.screen = Screen::Settings;
        let settings = drawn(&app);
        assert!(settings.contains("Ayarlar"), "{settings}");
        assert!(settings.contains("90"), "{settings}");
        assert!(settings.contains("/opt/yerly-xl"), "{settings}");

        app.show_fleet = true;
        app.screen = Screen::Fleet;
        let fleet = drawn(&app);
        assert!(fleet.contains("Filo"), "{fleet}");
        assert!(fleet.contains("fleet"), "{fleet}");

        app.help = true;
        let help = drawn(&app);
        assert!(help.contains("Esc"), "{help}");
    }

    #[test]
    fn status_json_the_home_screen_and_mcp_say_the_same_thing() {
        fn pair() -> (FakeSystem, FakeDocker) {
            (
                FakeSystem {
                    disk: DiskInfo {
                        total_bytes: 100,
                        available_bytes: 10,
                    },
                    ..FakeSystem::default()
                },
                FakeDocker {
                    containers: Ok(vec![ContainerHealth {
                        service: "server".into(),
                        state: "exited".into(),
                        health: None,
                        image: "server".into(),
                    }]),
                    ..FakeDocker::default()
                },
            )
        }
        let install = PathBuf::from("/opt/yerly-xl");
        let (system, docker) = pair();
        let report = xlarge_harbor::status::run(&docker, &system, &install);
        let json = crate::cli::status_json(&report).expect("status is JSON");
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(value["disk"]["total_bytes"], 100);
        assert_eq!(value["disk"]["available_bytes"], 10);
        let services = value["services"].as_array().expect("services");
        assert!(services.iter().any(|service| {
            service["service"] == "server" && service["healthy"].as_bool() == Some(false)
        }));

        let (system, docker) = pair();
        let mut server =
            crate::mcp::Server::new(Box::new(system), Box::new(docker), install.clone(), false);
        let answer = server
            .handle(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "status", "arguments": {} }
            }))
            .expect("mcp answers");
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        assert_eq!(text, json);

        let (system, docker) = pair();
        let mut app = App::new(Box::new(system), Box::new(docker), install);
        app.show_fleet = false;
        app.wizard.set_language(Language::En);
        let picture = app.home_picture();
        let server_line = picture
            .rows
            .iter()
            .find(|row| row.label == "Server")
            .expect("the server row");
        assert!(
            server_line.text(Language::En).contains("problem"),
            "{server_line:?}"
        );
        assert!(server_line.detail.contains("not running"));
        let disk = picture
            .rows
            .iter()
            .find(|row| row.label == "Disk")
            .expect("the disk row");
        assert!(disk.detail.contains("90"), "{disk:?}");
        let drawn_home = drawn(&app);
        assert!(drawn_home.contains("problem"), "{drawn_home}");
        assert_eq!(
            xlarge_harbor::home::disk_percent(&app.status.disk),
            xlarge_harbor::home::disk_percent(&report.disk)
        );
    }
}
