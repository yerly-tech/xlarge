use serde::Deserialize;
use serde_json::Value;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::plan::{self, Row};

use super::{Held, filled, only_the_owner};

/// The rows the screen lists. Outcome words are dictionary suffixes
/// (`erp_import.outcome.create`), not the report's own sentences.
pub async fn screen_report(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let _: Empty = xlarge_platform::wire::read(input)?;
    let company = company::write_company(ctx.handle(), None)?;
    let (open, companies) = company::bound(ctx.handle());
    let found: Vec<Stored> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT role, external_id, outcome, code FROM erp_import_report
             WHERE company = type::record('company', $company){READ_AND}
             ORDER BY role, line"
        ))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let rows: Vec<Value> = found
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "role": row.role,
                "externalId": row.external_id,
                "outcome": screen_outcome(&row.outcome),
                "code": row.code,
            })
        })
        .collect();
    Ok(serde_json::json!({ "rows": rows }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Debug, Deserialize, SurrealValue)]
struct Stored {
    role: String,
    external_id: String,
    outcome: String,
    #[serde(default)]
    code: Option<String>,
}

fn screen_outcome(outcome: &str) -> &'static str {
    match outcome {
        plan::CREATE => "create",
        plan::LEAVE => "leave",
        plan::REFUSE => "refuse",
        plan::SKIP => "skip",
        "created" => "created",
        "left" => "left",
        "refused" => "refused",
        "skipped" => "skipped",
        _ => "refuse",
    }
}
/// Replace the screen's files and empty its report, in the company this
/// request works in; the caller stores the rows. Digests of other roles stay,
/// so an earlier dry run of a file this call did not offer is still a dry run.
pub(super) async fn keep_screen(ctx: &Ctx, loaded: &[Held], kept: &[String]) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .conn()
        .query("DELETE erp_import_screen WHERE company = type::record('company', $company)")
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    ctx.handle()
        .conn()
        .query("DELETE erp_import_report WHERE company = type::record('company', $company)")
        .bind(("company", company))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    for role in kept {
        let held = loaded
            .iter()
            .find(|one| one.role == *role)
            .ok_or_else(|| AppError::internal("action.bad_output"))?;
        store_file(ctx, held).await?;
    }
    Ok(())
}

async fn store_file(ctx: &Ctx, held: &Held) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    let role = held.role.clone();
    let file = held.id.clone();
    if let Some(day) = filled(held.day.as_deref()) {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_screen SET company = type::record('company', $company),
                 role = $role, file = $file, day = $day",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("day", day))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_screen SET company = type::record('company', $company),
                 role = $role, file = $file",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}

pub(super) async fn store_row(ctx: &Ctx, row: &Row) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    let role = row.role.clone();
    let file = row.file.clone();
    let line = i64::from(row.row);
    let external_id = row.external_id.clone();
    let outcome = row.outcome.clone();
    if let Some(code) = row.code.clone() {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_report SET company = type::record('company', $company),
                 role = $role, file = $file, line = $line,
                 external_id = $external_id, outcome = $outcome, code = $code",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("line", line))
            .bind(("external_id", external_id))
            .bind(("outcome", outcome))
            .bind(("code", code))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_report SET company = type::record('company', $company),
                 role = $role, file = $file, line = $line,
                 external_id = $external_id, outcome = $outcome",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("line", line))
            .bind(("external_id", external_id))
            .bind(("outcome", outcome))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}
/// The digest of this role's dry run in the company this request works in.
pub(super) async fn preview_digest(ctx: &Ctx, role: &str) -> Result<Option<String>> {
    let company = company::write_company(ctx.handle(), None)?;
    let (open, companies) = company::bound(ctx.handle());
    let found: Option<String> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE digest FROM ONLY erp_import_preview
             WHERE company = type::record('company', $company) AND role = $role{READ_AND}"
        ))
        .bind(("company", company))
        .bind(("role", role.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

pub(super) async fn link(
    ctx: &Ctx,
    kind: &str,
    external_id: &str,
    record_id: &str,
    fingerprint: &str,
) -> Result<()> {
    ctx.handle()
        .conn()
        .query(
            "CREATE erp_import_link SET kind = $kind, external_id = $external_id,
             record_id = $record_id, fingerprint = $fingerprint",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .bind(("record_id", record_id.to_string()))
        .bind(("fingerprint", fingerprint.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Keep a dry run's digest in the company this request works in.
pub(super) async fn remember(ctx: &Ctx, role: &str, digest: &str) -> Result<()> {
    let handle = ctx.handle();
    let company = company::write_company(handle, None)?;
    let (open, companies) = company::bound(handle);
    // One value, or none when this file has not been dry-run in this company.
    let found: Option<i64> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE version FROM ONLY erp_import_preview
             WHERE company = type::record('company', $company) AND role = $role{READ_AND}"
        ))
        .bind(("company", company.clone()))
        .bind(("role", role.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if found.is_none() {
        handle
            .conn()
            .query(
                "CREATE erp_import_preview SET company = type::record('company', $company),
                 role = $role, digest = $digest",
            )
            .bind(("company", company))
            .bind(("role", role.to_string()))
            .bind(("digest", digest.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        handle
            .conn()
            .query(
                "UPDATE erp_import_preview SET digest = $digest, version = version + 1
                 WHERE company = type::record('company', $company) AND role = $role",
            )
            .bind(("company", company))
            .bind(("role", role.to_string()))
            .bind(("digest", digest.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}
