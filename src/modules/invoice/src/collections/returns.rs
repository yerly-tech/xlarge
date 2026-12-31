use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::allocation::{Credits, Ending, KEEP_CLOSINGS, Returned, words};
use crate::invoices::tidy;
use crate::model::{
    Line, NewReturn, NewReturnLine, Return, ReturnLine, ReturnLineRow, ReturnRow, Returnable,
    Voiding,
};

use super::{RETURN_FIELDS, THROUGH_INVOICE, day, part_of, returned_part};

const RETURN_LINE_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     line.position AS position, line.description AS description, qty, line.unit AS unit, \
     line.unit_price AS unit_price, line.discount AS discount, line.vat_code AS vat_code, \
     line.vat_rate AS vat_rate, net AS allocated_net, vat AS allocated_vat, withheld AS allocated_withheld";

/// The series each of the workspace's own return documents is numbered from.
fn series_of(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "expense_voucher" => Some(("invoice.expense_voucher", "GP-")),
        "return_form" => Some(("invoice.return_form", "IAF-")),
        _ => None,
    }
}

// ─────────────────────────── returns ───────────────────────────

/// A return's head, when its invoice is one of this request's companies'.
/// Another company's is answered as one that is not there.
async fn return_row(handle: &Handle, id: &str) -> Result<ReturnRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RETURN_FIELDS} FROM type::record('invoice_return', $id)
             WHERE {THROUGH_INVOICE}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ReturnRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("invoice.no_such_return").on_field("id"))
}

