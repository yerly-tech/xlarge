//! A price note linked to an issued sale (spec 178): a credit, which lowers
//! the amount, or a debit, which raises it.
//!
//! Not a goods return: each line is a net amount plus VAT at the original
//! line's rate. There is no quantity, so stock does not move. Each credit
//! is limited to the line net left after live returns and earlier credits.
//! The rounded invoice gross remains a second limit. Debits have no cap
//! and do not enlarge either limit. Credits reverse revenue, output
//! VAT and withholding. A debit adds them. The customer owes the gross
//! less any VAT withheld.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::{ids, series};

use crate::allocation::{Credits, Ending, KEEP_CLOSINGS, Returned, words};
use crate::collections::THROUGH_INVOICE;

/// One amount on the note, naming a line of the original invoice by its position.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewNoteLine {
    pub position: i64,
    pub net: Decimal,
}

/// A price note: the original invoice, the amounts, and a remark.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewNote {
    /// The sale. A screen opened on that sale sends `id` instead.
    #[serde(default)]
    pub invoice: String,
    /// The screen's record, when `invoice` was not named.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub lines: Vec<NewNoteLine>,
    #[serde(default)]
    pub note: Option<String>,
    /// The day a debit note is dated. Empty is the workspace's today.
    /// A credit note ignores it. The invoice screen sends `issuedOn`.
    #[serde(default, alias = "issuedOn")]
    pub day: Option<String>,
    /// A credit note this debit is about. Empty means the sale itself.
    #[serde(default)]
    pub credit_note: Option<String>,
}

/// One stored amount. No quantity: UBL writes a quantity only because the
/// file format requires one, and that write is not this row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct NoteLine {
    pub id: String,
    pub position: i64,
    pub description: String,
    pub product: Option<String>,
    pub vat_code: String,
    pub vat_rate: Decimal,
    pub exemption_code: Option<String>,
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
    #[serde(default)]
    pub exemption_reason: Option<String>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub withheld: Decimal,
}

