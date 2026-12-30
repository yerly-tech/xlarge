//! Every vehicle's cost, from its logbook and its contracts.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

use super::MATCHES;
use crate::model::VehicleCost;

/// Every vehicle's cost: its logbook by kind and its contracts, in the money
/// the workspace keeps.
pub async fn costs(ctx: &Ctx, page: &Page) -> Result<Vec<VehicleCost>> {
    // The screen has a search box: by what its rows name a vehicle with.
    let searched = if page.searched().is_some() {
        format!("AND {MATCHES}")
    } else {
        String::new()
    };
    let mut asked = ctx.handle().conn().query(format!(
        "SELECT record::id(id) AS id, plate, make, model FROM vehicle
         WHERE state != 'retired' {searched} ORDER BY plate;
         SELECT record::id(vehicle) AS vehicle, kind, amount FROM vehicle_log
         WHERE amount != NONE;
         SELECT record::id(vehicle) AS vehicle, amount FROM vehicle_contract;"
    ));
    for bind in page.query_binds() {
        asked = asked.bind(bind);
    }
    let mut found = asked.await.map_err(AppError::from)?;
    let vehicles: Vec<VehicleCostRow> = found.take(0).map_err(AppError::from)?;
    let logs: Vec<LogCost> = found.take(1).map_err(AppError::from)?;
    let contracts: Vec<ContractCost> = found.take(2).map_err(AppError::from)?;
    let mut out = Vec::new();
    for vehicle in vehicles {
        let mut fuel = Decimal::ZERO;
        let mut maintenance = Decimal::ZERO;
        let mut inspections = Decimal::ZERO;
        for log in logs.iter().filter(|log| log.vehicle == vehicle.id) {
            let amount = log.amount.unwrap_or(Decimal::ZERO);
            match log.kind.as_str() {
                "fuel" => fuel += amount,
                "inspection" => inspections += amount,
                _ => maintenance += amount,
            }
        }
        let contract_total = contracts
            .iter()
            .filter(|contract| contract.vehicle == vehicle.id)
            .filter_map(|contract| contract.amount)
            .sum();
        out.push(VehicleCost {
            id: vehicle.id,
            plate: vehicle.plate,
            make: vehicle.make,
            model: vehicle.model,
            fuel,
            maintenance,
            inspections,
            contracts: contract_total,
            total: fuel + maintenance + inspections + contract_total,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct VehicleCostRow {
    id: String,
    plate: String,
    make: String,
    model: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct LogCost {
    vehicle: String,
    kind: String,
    amount: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct ContractCost {
    vehicle: String,
    amount: Option<Decimal>,
}
