use rust_decimal::Decimal;
use xlarge_module_products::published::ProductRef;
use xlarge_platform::books;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{
    Batches, KeepingBySerial, KeepingInBatches, Lot, Move, Moving, NewLot, ScanHit, Serials,
};

const LOT_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, code, code_key, \
                          produced_on, expires_on, version";
// ──────────────────────────────── lots ───────────────────────────────

/// The lot with this code on this product, made if it is not there yet.
///
/// Find-or-create rather than create, because a delivery note names a batch and
/// the second delivery of that batch is the same batch. Two callers doing this
/// at once both find or both create, and the unique index decides — so this
/// reads again after a duplicate rather than answering with a refusal nobody
/// can act on.
pub async fn find_or_create_lot(handle: &Handle, input: NewLot) -> Result<Lot> {
    find_or_create_lot_on(handle, input, None).await
}

/// The same, on the workspace's day a batch arrives: a batch that says no last
/// day takes its produced day, or that day, plus the product's default shelf
/// life (spec 016).
pub async fn find_or_create_lot_on(
    handle: &Handle,
    input: NewLot,
    arrived: Option<&str>,
) -> Result<Lot> {
    let product = product_named(handle, &input.sku).await?.id;
    if let Some(found) = lot_by_code(handle, &product, &input.code).await? {
        return Ok(found);
    }
    match create_lot(handle, &product, &input, arrived).await {
        Ok(lot) => Ok(lot),
        // Somebody else created it between the read and the write. That is the
        // same answer, not a failure — which is what find-or-create means when
        // two delivery notes are entered at once.
        Err(refusal) if refusal.code == "db.duplicate" => {
            lot_by_code(handle, &product, &input.code)
                .await?
                .ok_or(refusal)
        }
        Err(refusal) => Err(refusal),
    }
}

/// A day as a label means it: parsed, so 31 February is refused with a code
/// that says so, and written back zero-padded.
fn day(text: &Option<String>, field: &'static str) -> Result<Option<String>> {
    match tidy(text.clone()) {
        None => Ok(None),
        Some(text) => chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map(|day| Some(day.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("stock.not_a_day").on_field(field)),
    }
}

async fn create_lot(
    handle: &Handle,
    product: &str,
    input: &NewLot,
    arrived: Option<&str>,
) -> Result<Lot> {
    let produced_on = day(&input.produced_on, "producedOn")?;
    let expires_on = day(&input.expires_on, "expiresOn")?;
    let expires_on = expiry_on(
        handle,
        product,
        expires_on,
        produced_on.as_deref().or(arrived),
    )
    .await?;
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE stock_lot SET
                 product = type::record('product', $product),
                 code = $code,
                 produced_on = $produced ?? NONE,
                 expires_on = $expires ?? NONE
             RETURN {LOT_FIELDS}"
        ))
        .bind(("product", product.to_string()))
        .bind(("code", input.code.trim().to_string()))
        .bind(("produced", produced_on))
        .bind(("expires", expires_on))
        .await
        .map_err(AppError::from)?;
    let row: Option<Lot> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("stock.lot_not_created"))
}

/// A new batch takes the product's shelf life unless it has an explicit date.
pub(super) async fn expiry_on(
    handle: &Handle,
    product: &str,
    mut expires_on: Option<String>,
    base: Option<&str>,
) -> Result<Option<String>> {
    if expires_on.is_none()
        && let Some(base) = base
    {
        let mut response = handle
            .conn()
            .query("SELECT VALUE shelf_life_days FROM type::record('stock_item', $product)")
            .bind(("product", product.to_string()))
            .await
            .map_err(AppError::from)?;
        let days: Option<Option<i64>> = response.take(0).map_err(AppError::from)?;
        if let (Some(days), Ok(base)) = (
            days.flatten(),
            chrono::NaiveDate::parse_from_str(base, "%Y-%m-%d"),
        ) {
            expires_on = Some((base + chrono::Duration::days(days)).to_string());
        }
    }
    Ok(expires_on)
}

