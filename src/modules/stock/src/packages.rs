//! Packages (spec 181, slice 6).
//!
//! A package type is a box or a pallet: how big it is, in millimetres, and
//! how much it may weigh, in grams. A package sits on one shelf and lists
//! what was packed into it. Moving the package moves those lines with the
//! ordinary ledger, so a pick and a pack carry the same contents.
//!
//! The SSCC is this workspace's own serial, not a GS1 company prefix. The
//! body is the extension digit 0 and the serial on sixteen digits. The
//! eighteenth digit is the GS1 check digit of that body.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};

use crate::{SHELF_AND, WAREHOUSE_AND};

/// The GS1 check digit of a digit string. Positions count from the right,
/// and the first of those is multiplied by 3.
pub fn check_digit(body: &str) -> u32 {
    let mut sum = 0u32;
    for (at, ch) in body.chars().rev().enumerate() {
        let digit = ch.to_digit(10).unwrap_or(0);
        let weight = if at % 2 == 0 { 3 } else { 1 };
        sum += digit * weight;
    }
    (10 - (sum % 10)) % 10
}

/// Eighteen digits: `0`, the serial on sixteen digits, and the check digit.
/// A serial of sixteen digits or more is refused.
pub fn sscc(serial: u64) -> Result<String> {
    if serial >= 10u64.pow(16) {
        return Err(AppError::new("stock.package_serial").on_field("serial"));
    }
    let body = format!("0{serial:016}");
    Ok(format!("{body}{}", check_digit(&body)))
}

/// Whether these eighteen digits carry the check digit of the first seventeen.
pub fn sscc_checks(text: &str) -> bool {
    let Some(body) = text.get(..17) else {
        return false;
    };
    text.len() == 18
        && text.chars().all(|ch| ch.is_ascii_digit())
        && text.chars().nth(17).and_then(|ch| ch.to_digit(10)) == Some(check_digit(body))
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PackageType {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub length_mm: Option<i64>,
    pub width_mm: Option<i64>,
    pub height_mm: Option<i64>,
    pub max_weight_g: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPackageType {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub length_mm: Option<i64>,
    #[serde(default)]
    pub width_mm: Option<i64>,
    #[serde(default)]
    pub height_mm: Option<i64>,
    #[serde(default)]
    pub max_weight_g: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackLine {
    pub sku: String,
    #[serde(default)]
    pub lot: Option<String>,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPackage {
    pub code: String,
    /// The package type's id, where one was chosen.
    #[serde(default)]
    pub package_type: Option<String>,
    /// The shelf the goods are on, by its code.
    pub location: String,
    pub lines: Vec<PackLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PackageLine {
    pub sku: String,
    pub lot: Option<String>,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub id: String,
    pub code: String,
    pub sscc: String,
    pub kind: Option<String>,
    pub location: String,
    pub lines: Vec<PackageLine>,
    pub version: i64,
    /// The package this one sits inside, when it does.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePackage {
    pub code: String,
    pub to: String,
}

/// Put one package inside another. The inner one moves with the outer one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nest {
    pub code: String,
    pub parent: String,
}

const TYPE_FIELDS: &str =
    "record::id(id) AS id, name, kind, length_mm, width_mm, height_mm, max_weight_g";

fn size_ok(value: Option<i64>) -> bool {
    value.is_none_or(|value| value >= 0)
}

/// Open a package type. The name is unique however it is typed.
pub async fn add_package_type(handle: &Handle, input: NewPackageType) -> Result<PackageType> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("stock.package_name").on_field("name"));
    }
    let kind = input.kind.trim();
    if kind != "box" && kind != "pallet" {
        return Err(AppError::new("stock.package_kind").on_field("kind"));
    }
    if !size_ok(input.length_mm)
        || !size_ok(input.width_mm)
        || !size_ok(input.height_mm)
        || !size_ok(input.max_weight_g)
    {
        return Err(AppError::new("stock.package_size").on_field("lengthMm"));
    }
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('stock_package_type', $id) SET
                 name = $name, kind = $kind,
                 length_mm = $length, width_mm = $width, height_mm = $height,
                 max_weight_g = $weight
             RETURN {TYPE_FIELDS}"
        ))
        .bind(("id", id))
        .bind(("name", name.to_string()))
        .bind(("kind", kind.to_string()))
        .bind(("length", input.length_mm))
        .bind(("width", input.width_mm))
        .bind(("height", input.height_mm))
        .bind(("weight", input.max_weight_g))
        .await
        .map_err(AppError::from)?;
    let row: Option<PackageType> = response.take(0).map_err(|err| {
        let mapped = AppError::from(err);
        if mapped.code == "db.duplicate"
            && mapped.params.get("index").map(String::as_str) == Some("stock_package_type_name")
        {
            AppError::conflict("stock.package_type_taken")
                .on_field("name")
                .with("name", name)
        } else {
            mapped
        }
    })?;
    row.ok_or_else(|| AppError::internal("stock.package_type_not_created"))
}

