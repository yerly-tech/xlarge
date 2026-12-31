//! The doors: this module's actions, what its writes are about, and its alerts.

use super::answer;
use super::maintenance::{create_request, move_request, request, requests, update_request};
use super::plans::{create_plan, plan, plans, raise_due_requests, set_plan_archived, update_plan};
use super::register::{create, get, list_except, set_archived, update};
use super::stages::stage_definitions;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{
    At, ById, Change, Filter, Moving, NewEquipment, NewPlan, NewRequest, Nothing, PlanChange,
    RequestChange,
};

/// Whose instrument it is: that company's managers are told.
pub(crate) const COMPANY: &str =
    "record::id(equipment.company ?? type::record('company', 'the')) AS company_id, ";

/// The warning a week before a maintenance plan falls due, so the work is
/// planned rather than found in the morning's requests — once per plan and
/// due day, for the managers.
pub async fn seed_plan_due_soon(handle: &Handle) -> Result<usize> {
    xlarge_platform::notify::ensure_company_rule(
        handle,
        xlarge_platform::notify::NewRule {
            key: "equipment.plan_due_soon".into(),
            name: "Maintenance plan due within a week".into(),
            query: "SELECT string::concat(record::id(id), '@', next_due_on) AS id, \
                    record::id(equipment.company ?? type::record('company', 'the')) AS company_id, \
                    title, equipment.code AS equipment, next_due_on AS dueOn FROM maintenance_plan \
                    WHERE archived = false AND next_due_on != NONE AND next_due_on >= $today \
                    AND next_due_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 7d, '%Y-%m-%d')"
                .into(),
            code: "equipment.alert.plan_due_soon".into(),
            level: Some(xlarge_platform::notify::Level::Info),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:equipment.plans".into()),
        },
        COMPANY,
    )
    .await?;
    Ok(1)
}

