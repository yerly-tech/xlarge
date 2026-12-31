//! What the quality module can be asked to do (spec 022), as the registry
//! dispatches it.

use serde::Serialize;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{At, ById, StateFilter};
use crate::{checklists, complaints, issues};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that opens its record's own screen next.
fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "quality.add_point",
        kind: "check_point",
        id: "id",
    },
    SubjectDef {
        action: "quality.update_point",
        kind: "check_point",
        id: "id",
    },
    SubjectDef {
        action: "quality.record_check",
        kind: "check_point",
        id: "point",
    },
    SubjectDef {
        action: "quality.open_nonconformity",
        kind: "nonconformity",
        id: "id",
    },
    SubjectDef {
        action: "quality.update_nonconformity",
        kind: "nonconformity",
        id: "id",
    },
    SubjectDef {
        action: "quality.investigate",
        kind: "nonconformity",
        id: "id",
    },
    SubjectDef {
        action: "quality.close_nonconformity",
        kind: "nonconformity",
        id: "id",
    },
    SubjectDef {
        action: "quality.escalate",
        kind: "incident",
        id: "fromIncident",
    },
    SubjectDef {
        action: "quality.report_incident",
        kind: "incident",
        id: "id",
    },
    SubjectDef {
        action: "quality.close_incident",
        kind: "incident",
        id: "id",
    },
    SubjectDef {
        action: "quality.receive_complaint",
        kind: "complaint",
        id: "id",
    },
    SubjectDef {
        action: "quality.update_complaint",
        kind: "complaint",
        id: "id",
    },
    SubjectDef {
        action: "quality.advance_complaint",
        kind: "complaint",
        id: "id",
    },
    SubjectDef {
        action: "quality.reject_complaint",
        kind: "complaint",
        id: "id",
    },
    SubjectDef {
        action: "quality.log_message",
        kind: "complaint",
        id: "complaint",
    },
    SubjectDef {
        action: "quality.add_template",
        kind: "checklist_template",
        id: "id",
    },
    SubjectDef {
        action: "quality.update_template",
        kind: "checklist_template",
        id: "id",
    },
    SubjectDef {
        action: "quality.start_run",
        kind: "checklist_run",
        id: "id",
    },
    SubjectDef {
        action: "quality.complete_run",
        kind: "checklist_run",
        id: "id",
    },
];