/// The note as a person reads it, with the totals of its rounded lines.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub invoice: String,
    pub direction: String,
    pub number: String,
    pub profile: String,
    pub issued_on: String,
    pub note: Option<String>,
    /// The credit note this debit names. Absent on a credit, and on a debit
    /// about the sale itself.
    #[serde(default)]
    pub origin_note: Option<String>,
    pub partner: String,
    pub currency: String,
    pub base_currency: String,
    pub rate: Option<Decimal>,
    pub customer_name: String,
    /// The customer's number and whole address, and a person's two names, when
    /// it was issued. On a note from before they are its invoice's.
    #[serde(default)]
    pub customer_tax_number: Option<String>,
    #[serde(default)]
    pub customer_address: Option<String>,
    #[serde(default)]
    pub customer_city: Option<String>,
    #[serde(default)]
    pub customer_district: Option<String>,
    #[serde(default)]
    pub customer_first_name: Option<String>,
    #[serde(default)]
    pub customer_family_name: Option<String>,
    /// The invoice's own: a note on a sale abroad is one abroad.
    pub customer_country: String,
    /// Which rules its e-invoice file was written to. None on a note issued
    /// before: that one keeps its old file.
    #[serde(default)]
    pub file_rules: Option<String>,
    /// Whether its lines keep the VAT they said. Those of a note issued before
    /// schema 43 do not, and its file adds them up as it did then.
    #[serde(default, skip_serializing)]
    pub keeps_vat: bool,
    /// The seller as it was when the note was issued. None on one from before.
    #[serde(default, skip_serializing)]
    pub seller: Option<crate::model::Identity>,
    pub lines: Vec<NoteLine>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub withheld: Decimal,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct NoteRow {
    id: String,
    invoice: String,
    direction: String,
    number: String,
    profile: String,
    issued_on: String,
    note: Option<String>,
    origin_note: Option<String>,
    partner: String,
    currency: String,
    base_currency: String,
    rate: Option<Decimal>,
    customer_name: String,
    customer_tax_number: Option<String>,
    customer_address: Option<String>,
    customer_city: Option<String>,
    customer_district: Option<String>,
    customer_first_name: Option<String>,
    customer_family_name: Option<String>,
    customer_country: String,
    file_rules: Option<String>,
    seller_party: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct LineRow {
    id: String,
    position: i64,
    description: String,
    product: Option<String>,
    vat_code: String,
    vat_rate: Decimal,
    exemption_code: Option<String>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    exemption_reason: Option<String>,
    net: Decimal,
}

const FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, direction, number, \
     profile, issued_on, note, \
     IF origin_note = NONE THEN NONE ELSE record::id(origin_note) END AS origin_note, \
     record::id(partner) AS partner, \
     invoice.currency AS currency, invoice.base_currency AS base_currency, invoice.rate AS rate, \
     invoice.customer_name AS customer_name, \
     IF seller_party = NONE THEN invoice.customer_tax_number ELSE customer_tax_number END \
         AS customer_tax_number, \
     IF seller_party = NONE THEN invoice.customer_address ELSE customer_address END \
         AS customer_address, \
     IF seller_party = NONE THEN invoice.customer_city ELSE customer_city END AS customer_city, \
     customer_district, customer_first_name, \
     customer_family_name, invoice.customer_country AS customer_country, file_rules, \
     seller_party";

const LINE_FIELDS: &str = "record::id(id) AS id, net, vat, withheld, line.position AS position, \
     line.description AS description, \
     IF line.product = NONE THEN NONE ELSE line.product.sku END AS product, \
     line.vat_code AS vat_code, line.vat_rate AS vat_rate, \
     line.exemption_code AS exemption_code, line.exemption_reason AS exemption_reason";

/// One amount of a price note, priced the way the line it adjusts was: the
/// net, and VAT at the original rate, each half up at the invoice's places —
/// the sum `fn::money_line_gross` does with quantity 1 and no discount. A
/// line whose VAT is a formula charged its own share of VAT on its net, so
/// the note's VAT is that share of the note's net (`kept`: the net and VAT
/// the line kept when it was issued). The database's `owed` prices it the
/// same way, in the same order.
pub(crate) fn priced(
    net: Decimal,
    vat_rate: Decimal,
    formula: Option<&str>,
    kept: Option<(Decimal, Decimal)>,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    let by_formula = formula.is_some_and(|text| !text.trim().is_empty());
    match kept {
        Some((line_net, line_vat)) if by_formula && !line_net.is_zero() => {
            let mut rounded = xlarge_platform::money::Rounding::HalfUp.apply(net, places);
            rounded.rescale(places);
            let vat = crate::collections::part_of(net, line_vat, line_net, places)?;
            Ok((rounded, vat))
        }
        _ => crate::tax_engine::kdv_line(Decimal::ONE, net, Decimal::ZERO, vat_rate, places),
    }
}

/// One note amount against an invoice line as `invoices::get` worked it out.
pub(crate) fn amounts(
    net: Decimal,
    line: &crate::model::Line,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    priced(
        net,
        line.row.vat_rate,
        line.row.vat_formula.as_deref(),
        Some((line.net, line.vat)),
        places,
    )
}

/// The VAT and withholding a price credit takes, from the running total its
/// line shares with the customer's returns (`Credits::taxes_of`). A net past
/// what the line has left is refused.
pub(crate) fn credit_taxes(
    credits: &Credits,
    invoice: &Returned,
    line: &crate::model::Line,
    net: Decimal,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    within_line(credits, line, net, places)?;
    let left = credits
        .unpriced(invoice)
        .max(Decimal::ZERO)
        .trunc_with_scale(places);
    within(net, left, "invoice.credit_exceeds_invoice_net")?;
    credits.taxes_of(invoice, line, net, false, places)
}

pub(crate) fn within_line(
    credits: &Credits,
    line: &crate::model::Line,
    net: Decimal,
    places: u32,
) -> Result<()> {
    let line_left = credits
        .net_left(line)
        .max(Decimal::ZERO)
        .trunc_with_scale(places);
    within(net, line_left, "invoice.credit_exceeds_line")
        .map_err(|err| err.with("position", line.row.position.to_string()))
}

fn within(net: Decimal, left: Decimal, code: &str) -> Result<()> {
    if net <= left {
        return Ok(());
    }
    Err(AppError::new(code)
        .with("left", left.normalize().to_string())
        .on_field("net"))
}

/// One price note of an invoice as what it settles is worked out: its net and
/// VAT priced as `get` prices them, and the lira stored when it was issued
/// (none on a note an older build issued).
#[derive(Debug, Clone)]
pub(crate) struct Noted {
    pub id: String,
    pub version: Option<i64>,
    pub lines: Vec<(String, Returned)>,
    /// Whether it was issued before schema 43 kept what a note takes of a line.
    pub older: bool,
    pub base_vat: Option<i64>,
    pub direction: String,
    pub net: Decimal,
    pub vat: Decimal,
    pub withheld: Decimal,
    pub base_withheld: Option<i64>,
    /// A credit note's part of the receivable, in the workspace's minor units.
    pub base_settled: Option<i64>,
    /// A debit note's gross, converted on its own.
    pub base_gross: Option<i64>,
}

/// Every price note of one invoice. `lines` are the invoice's own.
pub(crate) async fn of_invoice(
    handle: &Handle,
    invoice: &str,
    places: u32,
    lines: &[crate::model::Line],
) -> Result<Vec<Noted>> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        direction: String,
        base_vat: Option<i64>,
        base_settled: Option<i64>,
        base_gross: Option<i64>,
        base_withheld: Option<i64>,
    }
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        allocation_version: Option<i64>,
        document: String,
        vat: Option<Decimal>,
        withheld: Option<Decimal>,
        net: Decimal,
        line: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, direction, base_vat, base_settled, base_gross, base_withheld FROM invoice_note
                 WHERE invoice = type::record('invoice', $id) ORDER BY number;
             SELECT record::id(document) AS document, net, vat, withheld, record::id(line) AS line,
                    allocation_version, line.position AS position
                 FROM invoice_note_line WHERE invoice = type::record('invoice', $id) ORDER BY position;",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<Head> = response.take(0).map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(1).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(heads.len());
    for head in heads {
        let (mut parts, mut older) = (Vec::new(), false);
        let mut version = None;
        let (mut net, mut vat, mut withheld) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
        for row in rows.iter().filter(|row| row.document == head.id) {
            let line = lines
                .iter()
                .find(|line| line.row.id == row.line)
                .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
            let (line_net, line_vat) = amounts(row.net, line, places)?;
            version = row.allocation_version;
            older |= row.vat.is_none();
            let line_vat = row.vat.unwrap_or(line_vat);
            parts.push((
                row.line.clone(),
                Returned {
                    net: line_net,
                    vat: line_vat,
                    withheld: row.withheld.unwrap_or_default(),
                },
            ));
            net += line_net;
            vat += line_vat;
            withheld += row.withheld.unwrap_or_default();
        }
        net.rescale(places);
        vat.rescale(places);
        out.push(Noted {
            id: head.id,
            version,
            lines: parts,
            older,
            base_vat: head.base_vat,
            direction: head.direction,
            net,
            vat,
            withheld,
            base_withheld: head.base_withheld,
            base_settled: head.base_settled,
            base_gross: head.base_gross,
        });
    }
    Ok(out)
}

