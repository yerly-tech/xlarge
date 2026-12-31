// ────────────────────────────── billing ──────────────────────────────

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{Billed, Billing, ProjectRow, SaleLineArm};

use super::projects::project_row;
use super::{a_day, a_service, stale, today};

const PENDING_BILLING: &str = "project-pending:";

async fn pending_billing(handle: &Handle, project: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE billed_by FROM project_hours
             WHERE project = type::record('project', $project)
               AND string::starts_with(billed_by ?? '', $prefix) {READ_AND}
             ORDER BY id LIMIT 1"
        ))
        .bind(("project", project.to_string()))
        .bind(("prefix", PENDING_BILLING))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn require_sales(ctx: &Ctx) -> Result<()> {
    if !ctx.workspace_has("sales") {
        return Err(AppError::new("project.no_sales"));
    }
    Ok(())
}

enum Destination {
    Order,
    Invoice,
}

// Check the destination before marking the hours or writing either draft.
fn destination(ctx: &Ctx, project: &ProjectRow) -> Result<Destination> {
    if project.sale_line.is_some() {
        if !ctx.workspace_has("invoice") {
            return Err(AppError::new("project.no_invoice"));
        }
        ctx.refuse_read_only("invoice", "project.bill")?;
        Ok(Destination::Invoice)
    } else {
        ctx.refuse_read_only("sales", "project.bill")?;
        Ok(Destination::Order)
    }
}

pub(super) fn can_bill(ctx: &Ctx, project: &ProjectRow) -> bool {
    require_sales(ctx).is_ok() && destination(ctx, project).is_ok()
}

/// The hours not yet billed up to a day become one draft sales order for the
/// project's customer, a line per task at the project's rate, and are marked
/// billed by it. Hours on a project a service line opened are different: each
/// timesheet entry becomes its own line on a draft invoice, at that line's
/// price, once (spec 178, A38).
pub async fn bill(ctx: &Ctx, billing: Billing) -> Result<Billed> {
    let handle = ctx.handle();
    require_sales(ctx)?;
    let project = project_row(handle, &billing.id).await?;
    if project.version != billing.version {
        return Err(stale(&billing.id));
    }
    match destination(ctx, &project)? {
        Destination::Invoice => bill_service(ctx, &billing, project).await,
        Destination::Order => bill_at_rate(ctx, &billing, project).await,
    }
}

