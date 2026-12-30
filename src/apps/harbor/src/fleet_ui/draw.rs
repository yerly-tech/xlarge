//! Drawing for the fleet terminal: header, overview table, server screens,
//! help overlay, footer and column formatting.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use xlarge_harbor::fleet::Row;
use xlarge_harbor::strings::say;
use xlarge_harbor::{Language, human_bytes};

use super::{Drill, FleetUi, Input, Pending, Place, Tail};

const NAME: usize = 14;
const VERSION: usize = 11;
const HEALTH: usize = 8;
const DISK: usize = 5;
const BACKUP: usize = 6;
const CERTIFICATE: usize = 6;
const UPDATE: usize = 6;

pub(super) fn draw(frame: &mut Frame, ui: &FleetUi) {
    let area = frame.area();
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .split(area);
    draw_header(frame, ui, chunks[0]);
    if ui.input == Input::Help {
        draw_help(frame, ui, chunks[1]);
    } else {
        match &ui.place {
            Place::Overview => draw_overview(frame, ui, chunks[1]),
            Place::Server {
                screen: Drill::Status,
                ..
            } => draw_status(frame, ui, chunks[1]),
            Place::Server {
                screen: Drill::Logs { service },
                ..
            } => draw_logs(frame, ui, chunks[1], service),
            Place::Server {
                screen: Drill::Backups,
                ..
            } => draw_backups(frame, ui, chunks[1]),
        }
    }
    draw_footer(frame, ui, chunks[2]);
}

fn draw_header(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let language = ui.language;
    let mut spans = vec![Span::styled(
        format!(" {} ", say(language, "harbor.fleet.title", &[])),
        Style::new().add_modifier(Modifier::BOLD),
    )];
    if let Place::Server { name, screen } = &ui.place {
        spans.push(Span::raw(name.clone()));
        spans.push(Span::raw("  "));
        spans.push(tab(
            language,
            "harbor.status",
            matches!(screen, Drill::Status),
        ));
        spans.push(tab(
            language,
            "harbor.logs",
            matches!(screen, Drill::Logs { .. }),
        ));
        spans.push(tab(
            language,
            "harbor.backups",
            matches!(screen, Drill::Backups),
        ));
    } else if !ui.selected.is_empty() {
        spans.push(Span::raw(say(
            language,
            "harbor.fleet.selected",
            &[("count", &ui.selected.len().to_string())],
        )));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).block(Block::default().borders(Borders::ALL)),
        area,
    );
}

fn tab(language: Language, code: &str, on: bool) -> Span<'static> {
    let text = format!(" {} ", say(language, code, &[]));
    if on {
        Span::styled(
            text,
            Style::new()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )
    } else {
        Span::styled(text, Style::new().fg(Color::DarkGray))
    }
}

