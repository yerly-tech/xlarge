//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. The laboratory records which lot a test used, and it
//! needs the lot's code and its expiry day as they are at that moment — so it
//! asks here, and the schema checks the copy against the lot through the link
//! in the same write. A sample drawn from a batch asks which product the batch
//! is of, here too.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;

use crate::SHELF_AND;
use crate::model::LotStatus;
/// What purchase hands stock with goods that arrive (spec 019).
pub use crate::model::{RateUsed, Receiving, Selling, SendingBack};

/// A delivery as an e-despatch file names it (spec 178). No plate and no tax
/// number: those are not on the note. The caller writes the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DespatchLine {
    pub position: i64,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DespatchSource {
    pub id: String,
    pub code: String,
    pub shipped_on: String,
    pub partner_name: String,
    pub lines: Vec<DespatchLine>,
}

/// One delivery note, for the module that writes the UBL-TR despatch file.
pub async fn despatch_source(handle: &Handle, id: &str) -> Result<DespatchSource> {
    let note = crate::delivery::delivery(handle, id).await?;
    Ok(DespatchSource {
        id: note.id,
        code: note.code,
        shipped_on: note.shipped_on,
        partner_name: note.partner_name,
        lines: note
            .lines
            .into_iter()
            .map(|line| DespatchLine {
                position: line.position,
                description: line.description,
                qty: line.qty,
                unit: line.unit,
            })
            .collect(),
    })
}

/// What a lot is, right now.
///
/// Its own action because the laboratory asks it before attaching a lot to a
/// result, and a refusal that can say *when* it expired is worth more than one
/// that says no.
pub async fn lot_status(handle: &Handle, lot: &str, on_day: &str) -> Result<LotStatus> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, expires_on, record::id(product) AS product,
                    IF expires_on != NONE AND expires_on < $on_day
                        THEN 'expired' ELSE 'usable' END AS status
             FROM type::record('stock_lot', $lot)",
        )
        .bind(("lot", lot.to_string()))
        .bind(("on_day", on_day.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<LotStatus> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_lot").on_field("lot"))
}

/// Goods arriving from a supplier, as purchase receives them (spec 019): the
/// batch found or made with its days, then one move out of the supplier's
/// place onto the shelf, converted to the product's own unit, carrying what
/// was paid without VAT — which is what moves the average cost (docs/
/// invariants.md 220, 221, 242, 337) — and the rate it was turned into the
/// workspace's currency at, when it was.
pub async fn receive(
    handle: &Handle,
    by: &str,
    receiving: crate::model::Receiving,
    on_day: &str,
) -> Result<()> {
    let rate = receiving.rate.clone();
    let variant = shelved_variant(handle, &receiving).await?;
    let moving = receipt_moving(handle, receiving, on_day).await?;
    let sku = moving.sku.clone();
    crate::actions::move_stock_booked(
        handle,
        by,
        "receipt",
        moving,
        on_day,
        rate,
        (
            xlarge_platform::books::kind::DELIVERY_COST,
            xlarge_platform::books::kind::RETURN_COST,
        ),
        variant,
    )
    .await?;
    event::announce(handle, "stock.received", serde_json::json!({ "sku": sku })).await;
    Ok(())
}

/// A receipt's move checked and named as [`receive`] makes it, not yet
/// written: its statement and what it binds, for the caller to run in the one
/// transaction that also writes the document the goods arrive on. Purchase
/// writes its receipt there, so goods never reach the shelf without one, and
/// a second receipt at the same moment that would pass the order's line takes
/// no goods either.
pub struct ReceiptMove {
    /// The statements that write the move, every value a parameter of `binds`.
    pub statement: String,
    /// The parameters of `statement`, `$moves` among them.
    pub binds: Vec<(&'static str, serde_json::Value)>,
    /// The variant the goods are shelved on, as the move stores it: none is
    /// the product's own default (spec 187). The receipt keeps it, so its
    /// return leaves from the same shelf.
    pub variant: Option<String>,
    sku: String,
}

impl ReceiptMove {
    /// Tell who listens that goods arrived, once the transaction committed.
    pub async fn announce(&self, handle: &Handle) {
        event::announce(
            handle,
            "stock.received",
            serde_json::json!({ "sku": self.sku }),
        )
        .await;
    }
}

/// The move of [`ReceiptMove`]. The batch is found or made before, as
/// [`receive`] does: a batch with no goods yet is a batch the next receipt
/// finds, so a transaction that then fails leaves nothing wrong behind.
pub async fn receipt_move(
    handle: &Handle,
    by: &str,
    receiving: crate::model::Receiving,
    on_day: &str,
) -> Result<ReceiptMove> {
    let rate = receiving.rate.clone();
    let variant = shelved_variant(handle, &receiving).await?;
    let moving = receipt_moving(handle, receiving, on_day).await?;
    let sku = moving.sku.clone();
    let mut row = crate::actions::prepared(handle, "receipt", moving).await?;
    row["variant_id"] = serde_json::json!(variant);
    if let Some(rate) = rate {
        row["rate_currency"] = rate.currency.into();
        row["rate"] = rate.rate.to_string().into();
        row["rate_day"] = rate.day.into();
    }
    let mut binds = crate::actions::move_binds(handle, by, on_day)?;
    binds.push(("moves", serde_json::Value::Array(vec![row])));
    Ok(ReceiptMove {
        statement: crate::actions::moves_statement(),
        binds,
        variant,
        sku,
    })
}

/// The variant a receipt shelves, as [`crate::actions::receipt_variant`]
/// names it: the default is stored as no variant, never as its own id. A
/// receipt that names none is the product's own shelf.
async fn shelved_variant(
    handle: &Handle,
    receiving: &crate::model::Receiving,
) -> Result<Option<String>> {
    let Some(asked) = receiving
        .variant
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(None);
    };
    let product = crate::actions::product_named(handle, &receiving.sku).await?;
    crate::actions::receipt_variant(handle, &product.id, Some(asked)).await
}

/// The batch found or made, and the supplier's place the goods come from.
async fn receipt_moving(
    handle: &Handle,
    receiving: crate::model::Receiving,
    on_day: &str,
) -> Result<crate::model::Moving> {
    let lot = match receiving
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty())
    {
        Some(code) => Some(
            crate::actions::find_or_create_lot_on(
                handle,
                crate::model::NewLot {
                    sku: receiving.sku.clone(),
                    code: code.to_string(),
                    produced_on: receiving.produced_on.clone(),
                    expires_on: receiving.expires_on.clone(),
                },
                Some(on_day),
            )
            .await?
            .code,
        ),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'supplier' AND archived = false ORDER BY code LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let from: Vec<String> = response.take(0).map_err(AppError::from)?;
    let from = from
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("stock.no_supplier_place"))?;
    Ok(crate::model::Moving {
        sku: receiving.sku,
        lot,
        from,
        to: receiving.to,
        qty: receiving.qty,
        unit: receiving.unit,
        value: Some(receiving.value),
        reference: Some(receiving.reference),
    })
}

