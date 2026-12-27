//! Company B's bill for company A's issued invoice (spec 189).
//!
//! The bill has no purchase order: that shape exists only for this case.
//! It is written into B's company by the transaction that issues the invoice
//! (ADR 0050), so it is what the invoice was issued with. The bill does not
//! calculate: it stores the net, the VAT, the withheld part, the cash rounding
//! and the payable the invoice kept, and posting uses those. The unique index on
//! the source invoice is the second-bill wall. A person reads and posts it
//! through the company wall, and not before the invoice has its number: an
//! earlier version wrote the bill ahead of it. Posting accepts the draft and
//! writes the same books events a supplier invoice writes, in the bill's
//! company: stock or the cost of goods, the VAT, the rounding and the payable
//! (spec 189).
//! A bill whose invoice withheld VAT is shown with what is withheld and is
//! not posted: the books have no account for that part yet.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::{AS_ISSUED, Billed, Bills, Mirror, Written};
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;

/// The bills purchase keeps. The host wires this into invoice's port.
pub struct CompanyBills;

/// One process-wide answer. The host holds it for the life of the process.
pub static BILLS: CompanyBills = CompanyBills;

impl Bills for CompanyBills {
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        Box::pin(with_issue(handle, source, bill))
    }

    fn source_cancelled<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        Box::pin(cancel_source(handle, source))
    }
}

/// One intercompany bill, as a screen and a test read it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Bill {
    pub id: String,
    pub company: String,
    pub source: String,
    pub supplier: String,
    pub currency: String,
    pub issued_on: String,
    pub due_on: String,
    pub state: String,
    pub version: i64,
    /// What the issued invoice says, in its currency: the lines' net and VAT.
    pub net: Decimal,
    pub vat: Decimal,
    /// The VAT the buyer withholds.
    pub withheld: Decimal,
    /// The signed difference the invoice's cash step made.
    pub rounding: Decimal,
    /// The account the seller's books keep that difference on.
    pub rounding_account: Option<String>,
    /// What the supplier is owed: net, VAT and rounding, less the withheld part.
    pub payable: Decimal,
    /// Said when the bill stores no figures and these are worked out from its
    /// lines: `purchase.intercompany_no_figures` on a draft, which is not posted
    /// so, and `purchase.intercompany_calculated` on one that was.
    pub warning: Option<String>,
    pub lines: Vec<BillLine>,
}

