//! Purpose, readers and expiry for regulated inspection PDFs (spec 201).
//! Legacy rows wait for a review. Erasure removes an unheld report and marks
//! a held one for expiry when its recorded legal hold ends.

use chrono::{DateTime, Utc};
use serde::Serialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey};
use xlarge_platform::permission::allows_for;
use xlarge_platform::wire::tidy;

use crate::model::{ReportRow, Reviewing};
use crate::reports::{self, REPORT_FIELDS};

pub const READERS: &str = "inspection.read";
pub const RETENTION_READERS: &str = "inspection.retention";
const BATCH: usize = 500;

#[derive(Debug, Clone)]
pub struct Policy {
    pub purpose: String,
    pub retention_until: DateTime<Utc>,
    pub legal_basis: Option<String>,
    pub legal_hold_until: Option<DateTime<Utc>>,
}

impl Policy {
    pub fn choose(
        ctx: &Ctx,
        purpose: &str,
        retention_until: &str,
        legal_basis: Option<String>,
        legal_hold_until: Option<String>,
    ) -> Result<Self> {
        let purpose = tidy(Some(purpose.to_string()))
            .ok_or_else(|| AppError::new("field.required").on_field("purpose"))?;
        let retention_until = future(ctx, retention_until, "retentionUntil")?;
        let legal_basis = tidy(legal_basis);
        let legal_hold_until = tidy(legal_hold_until);
        if legal_basis.is_some() != legal_hold_until.is_some() {
            return Err(AppError::new("inspection.hold_incomplete").on_field("legalBasis"));
        }
        let legal_hold_until = legal_hold_until
            .as_deref()
            .map(|at| future(ctx, at, "legalHoldUntil"))
            .transpose()?;
        if legal_basis.as_deref().is_some_and(str::is_empty) {
            return Err(AppError::new("inspection.hold_incomplete").on_field("legalBasis"));
        }
        Ok(Self {
            purpose,
            retention_until,
            legal_basis,
            legal_hold_until,
        })
    }

    pub fn issue(ctx: &Ctx, purpose: &str, retention_until: &str) -> Result<Self> {
        Self::choose(ctx, purpose, retention_until, None, None)
    }

    pub fn inherited(row: &ReportRow) -> Result<Self> {
        if row.erase_after_hold {
            return Err(AppError::conflict("inspection.erasure_due"));
        }
        Ok(Self {
            purpose: row.purpose.clone().ok_or_else(|| {
                AppError::new("inspection.retention_required").on_field("purpose")
            })?,
            retention_until: row.retention_until.ok_or_else(|| {
                AppError::new("inspection.retention_required").on_field("retentionUntil")
            })?,
            legal_basis: row.legal_basis.clone(),
            legal_hold_until: row.legal_hold_until,
        })
    }

    pub fn held(&self, now: DateTime<Utc>) -> bool {
        self.legal_basis.is_some() && self.legal_hold_until.is_some_and(|until| until > now)
    }

    pub fn readers(&self, now: DateTime<Utc>) -> &'static str {
        if self.held(now) {
            RETENTION_READERS
        } else {
            READERS
        }
    }
}

fn future(ctx: &Ctx, typed: &str, field: &str) -> Result<DateTime<Utc>> {
    let at = xlarge_platform::clock::instant(typed, ctx.timezone())
        .ok_or_else(|| AppError::new("inspection.bad_retention").on_field(field))?;
    if at <= ctx.now() {
        return Err(AppError::new("inspection.retention_future").on_field(field));
    }
    Ok(at)
}

pub fn held(row: &ReportRow, now: DateTime<Utc>) -> bool {
    row.retention_state.as_deref() != Some("expired")
        && row.legal_basis.is_some()
        && row.legal_hold_until.is_some_and(|until| until > now)
}

pub fn may_read(ctx: &Ctx, rows: &[ReportRow]) -> Result<()> {
    if rows.iter().any(|row| held(row, ctx.now()))
        && !allows_for(ctx.principal(), RETENTION_READERS)
    {
        return Err(AppError::forbidden("inspection.retention_only"));
    }
    Ok(())
}