/// Whether a price note stands against this invoice.
pub(crate) async fn stands_against(handle: &Handle, invoice: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM invoice_note
             WHERE invoice = type::record('invoice', $id) ORDER BY id LIMIT 1",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// Every price note of the companies this request sees, oldest number first.
/// The posting run reads these.
pub(crate) async fn all_ids(handle: &Handle) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice_note WHERE {THROUGH_INVOICE} ORDER BY number"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Price notes issued on the days from `from` through `to`, both counted, of
/// the companies this request sees.
pub(crate) async fn issued_between(handle: &Handle, from: &str, to: &str) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice_note
             WHERE issued_on >= $from AND issued_on <= $to AND {THROUGH_INVOICE}
             ORDER BY number"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("from", from.to_string()))
        .bind(("to", to.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One note, its lines and what they come to.
pub async fn get(handle: &Handle, id: &str) -> Result<Note> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('invoice_note', $id);
             SELECT {LINE_FIELDS} FROM invoice_note_line
             WHERE document = type::record('invoice_note', $id) ORDER BY position"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<NoteRow> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("invoice.no_such_invoice").on_field("id"))?;
    let lines: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    let invoice = crate::invoices::get(handle, &row.invoice).await?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    assemble(row, lines, &invoice.lines, places)
}

fn assemble(
    row: NoteRow,
    lines: Vec<LineRow>,
    sources: &[crate::model::Line],
    places: u32,
) -> Result<Note> {
    let mut out = Vec::with_capacity(lines.len());
    let (mut net, mut vat, mut withheld) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    let keeps_vat = lines.iter().all(|line| line.vat.is_some());
    // Schema 43 is the first to store line VAT. Earlier notes must still
    // reconstruct it at the original precision, including on a reprint.
    let places = if keeps_vat {
        crate::invoices::file_places(places, &row.base_currency)
    } else {
        places
    };
    for line in lines {
        let source = sources
            .iter()
            .find(|source| source.row.position == line.position)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (line_net, line_vat) = amounts(line.net, source, places)?;
        let mut line_vat = line.vat.unwrap_or(line_vat);
        line_vat.rescale(places);
        net += line_net;
        vat += line_vat;
        // A missing amount means this note predates withholding. Never
        // infer a tax for it from the sale it references.
        let mut held = line.withheld.unwrap_or_default();
        held.rescale(places);
        withheld += held;
        out.push(NoteLine {
            withheld: held,
            withholding_code: line.withheld.and(source.row.withholding_code.clone()),
            withholding_fraction: line.withheld.and(source.row.withholding_fraction),
            id: line.id,
            position: line.position,
            description: line.description,
            product: line.product,
            vat_code: line.vat_code,
            vat_rate: line.vat_rate,
            exemption_code: line.exemption_code,
            exemption_reason: line.exemption_reason,
            net: line_net,
            vat: line_vat,
            gross: line_net + line_vat,
        });
    }
    net.rescale(places);
    vat.rescale(places);
    withheld.rescale(places);
    let rate = crate::invoices::exchange_rate(&row.currency, &row.base_currency, row.rate);
    Ok(Note {
        withheld,
        id: row.id,
        invoice: row.invoice,
        direction: row.direction,
        number: row.number,
        profile: row.profile,
        issued_on: row.issued_on,
        note: row.note,
        origin_note: row.origin_note,
        partner: row.partner,
        currency: row.currency,
        base_currency: row.base_currency,
        rate,
        customer_name: row.customer_name,
        customer_tax_number: row.customer_tax_number,
        customer_address: row.customer_address,
        customer_city: row.customer_city,
        customer_district: row.customer_district,
        customer_first_name: row.customer_first_name,
        customer_family_name: row.customer_family_name,
        customer_country: row.customer_country,
        file_rules: row.file_rules,
        keeps_vat,
        seller: row
            .seller_party
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| AppError::internal("invoice.bad_identity"))?,
        lines: out,
        net,
        vat,
        gross: net + vat,
    })
}

/// One line as it is stored: the invoice line, and what the note takes of it.
struct Prepared {
    id: String,
    net: String,
    vat: String,
    withheld: String,
}

/// The two writes. The direction is a literal this file wrote: a caller's
/// word never chooses it. `{take}` is the series statement, vouched beside
/// this file; the heads and the line write are this file's own constants.
const CREDIT_HEAD: &str = "
    LET $number = $letters + $year + $sequence;
    CREATE type::record('invoice_note', $id) SET
        invoice = type::record('invoice', $invoice),
        partner = type::record('partner', $partner),
        direction = 'credit', number = $number, profile = $profile,
        company = type::record('company', $company),
        issued_on = $today, note = $note ?? NONE,
        base_settled = $base_settled ?? NONE, base_vat = $base_vat ?? NONE,
        base_withheld = $base_withheld,
        customer_district = $district ?? NONE, customer_first_name = $first_name ?? NONE,
        customer_family_name = $family_name ?? NONE, file_rules = $file_rules,
        customer_tax_number = $tax_number ?? NONE, customer_address = $address ?? NONE,
        customer_city = $city ?? NONE, seller_party = $seller_party,
        created_by = type::record('app_user', $by);";
const DEBIT_HEAD: &str = "
    LET $number = $letters + $year + $sequence;
    CREATE type::record('invoice_note', $id) SET
        invoice = type::record('invoice', $invoice),
        partner = type::record('partner', $partner),
        direction = 'debit', number = $number, profile = $profile,
        company = type::record('company', $company),
        issued_on = $on, note = $note ?? NONE,
        base_gross = $base_gross ?? NONE, base_vat = $base_vat ?? NONE,
        base_withheld = $base_withheld,
        customer_district = $district ?? NONE, customer_first_name = $first_name ?? NONE,
        customer_family_name = $family_name ?? NONE, file_rules = $file_rules,
        customer_tax_number = $tax_number ?? NONE, customer_address = $address ?? NONE,
        customer_city = $city ?? NONE, seller_party = $seller_party,
        created_by = type::record('app_user', $by);";
const DEBIT_WITH_ORIGIN: &str = "
    LET $number = $letters + $year + $sequence;
    CREATE type::record('invoice_note', $id) SET
        invoice = type::record('invoice', $invoice),
        partner = type::record('partner', $partner),
        direction = 'debit', number = $number, profile = $profile,
        company = type::record('company', $company),
        issued_on = $on, note = $note ?? NONE,
        origin_note = type::record('invoice_note', $origin),
        base_gross = $base_gross ?? NONE, base_vat = $base_vat ?? NONE,
        base_withheld = $base_withheld,
        customer_district = $district ?? NONE, customer_first_name = $first_name ?? NONE,
        customer_family_name = $family_name ?? NONE, file_rules = $file_rules,
        customer_tax_number = $tax_number ?? NONE, customer_address = $address ?? NONE,
        customer_city = $city ?? NONE, seller_party = $seller_party,
        created_by = type::record('app_user', $by);";
const NOTE_LINES: &str = "
    FOR $line IN $lines {
        CREATE invoice_note_line SET
            document = type::record('invoice_note', $id),
            invoice = type::record('invoice', $invoice),
            line = type::record('invoice_line', $line.id),
            allocation_version = $seen,
            net = type::decimal($line.net), vat = type::decimal($line.vat), withheld = type::decimal($line.withheld);
    };";

/// Issue a price credit note against an issued sale. The number comes from
/// the original invoice's series, in the same transaction as the rows, and
/// only after the amount is known to fit.
pub async fn credit_note(ctx: &Ctx, input: NewNote) -> Result<Note> {
    issue_note(ctx, input, false).await
}

/// Issue a price debit note against an issued sale: a price difference or
/// late interest. The lines are amounts, as on a credit note. There is no
/// cap — a debit raises the invoice — and it does not raise the credit cap.
pub async fn debit_note(ctx: &Ctx, input: NewNote) -> Result<Note> {
    issue_note(ctx, input, true).await
}

fn named_day(day: &str) -> bool {
    day.len() == 10
        && day.as_bytes()[4] == b'-'
        && day.as_bytes()[7] == b'-'
        && day
            .chars()
            .enumerate()
            .all(|(at, c)| at == 4 || at == 7 || c.is_ascii_digit())
        && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()
}

fn invoice_named(input: &NewNote) -> String {
    let named = input.invoice.trim();
    if !named.is_empty() {
        return named.to_string();
    }
    input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or("")
        .to_string()
}

pub(crate) fn sale_for_note(invoice: &crate::model::Invoice) -> Result<()> {
    if !invoice.issued || invoice.row.number.is_none() {
        return Err(AppError::new("invoice.not_issued").on_field("invoice"));
    }
    if invoice.row.kind != "sale" {
        return Err(AppError::new("invoice.note_on_a_sale").on_field("invoice"));
    }
    Ok(())
}

pub(crate) fn debit_line(line: &crate::model::Line) -> bool {
    line.row.line_kind != "down_payment" && line.net > Decimal::ZERO
}

async fn issue_note(ctx: &Ctx, input: NewNote, debit: bool) -> Result<Note> {
    let handle = ctx.handle();
    let invoice_id = invoice_named(&input);
    if invoice_id.is_empty() {
        return Err(AppError::new("field.required").on_field("invoice"));
    }
    let invoice = crate::invoices::get(handle, &invoice_id).await?;
    sale_for_note(&invoice)?;
    let invoice_places = u32::try_from(invoice.row.places).unwrap_or(2);
    let places = crate::invoices::file_places(invoice_places, &invoice.row.base_currency);
    // A debit form names the day and the reason. The lines are the sale's,
    // unless the caller already named amounts.
    let mut copied: Vec<NewNoteLine> = if debit && input.lines.is_empty() {
        invoice
            .lines
            .iter()
            .filter(|line| debit_line(line))
            .map(|line| NewNoteLine {
                position: line.row.position,
                net: Rounding::HalfUp.apply(line.net, places),
            })
            .collect()
    } else {
        input.lines
    };
    copied.sort_by_key(|line| line.position);
    if copied.is_empty() {
        return Err(AppError::new("invoice.note_needs_a_line").on_field("lines"));
    }
    let id = ids::new_id();
    let mut standing = crate::allocation::standing(handle, &invoice, None).await?;
    let sources = crate::allocation::reversible(&invoice.lines, invoice_places)?;
    let mut prepared = Vec::with_capacity(copied.len());
    let mut lines = Vec::with_capacity(copied.len());
    let mut seen = std::collections::BTreeSet::new();
    let mut adding = Returned::default();
    // What stays of the lines the note ends, each counted before the next line
    // is worked out.
    let mut stay = Vec::new();
    let whole = Returned::whole(&invoice);
    let mut checked = Vec::with_capacity(copied.len());
    for line in &copied {
        if !seen.insert(line.position) {
            return Err(AppError::new("invoice.note_line_twice").on_field("position"));
        }
        if line.net <= Decimal::ZERO {
            return Err(AppError::new("invoice.amount_must_be_positive").on_field("net"));
        }
        if line.net.scale() > places && line.net.normalize().scale() > places {
            return Err(AppError::new("invoice.amount_places")
                .with("places", places.to_string())
                .on_field("net"));
        }
        let original = if debit { &invoice.lines } else { &sources }
            .iter()
            .find(|found| found.row.position == line.position)
            .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("position"))?;
        if !debit {
            within_line(&standing.credits, original, line.net, places)?;
        }
        checked.push((line, original));
    }
    let mut closings = if debit {
        Vec::new()
    } else {
        standing.reserve(
            &whole,
            &sources,
            &copied,
            &id,
            &ctx.today().to_string(),
            words(ctx.language(), &invoice, &standing.credits),
        )?
    };
    let mut credits = standing.credits.clone();
    // Closing a fraction of a cent on one line must leave room for
    // the other lines of this same credit.
    if !debit {
        for (line, original) in &checked {
            credits.reserve_net(original, line.net);
        }
    }
    for (at, (line, original)) in checked.into_iter().enumerate() {
        let mut net = line.net;
        net.rescale(places);
        let (mut vat, mut held) = if debit {
            let (_, vat) = amounts(net, original, places)?;
            (
                vat,
                crate::invoices::withheld_of(vat, original.row.withholding_fraction, places)?,
            )
        } else {
            credits.reserve_net(original, Decimal::ZERO);
            credit_taxes(&credits, &whole, original, net, places)?
        };
        vat.rescale(places);
        held.rescale(places);
        let took = Returned {
            net,
            vat,
            withheld: held,
        };
        if !debit {
            credits.add_credit(&original.row.id, &took, places);
            credits.priced.add(&took);
            let more = at + 1 < copied.len();
            if let Some(left) = credits.stays(&whole, &sources, original, more, invoice_places)? {
                credits.close(&original.row.id, &left);
                stay.push((original, left));
            }
        }
        adding.add(&took);
        prepared.push(Prepared {
            id: original.row.id.clone(),
            net: net.to_string(),
            vat: vat.to_string(),
            withheld: held.to_string(),
        });
        lines.push(NoteLine {
            id: original.row.id.clone(),
            position: original.row.position,
            description: original.row.description.clone(),
            product: original.row.product.clone(),
            vat_code: original.row.vat_code.clone(),
            vat_rate: original.row.vat_rate,
            exemption_code: original.row.exemption_code.clone(),
            exemption_reason: original.row.exemption_reason.clone(),
            withholding_code: original.row.withholding_code.clone(),
            withholding_fraction: original.row.withholding_fraction,
            net,
            vat,
            gross: net + vat,
            withheld: held,
        });
    }
    let took = adding.clone();
    let Returned {
        net,
        vat: mut adding_vat,
        mut withheld,
    } = adding;
    let mut adding = net + adding_vat;
    adding.rescale(places);
    adding_vat.rescale(places);
    withheld.rescale(places);
    // What the note comes to in the workspace's currency, at the invoice's
    // rate, VAT and withholding converted separately. A debit adds what
    // is owed. A credit takes its share of 120, the last cent of the invoice
    // taking the last kurus (the receivables spec, section 3).
    let (base_vat, base_withheld) = if debit {
        (standing.convert(adding_vat)?, standing.convert(withheld)?)
    } else {
        standing.credit_taxes(adding_vat, withheld)?
    };
    let payable = crate::allocation::minor(adding - withheld, invoice_places)?;
    let (base_settled, base_gross) = if debit {
        (None, Some(standing.convert(adding)?))
    } else {
        (Some(standing.takes(payable)?), None)
    };
    // A negative cash-rounding plug can make the invoice's gross limit
    // tighter than the sum of the individual lines. The differences the notes
    // close count with them. VAT past the invoice's own does not: the document
    // that ends its line gives it back.
    if !debit {
        let mut priced = standing.credits.priced.clone();
        priced.add(&took);
        for (_, left) in &stay {
            priced.add(left);
        }
        if priced.net + priced.vat.min(invoice.vat) > invoice.gross {
            return Err(AppError::new("invoice.credit_exceeds_invoice").on_field("net"));
        }
    }
    let profile = invoice
        .row
        .profile
        .clone()
        .filter(|profile| !profile.is_empty())
        .unwrap_or_else(|| "earsiv".to_string());
    let on = if debit {
        match input
            .day
            .as_deref()
            .map(str::trim)
            .filter(|day| !day.is_empty())
        {
            Some(day) if named_day(day) => day.to_string(),
            Some(_) => return Err(AppError::new("invoice.bad_post_on").on_field("day")),
            None => ctx.today().to_string(),
        }
    } else {
        ctx.today().to_string()
    };
    let origin = match input
        .credit_note
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(named) if debit => {
            let found = match get(handle, named).await {
                Ok(found) => found,
                Err(err) if err.code == "invoice.no_such_invoice" => {
                    return Err(
                        AppError::new("invoice.debit_needs_a_credit").on_field("creditNote")
                    );
                }
                Err(err) => return Err(err),
            };
            if found.direction != "credit" || found.invoice != invoice.row.id {
                return Err(AppError::new("invoice.debit_needs_a_credit").on_field("creditNote"));
            }
            Some(found.id)
        }
        Some(_) => {
            return Err(AppError::new("invoice.debit_needs_a_credit").on_field("creditNote"));
        }
        None => None,
    };
    let identity = crate::identity::get(handle).await?;
    // What the invoice has no copy of comes from the customer as they are now.
    let mut buyer = invoice.row.clone();
    crate::needs::fill(handle, &mut buyer).await?;
    let seller_party =
        serde_json::to_value(&identity).map_err(|_| AppError::internal("invoice.bad_identity"))?;
    let company = crate::invoices::company_of(handle, &invoice.row.id).await?;
    // A debit note counts on its own series (`invoice.debit`, prefix DBT),
    // in the year of the day the person chose. A credit note still takes the
    // next number of the invoice's own series (spec 196).
    let (letters, key, period) = if debit {
        (
            String::from("DBT"),
            company::series_key("invoice.debit", &company),
            on.chars().take(4).collect::<String>(),
        )
    } else {
        (
            crate::invoices::letters_of(&profile, &identity).to_string(),
            company::series_key(crate::invoices::series_of(&profile), &company),
            series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone()),
        )
    };
    // The note as it is about to be written, held to the authority's rules
    // before it takes a number: this one is of its series and nobody's.
    let year: String = period.chars().take(4).collect();
    let about_to_be = Note {
        id: id.clone(),
        invoice: invoice.row.id.clone(),
        direction: if debit { "debit" } else { "credit" }.into(),
        number: format!("{letters}{year}{:09}", 0),
        profile: profile.clone(),
        issued_on: on.clone(),
        note: crate::invoices::tidy(input.note.clone()),
        origin_note: origin.clone(),
        partner: invoice.row.partner.clone(),
        currency: invoice.row.currency.clone(),
        base_currency: invoice.row.base_currency.clone(),
        rate: invoice.row.rate,
        customer_name: invoice.row.customer_name.clone(),
        customer_tax_number: buyer.customer_tax_number.clone(),
        customer_address: buyer.customer_address.clone(),
        customer_city: buyer.customer_city.clone(),
        customer_district: buyer.customer_district.clone(),
        customer_first_name: buyer.customer_first_name.clone(),
        customer_family_name: buyer.customer_family_name.clone(),
        customer_country: invoice.row.customer_country.clone(),
        file_rules: Some(crate::ubl::RULES.into()),
        keeps_vat: true,
        seller: None,
        net: adding - adding_vat,
        vat: adding_vat,
        gross: adding,
        withheld,
        lines,
    };
    crate::needs::for_note(&about_to_be, &invoice, &identity, ctx.today().date)?;
    crate::invoices::the_series(handle, &key).await?;
    let take = series::taking(&key, &period, "sequence")?;
    let _one_at_a_time = series::hold(handle).await;
    let differences = match base_gross {
        Some(gross) => standing.closing_fx(
            payable,
            crate::allocation::minus(gross, base_withheld)?,
            format!("note:{id}"),
            &on,
        )?,
        None => Vec::new(),
    };
    closings.extend(match base_settled {
        Some(settled) => standing.closings(
            &took,
            settled,
            (base_vat, base_withheld),
            stay,
            &Ending {
                document: format!("note:{id}"),
                day: on.clone(),
                profile: if invoice.row.customer_country != "TR" {
                    "credit.price.abroad"
                } else {
                    "credit.price"
                },
                words: words(ctx.language(), &invoice, &credits),
            },
            invoice_places,
        )?,
        None => Vec::new(),
    });
    let lines: Vec<serde_json::Value> = prepared
        .iter()
        .map(|line| {
            serde_json::json!({
                "id": line.id, "net": line.net, "vat": line.vat, "withheld": line.withheld
            })
        })
        .collect();
    // The invoice's version moves only from the one what the note settles was
    // worked out at ($seen): a payment or a note recorded in between refuses
    // this one as stale. It moves first, so that refusal comes before the
    // number is taken and before any cap is asked of what was read.
    let head = match (debit, origin.is_some()) {
        (true, true) => DEBIT_WITH_ORIGIN,
        (true, false) => DEBIT_HEAD,
        (false, _) => CREDIT_HEAD,
    };
    let written = handle.guarded(format!(
        "LET $moved = (UPDATE type::record('invoice', $invoice) SET version = version + 1,
             settlement_fx = array::concat(settlement_fx ?? [], $differences),
             {KEEP_CLOSINGS}
             WHERE version = $seen AND {READ_IN} RETURN VALUE id);
         IF array::len($moved) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};
         {take}"
    ))
    .and(head)
    .and(NOTE_LINES);
    let (open, companies) = company::bound(handle);
    written
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("seen", standing.version)
        .bind("differences", differences)
        .bind("closings", closings)
        .bind("base_settled", base_settled)
        .bind("base_gross", base_gross)
        .bind("base_vat", base_vat)
        .bind("base_withheld", base_withheld)
        .bind("id", id.clone())
        .bind("letters", letters)
        .bind("year", period.chars().take(4).collect::<String>())
        .bind("invoice", invoice.row.id.clone())
        .bind("partner", invoice.row.partner.clone())
        .bind("profile", profile)
        .bind("company", company)
        .bind("today", ctx.today().to_string())
        .bind("on", on)
        .bind("origin", origin)
        .bind("note", crate::invoices::tidy(input.note))
        .bind("seller_party", seller_party)
        .bind("tax_number", buyer.customer_tax_number)
        .bind("address", buyer.customer_address)
        .bind("city", buyer.customer_city)
        .bind("district", buyer.customer_district)
        .bind("first_name", buyer.customer_first_name)
        .bind("family_name", buyer.customer_family_name)
        .bind("file_rules", crate::ubl::RULES)
        .bind("by", ctx.principal().user.clone())
        .bind("lines", lines)
        .run()
        .await?;
    get(handle, &id).await
}