/// One line copied from the source invoice.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BillLine {
    pub id: String,
    pub position: i64,
    pub product: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate: Decimal,
    pub discount: Decimal,
    /// Copied from the invoice's line. Both absent when the line withholds
    /// nothing, and on a bill written before the fields were kept.
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
    pub net: Decimal,
    pub vat: Decimal,
    pub withheld: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredBill {
    id: String,
    company: String,
    source: String,
    supplier: String,
    currency: String,
    issued_on: String,
    due_on: String,
    state: String,
    version: i64,
    net: Option<Decimal>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    rounding: Option<Decimal>,
    rounding_account: Option<String>,
    payable: Option<Decimal>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredLine {
    id: String,
    position: i64,
    product: Option<String>,
    qty: Decimal,
    unit_price: Decimal,
    vat_rate: Decimal,
    discount: Decimal,
    withholding_code: Option<String>,
    withholding_fraction: Option<Decimal>,
    net: Option<Decimal>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
}

const FIELDS: &str = "record::id(id) AS id, record::id(company) AS company, source, \
     record::id(supplier) AS supplier, currency, issued_on, due_on, state, version, \
     net, vat, withheld, rounding, rounding_account, payable";

const LINE_FIELDS: &str = "record::id(id) AS id, position, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, \
     qty, unit_price, vat_rate, discount, withholding_code, withholding_fraction, net, vat, withheld";

/// The bill, when this request can see its company.
pub async fn get(handle: &Handle, id: &str) -> Result<Bill> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('intercompany_bill', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<StoredBill> = response.take(0).map_err(AppError::from)?;
    let found =
        found.ok_or_else(|| AppError::not_found("purchase.no_such_intercompany").on_field("id"))?;
    whole(handle, found).await
}

/// The bill with its lines and its figures: the ones it stores, or, on a bill
/// an earlier version wrote, the ones that version worked out.
async fn whole(handle: &Handle, found: StoredBill) -> Result<Bill> {
    let places = crate::orders::places_of(handle, &found.currency).await?;
    let lines: Vec<BillLine> = lines_of(handle, &found.id)
        .await?
        .into_iter()
        .map(|line| figured(line, places))
        .collect();
    let at_places = |mut amount: Decimal| {
        amount.rescale(places);
        amount
    };
    let sum = |of: fn(&BillLine) -> Decimal| at_places(lines.iter().map(of).sum());
    let (net, vat, withheld, rounding, payable, warning) = match (
        found.net,
        found.vat,
        found.withheld,
        found.rounding,
        found.payable,
    ) {
        (Some(net), Some(vat), Some(withheld), Some(rounding), Some(payable)) => (
            at_places(net),
            at_places(vat),
            at_places(withheld),
            at_places(rounding),
            at_places(payable),
            None,
        ),
        _ => {
            let (net, vat) = (sum(|line| line.net), sum(|line| line.vat));
            let withheld = sum(|line| line.withheld);
            (
                net,
                vat,
                withheld,
                at_places(Decimal::ZERO),
                net + vat - withheld,
                Some(
                    if found.state == "draft" {
                        NO_FIGURES
                    } else {
                        CALCULATED
                    }
                    .to_string(),
                ),
            )
        }
    };
    Ok(Bill {
        id: found.id,
        company: found.company,
        source: found.source,
        supplier: found.supplier,
        currency: found.currency,
        issued_on: found.issued_on,
        due_on: found.due_on,
        state: found.state,
        version: found.version,
        net,
        vat,
        withheld,
        rounding,
        rounding_account: found.rounding_account,
        payable,
        warning,
        lines,
    })
}

/// Said of a draft that stores no figures, and why it is not posted.
const NO_FIGURES: &str = "purchase.intercompany_no_figures";

/// Said of a posted or cancelled bill that stores no figures.
const CALCULATED: &str = "purchase.intercompany_calculated";

/// Accept the draft. The company wall is the same one a read uses: a person
/// who cannot see the bill cannot post it. The books events are a supplier
/// invoice's: stock or the cost of goods, the VAT, and the payable, in the
/// bill's own company (spec 189), and the invoice's cash rounding beside them,
/// on the account the seller's books keep it on. The amounts are the ones the
/// bill stores.
///
/// A bill that withholds VAT is refused. The supplier is owed the VAT less
/// the withheld part, and the withheld part belongs on an account the
/// accountant has not named yet. Posting the whole VAT would owe the
/// supplier too much, so nothing is posted.
///
/// A bill whose invoice has no number is refused too: it may still change. So
/// is one whose invoice went to another customer in the end. A bill that stores
/// no figures while its invoice kept them takes them first, and is read again.
/// When its invoice kept none, nothing is calculated in their place: the bill is
/// refused and stays a draft.
pub async fn post(ctx: &Ctx, at: crate::model::At) -> Result<Bill> {
    let handle = ctx.handle();
    let found = get(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if found.state != "draft" {
        return Err(AppError::new("purchase.intercompany_cannot_move").on_field("state"));
    }
    let Some(invoice) =
        xlarge_module_invoice::published::intercompany_standing(handle, &found.source).await?
    else {
        return Err(AppError::new("purchase.intercompany_not_issued"));
    };
    if invoice.state != "issued" {
        return Err(AppError::new("purchase.intercompany_cannot_move").on_field("state"));
    }
    if !is_the_customer(handle, &found.company, &invoice.partner).await? {
        return Err(AppError::new("purchase.intercompany_other_customer"));
    }
    if found.warning.is_some() {
        if !invoice.proven {
            return Err(AppError::new(NO_FIGURES));
        }
        take_figures_of(
            handle,
            &found.id,
            &found.source,
            &found.company,
            &found.supplier,
        )
        .await?;
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if found.lines.iter().any(withholds) {
        return Err(AppError::new("purchase.intercompany_withholding"));
    }
    let Amounts {
        stock,
        cost,
        vat,
        rounding,
    } = in_base(ctx, &found, invoice.whole).await?;
    let (open, companies) = company::bound(handle);
    let books_statement = books::statement();
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('intercompany_bill', $id) SET \
                 state = 'posted', version = version + 1 \
             WHERE {READ_IN} AND state = 'draft' AND version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{
                 THROW '{{\"code\":\"purchase.no_such_intercompany\",\"field\":\"id\"}}'
             }};
             IF type::decimal($stock_base) != 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':stock';
                 LET $books_kind = $stock_kind;
                 LET $books_amount = type::decimal($stock_base);
                 {books_statement};
             }};
             IF type::decimal($cost_base) != 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':cost';
                 LET $books_kind = $cost_kind;
                 LET $books_amount = type::decimal($cost_base);
                 {books_statement};
             }};
             IF type::decimal($vat_base) != 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id;
                 LET $books_kind = $vat_kind;
                 LET $books_amount = type::decimal($vat_base);
                 {books_statement};
             }};
             IF type::decimal($rounding_base) != 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':rounding';
                 LET $books_kind = $rounding_kind;
                 LET $books_amount = type::decimal($rounding_base);
                 LET $books_account = $rounding_account ?? NONE;
                 {books_statement};
             }};"
        ))
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("stock_base", stock.to_string())
        .bind("cost_base", cost.to_string())
        .bind("vat_base", vat.to_string())
        .bind("rounding_base", rounding.abs().to_string())
        .bind("rounding_account", found.rounding_account)
        .bind("stock_kind", books::kind::RECEIPT_STOCK)
        .bind("cost_kind", books::kind::DROPSHIP_COST)
        .bind("vat_kind", books::kind::SUPPLIER_VAT)
        .bind(
            "rounding_kind",
            if rounding.is_sign_negative() {
                books::kind::SUPPLIER_ROUNDING_DOWN
            } else {
                books::kind::SUPPLIER_ROUNDING_UP
            },
        )
        .bind("books_day", found.issued_on)
        .bind("books_reference", found.source)
        .bind("books_partner", Some(found.supplier))
        .bind("books_company", found.company)
        .run()
        .await?;
    get(handle, &at.id).await
}