fn draw_overview(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = vec![Line::from(Span::styled(
        clip(&overview_header(ui.language), inner.width),
        Style::new().add_modifier(Modifier::BOLD),
    ))];
    let visible = ui.visible();
    if ui.rows.is_empty() {
        lines.push(Line::from(say(ui.language, "harbor.fleet.empty", &[])));
    } else if visible.is_empty() {
        lines.push(Line::from(say(ui.language, "harbor.fleet.no_match", &[])));
    }
    let room = inner.height.saturating_sub(1) as usize;
    let room = room.max(1);
    let start = scroll_start(visible.len(), ui.cursor, room);
    // `enumerate` runs before `skip`, so `offset` is the index in the full
    // filtered list, which is what the cursor counts.
    for (offset, index) in visible.iter().enumerate().skip(start).take(room) {
        let row = &ui.rows[*index];
        lines.push(overview_line(
            ui.language,
            row,
            offset == ui.cursor,
            ui.selected.contains(&row.name),
            inner.width,
        ));
    }
    if let Some(notice) = &ui.notice {
        for line in notice.split('\n') {
            lines.push(Line::from(Span::styled(
                clip(line, inner.width),
                Style::new().fg(Color::Yellow),
            )));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn overview_header(language: Language) -> String {
    format!(
        "  {} {} {} {} {} {} {}",
        pad(&say(language, "harbor.fleet.column.name", &[]), NAME),
        pad(&say(language, "harbor.fleet.column.version", &[]), VERSION),
        pad(&say(language, "harbor.fleet.column.health", &[]), HEALTH),
        pad(&say(language, "harbor.fleet.column.disk", &[]), DISK),
        pad(&say(language, "harbor.fleet.column.backup", &[]), BACKUP),
        pad(
            &say(language, "harbor.fleet.column.certificate", &[]),
            CERTIFICATE
        ),
        pad(&say(language, "harbor.fleet.column.update", &[]), UPDATE),
    )
}

fn overview_line(
    language: Language,
    row: &Row,
    cursor: bool,
    selected: bool,
    width: u16,
) -> Line<'static> {
    let mark = format!(
        "{}{}",
        if selected { '*' } else { ' ' },
        if cursor { '›' } else { ' ' }
    );
    let text = if !row.reachable {
        let error = row.error.as_deref().unwrap_or("");
        format!(
            "{mark}{} {}",
            pad(&row.name, NAME),
            say(language, "harbor.fleet.unreachable", &[("error", error)])
        )
    } else {
        let health = match row.health.as_deref() {
            Some("green") => say(language, "harbor.fleet.green", &[]),
            Some(_) => say(language, "harbor.fleet.red_word", &[]),
            None => "-".to_string(),
        };
        let disk = match row.disk_percent {
            Some(percent) => say(
                language,
                "harbor.fleet.percent",
                &[("n", &percent.to_string())],
            ),
            None => "-".to_string(),
        };
        let backup = if row.skew {
            "-".to_string()
        } else if let Some(hours) = row.backup_age_hours {
            say(
                language,
                "harbor.fleet.age_hours",
                &[("n", &hours.to_string())],
            )
        } else if row.backup_missing {
            say(language, "harbor.fleet.backup_none", &[])
        } else {
            "-".to_string()
        };
        let certificate = match row.certificate_days {
            Some(days) => say(
                language,
                "harbor.fleet.age_days",
                &[("n", &days.to_string())],
            ),
            None => "-".to_string(),
        };
        let update = match row.update_waiting_days {
            Some(days) => say(
                language,
                "harbor.fleet.age_days",
                &[("n", &days.to_string())],
            ),
            None => "-".to_string(),
        };
        let mut reasons = String::new();
        if !row.red.is_empty() {
            reasons.push(' ');
            for rule in &row.red {
                reasons.push_str(&say(
                    language,
                    &format!("harbor.fleet.red.{}", rule.as_str()),
                    &[],
                ));
                reasons.push(' ');
            }
        }
        if let Some(note) = &row.note {
            reasons.push_str(note);
        }
        format!(
            "{mark}{} {} {} {} {} {} {}{}",
            pad(&row.name, NAME),
            pad(row.version.as_deref().unwrap_or("-"), VERSION),
            pad(&health, HEALTH),
            pad(&disk, DISK),
            pad(&backup, BACKUP),
            pad(&certificate, CERTIFICATE),
            pad(&update, UPDATE),
            reasons
        )
    };
    let style = if !row.reachable {
        Style::new().fg(Color::Yellow)
    } else if !row.red.is_empty() {
        Style::new().fg(Color::Red)
    } else {
        Style::new()
    };
    Line::from(Span::styled(clip(&text, width), style))
}

fn draw_status(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let language = ui.language;
    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = Vec::new();
    if let Some(report) = &ui.status {
        lines.push(Line::from(Span::styled(
            say(language, "harbor.status.services", &[]),
            Style::new().add_modifier(Modifier::BOLD),
        )));
        if let Some(error) = &report.error {
            lines.push(Line::from(Span::styled(
                say(language, "harbor.status.error", &[("error", error)]),
                Style::new().fg(Color::Red),
            )));
        } else if report.services.is_empty() {
            lines.push(Line::from(say(language, "harbor.status.empty", &[])));
        } else {
            for service in &report.services {
                let colour = if service.healthy {
                    Color::Green
                } else {
                    Color::Red
                };
                let label = say(
                    language,
                    &format!("harbor.service.{}", service.service),
                    &[],
                );
                let health = service.health.as_deref().unwrap_or(&service.state);
                lines.push(Line::from(vec![
                    Span::styled("  ● ", Style::new().fg(colour)),
                    Span::styled(format!("{label:<16}"), Style::new().fg(colour)),
                    Span::raw(format!("{} ({health})", service.state)),
                ]));
            }
            if report.all_healthy() {
                lines.push(Line::from(Span::styled(
                    say(language, "harbor.status.all_healthy", &[]),
                    Style::new().fg(Color::Green),
                )));
            } else {
                let names = report
                    .unhealthy()
                    .iter()
                    .map(|service| service.service.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(Line::from(Span::styled(
                    say(language, "harbor.status.unhealthy", &[("services", &names)]),
                    Style::new().fg(Color::Red),
                )));
            }
        }
        lines.push(Line::from(say(
            language,
            "harbor.status.disk",
            &[
                ("available", &human_bytes(report.disk.available_bytes)),
                ("total", &human_bytes(report.disk.total_bytes)),
            ],
        )));
        lines.push(Line::from(say(
            language,
            "harbor.status.memory",
            &[
                ("available", &human_bytes(report.memory.available_bytes)),
                ("total", &human_bytes(report.memory.total_bytes)),
            ],
        )));
    }
    push_notice(&mut lines, ui);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_logs(frame: &mut Frame, ui: &FleetUi, area: Rect, service: &str) {
    let language = ui.language;
    let state = say(
        language,
        if ui.tail == Tail::Paused {
            "harbor.fleet.paused"
        } else {
            "harbor.fleet.following"
        },
        &[],
    );
    let block = Block::default().borders(Borders::ALL).title(format!(
        " {} ({state}) ",
        say(language, "harbor.logs.title", &[("service", service)])
    ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = Vec::new();
    if ui.logs.trim().is_empty() {
        lines.push(Line::from(say(language, "harbor.logs.empty", &[])));
    } else {
        let room = inner.height as usize;
        let width = inner.width as usize;
        for line in last_lines(&ui.logs, room) {
            lines.push(Line::from(clip(&line, width as u16)));
        }
    }
    push_notice(&mut lines, ui);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_backups(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let language = ui.language;
    let block = Block::default().borders(Borders::ALL).title(format!(
        " {} ",
        say(
            language,
            "harbor.backups.title",
            &[("folder", &ui.backups.folder.display().to_string())]
        )
    ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = Vec::new();
    if ui.backups.is_empty() {
        lines.push(Line::from(say(language, "harbor.backups.empty", &[])));
    }
    for (index, backup) in ui.backups.entries.iter().enumerate() {
        let chosen = index == ui.backup_cursor;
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
    if let Some(names) = ui.backups.left_alone_names() {
        lines.push(Line::from(say(
            language,
            "harbor.backups.left_alone",
            &[("names", &names)],
        )));
    }
    if let Some(names) = ui.backups.unreadable_names() {
        lines.push(Line::from(say(
            language,
            "harbor.backups.unreadable",
            &[("names", &names)],
        )));
    }
    push_notice(&mut lines, ui);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_help(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let text = say(ui.language, "harbor.fleet.help", &[]);
    let lines: Vec<Line> = text.lines().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_footer(frame: &mut Frame, ui: &FleetUi, area: Rect) {
    let language = ui.language;
    let text = match ui.input {
        Input::Help => say(language, "harbor.fleet.keys.help", &[]),
        Input::Filter => say(language, "harbor.fleet.filter", &[("text", &ui.filter)]),
        Input::Command => say(language, "harbor.fleet.command", &[("text", &ui.command)]),
        Input::Keys if matches!(ui.pending, Some(Pending::Pause { .. })) => {
            say(language, "harbor.fleet.keys.pause", &[])
        }
        Input::Keys if ui.pending.is_some() => say(language, "harbor.fleet.keys.plan", &[]),
        Input::Keys => match &ui.place {
            Place::Overview => say(language, "harbor.fleet.keys", &[]),
            Place::Server {
                screen: Drill::Status,
                ..
            } => say(language, "harbor.fleet.keys.server", &[]),
            Place::Server {
                screen: Drill::Logs { .. },
                ..
            } => say(language, "harbor.fleet.keys.logs", &[]),
            Place::Server {
                screen: Drill::Backups,
                ..
            } => say(language, "harbor.fleet.keys.backups", &[]),
        },
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text,
            Style::new().fg(Color::DarkGray),
        )))
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn push_notice(lines: &mut Vec<Line<'static>>, ui: &FleetUi) {
    if let Some(notice) = &ui.notice {
        for line in notice.split('\n') {
            lines.push(Line::from(Span::styled(
                line.to_string(),
                Style::new().fg(Color::Yellow),
            )));
        }
    }
}

fn scroll_start(len: usize, cursor: usize, room: usize) -> usize {
    if room == 0 || len <= room {
        return 0;
    }
    let cursor = cursor.min(len.saturating_sub(1));
    (cursor + 1).saturating_sub(room)
}

fn pad(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count >= width {
        text.chars().take(width).collect()
    } else {
        let mut out = text.to_string();
        for _ in count..width {
            out.push(' ');
        }
        out
    }
}

fn clip(text: &str, width: u16) -> String {
    let width = width as usize;
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width <= 3 {
        return text.chars().take(width).collect();
    }
    let mut out: String = text.chars().take(width - 3).collect();
    out.push_str("...");
    out
}

fn last_lines(text: &str, max: usize) -> Vec<String> {
    if max == 0 {
        return Vec::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max);
    lines[start..]
        .iter()
        .map(|line| (*line).to_string())
        .collect()
}
