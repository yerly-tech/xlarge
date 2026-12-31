use super::*;

/// Weight, volume and the category code of each line's product. A line with
/// no product, or a product that is gone, is zero (spec 196).
async fn line_facts(
    handle: &Handle,
    rows: &[crate::model::LineRow],
) -> Result<Vec<crate::tax_engine::LineFacts>> {
    let mut facts = Vec::with_capacity(rows.len());
    for line in rows {
        let read = match line.product.as_deref().filter(|sku| !sku.is_empty()) {
            Some(sku) => xlarge_module_products::published::formula_facts(handle, sku).await?,
            None => xlarge_module_products::published::FormulaFacts::zero(),
        };
        facts.push(crate::tax_engine::LineFacts {
            weight: read.weight,
            volume: read.volume,
            category: read.category,
        });
    }
    Ok(facts)
}

/// A document whose policy is not today's: every line through the general
/// engine, so included prices and rounding per total stay one sum.
fn figured_by(
    rows: &[crate::model::LineRow],
    facts: &[crate::tax_engine::LineFacts],
    policy: &crate::tax_engine::Policy,
    places: u32,
) -> Result<Vec<(Decimal, Decimal, Decimal)>> {
    use crate::tax_engine::{Charge, TaxLine};
    let mut inputs = Vec::with_capacity(rows.len());
    for (line, fact) in rows.iter().zip(facts) {
        let mut charges = vec![Charge {
            code: line.vat_code.clone(),
            group: "kdv".into(),
            percent: line.vat_rate,
            per_unit: Decimal::ZERO,
            sequence: 10,
            on_taxes: false,
            slices: Vec::new(),
            formula: line.vat_formula.clone(),
        }];
        if let Some(fraction) = line
            .withholding_fraction
            .filter(|fraction| !fraction.is_zero())
        {
            charges.push(Charge {
                code: line
                    .withholding_code
                    .clone()
                    .unwrap_or_else(|| "withholding".into()),
                group: "withholding".into(),
                percent: xlarge_platform::formula::multiply(fraction, Decimal::ONE_HUNDRED)?,
                per_unit: Decimal::ZERO,
                sequence: 20,
                on_taxes: true,
                slices: Vec::new(),
                formula: None,
            });
        }
        inputs.push(TaxLine {
            qty: line.qty,
            unit_price: if line.line_kind == "down_payment" {
                line.unit_price.abs()
            } else {
                line.unit_price
            },
            discount: line.discount,
            weight: fact.weight,
            volume: fact.volume,
            category: fact.category,
            charges,
        });
    }
    Ok(crate::tax_engine::compute(&inputs, policy, places)?
        .into_iter()
        .map(|line| (line.net, line.of_group("kdv"), line.of_group("withholding")))
        .collect())
}

/// What each line comes to: its net, its VAT and the VAT the customer
/// withholds, each rounded at the currency's places (410). The workspace may
/// include the tax in the price, or round the document once, and a rate may be
/// a formula. A loyalty discount lowers a product line's net and VAT, and the
/// withholding is the fraction of the VAT that is left. This is the one line
/// arithmetic: what an issued invoice keeps on its lines, and so what its
/// `owed`, the book, a return and a price note read.
pub(crate) async fn worked_lines(
    handle: &Handle,
    rows: &[LineRow],
    places: u32,
) -> Result<Vec<(Decimal, Decimal, Decimal)>> {
    let facts = line_facts(handle, rows).await?;
    let policy = crate::tax_engine::policy(handle).await?;
    let figured = if policy.is_today() {
        None
    } else {
        Some(figured_by(rows, &facts, &policy, places)?)
    };
    let mut out = Vec::with_capacity(rows.len());
    for (at, line) in rows.iter().enumerate() {
        let (mut line_net, mut line_vat, mut line_withheld) = if line.line_kind == "down_payment" {
            let signed = line.signed_gross.unwrap_or(Decimal::ZERO);
            let (line_net, line_vat) = crate::down::split_signed(signed, line.vat_rate, places)?;
            (line_net, line_vat, Decimal::ZERO)
        } else if let Some(figured) = &figured {
            figured[at]
        } else {
            let (line_net, line_vat) = match line
                .vat_formula
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            {
                Some(formula) => crate::tax_engine::formula_line_of(
                    line.qty,
                    line.unit_price,
                    line.discount,
                    line.vat_rate,
                    formula,
                    places,
                    facts[at],
                )?,
                None => crate::tax_engine::kdv_line(
                    line.qty,
                    line.unit_price,
                    line.discount,
                    line.vat_rate,
                    places,
                )?,
            };
            let line_withheld = withheld_of(line_vat, line.withholding_fraction, places)?;
            (line_net, line_vat, line_withheld)
        };
        // A loyalty discount on a product line lowers its net and VAT in
        // proportion, the one rule the order screen uses (spec 200). A
        // down-payment deduction line already is the reduced amount and is
        // left alone. The customer withholds a fraction of the VAT the line
        // still charges, so the withholding follows the reduced VAT.
        if line.line_kind != "down_payment" && line.loyalty_discount > 0 {
            let (reduced_net, reduced_vat) = xlarge_module_sales::published::loyalty_reduction(
                line_net,
                line_vat,
                xlarge_module_sales::published::money_of(line.loyalty_discount, places),
                places,
            );
            line_net = reduced_net;
            line_vat = reduced_vat;
            line_withheld = withheld_of(line_vat, line.withholding_fraction, places)?;
        }
        out.push((line_net, line_vat, line_withheld));
    }
    Ok(out)
}