/// What a bill posts, in the workspace currency.
struct Amounts {
    stock: Decimal,
    cost: Decimal,
    vat: Decimal,
    /// Signed.
    rounding: Decimal,
}

/// The bill's net split into stock and cost of goods, its VAT and its rounding,
/// in the workspace currency. A stocked or consumable line is stock. A service,
/// or a line with no product, is the cost of goods; an advance taken off comes
/// off the cost, where the advance's own bill put it.
///
/// The seller converts the total and the VAT, and its net is what is left
/// (`whole`), so the bill does the same: at one rate 320 here is 120 there. Stock
/// and cost are converted each, and what their roundings leave of the net is on
/// the larger. An invoice older than that rule had its net converted instead.
async fn in_base(ctx: &Ctx, bill: &Bill, whole: bool) -> Result<Amounts> {
    let handle = ctx.handle();
    let mut stock = Decimal::ZERO;
    let mut cost = Decimal::ZERO;
    for line in &bill.lines {
        let stocked = match &line.product {
            Some(id) => is_stock(
                &xlarge_module_products::published::kind_of(handle, id)
                    .await?
                    .unwrap_or_else(|| "stocked".to_string()),
            ),
            None => false,
        };
        if stocked {
            stock += line.net;
        } else {
            cost += line.net;
        }
    }
    let base = crate::orders::base_of(ctx).await?;
    let base_places = crate::orders::places_of(handle, &base).await?;
    let rate = if bill.currency == base {
        Decimal::ONE
    } else {
        xlarge_module_currency::published::rate_on(handle, &bill.currency, &bill.issued_on)
            .await?
            .ok_or_else(|| {
                AppError::new("purchase.no_rate")
                    .with("currency", &bill.currency)
                    .on_field("day")
            })?
            .rate
    };
    let into = |amount: Decimal| crate::orders::money(amount * rate, base_places);
    let vat = into(bill.vat);
    let net = if whole {
        into(bill.net + bill.vat) - vat
    } else {
        into(bill.net)
    };
    let (mut stock_base, mut cost_base) = (into(stock), into(cost));
    let left = net - stock_base - cost_base;
    if stock.abs() > cost.abs() {
        stock_base += left;
    } else {
        cost_base += left;
    }
    Ok(Amounts {
        stock: stock_base,
        cost: cost_base,
        vat,
        rounding: into(bill.rounding),
    })
}