/// One draft sales order, a line per task at the project's own rate.
async fn bill_at_rate(ctx: &Ctx, billing: &Billing, project: ProjectRow) -> Result<Billed> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Unbilled {
        id: String,
        task: String,
        task_name: String,
        hours: Decimal,
    }
    let handle = ctx.handle();
    company::write_company(handle, Some(&project.company))?;
    let partner = project
        .partner
        .clone()
        .ok_or_else(|| AppError::new("project.no_customer").on_field("partner"))?;
    let rate = project
        .rate
        .ok_or_else(|| AppError::new("project.no_rate").on_field("rate"))?;
    let service = project
        .service
        .clone()
        .ok_or_else(|| AppError::new("project.no_service").on_field("service"))?;
    let sku = xlarge_module_products::published::by_id(handle, &service)
        .await?
        .ok_or_else(|| AppError::not_found("project.no_such_service").on_field("service"))?
        .sku;
    let until = a_day(billing.until.clone(), "until")?.unwrap_or_else(|| today(ctx));
    let pending = pending_billing(handle, &project.id).await?;
    let previous = pending.clone();
    let marker = pending
        .clone()
        .unwrap_or_else(|| format!("{PENDING_BILLING}{}", ids::new_id()));
    let order = marker
        .strip_prefix(PENDING_BILLING)
        .unwrap_or(&marker)
        .to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(task) AS task, task.name AS task_name, hours
             FROM project_hours
             WHERE project = type::record('project', $id) AND billed_by = $previous AND day <= $until {READ_AND}
             ORDER BY day"
        ))
        .bind(("id", project.id.clone()))
        .bind(("until", until))
        .bind(("previous", previous))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let unbilled: Vec<Unbilled> = response.take(0).map_err(AppError::from)?;
    if unbilled.is_empty() {
        return Err(AppError::new("project.nothing_to_bill"));
    }
    let mut tasks: Vec<(String, String, Decimal)> = Vec::new();
    for line in &unbilled {
        match tasks.iter_mut().find(|(task, _, _)| *task == line.task) {
            Some(found) => found.2 += line.hours,
            None => tasks.push((line.task.clone(), line.task_name.clone(), line.hours)),
        }
    }
    let hours: Decimal = tasks.iter().map(|(_, _, hours)| *hours).sum();
    let ids: Vec<String> = unbilled.iter().map(|line| line.id.clone()).collect();
    if pending.is_none() {
        handle
            .guarded(
                "LET $lines = array::map($ids, |$id| type::record('project_hours', $id));
                 LET $marked = (UPDATE project_hours SET billed_by = $pending, version = version + 1
                     WHERE id IN $lines
                         AND billed_by = NONE
                     RETURN VALUE id);
                 IF array::len($marked) != array::len($ids) {
                     THROW '{\"code\":\"project.billed_meanwhile\"}'
                 };",
            )
            .bind("pending", &marker)
            .bind("ids", &ids)
            .run()
            .await?;
    }
    xlarge_module_sales::published::draft_order_with_id(
        ctx,
        &order,
        xlarge_module_sales::published::DraftOrder {
            partner,
            note: Some(project.name.clone()),
            lines: tasks
                .iter()
                .map(
                    |(_, name, hours)| xlarge_module_sales::published::DraftLine {
                        product: Some(sku.clone()),
                        description: format!("{}: {name}", project.name),
                        qty: *hours,
                        unit_price: rate,
                        vat_code: None,
                    },
                )
                .collect(),
        },
        &project.company,
    )
    .await?;
    handle
        .guarded(
            "LET $lines = array::map($ids, |$id| type::record('project_hours', $id));
             LET $marked = (UPDATE project_hours SET billed_by = $order, version = version + 1
                 WHERE id IN $lines
                     AND billed_by = $pending
                 RETURN VALUE id);
             IF array::len($marked) != array::len($ids) {
                 THROW '{\"code\":\"project.billed_meanwhile\"}'
             };
             LET $billed = (UPDATE type::record('project', $project) SET version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($billed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("order", &order)
        .bind("pending", &marker)
        .bind("ids", &ids)
        .bind("project", &project.id)
        .bind("version", billing.version)
        .run()
        .await?;
    Ok(Billed {
        order: Some(order),
        invoice: None,
        lines: tasks.len(),
        hours,
    })
}

/// One draft invoice, a line per timesheet entry, at the sales line's price.
async fn bill_service(ctx: &Ctx, billing: &Billing, project: ProjectRow) -> Result<Billed> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Unbilled {
        id: String,
        task_name: String,
        hours: Decimal,
        day: String,
    }
    let partner = project
        .partner
        .clone()
        .ok_or_else(|| AppError::new("project.no_customer").on_field("partner"))?;
    let line_id = project
        .sale_line
        .clone()
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("saleLine"))?;
    let price = xlarge_module_sales::published::line_price(ctx.handle(), &line_id)
        .await?
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("saleLine"))?;
    let sku = price
        .sku
        .filter(|sku| !sku.is_empty())
        .ok_or_else(|| AppError::not_found("project.no_such_service").on_field("service"))?;
    let until = a_day(billing.until.clone(), "until")?.unwrap_or_else(|| today(ctx));
    let handle = ctx.handle();
    company::write_company(handle, Some(&project.company))?;
    let pending = pending_billing(handle, &project.id).await?;
    let previous = pending.clone();
    let marker = pending
        .clone()
        .unwrap_or_else(|| format!("{PENDING_BILLING}{}", ids::new_id()));
    let invoice = marker
        .strip_prefix(PENDING_BILLING)
        .unwrap_or(&marker)
        .to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, task.name AS task_name, hours, day
             FROM project_hours
             WHERE project = type::record('project', $id) AND billed_by = $previous AND day <= $until {READ_AND}
             ORDER BY day, created_at"
        ))
        .bind(("id", project.id.clone()))
        .bind(("until", until))
        .bind(("previous", previous))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let unbilled: Vec<Unbilled> = response.take(0).map_err(AppError::from)?;
    if unbilled.is_empty() {
        return Err(AppError::new("project.nothing_to_bill"));
    }
    let hours: Decimal = unbilled.iter().map(|line| line.hours).sum();
    let ids: Vec<String> = unbilled.iter().map(|line| line.id.clone()).collect();
    if pending.is_none() {
        handle
            .guarded(
                "LET $lines = array::map($ids, |$id| type::record('project_hours', $id));
                 LET $marked = (UPDATE project_hours SET billed_by = $pending, version = version + 1
                     WHERE id IN $lines
                         AND billed_by = NONE
                     RETURN VALUE id);
                 IF array::len($marked) != array::len($ids) {
                     THROW '{\"code\":\"project.billed_meanwhile\"}'
                 };",
            )
            .bind("pending", &marker)
            .bind("ids", &ids)
            .run()
            .await?;
    }
    xlarge_module_invoice::published::draft_with_id(
        ctx,
        &invoice,
        xlarge_module_invoice::published::DraftInvoice {
            partner,
            note: Some(project.name.clone()),
            lines: unbilled
                .iter()
                .map(|line| xlarge_module_invoice::published::DraftLine {
                    product: Some(sku.clone()),
                    description: format!("{} ({})", line.task_name, line.day),
                    qty: line.hours,
                    unit_price: price.unit_price,
                    discount: None,
                    loyalty_discount: 0,
                    vat_code: price.vat_code.clone(),
                })
                .collect(),
        },
        &project.company,
    )
    .await?;
    handle
        .guarded(
            "LET $lines = array::map($ids, |$id| type::record('project_hours', $id));
             LET $marked = (UPDATE project_hours SET billed_by = $invoice, version = version + 1
                 WHERE id IN $lines
                     AND billed_by = $pending
                 RETURN VALUE id);
             IF array::len($marked) != array::len($ids) {
                 THROW '{\"code\":\"project.billed_meanwhile\"}'
             };
             LET $billed = (UPDATE type::record('project', $project) SET version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($billed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("invoice", &invoice)
        .bind("pending", &marker)
        .bind("ids", &ids)
        .bind("project", &project.id)
        .bind("version", billing.version)
        .run()
        .await?;
    Ok(Billed {
        order: None,
        invoice: Some(invoice),
        lines: unbilled.len(),
        hours,
    })
}

const ARM_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, line, order, project, task, version";

fn clip(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

async fn arm_of(handle: &Handle, line: &str) -> Result<Option<SaleLineArm>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ARM_FIELDS} FROM project_sale_line WHERE line = $line {READ_AND} LIMIT 1"
        ))
        .bind(("line", line.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SaleLineArm> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn waiting(handle: &Handle, order: &str) -> Result<Vec<SaleLineArm>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ARM_FIELDS} FROM project_sale_line
             WHERE order = $order AND project = NONE {READ_AND} ORDER BY line"
        ))
        .bind(("order", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Mark a draft order's service line so confirming the order opens a project
/// and a task. Marking it again changes nothing.
pub async fn arm(ctx: &Ctx, line: &str) -> Result<SaleLineArm> {
    let line = line.trim();
    if line.is_empty() {
        return Err(AppError::new("field.required").on_field("line"));
    }
    require_sales(ctx)?;
    if let Some(existing) = arm_of(ctx.handle(), line).await? {
        return Ok(existing);
    }
    let order_id = xlarge_module_sales::published::order_of_line(ctx.handle(), line)
        .await?
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("line"))?;
    let order = xlarge_module_sales::published::order_to_deliver(ctx.handle(), &order_id)
        .await?
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("line"))?;
    company::write_company(ctx.handle(), Some(&order.company))?;
    if order.state != "draft" {
        return Err(AppError::new("project.order_not_draft")
            .with("state", format!("sales.order_state.{}", order.state))
            .on_field("state"));
    }
    let row = order
        .lines
        .iter()
        .find(|candidate| candidate.id == line)
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("line"))?;
    match row.product.as_deref() {
        Some(product) => a_service(ctx.handle(), product).await.map_err(|err| {
            if err.code == "project.not_a_service" || err.code == "project.no_such_service" {
                AppError::new("project.line_not_a_service").on_field("line")
            } else {
                err
            }
        })?,
        None => return Err(AppError::new("project.line_not_a_service").on_field("line")),
    }
    ctx.handle()
        .guarded(
            "CREATE type::record('project_sale_line', $line) SET
                 company = type::record('company', $company),
                 line = $line,
                 order = $order;
             UPDATE type::record('sales_order_line', $line) SET
                 project_opens = true,
                 version = version + 1;",
        )
        .bind("line", line)
        .bind("company", &order.company)
        .bind("order", &order_id)
        .run()
        .await?;
    arm_of(ctx.handle(), line)
        .await?
        .ok_or_else(|| AppError::not_found("project.no_such_line").on_field("line"))
}

