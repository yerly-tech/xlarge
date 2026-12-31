//! What this module publishes (spec 090): service jobs at a customer's site,
//! planned, given, rescheduled, started, their parts and labour, completed,
//! cancelled and invoiced, and the technicians' days.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::jobs;
use crate::model::{
    At, ById, Cancelling, Completing, JobChange, JobFilter, LineGone, NewJob, NewLabour, NewPart,
    Rescheduling,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "service.plan",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.update",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.reschedule",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.start",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.add_part",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.add_labour",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.remove_line",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.complete",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.cancel",
        kind: "service_job",
        id: "id",
    },
    SubjectDef {
        action: "service.invoice",
        kind: "service_job",
        id: "id",
    },
];

/// A write that answers the job, and the job's screen to open after a form.
fn about_the_job(mut answer: serde_json::Value) -> serde_json::Value {
    let id = answer["id"].clone();
    answer["next"] = serde_json::json!({ "screen": "screen:service.job", "about": { "id": id } });
    answer
}

/// The service jobs planned between two days, for the month (spec 111): at
/// the moment they are planned, each opening its own screen.
async fn on_the_month(
    ctx: &xlarge_platform::context::Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = xlarge_platform::company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, planned_at AS start,
                    string::concat(code, ' ', partner.name) AS title, state,
                    'screen:service.job' AS screen,
                    IF state = 'done' THEN 'success' ELSE 'info' END AS tone
                 FROM service_job
                 WHERE planned_on >= $from AND planned_on <= $to AND state != 'cancelled' {}
                 ORDER BY planned_at LIMIT 2000",
            xlarge_platform::company::READ_AND
        ))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "service.calendar",
            permission: "service.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The service jobs planned between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    on_the_month(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "service.jobs",
            permission: "service.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The service jobs by when they are planned, by state, technician and day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: JobFilter = read(input)?;
                    out(&jobs::jobs(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "service.job",
            permission: "service.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One service job, its parts and labour and what they come to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    xlarge_module_stock::published::with_places(
                        &ctx,
                        out(&jobs::job(&ctx, &at.id).await?)?,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "service.plan",
            permission: "service.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A job at a customer's site, numbered, for a time, given to a technician",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let job: NewJob = read(input)?;
                    Ok(about_the_job(out(&jobs::plan(&ctx, job).await?)?))
                })
            },
        },
        ActionDef {
            name: "service.update",
            permission: "service.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what an open job says, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: JobChange = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &change.id).await?);
                    out(&jobs::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "service.reschedule",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Plan an open job again or give it to another; a technician moves their own within its day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let moving: Rescheduling = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &moving.id).await?);
                    out(&jobs::reschedule(&ctx, moving).await?)
                })
            },
        },
        ActionDef {
            name: "service.start",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a planned job: its technician's or a manager's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &at.id).await?);
                    out(&jobs::start(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "service.add_part",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A part from the job's shelf, at its list price unless another is given",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let part: NewPart = read(input)?;
                    out(&jobs::add_part(&ctx, part).await?)
                })
            },
        },
        ActionDef {
            name: "service.add_labour",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hours of labour on a job, in quarters, at a rate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let labour: NewLabour = read(input)?;
                    out(&jobs::add_labour(&ctx, labour).await?)
                })
            },
        },
        ActionDef {
            name: "service.remove_line",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a line off an open job",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&jobs::remove_line(&ctx, gone).await?)
                })
            },
        },
        ActionDef {
            name: "service.complete",
            permission: "service.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Complete a job in progress with a note: its parts off its shelf, done for good",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let completing: Completing = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &completing.id).await?);
                    out(&jobs::complete(&ctx, completing).await?)
                })
            },
        },
        ActionDef {
            name: "service.cancel",
            permission: "service.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a planned job or one in progress, with a reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let cancelling: Cancelling = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &cancelling.id).await?);
                    out(&jobs::cancel(&ctx, cancelling).await?)
                })
            },
        },
        ActionDef {
            name: "service.invoice",
            permission: "service.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A done job's chargeable lines as an invoice draft for its customer, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&jobs::job_row(ctx.handle(), &at.id).await?);
                    let made = jobs::invoice(&ctx, at).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:invoice.invoice",
                        "about": { "id": made.invoice },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "service.days",
            permission: "service.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each technician's open jobs by day, from today for a week",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&jobs::days(&ctx).await?) }),
        },
        ActionDef {
            name: "service.today",
            permission: "service.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The jobs given to the person asking, for today, by time",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&jobs::today_s(&ctx).await?) }),
        },
        ActionDef {
            name: "service.people",
            permission: "service.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people a job may be given to: those of its company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    out(&jobs::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["service.plan"],
    };
