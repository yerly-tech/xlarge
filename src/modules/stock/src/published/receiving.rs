use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;

use crate::model::{LotStatus, Selling};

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
    /// The customer of the order it was shipped for, while that order is there.
    pub partner: Option<String>,
    /// The carrier chosen for it, by name.
    pub carrier: Option<String>,
    /// When the note was written, for the hour of the despatch.
    pub written_at: Option<chrono::DateTime<chrono::Utc>>,
    pub lines: Vec<DespatchLine>,
}

/// One delivery note, for the module that writes the UBL-TR despatch file.
pub async fn despatch_source(handle: &Handle, id: &str) -> Result<DespatchSource> {
    let note = crate::delivery::delivery(handle, id).await?;
    #[derive(serde::Deserialize, surrealdb::types::SurrealValue)]
    struct Of {
        sales_order: String,
        carrier: Option<String>,
        at: Option<chrono::DateTime<chrono::Utc>>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(sales_order) AS sales_order, carrier.name AS carrier, at
             FROM type::record('stock_delivery', $id)",
        )
        .bind(("id", note.id.clone()))
        .await
        .map_err(AppError::from)?;
    let of: Option<Of> = response.take(0).map_err(AppError::from)?;
    let partner = match &of {
        Some(of) => xlarge_module_sales::published::order_to_deliver(handle, &of.sales_order)
            .await?
            .map(|order| order.partner),
        None => None,
    };
    Ok(DespatchSource {
        id: note.id,
        code: note.code,
        shipped_on: note.shipped_on,
        partner_name: note.partner_name,
        partner,
        carrier: of.as_ref().and_then(|of| of.carrier.clone()),
        written_at: of.and_then(|of| of.at),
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

/// The move of [`ReceiptMove`], onto a shelf of `company`, the company of the
/// document the goods arrive on: another's is refused as the move is written
/// (`stock.shelf_of_another_company`). The batch is found or made before, as
/// [`receive`] does: a batch with no goods yet is a batch the next receipt
/// finds, so a transaction that then fails leaves nothing wrong behind.
pub async fn receipt_move(
    handle: &Handle,
    by: &str,
    receiving: crate::model::Receiving,
    on_day: &str,
    company: &str,
) -> Result<ReceiptMove> {
    let handle = &handle.working_in(company)?;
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
    binds.push(("only_company", company.into()));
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
    let from = crate::actions::first_outside(handle, "supplier")
        .await?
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

/// The move of goods going back to a supplier, not yet written
/// ([`return_move`]).
pub struct ReturnMove {
    /// The statements that write the move, every value a parameter of `binds`
    /// but `$return_code`, the return's number, which the caller's transaction
    /// sets before them.
    pub statement: String,
    /// The parameters of `statement`, `$moves` among them.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

/// Goods going back to the supplier they came from (spec 025): one move off
/// the shelf onto the supplier's place, of the batch they arrived in, carrying
/// what the return invoice takes off the stock account, so that the list and
/// the account fall by one amount. What is not on the shelf is refused as any
/// move is.
///
/// Checked and named here and handed back unwritten, as [`receipt_move`] does:
/// the caller runs it in the one transaction that also writes the return and
/// its invoice, so a return refused there sends no goods back. The return's
/// number is taken in that transaction too, so the statement reads it from
/// `$return_code`, which the caller sets above it.
///
/// The goods leave in the company whose shelf they lie on, whichever one of
/// theirs the person has open, as they arrived. Somebody of one company alone
/// has no other to leave in, so nothing is asked of the database for them.
pub async fn return_move(
    handle: &Handle,
    by: &str,
    sending: crate::model::SendingBack,
    on_day: &str,
) -> Result<ReturnMove> {
    let leaving = if handle.company_scope().companies.len() > 1 {
        super::company_of_shelf(handle, &sending.from).await?
    } else {
        None
    };
    let handle = &match leaving {
        Some(company) => handle.working_in(&company)?,
        None => handle.clone(),
    };
    let to = crate::actions::first_outside(handle, "supplier")
        .await?
        .ok_or_else(|| AppError::new("stock.no_supplier_place"))?;
    // The shelf the receipt put them on: a size, or the product's own.
    let variant = match sending.variant.as_deref() {
        Some(shelved) => {
            let product = crate::actions::product_named(handle, &sending.sku).await?;
            crate::actions::return_variant(handle, &product.id, Some(shelved)).await?
        }
        None => None,
    };
    let mut row = crate::actions::prepared(
        handle,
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
            reference: None,
        },
    )
    .await?;
    row["variant_id"] = serde_json::json!(variant);
    let mut binds = crate::actions::move_binds(handle, by, on_day)?;
    binds.push(("moves", serde_json::Value::Array(vec![row])));
    Ok(ReturnMove {
        statement: crate::actions::return_moves_statement(),
        binds,
    })
}

/// The first customer place, which goods sold go to and come back from.
pub async fn customer_place(handle: &Handle) -> Result<String> {
    crate::actions::first_outside(handle, "customer")
        .await?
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

/// The goods of one counter sale, not yet written ([`sale_moves`]).
pub struct SaleMoves {
    /// The statements that write the moves, every value a parameter of `binds`.
    pub statement: String,
    /// The parameters of `statement`, `$moves` among them.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

impl SaleMoves {
    /// Add the checked moves to the document that records them.
    pub fn append_to(
        self,
        mut write: xlarge_platform::db::Guarded<'_>,
    ) -> xlarge_platform::db::Guarded<'_> {
        for (key, value) in self.binds {
            write = write.bind(key, value);
        }
        write.and(self.statement)
    }
}

/// The goods of a counter sale, each as [`sell`] moves it, checked and named
/// here and handed back unwritten, as [`receipt_move`] does: the till runs them
/// in the one transaction that completes the sale, so all of them leave the
/// shelf with it or none does.
pub async fn sale_moves(
    handle: &Handle,
    by: &str,
    selling: Vec<Selling>,
    on_day: &str,
) -> Result<SaleMoves> {
    let to = customer_place(handle).await?;
    outward_moves(handle, by, "issue", selling, &to, on_day).await
}

/// A completed till sale, including all its lines, for the caller's transaction.
/// The caller supplies a stable sale key within the company. A rollback also
/// releases the key. Ordinary sales and service jobs still use `sale_moves`.
/// `at` is the moment the goods left: a shelf counted since is asked to be
/// counted again (`xlarge_platform::books::recounts`).
pub async fn recorded_sale(
    handle: &Handle,
    by: &str,
    key: &str,
    lines: Vec<Selling>,
    at: chrono::DateTime<chrono::Utc>,
    sold: chrono::NaiveDate,
    today: chrono::NaiveDate,
) -> Result<SaleMoves> {
    if key.trim().is_empty() || lines.is_empty() {
        return Err(AppError::new("action.bad_input"));
    }
    if sold > today {
        return Err(AppError::new("stock.bad_movement_day")
            .with("day", today.to_string())
            .on_field("movedOn"));
    }
    let mut sale = sale_moves(handle, by, lines, &sold.to_string()).await?;
    sale.binds.push(("counter_key", key.to_owned().into()));
    sale.binds.push(("counter_today", today.to_string().into()));
    sale.binds.push(("counter_sold_at", at.to_rfc3339().into()));
    sale.statement = crate::actions::counter_statement(&sale.statement);
    Ok(sale)
}

pub(super) async fn outward_moves(
    handle: &Handle,
    by: &str,
    reason: &str,
    selling: Vec<Selling>,
    to: &str,
    on_day: &str,
) -> Result<SaleMoves> {
    let moving = selling
        .into_iter()
        .map(|one| crate::model::Moving {
            sku: one.sku,
            lot: one.lot,
            from: one.shelf,
            to: to.to_string(),
            qty: one.qty,
            unit: None,
            value: None,
            reference: Some(one.reference),
        })
        .collect();
    unwritten(handle, by, reason, moving, on_day).await
}

/// The goods of a counter sale undone, each as [`unsell`] moves it, handed
/// back unwritten as [`sale_moves`] does: the till runs them in the one
/// transaction that reverses the sale. An empty-only shelf is checked before
/// the first return. A single-product shelf also counts earlier returns.
pub async fn unsell_moves(
    handle: &Handle,
    by: &str,
    selling: Vec<Selling>,
    on_day: &str,
) -> Result<SaleMoves> {
    let from = customer_place(handle).await?;
    let moving = selling
        .into_iter()
        .map(|one| crate::model::Moving {
            sku: one.sku,
            lot: one.lot,
            from: from.clone(),
            to: one.shelf,
            qty: one.qty,
            unit: None,
            value: None,
            reference: Some(one.reference),
        })
        .collect();
    unwritten(handle, by, "return", moving, on_day).await
}

/// The goods of a [`recorded_sale`] undone, under the key it was recorded by.
/// As many of them as were covered since come back at the price of the goods
/// that covered them, the rest at what the sale took for them, with its sign
/// (`actions::undone_moves_statement`). The average of today would not do: goods
/// entered since at another price have moved it. A line the key does not know
/// comes back at the average, as [`unsell_moves`] brings it.
pub async fn recorded_return(
    handle: &Handle,
    by: &str,
    key: &str,
    lines: Vec<Selling>,
    on_day: &str,
) -> Result<SaleMoves> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Left {
        line: String,
        product: String,
        qty: Decimal,
    }
    let reference = lines.first().map(|line| line.reference.trim().to_string());
    let mut back = unsell_moves(handle, by, lines, on_day).await?;
    let writer = company::write_company(handle, None)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(move) AS line, record::id(product) AS product,
                    math::abs(qty) AS qty
             FROM stock_move_cost
             WHERE reference = $reference AND reason = 'issue'
               AND move.counter_sale = type::record('stock_counter_sale', [$writer, $counter_key])
               {READ_AND}"
        ))
        .bind(("reference", reference))
        .bind(("writer", writer))
        .bind(("counter_key", key.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let mut left: Vec<Left> = response.take(0).map_err(AppError::from)?;
    let moves = back
        .binds
        .iter_mut()
        .filter(|(name, _)| *name == "moves")
        .filter_map(|(_, rows)| rows.as_array_mut())
        .flatten();
    for row in moves {
        let Some(qty) = row["qty"]
            .as_str()
            .and_then(|qty| qty.parse::<Decimal>().ok())
        else {
            continue;
        };
        // The line of that many, or one that a part of comes back.
        let of = |one: &Left| row["product_id"] == one.product.as_str();
        let found = left
            .iter()
            .position(|one| of(one) && one.qty == qty)
            .or_else(|| left.iter().position(|one| of(one) && one.qty > qty));
        if let Some(at) = found {
            left[at].qty -= qty;
            row["undoes"] = left[at].line.as_str().into();
        }
    }
    back.statement = crate::actions::undone_moves_statement();
    Ok(back)
}

/// Several moves of one reason, checked and named, not yet written.
pub(crate) async fn unwritten(
    handle: &Handle,
    by: &str,
    reason: &str,
    moving: Vec<crate::model::Moving>,
    on_day: &str,
) -> Result<SaleMoves> {
    let mut rows = Vec::with_capacity(moving.len());
    for one in moving {
        rows.push(crate::actions::prepared(handle, reason, one).await?);
    }
    let mut binds = crate::actions::move_binds(handle, by, on_day)?;
    binds.push(("moves", serde_json::Value::Array(rows)));
    Ok(SaleMoves {
        statement: crate::actions::moves_statement(),
        binds,
    })
}

/// How much of each product, by its id, came back onto a shelf under a
/// reference: what a counter sale's reversal has taken back so far.
pub async fn come_back(
    handle: &Handle,
    reference: &str,
    products: Vec<String>,
) -> Result<std::collections::HashMap<String, Decimal>> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Back {
        product: String,
        qty: Decimal,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $sold = $products.map(|$id| type::record('product', $id));
             SELECT record::id(product) AS product, qty FROM stock_move
             WHERE product IN $sold
               AND reference = $reference AND reason = 'return' AND qty > 0dec
               AND location.kind = 'internal'{READ_AND}"
        ))
        .bind(("products", products))
        .bind(("reference", reference.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let rows: Vec<Back> = response.take(1).map_err(AppError::from)?;
    let mut back = std::collections::HashMap::new();
    for row in rows {
        *back.entry(row.product).or_insert(Decimal::ZERO) += row.qty;
    }
    Ok(back)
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

/// A part taken off a shelf for scrap, to be written with its document.
pub async fn scrap_move(
    handle: &Handle,
    by: &str,
    part: Selling,
    to: &str,
    on_day: &str,
) -> Result<SaleMoves> {
    outward_moves(handle, by, "scrap", vec![part], to, on_day).await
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

/// Take the optional field before decoding the action's remaining fields.
/// Other documents keep their own clocks.
pub async fn movement_day(
    ctx: &xlarge_platform::context::Ctx,
    input: &mut serde_json::Value,
) -> Result<(String, Option<bool>)> {
    let checked = input
        .as_object_mut()
        .and_then(|map| map.remove("countChecked"))
        .is_some_and(|v| v == true);
    let today = ctx.today().date;
    let raw = input.as_object_mut().and_then(|map| map.remove("movedOn"));
    let day = match raw {
        None | Some(serde_json::Value::Null) => Some(today),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => Some(today),
        Some(serde_json::Value::String(s)) => s
            .parse::<chrono::NaiveDate>()
            .ok()
            .filter(|d| d.to_string() == s && s.len() == 10),
        _ => None,
    };
    if day == Some(today) {
        return Ok((today.to_string(), None));
    }
    let handle = ctx.handle();
    let mut offered = today;
    if let Some(date) = day.filter(|date| *date < today) {
        let asked = "RETURN fn::books_closed_between($day, $today);";
        if !books_closed(handle, asked, date, today).await? {
            return Ok((date.to_string(), Some(checked)));
        }
        offered = first_open_day(handle, today).await?;
    }
    Err(AppError::new("stock.bad_movement_day")
        .with("day", offered.to_string())
        .on_field("movedOn"))
}

async fn books_closed(
    handle: &Handle,
    asked: &str,
    day: chrono::NaiveDate,
    today: chrono::NaiveDate,
) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(asked)
        .bind(("day", day.to_string()))
        .bind(("today", today.to_string()))
        .await
        .map_err(AppError::from)?;
    let closed: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(closed == Some(true))
}

/// The first day after the last closed month. Every day from it on is taken,
/// and no day before it is: the balance it left is carried through the closed
/// month. Today where its own month is closed, since today's goods move.
/// Asked only where a month up to today is closed, which is where it stops.
async fn first_open_day(handle: &Handle, today: chrono::NaiveDate) -> Result<chrono::NaiveDate> {
    use chrono::Datelike;
    let lost = || AppError::new("stock.move_without_a_day");
    let mut open = today;
    let mut month = today.with_day(1).ok_or_else(lost)?;
    while !books_closed(handle, "RETURN fn::books_closed($day);", month, today).await? {
        open = month;
        month = month
            .checked_sub_months(chrono::Months::new(1))
            .ok_or_else(lost)?;
    }
    Ok(open)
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
