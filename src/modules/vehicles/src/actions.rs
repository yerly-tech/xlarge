//! What this module can be asked to do (spec 114): the fleet, its drivers,
//! service and retirement, the logbook and the inspections on the month.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::fleet;
use crate::model::{
    Assigning, At, ById, ContractChange, NewContract, NewLog, NewServiceType, NewVehicle,
    NewVehicleModel, OnDay, VehicleChange, VehicleFilter,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that opens its vehicle's own screen next.
fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:vehicles.vehicle", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "vehicles.create",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.update",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.to_service",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.back",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.retire",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.set_driver",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.clear_driver",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.add_log",
        kind: "vehicle",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.add_model",
        kind: "vehicle_model",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.add_service_type",
        kind: "vehicle_service_type",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.add_contract",
        kind: "vehicle_contract",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.update_contract",
        kind: "vehicle_contract",
        id: "id",
    },
    SubjectDef {
        action: "vehicles.end_contract",
        kind: "vehicle_contract",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "vehicles.list",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The vehicles, newest first, by state, searched by plate, make and model, those whose inspection is due marked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&fleet::list(&ctx, read::<VehicleFilter>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "vehicles.get",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One vehicle: its logbook newest first, who drove it and what may be done with it now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&fleet::vehicle(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.create",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new vehicle: its plate, make, model, year, odometer and the fixed asset it is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = fleet::create(&ctx, read::<NewVehicle>(input)?).await?;
                    let id = made.listed.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "vehicles.update",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a vehicle's make, model, year, asset, manager or note; never its state, driver or odometer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&fleet::update(&ctx, read::<VehicleChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "vehicles.to_service",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a vehicle out for service",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::to_service(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.back",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a vehicle back from service onto the road",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::back(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.retire",
            permission: "vehicles.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Retire a vehicle on a day; its driver stops driving it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::retire(&ctx, read::<OnDay>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.set_driver",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A member of staff drives a vehicle from a day; whoever drove it before stops",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&fleet::set_driver(&ctx, read::<Assigning>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "vehicles.clear_driver",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Nobody drives a vehicle from a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&fleet::clear_driver(&ctx, read::<OnDay>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "vehicles.add_log",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An entry in a vehicle's logbook: fuel with its litres, maintenance, or an inspection with the next one's day; its odometer never below the last",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::add_log(&ctx, read::<NewLog>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.people",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to manage a vehicle",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&fleet::people(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.calendar",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The vehicles' inspections due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    fleet::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "vehicles.models",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The brand and model catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let all = input
                        .get("includeArchived")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let rows = fleet::models(&ctx, all, &read::<Page>(input)?).await?;
                    out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "vehicles.add_model",
            permission: "vehicles.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a brand and model to the catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&fleet::add_model(&ctx, read::<NewVehicleModel>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.archive_model",
            permission: "vehicles.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a brand and model away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::archive_model(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.service_types",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The kinds of service",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let all = input
                        .get("includeArchived")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    out(&serde_json::json!({ "rows": fleet::service_types(&ctx, all).await? }))
                })
            },
        },
        ActionDef {
            name: "vehicles.add_service_type",
            permission: "vehicles.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a kind of service, with the distance it is due again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&fleet::add_service_type(&ctx, read::<NewServiceType>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.archive_service_type",
            permission: "vehicles.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a kind of service away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&fleet::archive_service_type(&ctx, read::<At>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.contracts",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A vehicle's contracts, with the ones ending soon or past marked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    out(&serde_json::json!({ "rows": fleet::contracts(&ctx, id).await? }))
                })
            },
        },
        ActionDef {
            name: "vehicles.add_contract",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a lease, insurance, MTV or HGS contract to a vehicle",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&fleet::add_contract(&ctx, read::<NewContract>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.update_contract",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a contract's provider, dates, amount or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&fleet::change_contract(&ctx, read::<ContractChange>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "vehicles.end_contract",
            permission: "vehicles.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "End a contract before its day; it is kept with its cost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&fleet::end_contract(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "vehicles.costs",
            permission: "vehicles.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every vehicle's cost: fuel, maintenance, inspections and contracts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let rows = fleet::costs(&ctx, &read::<Page>(input)?).await?;
                    out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "vehicles.add_model",
            "vehicles.add_service_type",
            "vehicles.archive_model",
            "vehicles.archive_service_type",
            "vehicles.create",
        ],
    };
