use super::*;

pub(crate) async fn counter_customer(ctx: &Ctx, partner: &str) -> Result<()> {
    let customer = customer_named(ctx.handle(), partner).await?;
    if customer.country != "TR" || customer.e_invoice {
        return Err(AppError::new("invoice.not_earsiv").on_field("partner"));
    }
    Ok(())
}

/// An e-Archive draft for a counter sale (spec 088): the sale's customer and
/// lines, with its profile set now. A customer abroad or an e-invoice user
/// is refused; that invoice is written from its own screen, where issuing
/// chooses the profile. Pos links the sale afterwards.
pub(crate) async fn counter_draft(
    ctx: &Ctx,
    partner: &str,
    lines: Vec<crate::published::DraftLine>,
    company: &str,
) -> Result<String> {
    counter_customer(ctx, partner).await?;
    let id = crate::published::draft_in_company(
        ctx,
        crate::published::DraftInvoice {
            partner: partner.to_string(),
            note: None,
            lines,
        },
        company,
    )
    .await?;
    let (open, companies) = company::bound(ctx.handle());
    let marked = ctx
        .handle()
        .guarded(format!(
            "UPDATE type::record('invoice', $id) SET profile = 'earsiv', version = version + 1 \
             WHERE {READ_IN}"
        ))
        .bind("id", id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await;
    if let Err(err) = marked {
        if let Err(dropped) = crate::published::drop_draft(ctx, &id).await {
            tracing::warn!(kind = %dropped.code, "an e-Archive invoice draft was left");
        }
        return Err(err);
    }
    Ok(id)
}

/// A new draft by hand.
pub async fn create(ctx: &Ctx, input: NewInvoice) -> Result<Invoice> {
    create_with_id(ctx, input, ids::new_id(), None).await
}

/// A new draft under this id, of the company named: that of the record it is
/// written from. With none it is the company the person works in.
pub(crate) async fn create_with_id(
    ctx: &Ctx,
    input: NewInvoice,
    id: String,
    company: Option<&str>,
) -> Result<Invoice> {
    let handle = ctx.handle();
    let customer = customer_named(handle, &input.partner).await?;
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, input.currency.as_deref(), &base).await?;
    let days = input.payment_days.unwrap_or(0);
    if days < 0 {
        return Err(AppError::new("invoice.payment_days_below_zero").on_field("paymentDays"));
    }
    let id = write(
        ctx,
        &customer,
        &currency,
        &base,
        days,
        tidy(input.note),
        Drafted::ByHand(id, company),
    )
    .await?;
    get(handle, &id).await
}

