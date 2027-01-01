use super::issuing::LINES_AS_THEY_ARE;
use super::*;

/// Change a draft's customer, currency, payment terms or note. A new customer
/// is taken as they are today; new terms give a new due day.
pub async fn update(ctx: &Ctx, change: InvoiceChange) -> Result<Invoice> {
    let handle = ctx.handle();
    let found = row(handle, &change.id).await?;
    stale(&found, change.version)?;
    if found.state != "draft" {
        return Err(AppError::new("invoice.frozen").on_field("state"));
    }
    sale_only(&found)?;
    let customer = match change.partner.as_deref() {
        Some(partner) => Some(customer_named(handle, partner).await?),
        None => None,
    };
    let currency = match change.currency.as_deref() {
        Some(currency) => Some(currency_named(handle, Some(currency), &found.base_currency).await?),
        None => None,
    };
    // The same currency sent again moves nothing. A new one keeps the amounts
    // that are written in the old one's minor units; a line moves no version,
    // so the lines that were read are held to themselves below.
    let currency = currency.filter(|currency| *currency != found.currency);
    let (places, rescaled, lines_seen) = match &currency {
        Some(currency) => {
            let seen = issuing::lines_as_they_are(handle, &found.id).await?;
            let places = file_places_of(handle, currency, &found.base_currency).await?;
            let lines = rescaled(&get(handle, &found.id).await?, currency, places)?;
            (Some(places), lines, Some(seen))
        }
        None => (None, Vec::new(), None),
    };
    // A person who may sign in to this workspace, by the address they sign in
    // with; an empty one clears it.
    let salesperson = match change.salesperson.as_ref().map(|given| tidy(given.clone())) {
        Some(Some(email)) => Some(Some(
            xlarge_platform::identity::get_user(handle, &email)
                .await
                .map_err(|_| {
                    AppError::not_found("invoice.no_such_person")
                        .with("email", &email)
                        .on_field("salesperson")
                })?
                .id,
        )),
        Some(None) => Some(None),
        None => None,
    };
    if change.payment_days.is_some_and(|days| days < 0) {
        return Err(AppError::new("invoice.payment_days_below_zero").on_field("paymentDays"));
    }
    let days = change.payment_days.unwrap_or(found.payment_days);
    let due = day_after(&found.written_on, days)?;
    let (open, companies) = company::bound(handle);
    // In turn with whoever writes a line to this draft by the currency it had
    // ([`onto`]): the later of the two sees the other.
    let _turn = match &currency {
        Some(_) => Some(xlarge_platform::series::hold(handle).await),
        None => None,
    };
    handle
        .guarded(format!(
            "IF ($lines_seen ?? NONE) != NONE AND ({LINES_AS_THEY_ARE}) != $lines_seen {{
                 THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}'
             }};
             LET $changed = (UPDATE type::record('invoice', $id) SET
                 partner = IF ($customer ?? NONE) = NONE THEN partner
                           ELSE type::record('partner', $customer.id) END,
                 customer_name = $customer.name ?? customer_name,
                 customer_tax_number = IF ($customer ?? NONE) = NONE THEN customer_tax_number
                                       ELSE $customer.tax_number ?? NONE END,
                 customer_tax_office = IF ($customer ?? NONE) = NONE THEN customer_tax_office
                                       ELSE $customer.tax_office ?? NONE END,
                 customer_address = IF ($customer ?? NONE) = NONE THEN customer_address
                                    ELSE $customer.address ?? NONE END,
                 customer_city = IF ($customer ?? NONE) = NONE THEN customer_city
                                 ELSE $customer.city ?? NONE END,
                 customer_district = IF ($customer ?? NONE) = NONE THEN customer_district
                                     ELSE $customer.district ?? NONE END,
                 customer_first_name = IF ($customer ?? NONE) = NONE THEN customer_first_name
                                       ELSE $customer.first_name ?? NONE END,
                 customer_family_name = IF ($customer ?? NONE) = NONE THEN customer_family_name
                                        ELSE $customer.family_name ?? NONE END,
                 customer_country = $customer.country ?? customer_country,
                 customer_e_invoice = $customer.e_invoice ?? customer_e_invoice,
                 currency = $currency ?? currency, places = $places ?? places,
                 salesperson = IF $set_salesperson = false THEN salesperson
                               ELSE IF ($salesperson ?? NONE) = NONE THEN NONE
                               ELSE type::record('app_user', $salesperson) END,
                 payment_days = $days, due_on = $due,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 registered_export = $registered_export ?? registered_export ?? false,
                 version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};
             FOR $line IN $rescaled {{
                 UPDATE type::record('invoice_line', $line.id) SET loyalty_discount = $line.loyalty;
             }};",
        ))
        .bind("id", found.id.clone())
        .bind("lines_seen", lines_seen)
        .bind("rescaled", rescaled)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("version", change.version)
        .bind(
            "customer",
            customer.map(|customer| {
                serde_json::json!({
                    "id": customer.id, "name": customer.name, "tax_number": customer.tax_number,
                    "tax_office": customer.tax_office, "address": customer.address,
                    "city": customer.city, "district": customer.district,
                    "first_name": customer.first_name, "family_name": customer.family_name,
                    "country": customer.country,
                    "e_invoice": customer.e_invoice,
                })
            }),
        )
        .bind("currency", currency)
        .bind("places", places)
        .bind("set_salesperson", salesperson.is_some())
        .bind("salesperson", salesperson.flatten())
        .bind("days", days)
        .bind("due", due)
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("registered_export", change.registered_export)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// What a line's quantity times its price stays below, so that a total can sum
/// lines. The schema holds the rule (`qty` and `unit_price` on
/// `invoice_line`); here it is asked first, so the refusal can say the limit.
pub(super) const LINE_BOUND: i64 = 1_000_000_000_000_000;

