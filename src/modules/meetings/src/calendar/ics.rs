//! A calendar event read and written as iCalendar.

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::{
    EVENT_FIELDS, IcsFile, IcsText, Imported, KeptEvent, KeptInvite, title_of, write_event,
};

fn ics_time(at: DateTime<Utc>) -> String {
    at.format("%Y%m%dT%H%M%SZ").to_string()
}

fn ics_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(char);
        }
    }
    out
}

fn partstat(answer: &str) -> &'static str {
    match answer {
        "accepted" => "ACCEPTED",
        "declined" => "DECLINED",
        _ => "NEEDS-ACTION",
    }
}

pub async fn export_ics(ctx: &Ctx, id: &str) -> Result<IcsText> {
    let id = id.trim().trim_start_matches("calendar_event:");
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {EVENT_FIELDS} FROM type::record('calendar_event', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let event: Option<KeptEvent> = found.take(0).map_err(AppError::from)?;
    let Some(event) = event else {
        return Err(AppError::not_found("meetings.no_such_event").with("id", id));
    };
    let mut invited = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, person.email AS email, answer FROM calendar_invite
                 WHERE event = type::record('calendar_event', $id) ORDER BY email",
        )
        .bind(("id", event.id.clone()))
        .await
        .map_err(AppError::from)?;
    let invited: Vec<KeptInvite> = invited.take(0).map_err(AppError::from)?;
    let mut text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Yerly//Calendar//EN\r\nBEGIN:VEVENT\r\nUID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{}\r\n",
        event.id,
        ics_time(event.starts_at),
        ics_time(event.ends_at),
        ics_text(&event.title),
    );
    if let Some(rule) = event.rrule {
        text.push_str(&format!("RRULE:{rule}\r\n"));
    }
    for invite in invited {
        text.push_str(&format!(
            "ATTENDEE;PARTSTAT={}:mailto:{}\r\n",
            partstat(&invite.answer),
            invite.email
        ));
    }
    text.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");
    Ok(IcsText { text })
}

fn unfold(text: &str) -> String {
    let mut out = String::new();
    for line in text.split(['\n', '\r']).filter(|line| !line.is_empty()) {
        if line.starts_with(' ') || line.starts_with('\t') {
            out.push_str(line.trim_start());
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        }
    }
    out
}

struct ParsedEvent {
    summary: String,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    rrule: Option<String>,
    people: Vec<String>,
}

fn ics_instant(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Some(at.with_timezone(&Utc));
    }
    let basic = text.strip_suffix('Z').unwrap_or(text);
    NaiveDateTime::parse_from_str(basic, "%Y%m%dT%H%M%S")
        .ok()
        .map(|at| at.and_utc())
}

fn mailto(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find("mailto:")?;
    let email = line[at + "mailto:".len()..].trim();
    email.contains('@').then(|| email.to_string())
}

fn parse_ics(text: &str) -> Result<Vec<ParsedEvent>> {
    let unfolded = unfold(text);
    let mut events = Vec::new();
    let mut inside = false;
    let mut summary = None;
    let mut start = None;
    let mut end = None;
    let mut rrule = None;
    let mut people = Vec::new();
    for line in unfolded.lines() {
        let line = line.trim();
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            inside = true;
            summary = None;
            start = None;
            end = None;
            rrule = None;
            people.clear();
            continue;
        }
        if line.eq_ignore_ascii_case("END:VEVENT") {
            if !inside {
                return Err(AppError::new("meetings.bad_ics").on_field("text"));
            }
            let Some(summary) = summary.clone() else {
                return Err(AppError::new("meetings.bad_ics").on_field("text"));
            };
            let Some(start) = start else {
                return Err(AppError::new("meetings.bad_ics").on_field("text"));
            };
            let end = end.unwrap_or(start + Duration::hours(1));
            events.push(ParsedEvent {
                summary,
                start,
                end,
                rrule: rrule.clone(),
                people: people.clone(),
            });
            inside = false;
            if events.len() > 20 {
                return Err(AppError::new("meetings.bad_ics").on_field("text"));
            }
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let name = key.split(';').next().unwrap_or(key).to_ascii_uppercase();
        match name.as_str() {
            "SUMMARY" => summary = Some(unescape(value)),
            "DTSTART" => {
                start = Some(
                    ics_instant(value)
                        .ok_or_else(|| AppError::new("meetings.bad_ics").on_field("text"))?,
                );
            }
            "DTEND" => {
                end = Some(
                    ics_instant(value)
                        .ok_or_else(|| AppError::new("meetings.bad_ics").on_field("text"))?,
                );
            }
            "RRULE" => rrule = Some(value.to_string()),
            "ATTENDEE" => {
                if let Some(email) = mailto(line) {
                    people.push(email);
                }
            }
            _ => {}
        }
    }
    if events.is_empty() {
        return Err(AppError::new("meetings.bad_ics").on_field("text"));
    }
    Ok(events)
}

pub async fn import_ics(ctx: &Ctx, file: IcsFile) -> Result<Imported> {
    let parsed = parse_ics(&file.text)?;
    let mut items = Vec::with_capacity(parsed.len());
    for event in parsed {
        items.push(
            write_event(
                ctx,
                &title_of(&event.summary)?,
                event.start,
                event.end,
                event.rrule.as_deref(),
                Vec::new(),
                &event.people,
            )
            .await?,
        );
    }
    Ok(Imported { items })
}