/// Where a draft comes from: written by hand or by another module (its id, and
/// the company of the record it is written from), from a sales order (the order
/// and its salesperson), or as a return to a supplier (the supplier's invoice
/// number and day, spec 025).
pub(crate) enum Drafted<'a> {
    ByHand(String, Option<&'a str>),
    /// The order, its salesperson, and the company stored on the order.
    FromOrder(&'a str, &'a str, &'a str),
    /// The supplier's invoice number and day, and the company of the order the
    /// goods were bought on.
    Return(&'a str, &'a str, Option<&'a str>),
    /// A down-payment invoice: the order, its salesperson, and the order's
    /// company. Linked to the order, and not `invoice_of_order`.
    DownPayment(&'a str, &'a str, &'a str),
}

/// Keep the draft unwritten until it can be claimed by its payment.
pub(crate) async fn draft_down_payment<'a>(
    ctx: &'a Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
) -> Result<(String, u32, Guarded<'a>)> {
    let customer = customer_named(ctx.handle(), &order.partner).await?;
    let base = base_of(ctx).await?;
    let from = Drafted::DownPayment(&order.id, &order.salesperson, &order.company);
    let (id, values) = draft_values(ctx, &customer, &order.currency, &base, 0, None, from).await?;
    let places = file_places(order.places, &base);
    let draft = ctx
        .handle()
        .guarded(DRAFT_WRITTEN)
        .bind("invoice_draft", values);
    Ok((id, places, draft))
}

/// The down-payment invoice as it would be drafted, in memory only: what the
/// money is asked for is checked on it before anybody is charged.
pub(super) async fn unwritten_down_payment(
    ctx: &Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
    gross_minor: i64,
) -> Result<Invoice> {
    let customer = customer_named(ctx.handle(), &order.partner).await?;
    let base = base_of(ctx).await?;
    let from = Drafted::DownPayment(&order.id, &order.salesperson, &order.company);
    let (id, values) = draft_values(ctx, &customer, &order.currency, &base, 0, None, from).await?;
    let gross = xlarge_module_sales::published::money_of(gross_minor, order.places);
    let places = file_places_of(ctx.handle(), &order.currency, &base).await?;
    fits(gross, places, &crate::down::words(ctx), &order.currency)?;
    let (net, vat) = crate::down::split_signed(gross, order.vat_rate, places)?;
    let row: InvoiceRow = serde_json::from_value(serde_json::json!({
        "id": id, "state": "draft", "kind": "down_payment", "version": 1,
        "partner": customer.id, "salesOrder": order.id,
        "currency": order.currency, "baseCurrency": base, "places": values["places"],
        "writtenOn": values["today"], "dueOn": values["due"], "paymentDays": 0,
        "customerName": customer.name, "customerTaxNumber": customer.tax_number,
        "customerTaxOffice": customer.tax_office, "customerAddress": customer.address,
        "customerCity": customer.city, "customerDistrict": customer.district,
        "customerFirstName": customer.first_name,
        "customerFamilyName": customer.family_name,
        "customerCountry": customer.country,
        "customerEInvoice": customer.e_invoice,
    }))
    .map_err(|_| AppError::internal("invoice.bad_draft"))?;
    let line: LineRow = serde_json::from_value(serde_json::json!({
        "id": id, "position": 1, "lineKind": "down_payment",
        "description": crate::down::words(ctx), "qty": "1", "unitPrice": net,
        "discount": "0", "vatCode": order.vat_code, "vatRate": order.vat_rate,
        "signedGross": gross,
    }))
    .map_err(|_| AppError::internal("invoice.bad_draft"))?;
    let withheld = Decimal::ZERO;
    Ok(Invoice {
        lines: vec![Line {
            row: line,
            currency: row.currency.clone(),
            net,
            vat,
            withheld,
            gross,
        }],
        net,
        vat,
        withheld,
        gross,
        vat_by_rate: vec![VatShare {
            code: order.vat_code.clone(),
            rate: order.vat_rate,
            base: net,
            vat,
        }],
        draft: true,
        editable: false,
        correctable: false,
        issued: false,
        paid: Decimal::ZERO,
        returned: Decimal::ZERO,
        open: gross,
        credit: Decimal::ZERO,
        payment_state: "open".into(),
        payable: false,
        payments: Vec::new(),
        returns: Vec::new(),
        terms: None,
        intercompany_warning: None,
        row,
    })
}

/// The statement that writes a draft, its values read from the one bound
/// `$invoice_draft` that [`draft_values`] makes.
pub(super) const DRAFT_WRITTEN: &str =
    "IF $invoice_draft.occupies AND ($invoice_draft.order ?? NONE) != NONE {
         CREATE type::record('invoice_of_order', $invoice_draft.order) SET
             invoice = type::record('invoice', $invoice_draft.id);
     };
     CREATE type::record('invoice', $invoice_draft.id) SET
         company = type::record('company', $invoice_draft.company),
         state = 'draft', partner = type::record('partner', $invoice_draft.partner),
         sales_order = IF ($invoice_draft.order ?? NONE) = NONE THEN NONE
                       ELSE type::record('sales_order', $invoice_draft.order) END,
         currency = $invoice_draft.currency, base_currency = $invoice_draft.base,
         places = $invoice_draft.places,
         salesperson = IF ($invoice_draft.salesperson ?? NONE) = NONE THEN NONE
                       ELSE type::record('app_user', $invoice_draft.salesperson) END,
         payment_days = $invoice_draft.days, written_on = $invoice_draft.today,
         due_on = $invoice_draft.due, note = $invoice_draft.note ?? NONE,
         customer_name = $invoice_draft.name,
         customer_tax_number = $invoice_draft.tax_number ?? NONE,
         customer_tax_office = $invoice_draft.tax_office ?? NONE,
         customer_address = $invoice_draft.address ?? NONE,
         customer_city = $invoice_draft.city ?? NONE,
         customer_district = $invoice_draft.district ?? NONE,
         customer_first_name = $invoice_draft.first_name ?? NONE,
         customer_family_name = $invoice_draft.family_name ?? NONE,
         customer_country = $invoice_draft.country,
         customer_e_invoice = $invoice_draft.e_invoice,
         created_by = type::record('app_user', $invoice_draft.by),
         kind = $invoice_draft.kind,
         refers_to_number = $invoice_draft.refers_number ?? NONE,
         refers_to_date = $invoice_draft.refers_date ?? NONE;";

pub(super) async fn write(
    ctx: &Ctx,
    customer: &Customer,
    currency: &str,
    base: &str,
    days: i64,
    note: Option<String>,
    from: Drafted<'_>,
) -> Result<String> {
    let occupies = matches!(from, Drafted::FromOrder(..));
    let (id, values) = draft_values(ctx, customer, currency, base, days, note, from).await?;
    ctx.handle()
        .guarded(DRAFT_WRITTEN)
        .bind("invoice_draft", values)
        .run()
        .await
        .map_err(|err| {
            if occupies && (err.code == "db.duplicate" || err.code.contains("exists")) {
                AppError::conflict("invoice.order_has_an_invoice").on_field("order")
            } else {
                err
            }
        })?;
    Ok(id)
}

/// A draft's id and the values [`DRAFT_WRITTEN`] reads, nothing written yet.
pub(super) async fn draft_values(
    ctx: &Ctx,
    customer: &Customer,
    currency: &str,
    base: &str,
    days: i64,
    note: Option<String>,
    from: Drafted<'_>,
) -> Result<(String, serde_json::Value)> {
    let id = match &from {
        Drafted::ByHand(id, _) => id.clone(),
        _ => ids::new_id(),
    };
    let (order, asked, returning, kind, occupies) = match from {
        Drafted::ByHand(_, company) => (None, company, None, "sale", false),
        Drafted::FromOrder(order, salesperson, company) => (
            Some((order, salesperson)),
            Some(company),
            None,
            "sale",
            true,
        ),
        Drafted::Return(number, day, company) => {
            (None, company, Some((number, day)), "return", false)
        }
        Drafted::DownPayment(order, salesperson, company) => (
            Some((order, salesperson)),
            Some(company),
            None,
            "down_payment",
            false,
        ),
    };
    let today = ctx.today().to_string();
    let places = file_places_of(ctx.handle(), currency, base).await?;
    // A hand-written invoice takes the company the session is working in.
    // One drafted from an order, a down-payment invoice, and one another
    // module writes from its own record take that record's company (spec 189,
    // spec 191).
    let company = company::write_company(ctx.handle(), asked)?;
    let values = serde_json::json!({
        "id": id,
        "company": company,
        "order": order.map(|(order, _)| order),
        "salesperson": order.map(|(_, person)| person),
        "occupies": occupies,
        "partner": customer.id,
        "currency": currency,
        "base": base,
        "places": places,
        "days": days,
        "today": today,
        "due": day_after(&today, days)?,
        "note": note,
        "name": customer.name,
        "tax_number": customer.tax_number,
        "tax_office": customer.tax_office,
        "address": customer.address,
        "city": customer.city,
        "district": customer.district,
        "first_name": customer.first_name,
        "family_name": customer.family_name,
        "country": customer.country,
        "e_invoice": customer.e_invoice,
        "by": ctx.principal().user,
        "kind": kind,
        "refers_number": returning.map(|(number, _)| number),
        "refers_date": returning.map(|(_, day)| day),
    });
    Ok((id, values))
}

/// What a brought invoice is written with, once nothing refuses it.
struct Checked {
    /// None is a customer the same load would still write.
    customer: Option<Customer>,
    number: String,
    written_on: String,
    due_on: String,
    currency: String,
    places: u32,
}

/// Everything [`bring`] refuses an invoice for, asked before it writes. A
/// load's dry run asks the same through [`crate::published::check_brought`],
/// so it never accepts what the write then refuses. Writes no invoice.
async fn checked(ctx: &Ctx, input: &crate::published::BroughtInvoice) -> Result<Checked> {
    if input.lines.is_empty() {
        return Err(AppError::new("invoice.empty").on_field("lines"));
    }
    let number = shown_number(&input.number)?;
    let written_on = iso_day(&input.written_on, "writtenOn")?;
    let due_on = iso_day(&input.due_on, "dueOn")?;
    if input.paid < Decimal::ZERO || input.total < Decimal::ZERO {
        return Err(AppError::new("invoice.amount_must_be_positive").on_field("amount"));
    }
    if input.paid > Decimal::ZERO && written_on > ctx.today().to_string() {
        return Err(AppError::new("invoice.paid_in_the_future").on_field("paidOn"));
    }
    let handle = ctx.handle();
    let customer = match input.partner.as_deref() {
        Some(partner) => Some(customer_named(handle, partner).await?),
        None => {
            if let Some(kind) = input.partner_kind.as_deref() {
                customer_kind(Some(kind))?;
            }
            None
        }
    };
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, Some(&input.currency), &base).await?;
    if currency != base {
        return Err(AppError::new("invoice.needs_a_rate").on_field("rate"));
    }
    let places = places_of(handle, &currency).await?;
    number_is_free(handle, &number).await?;
    let gross = brought_gross(handle, customer.as_ref(), &input.lines, places).await?;
    if !same_money(gross, input.total, places) {
        return Err(AppError::new("invoice.lines_do_not_add_up").on_field("total"));
    }
    if input.paid > gross {
        return Err(AppError::new("invoice.pays_more_than_open").on_field("amount"));
    }
    Ok(Checked {
        customer,
        number,
        written_on,
        due_on,
        currency,
        places,
    })
}

