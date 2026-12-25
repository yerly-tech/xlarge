//! The supplier's invoice for what arrived on an order (spec 079).
//!
//! Entered on the order whose receipts it bills: the supplier's number and
//! day, and what the paper says the goods came to and the VAT on them — the
//! receipts at the order's prices and VAT rates unless the paper says
//! otherwise. It bills every receipt of the order nobody billed before, each
//! once, and tells the books in the same transaction: its VAT (191 against
//! 320) and what it asks beyond or below what the goods were received at
//! (153), which the same transaction puts on the stock value of those goods.
//! Nothing is sent anywhere: e-invoices from suppliers wait for the
//! integrator's account.
//!
//! Three guards, all in the database: one supplier's number is entered once
//! (`purchase_invoice_number`, unique), one receipt is billed once
//! (`purchase_invoice_receipt_once`, unique), and an order billed without a
//! receipt, a dropship or a subcontracting service, is billed once
//! (`purchase_invoice_once_per_order`, unique). Eight people entering one
//! receipt's invoice at once leave one (`just rehearse supplier-invoice`).

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{NewSupplierInvoice, SupplierInvoice};
use crate::orders::{base_of, money, places_of, row, tidy};

#[derive(Debug, Deserialize, SurrealValue)]
struct Unbilled {
    id: String,
    product: String,
    variant: Option<String>,
    place: String,
    qty: Decimal,
    value: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
}

