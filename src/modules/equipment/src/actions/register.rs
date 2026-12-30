//! The register: instruments, their codes and their parents.

use super::{meter_unit, touched};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{At, Change, Equipment, NewEquipment};

/// One instrument. `parent` is the parent's code, which a correction sends back.
/// `parent_code` is that same code, so the register can show it.
const EQUIPMENT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, code, code_key, name, category, \
     serial_no, location, \
     IF parent = NONE THEN NONE ELSE parent.code END AS parent, \
     IF parent = NONE THEN NONE ELSE parent.code END AS parent_code, \
     IF team = NONE THEN NONE ELSE record::id(team) END AS team, \
     IF holder = NONE THEN NONE ELSE record::id(holder) END AS holder, \
     meter_unit, \
     { LET $equipment = $this.id; \
     (SELECT VALUE value FROM equipment_reading \
     WHERE equipment = $equipment AND struck_at = NONE \
     ORDER BY value DESC LIMIT 1)[0] } AS last_reading, \
     archived, version";
/// The register. `parent` is the parent's id, so a row nests under the one already listed.
const EQUIPMENT_LIST_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, code, code_key, name, category, \
     serial_no, location, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, \
     IF parent = NONE THEN NONE ELSE parent.code END AS parent_code, \
     IF team = NONE THEN NONE ELSE record::id(team) END AS team, \
     IF holder = NONE THEN NONE ELSE record::id(holder) END AS holder, \
     meter_unit, \
     { LET $equipment = $this.id; \
     (SELECT VALUE value FROM equipment_reading \
     WHERE equipment = $equipment AND struck_at = NONE \
     ORDER BY value DESC LIMIT 1)[0] } AS last_reading, \
     archived, version";

/// An instrument's id, by its code, in this workspace, archived ones too.
pub(super) async fn equipment_named(
    handle: &Handle,
    code: &str,
    field: &'static str,
) -> Result<String> {
    crate::published::by_code(handle, code)
        .await?
        .map(|found| found.id)
        .ok_or_else(|| {
            AppError::new("equipment.no_such_equipment")
                .with("code", code)
                .on_field(field)
        })
}

pub(super) async fn equipment_company(
    handle: &Handle,
    code: &str,
    field: &'static str,
) -> Result<String> {
    crate::published::by_code(handle, code)
        .await?
        .map(|found| found.company)
        .ok_or_else(|| {
            AppError::new("equipment.no_such_equipment")
                .with("code", code)
                .on_field(field)
        })
}

pub async fn create(handle: &Handle, input: NewEquipment) -> Result<Equipment> {
    let company_id = company::write_company(handle, None)?;
    let parent = match tidy(input.parent) {
        Some(code) => Some(
            equipment_named(handle, &code, "parent")
                .await
                .map_err(|_| {
                    AppError::new("equipment.no_such_parent")
                        .with("code", &code)
                        .on_field("parent")
                })?,
        ),
        None => None,
    };
    let id = ids::new_id();
    let team = tidy(input.team);
    handle
        .guarded(
            "CREATE type::record('equipment', $id) SET
                 company = type::record('company', $company), code = $code, name = $name,
                 category = $category ?? NONE, serial_no = $serial_no ?? NONE,
                 location = $location ?? NONE, meter_unit = $meter_unit ?? NONE,
                 parent = IF ($parent ?? NONE) = NONE THEN NONE
                          ELSE type::record('equipment', $parent) END,
                 team = IF $set_team THEN type::record('maintenance_team', $team) ELSE NONE END",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("meter_unit", meter_unit(input.meter_unit)?)
        .bind("code", input.code)
        .bind("name", input.name)
        .bind("category", tidy(input.category))
        .bind("serial_no", tidy(input.serial_no))
        .bind("location", tidy(input.location))
        .bind("parent", parent)
        .bind("set_team", team.is_some())
        .bind("team", team.unwrap_or_default())
        .run()
        .await
        .map_err(code_taken)?;
    get(handle, &id)
        .await
        .map_err(|_| AppError::internal("equipment.not_created"))
}

fn code_taken(err: AppError) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new("equipment.code_taken").on_field("code")
    } else if err.code == "db.invalid_value" && err.field.as_deref() == Some("team") {
        AppError::new("equipment.no_such_team").on_field("team")
    } else {
        err
    }
}

pub async fn get(handle: &Handle, id: &str) -> Result<Equipment> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {EQUIPMENT_FIELDS} FROM type::record('equipment', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Equipment> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("equipment.not_found").with("id", id))
}