/// Whether [`bring`] would write this invoice.
pub async fn check_brought(ctx: &Ctx, input: &crate::published::BroughtInvoice) -> Result<()> {
    checked(ctx, input).await.map(|_| ())
}

/// One number is one invoice of one company, cancelled ones included: what
/// the `invoice_number` index holds, said by name before the write meets it.
/// A row written before the company field stores no company and reads as the
/// first one, so that company also asks about a stored `NONE`.
async fn number_is_free(handle: &Handle, number: &str) -> Result<()> {
    let company = company::write_company(handle, None)?;
    let (open, allowed) = company::bound(handle);
    let filter = if company == xlarge_platform::identity::DEFAULT_COMPANY {
        "company IN [type::record('company', $company), NONE]"
    } else {
        "company = type::record('company', $company)"
    };
    let found: Vec<String> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice
             WHERE {filter} AND number = $number{READ_AND}
             LIMIT 1"
        ))
        .bind(("company", company))
        .bind(("number", number.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", allowed))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(AppError::conflict("invoice.number_taken").on_field("number"))
    }
}

/// What the lines would come to once written: the rate each would keep, then
/// the one line arithmetic an invoice is read with ([`worked_lines`]).
async fn brought_gross(
    handle: &Handle,
    customer: Option<&Customer>,
    lines: &[crate::published::BroughtLine],
    places: u32,
) -> Result<Decimal> {
    let buyer = customer.map(|found| (found.id.as_str(), found.country.as_str()));
    let codes: Vec<&str> = lines.iter().map(|line| line.vat_code.as_str()).collect();
    let rates = crate::fiscal::map_rates(handle, buyer, &codes).await?;
    let mut rows = Vec::with_capacity(lines.len());
    for (at, (line, vat)) in lines.iter().zip(rates).enumerate() {
        rows.push(LineRow {
            id: String::new(),
            position: at as i64 + 1,
            product: line.sku.clone(),
            description: line.description.clone(),
            qty: line.qty,
            unit: None,
            unit_price: line.unit_price,
            discount: Decimal::ZERO,
            vat_code: vat.code,
            vat_rate: vat.rate,
            exemption_code: None,
            exemption_reason: None,
            customs_code: None,
            withholding_code: None,
            withholding_fraction: None,
            declaration_tag: None,
            vat_formula: vat.formula,
            line_kind: "product".into(),
            signed_gross: None,
            down_payment: None,
            loyalty_discount: 0,
        });
    }
    Ok(worked_lines(handle, &rows, places)
        .await?
        .into_iter()
        .map(|(net, vat, _)| net + vat)
        .sum())
}