/// A line with its figures. One an earlier version wrote stores none, and is
/// worked out as that version did: the net, the VAT on it and the fraction
/// withheld, each rounded once at the currency's places.
fn figured(line: StoredLine, places: u32) -> BillLine {
    let (net, vat, withheld) = match (line.net, line.vat, line.withheld) {
        (Some(mut net), Some(mut vat), Some(mut withheld)) => {
            net.rescale(places);
            vat.rescale(places);
            withheld.rescale(places);
            (net, vat, withheld)
        }
        _ => {
            let net = crate::orders::discounted(line.qty, line.unit_price, line.discount, places);
            let vat = crate::orders::money(net * line.vat_rate / Decimal::ONE_HUNDRED, places);
            let fraction = line.withholding_fraction.unwrap_or(Decimal::ZERO);
            (net, vat, crate::orders::money(vat * fraction, places))
        }
    };
    BillLine {
        id: line.id,
        position: line.position,
        product: line.product,
        qty: line.qty,
        unit_price: line.unit_price,
        vat_rate: line.vat_rate,
        discount: line.discount,
        withholding_code: line.withholding_code,
        withholding_fraction: line.withholding_fraction,
        net,
        vat,
        withheld,
    }
}

/// Whether the source invoice's line withheld VAT.
fn withholds(line: &BillLine) -> bool {
    line.withholding_code.is_some() || line.withholding_fraction.is_some()
}

/// Stock and consumable goods take the warehouse account. A service does not.
fn is_stock(kind: &str) -> bool {
    kind == "stocked" || kind == "consumable"
}

async fn lines_of(handle: &Handle, id: &str) -> Result<Vec<StoredLine>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM intercompany_bill_line \
             WHERE bill = type::record('intercompany_bill', $id) ORDER BY position"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The bill for this source, across companies. The issuer need not belong
/// to B. The company wall is on [`get`] and [`post`]. A workspace that never
/// turned purchase on has no such table, and so no bill.
async fn find_by_source(handle: &Handle, source: &str) -> Result<Option<StoredBill>> {
    let found: Vec<StoredBill> = match handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM intercompany_bill WHERE source = $source LIMIT 1"
        ))
        .bind(("source", source.to_string()))
        .await
        .and_then(|mut response| response.take(0))
    {
        Ok(found) => found,
        Err(err) if err.to_string().contains("does not exist") => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(found.into_iter().next())
}

