use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::tidy;

use crate::model::{
    At, ById, Change, Filter, LockAsked, NewProgramme, NewReading, ReadingsOf, Reissue,
};

use super::{
    THROUGH_INSTRUMENT, day, due, enrol, figures, get, list, lock_status, overview, reading,
    readings, record, reissue, retire, update, usable,
};

// ─────────────────────────────── the doors ───────────────────────────

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record. A reading's answer names the programme.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "calibration.enrol",
        kind: "calibration",
        id: "id",
    },
    SubjectDef {
        action: "calibration.record",
        kind: "calibration",
        id: "calibration",
    },
    SubjectDef {
        action: "calibration.reissue",
        kind: "calibration",
        id: "calibration",
    },
    SubjectDef {
        action: "calibration.retire",
        kind: "calibration",
        id: "id",
    },
];

/// The instruments whose calibration falls due between two days, for the
/// month (spec 111): opening the instrument's own screen.
async fn due_on_the_month(
    ctx: &xlarge_platform::context::Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = xlarge_platform::company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(equipment) AS id, current.due_on AS day,
                    string::concat(equipment.code, ' ', equipment.name) AS title,
                    'screen:equipment.item' AS screen,
                    IF current.due_on < $today THEN 'danger' ELSE 'warning' END AS tone
                 FROM calibration
                 WHERE state = 'active' AND current != NONE AND equipment != NONE
                   AND current.due_on >= $from AND current.due_on <= $to
                   AND {THROUGH_INSTRUMENT}
                 ORDER BY day"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("today", ctx.today().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "calibration.calendar",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments whose calibration falls due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    due_on_the_month(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "calibration.lock_status",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "May this instrument be used for a measurement on this day?",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: LockAsked = xlarge_platform::wire::read(input)?;
                    let on_day = match tidy(asked.on_day) {
                        Some(text) => day(&text, "onDay")?,
                        None => ctx.today().to_string(),
                    };
                    answer(lock_status(ctx.handle(), &asked.equipment, &on_day).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.due",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Instruments whose calibration runs out within thirty days, or already has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    answer(due(ctx.handle(), &ctx.today().to_string(), 30, page).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.list",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of instruments under calibration control, with what the lock says today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(
                        list(
                            ctx.handle(),
                            page,
                            filter.include_retired,
                            &ctx.today().to_string(),
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "calibration.usable",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments that may be used for a measurement today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    answer(usable(ctx.handle(), page, &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.get",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One calibration programme by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    answer(get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.readings",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of one programme's readings, revisions included",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let of: ReadingsOf = xlarge_platform::wire::read(input)?;
                    answer(readings(ctx.handle(), page, &of.calibration).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.enrol",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put an instrument under calibration control",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewProgramme = xlarge_platform::wire::read(input)?;
                    answer(enrol(ctx.handle(), &ctx.principal().user, input).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.update",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a programme's interval or note",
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
            name: "calibration.retire",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take an instrument out of calibration control, for good",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    answer(retire(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.record",
            permission: "calibration.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Record a calibration reading from its certificate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewReading = xlarge_platform::wire::read(input)?;
                    record(
                        ctx.handle(),
                        &ctx.principal().user,
                        &ctx.today().to_string(),
                        input,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "calibration.reissue",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Issue a corrected revision of a reading, with the reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reissue = xlarge_platform::wire::read(input)?;
                    ctx.remember(&reading(ctx.handle(), &input.record).await?);
                    answer(
                        reissue(
                            ctx.handle(),
                            &ctx.principal().user,
                            &ctx.today().to_string(),
                            input,
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "calibration.figures",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments under calibration control by what the lock says of them today, for the first screen's chart",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { figures(ctx.handle(), &ctx.today().to_string()).await })
            },
        },
        ActionDef {
            name: "calibration.overview",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Calibration on the management overview: overdue and due within a month now, and calibrations done in a period against the period before",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    overview(ctx.handle(), ctx.today().date, &period).await
                })
            },
        },
    ];
    // What falls due inside a coming booking (spec 034).
    defs.extend(crate::bookings::definitions());
    defs
}
