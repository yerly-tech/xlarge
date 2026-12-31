//! Warehouses, the places they own, and the operation types that move between
//! them (spec 181, slice 1).
//!
//! A warehouse is the places a route will later walk. The ledger still reads
//! `kind`. `usage` is what the route reads, and it is filled from the kind
//! when a place has none, so a supplier place stays a supplier.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::WAREHOUSE_PAGE;

/// Ana depo's id, opened when the workspace has none yet: a place is made on
/// it before the seed has run. Read on the editor connection, which sees every
/// company's warehouse.
pub(crate) async fn default_warehouse(handle: &Handle) -> Result<String> {
    let _writer = company::write_company(handle, None)?;
    let find = async || -> Result<Option<String>> {
        let mut response = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM stock_warehouse WHERE code = 'ANA' LIMIT 1")
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        Ok(found.into_iter().next())
    };
    if let Some(warehouse) = find().await? {
        return Ok(warehouse);
    }
    // Checked again beside the write: two starts at once open one.
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM stock_warehouse WHERE code = 'ANA' LIMIT 1) = 0 {
                 CREATE stock_warehouse:ana SET code = 'ANA', name = 'Ana depo',
                     company = type::record('company', 'the');
             };",
        )
        .run()
        .await?;
    find()
        .await?
        .ok_or_else(|| AppError::internal("stock.warehouse_not_created"))
}

