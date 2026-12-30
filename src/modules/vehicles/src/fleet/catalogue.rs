//! The fleet's brand and model catalogue and its service types.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::Page;
use xlarge_platform::wire::tidy;

use crate::model::{At, NewServiceType, NewVehicleModel, ServiceType, VehicleModel};

use super::stale;

// ────────────────────── the brand and model catalogue ───────────────

pub async fn models(ctx: &Ctx, all: bool, page: &Page) -> Result<Vec<VehicleModel>> {
    let searched = if page.searched().is_some() {
        "AND (fn::fold_key(brand) CONTAINS fn::fold_key($query)
              OR fn::fold_key(model) CONTAINS fn::fold_key($query)
              OR fn::fold_key(category ?? '') CONTAINS fn::fold_key($query))"
    } else {
        ""
    };
    let mut asked = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, brand, model, category, archived, version
         FROM vehicle_model WHERE ($all = true OR archived = false) {searched}
         ORDER BY brand, model"
        ))
        .bind(("all", all));
    for bind in page.query_binds() {
        asked = asked.bind(bind);
    }
    let mut found = asked.await.map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn add_model(ctx: &Ctx, input: NewVehicleModel) -> Result<VehicleModel> {
    let brand = tidy(Some(input.brand))
        .ok_or_else(|| AppError::new("vehicles.brand_needed").on_field("brand"))?;
    let model = tidy(Some(input.model))
        .ok_or_else(|| AppError::new("vehicles.model_needed").on_field("model"))?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('vehicle_model', $id) SET
                 brand = string::trim($brand), model = string::trim($model),
                 category = $category ?? NONE;",
        )
        .bind("id", &id)
        .bind("brand", brand)
        .bind("model", model)
        .bind("category", tidy(input.category))
        .run()
        .await?;
    one_model(ctx.handle(), &id).await
}

pub async fn archive_model(ctx: &Ctx, at: At) -> Result<VehicleModel> {
    let before = one_model(ctx.handle(), &at.id).await?;
    if before.version != at.version {
        return Err(stale(&at.id));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('vehicle_model', $id) SET archived = true,
                 version = version + 1 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"vehicles.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .run()
        .await?;
    one_model(ctx.handle(), &at.id).await
}

async fn one_model(handle: &Handle, id: &str) -> Result<VehicleModel> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, brand, model, category, archived, version
             FROM type::record('vehicle_model', $id)",
        )
        .bind((
            "id",
            id.trim().trim_start_matches("vehicle_model:").to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let row: Option<VehicleModel> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("vehicles.no_such_model").with("id", id))
}

// ─────────────────────────── service types ───────────────────────────

pub async fn service_types(ctx: &Ctx, all: bool) -> Result<Vec<ServiceType>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, interval_km, archived, version
             FROM vehicle_service_type WHERE $all = true OR archived = false
             ORDER BY name",
        )
        .bind(("all", all))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn add_service_type(ctx: &Ctx, input: NewServiceType) -> Result<ServiceType> {
    let code = tidy(Some(input.code))
        .ok_or_else(|| AppError::new("vehicles.service_code_needed").on_field("code"))?;
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("vehicles.service_name_needed").on_field("name"))?;
    if let Some(km) = input.interval_km
        && !(100..=1_000_000).contains(&km)
    {
        return Err(AppError::new("vehicles.bad_interval").on_field("intervalKm"));
    }
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('vehicle_service_type', $id) SET
                 code = string::uppercase(string::trim($code)), name = string::trim($name),
                 interval_km = $interval ?? NONE;",
        )
        .bind("id", &id)
        .bind("code", code)
        .bind("name", name)
        .bind("interval", input.interval_km)
        .run()
        .await?;
    one_service_type(ctx.handle(), &id).await
}

pub async fn archive_service_type(ctx: &Ctx, at: At) -> Result<ServiceType> {
    let before = one_service_type(ctx.handle(), &at.id).await?;
    if before.version != at.version {
        return Err(stale(&at.id));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('vehicle_service_type', $id) SET archived = true,
                 version = version + 1 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"vehicles.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .run()
        .await?;
    one_service_type(ctx.handle(), &at.id).await
}

async fn one_service_type(handle: &Handle, id: &str) -> Result<ServiceType> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, interval_km, archived, version
             FROM type::record('vehicle_service_type', $id)",
        )
        .bind((
            "id",
            id.trim()
                .trim_start_matches("vehicle_service_type:")
                .to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let row: Option<ServiceType> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("vehicles.no_such_service_type").with("id", id))
}
