use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{
    At, ById, Change, Filter, HourCost, HourCostOn, InDepartment, Leaving, Linking, NamingHead,
    NewEmployee, NewPosition, PositionChange, Rehiring, SetHourCost,
};
use crate::skills;

use super::*;

// ─────────────────────────────── the doors ───────────────────────────

pub(crate) fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// Who made a card: the signed-in person, or the machine.
pub(crate) fn author(ctx: &Ctx) -> String {
    ctx.principal().user.clone()
}

/// What this module publishes. Every action names the phone personal, so the
/// audit chain never holds a number and another module's hook never sees one.
/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "employees.create",
        kind: "employees",
        id: "id",
    },
    SubjectDef {
        action: "employees.update",
        kind: "employees",
        id: "id",
    },
    SubjectDef {
        action: "employees.leave",
        kind: "employees",
        id: "id",
    },
    SubjectDef {
        action: "employees.rehire",
        kind: "employees",
        id: "id",
    },
    // The account a card signs in with is part of its history (spec 009).
    SubjectDef {
        action: "employees.link_user",
        kind: "employees",
        id: "id",
    },
    // Naming a department's head is the department's history (spec 009): it
    // answers the department, by its id.
    SubjectDef {
        action: "employees.name_head",
        kind: "departments",
        id: "id",
    },
    SubjectDef {
        action: "employees.add_position",
        kind: "positions",
        id: "id",
    },
    SubjectDef {
        action: "employees.update_position",
        kind: "positions",
        id: "id",
    },
    SubjectDef {
        action: "employees.archive_position",
        kind: "positions",
        id: "id",
    },
    SubjectDef {
        action: "employees.restore_position",
        kind: "positions",
        id: "id",
    },
    SubjectDef {
        action: "employees.set_hour_cost",
        kind: "employees",
        id: "employee",
    },
    SubjectDef {
        action: "employees.add_workplace",
        kind: "workplace",
        id: "id",
    },
    SubjectDef {
        action: "employees.archive_workplace",
        kind: "workplace",
        id: "id",
    },
    SubjectDef {
        action: "employees.set_workplace",
        kind: "employees",
        id: "id",
    },
    SubjectDef {
        action: "employees.add_leaving_reason",
        kind: "leaving_reason",
        id: "id",
    },
    SubjectDef {
        action: "employees.add_contract",
        kind: "employment_contract",
        id: "id",
    },
    SubjectDef {
        action: "employees.end_contract",
        kind: "employment_contract",
        id: "id",
    },
    SubjectDef {
        action: "employees.add_tag",
        kind: "employee_tag",
        id: "id",
    },
    SubjectDef {
        action: "employees.set_tags",
        kind: "employees",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "employees.available",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Staff available for work, by name",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(
                        cards::available(ctx.handle(), xlarge_platform::wire::read(input)?, false)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "employees.with_account",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Staff available for work that requires signing in",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(
                        cards::available(ctx.handle(), xlarge_platform::wire::read(input)?, true)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "employees.directory",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the directory: name, phone, position, department, manager",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(directory(ctx.handle(), page, &filter).await?)
                })
            },
        },
        ActionDef {
            name: "employees.list",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of employees' cards, with dates and accounts; a tag keeps only the people who carry it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(list(ctx.handle(), page, &filter).await?)
                })
            },
        },
        ActionDef {
            name: "employees.open_card",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An open staff card on a closed account",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let handle = ctx.handle();
                    if !ctx.principal().view_only
                        && !ctx.is_read_only("employees")
                        && xlarge_platform::permission::allows_for(ctx.principal(), "identity.read")
                        && xlarge_platform::identity::shares_company(handle, &at.id).await?
                        && let Some(card) = crate::published::of_user(handle, &at.id).await?
                        && !card.archived
                        && !xlarge_platform::identity::get_by_id(handle, &at.id)
                            .await?
                            .state()?
                            .may_sign_in()
                    {
                        return answer(card.id);
                    }
                    Ok(serde_json::Value::Null)
                })
            },
        },
        ActionDef {
            name: "employees.get",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One employee's card by id",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let card = get(ctx.handle(), &at.id).await?;
                    let mut shown = answer(&card)?;
                    if card.archived
                        && let Some(user) = card.user
                    {
                        let account =
                            xlarge_platform::identity::get_by_id(ctx.handle(), &user).await?;
                        if xlarge_platform::actions::may_disable(&ctx, &account).await? {
                            shown["openAccount"] = serde_json::Value::String(user);
                        }
                    }
                    Ok(shown)
                })
            },
        },
        ActionDef {
            name: "employees.create",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add an employee's card",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEmployee = xlarge_platform::wire::read(input)?;
                    answer(create(ctx.handle(), &author(&ctx), input).await?)
                })
            },
        },
        ActionDef {
            name: "employees.update",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what an employee's card says",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: Change = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &change.id).await?);
                    answer(update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "employees.leave",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record that somebody has left: archives the card and clears the phone",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let leaving: Leaving = xlarge_platform::wire::read(input)?;
                    // A reason that is not there fails before a request is
                    // asked, so four eyes never carries a bad one.
                    crate::contracts::require_reason(ctx.handle(), leaving.leaving_reason.clone())
                        .await?;
                    // Four eyes, where the owner asked for them (spec 118):
                    // a request another person decides, the card untouched.
                    if crate::chart::settings(ctx.handle())
                        .await?
                        .leaving_needs_two
                    {
                        let left_at = day(&leaving.left_at, "leftAt")?;
                        let request = crate::chart::ask_to_leave(&ctx, &leaving, left_at).await?;
                        return answer(xlarge_platform::approval::waiting_answer(
                            &ctx,
                            &request,
                            serde_json::json!({ "id": leaving.id }),
                        ));
                    }
                    ctx.remember(&get(ctx.handle(), &leaving.id).await?);
                    answer(leave(ctx.handle(), leaving).await?)
                })
            },
        },
        ActionDef {
            name: "employees.org_chart",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody still here as a tree of who reports to whom, with position and department",
            personal: PERSONAL,
            handler: |ctx, _input| {
                Box::pin(async move { answer(crate::chart::org_chart(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "employees.settings",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether recording that somebody has left waits for a second person's yes",
            personal: PERSONAL,
            handler: |ctx, _input| {
                Box::pin(async move { answer(crate::chart::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "employees.set_settings",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Turn four eyes before somebody leaves on or off: the owner alone",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: crate::chart::SettingsChange = xlarge_platform::wire::read(input)?;
                    answer(crate::chart::set_settings(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "employees.head_of",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who heads a department, by the department's id",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: InDepartment = xlarge_platform::wire::read(input)?;
                    answer(head_of(ctx.handle(), &asked.in_department).await?)
                })
            },
        },
        ActionDef {
            name: "employees.name_head",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name the person who heads a department, or nobody",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let naming: NamingHead = xlarge_platform::wire::read(input)?;
                    // Who headed it, as it was.
                    ctx.remember(&head_of(ctx.handle(), &naming.id).await?);
                    answer(name_head(ctx.handle(), naming).await?)
                })
            },
        },
        ActionDef {
            name: "employees.rehire",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reopen the card of somebody who has come back",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let rehiring: Rehiring = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &rehiring.id).await?);
                    answer(rehire(ctx.handle(), rehiring).await?)
                })
            },
        },
        ActionDef {
            name: "employees.link_user",
            // A verb nobody has given a meaning to, so it reaches the owner
            // alone (permission.rs, `Verb::Unknown`).
            permission: "employees.link",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Say which account an employee signs in with, or that they have none",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    // A person, in their own session. Not the machine, and not
                    // an agent carrying the owner's authority: matching
                    // accounts to people by rule is the guess this link exists
                    // to replace.
                    if ctx.principal().kind != "person" {
                        return Err(AppError::forbidden("employees.a_person_links"));
                    }
                    let linking: Linking = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &linking.id).await?);
                    answer(link_user(ctx.handle(), linking).await?)
                })
            },
        },
        ActionDef {
            name: "employees.unlinked_accounts",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Accounts that can sign in and have no open employee's card",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    answer(unlinked_accounts(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "employees.positions",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of positions",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(positions(ctx.handle(), page, filter.include_archived).await?)
                })
            },
        },
        ActionDef {
            name: "employees.add_position",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a position",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPosition = xlarge_platform::wire::read(input)?;
                    answer(add_position(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "employees.update_position",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a position's name, collar or place in the list",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PositionChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&position(ctx.handle(), &change.id).await?);
                    answer(update_position(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "employees.archive_position",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a position away without removing it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&position(ctx.handle(), &at.id).await?);
                    answer(set_position_archived(ctx.handle(), at, true).await?)
                })
            },
        },
        ActionDef {
            name: "employees.restore_position",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an archived position back",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&position(ctx.handle(), &at.id).await?);
                    answer(set_position_archived(ctx.handle(), at, false).await?)
                })
            },
        },
        ActionDef {
            name: "employees.skill_types",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's skill types",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let all = input
                        .get("includeArchived")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    answer(serde_json::json!({
                        "rows": skills::types(ctx.handle(), all).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "employees.add_skill_type",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a skill type to the workspace's catalogue",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = skills::save_type(&ctx, xlarge_platform::wire::read(input)?).await?;
                    answer(made)
                })
            },
        },
        ActionDef {
            name: "employees.skills",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's skills, with their type and level",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let all = input
                        .get("includeArchived")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let mut rows = skills::skills(ctx.handle(), all).await?;
                    if let Some(query) = input.get("query").and_then(serde_json::Value::as_str) {
                        use xlarge_platform::i18n::fold_key;
                        let needle = fold_key(query.trim());
                        rows.retain(|row| {
                            fold_key(&row.code).contains(&needle)
                                || fold_key(&row.name).contains(&needle)
                                || row
                                    .type_name
                                    .as_deref()
                                    .is_some_and(|name| fold_key(name).contains(&needle))
                        });
                    }
                    answer(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "employees.add_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a skill to the workspace's catalogue",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let made =
                        skills::save_skill(&ctx, xlarge_platform::wire::read(input)?).await?;
                    answer(made)
                })
            },
        },
        ActionDef {
            name: "employees.update_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a skill's name, level or note, or put it away",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(skills::update_skill(&ctx, xlarge_platform::wire::read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "employees.position_skills",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What each position needs, by the position's code",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let position = input
                        .get("position")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    answer(serde_json::json!({
                        "rows": skills::position_skills(ctx.handle(), position).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "employees.set_position_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say what level of a skill one position needs",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(
                        skills::set_position_skill(&ctx, xlarge_platform::wire::read(input)?)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "employees.take_off_position_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a skill off what a position needs",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Removing = xlarge_platform::wire::read(input)?;
                    skills::remove_position_skill(&ctx, &asked.id).await?;
                    answer(serde_json::json!({ "id": asked.id }))
                })
            },
        },
        ActionDef {
            name: "employees.skill_card",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One person's skills and résumé lines",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = xlarge_platform::wire::read(input)?;
                    answer(skills::card(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "employees.set_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a person's skill and level",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(skills::set_skill(&ctx, xlarge_platform::wire::read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "employees.take_off_skill",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a skill off a person's card",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Removing = xlarge_platform::wire::read(input)?;
                    skills::remove_skill(&ctx, &asked.id).await?;
                    answer(serde_json::json!({ "id": asked.id }))
                })
            },
        },
        ActionDef {
            name: "employees.resume",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A person's résumé lines",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = xlarge_platform::wire::read(input)?;
                    answer(serde_json::json!({
                        "rows": skills::resume(ctx.handle(), &asked.id).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "employees.add_resume",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a person's résumé",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    answer(skills::add_resume(&ctx, xlarge_platform::wire::read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "employees.take_off_resume",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a person's résumé",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Removing = xlarge_platform::wire::read(input)?;
                    skills::remove_resume(&ctx, &asked.id).await?;
                    answer(serde_json::json!({ "id": asked.id }))
                })
            },
        },
        ActionDef {
            name: "employees.skill_gap",
            permission: "employees.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each position's skill requirements against the people in it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let _ = input;
                    answer(serde_json::json!({
                        "rows": skills::gap(ctx.handle()).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "employees.set_hour_cost",
            permission: "employees.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            // turkish-on-purpose: "kurus" with its cedilla is the name of the currency unit; moved verbatim from actions.rs.
            summary: "Enter what one hour of a person's time costs, in whole kuruş, from a day",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetHourCost = xlarge_platform::wire::read(input)?;
                    let employee = input
                        .employee
                        .trim()
                        .trim_start_matches("employees:")
                        .to_string();
                    let valid_from = day(&input.valid_from, "validFrom")?;
                    if let Some(row) =
                        hour_cost_on_day(ctx.handle(), &employee, &valid_from).await?
                    {
                        ctx.remember(&HourCost {
                            employee: employee.clone(),
                            kurus: row.kurus,
                            valid_from: valid_from.clone(),
                        });
                    }
                    answer(set_hour_cost(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "employees.hour_cost",
            permission: "employees.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            // turkish-on-purpose: "kurus" with its cedilla is the name of the currency unit; moved verbatim from actions.rs.
            summary: "The hourly cost in force for a person on a day, in whole kuruş",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: HourCostOn = xlarge_platform::wire::read(input)?;
                    answer(hour_cost(ctx.handle(), asked).await?)
                })
            },
        },
    ];
    defs.extend(crate::contracts::definitions());
    defs.extend(crate::tags::definitions());
    defs
}

/// A row named by its id, for taking something off a list.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Removing {
    id: String,
}
