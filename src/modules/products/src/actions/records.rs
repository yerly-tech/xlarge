use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::categories;
use crate::model::{Change, Conversion, Converting, InOwnUnit, NewRecord, Record};

/// The unit comes back as its code rather than its id: a caller reading a
/// product wants `KG`, and an id is a thing to look up.
///
/// `sku_key` is in here and not in `Record`: a list sorted by it has to select
/// it, because the database refuses an `ORDER BY` over a field the projection
/// left out. The caller never sees it — the type it lands in has no such field.
const FIELDS: &str = "record::id(id) AS id, sku, sku_key, name, barcode, customs_code, \
                      kind ?? 'stocked' AS kind, \
                      unit.code AS unit, \
                      IF conversion_unit = NONE THEN NONE \
                      ELSE { unit: conversion_unit.code, formula: conversion_formula } END \
                      AS conversion, \
                      archived, version, \
                      IF category = NONE THEN NONE ELSE record::id(category) END AS category, \
                      IF income_account != NONE THEN income_account \
                         ELSE IF category = NONE THEN NONE ELSE category.income_account END \
                         AS income_account, \
                      IF expense_account != NONE THEN expense_account \
                         ELSE IF category = NONE THEN NONE ELSE category.expense_account END \
                         AS expense_account, \
                      IF tax != NONE THEN tax \
                         ELSE IF category = NONE THEN NONE ELSE category.tax END AS tax, \
                      { LET $product = id; (SELECT VALUE record::id(tag) FROM product_tag_link WHERE product = $product ORDER BY id) } AS tags, \
                      type::decimal(weight ?? 0) AS weight, \
                      type::decimal(volume ?? 0) AS volume, \
                      variant_limit ?? 200 AS variant_limit, \
                      invoice_policy ?? 'ordered' AS invoice_policy, \
                      website_description, website_images ?? [] AS website_images, \
                      { LET $product = id; (SELECT VALUE record::id(IF product = $product THEN other ELSE product END) FROM product_related WHERE kind = 'alternative' AND (product = $product OR other = $product)) } AS alternatives, \
                      { LET $product = id; (SELECT VALUE record::id(IF product = $product THEN other ELSE product END) FROM product_related WHERE kind = 'accessory' AND (product = $product OR other = $product)) } AS accessories, \
                      NONE AS scanned_variant";

pub async fn create(handle: &Handle, input: NewRecord) -> Result<Record> {
    let unit = unit_named(handle, &input.unit).await?;
    let id = ids::new_id();
    // Empty rather than absent: a `guarded` body binds through JSON, where
    // `None` arrives as NULL — which is not NONE, and an optional column
    // refuses it. The schema turns an empty string back into NONE.
    let barcode = tidy(input.barcode).unwrap_or_default();
    let customs_code = tidy(input.customs_code).unwrap_or_default();
    let kind = tidy(input.kind).unwrap_or_default();
    // The product and the default variant of itself (spec 187) in one
    // transaction: a product is never left without the row stock will count
    // by, and a barcode another variant already answers to refuses both.
    let mut committed = handle
        .guarded(format!(
            "CREATE type::record('product', $id)
             SET sku = $sku, name = $name, barcode = $barcode,
                 customs_code = $customs_code,
                 kind = IF $kind = '' THEN 'stocked' ELSE $kind END,
                 unit = type::record('uom', $unit);
             CREATE product_variant SET
                 product = type::record('product', $id),
                 code = $sku, barcode = $barcode, values = [],
                 price_extra = 0, cost = 0;
             RETURN (SELECT {FIELDS} FROM type::record('product', $id));"
        ))
        .bind("id", id.clone())
        .bind("sku", input.sku.clone())
        .bind("name", input.name)
        .bind("barcode", barcode)
        .bind("customs_code", customs_code)
        .bind("kind", kind)
        .bind("unit", unit)
        .run()
        .await
        .map_err(categories::translated)?;
    let rows: Vec<Record> = committed.answer().map_err(categories::translated)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::internal("products.not_created"))
}

/// `ordered` or `delivered`. Absent leaves the stored policy.
fn invoice_policy_of(value: Option<String>) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(text) => {
            let text = text.trim().to_string();
            if text == "ordered" || text == "delivered" {
                Ok(Some(text))
            } else {
                Err(AppError::new("products.bad_invoice_policy").on_field("invoicePolicy"))
            }
        }
    }
}