/// The receipts of an order nobody billed yet, in the order they arrived.
async fn unbilled(handle: &Handle, order: &str) -> Result<Vec<Unbilled>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(order_line.product) AS product,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    place, qty, value, order_line.unit_price AS unit_price,
                    order_line.discount AS discount, order_line.vat_rate AS vat_rate
             FROM purchase_receipt
             WHERE order_line.purchase_order = type::record('purchase_order', $order)
               AND { LET $receipt = $this.id;
                   (SELECT VALUE id FROM purchase_invoice_receipt
                    WHERE receipt = $receipt)[0] = NONE }
             ORDER BY at, id",
        )
        .bind(("order", order.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// An order's supplier invoices, in the order they were entered, and whether
/// anything that arrived is still to be billed.
pub async fn of_order(handle: &Handle, order: &str) -> Result<(Vec<SupplierInvoice>, bool)> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, day, currency, net, vat, net_base, vat_base,
                    received, net_base - received AS difference,
                    IF <decimal> owed < 0dec THEN 0dec ELSE <decimal> owed END AS open,
                    IF <decimal> owed > 0dec THEN 0dec ELSE 0dec - <decimal> owed END AS credit
             FROM purchase_invoice
             WHERE purchase_order = type::record('purchase_order', $order)
               AND {READ_IN}
             ORDER BY at, id"
        ))
        .bind(("order", order.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let invoices: Vec<SupplierInvoice> = response.take(0).map_err(AppError::from)?;
    // A dropship has no receipt. A subcontracting service has none either.
    // Each is billed once, for what was ordered. A cancelled service is not.
    let flags = flags_of(handle, order).await?;
    let billable = if flags.service {
        invoices.is_empty() && flags.state != "cancelled"
    } else if flags.dropship {
        invoices.is_empty()
    } else {
        !unbilled(handle, order).await?.is_empty()
    };
    Ok((invoices, billable))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct OrderFlags {
    dropship: bool,
    service: bool,
    state: String,
}

async fn flags_of(handle: &Handle, order: &str) -> Result<OrderFlags> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT dropship ?? false AS dropship, service ?? false AS service, state
             FROM type::record('purchase_order', $order) WHERE {READ_IN}"
        ))
        .bind(("order", order.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let flags: Option<OrderFlags> = response.take(0).map_err(AppError::from)?;
    Ok(flags.unwrap_or(OrderFlags {
        dropship: false,
        service: false,
        state: String::new(),
    }))
}

/// Enter the supplier's invoice for what arrived on an order and was not
/// billed yet.
pub async fn enter(ctx: &Ctx, input: NewSupplierInvoice) -> Result<SupplierInvoice> {
    let handle = ctx.handle();
    let number = tidy(Some(input.number))
        .ok_or_else(|| AppError::new("field.required").on_field("number"))?;
    let day = chrono::NaiveDate::parse_from_str(input.day.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("purchase.bad_day").on_field("day"))?;
    if day > ctx.today().date {
        return Err(AppError::new("purchase.invoice_in_the_future").on_field("day"));
    }
    let day = day.to_string();
    let order = row(handle, &input.id).await?;
    if order.service {
        return bill_service(
            ctx,
            &order,
            &number,
            &day,
            input.net.flatten(),
            input.vat.flatten(),
        )
        .await;
    }
    if order.dropship {
        return bill_dropship(
            ctx,
            &order,
            &number,
            &day,
            input.net.flatten(),
            input.vat.flatten(),
        )
        .await;
    }
    let receipts = unbilled(handle, &order.id).await?;
    if receipts.is_empty() {
        return Err(AppError::new("purchase.nothing_to_bill"));
    }
    let places = places_of(handle, &order.currency).await?;
    let at_price: Decimal = receipts
        .iter()
        .map(|receipt| {
            receipt.qty * receipt.unit_price * (Decimal::ONE_HUNDRED - receipt.discount)
                / Decimal::ONE_HUNDRED
        })
        .sum();
    let vat_at_rates: Decimal = receipts
        .iter()
        .map(|receipt| {
            receipt.qty * receipt.unit_price * (Decimal::ONE_HUNDRED - receipt.discount)
                / Decimal::ONE_HUNDRED
                * receipt.vat_rate
                / Decimal::ONE_HUNDRED
        })
        .sum();
    let net = money(input.net.flatten().unwrap_or(at_price), places);
    let vat = money(input.vat.flatten().unwrap_or(vat_at_rates), places);
    if net < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("net"));
    }
    if vat < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("vat"));
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;
    let rate = if order.currency == base {
        None
    } else {
        Some(
            xlarge_module_currency::published::rate_on(handle, &order.currency, &day)
                .await?
                .ok_or_else(|| {
                    AppError::new("purchase.no_rate")
                        .with("currency", &order.currency)
                        .on_field("day")
                })?
                .rate,
        )
    };
    let in_base = |amount: Decimal| money(amount * rate.unwrap_or(Decimal::ONE), base_places);
    let (net_base, vat_base) = (in_base(net), in_base(vat));
    let received: Decimal = receipts.iter().map(|receipt| receipt.value).sum();
    let difference = net_base - received;
    let price_kind = if difference > Decimal::ZERO {
        Some(books::kind::SUPPLIER_DEARER)
    } else if difference < Decimal::ZERO {
        Some(books::kind::SUPPLIER_CHEAPER)
    } else {
        None
    };

    // Refused by name before anything is written; the indexes refuse the
    // same when somebody else entered it a moment ago. Another company's
    // copy of the number is not this one.
    if same_number(handle, &order.partner, &number).await? {
        return Err(already_entered());
    }
    let stored = crate::wall::company_of(
        handle,
        "purchase_order",
        &order.id,
        "purchase.no_such_order",
    )
    .await?;
    let company = company::write_company(handle, Some(&stored))?;

    let id = ids::new_id();
    let books = books::statement();
    // The books put the difference on 153, so the goods are worth it too:
    // stock's own statement, run in the bill's transaction.
    let shares = xlarge_module_stock::published::billed(
        handle,
        &ctx.principal().user,
        &xlarge_module_stock::published::BilledDifference {
            bill: format!("supplier_invoice:{id}"),
            reference: number.clone(),
            company: company.clone(),
            day: day.clone(),
            difference,
            places: base_places,
            receipts: receipts
                .iter()
                .map(|receipt| xlarge_module_stock::published::BilledReceipt {
                    document: format!("receipt:{}", receipt.id),
                    product: receipt.product.clone(),
                    variant: receipt.variant.clone(),
                    place: receipt.place.clone(),
                    qty: receipt.qty,
                    value: receipt.value,
                })
                .collect(),
        },
    )?;
    let revalued = &shares.statement;
    let mut written = handle
        .guarded(format!(
            "CREATE type::record('purchase_invoice', $id) SET
                 company = type::record('company', $company),
                 purchase_order = type::record('purchase_order', $order),
                 partner = type::record('partner', $partner),
                 number = $number, day = $day, currency = $currency,
                 net = type::decimal($net), vat = type::decimal($vat),
                 rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 net_base = type::decimal($net_base), vat_base = type::decimal($vat_base),
                 received = type::decimal($received),
                 at_price = type::decimal($at_price), at_rates = type::decimal($at_rates),
                 by = type::record('app_user', $by);
             FOR $receipt IN $receipts {{
                 CREATE purchase_invoice_receipt SET
                     invoice = type::record('purchase_invoice', $id),
                     receipt = type::record('purchase_receipt', $receipt);
             }};
             IF type::decimal($vat_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id;
                 LET $books_kind = $vat_kind;
                 LET $books_amount = type::decimal($vat_base);
                 {books};
             }};
             IF ($price_kind ?? NONE) != NONE {{
                 LET $books_document = 'supplier_invoice:' + $id + ':price';
                 LET $books_kind = $price_kind;
                 LET $books_amount = math::abs(type::decimal($net_base) - type::decimal($received));
                 {books};
                 {revalued};
             }};"
        ))
        .bind("id", id.clone())
        .bind("books_company", company.clone())
        .bind("company", company)
        .bind("order", order.id.clone())
        .bind("partner", order.partner.clone())
        .bind("number", number.clone())
        .bind("day", day.clone())
        .bind("currency", order.currency.clone())
        .bind("net", net.to_string())
        .bind("vat", vat.to_string())
        .bind("rate", rate.map(|rate| rate.to_string()))
        .bind("net_base", net_base.to_string())
        .bind("vat_base", vat_base.to_string())
        .bind("at_price", at_price.to_string())
        .bind("at_rates", vat_at_rates.to_string())
        .bind("received", received.to_string())
        .bind("by", ctx.principal().user.clone())
        .bind(
            "receipts",
            receipts
                .iter()
                .map(|receipt| receipt.id.clone())
                .collect::<Vec<_>>(),
        )
        .bind("vat_kind", books::kind::SUPPLIER_VAT)
        .bind("price_kind", price_kind)
        .bind("books_day", day)
        .bind("books_reference", number)
        .bind("books_partner", Some(order.partner));
    for (key, bound) in shares.binds {
        written = written.bind(key, bound);
    }
    written
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("purchase_invoice_number") => already_entered(),
            Some("purchase_invoice_receipt_once") => AppError::conflict("purchase.already_billed"),
            _ => err,
        })?;
    let (invoices, _) = of_order(handle, &order.id).await?;
    invoices
        .into_iter()
        .find(|invoice| invoice.id == id)
        .ok_or_else(|| AppError::not_found("purchase.no_such_invoice"))
}