/// A return, its lines and what they come to, and the invoice's lines with
/// how much of each may still come back.
pub async fn get_return(handle: &Handle, id: &str) -> Result<Return> {
    #[derive(Deserialize, SurrealValue)]
    struct Back {
        position: i64,
        qty: Decimal,
    }
    let row = return_row(handle, id).await?;
    let invoice = crate::invoices::get(handle, &row.invoice).await?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RETURN_LINE_FIELDS} FROM invoice_return_line
                 WHERE document = type::record('invoice_return', $id) ORDER BY position;
             SELECT line.position AS position, qty FROM invoice_return_line
                 WHERE invoice = type::record('invoice', $invoice) AND document.voided_at = NONE;"
        ))
        .bind(("id", row.id.clone()))
        .bind(("invoice", row.invoice.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReturnLineRow> = response.take(0).map_err(AppError::from)?;
    let back: Vec<Back> = response.take(1).map_err(AppError::from)?;
    let (mut net, mut vat) = (Decimal::ZERO, Decimal::ZERO);
    let mut lines = Vec::with_capacity(rows.len());
    for line in rows {
        // Priced as the part of the line it reverses: an included price, a
        // formula tax and a loyalty discount come back as they were billed.
        let source = invoice
            .lines
            .iter()
            .find(|source| source.row.position == line.position)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (line_net, line_vat, line_withheld) = returned_part(source, line.qty, places)?;
        let line_net = line.allocated_net.unwrap_or(line_net);
        let line_vat = line.allocated_vat.unwrap_or(line_vat);
        let line_withheld = line.allocated_withheld.unwrap_or(line_withheld);
        net += line_net;
        vat += line_vat;
        lines.push(ReturnLine {
            row: line,
            currency: row.currency.clone(),
            net: line_net,
            vat: line_vat,
            withheld: line_withheld,
            gross: line_net + line_vat,
        });
    }
    net.rescale(places);
    vat.rescale(places);
    let invoice_lines = invoice
        .lines
        .iter()
        .map(|line| {
            let returned: Decimal = back
                .iter()
                .filter(|came| came.position == line.row.position)
                .map(|came| came.qty)
                .sum();
            Returnable {
                position: line.row.position,
                description: line.row.description.clone(),
                unit: line.row.unit.clone(),
                invoiced: line.row.qty,
                returned,
                left: (line.row.qty - returned).max(Decimal::ZERO),
            }
        })
        .collect();
    Ok(Return {
        printable: row.document_kind != "return_invoice",
        row,
        lines,
        invoice_lines,
        gross: net + vat,
        net,
        vat,
    })
}

/// A return recorded against an issued invoice, with its document: the
/// customer's own return invoice, once per customer, or the workspace's
/// expense voucher or return form, numbered from its series.
pub async fn start_return(ctx: &Ctx, input: NewReturn) -> Result<Return> {
    let handle = ctx.handle();
    let invoice = crate::invoices::get(handle, &input.id).await?;
    super::receivable(&invoice)?;
    let kind = input.document_kind.trim().to_string();
    let document_on = day(&input.document_on, "documentOn")?;
    if document_on > ctx.today().to_string() {
        return Err(AppError::new("invoice.returned_in_the_future").on_field("documentOn"));
    }
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    let body = format!(
        "CREATE type::record('invoice_return', $id) SET
                    invoice = type::record('invoice', $invoice),
                    partner = type::record('partner', $partner), kind = $kind, number = $number,
                    document_on = $document_on, note = $note ?? NONE,
                    created_by = type::record('app_user', $by);
                UPDATE type::record('invoice', $invoice) SET version = version + 1 WHERE {READ_IN};"
    );
    let _one_at_a_time = series::hold(handle).await;
    let statement = match (kind.as_str(), series_of(&kind)) {
        ("return_invoice", _) => {
            let given = tidy(input.document_number)
                .map(|number| number.to_ascii_uppercase())
                .ok_or_else(|| AppError::new("field.required").on_field("documentNumber"))?;
            let valid = given.len() == 16
                && given[..3].chars().all(|c| c.is_ascii_alphanumeric())
                && given[3..].chars().all(|c| c.is_ascii_digit());
            if !valid {
                return Err(
                    AppError::new("invoice.not_an_invoice_number").on_field("documentNumber")
                );
            }
            handle
                .guarded(format!("LET $number = $given; {body}"))
                .bind("given", given)
        }
        (_, Some((key, prefix))) => {
            series::ensure(
                handle,
                series::NewSeries {
                    key: key.into(),
                    prefix: prefix.into(),
                    padding: 4,
                    reset: series::Reset::Yearly,
                    show_period: true,
                },
            )
            .await?;
            let period = document_on[..4].to_owned();
            series::resume(handle, key, &period, async {
                handle
                    .conn()
                    .query("SELECT VALUE number FROM invoice_return WHERE kind = $kind")
                    .bind(("kind", kind.clone()))
                    .await?
                    .check()
            })
            .await?;
            let take = series::taking(key, &period, "number")?;
            handle.guarded(format!("{take} {body}"))
        }
        _ => return Err(AppError::new("invoice.no_such_document_kind").on_field("documentKind")),
    };
    statement
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id.clone())
        .bind("invoice", invoice.row.id.clone())
        .bind("partner", invoice.row.partner.clone())
        .bind("kind", kind)
        .bind("document_on", document_on)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get_return(handle, &id).await
}

/// What a quantity of a line takes back. The net is that part of the line's
/// own. Its taxes come from the running total the line shares with its price
/// credits (`Credits::taxes_of`). A rounded quantity share can miss the last
/// cent in either direction, and a price credit can finish the line before all
/// the goods come back, so the last goods take the rest of the net.
pub(crate) fn return_taxes(
    credits: &Credits,
    invoice: &Returned,
    line: &Line,
    qty: Decimal,
    last_goods: bool,
    places: u32,
) -> Result<Returned> {
    let left = credits.left(invoice, line).net;
    let net = if last_goods {
        left
    } else {
        part_of(line.net, qty, line.row.qty, places)?
            .max(Decimal::ZERO)
            .min(left)
    };
    let (vat, withheld) = credits.taxes_of(invoice, line, net, last_goods, places)?;
    Ok(Returned { net, vat, withheld })
}