/// Change what was named, and only what was named (contract rule 17).
pub async fn update(handle: &Handle, change: Change) -> Result<Equipment> {
    let held = get(handle, &change.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let parent = match change.parent.clone() {
        Some(Some(code)) => Some(Some(
            equipment_named(handle, &code, "parent")
                .await
                .map_err(|_| {
                    AppError::new("equipment.no_such_parent")
                        .with("code", &code)
                        .on_field("parent")
                })?,
        )),
        Some(None) => Some(None),
        None => None,
    };
    let set_team = change.team.is_some();
    let named_team = tidy(change.team.clone().flatten());
    let clear_team = set_team && named_team.is_none();
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment', $id) SET
                     name = IF $set_name THEN $name ELSE name END,
                     category = IF $set_category THEN $category ?? NONE ELSE category END,
                     serial_no = IF $set_serial_no THEN $serial_no ?? NONE ELSE serial_no END,
                     location = IF $set_location THEN $location ?? NONE ELSE location END,
                     meter_unit = IF $set_meter_unit THEN $meter_unit ?? NONE ELSE meter_unit END,
                     parent = IF $set_parent THEN
                         (IF ($parent ?? NONE) = NONE THEN NONE
                          ELSE type::record('equipment', $parent) END)
                         ELSE parent END,
                     team = IF $set_team THEN
                         (IF $clear_team THEN NONE
                          ELSE type::record('maintenance_team', $team) END)
                         ELSE team END,
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &change.id)
            .bind("version", change.version)
            .bind("set_name", change.name.is_some())
            .bind("name", change.name.unwrap_or_default())
            .bind("set_category", change.category.is_some())
            .bind("category", tidy(change.category.flatten()))
            .bind("set_serial_no", change.serial_no.is_some())
            .bind("serial_no", tidy(change.serial_no.flatten()))
            .bind("set_location", change.location.is_some())
            .bind("location", tidy(change.location.flatten()))
            .bind("set_parent", parent.is_some())
            .bind("parent", parent.flatten())
            .bind("set_meter_unit", change.meter_unit.is_some())
            .bind("meter_unit", meter_unit(change.meter_unit.flatten())?)
            .bind("set_team", set_team)
            .bind("clear_team", clear_team)
            .bind("team", named_team.unwrap_or_default()),
    )
    .await
    .map_err(code_taken)?;
    if !wrote {
        return Err(stale_or_gone(handle, &change.id).await);
    }
    get(handle, &change.id).await
}

/// Put an instrument away, or bring it back. The row stays, and so do its
/// requests, its plans and its calibration.
pub async fn set_archived(handle: &Handle, at: At, archived: bool) -> Result<Equipment> {
    let held = get(handle, &at.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('equipment', $id)
                     SET archived = $archived, version = version + 1
                     WHERE version = $version
                     RETURN VALUE record::id(id)",
            )
            .bind("id", &at.id)
            .bind("version", at.version)
            .bind("archived", archived),
    )
    .await?;
    if !wrote {
        return Err(stale_or_gone(handle, &at.id).await);
    }
    get(handle, &at.id).await
}

pub async fn list(
    handle: &Handle,
    page: Page,
    include_archived: bool,
) -> Result<Listing<Equipment>> {
    list_except(handle, page, include_archived, Vec::new()).await
}

pub(super) async fn list_except(
    handle: &Handle,
    page: Page,
    include_archived: bool,
    excluded: Vec<String>,
) -> Result<Listing<Equipment>> {
    let mut filter = vec![READ_IN];
    if !include_archived {
        filter.push("archived = false");
    }
    let mut binds = Vec::new();
    if !excluded.is_empty() {
        filter.push("record::id(id) NOT IN $kept");
        binds.push(("kept", serde_json::json!(excluded)));
    }
    company::extend_binds(handle, &mut binds);
    if let Some(text) = page.query.as_deref() {
        filter.push(
            "(code_key CONTAINS fn::fold_key($query) OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
        binds.push(("query", serde_json::Value::String(text.trim().to_string())));
    }
    xlarge_platform::page::read(
        handle,
        Source {
            table: "equipment",
            fields: EQUIPMENT_LIST_FIELDS,
            order_by: "code_key",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Equipment| Cursor::at(row.code_key.clone(), row.id.clone()),
    )
    .await
}

async fn stale_or_gone(handle: &Handle, id: &str) -> AppError {
    match get(handle, id).await {
        Ok(_) => AppError::new("equipment.stale")
            .with("id", id)
            .on_field("version"),
        Err(err) => err,
    }
}
