//! The frozen report (spec 158). Issuing writes a file and keeps its digest.
//! An amendment writes a second file that names the first number and the
//! reason, and marks the first replaced. The signature is set once, the way
//! a laboratory report's is, for when signatures are on. They are not in
//! this build.

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{REGULATE, RESTRICT};
use xlarge_platform::ids;
use xlarge_platform::report::{Block, Column, Line, Table};
use xlarge_platform::series;

use crate::model::{Amending, Inspection, Issuing, ReportRow};
use crate::retention::{self, Policy};
use crate::visits::{self, SERIES, inspection};

pub(crate) const REPORT_FIELDS: &str = "record::id(id) AS id, \
     record::id(inspection) AS inspection, number, revision, file, digest, amends, reason, \
     IF replaced_by = NONE THEN NONE ELSE record::id(replaced_by) END AS replaced_by, signature, \
     partner_name, inspector_name, photo_taker_names, retention_state, purpose, retention_until, \
     legal_basis, legal_hold_until, erase_after_hold, expired_at, \
     IF reviewed_by = NONE THEN NONE ELSE record::id(reviewed_by) END AS reviewed_by, \
     reviewed_at, retention_version, issued_at";

fn verdict(value: Option<&str>) -> String {
    match value {
        Some("in_order") => "In order".into(),
        Some("not_in_order") => "Not in order".into(),
        Some("not_applicable") => "Not applicable".into(),
        _ => String::new(),
    }
}

/// The page that is frozen: the checklist, the photos, the conclusion.
pub async fn page(
    ctx: &Ctx,
    found: &Inspection,
    number: &str,
    amends: Option<&str>,
    reason: Option<&str>,
) -> Result<Table> {
    let columns = vec![
        Column::new("position", "Item"),
        Column::new("item", "Check"),
        Column::new("verdict", "Verdict"),
        Column::new("note", "Note"),
    ];
    let rows = found
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "position": line.position,
                "item": line.text,
                "verdict": verdict(line.verdict.as_deref()),
                "note": line.note.clone().unwrap_or_default(),
            })
        })
        .collect();
    let photos = if found.photos.is_empty() {
        "No photo.".into()
    } else {
        let mut lines = Vec::new();
        for photo in &found.photos {
            let who =
                match xlarge_module_employees::published::of_user(ctx.handle(), &photo.taken_by)
                    .await?
                {
                    Some(card) => card.name,
                    None => photo.taken_by.clone(),
                };
            lines.push(format!(
                "{} · {} · {} · {}",
                photo.name,
                who,
                photo.taken_at.to_rfc3339(),
                photo.checksum
            ));
        }
        lines.join("\n")
    };
    let inspector = found.row.inspector_name.clone().unwrap_or_default();
    let mut blocks = Vec::new();
    if let Some(amends) = amends {
        blocks.push(Block::Text {
            label: Some("Amends".into()),
            text: format!("{number} amends {amends}. {}", reason.unwrap_or("")),
        });
    }
    blocks.push(Block::Lines {
        lines: vec![
            Line {
                label: "Number".into(),
                value: number.into(),
            },
            Line {
                label: "Customer".into(),
                value: found.row.partner_name.clone().unwrap_or_default(),
            },
            Line {
                label: "Item".into(),
                value: found.row.item.clone(),
            },
            Line {
                label: "Site".into(),
                value: found.row.site.clone().unwrap_or_default(),
            },
            Line {
                label: "Day".into(),
                value: found.row.planned_on.clone(),
            },
            Line {
                label: "Region".into(),
                value: found.row.region_name.clone().unwrap_or_default(),
            },
            Line {
                label: "Scheme".into(),
                value: found.row.scheme_name.clone().unwrap_or_default(),
            },
        ],
    });
    blocks.push(Block::Table);
    blocks.push(Block::Text {
        label: Some("Photos".into()),
        text: photos,
    });
    blocks.push(Block::Text {
        label: Some("Conclusion".into()),
        text: found.row.conclusion.clone().unwrap_or_default(),
    });
    blocks.push(Block::Signatures {
        lines: vec![Line {
            label: "Inspector".into(),
            value: inspector,
        }],
    });
    let workspace = xlarge_platform::tenant::get_by_handle(ctx)
        .await
        .ok()
        .map(|tenant| tenant.name)
        .filter(|name| !name.is_empty());
    let title = format!("Inspection {number}");
    let footer = match workspace {
        Some(name) => format!("{name} · {title}"),
        None => title.clone(),
    };
    Ok(Table::new(title, columns, rows)
        .with_blocks(blocks)
        .with_logo(xlarge_platform::branding::logo_bytes(ctx.handle(), ctx.files()).await)
        .with_footer(footer))
}