/// The unit a code names, or the refusal a person can act on.
///
/// Asked of `uom` rather than read from its table (contract rule 10), before
/// the write — and checked again in it, because `unit` is a `record<uom>`
/// asserting that the row exists. The refusal is the one the schema throws for
/// a product with no unit, so a person is told the same thing whichever of the
/// two noticed.
async fn unit_named(handle: &Handle, code: &str) -> Result<String> {
    xlarge_module_uom::published::unit_by_code(handle, code)
        .await?
        .ok_or_else(|| AppError::new("products.no_such_unit").on_field("unit"))
}

/// One product by id, or `products.not_found`.
///
/// Every write that names a row reads it first, because the audit entry needs
/// the row as it was: a trail that says what a field now is and never what it
/// was is no use to the person asking how something came to be wrong.
pub async fn get(handle: &Handle, id: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('product', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(categories::translate)?;
    row.ok_or_else(|| AppError::not_found("products.not_found"))
}

/// What a scanner read: a barcode or a SKU, in whatever case it arrived.
///
/// Over the two folded keys the schema keeps, so the answer does not depend on
/// which of them a warehouse happened to print on the label
/// (docs/invariants.md 195). Archived products answer too: a box on a shelf
/// does not stop existing because somebody retired the product.
///
/// **The barcode is asked first, and the order is written down rather than left
/// to the database.** It used to be one statement — `barcode_key = $code OR
/// sku_key = $code LIMIT 1` — which says nothing about which row comes back
/// when a code is one product's barcode and another product's SKU. The database
/// picked one, and the other product could never be scanned at all. A scanner
/// reads barcodes, so a barcode match is the answer; a SKU match is the answer
/// only when no barcode has that code. A variant's own barcode is a barcode,
/// and its code is a SKU: both are asked after the product's own, and the
/// answer names that variant.
///
/// The fold is `fn::fold_key`, the database's own, which is what the two key
/// columns are computed with. Folding it here in Rust instead is how the two
/// came apart: `to_lowercase` follows the rules of English, so a Turkish code
/// stored under one key was looked up under another and simply was not found.
pub async fn scan(handle: &Handle, code: &str) -> Result<Record> {
    let read = crate::gs1::read(code);
    let primary = read.keys.first().cloned().unwrap_or_default();
    let alt = read.keys.get(1).cloned().unwrap_or_else(|| primary.clone());
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM product WHERE barcode_key = fn::fold_key($code) LIMIT 1;
             SELECT {FIELDS} FROM product WHERE barcode_key = fn::fold_key($alt) LIMIT 1;
             SELECT record::id(id) AS id, record::id(product) AS product
               FROM product_variant WHERE barcode_key = fn::fold_key($code) LIMIT 1;
             SELECT record::id(id) AS id, record::id(product) AS product
               FROM product_variant WHERE barcode_key = fn::fold_key($alt) LIMIT 1;
             SELECT {FIELDS} FROM product WHERE sku_key = fn::fold_key($code) LIMIT 1;
             SELECT {FIELDS} FROM product WHERE sku_key = fn::fold_key($alt) LIMIT 1;
             SELECT record::id(id) AS id, record::id(product) AS product
               FROM product_variant WHERE code_key = fn::fold_key($code) LIMIT 1;
             SELECT record::id(id) AS id, record::id(product) AS product
               FROM product_variant WHERE code_key = fn::fold_key($alt) LIMIT 1"
        ))
        .bind(("code", primary))
        .bind(("alt", alt))
        .await
        .map_err(AppError::from)?;
    let by_barcode: Vec<Record> = response.take(0).map_err(AppError::from)?;
    if let Some(found) = by_barcode.into_iter().next() {
        return Ok(found);
    }
    let by_alt_barcode: Vec<Record> = response.take(1).map_err(AppError::from)?;
    if let Some(found) = by_alt_barcode.into_iter().next() {
        return Ok(found);
    }
    let by_variant_barcode: Vec<ScannedVariant> = response.take(2).map_err(AppError::from)?;
    if let Some(found) = by_variant_barcode.into_iter().next() {
        return product_of_variant(handle, found).await;
    }
    let by_alt_variant_barcode: Vec<ScannedVariant> = response.take(3).map_err(AppError::from)?;
    if let Some(found) = by_alt_variant_barcode.into_iter().next() {
        return product_of_variant(handle, found).await;
    }
    let by_sku: Vec<Record> = response.take(4).map_err(AppError::from)?;
    if let Some(found) = by_sku.into_iter().next() {
        return Ok(found);
    }
    let by_alt_sku: Vec<Record> = response.take(5).map_err(AppError::from)?;
    if let Some(found) = by_alt_sku.into_iter().next() {
        return Ok(found);
    }
    let by_variant_code: Vec<ScannedVariant> = response.take(6).map_err(AppError::from)?;
    if let Some(found) = by_variant_code.into_iter().next() {
        return product_of_variant(handle, found).await;
    }
    let by_alt_variant_code: Vec<ScannedVariant> = response.take(7).map_err(AppError::from)?;
    if let Some(found) = by_alt_variant_code.into_iter().next() {
        return product_of_variant(handle, found).await;
    }
    Err(AppError::not_found("products.nothing_scanned").on_field("code"))
}

