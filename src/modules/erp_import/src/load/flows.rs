use serde_json::Value;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::sheet;

use super::apply::{apply, refused_file, report};
use super::planning::plan_loaded;
use super::request::{asked, attachment};
use super::screen::{keep_screen, preview_digest, remember, store_row};
use super::{Held, offered_digest, only_the_owner};

pub async fn preview(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let asked = asked(ctx, input).await?;
    let mut rows = Vec::new();
    let mut loaded = Vec::new();
    for file in &asked.files {
        let (attachment, bytes) = attachment(ctx, &file.file).await?;
        let table = if file.role == "pdfs" {
            None
        } else {
            match sheet::read(&attachment.name, &bytes) {
                Ok(table) => Some(table),
                Err(err) => {
                    rows.push(refused_file(&file.role, &attachment.name, err));
                    continue;
                }
            }
        };
        loaded.push(Held {
            role: file.role.clone(),
            id: file.file.clone(),
            name: attachment.name,
            checksum: attachment.checksum,
            bytes,
            table,
            day: file.day.clone(),
        });
    }
    let planned = plan_loaded(ctx, &loaded, false).await?;
    let mut unmapped = Vec::new();
    let mut kept = Vec::new();
    for item in planned {
        match item.part {
            Ok(mut part) => {
                remember(ctx, &item.role, &item.checksum).await?;
                kept.push(item.role);
                unmapped.append(&mut part.unmapped);
                rows.append(&mut part.rows);
            }
            Err(err) => rows.push(refused_file(&item.role, &item.name, err)),
        }
    }
    keep_screen(ctx, &loaded, &kept).await?;
    for row in &rows {
        store_row(ctx, row).await?;
    }
    report(rows, unmapped)
}

pub async fn commit(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let asked = asked(ctx, input).await?;
    let mut loaded = Vec::new();
    for file in &asked.files {
        let (attachment, bytes) = attachment(ctx, &file.file).await?;
        let digest = preview_digest(ctx, &file.role).await?;
        let offered = offered_digest(&attachment.checksum, file.day.as_deref());
        if digest.as_deref() != Some(offered.as_str()) {
            return Err(AppError::new("erp_import.dry_run_required").on_field("file"));
        }
        let table = if file.role == "pdfs" {
            None
        } else {
            Some(sheet::read(&attachment.name, &bytes)?)
        };
        loaded.push(Held {
            role: file.role.clone(),
            id: file.file.clone(),
            name: attachment.name,
            checksum: attachment.checksum,
            bytes,
            table,
            day: file.day.clone(),
        });
    }
    let planned = plan_loaded(ctx, &loaded, true).await?;
    // Each file goes into its module row by row: asked before the first row.
    for part in planned.iter().filter_map(|item| item.part.as_ref().ok()) {
        for module in part.writes_in() {
            ctx.refuse_read_only(module, "erp_import.commit")?;
        }
    }
    // The report is written row by row as each settles, not at the end: the
    // door drops a request at its time limit, and what a dropped load had
    // already made must still be what the screen reads back.
    let kept: Vec<String> = loaded.iter().map(|held| held.role.clone()).collect();
    xlarge_platform::schema::importing(ctx.handle(), async {
        keep_screen(ctx, &loaded, &kept).await?;
        let mut rows = Vec::new();
        let mut unmapped = Vec::new();
        for item in planned {
            let Ok(mut part) = item.part else {
                return Err(AppError::internal("action.bad_output"));
            };
            unmapped.append(&mut std::mem::take(&mut part.unmapped));
            rows.extend(apply(ctx, &item.role, part).await?);
        }
        report(rows, unmapped)
    })
    .await
}