/// Confirming an order opens one project and one task for each service line
/// marked for it, and records the link both ways. A line already opened, a
/// line that is not a service, and an order with nothing marked open nothing.
pub async fn open_armed(ctx: &Ctx, order: &str) -> Result<()> {
    let order = order.strip_prefix("sales_order:").unwrap_or(order);
    let Some(found) = xlarge_module_sales::published::order_to_deliver(ctx.handle(), order).await?
    else {
        return Ok(());
    };
    company::write_company(ctx.handle(), Some(&found.company))?;
    for arm in waiting(ctx.handle(), order).await? {
        if arm.company != found.company {
            return Err(AppError::forbidden("project.company_mismatch").on_field("line"));
        }
        let Some(line) = found.lines.iter().find(|line| line.id == arm.line) else {
            continue;
        };
        let Some(service) = line.product.as_deref() else {
            continue;
        };
        if xlarge_module_products::published::kind_of(ctx.handle(), service)
            .await?
            .as_deref()
            != Some("service")
        {
            continue;
        }
        let name = clip(&line.description, 200);
        if name.is_empty() {
            continue;
        }
        let project = ids::new_id();
        let task = ids::new_id();
        ctx.handle()
            .guarded(
                "CREATE type::record('project', $project) SET
                     company = type::record('company', $company),
                     name = $name,
                     partner = type::record('partner', $partner),
                     manager = type::record('app_user', $manager),
                     service = type::record('product', $service),
                     sale_line = $line;
                 IF array::len(SELECT VALUE id FROM project_stage
                     WHERE project = type::record('project', $project)) = 0 {
                     CREATE type::record('project_stage', string::concat($project, '_todo')) SET
                         company = type::record('company', $company),
                         project = type::record('project', $project),
                         name = 'To do', fold = 'todo', sequence = 0;
                     CREATE type::record('project_stage', string::concat($project, '_doing')) SET
                         company = type::record('company', $company),
                         project = type::record('project', $project),
                         name = 'Doing', fold = 'doing', sequence = 1;
                     CREATE type::record('project_stage', string::concat($project, '_done')) SET
                         company = type::record('company', $company),
                         project = type::record('project', $project),
                         name = 'Done', fold = 'done', sequence = 2;
                 };
                 CREATE type::record('project_task', $task) SET
                     company = type::record('company', $company),
                     project = type::record('project', $project),
                     name = $name,
                     stage = type::record('project_stage', string::concat($project, '_todo')),
                     sale_line = $line;
                 LET $opened = (UPDATE type::record('project_sale_line', $arm) SET
                     project = $project,
                     task = $task,
                     version = version + 1
                 WHERE project = NONE RETURN VALUE id);
                 IF array::len($opened) = 0 {
                     THROW '{\"code\":\"project.stale\"}'
                 };
                 UPDATE type::record('sales_order_line', $line) SET
                     project_id = $project,
                     project_task = $task,
                     version = version + 1;",
            )
            .bind("project", &project)
            .bind("task", &task)
            .bind("company", &found.company)
            .bind("name", &name)
            .bind("partner", &found.partner)
            .bind("manager", &ctx.principal().user)
            .bind("service", service)
            .bind("line", &arm.line)
            .bind("arm", &arm.id)
            .run()
            .await?;
    }
    Ok(())
}

/// An order cancelled, or a draft invoice thrown away: its hours are unbilled,
/// to be billed again.
pub async fn unbill(handle: &Handle, document: &str) -> Result<()> {
    company::write_company(handle, None)?;
    let document = document
        .strip_prefix("sales_order:")
        .or_else(|| document.strip_prefix("invoice:"))
        .unwrap_or(document);
    handle
        .guarded(
            "UPDATE project_hours SET billed_by = NONE, version = version + 1
             WHERE billed_by = $document OR billed_by = $pending;",
        )
        .bind("document", document)
        .bind("pending", format!("{PENDING_BILLING}{document}"))
        .run()
        .await?;
    Ok(())
}
