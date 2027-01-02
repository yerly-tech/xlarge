//! Returns to a supplier (spec 025): goods received on an order sent back.
//!
//! A return, TIA-2026-0001, takes some or all of one receipt — never more than
//! it brought less what went back before — with a reason and the supplier's
//! own invoice for the goods. The stock leaves the receipt's batch at what the
//! books take off 153 for it: in the workspace's own currency the net of the
//! return invoice, in another the cost the goods came in at, prorated. What the
//! shelf cannot give at that is stock's to book, once. The return keeps the
//! cost they came in at (`value`); and it writes the invoice its returner
//! issues (accountant question 21, a), through the invoice module: of type
//! IADE, to the supplier, naming their invoice, its line the purchase's — the
//! VAT rate and the price as bought, the quantity sent back — sealed, to be
//! issued from its own screen. That price has no VAT in it; where the
//! workspace's own prices do, the invoice module writes the one that comes to
//! the same net. When the number it names is an invoice entered
//! here that asked another price or another VAT than the order, the line is at
//! that invoice's: goods that all go back leave nothing of it to pay.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{NewReturn, PurchaseReturn, Returnable};
use crate::orders::{money, places_of, tidy};
use crate::supplier_invoices;

/// The return series: TIA-2026-0001, counted again each year.
pub const SERIES: &str = "purchase.return";

/// A return is reached through its order (spec 189). The return table is not
/// tagged; the order is. A row with no company yet is `company:the`.
///
/// The names are not `$xl_open`. A page that names that is read on the
/// company session, and this table is select-full: the application filter
/// is the wall, on the same connection the receipt's own block already uses.
const RETURN_IN: &str = "($return_open = true OR \
     record::id(receipt.order_line.purchase_order.company ?? type::record('company', 'the')) \
     IN $return_companies)";

/// A receipt a return is made from, through the same order.
const RECEIPT_IN: &str = "($return_open = true OR \
     record::id(order_line.purchase_order.company ?? type::record('company', 'the')) \
     IN $return_companies)";

fn company_binds(handle: &Handle) -> Vec<(&'static str, serde_json::Value)> {
    let (open, companies) = company::bound(handle);
    vec![
        ("return_open", serde_json::Value::Bool(open)),
        ("return_companies", serde_json::Value::from(companies)),
    ]
}

const FIELDS: &str = "record::id(id) AS id, code, record::id(receipt) AS receipt, \
     receipt.order_line.purchase_order.code AS order_code, \
     receipt.order_line.purchase_order.partner.name AS partner_name, \
     receipt.order_line.product.sku AS product, qty, receipt.order_line.unit AS unit, reason, \
     supplier_invoice_number, supplier_invoice_date, value, \
     IF invoice = NONE THEN NONE ELSE record::id(invoice) END AS invoice, returned_on, \
     by.email AS by";

const RETURNABLE: &str = "record::id(id) AS id, \
     order_line.purchase_order.code + ' · ' + order_line.product.sku + ' · ' + <string> qty \
         + ' · ' + received_on AS label, \
     order_line.purchase_order.code AS order_code, order_line.product.sku AS product, qty, \
     { LET $receipt = $this.id; \
         <decimal> math::sum((SELECT VALUE qty FROM purchase_return WHERE receipt = $receipt)) } \
         AS returned, \
     qty - { LET $receipt = $this.id; \
         <decimal> math::sum((SELECT VALUE qty FROM purchase_return WHERE receipt = $receipt)) } \
         AS left, \
     order_line.unit AS unit, received_on";

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TIA-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub async fn get(handle: &Handle, id: &str) -> Result<PurchaseReturn> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('purchase_return', $id) WHERE {RETURN_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("return_open", open))
        .bind(("return_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<PurchaseReturn> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_return").on_field("id"))
}