/// Goods going back to the supplier they came from (spec 025): one move off
/// the shelf onto the supplier's place, of the batch they arrived in, carrying
/// the cost they arrived at, which takes them out of the average as their
/// receipt put them in. What is not on the shelf is refused as any move is.
pub async fn send_back(
    handle: &Handle,
    by: &str,
    sending: crate::model::SendingBack,
    on_day: &str,
) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'supplier' AND archived = false ORDER BY code LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let to: Vec<String> = response.take(0).map_err(AppError::from)?;
    let to = to
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("stock.no_supplier_place"))?;
    // The shelf the receipt put them on: a size, or the product's own.
    let variant = match sending.variant.as_deref() {
        Some(shelved) => {
            let product = crate::actions::product_named(handle, &sending.sku).await?;
            crate::actions::return_variant(handle, &product.id, Some(shelved)).await?
        }
        None => None,
    };
    crate::actions::move_stock_booked(
        handle,
        by,
        "return",
        crate::model::Moving {
            sku: sending.sku,
            lot: sending.lot,
            from: sending.from,
            to,
            qty: sending.qty,
            unit: sending.unit,
            // The value rides the leaving line, whose quantity is negative:
            // written positive it read as a receipt and the average rose by
            // the value of the goods that had just gone back.
            value: Some(-sending.value),
            reference: Some(sending.reference),
        },
        on_day,
        None,
        (
            xlarge_platform::books::kind::DELIVERY_COST,
            xlarge_platform::books::kind::RETURN_COST,
        ),
        variant,
    )
    .await
    .map(|_| ())
}

/// The first customer place, which goods sold go to and come back from.
async fn customer_place(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'customer' AND archived = false ORDER BY code LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("stock.no_customer_place"))
}