/// Quality on the management overview (spec 038): the nonconformities and
/// complaints still open, now; and those opened in the period, each against
/// the period of the same length before. Corrective actions with a day they
/// are due come with their own records; until then an open nonconformity is
/// what waits to be put right.
pub async fn overview(
    ctx: &xlarge_platform::context::Ctx,
    period: &xlarge_platform::clock::Period,
) -> Result<serde_json::Value> {
    use xlarge_platform::clock::Period;

    let (start, end) = period.instants(ctx.timezone());
    let (before_start, before_end) = period.instants_before(ctx.timezone());
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "RETURN {{
                 openNc: count(SELECT VALUE id FROM nonconformity
                     WHERE state IN ['open', 'investigating'] AND {READ_IN}),
                 openComplaints: count(SELECT VALUE id FROM complaint
                     WHERE state NOT IN ['resolved', 'closed', 'rejected'] AND {READ_IN}),
                 nc: count(SELECT VALUE id FROM nonconformity
                     WHERE created_at >= <datetime> $start AND created_at < <datetime> $end AND {READ_IN}),
                 ncBefore: count(SELECT VALUE id FROM nonconformity
                     WHERE created_at >= <datetime> $before_start AND created_at < <datetime> $before_end AND {READ_IN}),
                 complaints: count(SELECT VALUE id FROM complaint
                     WHERE created_at >= <datetime> $start AND created_at < <datetime> $end AND {READ_IN}),
                 complaintsBefore: count(SELECT VALUE id FROM complaint
                     WHERE created_at >= <datetime> $before_start AND created_at < <datetime> $before_end AND {READ_IN}),
             }}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("start", start.to_rfc3339()))
        .bind(("end", end.to_rfc3339()))
        .bind(("before_start", before_start.to_rfc3339()))
        .bind(("before_end", before_end.to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let counted = counted.unwrap_or_default();
    let number = |key: &str| {
        counted
            .get(key)
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
    };
    Ok(serde_json::json!({
        "openNonconformities": number("openNc"),
        "openComplaints": number("openComplaints"),
        "nonconformities": number("nc"),
        "nonconformitiesChange": Period::change(number("nc"), number("ncBefore")),
        "complaints": number("complaints"),
        "complaintsChange": Period::change(number("complaints"), number("complaintsBefore")),
    }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "quality.overview",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Quality on the management overview: nonconformities and complaints open now, and opened in a period against the period before",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    overview(&ctx, &period).await
                })
            },
        },
        ActionDef {
            name: "quality.points",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every check point, by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&issues::points(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "quality.point",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A check point and its last checks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&issues::point(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "quality.add_point",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new check point with its tolerance",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = issues::add_point(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:quality.point", &found.id)
                })
            },
        },
        ActionDef {
            name: "quality.update_point",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A check point's name, unit, tolerance or use changed; checks made keep theirs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&issues::update_point(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.record_check",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A value checked against a point, judged by the server; failing, it opens a nonconformity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&issues::record_check(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.nonconformities",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of nonconformities, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: StateFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&issues::nonconformities(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "quality.nonconformity",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One nonconformity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let found = issues::nonconformity(ctx.handle(), &at.id).await?;
                    let outcomes = issues::outcomes(&ctx, &found);
                    let mut answer = out(&found)?;
                    answer["closable"] = out(&!outcomes.is_empty())?;
                    answer["outcomes"] = out(&outcomes)?;
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "quality.open_nonconformity",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A nonconformity opened by hand, numbered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = issues::open_nonconformity(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:quality.nonconformity", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.update_nonconformity",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A nonconformity's title, description, severity or owner changed while it is open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&issues::update_nonconformity(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "quality.investigate",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An open nonconformity under investigation",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(
                        &issues::step_nonconformity(&ctx, at, "open", "investigating", None)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "quality.close_nonconformity",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A nonconformity closed with what was done, or cancelled with why",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&issues::close_nonconformity(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "quality.people",
            permission: "quality.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people who may own a nonconformity: those of its company",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    // Asked by the screen of a record every company shares.
                    if input["shared"] == true {
                        return out(&issues::people_of_every_company(ctx.handle(), &page).await?);
                    }
                    out(&issues::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "quality.incidents",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of incidents, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: StateFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&issues::incidents(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "quality.incident",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One incident",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&issues::incident(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "quality.report_incident",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An incident reported, numbered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = issues::report_incident(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:quality.incident", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.close_incident",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An open incident closed, with what was done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&issues::close_incident(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.escalate",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An open incident escalated to a nonconformity, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    let found = issues::escalate(&ctx, at).await?;
                    leading_to(&found, "screen:quality.nonconformity", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.complaints",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of complaints, by state",
            personal: &["customer_name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: StateFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&complaints::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "quality.complaint",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One complaint and its log",
            personal: &["customer_name", "text"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&complaints::get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "quality.receive_complaint",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A customer's complaint received, numbered",
            personal: &["customer_name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = complaints::receive(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:quality.complaint", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.update_complaint",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A complaint's title, description, subject or answer changed while it is open",
            personal: &["customer_name", "text"],
            handler: |ctx, input| {
                Box::pin(async move { out(&complaints::update(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.advance_complaint",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A complaint moved to its next step",
            personal: &["customer_name", "text"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&complaints::advance(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "quality.reject_complaint",
            permission: "quality.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A complaint rejected, with why",
            personal: &["customer_name", "text"],
            handler: |ctx, input| {
                Box::pin(async move { out(&complaints::reject(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.log_message",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A call, mail, letter or meeting with the customer logged, never changed",
            personal: &["text"],
            handler: |ctx, input| {
                Box::pin(async move { out(&complaints::log_message(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.templates",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every checklist template, those in use first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&checklists::templates(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "quality.template",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A checklist template, its items and its runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&checklists::template(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "quality.add_template",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new checklist template",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let found = checklists::add_template(&ctx, read(input)?).await?;
                    leading_to(&found, "screen:quality.template", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.update_template",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A checklist template renamed, described, put away or put back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&checklists::update_template(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "quality.add_item",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An item at the end of a checklist template",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&checklists::add_item(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.start_run",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A run of a checklist, its items copied as they are now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let found = checklists::start_run(&ctx, &at.id).await?;
                    leading_to(&found, "screen:quality.run", &found.row.id)
                })
            },
        },
        ActionDef {
            name: "quality.run",
            permission: "quality.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One checklist run and its items",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&checklists::run(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "quality.tick",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An item of an open run ticked, with a note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&checklists::tick(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "quality.complete_run",
            permission: "quality.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A run completed, once every required item is ticked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&checklists::complete(&ctx, at).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[("quality.tick", "id", "checklist_run")],
        current: &[
            "quality.add_item",
            "quality.add_point",
            "quality.add_template",
            "quality.open_nonconformity",
            "quality.receive_complaint",
            "quality.report_incident",
        ],
    };