/// A variant the scan named, before its product is read back.
#[derive(Debug, Deserialize, SurrealValue)]
struct ScannedVariant {
    id: String,
    product: String,
}

/// The product that owns the variant, with the variant named on the answer.
async fn product_of_variant(handle: &Handle, found: ScannedVariant) -> Result<Record> {
    let mut record = get(handle, &found.product).await?;
    record.scanned_variant = Some(found.id);
    Ok(record)
}

/// Change what was named, and only what was named.
///
/// One statement, so the version check and the write it guards cannot come
/// apart. The SKU is not among them: it is `READONLY` in the schema.
pub async fn update(handle: &Handle, id: &str, change: Change) -> Result<Record> {
    let unit = match change.unit.as_deref() {
        Some(code) => Some(unit_named(handle, code).await?),
        None => None,
    };
    // Checked before the write, where the database cannot: that the unit is
    // there and that the formula reads and gives a positive number. What the
    // database can refuse — another kind, both or neither, no letters — it
    // refuses in the same statement.
    let conversion = match &change.conversion {
        None => None,
        Some(None) => Some(None),
        Some(Some(Conversion { unit, formula })) => {
            // The engine reads a tab or a line break as a space; the schema
            // keeps a formula to one line of the characters it allows. Said
            // here, where it is placed, rather than as the database's refusal
            // of a field the caller never named.
            if let Some(at) = formula
                .trim()
                .chars()
                .position(|c| matches!(c, '\t' | '\n' | '\r'))
            {
                let lead = formula.chars().take_while(|c| c.is_whitespace()).count();
                return Err(AppError::new("formula.syntax")
                    .with("at", lead + at + 1)
                    .on_field("conversion"));
            }
            let target = xlarge_module_uom::published::unit_by_code(handle, unit)
                .await?
                .ok_or_else(|| AppError::new("products.no_such_unit").on_field("conversion"))?;
            crate::published::per_unit(formula).map_err(|err| err.on_field("conversion"))?;
            Some(Some((target, formula.trim().to_string())))
        }
    };
    // Each account and the tax: the product's own when it names one, and the
    // category's otherwise. The projection resolves that on the way out, so
    // what is stored here is only the override.
    let income = categories::mentioned_account(change.income_account, "incomeAccount")?;
    let expense = categories::mentioned_account(change.expense_account, "expenseAccount")?;
    let tax = categories::mentioned_tax(change.tax)?;
    let category = categories::mentioned_category(handle, change.category).await?;
    let weight = categories::measure(change.weight, "weight")?;
    let volume = categories::measure(change.volume, "volume")?;
    let invoice_policy = invoice_policy_of(change.invoice_policy)?;
    let description = crate::showroom::description(change.website_description)?;
    let images = crate::showroom::images(change.website_images)?;
    let alternatives = match change.alternatives {
        None => None,
        Some(ids) => Some(crate::showroom::live(handle, id, &ids).await?),
    };
    let accessories = match change.accessories {
        None => None,
        Some(ids) => Some(crate::showroom::live(handle, id, &ids).await?),
    };
    let set_description = description.is_some();
    let description_text = description.flatten().unwrap_or_default();
    let set_images = images.is_some();
    let image_rows = images.unwrap_or_default();
    // The product and its default variant share one barcode (spec 187). Both
    // writes are this one query, and the variant moves only when the product
    // did, so a stale version changes neither and a barcode another variant
    // already answers to refuses both.
    let mut response = handle
        .conn()
        .query(format!(
            "BEGIN;
             UPDATE type::record('product', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 barcode = IF $set_barcode THEN $barcode ELSE barcode END,
                 customs_code = IF $set_customs THEN $customs_code ELSE customs_code END,
                 kind = IF $set_kind THEN $kind ELSE kind END,
                 unit = IF $set_unit THEN type::record('uom', $unit) ELSE unit END,
                 conversion_unit = IF $set_conversion THEN
                     (IF $conversion_unit = NONE THEN NONE
                      ELSE type::record('uom', $conversion_unit) END)
                     ELSE conversion_unit END,
                 conversion_formula = IF $set_conversion THEN $conversion_formula
                     ELSE conversion_formula END,
                 category = IF $set_category THEN
                     (IF $category = NONE THEN NONE
                      ELSE type::record('product_category', $category) END)
                     ELSE category END,
                 income_account = IF $set_income THEN $income ELSE income_account END,
                 expense_account = IF $set_expense THEN $expense ELSE expense_account END,
                 tax = IF $set_tax THEN $tax ELSE tax END,
                 weight = IF $set_weight THEN <decimal> $weight ELSE weight END,
                 volume = IF $set_volume THEN <decimal> $volume ELSE volume END,
                 invoice_policy = IF $set_policy THEN $policy ELSE invoice_policy END,
                 website_description = IF $set_description THEN $description ELSE website_description END,
                 website_images = IF $set_images THEN $images ELSE website_images END,
                 version = version + 1
             WHERE version = $version
             RETURN {FIELDS};
             UPDATE product_variant SET barcode = $barcode, version = version + 1
             WHERE $set_barcode = true
               AND product = type::record('product', $id)
               AND combination_key = ''
               AND product.version = $version + 1;
             COMMIT;"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", change.name.is_some()))
        .bind(("name", change.name.unwrap_or_default().trim().to_string()))
        .bind(("set_barcode", change.barcode.is_some()))
        .bind(("barcode", tidy(change.barcode.flatten())))
        .bind(("set_customs", change.customs_code.is_some()))
        .bind(("customs_code", tidy(change.customs_code.flatten())))
        .bind(("set_kind", change.kind.is_some()))
        .bind(("kind", tidy(change.kind)))
        .bind(("set_unit", unit.is_some()))
        .bind(("unit", unit.unwrap_or_default()))
        .bind(("set_conversion", conversion.is_some()))
        .bind((
            "conversion_unit",
            conversion.clone().flatten().map(|(target, _)| target),
        ))
        .bind((
            "conversion_formula",
            conversion.flatten().map(|(_, formula)| formula),
        ))
        .bind(("set_category", category.set))
        .bind(("category", category.value))
        .bind(("set_income", income.set))
        .bind(("income", income.value))
        .bind(("set_expense", expense.set))
        .bind(("expense", expense.value))
        .bind(("set_tax", tax.set))
        .bind(("tax", tax.value))
        .bind(("set_weight", weight.is_some()))
        .bind(("weight", weight.unwrap_or(rust_decimal::Decimal::ZERO).to_string()))
        .bind(("set_volume", volume.is_some()))
        .bind(("volume", volume.unwrap_or(rust_decimal::Decimal::ZERO).to_string()))
        .bind(("set_policy", invoice_policy.is_some()))
        .bind(("policy", invoice_policy.unwrap_or_default()))
        .bind(("set_description", set_description))
        .bind(("description", description_text))
        .bind(("set_images", set_images))
        .bind(("images", image_rows))
        .await
        .map_err(AppError::from)?;
    // BEGIN, the product, the default variant, COMMIT. A failed transaction
    // marks every statement, and the first of those marks is a placeholder, so
    // the cause is the one that is not.
    let errors = response.take_errors();
    if !errors.is_empty() {
        return Err(categories::translated(real_transaction_error(errors)));
    }
    let rows: Vec<Record> = response.take(1).map_err(categories::translate)?;
    let row = rows.into_iter().next().ok_or_else(|| stale_or_gone(id))?;
    if let Some(others) = &alternatives {
        crate::showroom::replace(handle, id, "alternative", others).await?;
    }
    if let Some(others) = &accessories {
        crate::showroom::replace(handle, id, "accessory", others).await?;
    }
    if alternatives.is_some() || accessories.is_some() {
        return get(handle, id).await;
    }
    Ok(row)
}

/// A quantity counted in some unit, said exactly in the product's own. Reads
/// only. The exact value, uncut: stock cuts a converted quantity to six places
/// half to even before it writes a move (ADR 0020), so a result with more
/// places books as its rounded value, and one that rounds to nothing is
/// refused. The quantity and the unit it is in come from one reading.
pub async fn convert(handle: &Handle, input: Converting) -> Result<InOwnUnit> {
    let product = crate::published::by_sku(handle, &input.sku)
        .await?
        .ok_or_else(|| AppError::not_found("products.not_found").on_field("sku"))?;
    let counted =
        crate::published::in_own_unit(handle, &product.id, input.qty, &input.unit).await?;
    Ok(InOwnUnit {
        sku: product.sku,
        qty: counted.qty,
        unit: counted.code,
    })
}

/// Put one away. There is no delete action here at all — not one that refuses,
/// an absence — because every stock move and every invoice line already names
/// this row (docs/invariants.md 196).
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, true).await
}