/// An issued invoice brought from another program (spec 164).
///
/// The number is the one it arrived with. The series is not moved, no profile
/// is chosen and `invoice.issued` is not written, so nothing here prints a
/// second file over the one the other program already made.
pub async fn bring(ctx: &Ctx, input: crate::published::BroughtInvoice) -> Result<String> {
    let Checked {
        customer,
        number,
        written_on,
        due_on,
        currency,
        places,
    } = checked(ctx, &input).await?;
    let customer = customer
        .ok_or_else(|| AppError::not_found("invoice.no_such_partner").on_field("partner"))?;
    let handle = ctx.handle();
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('invoice', $id) SET
                 company = type::record('company', $company),
                 state = 'draft', brought = true,
                 partner = type::record('partner', $partner),
                 currency = $currency, base_currency = $base, places = $places,
                 payment_days = 0, written_on = $written, due_on = $due,
                 customer_name = $name, customer_tax_number = $tax_number ?? NONE,
                 customer_tax_office = $tax_office ?? NONE,
                 customer_address = $address ?? NONE, customer_city = $city ?? NONE,
                 customer_country = $country, customer_e_invoice = $e_invoice,
                 created_by = type::record('app_user', $by), kind = 'sale';",
        )
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", customer.id.clone())
        // A brought invoice is in the workspace's own currency.
        .bind("base", currency.clone())
        .bind("currency", currency)
        .bind("places", places)
        .bind("written", written_on.clone())
        .bind("due", due_on)
        .bind("name", customer.name.clone())
        .bind("tax_number", customer.tax_number.clone())
        .bind("tax_office", customer.tax_office.clone())
        .bind("address", customer.address.clone())
        .bind("city", customer.city.clone())
        .bind("country", customer.country.clone())
        .bind("e_invoice", customer.e_invoice)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    let written = write_brought(ctx, &id, &number, &written_on, places, &input).await;
    if written.is_err() {
        discard_draft(ctx, &id).await;
    }
    written.map(|()| id)
}