pub(crate) async fn lot_by_code(handle: &Handle, product: &str, code: &str) -> Result<Option<Lot>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LOT_FIELDS} FROM stock_lot
             WHERE product = type::record('product', $product)
                   AND code_key = fn::fold_key($code)
             LIMIT 1"
        ))
        .bind(("product", product.to_string()))
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Lot> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The product a SKU names, asked of products rather than read from its table
/// (contract rule 10), or the refusal a person can act on.
///
/// Before the write, and checked again in it: `stock_move.product` asserts the
/// row exists, so a product gone between here and the write is refused there.
pub(crate) async fn product_named(handle: &Handle, sku: &str) -> Result<ProductRef> {
    xlarge_module_products::published::by_sku(handle, sku)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))
}

/// Keep one product in batches, or stop, before anything of it has moved.
///
/// It had no door at all: `stock_lot_tracked` was a field the schema defined
/// and nothing but a test or a rehearsal's raw query could set, so no person
/// could keep a reagent in batches and no batch rule could be met through the
/// product. The rule it keeps is the database's
/// (`stock_batches_are_decided_before_the_first_move`); this only names the
/// product by the code on its label.
///
/// Answers what it was and what it is now. What it was comes from the write
/// itself (`RETURN BEFORE`) rather than a read first: stock reads no table
/// products owns (contract rule 10), and it writes only the field it added.
/// The serials a receipt names, one a line, as they are typed, pasted or
/// scanned (spec 093).
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialsTyped {
    #[serde(default)]
    pub serials: Option<String>,
}

/// The variant a caller named on a receipt, or none when the field was left
/// out. Read off the raw call: `Moving` is shared with issue and transfer,
/// which do not name a variant, and an unknown field there is ignored.
pub(super) fn variant_asked(input: &serde_json::Value) -> Option<String> {
    input
        .get("variant")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

/// Which variant a receipt shelves (spec 187).
///
/// Nothing named is the product's own default, and so is naming that default.
/// Both are stored as no variant: that is the shelf issues, deliveries and
/// older receipts already count, and writing the default's id beside it would
/// be a second shelf the rest of the warehouse cannot see. A size is a
/// different shelf, so it is stored as that variant.
pub(crate) async fn receipt_variant(
    handle: &Handle,
    product: &str,
    asked: Option<&str>,
) -> Result<Option<String>> {
    shelf_variant(handle, product, asked, true).await
}

/// Which variant goods sent back leave from: the one their receipt shelved,
/// stored as [`receipt_variant`] stores it. A size archived since is still a
/// shelf with goods on it, so it is not refused here; the default is still
/// no variant.
pub(crate) async fn return_variant(
    handle: &Handle,
    product: &str,
    shelved: Option<&str>,
) -> Result<Option<String>> {
    match shelved.map(str::trim).filter(|id| !id.is_empty()) {
        None => Ok(None),
        Some(id) => shelf_variant(handle, product, Some(id), false).await,
    }
}

async fn shelf_variant(
    handle: &Handle,
    product: &str,
    asked: Option<&str>,
    refuse_archived: bool,
) -> Result<Option<String>> {
    let product = product.trim().trim_start_matches("product:");
    let asked = asked.map(str::trim).filter(|id| !id.is_empty());
    let found = match asked {
        None => xlarge_module_products::published::default_variant(handle, product)
            .await?
            .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?,
        Some(id) => {
            let named = xlarge_module_products::published::variant_named(handle, id)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("stock.no_such_variant")
                        .with("variant", id)
                        .on_field("variant")
                })?;
            let owns = named.product.trim().trim_start_matches("product:");
            if owns != product {
                return Err(AppError::new("stock.variant_not_of_product")
                    .with("variant", id)
                    .on_field("variant"));
            }
            if refuse_archived && named.archived {
                return Err(AppError::new("stock.variant_archived")
                    .with("variant", id)
                    .on_field("variant"));
            }
            named
        }
    };
    if found.is_default {
        Ok(None)
    } else {
        Ok(Some(found.id))
    }
}

/// A receipt, unit by unit where it names serials: each serial a batch of
/// one, so the guard sees each unit on its own. Receiving three serial-kept
/// units asks for three serials; the move guard refuses a serial-kept
/// product's receipt that names none (spec 093).
///
/// `variant` is the variant's id when a size is being shelved, and none when
/// the receipt is the product's own default (spec 187).
pub async fn receive_with_serials(
    handle: &Handle,
    by: &str,
    moving: Moving,
    serials: Option<String>,
    on_day: &str,
    variant: Option<String>,
) -> Result<Vec<Move>> {
    receive_checked(handle, by, moving, serials, on_day, variant, None).await
}

