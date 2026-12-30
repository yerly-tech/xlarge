//! What this module can be asked to do (spec 112), as the registry
//! dispatches it.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    Asking, At, ById, Correcting, Granting, HandingOver, KioskStamp, LineFilter, NewAllocation,
    NewBadge, NewLeaveType, NewLocationRule, NewShift, NewWorkLocation, Putting, Refusing,
    SettingsChange, Shortening, TakingOff, Week,
};
use crate::{calendar, clock, entries, kiosk, leave, leave_types, people, roster, whereabouts};

// Opening the roster on a day also carries that day to its forms.
// Shift definitions and handovers have no calendar day of their own.
fn without_roster_day(mut input: serde_json::Value) -> serde_json::Value {
    if let Some(fields) = input.as_object_mut() {
        fields.remove("day");
    }
    input
}

fn taking_off(mut input: serde_json::Value) -> Result<TakingOff> {
    // The selected shift can be on another day of the displayed week.
    if let Some(fields) = input.as_object_mut()
        && !fields.contains_key("person")
        && let Some((person, day)) = fields
            .get("assignment")
            .and_then(|v| v.as_str()?.rsplit_once('@'))
    {
        let selected = (person.to_owned(), day.to_owned());
        fields.remove("assignment");
        fields.insert("person".into(), selected.0.into());
        fields.insert("day".into(), selected.1.into());
    }
    read(input)
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn page<T: Serialize>(rows: &[T]) -> Result<serde_json::Value> {
    Ok(serde_json::json!({ "rows": out(&rows)?, "next": null }))
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestFilter {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DayFilter {
    #[serde(default)]
    day: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AllocationFilter {
    #[serde(default)]
    person: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    year: Option<i64>,
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "attendance.ask_leave",
        kind: "leave_request",
        id: "id",
    },
    SubjectDef {
        action: "attendance.approve",
        kind: "leave_request",
        id: "id",
    },
    SubjectDef {
        action: "attendance.refuse",
        kind: "leave_request",
        id: "id",
    },
    SubjectDef {
        action: "attendance.withdraw",
        kind: "leave_request",
        id: "id",
    },
    SubjectDef {
        action: "attendance.shorten",
        kind: "leave_request",
        id: "id",
    },
    SubjectDef {
        action: "attendance.save_leave_type",
        kind: "leave_type",
        id: "key",
    },
    SubjectDef {
        action: "attendance.allocate",
        kind: "leave_allocation",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        // ── leave ──
        ActionDef {
            name: "attendance.leave",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "This person's own leave requests, newest first, and this year's balance",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&leave::mine(&ctx).await?) }),
        },
        ActionDef {
            name: "attendance.request",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One leave request, for its person or a manager",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&leave::leave(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.ask_leave",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for leave of a kind, for days counted on the workspace's working days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&leave::ask(&ctx, read::<Asking>(input)?).await?) })
            },
        },
        ActionDef {
            name: "attendance.approve",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Approve a leave request, once",
            // A sick note is about somebody's health (spec 112) and the
            // platform's delegation row is not declared personal (spec 167):
            // the chain marks that it is there and never copies it.
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&leave::approve(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "attendance.refuse",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Refuse a leave request, once, with the reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&leave::refuse(&ctx, read::<Refusing>(input)?).await?) })
            },
        },
        ActionDef {
            name: "attendance.withdraw",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Withdraw one's own leave request before it starts",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(async move { out(&leave::withdraw(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "attendance.shorten",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Move an approved leave's last day earlier, before that day",
            personal: &["note"],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&leave::shorten(&ctx, read::<Shortening>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "attendance.requests",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody's leave requests, newest first, by state, searched by person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: RequestFilter = read(input)?;
                    page(
                        &leave::requests(
                            ctx.handle(),
                            None,
                            asked.state.as_deref(),
                            asked.query.as_deref(),
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "attendance.on_leave_today",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who is on approved leave today",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { page(&leave::on_leave_today(&ctx).await?) })
            },
        },
        ActionDef {
            name: "attendance.set_balance",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The days of annual leave a person is granted for a year",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&leave::set_balance(&ctx, read::<Granting>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "attendance.settings",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's working days and public holidays",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&leave::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "attendance.set_settings",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the workspace's working days and public holidays",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let was = leave::settings(ctx.handle()).await?;
                    ctx.remember(&was);
                    out(&leave::set_settings(ctx.handle(), read::<SettingsChange>(input)?).await?)
                })
            },
        },
        // ── leave types and allocations (spec 178) ──
        ActionDef {
            name: "attendance.leave_types",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's leave types, the Turkish Labour Law's paid leaves among them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Page = read(input)?;
                    let all = leave::is_admin(&ctx);
                    let typed = asked.query.as_deref().map(xlarge_platform::i18n::fold_key);
                    let rows: Vec<_> = leave_types::types(ctx.handle(), all)
                        .await?
                        .into_iter()
                        .filter(|kept| {
                            typed.as_deref().is_none_or(|typed| {
                                xlarge_platform::i18n::fold_key(&kept.key).contains(typed)
                                    || xlarge_platform::i18n::fold_key(&kept.name).contains(typed)
                            })
                        })
                        .collect();
                    page(&rows)
                })
            },
        },
        ActionDef {
            name: "attendance.save_leave_type",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a leave type, or change one: paid, two steps, a document, a least number of days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&leave_types::save(&ctx, read::<NewLeaveType>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.allocations",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What people are granted of each leave type in a year, with the document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AllocationFilter = read(input)?;
                    page(
                        &leave_types::allocations(&ctx, asked.person.as_deref(), asked.year)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "attendance.allocate",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Grant a person days or hours of a leave type in a year, with the document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&leave_types::allocate(&ctx, read::<NewAllocation>(input)?).await?)
                })
            },
        },
        // ── shifts and the roster ──
        ActionDef {
            name: "attendance.shifts",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's shifts, by the hour they start",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Page = read(input)?;
                    let typed = asked.query.as_deref().map(xlarge_platform::i18n::fold_key);
                    let rows: Vec<_> = roster::shifts(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|shift| {
                            typed.as_deref().is_none_or(|typed| {
                                xlarge_platform::i18n::fold_key(&shift.name).contains(typed)
                            })
                        })
                        .collect();
                    page(&rows)
                })
            },
        },
        ActionDef {
            name: "attendance.add_shift",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new shift: a name, the hour it starts and the hour it ends",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let shift: NewShift = read(without_roster_day(input))?;
                    out(&roster::add_shift(&ctx, shift).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.roster",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A week's roster, Monday to Sunday: one's own, or everybody's for a manager",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { roster::roster(&ctx, read::<Week>(input)?).await })
            },
        },
        ActionDef {
            name: "attendance.put_on",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a person on a shift on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { roster::put_on(&ctx, read::<Putting>(input)?).await })
            },
        },
        ActionDef {
            name: "attendance.take_off",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a person off the roster on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { roster::take_off(&ctx, taking_off(input)?).await })
            },
        },
        ActionDef {
            name: "attendance.handovers",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The latest handovers from one shift to the next",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Page = read(input)?;
                    let typed = asked.query.as_deref().map(xlarge_platform::i18n::fold_key);
                    let rows: Vec<_> = roster::handovers(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|handover| {
                            typed.as_deref().is_none_or(|typed| {
                                xlarge_platform::i18n::fold_key(&handover.note).contains(typed)
                                    || xlarge_platform::i18n::fold_key(&handover.shift_name)
                                        .contains(typed)
                            })
                        })
                        .collect();
                    page(&rows)
                })
            },
        },
        ActionDef {
            name: "attendance.hand_over",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write what one shift hands the next",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let note: HandingOver = read(without_roster_day(input))?;
                    page(&roster::hand_over(&ctx, note).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.acknowledge",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Acknowledge a handover, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    page(&roster::acknowledge(&ctx, &asked.id).await?)
                })
            },
        },
        // ── the time clock ──
        ActionDef {
            name: "attendance.clock",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "This person's clock: where they are, today's lines, and the minutes worked",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&clock::clock(&ctx).await?) }),
        },
        ActionDef {
            name: "attendance.clock_in",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Clock in, at the server's moment, with where one is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::model::Stamp = if input.is_null() {
                        crate::model::Stamp::default()
                    } else {
                        read(input)?
                    };
                    out(&clock::stamp_at(&ctx, "in", asked.location).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.start_break",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a break",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&clock::stamp(&ctx, "break").await?) })
            },
        },
        ActionDef {
            name: "attendance.end_break",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "End a break",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&clock::stamp(&ctx, "back").await?) }),
        },
        ActionDef {
            name: "attendance.clock_out",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Clock out; with nothing open, nothing is written",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&clock::stamp(&ctx, "out").await?) }),
        },
        // ── kiosk check-in and where people work (spec 178) ──
        ActionDef {
            name: "attendance.kiosk_day",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Today's arrivals and departures at the shared device",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { page(&kiosk::today(&ctx).await?) }),
        },
        ActionDef {
            name: "attendance.kiosk",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check in or out at the shared device with a badge or a PIN, and where one is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&kiosk::stamp(&ctx, read::<KioskStamp>(input)?).await?) })
            },
        },
        ActionDef {
            name: "attendance.set_badge",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Let a person use the shared device with a badge, a PIN, or both",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&kiosk::set_badge(&ctx, read::<NewBadge>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "attendance.locations",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Where people work on a day: their own row, or everybody's for a manager",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: DayFilter = read(input)?;
                    page(&whereabouts::locations(&ctx, asked.day).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.set_location",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say where one works on a day: home, the office, elsewhere, or off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&whereabouts::set_location(&ctx, read::<NewWorkLocation>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.location_rules",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The weekday default for where each person works",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { page(&whereabouts::rules(&ctx).await?) }),
        },
        ActionDef {
            name: "attendance.set_location_rule",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a person's weekday default: home, the office or elsewhere",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&whereabouts::set_rule(&ctx, read::<NewLocationRule>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.presence",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who is where today, who is in now, and who is absent without notice",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { whereabouts::presence(&ctx).await }),
        },
        ActionDef {
            name: "attendance.lines",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The last week's clock lines, newest first, searched by person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { page(&clock::lines(&ctx, read::<LineFilter>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "attendance.correct",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Put a person's clock right with a new line and the reason; the line it corrects is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { page(&clock::correct(&ctx, read::<Correcting>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "attendance.people",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "People for attendance corrections and balances",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Page = read(input)?;
                    out(&people::people(ctx.handle(), &asked, false).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.available",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "People available for shifts and attendance",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Page = read(input)?;
                    out(&people::people(ctx.handle(), &asked, true).await?)
                })
            },
        },
        // ── the month ──
        ActionDef {
            name: "attendance.leave_calendar",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Approved leave between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    leave::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "attendance.shift_calendar",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One's own shifts between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    roster::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        // ── resource calendars (spec 178) ──
        ActionDef {
            name: "attendance.calendars",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The working calendars of people, work centres and the workspace",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { page(&calendar::calendars(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "attendance.save_calendar",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the hours a person, a work centre or the workspace works",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&calendar::save(&ctx, read::<calendar::Saving>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.add_resource_leave",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark hours a calendar does not work",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&calendar::add_leave(&ctx, read::<calendar::NewLeave>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.working_hours",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The hours a calendar works between two moments",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(
                        &calendar::hours_between(&ctx, read::<calendar::HoursAsked>(input)?)
                            .await?,
                    )
                })
            },
        },
        // ── work rows (spec 178, C43): a day, a type and hours. Not pay. ──
        ActionDef {
            name: "attendance.refresh_work",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Rebuild shift and leave rows for one person across a span of days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&entries::refresh(&ctx, read::<entries::Span>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.work_entries",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A person's work rows for a span of days, each marked when it overlaps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&entries::list(&ctx, read::<entries::Span>(input)?).await?) },
                )
            },
        },
    ]
    .into_iter()
    // Overtime: the day's and the week's, and the leave it can become
    // (spec 178, C41 and C56).
    .chain(crate::overtime::definitions())
    .collect()
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[
            // A work centre is one company's. Its calendar may also be kept
            // under the centre's code, which names no one company.
            xlarge_platform::registry::WriteCompany {
                action: "attendance.save_calendar",
                fields: &["centre"],
                resolve: |ctx, input| {
                    Box::pin(async move {
                        let Some(centre) = input["centre"].as_str().map(str::trim) else {
                            return Ok(None);
                        };
                        let kind = "mfg_centre";
                        match xlarge_platform::company::reads_record(ctx.handle(), kind, centre)
                            .await?
                        {
                            Some(company) => Ok(company),
                            None => Ok(None),
                        }
                    })
                },
            },
        ],
        records: &[],
        current: &[
            "attendance.acknowledge",
            "attendance.add_resource_leave",
            "attendance.add_shift",
            "attendance.allocate",
            "attendance.ask_leave",
            "attendance.clock_in",
            "attendance.clock_out",
            "attendance.correct",
            "attendance.end_break",
            "attendance.hand_over",
            "attendance.kiosk",
            "attendance.put_on",
            "attendance.refresh_work",
            "attendance.save_leave_type",
            "attendance.set_badge",
            "attendance.set_balance",
            "attendance.set_location",
            "attendance.set_location_rule",
            "attendance.set_overtime_rule",
            "attendance.set_settings",
            "attendance.start_break",
            "attendance.take_off",
            "attendance.turn_overtime_into_leave",
        ],
    };