/// What the lines of an issued invoice kept when it was issued, in the
/// lines' order: none unless every line kept its net, VAT and withholding.
/// A draft keeps nothing; an invoice an older build issued keeps nothing
/// until the upgrade's backfill (`backfill_figures`) has run.
pub(crate) async fn kept_lines(
    handle: &Handle,
    invoice: &str,
    rows: &[LineRow],
    places: u32,
) -> Result<Option<Vec<(Decimal, Decimal, Decimal)>>> {
    #[derive(Deserialize, SurrealValue)]
    struct Kept {
        id: String,
        issued_net: Option<Decimal>,
        issued_vat: Option<Decimal>,
        issued_withheld: Option<Decimal>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, issued_net, issued_vat, issued_withheld
             FROM invoice_line WHERE invoice = type::record('invoice', $id)",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let kept: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    if rows.is_empty() || kept.len() != rows.len() {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(rows.len());
    for line in rows {
        let Some(found) = kept.iter().find(|kept| kept.id == line.id) else {
            return Ok(None);
        };
        match (found.issued_net, found.issued_vat, found.issued_withheld) {
            // The database keeps a decimal without its trailing noughts; the
            // invoice shows each amount at its currency's places.
            (Some(mut net), Some(mut vat), Some(mut withheld)) => {
                net.rescale(places);
                vat.rescale(places);
                withheld.rescale(places);
                out.push((net, vat, withheld));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// An invoice, its lines and what they come to: each line rounded at the
/// currency's places, the totals the sums of the rounded lines (410).
/// The workspace may instead include the tax in the price, or round the
/// document once. An empty policy keeps today's line-by-line KDV. An issued
/// invoice reads what its lines kept when it was issued, so a later change
/// of the policy, a rate or a product does not move it.
pub async fn get(handle: &Handle, id: &str) -> Result<Invoice> {
    let row = row(handle, id).await?;
    let places = u32::try_from(row.places).unwrap_or(2);
    // A projected header skips the computed totals. Keep their protection
    // for old data that predates the decimal bound, including voided rows.
    // Each child lookup is by the visible invoice's indexed record link.
    let bound = Decimal::from(editing::LINE_BOUND);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM invoice_line
             WHERE invoice = type::record('invoice', $id) ORDER BY position;
             SELECT VALUE true FROM invoice_payment
                 WHERE invoice = type::record('invoice', $id) AND math::abs(amount) >= $bound LIMIT 1;
             SELECT VALUE true FROM invoice_return_line
                 WHERE invoice = type::record('invoice', $id) AND math::abs(qty) >= $bound LIMIT 1;
             SELECT VALUE true FROM invoice_note_line
                 WHERE invoice = type::record('invoice', $id) AND math::abs(net) >= $bound LIMIT 1"
        ))
        .bind(("bound", bound))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<LineRow> = response.take(0).map_err(AppError::from)?;
    for index in 1..=3 {
        let unsafe_amount: Option<bool> = response.take(index)?;
        if unsafe_amount == Some(true) {
            return Err(AppError::new("invoice.amount_too_large").on_field("total"));
        }
    }
    if row.rounding.abs() >= bound
        || rows.iter().any(|line| {
            [
                line.qty,
                line.unit_price,
                line.discount,
                line.vat_rate,
                line.signed_gross.unwrap_or_default(),
                line.withholding_fraction.unwrap_or_default(),
            ]
            .iter()
            .any(|amount| amount.abs() >= bound)
                || line
                    .qty
                    .checked_mul(line.unit_price)
                    .is_none_or(|value| value.abs() >= bound)
        })
    {
        return Err(AppError::new("invoice.amount_too_large").on_field("total"));
    }
    let kept = if row.state == "draft" {
        None
    } else {
        kept_lines(handle, &row.id, &rows, places).await?
    };
    let figures = match kept {
        Some(kept) => kept,
        None => worked_lines(handle, &rows, places).await?,
    };
    let mut lines = Vec::with_capacity(rows.len());
    let (mut net, mut vat, mut withheld) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    let mut shares: Vec<VatShare> = Vec::new();
    for (line, (line_net, line_vat, line_withheld)) in rows.into_iter().zip(figures) {
        net += line_net;
        vat += line_vat;
        withheld += line_withheld;
        match shares.iter_mut().find(|share| share.code == line.vat_code) {
            Some(share) => {
                share.base += line_net;
                share.vat += line_vat;
            }
            None => shares.push(VatShare {
                code: line.vat_code.clone(),
                rate: line.vat_rate,
                base: line_net,
                vat: line_vat,
            }),
        }
        lines.push(Line {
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
    withheld.rescale(places);
    // The lines' gross, plus the cash-rounding plug stored at issue (spec 178).
    // Net and VAT stay the lines'. The plug is its own posting.
    let gross = net + vat + row.rounding;
    let settled = crate::collections::settled(handle, &row, places, &lines).await?;
    // A counter sale collected what the customer paid (spec 088): the gross
    // less any withholding. No payment row: a draft cannot take one, and a
    // payment would be posted again.
    let collectable = gross - withheld;
    let collected = if paid_by_counter_sale(handle, &row.id).await? {
        collectable
    } else {
        Decimal::ZERO
    };
    let worked = if row.kind == "return" {
        // A return to a supplier settles supplier payables in the ledger;
        // nothing is owed by a customer on it.
        crate::collections::Owed::of(Decimal::ZERO, Decimal::ZERO, Decimal::ZERO, places)
    } else {
        crate::collections::Owed::of(
            collectable - settled.credited + settled.debited,
            settled.paid + collected,
            settled.returned - settled.returned_withheld,
            places,
        )
    };
    Ok(Invoice {
        draft: row.state == "draft",
        editable: row.state == "draft" && row.kind == "sale",
        correctable: row.state == "draft" && matches!(row.kind.as_str(), "sale" | "down_payment"),
        issued: row.state == "issued",
        payable: row.state == "issued" && row.kind != "return" && worked.open > Decimal::ZERO,
        gross,
        net,
        vat,
        withheld,
        vat_by_rate: shares,
        lines,
        paid: worked.paid,
        returned: worked.returned,
        open: worked.open,
        credit: worked.credit,
        payment_state: worked.state.to_string(),
        payments: settled.payments,
        returns: settled.returns,
        terms: crate::terms::schedule_of(handle, &row, gross - withheld).await?,
        intercompany_warning: None,
        row,
    })
}

/// The TR payment picture, or nothing when this invoice should not draw one.
///
/// A sale or a down payment, issued, in TRY, with something still open, a
/// number, and a seller name and city. The amount is the open balance in
/// whole minor currency units. A return does not ask the customer to pay.
/// The invoice the screen reads, with the TR payment picture when there is one.
pub async fn presented(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let invoice = get(handle, id).await?;
    let mut answer =
        serde_json::to_value(&invoice).map_err(|_| AppError::internal("action.bad_output"))?;
    answer["cancellable"] = match issuing::can_cancel(handle, &invoice).await {
        Ok(()) => true,
        Err(err)
            if matches!(
                err.code.as_str(),
                "invoice.cannot_move" | "invoice.has_payments" | "invoice.has_a_price_note"
            ) =>
        {
            false
        }
        Err(err) => return Err(err),
    }
    .into();
    answer["returnable"] = crate::collections::receivable(&invoice).is_ok().into();
    answer["debitable"] = (crate::notes::sale_for_note(&invoice).is_ok()
        && invoice.lines.iter().any(crate::notes::debit_line))
    .into();
    if let Some(picture) = emv_picture(handle, &invoice).await?
        && let Some(object) = answer.as_object_mut()
    {
        object.insert("emvQr".into(), serde_json::Value::String(picture.svg));
    }
    let missing = file_lacks(handle, &invoice).await?;
    if !missing.is_empty()
        && let Some(object) = answer.as_object_mut()
    {
        object.insert("fileState".into(), crate::needs::state_of(&missing).into());
        object.insert(
            "fileMissing".into(),
            serde_json::to_value(missing).map_err(|_| AppError::internal("action.bad_output"))?,
        );
    }
    Ok(answer)
}

/// What the UBL-TR file of an invoice from before the tax authority's rules
/// lacks. One issued since was held to them, and its file is not written here.
async fn file_lacks(handle: &Handle, invoice: &Invoice) -> Result<Vec<crate::needs::Missing>> {
    let row = &invoice.row;
    if row.number.is_none() || row.file_rules.is_some() {
        return Ok(Vec::new());
    }
    let seller = crate::identity::of_invoice(handle, &row.id).await?;
    let file = crate::ubl::file(handle, invoice, &seller).await?;
    Ok(crate::needs::lacks(invoice, &seller, &file))
}

pub(crate) async fn emv_picture(
    handle: &Handle,
    invoice: &Invoice,
) -> Result<Option<crate::emv::Picture>> {
    let row = &invoice.row;
    let open = invoice.open;
    let number = row.number.as_deref().unwrap_or("");
    if row.state != "issued"
        || !matches!(row.kind.as_str(), "sale" | "down_payment")
        || number.is_empty()
    {
        return Ok(None);
    }
    let Some(kurus) = kurus_of(open, row.places) else {
        return Ok(None);
    };
    let seller = crate::identity::get(handle).await?;
    let (Some(name), Some(city)) = (seller.legal_name, seller.city) else {
        return Ok(None);
    };
    Ok(crate::emv::try_invoice(
        &row.currency,
        &name,
        &city,
        kurus,
        number,
    ))
}

/// Minor currency units, rounded half up. TRY has two places. Any other number
/// of places is not a whole-unit amount, so the page draws nothing rather than
/// a wrong one.
fn kurus_of(open: Decimal, places: i64) -> Option<i64> {
    if places != 2 || open <= Decimal::ZERO {
        return None;
    }
    let rounded = open.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    let minor = rounded.checked_mul(Decimal::from(100))?;
    if !minor.fract().is_zero() {
        return None;
    }
    minor.to_i64()
}

/// The two indexed fields the palette and the list search. A word, or the
/// start of one, is enough (spec 165): the index keeps every prefix, so a
/// fragment from the middle of a number or a name no longer finds it.
pub const SEARCH_FILTER: &str = "(number @@ $query OR customer_name @@ $query)";

/// A page of invoices, newest first, by number or customer, and by state.
///
/// `partner` is the id a YerlyBot open resolved. It is bound, never written
/// into the query text. `None` is the menu's list, about nobody (spec 150).
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: InvoiceFilter,
    partner: Option<&str>,
) -> Result<Listing<InvoiceSummary>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(partner) = partner.map(str::trim).filter(|partner| !partner.is_empty()) {
        conditions.push("partner = type::record('partner', $partner)");
        binds.push(("partner", serde_json::json!(partner)));
    }
    if page.searched().is_some() {
        conditions.push(SEARCH_FILTER);
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "invoice",
            fields: "record::id(id) AS id, number, customer_name, currency, state, profile, due_on",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &InvoiceSummary| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// Whether this invoice was written from a counter sale (spec 088).
///
/// The field is added by pos where that module is on. Only read the link.
/// A dynamic FROM would load the whole invoice, including both computed
/// totals and all their line and payment reads, even for this one field.
pub(crate) async fn paid_by_counter_sale(handle: &Handle, id: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT pos_sale FROM invoice WHERE id = type::record('invoice', $id) AND {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .is_some_and(|row| !matches!(row.get("pos_sale"), None | Some(serde_json::Value::Null))))
}

/// An invoice as a printed document: its lines and its heading.
pub async fn sheet(ctx: &Ctx, id: &str, language: Option<&str>) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let invoice = get(handle, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let mut heading = vec![
        line(
            "invoice.field.number",
            invoice.row.number.clone().unwrap_or_default(),
        ),
        line("invoice.field.customer", invoice.row.customer_name.clone()),
        line(
            "invoice.field.issued_on",
            invoice.row.issued_on.clone().unwrap_or_default(),
        ),
        line("invoice.field.due_on", invoice.row.due_on.clone()),
    ];
    if let (Some(rate), Some(day)) = (invoice.row.rate, &invoice.row.rate_day) {
        heading.push(line(
            "invoice.field.rate",
            format!("{} {} ({day})", rate.normalize(), invoice.row.currency),
        ));
    }
    let mut closing = vec![
        line(
            "invoice.field.net",
            format!("{} {}", invoice.net, invoice.row.currency),
        ),
        line(
            "invoice.field.vat",
            format!("{} {}", invoice.vat, invoice.row.currency),
        ),
    ];
    if !invoice.row.rounding.is_zero() {
        closing.push(line(
            "invoice.field.rounding",
            format!("{} {}", invoice.row.rounding, invoice.row.currency),
        ));
    }
    closing.push(line(
        "invoice.field.gross",
        format!("{} {}", invoice.gross, invoice.row.currency),
    ));
    // The printed total stays the gross. When a customer withholds VAT, the
    // page also says how much, and what is still owed, so the paper matches
    // the screen. A line with nothing withheld leaves the page as it was.
    if !invoice.withheld.is_zero() {
        closing.push(line(
            "invoice.field.withheld",
            format!("{} {}", invoice.withheld, invoice.row.currency),
        ));
        closing.push(line(
            "invoice.field.open",
            format!("{} {}", invoice.open, invoice.row.currency),
        ));
    }
    // With the workspace's own opening and closing words in the language it
    // is printed in, when it wrote any (spec 133).
    let mut printed =
        xlarge_platform::document_words::printed(handle, "invoice", language, heading, closing)
            .await?;
    // The EPC text, when this is a euro invoice with one euro account. The
    // door draws it as a QR. Absent, and the page is the one it was.
    if let Some(object) = printed.as_object_mut() {
        if let Some(text) = crate::epc::for_invoice(ctx, &invoice).await? {
            object.insert("qr".into(), serde_json::Value::String(text));
            object.insert(
                "qrLabel".into(),
                serde_json::Value::String("invoice.qr.pay".into()),
            );
        } else if let Some(picture) = emv_picture(handle, &invoice).await? {
            // The same payload the page drew as SVG. The PDF draws it again
            // with the ticket QR.
            object.insert("qr".into(), serde_json::Value::String(picture.payload));
            object.insert(
                "qrLabel".into(),
                serde_json::Value::String("invoice.qr.emv".into()),
            );
        }
    }
    Ok(serde_json::json!({ "rows": invoice.lines, "printed": printed }))
}

/// A customer's issued invoices, newest first, for their portal (spec 020).
pub async fn for_customer(handle: &Handle, partner: &str) -> Result<Vec<Invoice>> {
    #[derive(Deserialize, SurrealValue)]
    struct Id {
        id: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, created_at FROM invoice
             WHERE partner = type::record('partner', $partner) AND state = 'issued'
               AND kind != 'return'{READ_AND}
             ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<Id> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(ids.len());
    for found in ids {
        out.push(get(handle, &found.id).await?);
    }
    Ok(out)
}

/// Whether `partner` has an issued sale invoice for `sales_order`, looked up
/// directly on `invoice_sales_order` however many invoices came after it.
pub async fn has_issued_for_order(
    handle: &Handle,
    partner: &str,
    sales_order: &str,
) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(partner) FROM invoice
             WHERE sales_order = type::record('sales_order', $order)
               AND state = 'issued'
               AND (kind ?? 'sale') = 'sale'{READ_AND}"
        ))
        .bind(("order", sales_order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let partners: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(partners.iter().any(|found| found == partner))
}