/// What a fresh workspace and an upgraded one both end on. Idempotent: a
/// second run finds the warehouse, the places and the operation types already
/// there and writes nothing that would move a version.
///
/// Give this workspace Ana depo, once. Seed calls it; an upgrade runs the same
/// statements from the schema file. It attaches the places already sown, each
/// to its parent's warehouse when that has one and to Ana depo otherwise. It
/// does not add docks: the first internal place by code is the shelf a job
/// draws from when nobody names one.
pub async fn ensure_default(handle: &Handle) -> Result<()> {
    let _writer = company::write_company(handle, None)?;
    default_warehouse(handle).await?;
    handle
        .conn()
        .query(
            "
UPDATE stock_location SET
    warehouse = IF warehouse = NONE THEN
                    parent.warehouse ?? parent.parent.warehouse ?? parent.parent.parent.warehouse
                    ?? parent.parent.parent.parent.warehouse ?? stock_warehouse:ana
                ELSE warehouse END,
    usage = IF usage != NONE THEN usage
            ELSE IF kind = 'supplier' THEN 'supplier'
            ELSE IF kind = 'customer' THEN 'customer'
            ELSE IF kind = 'production' THEN 'production'
            ELSE IF kind = 'transit' THEN 'transit'
            ELSE IF kind = 'inventory' OR kind = 'scrap' THEN 'inventory'
            ELSE 'internal' END,
    version = version + 1
WHERE warehouse = NONE OR usage = NONE;
LET $ana_stock = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK' LIMIT 1)[0];
LET $ana_supplier = (SELECT VALUE id FROM stock_location WHERE code = 'SUPPLIER' LIMIT 1)[0];
LET $ana_customer = (SELECT VALUE id FROM stock_location WHERE code = 'CUSTOMER' LIMIT 1)[0];
LET $ana_production = (SELECT VALUE id FROM stock_location WHERE code = 'PRODUCTION' LIMIT 1)[0];
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'IN' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'IN', name = 'Receipt',
        kind = 'receipt', sequence = 'ANA/IN', source = $ana_supplier, destination = $ana_stock;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'OUT' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'OUT', name = 'Delivery',
        kind = 'delivery', sequence = 'ANA/OUT', source = $ana_stock, destination = $ana_customer;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'INT' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'INT', name = 'Internal',
        kind = 'internal', sequence = 'ANA/INT', source = $ana_stock, destination = $ana_stock;
};
IF array::len(SELECT VALUE id FROM stock_operation_type WHERE warehouse = stock_warehouse:ana AND code = 'MO' LIMIT 1) = 0 {
    CREATE stock_operation_type SET warehouse = stock_warehouse:ana, code = 'MO', name = 'Manufacturing',
        kind = 'manufacturing', sequence = 'ANA/MO', source = $ana_production, destination = $ana_stock;
};
",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Warehouse {
    pub id: String,
    pub code: String,
    pub name: String,
    pub receipt_steps: i64,
    pub delivery_steps: i64,
    pub quality_on_receipt: bool,
    /// The address partner's id, when the warehouse has one.
    pub address: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewWarehouse {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub receipt_steps: Option<i64>,
    #[serde(default)]
    pub delivery_steps: Option<i64>,
    #[serde(default)]
    pub quality_on_receipt: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OperationType {
    pub id: String,
    pub code: String,
    pub name: String,
    pub kind: String,
    pub sequence: String,
    pub warehouse: String,
    /// Location codes. Absent until the place the type points at exists.
    pub source: Option<String>,
    pub destination: Option<String>,
}

const WAREHOUSE_FIELDS: &str = "record::id(id) AS id, code, name, receipt_steps, delivery_steps, \
     quality_on_receipt, IF address = NONE THEN NONE ELSE record::id(address) END AS address";

const OPERATION_FIELDS: &str = "record::id(id) AS id, code, name, kind, sequence, \
     warehouse.code AS warehouse, \
     IF source = NONE THEN NONE ELSE source.code END AS source, \
     IF destination = NONE THEN NONE ELSE destination.code END AS destination";

// An operation type is its warehouse's company. The page stays on the editor
// (`SHELF_PAGE` says why).
const OPERATIONS: &[&str] = &[WAREHOUSE_PAGE];
const OPERATIONS_OF_WAREHOUSE: &[&str] = &["warehouse.code = $warehouse", WAREHOUSE_PAGE];

/// A page of warehouses.
pub async fn warehouses(handle: &Handle, page: Page) -> Result<Listing<Warehouse>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_warehouse",
            fields: WAREHOUSE_FIELDS,
            order_by: "code",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Warehouse| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

/// Open a warehouse and the five places a route walks, plus the four
/// operation types. One step is the default: the places exist either way, and
/// the steps say which of them a later route will use.
pub async fn add_warehouse(handle: &Handle, input: NewWarehouse) -> Result<Warehouse> {
    let code = input.code.trim().to_string();
    let name = input.name.trim().to_string();
    if code.is_empty() {
        return Err(AppError::new("field.required").on_field("code"));
    }
    if name.is_empty() {
        return Err(AppError::new("field.required").on_field("name"));
    }
    let receipt = input.receipt_steps.unwrap_or(1);
    let delivery = input.delivery_steps.unwrap_or(1);
    if !matches!(receipt, 1 | 2) {
        return Err(AppError::new("stock.warehouse_steps").on_field("receiptSteps"));
    }
    if !matches!(delivery, 1..=3) {
        return Err(AppError::new("stock.warehouse_steps").on_field("deliverySteps"));
    }
    let quality = input.quality_on_receipt.unwrap_or(false);
    let company = company::write_company(handle, None)?;
    let address = tidy_id(input.address);
    if let Some(id) = &address {
        // Whether the address is a partner is partners' to answer (contract
        // rule 10). The row stored below is only the link.
        if xlarge_module_partners::published::by_id(handle, id)
            .await?
            .is_none()
        {
            return Err(AppError::not_found("stock.no_such_partner").on_field("address"));
        }
    }
    handle
        .guarded(
            "CREATE stock_warehouse SET
                 code = $code, name = $name,
                 company = type::record('company', $company),
                 receipt_steps = $receipt, delivery_steps = $delivery,
                 quality_on_receipt = $quality,
                 address = IF $address = NONE THEN NONE ELSE type::record('partner', $address) END;
             LET $wh = (SELECT VALUE id FROM stock_warehouse WHERE code = $code LIMIT 1)[0];
             CREATE stock_location SET code = $code + '-VIEW', name = $name, kind = 'internal',
                 usage = 'view', warehouse = $wh;
             LET $view = (SELECT VALUE id FROM stock_location WHERE code = $code + '-VIEW' LIMIT 1)[0];
             CREATE stock_location SET code = $code + '-STOCK', name = 'Stock', kind = 'internal',
                 usage = 'internal', warehouse = $wh, parent = $view;
             CREATE stock_location SET code = $code + '-INPUT', name = 'Input', kind = 'internal',
                 usage = 'internal', warehouse = $wh, parent = $view;
             CREATE stock_location SET code = $code + '-QUALITY', name = 'Quality', kind = 'internal',
                 usage = 'internal', warehouse = $wh, parent = $view;
             CREATE stock_location SET code = $code + '-PACK', name = 'Packing', kind = 'internal',
                 usage = 'internal', warehouse = $wh, parent = $view;
             CREATE stock_location SET code = $code + '-OUT', name = 'Output', kind = 'internal',
                 usage = 'internal', warehouse = $wh, parent = $view;
             LET $stock = (SELECT VALUE id FROM stock_location WHERE code = $code + '-STOCK' LIMIT 1)[0];
             LET $input = (SELECT VALUE id FROM stock_location WHERE code = $code + '-INPUT' LIMIT 1)[0];
             LET $quality_place = (SELECT VALUE id FROM stock_location WHERE code = $code + '-QUALITY' LIMIT 1)[0];
             LET $out = (SELECT VALUE id FROM stock_location WHERE code = $code + '-OUT' LIMIT 1)[0];
             CREATE stock_operation_type SET warehouse = $wh, code = 'IN', name = 'Receipt',
                 kind = 'receipt', sequence = $code + '/IN', source = $input, destination = $stock;
             CREATE stock_operation_type SET warehouse = $wh, code = 'OUT', name = 'Delivery',
                 kind = 'delivery', sequence = $code + '/OUT', source = $stock, destination = $out;
             CREATE stock_operation_type SET warehouse = $wh, code = 'INT', name = 'Internal',
                 kind = 'internal', sequence = $code + '/INT', source = $stock, destination = $stock;
             CREATE stock_operation_type SET warehouse = $wh, code = 'MO', name = 'Manufacturing',
                 kind = 'manufacturing', sequence = $code + '/MO',
                 source = $quality_place, destination = $stock;",
        )
        .bind("code", &code)
        .bind("name", &name)
        .bind("receipt", receipt)
        .bind("delivery", delivery)
        .bind("quality", quality)
        .bind("address", address)
        .bind("company", company)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate"
                && err.params.get("index").map(String::as_str) == Some("stock_warehouse_code")
            {
                AppError::conflict("stock.warehouse_code_taken")
                    .on_field("code")
                    .with("code", code.clone())
            } else {
                err
            }
        })?;
    warehouse_by_code(handle, &code).await
}

