//! Service jobs at a customer's site (spec 090): planned, given to a
//! technician, rescheduled, started, their parts and labour written, completed
//! once and invoiced once.
//!
//! Completing keeps its progress on the job because the parts are stock's:
//! the job out of progress at the version read, each part off the shelf with
//! its pre-issue balance and issued count recorded, and the job done. A retry
//! resumes that count; a short part rolls the issued parts back one at a time,
//! and a failed put-back remains resumable instead of stranding the job.

use rust_decimal::{Decimal, RoundingStrategy};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::permission::allows_for;
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    At, Cancelling, Invoiced, Job, JobChange, JobFilter, JobRow, NewJob, Person, Rescheduling,
    TechnicianDay, Used, UsedView,
};

mod completion;
mod lines;

pub use completion::complete;
pub use lines::{add_labour, add_part, remove_line};

/// The series a job is numbered from: SRV-2026-0001.
pub const SERIES: &str = "service.job";

/// A calendar screen is a summary, not an export; the paged job list is how a
/// larger set is read. This bound needs no owner override because no records
/// are changed and the full list remains available page by page.
const MOST_SCHEDULED: usize = 2000;

const JOB_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, code, record::id(partner) AS partner, \
     partner.name AS partner_name, site, \
     IF technician = NONE THEN NONE ELSE technician.email END AS technician, \
     IF technician = NONE THEN NONE ELSE record::id(technician) END AS technician_id, \
     planned_at, planned_on, shelf, description, state, used, note, reason, started_at, \
     done_at, invoice, version";

fn admin(ctx: &Ctx) -> bool {
    allows_for(ctx.principal(), "service.admin")
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("service.stale")
        .with("id", id)
        .on_field("version")
}

/// An amount rounded to a currency's places and written with all of them.
fn at_places(amount: Decimal, places: u32) -> Decimal {
    let mut rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(places);
    rounded
}

async fn places(ctx: &Ctx) -> Result<u32> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    Ok(
        xlarge_module_currency::published::by_code(ctx.handle(), &base)
            .await?
            .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2)),
    )
}

async fn person(handle: &Handle, email: &str) -> Result<String> {
    xlarge_platform::identity::get_user(handle, email.trim())
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("service.no_such_person")
                .with("email", email)
                .on_field("technician")
        })
}

/// Somebody who may be given a job of this company.
async fn a_technician(handle: &Handle, named: &str, company: &str) -> Result<String> {
    xlarge_platform::identity::person_for_work(handle, named, company)
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("service.no_such_person")
                .with("email", named)
                .on_field("technician")
        })
}

/// The instant a person meant, typed where the workspace is, and its day.
fn when(ctx: &Ctx, typed: &str, field: &str) -> Result<(String, String)> {
    let at = xlarge_platform::clock::instant(typed, ctx.timezone())
        .ok_or_else(|| AppError::new("service.bad_time").on_field(field))?;
    let day = xlarge_platform::clock::LocalDay::of(at, ctx.timezone())
        .date
        .format("%Y-%m-%d")
        .to_string();
    Ok((at.to_rfc3339(), day))
}

async fn the_series(handle: &Handle, key: &str) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: "SRV-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub async fn job_row(handle: &Handle, id: &str) -> Result<JobRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {JOB_FIELDS} FROM type::record('service_job', $id) WHERE {}",
            company::READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<JobRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("service.no_such_job"))
}

/// What a job's lines come to: each line's net at the currency's places, its
/// VAT on that net, and their sums; and the chargeable lines' gross.
pub fn totals(lines: &[Used], places: u32) -> (Vec<UsedView>, Decimal, Decimal, Decimal) {
    let mut views = Vec::new();
    let (mut net, mut vat, mut charged) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for (at, line) in lines.iter().enumerate() {
        let line_net = at_places(line.qty * line.price, places);
        let line_vat = at_places(line_net * line.rate / Decimal::ONE_HUNDRED, places);
        net += line_net;
        vat += line_vat;
        if line.chargeable {
            charged += line_net + line_vat;
        }
        views.push(UsedView {
            position: at + 1,
            line: line.clone(),
            net: line_net,
            tax: line_vat,
            gross: line_net + line_vat,
        });
    }
    (views, net, vat, charged)
}