/// The way back. An archive nobody can undo is a delete with extra steps.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(handle: &Handle, id: &str, version: i64, archived: bool) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('product', $id)
             SET archived = $archived, version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(categories::translate)?;
    rows.into_iter().next().ok_or_else(|| stale_or_gone(id))
}

/// The statement that failed, out of the placeholders a rolled-back transaction
/// puts on every other one.
fn real_transaction_error(errors: std::collections::HashMap<usize, surrealdb::Error>) -> AppError {
    const PLACEHOLDERS: [&str; 2] = [
        "was not executed due to a failed transaction",
        "the transaction was aborted due to a prior error",
    ];
    let mut ordered: Vec<(usize, surrealdb::Error)> = errors.into_iter().collect();
    ordered.sort_by_key(|(at, _)| *at);
    match ordered.into_iter().find(|(_, err)| {
        let text = err.to_string();
        !PLACEHOLDERS.iter().any(|filler| text.contains(filler))
    }) {
        Some((_, err)) => AppError::from(err),
        None => AppError::internal("db.transaction_failed_without_a_cause"),
    }
}

/// No row came back from a write that named one row. Either somebody else moved
/// the version first or it is not there; the caller re-reads either way, so one
/// code says both.
fn stale_or_gone(id: &str) -> AppError {
    AppError::new("products.stale")
        .with("id", id)
        .on_field("version")
}