/// A line added to a draft (390): numbered after the last, a product's words
/// and unit when it names one.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<Line> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if found.state != "draft" {
        return Err(AppError::new("invoice.frozen").on_field("state"));
    }
    sale_only(&found)?;
    if found.kind == "down_payment" {
        return Err(AppError::new("invoice.down_payment_is_one_line").on_field("lines"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("invoice.quantity_must_be_positive").on_field("qty"));
    }
    if input.unit_price < Decimal::ZERO {
        return Err(AppError::new("invoice.price_below_zero").on_field("unitPrice"));
    }
    // Nothing back from the multiplication is a product past the type's range.
    if input
        .qty
        .checked_mul(input.unit_price)
        .is_none_or(|gross| gross >= Decimal::from(LINE_BOUND))
    {
        return Err(AppError::new("invoice.line_too_large")
            .with("most", LINE_BOUND)
            .on_field("qty"));
    }
    let discount = input.discount.unwrap_or(Decimal::ZERO);
    if discount < Decimal::ZERO || discount > Decimal::ONE_HUNDRED {
        return Err(AppError::new("invoice.discount_out_of_range").on_field("discount"));
    }
    let product = match tidy(input.product) {
        Some(sku) => Some(
            xlarge_module_products::published::by_sku(handle, &sku)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("invoice.no_such_product").on_field("product")
                })?,
        ),
        None => None,
    };
    let description = tidy(input.description)
        .or_else(|| {
            product
                .as_ref()
                .map(|found| format!("{} {}", found.sku, found.name))
        })
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let unit = match (tidy(input.unit), &product) {
        (Some(unit), _) => Some(unit),
        (None, Some(found)) => {
            xlarge_module_products::published::unit_code(handle, &found.id).await?
        }
        (None, None) => None,
    };
    let (vat, exemption) = if tidy(input.withholding_code.clone()).is_some() {
        (vat_named(handle, &input.vat_code).await?, None)
    } else {
        crate::fiscal::map_rate(
            handle,
            &found.partner,
            &found.customer_country,
            &input.vat_code,
        )
        .await?
    };
    let withholding = match tidy(input.withholding_code) {
        Some(code) => Some(withholding_named(handle, &code).await?),
        None => None,
    };
    let (set_formula, formula) = formula_column(vat.formula.clone());
    let id = ids::new_id();
    // A new line meets no row an issue reads, so the database alone cannot
    // tell the two apart: they take turns, and the later one sees the other.
    let turn = xlarge_platform::series::hold(handle).await;
    onto(handle, &found)
        .and(
            "LET $invoice = type::record('invoice', $invoice_id);
             LET $next = array::len(SELECT VALUE id FROM invoice_line WHERE invoice = $invoice) + 1;
             CREATE type::record('invoice_line', $id) SET invoice = $invoice, position = $next,
                 product = IF ($product ?? NONE) = NONE THEN NONE
                           ELSE type::record('product', $product) END,
                 description = $description, qty = type::decimal($qty), unit = $unit ?? NONE,
                 unit_price = type::decimal($unit_price), discount = type::decimal($discount),
                 vat_code = $vat_code, vat_rate = type::decimal($vat_rate),
                 exemption_code = $exemption ?? NONE,
                 withholding_code = $withholding_code ?? NONE,
                 withholding_fraction = IF ($withholding_fraction ?? NONE) = NONE THEN NONE
                     ELSE type::decimal($withholding_fraction) END,
                 declaration_tag = IF $set_tag THEN $tag ELSE NONE END,
                 vat_formula = IF $set_formula THEN $formula ELSE NONE END;",
        )
        .bind("invoice_id", found.id.clone())
        .bind("id", id.clone())
        .bind("product", product.map(|found| found.id))
        .bind("description", description)
        .bind("qty", input.qty.to_string())
        .bind("unit", unit)
        .bind("unit_price", input.unit_price.to_string())
        .bind("discount", discount.to_string())
        .bind("vat_code", vat.code.clone())
        .bind("vat_rate", vat.rate.to_string())
        .bind("exemption", exemption)
        .bind(
            "withholding_code",
            withholding.as_ref().map(|(code, _)| code.clone()),
        )
        .bind(
            "withholding_fraction",
            withholding
                .as_ref()
                .map(|(_, fraction)| fraction.to_string()),
        )
        .bind("set_tag", vat.declaration_tag.is_some())
        .bind("tag", vat.declaration_tag.clone().unwrap_or_default())
        .bind("set_formula", set_formula)
        .bind("formula", formula)
        .run()
        .await?;
    drop(turn);
    get(handle, &found.id)
        .await?
        .lines
        .into_iter()
        .find(|line| line.row.id == id)
        .ok_or_else(|| AppError::internal("invoice.line_not_written"))
}