/// A page of returns, newest first, by code, order or supplier.
pub async fn list(handle: &Handle, page: Page) -> Result<Listing<PurchaseReturn>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(receipt.order_line.purchase_order.code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(receipt.order_line.purchase_order.partner.name) \
                 CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(RETURN_IN);
    let mut binds = page.query_binds();
    binds.extend(company_binds(handle));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "purchase_return",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &PurchaseReturn| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A page of receipts, newest first, by order or product: what a return is
/// made from. One whose goods all went back is still listed, with nothing
/// left.
pub async fn receipts(handle: &Handle, page: Page) -> Result<Listing<Returnable>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(order_line.purchase_order.code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(order_line.product.sku) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(RECEIPT_IN);
    let mut binds = page.query_binds();
    binds.extend(company_binds(handle));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "purchase_receipt",
            fields: RETURNABLE,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Returnable| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// What a return needs of its receipt.
#[derive(serde::Deserialize, SurrealValue)]
struct Received {
    id: String,
    qty: Decimal,
    returned: Decimal,
    place: String,
    lot: Option<String>,
    /// The variant the receipt shelved; none is the product's own shelf,
    /// where every receipt written before receipts kept one put its goods.
    variant: Option<String>,
    value: Decimal,
    sku: String,
    description: String,
    unit: Option<String>,
    unit_price: Decimal,
    discount: Decimal,
    vat_code: String,
    vat_rate: Decimal,
    partner: String,
    currency: String,
    company: String,
}

impl Received {
    /// The price, after the discount, and the VAT rate the return invoice
    /// carries for this quantity: the order line's, moved to what the named
    /// invoice asked. Each is written with the fewest places that still come to
    /// the same amount, and a rate that still does is the line's own: only a
    /// paper whose VAT is not the line's rate gives a rate of its own.
    fn at(
        &self,
        qty: Decimal,
        asked: Option<&supplier_invoices::Asked>,
        places: u32,
    ) -> (Decimal, Decimal) {
        let ordered =
            self.unit_price * ((Decimal::ONE_HUNDRED - self.discount) / Decimal::ONE_HUNDRED);
        let (by_price, by_rate) =
            asked.map_or((Decimal::ONE, Decimal::ONE), |asked| asked.factors(places));
        if by_price == Decimal::ONE && by_rate == Decimal::ONE {
            return (ordered, self.vat_rate);
        }
        let net = |price: Decimal| money(qty * price, places);
        let price = ordered * by_price;
        let goods = net(price);
        let price = shortest(price, 6, |short| net(short) == goods);
        let vat = |rate: Decimal| money(goods * rate / Decimal::ONE_HUNDRED, places);
        let rate = self.vat_rate * by_rate;
        let tax = vat(rate);
        let rate = if vat(self.vat_rate) == tax {
            self.vat_rate
        } else {
            shortest(rate, 2, |short| vat(short) == tax)
        };
        (price, rate)
    }
}

/// A number with the fewest decimal places, from `places` up, that is as good
/// as the number itself.
fn shortest(number: Decimal, places: u32, same: impl Fn(Decimal) -> bool) -> Decimal {
    (places..number.scale())
        .map(|places| Rounding::HalfUp.apply(number, places))
        .find(|short| same(*short))
        .unwrap_or(number)
        .normalize()
}

async fn received(handle: &Handle, id: &str) -> Result<Received> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, qty,
                    {{ LET $receipt = $this.id;
                        <decimal> math::sum((SELECT VALUE qty FROM purchase_return
                                             WHERE receipt = $receipt)) }} AS returned,
                    place, lot,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    value, order_line.product.sku AS sku,
                    order_line.description AS description, order_line.unit AS unit,
                    order_line.unit_price AS unit_price, order_line.discount AS discount,
                    order_line.vat_code AS vat_code,
                    order_line.vat_rate AS vat_rate,
                    record::id(order_line.purchase_order.partner) AS partner,
                    order_line.purchase_order.currency AS currency,
                    record::id(order_line.purchase_order.company
                        ?? type::record('company', 'the')) AS company
             FROM type::record('purchase_receipt', $id) WHERE {RECEIPT_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("return_open", open))
        .bind(("return_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Received> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_receipt").on_field("receipt"))
}

/// Goods of one receipt sent back to their supplier, with the return invoice
/// written for them: all of it, or none.
pub async fn send_back(ctx: &Ctx, input: NewReturn) -> Result<PurchaseReturn> {
    let handle = ctx.handle();
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("field.required").on_field("reason"))?;
    let number = tidy(Some(input.supplier_invoice_number))
        .ok_or_else(|| AppError::new("field.required").on_field("supplierInvoiceNumber"))?;
    let invoiced_on =
        chrono::NaiveDate::parse_from_str(input.supplier_invoice_date.trim(), "%Y-%m-%d")
            .map_err(|_| AppError::new("purchase.bad_day").on_field("supplierInvoiceDate"))?
            .to_string();
    the_series(handle).await?;
    let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
    let take = series::taking(SERIES, &period, "return_code")?;
    // One return at a time: what is left of a receipt is read and spent
    // before anybody else reads it.
    let _one_at_a_time = series::hold(handle).await;
    let found = received(handle, &input.receipt).await?;
    let left = found.qty - found.returned;
    if input.qty > left {
        return Err(AppError::new("purchase.returns_more_than_received")
            .with("left", left.normalize().to_string())
            .on_field("qty"));
    }
    let base = crate::orders::base_of(ctx).await?;
    let places = xlarge_module_currency::published::by_code(handle, &base)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2);
    // The cost it came in at, for the part that goes back.
    let mut value = Rounding::HalfUp.apply(found.value * input.qty / found.qty, places);
    value.rescale(places);
    let id = ids::new_id();
    let today = ctx.today().to_string();
    let asked = supplier_invoices::named(handle, &found.company, &found.partner, &number).await?;
    let line_places = places_of(handle, &found.currency).await?;
    let (unit_price, vat_rate) = found.at(input.qty, asked.as_ref(), line_places);
    // What the return invoice takes off 153 when it is posted, and so what
    // leaves the shelf: a bill at another price moved both, and the cost of
    // the receipt would leave the difference behind in one of them.
    let off_the_stock = if found.currency.eq_ignore_ascii_case(&base) {
        money(input.qty * unit_price, line_places)
    } else {
        value
    };
    let goods = xlarge_module_stock::published::return_move(
        handle,
        &ctx.principal().user,
        xlarge_module_stock::published::SendingBack {
            sku: found.sku.clone(),
            lot: found.lot.clone(),
            from: found.place.clone(),
            qty: input.qty,
            unit: found.unit.clone(),
            value: off_the_stock,
            // The receipt's, not the line's: an older receipt went to the
            // default whatever the line named.
            variant: found.variant.clone(),
        },
        &today,
    )
    .await?;
    let (invoice, draft) = xlarge_module_invoice::published::return_to_supplier_in_company(
        ctx,
        xlarge_module_invoice::published::ReturnToSupplier {
            partner: found.partner.clone(),
            currency: found.currency.clone(),
            refers_to_number: number.clone(),
            refers_to_date: invoiced_on.clone(),
            note: Some(reason.clone()),
            lines: vec![xlarge_module_invoice::published::ReturnLine {
                sku: found.sku.clone(),
                description: found.description.clone(),
                qty: input.qty,
                unit: found.unit.clone(),
                unit_price,
                vat_code: found.vat_code.clone(),
                vat_rate,
            }],
        },
        &found.company,
    )
    .await?;
    // The number, stock's move, the invoice and the return in one
    // transaction: refused or stopped anywhere, it leaves none of them and
    // gives its TIA number back. The number comes first, so the move and the
    // invoice can name it. The receipt's own rule counts the returns
    // committed by then, so a second return at the same moment, from another
    // server, is refused there with its goods and its invoice. The return's
    // values are named apart from the move's (`$return_qty` is in the
    // receipt's unit, the move's `$qty` in the product's).
    let (open, companies) = company::bound(handle);
    let moves = &goods.statement;
    let drafted = draft.statement;
    let mut written = handle
        .guarded(format!(
            "{take}
             {moves};
             {drafted}
             CREATE type::record('purchase_return', $return_id) SET code = $return_code,
                 receipt = type::record('purchase_receipt', $return_receipt),
                 qty = type::decimal($return_qty), reason = $return_reason,
                 supplier_invoice_number = $return_invoice_number,
                 supplier_invoice_date = $return_invoice_date,
                 value = type::decimal($return_value),
                 invoice = type::record('invoice', $return_invoice), returned_on = $returned_on,
                 by = type::record('app_user', $by);"
        ))
        .bind(draft.bind, draft.values)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("return_id", id.clone())
        .bind("return_receipt", found.id)
        .bind("return_qty", input.qty.to_string())
        .bind("return_reason", reason)
        .bind("return_invoice_number", number)
        .bind("return_invoice_date", invoiced_on)
        .bind("return_value", value.to_string())
        .bind("return_invoice", invoice)
        .bind("returned_on", today);
    // `$by` is among the move's.
    for (key, bound) in goods.binds {
        written = written.bind(key, bound);
    }
    written.run().await?;
    get(handle, &id).await
}