async fn current(ctx: &Ctx, inspection_id: &str) -> Result<Option<ReportRow>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {REPORT_FIELDS} FROM inspection_report
             WHERE inspection = type::record('inspection', $id) AND replaced_by = NONE
             ORDER BY id LIMIT 1"
        ))
        .bind(("id", inspection_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReportRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

pub async fn by_id(ctx: &Ctx, id: &str) -> Result<ReportRow> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {REPORT_FIELDS} FROM type::record('inspection_report', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ReportRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("inspection.no_such_report").on_field("id"))
}

/// What one freeze writes: the number on the page, and, for an amendment,
/// the first number, the reason, the file it replaces and the series take.
struct Freezing {
    number: String,
    revision: i64,
    amends: Option<String>,
    reason: Option<String>,
    previous: Option<String>,
    take: Option<String>,
    policy: Policy,
}

struct Snapshot {
    partner: Option<String>,
    inspector: Option<String>,
    photo_takers: Option<String>,
}

async fn snapshot(ctx: &Ctx, found: &Inspection) -> Result<Snapshot> {
    let mut photo_takers = Vec::new();
    for photo in &found.photos {
        let name = match xlarge_module_employees::published::of_user(ctx.handle(), &photo.taken_by)
            .await?
        {
            Some(card) => card.name,
            None => photo.taken_by.clone(),
        };
        photo_takers.push(name);
    }
    Ok(Snapshot {
        partner: found.row.partner_name.clone(),
        inspector: found.row.inspector_name.clone(),
        photo_takers: (!photo_takers.is_empty()).then(|| photo_takers.join("\n")),
    })
}

async fn freeze(ctx: &Ctx, found: &Inspection, freezing: Freezing) -> Result<ReportRow> {
    let Freezing {
        number,
        revision,
        amends,
        reason,
        previous,
        take,
        policy,
    } = freezing;
    let snapshot = snapshot(ctx, found).await?;
    let table = page(ctx, found, &number, amends.as_deref(), reason.as_deref()).await?;
    let bytes = xlarge_platform::report::to_pdf(&table)?;
    let attached = xlarge_platform::files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        &ctx.principal().user,
        xlarge_platform::files::NewAttachment {
            name: &format!("{}.pdf", number.replace('/', "-")),
            content_type: "application/pdf",
            bytes,
            about: Some(format!("inspection:{}", found.row.id)),
            retention: xlarge_platform::files::Retention::Scratch,
        },
    )
    .await?;
    let id = ids::new_id();
    let take = take.unwrap_or_default();
    // The unique report_guard refuses a second current writer even when both
    // counted before either committed. The new row is written before
    // the previous one is marked replaced, which is why the check is first.
    let written = ctx
        .handle()
        .guarded(format!(
            "{take}
             IF $revision = 0 AND count(SELECT id FROM inspection_report
                 WHERE inspection = type::record('inspection', $inspection)
                   AND replaced_by = NONE) > 0 {{
                 THROW '{{\"code\":\"inspection.issued\",\"field\":\"state\"}}';
             }};
             IF $revision > 0 AND count(SELECT id FROM inspection_report
                 WHERE inspection = type::record('inspection', $inspection)
                   AND replaced_by = NONE) != 1 {{
                 THROW '{{\"code\":\"inspection.no_such_report\",\"field\":\"id\"}}';
             }};
             CREATE type::record('inspection_report', $id) SET
                 inspection = type::record('inspection', $inspection),
                 number = $number, revision = $revision, file = $file, digest = $digest,
                 amends = $amends ?? NONE, reason = $reason ?? NONE,
                 partner_name = $partner_name ?? NONE,
                 inspector_name = $inspector_name ?? NONE,
                 photo_taker_names = $photo_taker_names ?? NONE,
                 retention_state = 'active', purpose = $purpose,
                 retention_until = type::datetime($retention_until),
                 legal_basis = $legal_basis ?? NONE,
                 legal_hold_until = IF $has_hold THEN type::datetime($legal_hold_until)
                                    ELSE NONE END,
                 issued_by = type::record('app_user', $by), issued_at = time::now();
             {REGULATE};
             {RESTRICT};
             IF $previous != NONE {{
                 UPDATE type::record('inspection_report', $previous) SET
                     replaced_by = type::record('inspection_report', $id);
             }};"
        ))
        .bind("id", &id)
        .bind("inspection", &found.row.id)
        .bind("number", number.to_string())
        .bind("revision", revision)
        .bind("file", attached.id.clone())
        .bind("digest", attached.checksum.clone())
        .bind("amends", amends)
        .bind("reason", reason)
        .bind("partner_name", snapshot.partner)
        .bind("inspector_name", snapshot.inspector)
        .bind("photo_taker_names", snapshot.photo_takers)
        .bind("purpose", policy.purpose.clone())
        .bind("retention_until", policy.retention_until.to_rfc3339())
        .bind("legal_basis", policy.legal_basis.clone())
        .bind("has_hold", policy.legal_hold_until.is_some())
        .bind(
            "legal_hold_until",
            policy
                .legal_hold_until
                .unwrap_or(policy.retention_until)
                .to_rfc3339(),
        )
        .bind("read_permission", policy.readers(ctx.now()))
        .bind("by", ctx.principal().user.clone())
        .bind("previous", previous)
        .run()
        .await;
    match written {
        Ok(_) => by_id(ctx, &id).await,
        Err(err) => {
            if let Err(remove_err) =
                xlarge_platform::files::remove(ctx.handle(), ctx.files(), &attached.id).await
            {
                tracing::error!(file = %attached.id, code = %remove_err.code, "a scratch report file could not be removed");
            }
            if err.code == "db.duplicate" {
                Err(AppError::new("inspection.issued").on_field("state"))
            } else {
                Err(err)
            }
        }
    }
}

