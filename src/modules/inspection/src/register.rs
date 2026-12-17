//! Regions, schemes, checklist templates and who may inspect (spec 158).

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Authorisation, Authorising, Named, NewItem, Template, TemplateItem};

const NAMED: &str = "record::id(id) AS id, name, active, version";
const REGION: &str = "record::id(id) AS id, name, NONE AS active, version";

fn duplicate(err: AppError) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new("inspection.duplicate").on_field("name")
    } else {
        err
    }
}

fn named(value: &str, field: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        Err(AppError::new("field.required").on_field(field))
    } else {
        Ok(value.to_string())
    }
}

fn found(row: Option<Named>, missing: &str) -> Result<Named> {
    row.ok_or_else(|| AppError::not_found(missing).on_field("id"))
}

async fn one_region(handle: &Handle, id: &str, missing: &str) -> Result<Named> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REGION} FROM type::record('inspection_region', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    found(response.take(0).map_err(AppError::from)?, missing)
}

async fn one_scheme(handle: &Handle, id: &str, missing: &str) -> Result<Named> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {NAMED} FROM type::record('inspection_scheme', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    found(response.take(0).map_err(AppError::from)?, missing)
}

async fn one_template(handle: &Handle, id: &str, missing: &str) -> Result<Named> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {NAMED} FROM type::record('inspection_template', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    found(response.take(0).map_err(AppError::from)?, missing)
}

async fn list_named(
    handle: &Handle,
    table: &'static str,
    fields: &'static str,
    page: &Page,
) -> Result<Listing<Named>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table,
            fields,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        page,
        page.query_binds(),
        |row: &Named| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn regions(ctx: &Ctx, page: Page) -> Result<Listing<Named>> {
    list_named(ctx.handle(), "inspection_region", REGION, &page).await
}

pub async fn add_region(ctx: &Ctx, name: &str) -> Result<Named> {
    let name = named(name, "name")?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('inspection_region', $id) SET name = $name, name_key = fn::fold_key($name);",
        )
        .bind("id", &id)
        .bind("name", name)
        .run()
        .await
        .map_err(duplicate)?;
    one_region(ctx.handle(), &id, "inspection.no_such").await
}

pub async fn schemes(ctx: &Ctx, page: Page) -> Result<Listing<Named>> {
    list_named(ctx.handle(), "inspection_scheme", NAMED, &page).await
}

pub async fn add_scheme(ctx: &Ctx, name: &str) -> Result<Named> {
    let name = named(name, "name")?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('inspection_scheme', $id) SET name = $name, name_key = fn::fold_key($name);",
        )
        .bind("id", &id)
        .bind("name", name)
        .run()
        .await
        .map_err(duplicate)?;
    one_scheme(ctx.handle(), &id, "inspection.no_such").await
}

pub async fn templates(ctx: &Ctx, page: Page) -> Result<Listing<Named>> {
    list_named(ctx.handle(), "inspection_template", NAMED, &page).await
}

pub async fn add_template(ctx: &Ctx, name: &str) -> Result<Named> {
    let name = named(name, "name")?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('inspection_template', $id) SET name = $name, name_key = fn::fold_key($name);",
        )
        .bind("id", &id)
        .bind("name", name)
        .run()
        .await
        .map_err(duplicate)?;
    one_template(ctx.handle(), &id, "inspection.no_such").await
}

pub async fn template(ctx: &Ctx, id: &str) -> Result<Template> {
    let row = one_template(ctx.handle(), id, "inspection.no_such_template").await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, position, text, required
             FROM inspection_template_item
             WHERE template = type::record('inspection_template', $id)
             ORDER BY position",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let items: Vec<TemplateItem> = response.take(0).map_err(AppError::from)?;
    Ok(Template { row, items })
}

pub async fn add_item(ctx: &Ctx, input: NewItem) -> Result<Template> {
    let text = named(&input.text, "text")?;
    let found = one_template(ctx.handle(), &input.template, "inspection.no_such_template").await?;
    if found.active == Some(false) {
        return Err(AppError::new("inspection.template_put_away").on_field("template"));
    }
    let required = input.required.unwrap_or(true);
    ctx.handle()
        .guarded(
            "LET $template = type::record('inspection_template', $template);
             LET $next = array::len(SELECT VALUE id FROM inspection_template_item
                 WHERE template = $template) + 1;
             CREATE inspection_template_item SET
                 template = $template, position = $next, text = $text, required = $required;",
        )
        .bind("template", &found.id)
        .bind("text", text)
        .bind("required", required)
        .run()
        .await
        // Two adds can still count the same length. The unique place refuses
        // the loser; say so, instead of the database's own duplicate.
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::conflict("inspection.item_taken")
            } else {
                err
            }
        })?;
    template(ctx, &found.id).await
}