fn has_invoice(ctx: &Ctx) -> bool {
    ctx.workspace_has("invoice")
}

/// A job, its lines and their totals.
pub async fn job(ctx: &Ctx, id: &str) -> Result<Job> {
    let row = job_row(ctx.handle(), id).await?;
    let (views, net, vat, charged) = totals(&row.used, places(ctx).await?);
    let open = still_open(&row).is_ok();
    let can_work = open && may_work(ctx, &row).is_ok();
    Ok(Job {
        open,
        can_work,
        can_start: can_work && row.state == "planned",
        can_complete: can_work && row.state == "in_progress",
        can_reassign: open && admin(ctx),
        time_only: can_work && !admin(ctx),
        planned: row.state == "planned",
        in_progress: row.state == "in_progress",
        done: row.state == "done",
        invoiceable: has_invoice(ctx)
            && row.state == "done"
            && row.invoice.is_none()
            && row.used.iter().any(|line| line.chargeable),
        views,
        net,
        vat,
        gross: net + vat,
        charged,
        row,
    })
}

/// The jobs, by when they are planned: by state, technician and day.
pub async fn jobs(ctx: &Ctx, page: Page, filter: JobFilter) -> Result<Listing<JobRow>> {
    let handle = ctx.handle();
    let mut conditions: Vec<&'static str> = vec![company::READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(email) = tidy(filter.technician) {
        conditions.push("technician = type::record('app_user', $technician)");
        binds.push((
            "technician",
            serde_json::json!(person(handle, &email).await?),
        ));
    }
    if let Some(day) = tidy(filter.day) {
        conditions.push("planned_on = $day");
        binds.push(("day", serde_json::json!(day)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(description) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "service_job",
            fields: JOB_FIELDS,
            order_by: "planned_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &JobRow| Cursor::at(row.planned_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

/// The person given a job, or the one it was taken from, is told once.
async fn tell(handle: &Handle, job: &JobRow, person: &str, given: bool) {
    let (code, rule) = if given {
        ("service.told.job_given", "service.job_given")
    } else {
        ("service.told.job_taken", "service.job_taken")
    };
    let mut told = Message::to(To::Person(person.to_string()), code)
        .with(serde_json::json!({ "code": job.code, "day": job.planned_on }))
        .pointing_at("screen:service.job");
    told.rule = Some(format!("{rule}:{}:{person}:{}", job.id, job.version));
    told.about = Some(job.id.clone());
    if let Err(err) = notify::raise(handle, told).await {
        tracing::warn!(code = %err.code, "a technician was not told of a job");
    }
}

/// A shelf of the job's own company.
async fn shelf_named(handle: &Handle, code: &str, company: &str) -> Result<String> {
    xlarge_module_stock::published::shelf_in_company(handle, code, company)
        .await?
        .ok_or_else(|| AppError::not_found("service.no_such_shelf").on_field("shelf"))
}

/// A job planned for a customer, numbered, at its site, from its shelf.
pub async fn plan(ctx: &Ctx, input: NewJob) -> Result<JobRow> {
    let handle = ctx.handle();
    let customer = xlarge_module_partners::published::fiscal_of(handle, &input.partner)
        .await?
        .ok_or_else(|| AppError::not_found("service.no_such_customer").on_field("partner"))?;
    // The customer's own address, where nobody wrote another.
    let site = tidy(input.site).or_else(|| {
        let parts: Vec<String> = [customer.address, customer.city]
            .into_iter()
            .flatten()
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    });
    let (at, day) = when(ctx, &input.planned_at, "plannedAt")?;
    let company = company::write_company(handle, None)?;
    let technician = match tidy(input.technician) {
        Some(email) => Some(a_technician(handle, &email, &company).await?),
        None => None,
    };
    let company = company::write_company(handle, None)?;
    let shelf = match tidy(input.shelf) {
        Some(code) => shelf_named(handle, &code, &company).await?,
        None => xlarge_module_stock::published::first_shelf_in_company(handle, &company)
            .await?
            .ok_or_else(|| AppError::new("service.no_shelf").on_field("shelf"))?,
    };
    let series_key = company::series_key(SERIES, &company);
    the_series(handle, &series_key).await?;
    let period = day[..4].to_owned();
    let take = series::taking(&series_key, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, &series_key, &period, async {
        handle
            .conn()
            .query(
                "SELECT VALUE code FROM service_job
             WHERE company = type::record('company', $company)",
            )
            .bind(("company", company.clone()))
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('service_job', $id) SET code = $code,
                 company = type::record('company', $company),
                 partner = type::record('partner', $partner),
                 site = $site ?? NONE,
                 technician = IF $technician THEN type::record('app_user', $technician) ELSE NONE END,
                 planned_at = <datetime>$at, planned_on = $day, shelf = $shelf,
                 description = $description;"
        ))
        .bind("id", &id)
        .bind("company", company)
        .bind("partner", input.partner.trim())
        .bind("site", site)
        .bind("technician", technician.clone())
        .bind("at", at)
        .bind("day", day)
        .bind("shelf", shelf)
        .bind("description", input.description.trim())
        .run()
        .await?;
    drop(_one_at_a_time);
    let row = job_row(handle, &id).await?;
    if let Some(technician) = technician
        && technician != ctx.principal().user
    {
        tell(handle, &row, &technician, true).await;
    }
    Ok(row)
}

/// What a job's card says, while it is open.
pub async fn update(ctx: &Ctx, change: JobChange) -> Result<JobRow> {
    let handle = ctx.handle();
    let job = job_row(handle, &change.id).await?;
    still_open(&job)?;
    let shelf = match tidy(change.shelf) {
        Some(code) => Some(shelf_named(handle, &code, &job.company).await?),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('service_job', $id) SET
                 description = $description ?? description,
                 site = IF $set_site THEN $site ?? NONE ELSE site END,
                 shelf = $shelf ?? shelf,
                 version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("description", tidy(change.description))
        .bind("set_site", change.site.is_some())
        .bind("site", tidy(change.site.flatten()))
        .bind("shelf", shelf)
        .run()
        .await?;
    job_row(handle, &change.id).await
}

/// Planned again, or given to another, while open. A manager's or the
/// owner's; the technician's own, to another time of the same day.
pub async fn reschedule(ctx: &Ctx, input: Rescheduling) -> Result<JobRow> {
    let handle = ctx.handle();
    let before = job_row(handle, &input.id).await?;
    if before.version != input.version {
        return Err(stale(&input.id));
    }
    still_open(&before)?;
    let (planned_at, typed_in) = match (input.planned_at, tidy(input.planned_time)) {
        (at, None) => (at, "plannedAt"),
        (None, Some(time)) => (Some(format!("{}T{time}", before.planned_on)), "plannedTime"),
        _ => return Err(AppError::new("service.bad_time").on_field("plannedTime")),
    };
    let planned = match planned_at
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(typed) => Some(when(ctx, typed, typed_in)?),
        None => None,
    };
    let technician = match input.technician.map(tidy) {
        Some(Some(email)) => Some(Some(a_technician(handle, &email, &before.company).await?)),
        Some(None) => Some(None),
        None => None,
    };
    if !admin(ctx) {
        let theirs = may_work(ctx, &before).is_ok();
        let same_day = planned
            .as_ref()
            .is_none_or(|(_, day)| *day == before.planned_on);
        if !theirs || technician.is_some() || !same_day {
            return Err(AppError::forbidden("service.not_yours_to_move"));
        }
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('service_job', $id) SET
                 planned_at = IF $at THEN <datetime>$at ELSE planned_at END,
                 planned_on = $day ?? planned_on,
                 technician = IF $set_technician = false THEN technician
                              ELSE IF $technician THEN type::record('app_user', $technician) ELSE NONE END,
                 version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("at", planned.as_ref().map(|(at, _)| at.clone()))
        .bind("day", planned.map(|(_, day)| day))
        .bind("set_technician", technician.is_some())
        .bind("technician", technician.clone().flatten())
        .run()
        .await?;
    let row = job_row(handle, &input.id).await?;
    if row.technician_id != before.technician_id {
        let me = ctx.principal().user.clone();
        if let Some(old) = before.technician_id.as_deref().filter(|old| *old != me) {
            tell(handle, &row, old, false).await;
        }
        if let Some(new) = row.technician_id.as_deref().filter(|new| *new != me) {
            tell(handle, &row, new, true).await;
        }
    }
    Ok(row)
}

/// A job is changed while it is planned or in progress; a done or cancelled
/// one is kept as it was (docs/invariants.md 1072).
fn still_open(job: &JobRow) -> Result<()> {
    match job.state.as_str() {
        "planned" | "in_progress" => Ok(()),
        "done" | "cancelled" => Err(AppError::new("service.done").on_field("state")),
        _ => Err(AppError::new("service.not_open").on_field("state")),
    }
}

/// Whether this person works on the job: its technician, or a manager or the
/// owner.
fn may_work(ctx: &Ctx, job: &JobRow) -> Result<()> {
    if admin(ctx) || job.technician_id.as_deref() == Some(ctx.principal().user.as_str()) {
        Ok(())
    } else {
        Err(AppError::forbidden("service.not_your_job"))
    }
}

/// Started, by its technician or a manager.
pub async fn start(ctx: &Ctx, at: At) -> Result<JobRow> {
    let handle = ctx.handle();
    let job = job_row(handle, &at.id).await?;
    may_work(ctx, &job)?;
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('service_job', $id) SET state = 'in_progress',
                 started_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'planned' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    job_row(handle, &at.id).await
}

/// Cancelled with a reason, from planned or in progress: a manager's.
pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<JobRow> {
    let handle = ctx.handle();
    let _ = job_row(handle, &input.id).await?;
    let reason = input.reason.trim().to_string();
    if reason.is_empty() {
        return Err(AppError::new("service.reason_needed").on_field("reason"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('service_job', $id) SET state = 'cancelled',
                 reason = $reason, cancelled_at = time::now(), version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("reason", reason)
        .run()
        .await?;
    job_row(handle, &input.id).await
}

/// A done job's chargeable lines as an invoice draft of the job's own company
/// for its customer, once.
pub async fn invoice(ctx: &Ctx, at: At) -> Result<Invoiced> {
    let handle = ctx.handle();
    if !has_invoice(ctx) {
        return Err(AppError::new("service.no_invoice"));
    }
    let job = job_row(handle, &at.id).await?;
    if job.version != at.version {
        return Err(stale(&at.id));
    }
    if job.state != "done" {
        return Err(AppError::new("service.not_done").on_field("state"));
    }
    if job.invoice.is_some() {
        return Err(AppError::new("service.invoiced"));
    }
    let lines: Vec<xlarge_module_invoice::published::DraftLine> = job
        .used
        .iter()
        .filter(|line| line.chargeable)
        .map(|line| xlarge_module_invoice::published::DraftLine {
            product: line.sku.clone(),
            description: format!("{}: {}", job.code, line.name),
            qty: line.qty,
            unit_price: line.price,
            discount: None,
            loyalty_discount: 0,
            vat_code: line.vat.clone(),
        })
        .collect();
    if lines.is_empty() {
        return Err(AppError::new("service.nothing_to_invoice"));
    }
    let count = lines.len();
    let mut spare = handle
        .conn()
        .query("SELECT VALUE spare_draft FROM type::record('service_job', $id)")
        .bind(("id", at.id.clone()))
        .await
        .map_err(AppError::from)?;
    let spare_draft: Option<String> = spare.take(0).map_err(AppError::from)?;
    let (drafted, mark_version) = if let Some(spare) = spare_draft {
        (spare, at.version)
    } else {
        let drafted = xlarge_module_invoice::published::draft_in_company(
            ctx,
            xlarge_module_invoice::published::DraftInvoice {
                partner: job.partner.clone(),
                note: Some(format!("{}: {}", job.code, job.description)),
                lines,
            },
            &job.company,
        )
        .await?;
        let held = handle
            .guarded(
                "LET $held = (UPDATE type::record('service_job', $id) SET spare_draft = $invoice,
                     version = version + 1
                 WHERE version = $version AND invoice = NONE AND spare_draft = NONE
                     AND state = 'done' RETURN VALUE id);
                 IF array::len($held) = 0 { THROW '{\"code\":\"service.invoiced\"}' };",
            )
            .bind("id", &at.id)
            .bind("version", at.version)
            .bind("invoice", &drafted)
            .run()
            .await;
        if let Err(err) = held {
            if let Err(dropped) = xlarge_module_invoice::published::drop_draft(ctx, &drafted).await
            {
                tracing::warn!(code = %dropped.code, "a second invoice draft for a job was left");
            }
            return Err(err);
        }
        (drafted, at.version + 1)
    };
    handle
        .guarded(
            "LET $marked = (UPDATE type::record('service_job', $id) SET invoice = $invoice,
                 spare_draft = NONE, version = version + 1
             WHERE version = $version AND invoice = NONE AND spare_draft = $invoice
                 AND state = 'done' RETURN VALUE id);
             IF array::len($marked) = 0 { THROW '{\"code\":\"service.invoiced\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", mark_version)
        .bind("invoice", &drafted)
        .run()
        .await?;
    Ok(Invoiced {
        invoice: drafted,
        lines: count,
    })
}

/// Each technician's jobs by day, from today for a week.
pub async fn days(ctx: &Ctx) -> Result<Vec<TechnicianDay>> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Planned {
        day: String,
        technician: Option<String>,
        code: String,
    }
    let from = ctx.today().date;
    let to = from + chrono::Duration::days(6);
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT planned_on AS day,
                 IF technician = NONE THEN NONE ELSE technician.email END AS technician,
                 code, planned_at
             FROM service_job
             WHERE planned_on >= $from AND planned_on <= $to
                 AND state IN ['planned', 'in_progress'] {}
             ORDER BY planned_at LIMIT {MOST_SCHEDULED}",
            company::READ_AND
        ))
        .bind(("from", from.format("%Y-%m-%d").to_string()))
        .bind(("to", to.format("%Y-%m-%d").to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let planned: Vec<Planned> = response.take(0).map_err(AppError::from)?;
    let mut days: Vec<TechnicianDay> = Vec::new();
    for job in planned {
        let technician = job.technician.unwrap_or_default();
        match days
            .iter_mut()
            .find(|day| day.day == job.day && day.technician == technician)
        {
            Some(found) => {
                found.jobs += 1;
                found.codes = format!("{}, {}", found.codes, job.code);
            }
            None => days.push(TechnicianDay {
                day: job.day,
                technician,
                jobs: 1,
                codes: job.code,
            }),
        }
    }
    days.sort_by(|a, b| (&a.day, &a.technician).cmp(&(&b.day, &b.technician)));
    Ok(days)
}

/// The jobs given to the person asking, for today, by time.
pub async fn today_s(ctx: &Ctx) -> Result<Vec<JobRow>> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {JOB_FIELDS} FROM service_job
             WHERE technician = type::record('app_user', $me) AND planned_on = $day
                 AND state IN ['planned', 'in_progress', 'done'] {}
             ORDER BY planned_at LIMIT {MOST_SCHEDULED}",
            company::READ_AND
        ))
        .bind(("me", ctx.principal().user.clone()))
        .bind(("day", today(ctx)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Who may be given a job, for a picker: the people of the job's company, or
/// of the one being worked in while a job is planned.
pub async fn people(
    handle: &Handle,
    page: &Page,
    work: xlarge_platform::identity::WorkOf,
) -> Result<Listing<Person>> {
    let company = match work.id {
        Some(id) if company::several(handle) => Some(job_row(handle, &id).await?.company),
        _ => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Person {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
