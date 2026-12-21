//! Reminders before calendar events, sent when they are due.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::clock::stamp;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::outgoing::{self, Outgoing};

use super::{Reminder, Window, events};

// ────────────────────────────── reminders ──────────────────────────────

#[derive(Debug, Deserialize, SurrealValue)]
struct ReminderEvent {
    reminders: Option<Vec<Reminder>>,
    organiser: String,
    organiser_email: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ReminderPerson {
    id: String,
    email: Option<String>,
    answer: String,
}

/// Whether an account may still be told: a closed one may not.
/// A deleted one is closed too, and an invite to an account the
/// workspace no longer has tells nobody.
async fn open_account(ctx: &Ctx, id: &str) -> Result<bool> {
    match xlarge_platform::identity::get_by_id(ctx.handle(), id).await {
        Ok(user) => Ok(!matches!(user.state.as_str(), "disabled" | "deleted")),
        Err(err) if err.code == "identity.user_not_found" => Ok(false),
        Err(err) => Err(err),
    }
}

/// Send what is due now: each reminder of each occurrence, to the organiser
/// and to everybody invited who has not declined. Once per person by the
/// bell's own unique rule and by the outbox's, and a moved event's reminders
/// follow its new start because they are read from it at every pass.
///
/// A job that was stopped across the start still sends. The reminder is due
/// from the start, not only while the event is still ahead, and the window
/// this pass reads (two days back) is how far that catch-up looks. The unique
/// rule sends it once.
pub async fn send_due(ctx: &Ctx) -> Result<usize> {
    let now = ctx.now();
    let today = ctx.today().date;
    let from = today
        .checked_sub_signed(Duration::days(2))
        .unwrap_or(today)
        .format("%Y-%m-%d")
        .to_string();
    let to = today
        .checked_add_signed(Duration::days(8))
        .unwrap_or(today)
        .format("%Y-%m-%d")
        .to_string();
    let occurrences = events(ctx, Window { from, to }).await?;
    let mut kept = BTreeMap::<String, ReminderEvent>::new();
    let mut sent = 0usize;
    for occurrence in occurrences {
        if !kept.contains_key(&occurrence.id) {
            let mut found = ctx
                .handle()
                .conn()
                .query(
                    "SELECT reminders, record::id(organiser) AS organiser,
                         organiser.email AS organiser_email
                     FROM type::record('calendar_event', $id)",
                )
                .bind(("id", occurrence.id.clone()))
                .await
                .map_err(AppError::from)?;
            let event: Option<ReminderEvent> = found.take(0).map_err(AppError::from)?;
            let Some(event) = event else {
                continue;
            };
            kept.insert(occurrence.id.clone(), event);
        }
        let event = &kept[&occurrence.id];
        let Some(reminders) = event.reminders.as_ref() else {
            continue;
        };
        let Ok(start) = DateTime::parse_from_rfc3339(&occurrence.starts_at) else {
            continue;
        };
        let start = start.with_timezone(&Utc);
        let key = format!("{}:{}", occurrence.id, occurrence.starts_at);
        for reminder in reminders {
            let at = start - Duration::minutes(reminder.minutes);
            if at > now {
                continue;
            }
            let mut people: Vec<ReminderPerson> = Vec::new();
            if let Some(email) = event.organiser_email.clone() {
                people.push(ReminderPerson {
                    id: event.organiser.clone(),
                    email: Some(email),
                    answer: "accepted".into(),
                });
            }
            let mut invites = ctx
                .handle()
                .conn()
                .query(
                    "SELECT record::id(person) AS id, person.email AS email, answer
                     FROM calendar_invite
                     WHERE event = type::record('calendar_event', $id)",
                )
                .bind(("id", occurrence.id.clone()))
                .await
                .map_err(AppError::from)?;
            let invited: Vec<ReminderPerson> = invites.take(0).map_err(AppError::from)?;
            for person in invited {
                if person.answer == "declined" || people.iter().any(|one| one.id == person.id) {
                    continue;
                }
                people.push(person);
            }
            let when = stamp(start, ctx.timezone());
            let minutes = reminder.minutes.to_string();
            let params = serde_json::json!({
                "title": occurrence.title,
                "when": when,
                "minutes": reminder.minutes,
            });
            let words = [
                ("title", occurrence.title.as_str()),
                ("when", when.as_str()),
                ("minutes", minutes.as_str()),
            ];
            let subject = xlarge_platform::i18n::in_every_language_from(
                crate::dictionary,
                "meetings.mail.reminder_subject",
                &words,
            )
            .replace("\n\n---\n\n", " / ");
            let body = xlarge_platform::i18n::in_every_language_from(
                crate::dictionary,
                "meetings.mail.reminder_body",
                &words,
            );
            for person in people {
                if !open_account(ctx, &person.id).await? {
                    continue;
                }
                let about = format!("{key}:{}:{}", person.id, reminder.minutes);
                if reminder.notification
                    && notify::raise(
                        ctx.handle(),
                        Message::to(To::Person(person.id.clone()), "meetings.alert.reminder")
                            .with(params.clone())
                            .pointing_at("screen:meetings.list")
                            .once_about(
                                "meetings.reminder",
                                format!("{key}:{}:{}", person.id, reminder.minutes),
                            ),
                    )
                    .await?
                    .is_some()
                {
                    sent += 1;
                }
                if reminder.mail
                    && let Some(email) = person.email.clone()
                    && outgoing::queue(
                        ctx,
                        Outgoing {
                            kind: "meetings.reminder".into(),
                            about: about.clone(),
                            address: email,
                            subject: subject.clone(),
                            body: body.clone(),
                            files: Vec::new(),
                            draft: false,
                            for_whom: Some(person.id.clone()),
                        },
                    )
                    .await?
                    .is_some()
                {
                    sent += 1;
                }
            }
        }
    }
    Ok(sent)
}