/// A line taken off a draft; the rest numbered again from one (390).
pub async fn remove_line(ctx: &Ctx, line: &str) -> Result<Invoice> {
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(invoice) FROM type::record('invoice_line', $id)")
        .bind(("id", line.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let invoice: Vec<String> = response.take(0).map_err(AppError::from)?;
    let invoice = invoice
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("id"))?;
    let before = get(handle, &invoice).await?;
    sale_only(&before.row)?;
    // The mark that an advance is taken off stands as long as this draft does,
    // and nothing puts its line back: without it the invoice asks for the
    // advance twice. The whole draft can be thrown away, which frees it.
    if before
        .lines
        .iter()
        .any(|kept| kept.row.id == line.trim() && kept.row.down_payment.is_some())
    {
        return Err(AppError::new("invoice.advance_line_stays").on_field("id"));
    }
    let left: Vec<String> = before
        .lines
        .iter()
        .map(|line| line.row.id.clone())
        .filter(|id| id != line.trim())
        .collect();
    handle
        .guarded(
            "DELETE type::record('invoice_line', $line);
             FOR $at IN $left {
                 UPDATE type::record('invoice_line', $at.id) SET position = $at.position + 1000;
             };
             FOR $at IN $left {
                 UPDATE type::record('invoice_line', $at.id) SET position = $at.position;
             };",
        )
        .bind("line", line.trim().to_string())
        .bind(
            "left",
            left.iter()
                .enumerate()
                .map(|(at, id)| serde_json::json!({ "id": id, "position": at + 1 }))
                .collect::<Vec<_>>(),
        )
        .run()
        .await?;
    get(handle, &invoice).await
}

/// Release only the claims of the draft the caller checked in this transaction.
pub(crate) const DROP_DRAFT: &str = "LET $invoice = type::record('invoice', $draft_id);
     DELETE invoice_line WHERE invoice = $invoice;
     DELETE invoice_payment_line WHERE invoice = $invoice;
     DELETE invoice_down_deduction WHERE invoice = $invoice;
     DELETE invoice_down_payment WHERE invoice = $invoice;
     DELETE invoice_of_order WHERE invoice = $invoice;
     DELETE $invoice;";

/// A draft thrown away with its lines (396). An issued invoice is kept (382).
pub async fn delete_draft(ctx: &Ctx, at: At) -> Result<()> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    stale(&found, at.version)?;
    if found.state != "draft" {
        return Err(AppError::new("invoice.kept").on_field("state"));
    }
    sale_only(&found)?;
    handle
        .guarded(format!(
            "LET $draft = type::record('invoice', $draft_id);
             IF $draft.state != 'draft' OR $draft.version != $version {{
                 THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}'
             }};
             {DROP_DRAFT}"
        ))
        .bind("draft_id", &found.id)
        .bind("version", at.version)
        .run()
        .await?;
    // A bill an earlier version wrote ahead of the issue is cancelled once the
    // draft is gone (spec 189), and not before: somebody may issue it in that
    // moment, and then it is kept with its bill. A posted bill is left as it is.
    crate::intercompany::on_cancelled(ctx, &found.id)
        .await
        .map(|_| ())
}