struct Shelf {
    id: String,
    kind: String,
}

/// A shelf of a company this request sees (spec 189).
async fn shelf(handle: &Handle, code: &str) -> Result<Shelf> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        kind: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, kind FROM stock_location
             WHERE code_key = fn::fold_key($code) AND archived = false{WAREHOUSE_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .map(|row| Shelf {
            id: row.id,
            kind: row.kind,
        })
        .ok_or_else(|| AppError::not_found("stock.no_such_location").on_field("location"))
}

async fn type_exists(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('stock_package_type', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// How much of this product, and this batch where one is named, the shelf holds.
async fn held(handle: &Handle, product: &str, place: &str, lot: Option<&str>) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(
                 SELECT VALUE qty FROM stock_on_hand
                 WHERE product = type::record('product', $product)
                   AND location = type::record('stock_location', $place)
                   AND (
                        ($lot ?? NONE) = NONE AND lot = NONE
                        OR lot = type::record('stock_lot', $lot)
                   )
             )",
        )
        .bind(("product", product.to_string()))
        .bind(("place", place.to_string()))
        .bind(("lot", lot.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

async fn next_serial(handle: &Handle) -> Result<u64> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE serial FROM stock_package ORDER BY serial DESC LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(rows.first().copied().unwrap_or(0).max(0) as u64 + 1)
}

struct NamedLine {
    product: String,
    sku: String,
    lot: Option<String>,
    qty: Decimal,
}

async fn name_lines(handle: &Handle, lines: &[PackLine], place: &str) -> Result<Vec<NamedLine>> {
    if lines.is_empty() {
        return Err(AppError::new("stock.package_empty").on_field("lines"));
    }
    let mut named = Vec::new();
    for line in lines {
        if line.qty <= Decimal::ZERO {
            return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
        }
        let product = xlarge_module_products::published::by_sku(handle, &line.sku)
            .await?
            .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
        let lot = tidy(line.lot.clone());
        let lot_id = match &lot {
            Some(code) => Some(lot_id(handle, &product.id, code).await?),
            None => None,
        };
        let there = held(handle, &product.id, place, lot_id.as_deref()).await?;
        if there < line.qty {
            return Err(AppError::new("stock.package_short").on_field("qty"));
        }
        named.push(NamedLine {
            product: product.id,
            sku: product.sku,
            lot: lot_id,
            qty: line.qty,
        });
    }
    Ok(named)
}

async fn lot_id(handle: &Handle, product: &str, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_lot
             WHERE product = type::record('product', $product)
               AND code_key = fn::fold_key($code) LIMIT 1",
        )
        .bind(("product", product.to_string()))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_lot").on_field("lot"))
}

/// Pack what the shelf holds into a new package. The goods stay on the shelf
/// until the package itself is moved.
pub async fn pack(handle: &Handle, input: NewPackage) -> Result<Package> {
    let code = input.code.trim();
    if code.is_empty() {
        return Err(AppError::new("stock.package_code").on_field("code"));
    }
    let place = shelf(handle, &input.location).await?;
    if place.kind != "internal" {
        return Err(AppError::new("stock.putaway_shelf").on_field("location"));
    }
    let package_type = tidy(input.package_type);
    if let Some(id) = &package_type
        && !type_exists(handle, id).await?
    {
        return Err(AppError::not_found("stock.no_such_package_type").on_field("packageType"));
    }
    let lines = name_lines(handle, &input.lines, &place.id).await?;
    let serial = next_serial(handle).await?;
    let label = sscc(serial)?;
    let id = ids::new_id();
    let stored: Vec<serde_json::Value> = lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "product": line.product,
                "sku": line.sku,
                "lot": line.lot,
                "qty": line.qty.to_string(),
            })
        })
        .collect();
    handle
        .guarded(
            "CREATE type::record('stock_package', $id) SET
                 code = $code, serial = <int>$serial, sscc = $sscc,
                 package_type = IF ($type ?? NONE) = NONE THEN NONE
                                ELSE type::record('stock_package_type', $type) END,
                 location = type::record('stock_location', $place);
             FOR $line IN $lines {
                 CREATE stock_package_line SET
                     package = type::record('stock_package', $id),
                     product = type::record('product', $line.product),
                     sku = $line.sku,
                     lot = IF ($line.lot ?? NONE) = NONE THEN NONE
                           ELSE type::record('stock_lot', $line.lot) END,
                     qty = <decimal>$line.qty;
             };",
        )
        .bind("id", &id)
        .bind("code", code.to_string())
        .bind("serial", serial.to_string())
        .bind("sscc", label)
        .bind("type", package_type)
        .bind("place", place.id)
        .bind("lines", stored)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate"
                && err.params.get("index").map(String::as_str) == Some("stock_package_code")
            {
                AppError::conflict("stock.package_code_taken")
                    .on_field("code")
                    .with("code", code)
            } else {
                err
            }
        })?;
    package(handle, code).await
}

