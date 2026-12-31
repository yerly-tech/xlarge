//! Maintenance teams, who an instrument is assigned to, and the parts a
//! request uses (spec 178).
//!
//! A request that names no team is given the instrument's team where the
//! request is written (`create_request`, the due-date run, a fault's
//! request). A part leaves the shelf through what stock publishes and is
//! recorded here; its cost is not added to the request.

use rust_decimal::Decimal;
use xlarge_module_products::published as products;
use xlarge_module_stock::published as stock;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::tidy;

use crate::model::{Assign, Member, NewMember, NewTeam, Part, Team, UsePart};

const TEAM_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, version";
const MEMBER_FIELDS: &str =
    "record::id(id) AS id, record::id(team) AS team, record::id(employee) AS employee";
const PART_FIELDS: &str = "record::id(id) AS id, record::id(request) AS request, sku, name, \
     qty, lot, shelf, version";

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

pub(crate) async fn team(handle: &Handle, id: &str) -> Result<Team> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TEAM_FIELDS} FROM type::record('maintenance_team', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Team> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("equipment.no_such_team").with("id", id))
}

pub async fn create_team(handle: &Handle, input: NewTeam) -> Result<Team> {
    let company_id = company::write_company(handle, None)?;
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('maintenance_team', $id) SET
                 company = type::record('company', $company), name = $name",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("name", name)
        .run()
        .await?;
    team(handle, &id).await
}

async fn member_pair(handle: &Handle, team: &str, employee: &str) -> Result<Option<Member>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {MEMBER_FIELDS} FROM maintenance_team_member
             WHERE team = type::record('maintenance_team', $team)
               AND employee = type::record('employees', $employee) {}
             ORDER BY id LIMIT 1",
            READ_AND
        ))
        .bind(("team", team.to_string()))
        .bind(("employee", employee.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Member> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

fn member_refused(err: AppError) -> AppError {
    if err.code != "db.invalid_value" {
        return err;
    }
    match err.field.as_deref() {
        Some("team") => AppError::new("equipment.no_such_team").on_field("team"),
        Some("employee") => AppError::new("equipment.no_such_employee").on_field("employee"),
        _ => err,
    }
}

/// The same person on the same team is the row already there.
pub async fn add_member(handle: &Handle, input: NewMember) -> Result<Member> {
    let parent = team(handle, &input.team).await?;
    let company_id = company::write_company(handle, Some(&parent.company))?;
    if let Some(found) = member_pair(handle, &input.team, &input.employee).await? {
        return Ok(found);
    }
    let id = ids::new_id();
    let wrote = handle
        .guarded(
            "CREATE type::record('maintenance_team_member', $id) SET
                 company = type::record('company', $company),
                 team = type::record('maintenance_team', $team),
                 employee = type::record('employees', $employee)",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("team", &input.team)
        .bind("employee", &input.employee)
        .run()
        .await;
    if let Err(err) = wrote
        && err.code != "db.duplicate"
    {
        return Err(member_refused(err));
    }
    member_pair(handle, &input.team, &input.employee)
        .await?
        .ok_or_else(|| AppError::internal("equipment.not_created"))
}

fn holder_refused(err: AppError) -> AppError {
    if err.code == "db.invalid_value" && err.field.as_deref() == Some("holder") {
        AppError::new("equipment.no_such_employee").on_field("employee")
    } else {
        err
    }
}

/// Assign the instrument to an employee, or clear the assignment.
pub async fn assign(handle: &Handle, input: Assign) -> Result<crate::model::Equipment> {
    let held = crate::actions::get(handle, &input.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let clear = tidy(input.employee.clone()).is_none();
    let employee = tidy(input.employee).unwrap_or_default();
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment', $id) SET
                     holder = IF $clear THEN NONE
                              ELSE type::record('employees', $employee) END,
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &input.id)
            .bind("version", input.version)
            .bind("clear", clear)
            .bind("employee", employee),
    )
    .await
    .map_err(holder_refused)?;
    if !wrote {
        return Err(match crate::actions::get(handle, &input.id).await {
            Ok(_) => AppError::new("equipment.stale")
                .with("id", &input.id)
                .on_field("version"),
            Err(err) => err,
        });
    }
    crate::actions::get(handle, &input.id).await
}

async fn part(handle: &Handle, id: &str) -> Result<Part> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PART_FIELDS} FROM type::record('maintenance_part', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Part> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("equipment.not_created"))
}