/// Freeze the report. The number is the inspection's own.
pub async fn issue(ctx: &Ctx, at: Issuing) -> Result<Inspection> {
    let handle = ctx.handle();
    let found = inspection(handle, &at.id).await?;
    visits::may_do(ctx, &found.row).await?;
    if found.row.version != at.version {
        return Err(AppError::new("inspection.stale").on_field("version"));
    }
    if found.row.state != "done" {
        return Err(AppError::new("inspection.not_done").on_field("state"));
    }
    if found
        .row
        .conclusion
        .as_deref()
        .is_none_or(|text| text.trim().is_empty())
    {
        return Err(AppError::new("inspection.no_conclusion").on_field("conclusion"));
    }
    if found.has_report {
        return Err(AppError::new("inspection.issued").on_field("state"));
    }
    let policy = Policy::issue(ctx, &at.purpose, &at.retention_until)?;
    freeze(
        ctx,
        &found,
        Freezing {
            number: found.row.code.clone(),
            revision: 0,
            amends: None,
            reason: None,
            previous: None,
            take: None,
            policy,
        },
    )
    .await?;
    inspection(handle, &found.row.id).await
}

/// A second file. It names the first number and the reason. The first is
/// marked replaced. The number is the next of the inspection's series.
pub async fn amend(ctx: &Ctx, input: Amending) -> Result<Inspection> {
    let handle = ctx.handle();
    let found = inspection(handle, &input.id).await?;
    if !visits::admin(ctx) {
        return Err(AppError::forbidden("inspection.not_yours"));
    }
    retention::may_read(ctx, &found.reports)?;
    if found.row.version != input.version {
        return Err(AppError::new("inspection.stale").on_field("version"));
    }
    let reason = input.reason.trim();
    if reason.is_empty() {
        return Err(AppError::new("inspection.say_why").on_field("reason"));
    }
    let Some(previous) = current(ctx, &found.row.id).await? else {
        return Err(AppError::not_found("inspection.no_such_report").on_field("id"));
    };
    let policy = Policy::inherited(&previous)?;
    visits::the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    // One writer in this process at a time, from the preview through the take.
    // The page has to name the number, and the take lives in the freeze so a
    // refused write puts the number back. The preview is that same number.
    let _hold = series::hold(handle).await;
    let number = series::preview(handle, SERIES, ctx.timezone()).await?;
    freeze(
        ctx,
        &found,
        Freezing {
            number,
            revision: previous.revision + 1,
            amends: Some(found.row.code.clone()),
            reason: Some(reason.to_string()),
            previous: Some(previous.id.clone()),
            take: Some(take),
            policy,
        },
    )
    .await?;
    drop(_hold);
    inspection(handle, &found.row.id).await
}

/// Set the signature once, and only while the bytes are still the digest.
///
/// Spec 098 lives outside this build. It calls this when signatures are on.
pub async fn sign(ctx: &Ctx, id: &str, signature: &str) -> Result<ReportRow> {
    let signature = signature.trim();
    if signature.is_empty() {
        return Err(AppError::new("field.required").on_field("signature"));
    }
    let row = by_id(ctx, id).await?;
    retention::may_read(ctx, std::slice::from_ref(&row))?;
    if row.signature.is_some() {
        return Err(AppError::conflict("inspection.already_signed"));
    }
    let (attachment, _) =
        xlarge_platform::files::read(ctx.handle(), ctx.files(), &row.file).await?;
    if attachment.checksum != row.digest {
        return Err(AppError::conflict("inspection.file_changed"));
    }
    ctx.handle()
        .guarded(
            "UPDATE type::record('inspection_report', $id) SET signature = $signature
             WHERE signature = NONE AND digest = $digest;",
        )
        .bind("id", id.to_string())
        .bind("signature", signature.to_string())
        .bind("digest", row.digest.clone())
        .run()
        .await?;
    let signed = by_id(ctx, id).await?;
    if signed.signature.as_deref() != Some(signature) {
        return Err(AppError::conflict("inspection.already_signed"));
    }
    Ok(signed)
}