/// One warehouse by its code, when the workspace has it.
pub(crate) async fn by_code(handle: &Handle, code: &str) -> Result<Option<Warehouse>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {WAREHOUSE_FIELDS} FROM stock_warehouse
             WHERE code = $code{READ_AND} LIMIT 1"
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The warehouse one company's demand hangs from: Ana depo where that is its
/// own, otherwise its first by code. None where it has no warehouse.
pub(crate) async fn of_company(handle: &Handle, company: &str) -> Result<Option<Warehouse>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {WAREHOUSE_FIELDS} FROM stock_warehouse
             WHERE record::id(company ?? type::record('company', 'the')) = $company{READ_AND}
             ORDER BY code"
        ))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Warehouse> = response.take(0).map_err(AppError::from)?;
    let usual = rows.iter().position(|row| row.code == "ANA").unwrap_or(0);
    Ok((!rows.is_empty()).then(|| rows.swap_remove(usual)))
}

/// The warehouse whose routes are shown when nobody names one, by code: Ana
/// depo, or this request's first where Ana depo is another company's.
pub(crate) async fn usual(handle: &Handle) -> Result<String> {
    const ANA: &str = "ANA";
    if by_code(handle, ANA).await?.is_some() {
        return Ok(ANA.to_string());
    }
    Ok(warehouses(handle, Page::default())
        .await?
        .rows
        .into_iter()
        .next()
        .map_or_else(|| ANA.to_string(), |first| first.code))
}

async fn warehouse_by_code(handle: &Handle, code: &str) -> Result<Warehouse> {
    by_code(handle, code)
        .await?
        .ok_or_else(|| AppError::internal("stock.warehouse_not_created"))
}

fn tidy_id(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// A page of operation types, optionally one warehouse's.
pub async fn operation_types(
    handle: &Handle,
    page: Page,
    warehouse: Option<&str>,
) -> Result<Listing<OperationType>> {
    let code = warehouse.map(str::trim).filter(|code| !code.is_empty());
    let filter: &[&str] = if code.is_some() {
        OPERATIONS_OF_WAREHOUSE
    } else {
        OPERATIONS
    };
    let mut binds = crate::page_company_binds(handle);
    if let Some(code) = code {
        binds.push(("warehouse", serde_json::Value::String(code.to_string())));
    }
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_operation_type",
            fields: OPERATION_FIELDS,
            order_by: "sequence",
            sort_key: SortKey::Text,
            newest_first: false,
            filter,
        },
        &page,
        binds,
        |row: &OperationType| Cursor::at(row.sequence.clone(), row.id.clone()),
    )
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfWarehouse {
    #[serde(default)]
    warehouse: Option<String>,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.warehouses",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of warehouses",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&warehouses(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.add_warehouse",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a warehouse and its places",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewWarehouse = read(input)?;
                    out(&add_warehouse(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.operation_types",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of operation types",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let args: OfWarehouse = read(input).unwrap_or(OfWarehouse { warehouse: None });
                    out(&operation_types(ctx.handle(), page, args.warehouse.as_deref()).await?)
                })
            },
        },
    ]
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