/// The VAT an order's lines come to at their own rates.
fn at_rates(order: &crate::model::Order, places: u32) -> Decimal {
    order
        .lines
        .iter()
        .map(|line| money(line.net * line.vat_rate / Decimal::ONE_HUNDRED, places))
        .sum()
}

/// The supplier's invoice on a dropship (spec 178, C18). There is no receipt,
/// so nothing is written to 153. The net goes to the cost of goods (621) and
/// the VAT stays the deductible VAT. A second invoice has nothing left to bill.
async fn bill_dropship(
    ctx: &Ctx,
    order: &crate::model::OrderRow,
    number: &str,
    day: &str,
    net_given: Option<Decimal>,
    vat_given: Option<Decimal>,
) -> Result<SupplierInvoice> {
    let handle = ctx.handle();
    let (already, _) = of_order(handle, &order.id).await?;
    if !already.is_empty() {
        return Err(AppError::new("purchase.nothing_to_bill"));
    }
    let view = crate::orders::get(handle, &order.id).await?;
    let places = places_of(handle, &order.currency).await?;
    let net = money(net_given.unwrap_or(view.net), places);
    let vat_at_rates = at_rates(&view, places);
    let vat = money(vat_given.unwrap_or(vat_at_rates), places);
    if net < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("net"));
    }
    if vat < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("vat"));
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;
    let rate = if order.currency == base {
        None
    } else {
        Some(
            xlarge_module_currency::published::rate_on(handle, &order.currency, day)
                .await?
                .ok_or_else(|| {
                    AppError::new("purchase.no_rate")
                        .with("currency", &order.currency)
                        .on_field("day")
                })?
                .rate,
        )
    };
    let in_base = |amount: Decimal| money(amount * rate.unwrap_or(Decimal::ONE), base_places);
    let (net_base, vat_base) = (in_base(net), in_base(vat));
    if same_number(handle, &order.partner, number).await? {
        return Err(already_entered());
    }
    let stored = crate::wall::company_of(
        handle,
        "purchase_order",
        &order.id,
        "purchase.no_such_order",
    )
    .await?;
    let company = company::write_company(handle, Some(&stored))?;
    let id = ids::new_id();
    let books = books::statement();
    handle
        .guarded(format!(
            "CREATE type::record('purchase_invoice', $id) SET
                 company = type::record('company', $company),
                 purchase_order = type::record('purchase_order', $order),
                 once_per_order = type::record('purchase_order', $order),
                 partner = type::record('partner', $partner),
                 number = $number, day = $day, currency = $currency,
                 net = type::decimal($net), vat = type::decimal($vat),
                 rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 net_base = type::decimal($net_base), vat_base = type::decimal($vat_base),
                 received = 0dec,
                 at_price = type::decimal($at_price), at_rates = type::decimal($at_rates),
                 by = type::record('app_user', $by);
             IF type::decimal($net_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':cost';
                 LET $books_kind = $cost_kind;
                 LET $books_amount = type::decimal($net_base);
                 {books};
             }};
             IF type::decimal($vat_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id;
                 LET $books_kind = $vat_kind;
                 LET $books_amount = type::decimal($vat_base);
                 {books};
             }};"
        ))
        .bind("id", id.clone())
        .bind("books_company", company.clone())
        .bind("company", company)
        .bind("order", order.id.clone())
        .bind("partner", order.partner.clone())
        .bind("number", number.to_string())
        .bind("day", day.to_string())
        .bind("currency", order.currency.clone())
        .bind("net", net.to_string())
        .bind("vat", vat.to_string())
        .bind("rate", rate.map(|rate| rate.to_string()))
        .bind("net_base", net_base.to_string())
        .bind("vat_base", vat_base.to_string())
        .bind("at_price", view.net.to_string())
        .bind("at_rates", vat_at_rates.to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("cost_kind", books::kind::DROPSHIP_COST)
        .bind("vat_kind", books::kind::SUPPLIER_VAT)
        .bind("books_day", day.to_string())
        .bind("books_reference", number.to_string())
        .bind("books_partner", Some(order.partner.clone()))
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("purchase_invoice_number") => already_entered(),
            Some("purchase_invoice_once_per_order") => {
                AppError::conflict("purchase.already_billed")
            }
            _ => err,
        })?;
    let (invoices, _) = of_order(handle, &order.id).await?;
    invoices
        .into_iter()
        .find(|invoice| invoice.id == id)
        .ok_or_else(|| AppError::not_found("purchase.no_such_invoice"))
}