/// The bill of an issued invoice, written whole from what [`AS_ISSUED`] read of
/// it: the lines, the days, the currency and every figure. One an earlier
/// version left, with what the draft said then, goes first: the new one keeps
/// its id and moves its version, so a buyer who has it open is told. With no
/// company to bill it only goes. `intercompany_bill_kept` stops a posted one.
const WRITTEN_WITH_THE_ISSUE: &str = "
    LET $left_version = (SELECT VALUE version
        FROM type::record('intercompany_bill', $company_bill.id))[0] ?? 0;
    DELETE intercompany_bill_line
        WHERE bill = type::record('intercompany_bill', $company_bill.id);
    DELETE type::record('intercompany_bill', $company_bill.id);
    IF $company_bill.company != NONE {
        CREATE type::record('intercompany_bill', $company_bill.id) SET
            company = type::record('company', $company_bill.company),
            source = $company_bill.source,
            supplier = type::record('partner', $company_bill.supplier),
            currency = $company_bill_sums.currency,
            issued_on = $company_bill_sums.issued_on,
            due_on = $company_bill_sums.due_on,
            net = $company_bill_sums.net,
            vat = $company_bill_sums.vat,
            withheld = $company_bill_sums.withheld,
            rounding = $company_bill_sums.rounding,
            rounding_account = $company_bill_sums.rounding_account,
            payable = $company_bill_sums.payable,
            state = 'draft',
            version = $left_version + 1;
        FOR $line IN $company_bill_lines {
            CREATE intercompany_bill_line SET
                bill = type::record('intercompany_bill', $company_bill.id),
                position = $line.position,
                product = $line.product,
                qty = $line.qty,
                unit_price = $line.unit_price,
                vat_rate = $line.vat_rate,
                discount = $line.discount,
                withholding_code = $line.withholding_code,
                withholding_fraction = $line.withholding_fraction,
                net = $line.net,
                vat = $line.vat,
                withheld = $line.withheld;
        };
    };";

/// What the issue of `source` runs. A bill somebody posted ahead of the number,
/// as an earlier version let them, is never changed: when it is this invoice's
/// it is left with the warning, and when it is another company's or says other
/// figures the issue is refused. Nothing can post one between this and the
/// issue: the invoice has no number.
async fn with_issue(handle: &Handle, source: &str, bill: Option<Mirror>) -> Result<Billed> {
    let left = find_by_source(handle, source).await?;
    let id = match left {
        Some(left) if left.state == "posted" => {
            let left = whole(handle, left).await?;
            let same = match &bill {
                Some(bill) => says_the_same(handle, &left, bill).await?,
                None => false,
            };
            if !same {
                let company = identity::company_of(handle, &left.company).await?.name;
                return Err(AppError::new("purchase.intercompany_posted_otherwise")
                    .with("company", company));
            }
            return Ok(Billed {
                write: None,
                warning: Some("purchase.intercompany_posted".into()),
            });
        }
        Some(left) => left.id,
        None if bill.is_none() => return Ok(Billed::default()),
        None => xlarge_platform::new_id(),
    };
    let mut values = json!({ "id": id, "source": source });
    if let Some(bill) = bill {
        values["company"] = json!(bill.company);
        values["supplier"] = json!(bill.supplier);
    }
    Ok(Billed {
        write: Some(Written {
            statement: WRITTEN_WITH_THE_ISSUE,
            bind: "company_bill",
            values,
        }),
        warning: None,
    })
}