pub(super) async fn receive_checked(
    handle: &Handle,
    by: &str,
    moving: Moving,
    serials: Option<String>,
    on_day: &str,
    variant: Option<String>,
    check_count: Option<bool>,
) -> Result<Vec<Move>> {
    let named: Vec<String> = serials
        .unwrap_or_default()
        .lines()
        .flat_map(|line| line.split(','))
        .map(|serial| serial.trim().to_string())
        .filter(|serial| !serial.is_empty())
        .collect();
    if named.is_empty() {
        return receive_booked(handle, by, moving, on_day, variant, check_count).await;
    }
    let mut seen = std::collections::BTreeSet::new();
    if named
        .iter()
        .any(|serial| !seen.insert(serial.to_uppercase()))
    {
        return Err(AppError::new("stock.serial_twice").on_field("serials"));
    }
    if Decimal::from(named.len()) != moving.qty {
        return Err(AppError::new("stock.serials_count")
            .with("qty", moving.qty.normalize())
            .with("serials", named.len())
            .on_field("serials"));
    }
    let each = moving.value.map(|value| value / moving.qty);
    let mut rows = Vec::new();
    let last = named.len() - 1;
    let mut remaining = moving.value;
    for (index, serial) in named.into_iter().enumerate() {
        let lot = find_or_create_lot_on(
            handle,
            NewLot {
                sku: moving.sku.clone(),
                code: serial,
                produced_on: None,
                expires_on: None,
            },
            Some(on_day),
        )
        .await?;
        // Keep the remainder on the last unit so the cost of the
        // receipt survives a split into thirds.
        let value = if index == last { remaining } else { each };
        if let (Some(left), Some(cost)) = (&mut remaining, value) {
            *left -= cost;
        }
        let mut row = super::moving::prepared(
            handle,
            "receipt",
            Moving {
                lot: Some(lot.code),
                qty: Decimal::ONE,
                value,
                ..moving.clone()
            },
        )
        .await?;
        row["variant_id"] = serde_json::json!(variant);
        rows.push(row);
    }
    super::moving::receive_units(handle, by, on_day, rows, check_count).await
}

/// One receipt, with the variant it shelves. Issue and transfer do not come
/// through here: they keep the product's own shelf.
async fn receive_booked(
    handle: &Handle,
    by: &str,
    moving: Moving,
    on_day: &str,
    variant: Option<String>,
    check_count: Option<bool>,
) -> Result<Vec<Move>> {
    super::moving::checked_move(
        handle,
        by,
        "receipt",
        moving,
        on_day,
        None,
        (books::kind::DELIVERY_COST, books::kind::RETURN_COST),
        variant,
        check_count,
    )
    .await
}

/// Keep a product by serial number, or stop (spec 093): a serial-kept
/// product is kept in batches, so turning it on keeps it in batches too.
/// Refused where stock of it is not on serials yet.
pub async fn keep_by_serial(handle: &Handle, input: KeepingBySerial) -> Result<Serials> {
    let product = product_named(handle, &input.sku).await?;
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('product', $product)
                 SET stock_serial_tracked = $serials,
                     stock_lot_tracked = IF $serials THEN true ELSE stock_lot_tracked END,
                     version += 1
             RETURN AFTER",
        )
        .bind(("product", product.id))
        .bind(("serials", input.serials))
        .await
        .map_err(AppError::from)?;
    let after: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let after =
        after.ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
    Ok(Serials {
        sku: product.sku,
        serials: after["stock_serial_tracked"].as_bool().unwrap_or(false),
    })
}

pub async fn keep_in_batches(
    handle: &Handle,
    input: KeepingInBatches,
) -> Result<(Batches, Batches)> {
    let product = product_named(handle, &input.sku).await?;
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('product', $product)
                 SET stock_lot_tracked = $batches, version += 1
             RETURN BEFORE",
        )
        .bind(("product", product.id))
        .bind(("batches", input.batches))
        .await
        .map_err(AppError::from)?;
    let before: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let before =
        before.ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
    Ok((
        Batches {
            sku: product.sku.clone(),
            batches: before["stock_lot_tracked"].as_bool().unwrap_or(false),
        },
        Batches {
            sku: product.sku,
            batches: input.batches,
        },
    ))
}

