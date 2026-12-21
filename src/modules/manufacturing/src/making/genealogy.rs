use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

// ───────────────────────────── genealogy ─────────────────────────────

/// How deep a tree is read: ten levels, and a branch past them says so.
pub const DEEPEST: usize = 10;

#[derive(serde::Deserialize, SurrealValue)]
struct MadeBy {
    sku: String,
    lot: String,
}

/// The done order that made a batch, where one did here.
async fn made_by(
    handle: &Handle,
    lot: &xlarge_module_stock::published::LotRef,
) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!("SELECT VALUE code FROM mfg_order WHERE sku = $sku AND lot = $lot AND state = 'done' {READ_AND} ORDER BY id LIMIT 1"))
        .bind(("sku", lot.sku.clone()))
        .bind(("lot", lot.code.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The batch a done order made.
async fn made_under(
    handle: &Handle,
    order: &str,
) -> Result<Option<xlarge_module_stock::published::LotRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!("SELECT sku, lot FROM mfg_order WHERE code = $code AND state = 'done' AND lot != NONE {READ_AND} ORDER BY id LIMIT 1"))
        .bind(("code", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<MadeBy> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .next()
        .map(|row| xlarge_module_stock::published::LotRef {
            sku: row.sku,
            code: row.lot,
        }))
}

fn line(
    level: usize,
    lot: &xlarge_module_stock::published::LotRef,
    order: &str,
) -> crate::model::TreeLine {
    crate::model::TreeLine {
        id: format!("{level}:{}:{}:{order}", lot.sku, lot.code),
        level,
        sku: lot.sku.clone(),
        lot: lot.code.clone(),
        order: order.to_string(),
        label: [
            "· ".repeat(level.saturating_sub(1)),
            lot.sku.clone(),
            " ".into(),
            lot.code.clone(),
        ]
        .concat(),
    }
}

/// What a batch was made from, down as far as its batches were made here
/// (261, 263): read from the order that made it and the batches stock moved
/// into production under that order's number.
pub async fn made_from(
    handle: &Handle,
    lot: &xlarge_module_stock::published::LotRef,
) -> Result<(Vec<crate::model::TreeLine>, bool)> {
    let mut lines = Vec::new();
    let mut cut = false;
    let mut todo: Vec<(usize, xlarge_module_stock::published::LotRef)> = vec![(0, lot.clone())];
    while let Some((level, here)) = todo.pop() {
        let Some(order) = made_by(handle, &here).await? else {
            continue;
        };
        if level >= DEEPEST {
            cut = true;
            continue;
        }
        let used = xlarge_module_stock::published::used_under(handle, &order).await?;
        for component in used.into_iter().rev() {
            lines.push(line(level + 1, &component, &order));
            todo.push((level + 1, component));
        }
    }
    Ok((lines, cut))
}

/// Every batch a batch went into, up as far as those went into others (262).
pub async fn went_into(
    handle: &Handle,
    lot: &xlarge_module_stock::published::LotRef,
) -> Result<(Vec<crate::model::TreeLine>, bool)> {
    let mut lines = Vec::new();
    let mut cut = false;
    let mut todo: Vec<(usize, xlarge_module_stock::published::LotRef)> = vec![(0, lot.clone())];
    while let Some((level, here)) = todo.pop() {
        if level >= DEEPEST {
            cut = true;
            continue;
        }
        for order in xlarge_module_stock::published::used_into(handle, &here).await? {
            if let Some(made) = made_under(handle, &order).await? {
                lines.push(line(level + 1, &made, &order));
                todo.push((level + 1, made));
            }
        }
    }
    Ok((lines, cut))
}

/// Both ways from a batch, by its id: for the lot's screen.
pub async fn lot_tree(handle: &Handle, id: &str) -> Result<crate::model::LotTree> {
    let lot = xlarge_module_stock::published::lot_named(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_lot"))?;
    let (made_from, cut_down) = made_from(handle, &lot).await?;
    let (went_into, cut_up) = went_into(handle, &lot).await?;
    Ok(crate::model::LotTree {
        any: !made_from.is_empty() || !went_into.is_empty(),
        made_from,
        went_into,
        cut: cut_down || cut_up,
    })
}