/// One invoice line, or part of it, on a return that stands: never more than
/// was invoiced, less what came back already.
pub async fn add_return_line(ctx: &Ctx, input: NewReturnLine) -> Result<ReturnLine> {
    let handle = ctx.handle();
    // The invoice, and so its version, is read before the return's lines: a
    // line another caller adds to this return meanwhile moves that version,
    // and this one is refused as stale, never working out what the return
    // takes off 120 from lines that leave that one out.
    let head = return_row(handle, &input.id).await?;
    let invoice = crate::invoices::get(handle, &head.invoice).await?;
    let found = get_return(handle, &input.id).await?;
    let turn = crate::meet::read(&found.row.id).await;
    if !found.row.live {
        return Err(AppError::new("invoice.already_voided").on_field("id"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("invoice.quantity_must_be_positive").on_field("qty"));
    }
    let line = found
        .invoice_lines
        .iter()
        .find(|line| line.position == input.position)
        .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("position"))?;
    if input.qty > line.left {
        return Err(AppError::new("invoice.returns_more_than_invoiced")
            .with("left", line.left.normalize().to_string())
            .on_field("qty"));
    }
    if found
        .lines
        .iter()
        .any(|back| back.row.position == input.position)
    {
        return Err(AppError::conflict("invoice.line_already_returned").on_field("position"));
    }
    // What the whole return now takes off the receivable in the workspace's
    // currency, worked out again with the line: its share of what the invoice
    // put on 120, its VAT and withholding converted on its own (the
    // receivables spec, section 3).
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let sources = crate::allocation::reversible(&invoice.lines, places)?;
    let source = sources
        .iter()
        .find(|line| line.row.position == input.position)
        .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("position"))?;
    let standing = crate::allocation::standing(handle, &invoice, Some(&found.row.id)).await?;
    // This return's other rows, which `standing` leaves out.
    let mut whole = Returned::default();
    let mut credits = standing.credits.clone();
    for back in &found.lines {
        let took = Returned {
            net: back.net,
            vat: back.vat,
            withheld: back.withheld,
        };
        whole.add(&took);
        if let Some(line) = sources
            .iter()
            .find(|line| line.row.position == back.row.position)
        {
            credits.add(&line.row.id, &took);
            let old = back.row.allocated_net.is_none().then_some(&took);
            credits.came_back(&line.row.id, back.row.qty, old);
        }
    }
    let charged = Returned::whole(&invoice);
    let took = return_taxes(
        &credits,
        &charged,
        source,
        input.qty,
        input.qty == line.left,
        places,
    )?;
    whole.add(&took);
    credits.add(&source.row.id, &took);
    credits.came_back(&source.row.id, input.qty, None);
    let stay = credits
        .stays(&charged, &sources, source, false, places)?
        .map(|left| (source, left));
    let (base_vat, base_withheld) = standing.credit_taxes(whole.vat, whole.withheld)?;
    let base_settled = standing.takes(crate::allocation::minor(
        whole.net + whole.vat - whole.withheld,
        places,
    )?)?;
    let closings = standing.closings(
        &whole,
        base_settled,
        (base_vat, base_withheld),
        stay.into_iter().collect(),
        &Ending {
            document: format!("return:{}", found.row.id),
            // The day its own entry has.
            day: found.row.document_on.clone(),
            profile: if found.row.document_kind == "return_invoice" {
                "return.invoice"
            } else {
                "return.slip"
            },
            words: words(ctx.language(), &invoice, &credits),
        },
        places,
    )?;
    let (open, companies) = company::bound(handle);
    let written = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('invoice', $invoice) SET version = version + 1,
                 {KEEP_CLOSINGS}
                 WHERE version = $seen AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};
             LET $line = (SELECT VALUE id FROM invoice_line
                          WHERE invoice = type::record('invoice', $invoice)
                            AND position = $position)[0];
             CREATE type::record('invoice_return_line', $part) SET document = type::record('invoice_return', $id),
                 invoice = type::record('invoice', $invoice), line = $line,
                 allocation_version = $seen, qty = type::decimal($qty), net = type::decimal($net),
                 vat = type::decimal($vat), withheld = type::decimal($withheld);
             UPDATE type::record('invoice_return', $id) SET base_settled = $base_settled,
                 base_vat = $base_vat, base_withheld = $base_withheld
                 WHERE {THROUGH_INVOICE};",
        ))
        .bind("part", ids::new_id())
        .bind("seen", standing.version)
        .bind("closings", closings)
        .bind("base_settled", base_settled)
        .bind("net", took.net.to_string())
        .bind("vat", took.vat.to_string())
        .bind("withheld", took.withheld.to_string())
        .bind("base_vat", base_vat)
        .bind("base_withheld", base_withheld)
        .bind("id", found.row.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("invoice", found.row.invoice.clone())
        .bind("position", input.position)
        .bind("qty", input.qty.normalize().to_string())
        .run()
        .await;
    crate::meet::wrote(turn);
    written?;
    get_return(handle, &found.row.id)
        .await?
        .lines
        .into_iter()
        .find(|back| back.row.position == input.position)
        .ok_or_else(|| AppError::internal("invoice.line_not_written"))
}