/// What a scanned code is.
///
/// One question with three possible answers — a batch number, a barcode, a SKU
/// — because the person holding the scanner does not know which they are
/// pointing at, and a warehouse that has to choose the right screen first is a
/// warehouse that chooses wrong.
///
/// Across every product, not within one: a lot code is unique per product, so
/// the same batch number can belong to two of them and naming only the first
/// would be an answer that is wrong half the time. It is folded rather than
/// lowercased, so `l-2026-01`, `L-2026-01` and a Turkish code typed in capitals
/// are one code — `fn::fold_key` is the same function the unique index is built
/// on, which is what makes the match and the index agree.
///
/// The workspace is the whole of the scope, and nothing here says so: a
/// workspace is a database (ADR 0007), so another one's batch number is not
/// absent from the answer, it is absent from the table.
pub async fn scan(handle: &Handle, code: &str) -> Result<Vec<ScanHit>> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AppError::new("stock.nothing_scanned").on_field("code"));
    }
    // The batches are this module's own, read here. The product half — a SKU
    // or a barcode — is products' question, asked through what products
    // publishes rather than by reading its table (contract rule 10). The lots'
    // `product.sku` and `product.name` follow stock's own link to fields
    // products publishes, which is what a link is for.
    let mut response = handle
        .conn()
        .query(
            "SELECT 'lot' AS what, record::id(id) AS id, code,
                    record::id(product) AS product,
                    product.sku AS sku, product.name AS product_name,
                    expires_on, NONE AS scanned_lot, NONE AS scanned_serial
                    , 0dec AS on_hand
             FROM stock_lot WHERE code_key = fn::fold_key($code)",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut hits: Vec<ScanHit> = response.take(0).map_err(AppError::from)?;
    let read = xlarge_module_products::published::read_barcode(code);
    for found in xlarge_module_products::published::by_sku_or_barcode(handle, code).await? {
        hits.push(ScanHit {
            what: "product".into(),
            id: found.id.clone(),
            code: found.sku.clone(),
            product: found.id,
            sku: found.sku,
            product_name: found.name,
            expires_on: read.expiry.clone(),
            scanned_lot: read.lot.clone(),
            scanned_serial: read.serial.clone(),
            on_hand: Decimal::ZERO,
        });
    }
    // What the shelves hold of each (spec 016): the scan answer a warehouse
    // keeper acts on. Another company's shelves are not in that number (spec 189).
    let (open, companies) = company::bound(handle);
    for hit in &mut hits {
        let mut response = handle
            .conn()
            .query(
                // The sum of nothing is the integer 0, so it is cast.
                "RETURN <decimal> math::sum((SELECT VALUE qty FROM stock_on_hand
                     WHERE location.kind = 'internal' AND owner = NONE
                       AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)
                       AND IF $lot THEN lot = type::record('stock_lot', $id)
                           ELSE product = type::record('product', $id) END))",
            )
            .bind(("lot", hit.what == "lot"))
            .bind(("id", hit.id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?;
        let held: Option<Decimal> = response.take(0).map_err(AppError::from)?;
        hit.on_hand = held.unwrap_or_default();
    }
    // Sorted in Rust, on the whole key: the database returns the two halves in
    // the order the tables hold them, and that is an order that changes when a
    // row is written.
    hits.sort_by(|a, b| (&a.what, &a.sku, &a.code).cmp(&(&b.what, &b.sku, &b.code)));
    Ok(hits)
}

pub async fn lots(handle: &Handle, page: Page) -> Result<Listing<Lot>> {
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by the batch number, in whatever case it was typed.
    let filter: &[&str] = if page.searched().is_some() {
        &["code_key CONTAINS fn::fold_key($query)"]
    } else {
        &[]
    };
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_lot",
            fields: LOT_FIELDS,
            order_by: "code_key",
            sort_key: SortKey::Text,
            newest_first: false,
            filter,
        },
        &page,
        page.query_binds(),
        |row: &Lot| Cursor::at(row.code_key.clone(), row.id.clone()),
    )
    .await
}
