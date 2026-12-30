//! Meetings on a deal (spec 196, ADR 0050).
//!
//! CRM owns the question: which meetings a deal has, and the next one. The
//! meetings module answers it, because a meeting is its row and its register.
//! CRM does not depend on the meetings crate, and the meetings module is not
//! needed for a deal to be read: with no implementation wired the deal shows no
//! meetings and nothing fails.
//!
//! An action handler is a function pointer and cannot carry the implementation,
//! so the host keeps the one answer for the process, as it does for sales'
//! unit cost.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

/// A meeting as a deal's card and list show it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DealMeeting {
    pub id: String,
    pub code: String,
    pub title: String,
    /// The deal it was planned from, when it was planned from one.
    pub deal: Option<String>,
    pub starts_at: DateTime<Utc>,
    /// "2026-11-20 10:00 – 11:00", in the workspace's timezone.
    pub when: String,
    pub state: String,
    /// The e-mail of each person attending, once.
    pub attendees: Vec<String>,
}

/// A meeting to plan from a deal. The time is the workspace's local time,
/// `2026-11-20T10:00`, as the meeting's own screen takes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewDealMeeting {
    /// The deal. A screen sends the record it is about as `id`; an API caller
    /// may name it `deal`.
    #[serde(alias = "id")]
    pub deal: String,
    pub title: String,
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: Option<String>,
    /// The people attending, besides the organiser: one e-mail, or several
    /// separated by a comma, a semicolon or a space.
    #[serde(default, deserialize_with = "people")]
    pub attendees: Vec<String>,
}

/// One e-mail or a list of them, and either way a list. A form sends text.
fn people<'de, D>(reader: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Given {
        One(String),
        Many(Vec<String>),
    }
    let given = Given::deserialize(reader)?;
    let listed: Vec<String> = match given {
        Given::One(text) => text
            .split([',', ';', ' ', '\n', '\t'])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
        Given::Many(items) => items
            .into_iter()
            .flat_map(|item| {
                item.split([',', ';', ' ', '\n', '\t'])
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect(),
    };
    let mut seen = std::collections::BTreeSet::new();
    let emails = listed
        .into_iter()
        .filter(|email| seen.insert(email.to_lowercase()))
        .collect();
    Ok(emails)
}

/// What the meetings module answers. The host wires the one implementation.
pub trait DealMeetings: Send + Sync {
    /// Plan a meeting for a deal, its organiser attending and each named
    /// person invited. Refused before anything is written when a person is
    /// not somebody this workspace may invite.
    fn schedule<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: NewDealMeeting,
    ) -> Pin<Box<dyn Future<Output = Result<DealMeeting>> + Send + 'a>>;

    /// Every meeting planned from this deal, the soonest first.
    fn on_deal<'a>(
        &'a self,
        ctx: &'a Ctx,
        deal: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DealMeeting>>> + Send + 'a>>;

    /// The next planned meeting of each named deal that is still to come.
    fn upcoming<'a>(
        &'a self,
        ctx: &'a Ctx,
        deals: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DealMeeting>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn DealMeetings> = OnceLock::new();

/// The host calls this once, from the place it builds the registry. A second
/// call is ignored: the host sets it, nobody else appends.
pub fn wire(port: &'static dyn DealMeetings) {
    let _ = PORT.set(port);
}

/// Whether the host wired an answer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

pub(crate) fn calendar(ctx: &Ctx) -> Option<&'static dyn DealMeetings> {
    PORT.get()
        .copied()
        .filter(|_| ctx.workspace_has("meetings"))
}

/// Plan a meeting for a deal. Without an answer that is refused in words; the
/// deal itself still reads, with no meetings.
pub async fn schedule(ctx: &Ctx, input: NewDealMeeting) -> Result<DealMeeting> {
    match calendar(ctx) {
        Some(port) => port.schedule(ctx, input).await,
        None => Err(AppError::new("crm.no_meetings").on_field("title")),
    }
}

/// Every meeting planned from this deal, the soonest first. No module mounted
/// is no meetings, never a failure.
pub async fn on_deal(ctx: &Ctx, deal: &str) -> Result<Vec<DealMeeting>> {
    match PORT.get() {
        Some(port) if ctx.workspace_keeps_records("meetings").await? => {
            port.on_deal(ctx, deal).await
        }
        _ => Ok(Vec::new()),
    }
}

/// The next planned meeting of each named deal that is still to come.
pub async fn upcoming(ctx: &Ctx, deals: &[String]) -> Result<Vec<DealMeeting>> {
    if deals.is_empty() {
        return Ok(Vec::new());
    }
    match PORT.get() {
        Some(port) if ctx.workspace_keeps_records("meetings").await? => {
            port.upcoming(ctx, deals).await
        }
        _ => Ok(Vec::new()),
    }
}

/// The soonest meeting still planned at `now`. Held and cancelled meetings,
/// and the ones already begun, are not the next one.
pub fn next_of(meetings: &[DealMeeting], now: DateTime<Utc>) -> Option<DealMeeting> {
    meetings
        .iter()
        .filter(|meeting| meeting.state == "planned" && meeting.starts_at > now)
        .min_by_key(|meeting| meeting.starts_at)
        .cloned()
}

/// What a row and a card say about the next meeting.
pub fn shown(meeting: &DealMeeting) -> String {
    format!("{} · {}", meeting.when, meeting.title)
}

/// A deal's id as the meetings module stores it. Meetings keeps a plain
/// string, so it never has to name CRM's table.
pub fn reference(deal: &str) -> String {
    format!("crm_deal:{deal}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting(id: &str, at: &str, state: &str) -> DealMeeting {
        DealMeeting {
            id: id.into(),
            code: format!("TOP-2026-{id}"),
            title: format!("Meeting {id}"),
            deal: Some("crm_deal:one".into()),
            starts_at: at.parse().expect("a moment"),
            when: at.into(),
            state: state.into(),
            attendees: vec![],
        }
    }

    #[test]
    fn the_next_meeting_is_the_soonest_planned_one_still_to_come() {
        let now = "2026-11-17T09:00:00Z".parse().expect("a moment");
        let found = next_of(
            &[
                meeting("1", "2026-11-20T10:00:00Z", "planned"),
                meeting("2", "2026-11-18T10:00:00Z", "planned"),
                meeting("3", "2026-11-18T08:00:00Z", "cancelled"),
                meeting("4", "2026-11-16T10:00:00Z", "planned"),
            ],
            now,
        )
        .expect("the next one");
        assert_eq!(found.id, "2");
    }

    #[test]
    fn a_build_that_wires_no_answer_has_no_meetings() {
        // This test binary never wires the port, which is the build a product
        // gets when it mounts CRM without meetings.
        assert!(!is_wired());
    }
}