/// Take a part off a shelf for an open request.
///
/// `stock_on` is whether this workspace has stock: the handler reads it,
/// because a function here is given a handle and not the session. Stock keeps
/// the cost on the move. The request keeps the part in the same write.
pub async fn use_part(
    handle: &Handle,
    by: &str,
    on_day: &str,
    stock_on: bool,
    input: UsePart,
) -> Result<Part> {
    let now = crate::actions::request(handle, &input.id).await?;
    if now.version != input.version {
        return Err(AppError::new("equipment.stale")
            .with("id", &input.id)
            .on_field("version"));
    }
    if now.state != "new" && now.state != "in_progress" {
        return Err(AppError::new("equipment.request_closed").on_field("state"));
    }
    if !stock_on {
        return Err(AppError::new("equipment.no_stock"));
    }
    let company_id = company::write_company(handle, Some(&now.company))?;
    let handle = &handle.working_in(&company_id)?;
    let found = products::by_sku_or_barcode(handle, &input.product).await?;
    let product = match found.as_slice() {
        [one] => one.clone(),
        _ => {
            return Err(AppError::new("equipment.no_such_product").on_field("product"));
        }
    };
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("equipment.bad_qty").on_field("qty"));
    }
    let named = tidy(input.shelf.clone());
    let shelf = match named {
        Some(code) => stock::shelf_in_company(handle, &code, &company_id)
            .await?
            .ok_or_else(|| AppError::new("equipment.no_shelf").on_field("shelf"))?,
        None => stock::first_shelf_in_company(handle, &company_id)
            .await?
            .ok_or_else(|| AppError::new("equipment.no_shelf").on_field("shelf"))?,
    };
    let lot = tidy(input.lot.clone());
    let goods = stock::consumption_move(
        handle,
        by,
        stock::Selling {
            sku: product.sku.clone(),
            lot: lot.clone(),
            shelf: shelf.clone(),
            qty: input.qty,
            reference: input.id.clone(),
        },
        on_day,
        &company_id,
    )
    .await?;
    let id = ids::new_id();
    let write = handle
        .guarded(
            "LET $r = (SELECT version, state FROM ONLY type::record('maintenance_request', $id));
             IF $r = NONE {
                 THROW '{\"code\":\"equipment.request_not_found\",\"field\":\"id\"}'
             };
             IF $r.version != $version {
                 THROW '{\"code\":\"equipment.stale\",\"field\":\"version\"}'
             };
             IF !($r.state IN ['new', 'in_progress']) {
                 THROW '{\"code\":\"equipment.request_closed\",\"field\":\"state\"}'
             };
             CREATE type::record('maintenance_part', $part) SET
                 company = type::record('company', $company),
                 request = type::record('maintenance_request', $id),
                 sku = $sku, name = $name, qty = <decimal> $qty,
                 lot = IF $set_lot THEN $lot ELSE NONE END,
                 shelf = $shelf",
        )
        .bind("id", &input.id)
        .bind("company", company_id)
        .bind("version", input.version)
        .bind("part", &id)
        .bind("sku", product.sku)
        .bind("name", product.name)
        .bind("qty", input.qty.to_string())
        .bind("set_lot", lot.is_some())
        .bind("lot", lot.unwrap_or_default())
        .bind("shelf", shelf);
    if let Err(err) = goods.append_to(write).run().await {
        // Only this attempt could have written the freshly allocated part id.
        if err.outcome_is_unknown()
            && let Ok(saved) = part(handle, &id).await
        {
            return Ok(saved);
        }
        return Err(err);
    }
    part(handle, &id).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "equipment.create_team",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Make a maintenance team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTeam = xlarge_platform::wire::read(input)?;
                    answer(create_team(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.add_team_member",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a person to a maintenance team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewMember = xlarge_platform::wire::read(input)?;
                    answer(add_member(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.assign",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Assign an instrument to an employee, or clear that",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Assign = xlarge_platform::wire::read(input)?;
                    ctx.remember(&crate::actions::get(ctx.handle(), &input.id).await?);
                    answer(assign(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.use_part",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a part off the shelf for an open maintenance request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: UsePart = xlarge_platform::wire::read(input)?;
                    answer(
                        use_part(
                            ctx.handle(),
                            &ctx.principal().user,
                            &ctx.today().to_string(),
                            ctx.workspace_has("stock"),
                            input,
                        )
                        .await?,
                    )
                })
            },
        },
    ]
}