/// The two indexed fields the palette and the list search. A word, or the
/// start of one, is enough (spec 165): the index keeps every prefix, so a
/// fragment from the middle of a SKU no longer finds it.
pub const SEARCH_FILTER: &str = "(name @@ $query OR sku_key @@ $query)";

/// Every list pages. Sorted by SKU, which is what a person scanning a list
/// looks for, and the cursor follows the sort key rather than the id.
pub async fn list(handle: &Handle, page: Page, include_archived: bool) -> Result<Listing<Record>> {
    // Every condition a literal, so the tenant-boundary scan can see everything
    // that reaches the query; the word somebody typed travels as a bound
    // parameter.
    let mut filter: Vec<&str> = Vec::new();
    if !include_archived {
        // An archived product is not a way back in through the search box
        // (docs/invariants.md 13).
        filter.push("archived = false");
    }
    if page.searched().is_some() {
        // By name or by SKU, whatever case either was typed in
        // (docs/invariants.md 14). `sku_key` is the fold the index already
        // stores, and the full-text analyzer folds the same way (spec 165).
        filter.push(SEARCH_FILTER);
    }
    let binds = page.query_binds();

    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "product",
            fields: FIELDS,
            order_by: "sku_key",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        // The stored key, not a Rust recomputation of it. The list is ordered
        // by `sku_key`, so a cursor that folds the SKU a second way lands
        // somewhere else in the order — which for a Turkish SKU at a page
        // boundary means a row repeats or a row is lost.
        |row: &Record| Cursor::at(row.sku_key.clone(), row.id.clone()),
    )
    .await
}