/// A return that was a mistake stops counting; the row stays.
pub async fn void_return(ctx: &Ctx, input: Voiding) -> Result<Return> {
    let handle = ctx.handle();
    let found = return_row(handle, &input.id).await?;
    // Same wall as a payment: the read above refuses before the write. The
    // statement below is the second wall, so a void that cannot see the
    // invoice fails on its first line and commits nothing.
    let invoice = crate::invoices::get(handle, &found.invoice).await?;
    if found.version != input.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    if !found.live {
        return Err(AppError::new("invoice.already_voided").on_field("voidReason"));
    }
    let reason = tidy(input.void_reason)
        .ok_or_else(|| AppError::new("invoice.void_needs_a_reason").on_field("voidReason"))?;
    let mut standing = crate::allocation::standing(handle, &invoice, Some(&found.id)).await?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let sources = crate::allocation::reversible(&invoice.lines, places)?;
    let words = xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "invoice.adjusts_return_after_void",
        &[("number", invoice.row.number.as_deref().unwrap_or_default())],
    );
    let closings = standing.reopen(&found.id, &sources, &ctx.today().to_string(), words)?;
    let differences = standing.closing_fx(
        0,
        0,
        format!("void_return:{}", found.id),
        &ctx.today().to_string(),
    )?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $voided = (UPDATE type::record('invoice_return', $id) SET voided_at = time::now(),
                 voided_by = type::record('app_user', $by), void_reason = $reason,
                 version = version + 1
                 WHERE {THROUGH_INVOICE} RETURN VALUE id);
             IF array::len($voided) = 0 {{ THROW '{{\"code\":\"invoice.no_such_return\",\"field\":\"id\"}}' }};
             LET $moved = (UPDATE type::record('invoice', $invoice) SET version = version + 1,
                 settlement_fx = array::concat(settlement_fx ?? [], $differences),
                 {KEEP_CLOSINGS}
                 WHERE version = $seen AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};",
        ))
        .bind("id", found.id.clone())
        .bind("seen", standing.version)
        .bind("differences", differences)
        .bind("closings", closings)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("invoice", found.invoice.clone())
        .bind("by", ctx.principal().user.clone())
        .bind("reason", reason)
        .run()
        .await?;
    get_return(handle, &found.id).await
}

/// The workspace's own return document as a printed page.
pub async fn return_sheet(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let found = get_return(handle, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let heading = vec![
        line(
            "invoice.field.document_number",
            found.row.document_number.clone(),
        ),
        line("invoice.field.document_on", found.row.document_on.clone()),
        line("invoice.field.customer", found.row.customer_name.clone()),
        line(
            "invoice.field.number",
            found.row.invoice_number.clone().unwrap_or_default(),
        ),
    ];
    let closing = vec![
        line(
            "invoice.field.net",
            format!("{} {}", found.net, found.row.currency),
        ),
        line(
            "invoice.field.vat",
            format!("{} {}", found.vat, found.row.currency),
        ),
        line(
            "invoice.field.gross",
            format!("{} {}", found.gross, found.row.currency),
        ),
    ];
    Ok(serde_json::json!({
        "rows": found.lines,
        "printed": { "heading": heading, "closing": closing },
    }))
}