/// The package and what it holds. The code is matched however it is typed. A
/// package belongs to the company of the shelf it stands on (spec 189).
pub async fn package(handle: &Handle, code: &str) -> Result<Package> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        version: i64,
        id: String,
        code: String,
        sscc: String,
        package_type: Option<String>,
        location: String,
        parent: Option<String>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, sscc, version,
                    IF package_type = NONE THEN NONE ELSE record::id(package_type) END AS package_type,
                    location.code AS location,
                    IF parent_package = NONE THEN NONE ELSE record::id(parent_package) END AS parent
                 FROM stock_package WHERE code_key = fn::fold_key($code){SHELF_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_package").on_field("code"))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT sku, IF lot = NONE THEN NONE ELSE lot.code END AS lot, qty
                 FROM stock_package_line
                 WHERE package = type::record('stock_package', $id)
                 ORDER BY sku",
        )
        .bind(("id", head.id.clone()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<PackageLine> = response.take(0).map_err(AppError::from)?;
    let kind = match &head.package_type {
        Some(id) => {
            let mut response = handle
                .conn()
                .query(
                    "SELECT VALUE kind FROM stock_package_type
                     WHERE id = type::record('stock_package_type', $id)",
                )
                .bind(("id", id.clone()))
                .await
                .map_err(AppError::from)?;
            let kinds: Vec<String> = response.take(0).map_err(AppError::from)?;
            kinds.into_iter().next()
        }
        None => None,
    };
    Ok(Package {
        id: head.id,
        version: head.version,
        code: head.code,
        sscc: head.sscc,
        kind,
        location: head.location,
        lines,
        parent: head.parent,
    })
}

/// How deep a package may be nested. Deeper than this is treated as a cycle.
const NEST_LIMIT: u8 = 16;

/// Put `code` inside `parent`. A package inside itself, or inside one of its
/// own contents, is refused. When they sit on different shelves, the inner
/// package moves onto the outer one's shelf in the same write.
pub async fn nest(
    handle: &Handle,
    by: &str,
    code: &str,
    parent: &str,
    on_day: &str,
) -> Result<Package> {
    let child = package(handle, code).await?;
    let outer = package(handle, parent).await?;
    if child.id == outer.id || ancestor(&child.id, &outer.id, handle).await? {
        return Err(AppError::new("stock.package_cycle").on_field("parent"));
    }
    move_tree(handle, by, child, &outer.location, on_day, Some(&outer)).await
}

/// Whether `child` is `parent`, or sits above it. Nesting the other way
/// would make a circle.
async fn ancestor(child: &str, parent: &str, handle: &Handle) -> Result<bool> {
    let mut at = Some(parent.to_string());
    for _ in 0..NEST_LIMIT {
        let Some(id) = at else {
            return Ok(false);
        };
        if id == child {
            return Ok(true);
        }
        at = parent_of(handle, &id).await?;
    }
    Ok(true)
}

async fn parent_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Parent {
        parent: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT IF parent_package = NONE THEN NONE ELSE record::id(parent_package) END AS parent
             FROM type::record('stock_package', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Parent> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().and_then(|row| row.parent))
}

async fn children_of(handle: &Handle, id: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_package
             WHERE parent_package = type::record('stock_package', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Check and move the whole tree in one write. Also visit children left
/// behind by an earlier move whose parent is already at the destination.
pub async fn move_package(
    handle: &Handle,
    by: &str,
    code: &str,
    to: &str,
    on_day: &str,
) -> Result<Package> {
    move_tree(handle, by, package(handle, code).await?, to, on_day, None).await
}

async fn move_tree(
    handle: &Handle,
    by: &str,
    root: Package,
    to: &str,
    on_day: &str,
    outer: Option<&Package>,
) -> Result<Package> {
    let destination = shelf(handle, to).await?;
    if destination.kind != "internal" {
        return Err(AppError::new("stock.putaway_shelf").on_field("to"));
    }
    let code = root.code.clone();
    let mut lines = Vec::new();
    let mut packages = Vec::new();
    let mut pending = vec![(root, 0u8)];
    while let Some((packed, depth)) = pending.pop() {
        if depth > NEST_LIMIT {
            return Err(AppError::new("stock.package_cycle").on_field("code"));
        }
        packages.push(serde_json::json!({
            "id": packed.id, "version": packed.version, "nest": depth == 0 && outer.is_some()
        }));
        if !packed.location.eq_ignore_ascii_case(to.trim()) {
            lines.extend(packed.lines.into_iter().map(|line| crate::model::Moving {
                sku: line.sku,
                lot: line.lot,
                from: packed.location.clone(),
                to: to.trim().to_string(),
                qty: line.qty,
                unit: None,
                value: None,
                reference: Some(packed.code.clone()),
            }));
        }
        for child in children_of(handle, &packed.id).await? {
            pending.push((package(handle, &child).await?, depth + 1));
        }
    }
    if !lines.is_empty() || outer.is_some() {
        // Nesting writes the outer package too. A move that read its
        // children just before another box joined cannot leave it behind.
        let goods = crate::published::unwritten(handle, by, "transfer", lines, on_day).await?;
        let write = handle
            .guarded(
                r#"IF ($parent ?? NONE) != NONE {
                LET $locked = (UPDATE type::record('stock_package', $parent) SET version += 1
                    WHERE version = $parent_version RETURN VALUE id);
                IF array::len($locked) = 0 { THROW '{"code":"stock.stale"}' };
            };
            FOR $packed IN $packages {
                LET $changed = (UPDATE type::record('stock_package', $packed.id) SET
                    location = type::record('stock_location', $place), version += 1,
                    parent_package = IF $packed.nest THEN type::record('stock_package', $parent)
                                     ELSE parent_package END
                    WHERE version = $packed.version RETURN VALUE id);
                IF array::len($changed) = 0 { THROW '{"code":"stock.stale"}' };
            };"#,
            )
            .bind("packages", packages)
            .bind("place", &destination.id)
            .bind("parent", outer.map(|p| &p.id))
            .bind("parent_version", outer.map(|p| p.version));
        goods.append_to(write).run().await?;
    }
    package(handle, &code).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.add_package_type",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a box or a pallet type, with its size and the most it may weigh",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPackageType = read(input)?;
                    out(&add_package_type(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.pack",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Pack what a shelf holds into a package and give it an SSCC",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPackage = read(input)?;
                    out(&pack(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.nest",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put one package inside another, so they move as one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Nest = read(input)?;
                    out(&nest(
                        ctx.handle(),
                        &ctx.principal().user,
                        &input.code,
                        &input.parent,
                        &ctx.today().to_string(),
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "stock.move_package",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a package, and everything in it, onto another shelf",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: MovePackage = read(input)?;
                    out(&move_package(
                        ctx.handle(),
                        &ctx.principal().user,
                        &input.code,
                        &input.to,
                        &ctx.today().to_string(),
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "stock.package",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A package, where it sits, and what it holds",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        code: String,
                    }
                    let input: Asked = read(input)?;
                    out(&package(ctx.handle(), &input.code).await?)
                })
            },
        },
        ActionDef {
            name: "stock.package_label",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The SSCC label of a package and the lines it names",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        code: String,
                    }
                    let input: Asked = read(input)?;
                    let packed = package(ctx.handle(), &input.code).await?;
                    if !sscc_checks(&packed.sscc) {
                        return Err(AppError::new("stock.sscc").on_field("sscc"));
                    }
                    out(&packed)
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sscc_of_serial_one_ends_in_the_check_digit() {
        let label = sscc(1).expect("a serial");
        assert_eq!(label, "000000000000000017");
        assert!(sscc_checks(&label));
        assert!(!sscc_checks("000000000000000018"));
    }
}