pub async fn queue(ctx: &Ctx, page: Page) -> Result<Listing<ReportRow>> {
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "inspection_report",
            fields: REPORT_FIELDS,
            order_by: "issued_at",
            sort_key: SortKey::Time,
            newest_first: false,
            filter: &["(retention_state ?? 'legacy') = 'legacy'"],
        },
        &page,
        page.query_binds(),
        |row: &ReportRow| Cursor::at(row.issued_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

pub async fn review(ctx: &Ctx, input: Reviewing) -> Result<ReportRow> {
    let found = reports::by_id(ctx, &input.id).await?;
    if found.retention_state.as_deref() == Some("expired") {
        return Err(AppError::conflict("inspection.expired"));
    }
    let policy = Policy::choose(
        ctx,
        &input.purpose,
        &input.retention_until,
        input.legal_basis,
        input.legal_hold_until,
    )?;
    if found.erase_after_hold && !policy.held(ctx.now()) {
        return Err(AppError::conflict("inspection.erasure_due"));
    }
    let readers = policy.readers(ctx.now());
    files::set_read_permission(ctx.handle(), &found.file, readers).await?;
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('inspection_report', $id) SET
                 retention_state = 'active', purpose = $purpose,
                 retention_until = type::datetime($retention_until),
                 legal_basis = $legal_basis ?? NONE,
                 legal_hold_until = IF $has_hold THEN type::datetime($legal_hold_until)
                                    ELSE NONE END,
                 reviewed_by = type::record('app_user', $by),
                 reviewed_at = type::datetime($now), retention_version += 1
             WHERE retention_version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {
                 THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}';
             };",
        )
        .bind("id", &found.id)
        .bind("purpose", policy.purpose)
        .bind("retention_until", policy.retention_until.to_rfc3339())
        .bind("legal_basis", policy.legal_basis)
        .bind("has_hold", policy.legal_hold_until.is_some())
        .bind(
            "legal_hold_until",
            policy
                .legal_hold_until
                .unwrap_or(policy.retention_until)
                .to_rfc3339(),
        )
        .bind("by", ctx.principal().user.clone())
        .bind("now", ctx.now().to_rfc3339())
        .bind("version", input.version)
        .run()
        .await?;
    reports::by_id(ctx, &found.id).await
}

async fn expire(ctx: &Ctx, row: &ReportRow) -> Result<()> {
    if row.retention_state.as_deref() == Some("expired") {
        return Ok(());
    }
    files::expire_regulated(ctx.handle(), ctx.files(), &row.file).await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('inspection_report', $id) SET
                 retention_state = 'expired', expired_at = type::datetime($now),
                 partner_name = NONE, inspector_name = NONE,
                 photo_taker_names = NONE, reason = NONE
             WHERE retention_state != 'expired';",
        )
        .bind("id", &row.id)
        .bind("now", ctx.now().to_rfc3339())
        .run()
        .await
        .map(|_| ())
}

/// Apply an approved erasure to every frozen report of that person. A live
/// legal hold keeps the PDF, restricted to its retention readers, and records
/// that it must go when the hold ends.
pub async fn erase_for(ctx: &Ctx, kind: &str, record: &str) -> Result<usize> {
    if !matches!(kind, "partner" | "employees" | "inspection_report") {
        return Ok(0);
    }
    let mut response = xlarge_platform::erasure::read_table(
        ctx.handle(),
        "inspection_report",
        "inspection",
        1,
        format!(
            "SELECT {REPORT_FIELDS} FROM inspection_report
             WHERE (retention_state ?? 'legacy') != 'expired'
               AND (($kind = 'partner'
                     AND inspection.partner = type::record('partner', $record))
                    OR ($kind = 'employees'
                        AND inspection.inspector = type::record('employees', $record))
                    OR ($kind = 'inspection_report'
                        AND id = type::record('inspection_report', $record)))"
        ),
        vec![("kind", kind.into()), ("record", record.into())],
    )
    .await?;
    let rows: Vec<ReportRow> = response.take(0).map_err(AppError::from)?;
    let mut changed = 0;
    for row in rows {
        if held(&row, ctx.now()) {
            files::set_read_permission(ctx.handle(), &row.file, RETENTION_READERS).await?;
            ctx.handle()
                .guarded(
                    "UPDATE type::record('inspection_report', $id) SET erase_after_hold = true",
                )
                .bind("id", &row.id)
                .run()
                .await?;
        } else {
            expire(ctx, &row).await?;
        }
        changed += 1;
    }
    Ok(changed)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Swept {
    pub expired: usize,
    pub released: usize,
}

/// Expire reports whose retention or deferred erasure is due, and restore the
/// ordinary inspection readers when a legal hold ends before the retention does.
pub async fn sweep(ctx: &Ctx) -> Result<Swept> {
    let now = ctx.now().to_rfc3339();
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {REPORT_FIELDS} FROM inspection_report
             WHERE retention_state = 'active'
               AND ((erase_after_hold = true
                     AND (legal_hold_until = NONE
                          OR legal_hold_until <= type::datetime($now)))
                    OR (retention_until <= type::datetime($now)
                        AND (legal_hold_until = NONE
                             OR legal_hold_until <= type::datetime($now))))
             ORDER BY id LIMIT {BATCH};
             SELECT {REPORT_FIELDS} FROM inspection_report
             WHERE retention_state = 'active'
               AND legal_hold_until != NONE
               AND legal_hold_until <= type::datetime($now)
               AND retention_until > type::datetime($now)
             ORDER BY id LIMIT {BATCH};"
        ))
        .bind(("now", now))
        .await
        .map_err(AppError::from)?;
    let due: Vec<ReportRow> = response.take(0).map_err(AppError::from)?;
    let released: Vec<ReportRow> = response.take(1).map_err(AppError::from)?;
    let mut expired = 0;
    for row in due {
        expire(ctx, &row).await?;
        expired += 1;
    }
    let mut opened = 0;
    for row in released {
        match files::set_read_permission(ctx.handle(), &row.file, READERS).await {
            Ok(_) => opened += 1,
            Err(err) if err.code == "files.not_found" => {}
            Err(err) => return Err(err),
        }
    }
    Ok(Swept {
        expired,
        released: opened,
    })
}