/// The supplier's invoice on a subcontracting service (spec 178, C27).
///
/// There is no receipt. Receiving the subcontract order already posts the
/// fee onto the goods (153 against 320), or will. This invoice does not
/// post that net again. It posts the VAT from the paper, and only the
/// difference between the paper's net and the order's fee. The moving
/// average stays the order's fee. Where the paper's net differs, the
/// ledger's stock can be the paper's net.
///
/// The VAT is required. Zero is allowed and posts no VAT line. Leaving it
/// out does not take the line's placeholder rate.
async fn bill_service(
    ctx: &Ctx,
    order: &crate::model::OrderRow,
    number: &str,
    day: &str,
    net_given: Option<Decimal>,
    vat_given: Option<Decimal>,
) -> Result<SupplierInvoice> {
    if order.state == "cancelled" {
        return Err(AppError::new("purchase.order_not_open").on_field("state"));
    }
    // Asked before the "already billed" check, so a missing VAT says what
    // is missing.
    let Some(vat_given) = vat_given else {
        return Err(AppError::new("purchase.vat_from_the_invoice").on_field("vat"));
    };
    let handle = ctx.handle();
    let (already, _) = of_order(handle, &order.id).await?;
    if !already.is_empty() {
        return Err(AppError::new("purchase.nothing_to_bill"));
    }
    let view = crate::orders::get(handle, &order.id).await?;
    let places = places_of(handle, &order.currency).await?;
    let net = money(net_given.unwrap_or(view.net), places);
    let vat = money(vat_given, places);
    if net < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("net"));
    }
    if vat < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("vat"));
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;
    let rate = if order.currency == base {
        None
    } else {
        Some(
            xlarge_module_currency::published::rate_on(handle, &order.currency, day)
                .await?
                .ok_or_else(|| {
                    AppError::new("purchase.no_rate")
                        .with("currency", &order.currency)
                        .on_field("day")
                })?
                .rate,
        )
    };
    let in_base = |amount: Decimal| money(amount * rate.unwrap_or(Decimal::ONE), base_places);
    let (net_base, vat_base) = (in_base(net), in_base(vat));
    // What receive posts, or will post: the order's fee in the workspace's
    // currency. The difference is only a paper that does not match it.
    let received = in_base(view.net);
    let difference = net_base - received;
    let price_kind = if difference > Decimal::ZERO {
        Some(books::kind::SUPPLIER_DEARER)
    } else if difference < Decimal::ZERO {
        Some(books::kind::SUPPLIER_CHEAPER)
    } else {
        None
    };
    if same_number(handle, &order.partner, number).await? {
        return Err(already_entered());
    }
    let stored = crate::wall::company_of(
        handle,
        "purchase_order",
        &order.id,
        "purchase.no_such_order",
    )
    .await?;
    let company = company::write_company(handle, Some(&stored))?;
    let id = ids::new_id();
    let books = books::statement();
    // TODO(spec 178 C27): withholding (tevkifat) on a subcontractor's supplier
    // bill stays out until the accountant says which account it posts to.
    // Do not add a withholding line.
    handle
        .guarded(format!(
            "CREATE type::record('purchase_invoice', $id) SET
                 company = type::record('company', $company),
                 purchase_order = type::record('purchase_order', $order),
                 once_per_order = type::record('purchase_order', $order),
                 partner = type::record('partner', $partner),
                 number = $number, day = $day, currency = $currency,
                 net = type::decimal($net), vat = type::decimal($vat),
                 rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 net_base = type::decimal($net_base), vat_base = type::decimal($vat_base),
                 received = type::decimal($received),
                 at_price = type::decimal($at_price), at_rates = type::decimal($at_rates),
                 by = type::record('app_user', $by);
             IF ($price_kind ?? NONE) != NONE {{
                 LET $books_document = 'supplier_invoice:' + $id + ':price';
                 LET $books_kind = $price_kind;
                 LET $books_amount = math::abs(type::decimal($net_base) - type::decimal($received));
                 {books};
             }};
             IF type::decimal($vat_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id;
                 LET $books_kind = $vat_kind;
                 LET $books_amount = type::decimal($vat_base);
                 {books};
             }};"
        ))
        .bind("id", id.clone())
        .bind("books_company", company.clone())
        .bind("company", company)
        .bind("order", order.id.clone())
        .bind("partner", order.partner.clone())
        .bind("number", number.to_string())
        .bind("day", day.to_string())
        .bind("currency", order.currency.clone())
        .bind("net", net.to_string())
        .bind("vat", vat.to_string())
        .bind("rate", rate.map(|rate| rate.to_string()))
        .bind("net_base", net_base.to_string())
        .bind("vat_base", vat_base.to_string())
        .bind("at_price", view.net.to_string())
        .bind("at_rates", at_rates(&view, places).to_string())
        .bind("received", received.to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("price_kind", price_kind)
        .bind("vat_kind", books::kind::SUPPLIER_VAT)
        .bind("books_day", day.to_string())
        .bind("books_reference", number.to_string())
        .bind("books_partner", Some(order.partner.clone()))
        .run()
        .await
        .map_err(|err| match err.params.get("index").map(String::as_str) {
            Some("purchase_invoice_number") => already_entered(),
            Some("purchase_invoice_once_per_order") => {
                AppError::conflict("purchase.already_billed")
            }
            _ => err,
        })?;
    let (invoices, _) = of_order(handle, &order.id).await?;
    invoices
        .into_iter()
        .find(|invoice| invoice.id == id)
        .ok_or_else(|| AppError::not_found("purchase.no_such_invoice"))
}