const AUTH: &str = "record::id(id) AS id, record::id(employee) AS employee, \
     employee.name AS employee_name, record::id(scheme) AS scheme, scheme.name AS scheme_name, \
     array::map(regions, |$region| record::id($region)) AS regions, \
     array::join(array::map(regions, |$region| $region.name), ', ') AS region_names, \
     basis, withdrawn, version";

pub async fn authorisations(ctx: &Ctx, page: Page) -> Result<Listing<Authorisation>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(employee.name) CONTAINS fn::fold_key($query) \
             OR fn::fold_key(scheme.name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "inspection_authorisation",
            fields: AUTH,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        page.query_binds(),
        |row: &Authorisation| Cursor::by_id(row.id.clone()),
    )
    .await
}

async fn regions_of(handle: &Handle, regions: &[String]) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for region in regions {
        let id = tidy(Some(region.clone()))
            .ok_or_else(|| AppError::not_found("inspection.no_such_region").on_field("regions"))?;
        one_region(handle, &id, "inspection.no_such_region").await?;
        ids.push(id);
    }
    if ids.is_empty() {
        return Err(AppError::new("inspection.say_regions").on_field("regions"));
    }
    Ok(ids)
}

/// The inspector may work under this scheme, in these regions. The training
/// may be named. It is not required, and it is not a record of another module.
pub async fn authorise(ctx: &Ctx, input: Authorising) -> Result<Authorisation> {
    let handle = ctx.handle();
    let employee = xlarge_module_employees::published::card(handle, &input.employee)
        .await?
        .filter(|card| !card.archived)
        .ok_or_else(|| AppError::not_found("inspection.no_such_person").on_field("employee"))?;
    if xlarge_module_employees::published::user_of(handle, &employee.id)
        .await?
        .is_none()
    {
        return Err(AppError::new("inspection.no_account").on_field("employee"));
    }
    let scheme = one_scheme(handle, &input.scheme, "inspection.no_such_scheme").await?;
    if scheme.active == Some(false) {
        return Err(AppError::new("inspection.scheme_put_away").on_field("scheme"));
    }
    let regions = regions_of(handle, &input.regions).await?;
    let basis = tidy(input.basis);
    let existing = existing(handle, &employee.id, &scheme.id).await?;
    if let Some(id) = existing {
        let current = authorisation(handle, &id).await?;
        handle
            .guarded(
                "LET $changed = (UPDATE type::record('inspection_authorisation', $id) SET
                     regions = array::map($regions, |$region| type::record('inspection_region', $region)),
                     basis = $basis ?? NONE, withdrawn = false,
                     authorised_by = type::record('app_user', $by),
                     authorised_at = time::now(), version = version + 1
                 WHERE version = $version RETURN VALUE id);
                 IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &id)
            .bind("regions", regions)
            .bind("basis", basis)
            .bind("by", ctx.principal().user.clone())
            .bind("version", current.version)
            .run()
            .await?;
        return authorisation(handle, &id).await;
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('inspection_authorisation', $id) SET
                 employee = type::record('employees', $employee),
                 scheme = type::record('inspection_scheme', $scheme),
                 regions = array::map($regions, |$region| type::record('inspection_region', $region)),
                 basis = $basis ?? NONE,
                 authorised_by = type::record('app_user', $by),
                 withdrawn = false;",
        )
        .bind("id", &id)
        .bind("employee", employee.id)
        .bind("scheme", scheme.id)
        .bind("regions", regions)
        .bind("basis", basis)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await
        .map_err(duplicate)?;
    authorisation(handle, &id).await
}

pub async fn withdraw(ctx: &Ctx, at: crate::model::At) -> Result<Authorisation> {
    ctx.handle()
        .guarded(
            "LET $changed = (UPDATE type::record('inspection_authorisation', $id) SET
                 withdrawn = true, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"inspection.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .run()
        .await?;
    authorisation(ctx.handle(), &at.id).await
}

async fn existing(handle: &Handle, employee: &str, scheme: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM inspection_authorisation
             WHERE employee = type::record('employees', $employee)
               AND scheme = type::record('inspection_scheme', $scheme)
             ORDER BY id LIMIT 1",
        )
        .bind(("employee", employee.to_string()))
        .bind(("scheme", scheme.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn authorisation(handle: &Handle, id: &str) -> Result<Authorisation> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {AUTH} FROM type::record('inspection_authorisation', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Authorisation> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("inspection.no_such").on_field("id"))
}