async fn write_brought(
    ctx: &Ctx,
    id: &str,
    number: &str,
    written_on: &str,
    places: u32,
    input: &crate::published::BroughtInvoice,
) -> Result<()> {
    for line in &input.lines {
        add_line(
            ctx,
            NewLine {
                id: id.to_string(),
                product: line.sku.clone(),
                description: Some(line.description.clone()),
                qty: line.qty,
                unit: None,
                unit_price: line.unit_price,
                discount: None,
                vat_code: line.vat_code.clone(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let invoice = get(ctx.handle(), id).await?;
    if !same_money(invoice.gross, input.total, places) {
        return Err(AppError::new("invoice.lines_do_not_add_up").on_field("total"));
    }
    if input.paid > invoice.open {
        return Err(AppError::new("invoice.pays_more_than_open").on_field("amount"));
    }
    let mut paid = input.paid;
    if paid.scale() > places {
        paid = xlarge_platform::money::Rounding::HalfUp.apply(paid, places);
    }
    let payment = ids::new_id();
    // A brought invoice was printed by the other program, so its files name
    // no seller account of this one.
    // One statement, so a payment the database refuses rolls the issue back
    // with it. A settled invoice binds `$paid` as zero and the block does
    // not run. The body is a literal: a value joined into it would reach
    // another workspace (the tenant-boundary scan).
    let (open, companies) = company::bound(ctx.handle());
    ctx.handle()
        .guarded(format!(
            "{KEEP_FIGURES}
             UPDATE type::record('invoice', $id) SET state = 'issued', number = $number,
                 issued_on = $issued, seller_account = {{}},
                 version = version + 1
             WHERE {READ_IN};
             IF <decimal>$paid > 0dec {{
                 CREATE type::record('invoice_payment', $payment) SET
                     invoice = type::record('invoice', $id), paid_on = $paid_on,
                     amount = type::decimal($paid), method = 'other',
                     base_settled = $minor, base_cash = $minor,
                     created_by = type::record('app_user', $by);
                 UPDATE type::record('invoice', $id) SET version = version + 1
                 WHERE {READ_IN};
             }};",
        ))
        .bind("id", id.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("number", number.to_string())
        .bind("figures", figures_of(&invoice.lines))
        .bind("issued", written_on.to_string())
        .bind("payment", payment)
        .bind("paid_on", written_on.to_string())
        .bind("paid", paid.normalize().to_string())
        .bind("minor", crate::allocation::minor(paid, places)?)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    Ok(())
}

pub(super) async fn discard_draft(ctx: &Ctx, id: &str) {
    let Ok(now) = get(ctx.handle(), id).await else {
        return;
    };
    if now.row.state != "draft" {
        return;
    }
    if let Err(err) = delete_draft(
        ctx,
        At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await
    {
        tracing::warn!(kind = %err.code, "a brought-in invoice draft was left");
    }
}

/// A number another program showed, in the shape the `number` field keeps for
/// a brought invoice. A lower-case letter is refused, not rewritten: the
/// printed invoice carries it.
fn shown_number(number: &str) -> Result<String> {
    let number = number.trim();
    let capital = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit();
    let ok = (1..=40).contains(&number.len())
        && number.starts_with(capital)
        && number
            .chars()
            .all(|c| capital(c) || matches!(c, '.' | '/' | '-'));
    if ok {
        Ok(number.to_string())
    } else {
        Err(AppError::new("invoice.number_shape").on_field("number"))
    }
}

fn iso_day(text: &str, field: &str) -> Result<String> {
    let text = text.trim();
    if chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_err() {
        return Err(AppError::new("invoice.not_a_day").on_field(field));
    }
    Ok(text.to_string())
}

fn same_money(left: Decimal, right: Decimal, places: u32) -> bool {
    let mut left = left;
    let mut right = right;
    left.rescale(places);
    right.rescale(places);
    left == right
}
