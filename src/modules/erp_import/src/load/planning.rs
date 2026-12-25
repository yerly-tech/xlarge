use std::collections::{BTreeMap, BTreeSet};

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::plan;
use crate::sheet::Table;

use super::{Held, ORDER, Planned, offered_digest};

/// Plan every file before any write. `strict` is the commit: the first file
/// that cannot be planned refuses the whole commit. The dry run records that
/// file and carries on with the others.
pub(super) async fn plan_loaded(ctx: &Ctx, loaded: &[Held], strict: bool) -> Result<Vec<Planned>> {
    let mut masters: BTreeMap<String, plan::Part> = BTreeMap::new();
    let mut failed: BTreeMap<String, AppError> = BTreeMap::new();
    for role in ["accounts", "partners", "products"] {
        let Some(held) = loaded.iter().find(|one| one.role == role) else {
            continue;
        };
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        match plan_sheet(ctx, role, table, &held.name).await {
            Ok(part) => {
                masters.insert(role.to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert(role.to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut partners = BTreeSet::new();
    if let Some(part) = masters.get("partners") {
        for row in &part.rows {
            if row.outcome == plan::CREATE || row.outcome == plan::LEAVE {
                partners.insert(row.external_id.clone());
            }
        }
    }
    let skus = masters
        .get("products")
        .map(|part| part.skus.clone())
        .unwrap_or_default();
    if let Some(held) = loaded.iter().find(|one| one.role == "invoices") {
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        let base = xlarge_platform::tenant::get_by_handle(ctx)
            .await?
            .base_currency;
        // Only new partners need a proposed kind. Existing links use the stored partner.
        let new_partners = masters
            .get("partners")
            .into_iter()
            .flat_map(|part| &part.partners)
            .map(|partner| (partner.external_id.as_str(), partner.kind.as_str()))
            .collect();
        match crate::invoices::plan(ctx, table, &held.name, &new_partners, &skus, &base).await {
            Ok(part) => {
                masters.insert("invoices".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("invoices".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    if loaded.iter().all(|one| one.role != "opening")
        && let Some(part) = masters.get_mut("invoices")
        && part
            .rows
            .iter()
            .any(|row| row.outcome == plan::CREATE || row.outcome == plan::LEAVE)
    {
        let file = part
            .rows
            .iter()
            .find(|row| row.outcome == plan::CREATE || row.outcome == plan::LEAVE)
            .map(|row| row.file.clone())
            .unwrap_or_default();
        part.rows.push(plan::done(
            "invoices",
            &file,
            0,
            "",
            plan::SKIP,
            Some(("", "erp_import.receivable_not_in_books")),
            None,
        ));
    }
    let names = masters
        .get("invoices")
        .map(|part| part.invoice_names.clone())
        .unwrap_or_default();
    if let Some(held) = loaded.iter().find(|one| one.role == "pdfs") {
        match crate::pdf::plan(ctx.handle(), &held.name, &held.bytes, &names).await {
            Ok(part) => {
                masters.insert("pdfs".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("pdfs".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    if let Some(held) = loaded.iter().find(|one| one.role == "opening") {
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        let base = xlarge_platform::tenant::get_by_handle(ctx)
            .await?
            .base_currency;
        let sides = masters
            .get("accounts")
            .map(|part| part.sides.clone())
            .unwrap_or_default();
        let ready = masters
            .get("accounts")
            .map(|part| part.accounts_ready.clone())
            .unwrap_or_default();
        let skipped = masters
            .get("accounts")
            .map(|part| part.accounts_skipped.clone())
            .unwrap_or_default();
        let residuals = masters
            .get("invoices")
            .map(|part| part.open_residuals.clone())
            .unwrap_or_default();
        let bills = masters
            .get("invoices")
            .map(|part| part.bill_residuals.clone())
            .unwrap_or_default();
        let invoices_loaded = loaded.iter().any(|one| one.role == "invoices");
        let day = held.day.clone().unwrap_or_default();
        let books = crate::opening::Books {
            base: &base,
            partners: &partners,
            sides: &sides,
            ready: &ready,
            skipped: &skipped,
            residuals: &residuals,
            bills: &bills,
            invoices_loaded,
        };
        match crate::opening::plan(ctx.handle(), table, &held.name, &day, &books).await {
            Ok(part) => {
                masters.insert("opening".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("opening".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut planned = Vec::new();
    for role in ORDER {
        let Some(held) = loaded.iter().find(|one| one.role == role) else {
            continue;
        };
        let part = if let Some(err) = failed.remove(role) {
            Err(err)
        } else if let Some(part) = masters.remove(role) {
            Ok(part)
        } else {
            return Err(AppError::internal("action.bad_output"));
        };
        planned.push(Planned {
            role: role.to_string(),
            name: held.name.clone(),
            checksum: offered_digest(&held.checksum, held.day.as_deref()),
            part,
        });
    }
    Ok(planned)
}

async fn plan_sheet(ctx: &Ctx, role: &str, table: &Table, name: &str) -> Result<plan::Part> {
    match role {
        "partners" => plan::partners(ctx.handle(), table, name).await,
        "products" => plan::products(ctx.handle(), table, name).await,
        "accounts" => plan::accounts(ctx.handle(), table, name).await,
        _ => Err(AppError::internal("action.bad_output")),
    }
}