/// Whether a posted bill is the one this invoice would write: its company, its
/// supplier, its currency, every line and every figure. The days are not
/// compared: the bill was posted before the issue day was known.
async fn says_the_same(handle: &Handle, posted: &Bill, bill: &Mirror) -> Result<bool> {
    let heads = posted.company == bill.company
        && posted.supplier == bill.supplier
        && posted.currency == bill.currency
        && [
            (posted.net, bill.net),
            (posted.vat, bill.vat),
            (posted.withheld, bill.withheld),
            (posted.rounding, bill.rounding),
            (posted.payable, bill.payable),
        ]
        .iter()
        .all(|(posted, issued)| posted == issued);
    if !heads || posted.lines.len() != bill.lines.len() {
        return Ok(false);
    }
    for (posted, line) in posted.lines.iter().zip(&bill.lines) {
        let product = match &line.product {
            Some(sku) => xlarge_module_products::published::by_sku(handle, sku)
                .await?
                .map(|product| product.id),
            None => None,
        };
        if posted.product != product
            || posted.position != line.position
            || posted.withholding_code != line.withholding_code
            || posted.withholding_fraction != line.withholding_fraction
            || [
                (posted.qty, line.qty),
                (posted.unit_price, line.unit_price),
                (posted.vat_rate, line.vat_rate),
                (posted.discount, line.discount),
                (posted.net, line.net),
                (posted.vat, line.vat),
                (posted.withheld, line.withheld),
            ]
            .iter()
            .any(|(posted, issued)| posted != issued)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether this partner is that company.
async fn is_the_customer(handle: &Handle, company: &str, partner: &str) -> Result<bool> {
    Ok(identity::company_of(handle, company)
        .await?
        .partner
        .is_some_and(|own| own == partner))
}

/// A draft bill written again from its issued invoice, by the statement the
/// issue runs, so nothing of it is guessed.
async fn take_figures_of(
    handle: &Handle,
    id: &str,
    source: &str,
    company: &str,
    supplier: &str,
) -> Result<()> {
    handle
        .guarded(format!("{AS_ISSUED}{WRITTEN_WITH_THE_ISSUE}"))
        .bind("id", source.to_string())
        .bind(
            "company_bill",
            json!({ "id": id, "source": source, "company": company, "supplier": supplier }),
        )
        .run()
        .await
        .map(|_| ())
}

/// The invoice behind a bill, while it stands issued.
async fn issued(
    handle: &Handle,
    source: &str,
) -> Result<Option<xlarge_module_invoice::published::Standing>> {
    Ok(
        xlarge_module_invoice::published::intercompany_standing(handle, source)
            .await?
            .filter(|invoice| invoice.state == "issued"),
    )
}

/// At every boot: a draft bill from before bills stored figures takes them from
/// its issued invoice, when that invoice proves them: what its lines keep comes
/// to what its own books took at issue. One whose lines kept none has them keep
/// what its screen shows first, by the same proof; lines the invoice's own
/// upgrade filled are asked for it too. Left as it is: a bill whose invoice
/// proves nothing, or has no number, or is another customer's; and one that
/// cannot be written now, which posting asks again. A posted or cancelled bill
/// is never touched. Returns how many took their figures.
pub async fn take_figures(handle: &Handle) -> Result<u32> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM intercompany_bill
             WHERE state = 'draft' AND net = NONE AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<StoredBill> = response.take(0).map_err(AppError::from)?;
    let mut taken = 0;
    for bill in waiting {
        let Some(mut invoice) = issued(handle, &bill.source).await? else {
            continue;
        };
        if !is_the_customer(handle, &bill.company, &invoice.partner).await? {
            continue;
        }
        if !invoice.kept
            && xlarge_module_invoice::published::keep_figures(handle, &bill.source)
                .await
                .unwrap_or(false)
            && let Some(now) = issued(handle, &bill.source).await?
        {
            invoice = now;
        }
        if invoice.proven
            && take_figures_of(
                handle,
                &bill.id,
                &bill.source,
                &bill.company,
                &bill.supplier,
            )
            .await
            .is_ok()
        {
            taken += 1;
        }
    }
    Ok(taken)
}

/// Cancels the draft that was read. One posted or cancelled since refuses the
/// whole transaction, so the caller reads it again and is told.
const CANCELLED_WITH_THE_INVOICE: &str = "
    LET $cancelled = (UPDATE type::record('intercompany_bill', $cancelled_bill.id) SET
            state = 'cancelled', version = version + 1
        WHERE state = 'draft' RETURN VALUE id);
    IF array::len($cancelled) = 0 {
        THROW '{\"code\":\"purchase.stale\",\"field\":\"version\"}'
    };";

/// What the cancel of `source` runs: its draft bill is cancelled with it. A
/// posted bill is left as it is and the warning is the answer. No bill is
/// nothing to do.
async fn cancel_source(handle: &Handle, source: &str) -> Result<Billed> {
    let Some(found) = find_by_source(handle, source).await? else {
        return Ok(Billed::default());
    };
    Ok(match found.state.as_str() {
        "posted" => Billed {
            write: None,
            warning: Some("purchase.intercompany_posted".into()),
        },
        "draft" => Billed {
            write: Some(Written {
                statement: CANCELLED_WITH_THE_INVOICE,
                bind: "cancelled_bill",
                values: json!({ "id": found.id }),
            }),
            warning: None,
        },
        _ => Billed::default(),
    })
}