/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "equipment.create",
        kind: "equipment",
        id: "id",
    },
    SubjectDef {
        action: "equipment.update",
        kind: "equipment",
        id: "id",
    },
    SubjectDef {
        action: "equipment.archive",
        kind: "equipment",
        id: "id",
    },
    SubjectDef {
        action: "equipment.restore",
        kind: "equipment",
        id: "id",
    },
    SubjectDef {
        action: "equipment.create_request",
        kind: "maintenance_request",
        id: "id",
    },
    SubjectDef {
        action: "equipment.create_team",
        kind: "maintenance_team",
        id: "id",
    },
    SubjectDef {
        action: "equipment.add_team_member",
        kind: "maintenance_team_member",
        id: "id",
    },
    SubjectDef {
        action: "equipment.assign",
        kind: "equipment",
        id: "id",
    },
    SubjectDef {
        action: "equipment.use_part",
        kind: "maintenance_part",
        id: "id",
    },
    SubjectDef {
        action: "equipment.update_request",
        kind: "maintenance_request",
        id: "id",
    },
    SubjectDef {
        action: "equipment.move_request",
        kind: "maintenance_request",
        id: "id",
    },
    SubjectDef {
        action: "equipment.create_plan",
        kind: "maintenance_plan",
        id: "id",
    },
    SubjectDef {
        action: "equipment.update_plan",
        kind: "maintenance_plan",
        id: "id",
    },
    SubjectDef {
        action: "equipment.archive_plan",
        kind: "maintenance_plan",
        id: "id",
    },
    SubjectDef {
        action: "equipment.restore_plan",
        kind: "maintenance_plan",
        id: "id",
    },
    // A request's cost (spec 034).
    SubjectDef {
        action: "equipment.set_cost",
        kind: "maintenance_request",
        id: "id",
    },
    // Meter readings (spec 034).
    SubjectDef {
        action: "equipment.record_reading",
        kind: "equipment_reading",
        id: "id",
    },
    SubjectDef {
        action: "equipment.strike_reading",
        kind: "equipment_reading",
        id: "id",
    },
    // Faults (spec 034).
    SubjectDef {
        action: "equipment.report_fault",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.update_fault",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.acknowledge_fault",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.start_fault",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.resolve_fault",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.fault_request",
        kind: "equipment_fault",
        id: "id",
    },
    SubjectDef {
        action: "equipment.link_fault",
        kind: "equipment_fault",
        id: "id",
    },
    // Bookings (spec 034).
    SubjectDef {
        action: "equipment.book",
        kind: "equipment_booking",
        id: "id",
    },
    SubjectDef {
        action: "equipment.cancel_booking",
        kind: "equipment_booking",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "equipment.list",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the register of instruments and assets",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let centre = input.get("availableAt").and_then(|id| id.as_str());
                    let excluded = match (centre, crate::published::KEPT_AT.get()) {
                        (Some(centre), Some(read)) => {
                            let Some(ids) = read(&ctx, centre).await? else {
                                return Ok(serde_json::json!({"rows":[]}));
                            };
                            ids
                        }
                        _ => Vec::new(),
                    };
                    let for_centre = centre.is_some();
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let mut items =
                        list_except(ctx.handle(), page, filter.include_archived, excluded).await?;
                    if for_centre && filter.include_archived {
                        for item in &mut items.rows {
                            item.name = crate::published::centre_label(
                                &ctx,
                                item.name.clone(),
                                item.archived,
                            );
                        }
                    }
                    answer(items)
                })
            },
        },
        ActionDef {
            name: "equipment.get",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One instrument by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    answer(get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.create",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Register an instrument or an asset",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEquipment = xlarge_platform::wire::read(input)?;
                    answer(create(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.update",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what the register says about an instrument",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: Change = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &change.id).await?);
                    answer(update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.archive",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an instrument away without removing it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    answer(set_archived(ctx.handle(), at, true).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.restore",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an archived instrument back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    answer(set_archived(ctx.handle(), at, false).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.requests",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of maintenance work, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(requests(ctx.handle(), page, filter.include_closed).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.create_request",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Ask for work on an instrument",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRequest = xlarge_platform::wire::read(input)?;
                    answer(create_request(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.update_request",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what a piece of maintenance work says",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: RequestChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&request(ctx.handle(), &change.id).await?);
                    answer(update_request(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.move_request",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start, finish or cancel a piece of maintenance work",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let moving: Moving = xlarge_platform::wire::read(input)?;
                    ctx.remember(&request(ctx.handle(), &moving.id).await?);
                    answer(move_request(ctx.handle(), moving, &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.plans",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of maintenance plans, soonest due first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(plans(ctx.handle(), page, filter.include_archived).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.create_plan",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Plan routine work on an instrument",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPlan = xlarge_platform::wire::read(input)?;
                    answer(create_plan(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.update_plan",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change or reschedule a maintenance plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PlanChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&plan(ctx.handle(), &change.id).await?);
                    answer(update_plan(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.archive_plan",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Stop a maintenance plan without removing it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&plan(ctx.handle(), &at.id).await?);
                    answer(set_plan_archived(ctx.handle(), at, true).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.restore_plan",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an archived maintenance plan back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&plan(ctx.handle(), &at.id).await?);
                    answer(set_plan_archived(ctx.handle(), at, false).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.raise_due_requests",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Raise the work every plan that has come due asks for, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let _: Nothing = xlarge_platform::wire::read(input)?;
                    answer(raise_due_requests(ctx.handle(), &ctx.today().to_string()).await?)
                })
            },
        },
    ];
    defs.extend(crate::teams::definitions());
    defs.extend(crate::faults::definitions());
    defs.extend(crate::meters::definitions());
    defs.extend(crate::energy::definitions());
    defs.extend(crate::reliability::definitions());
    defs.extend(crate::bookings::definitions());
    defs.extend(stage_definitions());
    defs.extend(crate::calendar::definitions());
    defs
}