/// Goods sold over a counter (spec 088): one move off the shelf to the
/// customer place, refused as any move is when the shelf has not got them,
/// which tells the books what they cost at the average of their moment
/// (`delivery.cost`, as a move by hand does).
pub async fn sell(handle: &Handle, by: &str, selling: Selling, on_day: &str) -> Result<()> {
    let to = customer_place(handle).await?;
    crate::actions::move_stock(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: selling.sku,
            lot: selling.lot,
            from: selling.shelf,
            to,
            qty: selling.qty,
            unit: None,
            value: None,
            reference: Some(selling.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// Goods of a counter sale undone, back onto the shelf they left (spec 088):
/// the books put their cost back (`return.cost`).
pub async fn unsell(handle: &Handle, by: &str, selling: Selling, on_day: &str) -> Result<()> {
    let from = customer_place(handle).await?;
    crate::actions::move_stock(
        handle,
        by,
        "return",
        crate::model::Moving {
            sku: selling.sku,
            lot: selling.lot,
            from,
            to: selling.shelf,
            qty: selling.qty,
            unit: None,
            value: None,
            reference: Some(selling.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// Goods thrown away: off a shelf into a scrap place (spec 178). `to` is the
/// scrap place's code. The books are told what the shelf line cost, as a
/// scrap made by hand is.
pub async fn scrap(
    handle: &Handle,
    by: &str,
    selling: Selling,
    to: &str,
    on_day: &str,
) -> Result<()> {
    crate::actions::move_stock(
        handle,
        by,
        "scrap",
        crate::model::Moving {
            sku: selling.sku,
            lot: selling.lot,
            from: selling.shelf,
            to: to.to_string(),
            qty: selling.qty,
            unit: None,
            value: None,
            reference: Some(selling.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// What the books are told when goods go out to a customer and come back
/// (spec 090): two of `books::kind::ALL`.
#[derive(Debug, Clone, Copy)]
pub struct BooksKinds {
    pub out: &'static str,
    pub back: &'static str,
}

/// Goods used on a service job (spec 090): one move off the job's shelf to
/// the customer place, refused as any move is when the shelf has not got
/// them, which tells the books their cost by the kind named.
pub async fn issue(
    handle: &Handle,
    by: &str,
    selling: Selling,
    on_day: &str,
    kinds: BooksKinds,
) -> Result<()> {
    let to = customer_place(handle).await?;
    crate::actions::move_stock_booked(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: selling.sku,
            lot: selling.lot,
            from: selling.shelf,
            to,
            qty: selling.qty,
            unit: None,
            value: None,
            reference: Some(selling.reference),
        },
        on_day,
        None,
        (kinds.out, kinds.back),
        None,
    )
    .await
    .map(|_| ())
}

/// Goods of a service job put back on the shelf they left (spec 090): the
/// books put their cost back by the kind named.
pub async fn put_back(
    handle: &Handle,
    by: &str,
    selling: Selling,
    on_day: &str,
    kinds: BooksKinds,
) -> Result<()> {
    let from = customer_place(handle).await?;
    crate::actions::move_stock_booked(
        handle,
        by,
        "return",
        crate::model::Moving {
            sku: selling.sku,
            lot: selling.lot,
            from,
            to: selling.shelf,
            qty: selling.qty,
            unit: None,
            value: None,
            reference: Some(selling.reference),
        },
        on_day,
        None,
        (kinds.out, kinds.back),
        None,
    )
    .await
    .map(|_| ())
}

/// The shelf a job draws from when nobody names one (spec 090).
///
/// That is STOCK when the workspace has it: the place it was sown with. A
/// route's dock sorts earlier by code, and it is not this shelf.
pub async fn first_shelf(handle: &Handle) -> Result<Option<String>> {
    // The company this request is working in. An open handle with no current
    // company keeps the old answer: STOCK, then the first internal code.
    shelf_named(handle, handle.company_scope().current.as_deref()).await
}

/// The first internal shelf of one named company, for work that keeps its source company.
pub async fn first_shelf_in_company(handle: &Handle, company: &str) -> Result<Option<String>> {
    shelf_named(handle, Some(company)).await
}

/// STOCK when it belongs to `company`, otherwise that company's own stock
/// shelf (`SOUTH-STOCK`), otherwise its first internal place.
async fn shelf_named(handle: &Handle, company: Option<&str>) -> Result<Option<String>> {
    // `$open` is the old answer: no current company, so STOCK, then the first
    // internal code. A named company never interpolates its id into the text.
    let open = company.is_none();
    let company = company.unwrap_or("").to_string();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code = 'STOCK' AND kind = 'internal' AND archived = false
               AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
             LIMIT 1",
        )
        .bind(("open", open))
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?;
    let stock: Vec<String> = response.take(0).map_err(AppError::from)?;
    if let Some(code) = stock.into_iter().next() {
        return Ok(Some(code));
    }
    if !open {
        let mut named = handle
            .conn()
            .query(
                "SELECT VALUE code FROM stock_location
                 WHERE kind = 'internal' AND archived = false
                   AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
                   AND string::ends_with(code, '-STOCK')
                 ORDER BY code LIMIT 1",
            )
            .bind(("open", open))
            .bind(("company", company.clone()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = named.take(0).map_err(AppError::from)?;
        if let Some(code) = found.into_iter().next() {
            return Ok(Some(code));
        }
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'internal' AND archived = false
               AND ($open = true OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
             ORDER BY code LIMIT 1",
        )
        .bind(("open", open))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// An internal place by its code, as it is kept, where it is one and in use:
/// a till sells from a shelf (spec 088).
pub async fn shelf(handle: &Handle, code: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code_key = fn::fold_key($code) AND kind = 'internal' AND archived = false
             LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// An internal place by code, only when its warehouse belongs to the named company.
pub async fn shelf_in_company(
    handle: &Handle,
    code: &str,
    company: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE code_key = fn::fold_key($code) AND kind = 'internal' AND archived = false
               AND record::id(warehouse.company ?? type::record('company', 'the')) = $company
             LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The first production place, which components are used up into and
/// finished goods come out of (spec 092).
async fn production_place(handle: &Handle, company: Option<&str>) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE code FROM stock_location
             WHERE kind = 'production' AND archived = false
               AND ($company = NONE OR record::id(warehouse.company ?? type::record('company', 'the')) = $company)
             ORDER BY code LIMIT 1",
        )
        .bind(("company", company.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("stock.no_production_place"))
}

/// What the shelf line of a move just made cost, at the moving average of
/// its moment, as a positive amount.
async fn cost_of_the_shelf_line(
    handle: &Handle,
    moves: &[crate::model::Move],
    shelf: &str,
) -> Result<Decimal> {
    let line = moves
        .iter()
        .find(|line| line.location == shelf)
        .ok_or_else(|| AppError::internal("stock.no_shelf_line"))?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN math::abs((SELECT VALUE value FROM stock_move_cost
                 WHERE move = type::record('stock_move', $id){READ_AND})[0] ?? 0dec)",
        ))
        .bind(("id", line.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let cost: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(cost.unwrap_or_default())
}

/// Components used on a manufacturing order (spec 092): one move off the
/// shelf into production, refused as any move is when the shelf has not got
/// them, answering what they cost at the moving average of that moment. No
/// entry is due: the goods made from them come back onto a shelf carrying
/// that cost.
pub async fn consume(handle: &Handle, by: &str, using: Selling, on_day: &str) -> Result<Decimal> {
    consume_with(handle, by, using, on_day, None).await
}

/// Components used by work that must keep one named company's shelves.
pub async fn consume_in_company(
    handle: &Handle,
    by: &str,
    using: Selling,
    on_day: &str,
    company: &str,
) -> Result<Decimal> {
    consume_with(handle, by, using, on_day, Some(company)).await
}

async fn consume_with(
    handle: &Handle,
    by: &str,
    using: Selling,
    on_day: &str,
    company: Option<&str>,
) -> Result<Decimal> {
    let to = production_place(handle, company).await?;
    let shelf = using.shelf.clone();
    let moves = crate::actions::move_stock(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: using.sku,
            lot: using.lot,
            from: using.shelf,
            to,
            qty: using.qty,
            unit: None,
            value: None,
            reference: Some(using.reference),
        },
        on_day,
    )
    .await?;
    cost_of_the_shelf_line(handle, &moves, &shelf).await
}

/// Components of an order that could not be completed put back on their
/// shelf at what they left it at (spec 092), which undoes them in the
/// average.
pub async fn put_back_from_production(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
) -> Result<()> {
    put_back_from_production_in(handle, by, using, cost, on_day, None).await
}

pub async fn put_back_from_production_in_company(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
    company: &str,
) -> Result<()> {
    put_back_from_production_in(handle, by, using, cost, on_day, Some(company)).await
}

async fn put_back_from_production_in(
    handle: &Handle,
    by: &str,
    using: Selling,
    cost: Decimal,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let from = production_place(handle, company).await?;
    crate::actions::move_stock(
        handle,
        by,
        "return",
        crate::model::Moving {
            sku: using.sku,
            lot: using.lot,
            from,
            to: using.shelf,
            qty: using.qty,
            unit: None,
            value: Some(cost),
            reference: Some(using.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// Goods made (spec 092): out of production onto a shelf, in a batch of
/// their own where the product is kept by batch, carrying what they cost,
/// which moves the product's average.
#[derive(Debug, Clone)]
pub struct Producing {
    pub sku: String,
    /// A batch's code, made with its days where it is new.
    pub lot: Option<String>,
    pub produced_on: Option<String>,
    pub expires_on: Option<String>,
    pub shelf: String,
    pub qty: Decimal,
    pub value: Decimal,
    pub reference: String,
}

pub async fn produce(handle: &Handle, by: &str, made: Producing, on_day: &str) -> Result<()> {
    produce_in(handle, by, made, on_day, None).await
}

pub async fn produce_in_company(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: &str,
) -> Result<()> {
    produce_in(handle, by, made, on_day, Some(company)).await
}

async fn produce_in(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let lot = match made
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty())
    {
        Some(code) => Some(
            crate::actions::find_or_create_lot_on(
                handle,
                crate::model::NewLot {
                    sku: made.sku.clone(),
                    code: code.to_string(),
                    produced_on: made.produced_on.clone(),
                    expires_on: made.expires_on.clone(),
                },
                Some(on_day),
            )
            .await?
            .code,
        ),
        None => None,
    };
    let from = production_place(handle, company).await?;
    let reference = made.reference.clone();
    let moves = crate::actions::move_stock(
        handle,
        by,
        "receipt",
        crate::model::Moving {
            sku: made.sku,
            lot: lot.clone(),
            from,
            to: made.shelf.clone(),
            qty: made.qty,
            unit: None,
            value: Some(made.value),
            reference: Some(made.reference),
        },
        on_day,
    )
    .await?;
    // A batch made here says so in its own history, by the order's number
    // (spec 093; docs/invariants.md 276).
    if let Some(batch) = moves
        .iter()
        .find(|line| line.location == made.shelf)
        .and_then(|line| line.lot.clone())
    {
        crate::actions::record_lot_event(
            handle,
            by,
            crate::model::NewLotEvent {
                lot: batch,
                what: "produced".into(),
                note: Some(reference),
            },
        )
        .await?;
    }
    Ok(())
}

/// Finished goods put back into production at the value they were made at,
/// which undoes `produce` in the average: the shelf line carries the
/// quantity and the value, both negative (ADR 0019).
pub async fn put_back_what_was_made(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
) -> Result<()> {
    put_back_what_was_made_in(handle, by, made, on_day, None).await
}

pub async fn put_back_what_was_made_in_company(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: &str,
) -> Result<()> {
    put_back_what_was_made_in(handle, by, made, on_day, Some(company)).await
}

async fn put_back_what_was_made_in(
    handle: &Handle,
    by: &str,
    made: Producing,
    on_day: &str,
    company: Option<&str>,
) -> Result<()> {
    let to = production_place(handle, company).await?;
    crate::actions::move_stock(
        handle,
        by,
        "issue",
        crate::model::Moving {
            sku: made.sku,
            lot: made.lot,
            from: made.shelf,
            to,
            qty: made.qty,
            unit: None,
            value: Some(-made.value),
            reference: Some(made.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// How much of a product is in one place, of one batch where a batch is named,
/// and of the unbatched balance where it is not.
pub async fn qty_of(handle: &Handle, sku: &str, place: &str, lot: Option<&str>) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product.sku = $sku AND location.code = $place AND owner = NONE
                    AND (
                        (($lot ?? NONE) = NONE AND lot = NONE)
                        OR (($lot ?? NONE) != NONE AND lot.code = $lot)
                    )
                GROUP ALL
            )[0].q ?? 0dec);",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .bind(("lot", lot.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// How much of a product is in the production place, of one batch where named.
pub async fn held_in_production(handle: &Handle, sku: &str, lot: Option<&str>) -> Result<Decimal> {
    let place = production_place(handle, None).await?;
    qty_of(handle, sku, &place, lot).await
}

pub async fn held_in_production_in_company(
    handle: &Handle,
    sku: &str,
    lot: Option<&str>,
    company: &str,
) -> Result<Decimal> {
    let place = production_place(handle, Some(company)).await?;
    qty_of(handle, sku, &place, lot).await
}

/// A quantity between a shelf and production, carrying no value of its own.
///
/// The shelf line is costed by the average already on the product, which
/// invents none. Production is not a customer and not a scrap place, so no
/// journal is posted. This is not a reversal of a manufactured cost: the
/// caller cannot hand a value.
pub async fn across_production(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
) -> Result<()> {
    across_production_in(handle, by, moving, on_day, into_production, None).await
}

pub async fn across_production_in_company(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
    company: &str,
) -> Result<()> {
    across_production_in(handle, by, moving, on_day, into_production, Some(company)).await
}

async fn across_production_in(
    handle: &Handle,
    by: &str,
    moving: Selling,
    on_day: &str,
    into_production: bool,
    company: Option<&str>,
) -> Result<()> {
    let production = production_place(handle, company).await?;
    let (from, to, reason) = if into_production {
        (moving.shelf, production, "issue")
    } else {
        (production, moving.shelf, "return")
    };
    crate::actions::move_stock(
        handle,
        by,
        reason,
        crate::model::Moving {
            sku: moving.sku,
            lot: moving.lot,
            from,
            to,
            qty: moving.qty,
            unit: None,
            value: None,
            reference: Some(moving.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// A product's batches on one shelf, the earliest to expire first (spec 092):
/// what a person picks from.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchOnShelf {
    pub code: String,
    pub expires_on: Option<String>,
    pub qty: Decimal,
}

/// The day a batch comes off the pick lists: its expiry day less the product
/// removal days. None when the batch has no expiry day or the product names
/// no removal days: only a day can be counted back from.
pub fn removal_day(expires_on: Option<&str>, removal_days: Option<i64>) -> Option<String> {
    let expires_on = expires_on?;
    let removal_days = removal_days?;
    let expires = chrono::NaiveDate::parse_from_str(expires_on, "%Y-%m-%d").ok()?;
    Some(
        (expires - chrono::Duration::days(removal_days))
            .format("%Y-%m-%d")
            .to_string(),
    )
}

/// A batch on a shelf as the query reads it, with the removal days of its
/// product that decide when it leaves the pick lists.
#[derive(serde::Deserialize, SurrealValue)]
struct OnShelf {
    code: String,
    expires_on: Option<String>,
    qty: Decimal,
    removal_days: Option<i64>,
}

pub async fn batches_on(
    handle: &Handle,
    sku: &str,
    shelf: &str,
    today: &str,
) -> Result<Vec<BatchOnShelf>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT lot.code AS code, lot.expires_on AS expires_on, qty,
                    { LET $p = $this.product;
                      (SELECT VALUE removal_days FROM stock_item WHERE product = $p LIMIT 1)[0] }
                        AS removal_days
             FROM stock_on_hand
             WHERE product.sku = $sku AND location.code = $shelf AND lot != NONE AND qty > 0dec
               AND owner = NONE",
        )
        .bind(("sku", sku.to_string()))
        .bind(("shelf", shelf.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<OnShelf> = response.take(0).map_err(AppError::from)?;
    rows.retain(|batch| {
        removal_day(batch.expires_on.as_deref(), batch.removal_days)
            .is_none_or(|day| today < day.as_str())
    });
    let mut batches: Vec<BatchOnShelf> = rows
        .into_iter()
        .map(|batch| BatchOnShelf {
            code: batch.code,
            expires_on: batch.expires_on,
            qty: batch.qty,
        })
        .collect();
    // The earliest to expire first, one with no day last.
    batches.sort_by(|a, b| match (&a.expires_on, &b.expires_on) {
        (Some(x), Some(y)) => x.cmp(y).then_with(|| a.code.cmp(&b.code)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.code.cmp(&b.code),
    });
    Ok(batches)
}

/// A batch as another module names it: its product's code and its own
/// (spec 093).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LotRef {
    pub sku: String,
    pub code: String,
}

/// A batch by its id, where it is one.
pub async fn lot_named(handle: &Handle, id: &str) -> Result<Option<LotRef>> {
    let mut response = handle
        .conn()
        .query("SELECT product.sku AS sku, code FROM type::record('stock_lot', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LotRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// The batches used into production under one reference, a manufacturing
/// order's number: what a batch made by it was made from (spec 093).
pub async fn used_under(handle: &Handle, reference: &str) -> Result<Vec<LotRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT product.sku AS sku, lot.code AS code FROM stock_move
             WHERE reference = $reference AND location.kind = 'production' AND qty > 0dec
                 AND lot != NONE {READ_AND}
             ORDER BY sku, code",
        ))
        .bind(("reference", reference.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut found: Vec<LotRef> = response.take(0).map_err(AppError::from)?;
    found.dedup();
    Ok(found)
}

/// The references a batch was used into production under: the orders it
/// went into (spec 093).
pub async fn used_into(handle: &Handle, lot: &LotRef) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE reference FROM stock_move
             WHERE product.sku = $sku AND lot.code = $code
                 AND location.kind = 'production' AND qty > 0dec AND reference != NONE {READ_AND}
             ORDER BY reference",
        ))
        .bind(("sku", lot.sku.clone()))
        .bind(("code", lot.code.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found.dedup();
    Ok(found)
}

/// The latest day a batch or serial of a product was delivered to a
/// customer, by delivery note (spec 094): where a repair's warranty runs
/// from.
pub async fn delivered_on(
    handle: &Handle,
    sku: &str,
    lot: &str,
    partner: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE delivery.shipped_on FROM stock_delivery_line
             WHERE product.sku = $sku AND lot.code = $lot
                 AND record::id(delivery.sales_order.partner) = $partner
             ORDER BY delivery.shipped_on DESC LIMIT 1",
        )
        .bind(("sku", sku.to_string()))
        .bind(("lot", lot.to_string()))
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// What one of a product is worth on the shelves now, at the moving
/// average (spec 079), for an expected cost (spec 094).
pub async fn moving_average(handle: &Handle, sku: &str) -> Result<Option<Decimal>> {
    Ok(crate::actions::cost(handle, sku).await?.moving)
}

/// The products a batch or serial code is a batch of (spec 094): a repair
/// names a unit of one product only.
pub async fn products_of_lot(handle: &Handle, code: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE product.sku FROM stock_lot WHERE code_key = fn::fold_key($code)")
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One ledger line of a lot or a serial, and the document and customer it
/// belongs to (spec 178). A serial is a lot code: both live on `stock_lot`.
///
/// `direction` is `in` when the quantity entered the place and `out` when it
/// left. A move is two lines, so the report shows both the place it left and
/// the place it entered. The document is the move's reference. The customer
/// and the order are filled when that reference is a delivery note.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TraceLine {
    pub sku: String,
    pub code: String,
    pub direction: String,
    pub qty: Decimal,
    pub reason: String,
    pub location: String,
    pub kind: String,
    pub document: Option<String>,
    pub moved_on: Option<String>,
    pub customer: Option<String>,
    pub order: Option<String>,
}

/// The code a trace is asked for. A lot code or a serial, in any case.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TraceAsked {
    pub code: String,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct TraceRow {
    sku: String,
    code: String,
    qty: Decimal,
    reason: String,
    location: String,
    kind: String,
    document: Option<String>,
    moved_on: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct DeliveryName {
    code: String,
    partner_name: String,
    order: String,
}

/// Every move of a lot or serial, with its document and, where the document
/// is a delivery, the customer (spec 178).
pub async fn trace(handle: &Handle, code: &str) -> Result<Vec<TraceLine>> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AppError::new("stock.nothing_scanned").on_field("code"));
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT product.sku AS sku, lot.code AS code, qty, reason,
                    location.code AS location, location.kind AS kind,
                    reference AS document, moved_on
             FROM stock_move
             WHERE lot != NONE AND lot.code_key = fn::fold_key($code){READ_AND}
             ORDER BY at, location.code",
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TraceRow> = response.take(0).map_err(AppError::from)?;
    let documents: Vec<String> = rows.iter().filter_map(|row| row.document.clone()).collect();
    let mut customers = std::collections::BTreeMap::new();
    if !documents.is_empty() {
        let mut response = handle
            .conn()
            .query(
                "SELECT code, partner_name, record::id(sales_order) AS order
                 FROM stock_delivery
                 WHERE code IN $codes",
            )
            .bind(("codes", documents))
            .await
            .map_err(AppError::from)?;
        let found: Vec<DeliveryName> = response.take(0).map_err(AppError::from)?;
        for name in found {
            customers.insert(name.code, (name.partner_name, name.order));
        }
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let named = row.document.as_ref().and_then(|code| customers.get(code));
            TraceLine {
                direction: if row.qty > Decimal::ZERO {
                    "in".into()
                } else {
                    "out".into()
                },
                sku: row.sku,
                code: row.code,
                qty: row.qty,
                reason: row.reason,
                location: row.location,
                kind: row.kind,
                document: row.document,
                moved_on: row.moved_on,
                customer: named.map(|(customer, _)| customer.clone()),
                order: named.map(|(_, order)| order.clone()),
            }
        })
        .collect())
}

/// A product's level as planning reads it (spec 117): on hand on the
/// internal places, a subcontractor's included, and its reorder point.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlanLevel {
    /// The product, by id.
    pub product: String,
    pub sku: String,
    pub name: String,
    pub on_hand: Decimal,
    pub reorder_point: Option<Decimal>,
}

/// What is on the internal shelves for one product, in its own unit (gap B19).
/// A product with no row is nought: it is not in stock.
pub async fn on_hand(handle: &Handle, product: &str) -> Result<Decimal> {
    Ok(crate::levels::levels(handle, Some(product))
        .await?
        .into_iter()
        .next()
        .map_or(Decimal::ZERO, |level| level.on_hand))
}

/// On hand of one variant, on internal places the company owns (spec 187).
///
/// The default variant also counts rows that name no variant: those were
/// written before variants existed and they are the product itself. A named
/// variant counts only its own rows. Nought when nothing is there.
pub async fn on_hand_of(
    handle: &Handle,
    product: &str,
    variant: &str,
    is_default: bool,
) -> Result<Decimal> {
    let product = product.trim().trim_start_matches("product:");
    let variant = variant.trim().trim_start_matches("product_variant:");
    if product.is_empty() || variant.is_empty() {
        return Ok(Decimal::ZERO);
    }
    if is_default {
        on_hand_default(handle, product, variant).await
    } else {
        on_hand_named(handle, product, variant).await
    }
}

async fn on_hand_default(handle: &Handle, product: &str, variant: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product = type::record('product', $product)
                  AND owner = NONE
                  AND location.kind = 'internal'
                  AND (
                      variant = NONE
                      OR variant = type::record('product_variant', $variant)
                  ){SHELF_AND}
                GROUP ALL
            )[0].q ?? 0dec);",
        ))
        .bind(("product", product.to_string()))
        .bind(("variant", variant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

async fn on_hand_named(handle: &Handle, product: &str, variant: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product = type::record('product', $product)
                  AND owner = NONE
                  AND location.kind = 'internal'
                  AND variant = type::record('product_variant', $variant){SHELF_AND}
                GROUP ALL
            )[0].q ?? 0dec);",
        ))
        .bind(("product", product.to_string()))
        .bind(("variant", variant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// Every product with a reorder point, or one product's.
pub async fn plan_levels(handle: &Handle, product: Option<&str>) -> Result<Vec<PlanLevel>> {
    Ok(crate::levels::levels(handle, product)
        .await?
        .into_iter()
        .filter(|level| product.is_some() || level.reorder_point.is_some())
        .map(|level| PlanLevel {
            product: level.id,
            sku: level.sku,
            name: level.name,
            on_hand: level.on_hand,
            reorder_point: level.reorder_point,
        })
        .collect())
}

/// The internal place a subcontractor holds (spec 117), made the first time
/// it is asked for: its code.
pub async fn subcontractor_place(handle: &Handle, partner: &str, name: &str) -> Result<String> {
    crate::actions::held_place(handle, partner, name).await
}

/// Goods moved from one internal place to another (spec 117: components
/// sent to a subcontractor), refused as any move is when the shelf has not
/// got them; nothing is due to the books, the goods being ours still.
pub async fn send_to(
    handle: &Handle,
    by: &str,
    moving: Selling,
    to: &str,
    on_day: &str,
) -> Result<()> {
    crate::actions::move_stock(
        handle,
        by,
        "transfer",
        crate::model::Moving {
            sku: moving.sku,
            lot: moving.lot,
            from: moving.shelf,
            to: to.to_string(),
            qty: moving.qty,
            unit: None,
            value: None,
            reference: Some(moving.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// How many products are at or below their reorder point (spec 126: the
/// crisis centre).
pub async fn below_reorder_point(handle: &Handle) -> Result<i64> {
    let low = crate::levels::levels(handle, None)
        .await?
        .into_iter()
        .filter(|level| level.low)
        .count();
    Ok(i64::try_from(low).unwrap_or(i64::MAX))
}

/// Planning's proposal, topped up to a product's maximum when a min/max rule
/// says the shelves and what is on order are below the minimum (gap list C).
/// No rule leaves the proposal as it was.
/// How this product is supplied: `stock`, `purchase` or `manufacture`.
/// Nothing set is stock.
pub async fn supply_of(handle: &Handle, product: &str) -> Result<String> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Row {
        supply: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT supply FROM stock_item
             WHERE product = type::record('product', $id) LIMIT 1",
        )
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .and_then(|row| row.supply)
        .filter(|word| word == "purchase" || word == "manufacture")
        .unwrap_or_else(|| "stock".to_string()))
}

pub use crate::kits::KitPart;

/// Replace a product's kit components. Manufacturing calls this for a phantom bill.
pub async fn set_kit(handle: &Handle, product: &str, parts: &[KitPart]) -> Result<()> {
    crate::kits::set_kit(handle, product, parts).await
}

/// The components one kit ships, a kit of kits already flattened.
pub async fn kit_components(handle: &Handle, product: &str) -> Result<Vec<crate::kits::KitPart>> {
    crate::kits::components(handle, product).await
}

pub async fn top_up_proposal(
    handle: &Handle,
    product: &str,
    planning: Decimal,
    on_hand: Decimal,
    on_order: Decimal,
) -> Result<Decimal> {
    crate::reorder::top_up_proposal(handle, product, planning, on_hand, on_order).await
}

pub use crate::delivery::Shipment;

/// Whether an order's goods have left, and the tracking codes on its notes.
/// A missing order is `none` and no codes. The portal shows this and nothing
/// of the warehouse (spec 178, B14).
pub async fn shipment_of(handle: &Handle, order: &str) -> Result<Shipment> {
    crate::delivery::shipment_of(handle, order).await
}