fn already_entered() -> AppError {
    AppError::conflict("purchase.invoice_already_entered").on_field("number")
}

/// What a supplier's invoice asks, beside what it would have asked at the
/// order's prices and VAT rates.
#[derive(Debug, Deserialize, SurrealValue)]
pub(crate) struct Asked {
    net: Decimal,
    vat: Decimal,
    /// Neither is there on an invoice entered before they were kept.
    at_price: Option<Decimal>,
    at_rates: Option<Decimal>,
}

impl Asked {
    /// What an order line's price and its VAT rate are multiplied by to be this
    /// invoice's. Both are one on a paper that says what the order did, and
    /// where there is nothing to compare with. The same two numbers are worked
    /// out in the schema, in `owed` on `purchase_invoice`, in the same order of
    /// steps: what a return is written at and what it takes off the invoice are
    /// one amount. The rate's is divided by the price's because VAT is worked
    /// out on the net the price already moved.
    pub(crate) fn factors(&self, places: u32) -> (Decimal, Decimal) {
        let (Some(at_price), Some(at_rates)) = (self.at_price, self.at_rates) else {
            return (Decimal::ONE, Decimal::ONE);
        };
        if money(at_price, places) == self.net && money(at_rates, places) == self.vat {
            return (Decimal::ONE, Decimal::ONE);
        }
        let price = if at_price > Decimal::ZERO {
            self.net / at_price
        } else {
            Decimal::ONE
        };
        let rate = if at_rates > Decimal::ZERO && price > Decimal::ZERO {
            self.vat / at_rates / price
        } else {
            Decimal::ONE
        };
        (price, rate)
    }
}

/// The invoice a return names: this supplier's, entered in this company under
/// this number, however it is typed. None when nobody entered one.
pub(crate) async fn named(
    handle: &Handle,
    company: &str,
    partner: &str,
    number: &str,
) -> Result<Option<Asked>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT net, vat, at_price, at_rates FROM purchase_invoice
             WHERE partner = type::record('partner', $partner)
               AND number_key = fn::fold_key(string::replace(string::trim($number), ' ', ''))
               AND record::id(company ?? type::record('company', 'the')) = $company
               AND {READ_IN}
             LIMIT 1"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("number", number.to_string()))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// This supplier's number, inside the companies this request can see.
async fn same_number(handle: &Handle, partner: &str, number: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM purchase_invoice
             WHERE partner = type::record('partner', $partner)
               AND number_key = fn::fold_key(string::replace(string::trim($number), ' ', ''))
               AND {READ_IN}
             ORDER BY id LIMIT 1"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("number", number.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let entered: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(entered.is_some())
}

/// The supplier invoice already entered on this order under this number, if
/// there is one. A confirm that lost the race reads it back instead of
/// entering a second time.
pub async fn id_on_order(handle: &Handle, order: &str, number: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM purchase_invoice
             WHERE purchase_order = type::record('purchase_order', $order)
               AND number_key = fn::fold_key(string::replace(string::trim($number), ' ', ''))
               AND {READ_IN}
             ORDER BY id LIMIT 1"
        ))
        .bind(("order", order.to_string()))
        .bind(("number", number.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
