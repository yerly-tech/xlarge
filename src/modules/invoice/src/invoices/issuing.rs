use super::*;

fn ready_to_issue(found: &Invoice) -> Result<()> {
    if found.row.state != "draft" {
        return Err(AppError::new("invoice.not_a_draft").on_field("state"));
    }
    if found.row.kind != "down_payment" && found.lines.is_empty() {
        return Err(AppError::new("invoice.empty").on_field("lines"));
    }
    Ok(())
}

/// Issue a draft: its profile, its number from that profile's series, its day,
/// and for another currency the Central Bank's buying rate typed in.
/// The event an issued invoice writes, in the same transaction, for whoever
/// listens — a webhook among them (spec 023).
pub const ISSUED: &str = "invoice.issued";

/// The profile an invoice goes under: the export's for goods sold abroad and
/// for a return to a supplier there, the customer's own for an e-invoice user,
/// e-Archive for anybody else. A public body is one at home.
pub(crate) fn profile_for(
    row: &InvoiceRow,
    e_profile: &str,
    sold: Option<crate::abroad::Sold>,
) -> &'static str {
    let abroad = row.customer_country != "TR";
    if abroad && matches!(sold, None | Some(crate::abroad::Sold::Goods)) {
        "export"
    } else if row.customer_e_invoice {
        match e_profile {
            "ticari" => "ticari",
            "kamu" if !abroad => "kamu",
            _ => "efatura",
        }
    } else {
        "earsiv"
    }
}

/// The three letters the numbers of this profile begin with.
pub(crate) fn letters_of<'a>(profile: &str, identity: &'a crate::model::Identity) -> &'a str {
    match profile {
        "efatura" | "ticari" | "kamu" => &identity.efatura_letters,
        "export" => &identity.export_letters,
        _ => &identity.earsiv_letters,
    }
}

pub async fn issue(ctx: &Ctx, input: Issuing) -> Result<Invoice> {
    issue_on(ctx, input, None).await
}

/// Issue on `on` when the daily job posts a draft dated that day. None is
/// the workspace's today, which is what a person issuing by hand means.
/// The number's year is that day's year, including when the job runs late.
pub async fn issue_on(ctx: &Ctx, input: Issuing, on: Option<&str>) -> Result<Invoice> {
    issue_checked(ctx, input, on, None, std::convert::identity).await
}

/// A prepayment adds its own condition to the transaction taking the number.
pub(crate) async fn issue_checked<'a>(
    ctx: &'a Ctx,
    input: Issuing,
    on: Option<&str>,
    payment: Option<(&str, i64)>,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<Invoice> {
    let handle = ctx.handle();
    let found = get(handle, &input.id).await?;
    stale(&found.row, input.version)?;
    ready_to_issue(&found)?;
    if found.row.kind != "down_payment" {
        crate::fiscal::apply_draft(handle, &found).await?;
    }
    // From here on the draft is the one these lines are: whatever is checked
    // below is checked of them, and the number is taken only for them. Read
    // before the invoice, so a line changed between the two is seen.
    let lines_seen = lines_as_they_are(handle, &input.id).await?;
    let mut found = get(handle, &input.id).await?;
    stale(&found.row, input.version)?;
    if found.row.kind == "down_payment" || payment.is_some() {
        crate::down::check_draft(handle, &found, payment).await?;
    }
    let today = match on {
        Some(day) => {
            chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
                .map_err(|_| AppError::new("invoice.bad_post_on").on_field("postOn"))?;
            day.to_string()
        }
        None => ctx.today().to_string(),
    };
    let company = company_of(handle, &found.row.id).await?;
    let Ready {
        profile,
        sold,
        due_on,
        rate,
        rate_kind,
        rate_day,
        parties,
        exempted,
        seller_iban,
        plug,
        plug_account,
        file_rules,
    } = ready(ctx, &mut found, input.rate, &today, &company).await?;
    let seller_party = serde_json::to_value(&parties.seller)
        .map_err(|_| AppError::internal("invoice.bad_identity"))?;
    let letters = letters_of(profile, &parties.seller).to_string();
    // B's bill is asked for here and written below, with the number: a refused
    // issue leaves none, and an issued one has the bill of its own figures
    // (spec 189, ADR 0050). An ordinary customer has none. A bill B posted that
    // is not this one refuses the issue here, before the number.
    let billed = crate::intercompany::with_issue(ctx, &found, plug, &company).await?;
    let bill = billed
        .write
        .as_ref()
        .map(|write| format!("{}{}", crate::intercompany::AS_ISSUED, write.statement))
        .unwrap_or_default();
    // The first company keeps the series already printed. Another company
    // counts from one, on its own key.
    let key = company::series_key(series_of(profile), &company);
    the_series(handle, &key).await?;
    // The year of the number is the year of the issue day, read from one clock.
    let period = today[..4].to_owned();
    let take = series::taking(&key, &period, "sequence")?;
    let _one_at_a_time = series::hold(handle).await;
    resume_numbering(handle, &key, &company, &period, profile, false).await?;
    let outbox = xlarge_platform::event::statement();
    // What the sale puts on the books in the workspace's currency, stored now
    // in its whole minor units so a later run reads the same: the gross at
    // the rate, the VAT converted on its own, the net the rest, and what is
    // owed, the gross less the withheld VAT (the receivables spec, section 2).
    // Our return to a supplier is the purchase's and keeps its own formula.
    let base = if found.row.kind == "return" {
        None
    } else {
        let at = places_of(handle, &found.row.base_currency).await?;
        Some(super::at_issue(
            found.net,
            found.vat,
            found.withheld,
            plug,
            rate,
            at,
        )?)
    };
    let (open, companies) = company::bound(handle);
    let mut issuing = handle
        .guarded(format!(
            "LET $draft = (SELECT state, version FROM invoice WHERE id = type::record('invoice', $id) AND {READ_IN})[0];
             IF $draft = NONE {{
                 THROW '{{\"code\":\"invoice.no_such_invoice\",\"field\":\"id\"}}'
             }};
             -- The draft that was checked, and its lines: a line moves no
             -- version, so the lines are held to themselves.
             IF $draft.state != 'draft' OR $draft.version != $seen
                 OR ({LINES_AS_THEY_ARE}) != $lines_seen {{
                 THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}'
             }};
             {take}
             LET $number = $letters + $year + $sequence;
             FOR $line IN $exempted {{
                 UPDATE type::record('invoice_line', $line.id) SET
                     exemption_code = $line.code, exemption_reason = $line.reason,
                     customs_code = $line.customs ?? NONE;
             }};
             {KEEP_FIGURES}
             UPDATE type::record('invoice', $id) SET state = 'issued', number = $number,
                 profile = $profile, sold_abroad = $sold_abroad ?? NONE,
                 issued_on = $today, due_on = $due_on,
                 rate = IF ($rate ?? NONE) = NONE THEN NONE ELSE type::decimal($rate) END,
                 rate_kind = $rate_kind ?? NONE,
                 rate_day = $rate_day ?? NONE,
                 rounding = type::decimal($rounding),
                 rounding_account = $rounding_account ?? NONE,
                 base_net = $base_net ?? NONE, base_vat = $base_vat ?? NONE,
                 base_owed = $base_owed ?? NONE,
                 seller_account = {{ iban: $seller_iban ?? NONE }},
                 customer_tax_number = $buyer.tax_number ?? NONE,
                 customer_address = $buyer.address ?? NONE,
                 customer_city = $buyer.city ?? NONE,
                 customer_district = $buyer.district ?? NONE,
                 customer_first_name = $buyer.first_name ?? NONE,
                 customer_family_name = $buyer.family_name ?? NONE,
                 seller_party = $seller_party, seller_gln = $seller_gln ?? NONE,
                 customer_gln = $customer_gln ?? NONE,
                 file_rules = $file_rules,
                 post_refused = NONE, post_refused_params = NONE,
                 version = version + 1
             WHERE {READ_IN};
             -- The other company's bill is read from the invoice as it now is.
             {bill}
             LET $event_payload = {{
                 invoice: $id, number: $number, profile: $profile, partner: $partner,
                 customer: $customer, currency: $currency, gross: $gross, issuedOn: $today,
                 dueOn: $due_on
             }};
             {outbox};"
        ))
        .bind("id", found.row.id.clone())
        .bind("seen", input.version)
        .bind("lines_seen", lines_seen)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("letters", letters)
        .bind("year", period)
        .bind("profile", profile.to_string())
        .bind("today", today)
        .bind("rate", rate.map(|rate| rate.to_string()))
        .bind("rate_kind", rate_kind)
        .bind("rate_day", rate_day)
        .bind("exempted", exempted)
        .bind("sold_abroad", sold.map(crate::abroad::Sold::word))
        .bind(
            "buyer",
            serde_json::json!({
                "tax_number": found.row.customer_tax_number,
                "address": found.row.customer_address,
                "city": found.row.customer_city,
                "district": found.row.customer_district,
                "first_name": found.row.customer_first_name,
                "family_name": found.row.customer_family_name,
            }),
        )
        .bind("seller_party", seller_party)
        .bind("seller_gln", parties.seller_gln)
        .bind("customer_gln", parties.customer_gln)
        .bind("file_rules", file_rules)
        .bind("figures", figures_of(&found.lines))
        .bind("event_name", ISSUED)
        .bind(
            "script_depth",
            i64::from(xlarge_platform::event::script_depth()),
        )
        .bind("partner", found.row.partner.clone())
        .bind("customer", found.row.customer_name.clone())
        .bind("currency", found.row.currency.clone())
        .bind("gross", (found.gross + plug).to_string())
        .bind("rounding", plug.to_string())
        .bind("rounding_account", plug_account)
        .bind("base_net", base.map(|(net, _, _)| net))
        .bind("base_vat", base.map(|(_, vat, _)| vat))
        .bind("base_owed", base.map(|(_, _, owed)| owed))
        .bind("seller_iban", seller_iban)
        .bind("due_on", due_on);
    if let Some(write) = billed.write {
        issuing = issuing.bind(write.bind, write.values);
    }
    if let Err(refused) = check(issuing).run().await {
        // Thrown away: nobody will issue this invoice, so a bill an earlier
        // version wrote ahead of it goes too, as it does when the draft is
        // thrown away. This issue itself wrote none.
        if refused.code == "invoice.no_such_invoice" {
            crate::intercompany::on_cancelled(ctx, &found.row.id).await?;
        }
        return Err(refused);
    }
    let mut issued = get(handle, &found.row.id).await?;
    // A bill the other company had already posted stays as it posted it.
    issued.intercompany_warning = billed.warning;
    // A product's own letter, once, now that the invoice is issued (spec 178).
    // No letter, or a customer with no e-mail, leaves the issue as it is.
    crate::letters::on_issued(ctx, &issued).await?;
    Ok(issued)
}

/// Every line of the invoice `$id`, whole, as one word to compare.
pub(super) const LINES_AS_THEY_ARE: &str = "crypto::sha256(<string> (SELECT * FROM invoice_line
    WHERE invoice = type::record('invoice', $id) ORDER BY position))";

pub(super) async fn lines_as_they_are(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(format!("RETURN {LINES_AS_THEY_ARE}"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let seen: Option<String> = response.take(0).map_err(AppError::from)?;
    seen.ok_or_else(|| AppError::not_found("invoice.no_such_invoice").on_field("id"))
}

/// What an invoice is issued with, worked out before its number is taken.
struct Ready {
    profile: &'static str,
    sold: Option<crate::abroad::Sold>,
    due_on: String,
    rate: Option<Decimal>,
    rate_kind: Option<&'static str>,
    rate_day: Option<String>,
    parties: crate::identity::Kept,
    exempted: Vec<serde_json::Value>,
    seller_iban: Option<String>,
    plug: Decimal,
    plug_account: Option<String>,
    file_rules: &'static str,
}

/// Everything an invoice is refused for, asked before anything is written: the
/// last of it is the authority's rules, asked of the very file it will have. A
/// prepayment asks the same of the invoice it will need, before the money is
/// taken ([`check_down_payment`]).
async fn ready(
    ctx: &Ctx,
    found: &mut Invoice,
    typed: Option<Decimal>,
    today: &str,
    company: &str,
) -> Result<Ready> {
    let handle = ctx.handle();
    crate::needs::fill(handle, &mut found.row).await?;
    // An advance keeps the rate it was paid at, and says why it has none.
    if found.row.kind == "down_payment" {
        crate::fiscal::exempt_advance(handle, found).await?;
    }
    let fiscal = crate::identity::partner_fiscal(handle, &found.row.partner).await?;
    let abroad = found.row.customer_country != "TR";
    let sold = crate::abroad::sold(handle, found).await?;
    let profile = profile_for(&found.row, &fiscal.e_profile, sold);
    if abroad && found.lines.iter().any(|line| !line.row.vat_rate.is_zero()) {
        return Err(AppError::new("invoice.export_has_no_vat").on_field("lines"));
    }
    // A line sold abroad keeps its exemption. It does not also carry withholding
    // (spec 163). The database refuses the pair as well, when the exemption
    // is written onto a line that already names a code.
    if abroad
        && found
            .lines
            .iter()
            .any(|line| line.row.withholding_code.is_some())
    {
        return Err(AppError::new("invoice.withholding_and_exemption").on_field("withholdingCode"));
    }
    let due_on = day_after(today, found.row.payment_days)?;
    let (rate, rate_kind, rate_day) = if found.row.currency == found.row.base_currency {
        (None, None, None)
    } else if let Some(typed) = typed {
        if typed <= Decimal::ZERO {
            return Err(AppError::new("invoice.needs_a_rate").on_field("rate"));
        }
        // Six places at most (403). It is the person's rate, not the bank's.
        (
            Some(xlarge_platform::money::Rounding::HalfUp.apply(typed, 6)),
            Some("typed"),
            Some(today.to_string()),
        )
    } else {
        // None typed: the Central Bank's buying rate the daily job read for
        // the issue day, or for the last working day before it (spec 023).
        let rate_on = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
            .map_err(|_| AppError::new("invoice.bad_post_on").on_field("postOn"))?;
        let bank = bank_rate(handle, &found.row.currency, rate_on).await?;
        let bank = bank.ok_or_else(|| {
            AppError::new("invoice.needs_a_rate")
                .with("currency", &found.row.currency)
                .on_field("rate")
        })?;
        (Some(bank.rate), Some("tcmb_forex_buying"), Some(bank.day))
    };
    let identity = crate::identity::get(handle).await?;
    // A line sold abroad says why it carries no VAT, and an export's what it
    // is at the border (the product's customs code).
    if let Some(sold) = sold {
        for line in &mut found.lines {
            line.row.exemption_code = Some(sold.exemption(line.row.exemption_code.take()));
        }
    } else if abroad {
        for line in &mut found.lines {
            line.row
                .exemption_code
                .get_or_insert_with(|| crate::abroad::GOODS.into());
        }
    }
    if profile == "export" {
        for line in &mut found.lines {
            let code = match &line.row.product {
                Some(sku) => match xlarge_module_products::published::by_sku(handle, sku).await? {
                    Some(product) => {
                        xlarge_module_products::published::customs_code_of(handle, &product.id)
                            .await?
                    }
                    None => None,
                },
                None => None,
            };
            line.row.customs_code = code;
        }
    }
    // Each exemption with the list's own words for it, kept with the line.
    let exempted: Vec<serde_json::Value> = found
        .lines
        .iter()
        .filter_map(|line| {
            let code = line.row.exemption_code.as_deref()?;
            Some(serde_json::json!({
                "id": line.row.id, "code": code, "reason": crate::exemption::reason(code),
                "customs": line.row.customs_code,
            }))
        })
        .collect();
    // The seller account its e-invoice files name: the company's own account
    // in this currency, copied now and never moved.
    let seller_iban = crate::payee::ask(ctx, company, &found.row.currency).await?;
    let places = u32::try_from(found.row.places).unwrap_or(2);
    let (plug, plug_account) =
        crate::rounding::plug_for(handle, &found.row.kind, found.gross, places).await?;
    // What the file prints is what is kept and posted. A draft of an earlier
    // version may count in thousandths the file cannot say.
    if places > 2 && (profile != "earsiv" || found.row.base_currency == "TRY") {
        for line in &found.lines {
            for amount in [line.net, line.vat, line.withheld, plug] {
                fits(amount, 2, &line.row.description, &found.row.currency)?;
            }
        }
    }
    let parties = crate::identity::now_of(handle, &found.row.partner, &identity).await?;
    // The invoice as `issue_on` writes it, but for the number: this one is of
    // its series and nobody's.
    let mut issued = found.clone();
    let row = &mut issued.row;
    let year: String = today.chars().take(4).collect();
    row.number = Some(format!("{}{year}{:09}", letters_of(profile, &identity), 0));
    row.profile = Some(profile.into());
    row.sold_abroad = sold.map(|sold| sold.word().into());
    row.issued_on = Some(today.into());
    row.due_on.clone_from(&due_on);
    row.rate = rate;
    row.rate_day.clone_from(&rate_day);
    row.rounding = plug;
    row.seller_iban.clone_from(&seller_iban);
    let file_rules = crate::ubl::rules_of(crate::tax_engine::policy(handle).await?);
    row.file_rules = Some(file_rules.into());
    issued.gross += plug;
    for line in &mut issued.lines {
        line.row.exemption_reason = line
            .row
            .exemption_code
            .as_deref()
            .map(crate::exemption::reason);
    }
    crate::needs::before_issue(&issued, &parties, profile, ctx.today().date)?;
    Ok(Ready {
        profile,
        sold,
        due_on,
        rate,
        rate_kind,
        rate_day,
        parties,
        exempted,
        seller_iban,
        plug,
        plug_account,
        file_rules,
    })
}

/// Whether the invoice of this advance could be issued today. Writes nothing.
pub(crate) async fn check_down_payment(
    ctx: &Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
    gross_minor: i64,
) -> Result<()> {
    let mut unwritten = drafts::unwritten_down_payment(ctx, order, gross_minor).await?;
    let today = ctx.today().to_string();
    ready(ctx, &mut unwritten, None, &today, &order.company)
        .await
        .map(|_| ())
}

/// Opt a draft in to posting on a chosen day, or turn that off. Issued
/// invoices are frozen, so this refuses them.
pub async fn set_autopost(ctx: &Ctx, input: crate::model::Autopost) -> Result<Invoice> {
    let handle = ctx.handle();
    let found = get(handle, &input.id).await?;
    stale(&found.row, input.version)?;
    if found.row.state != "draft" {
        return Err(AppError::new("invoice.frozen").on_field("state"));
    }
    let mode = input.auto_post.trim();
    if mode != "no" && mode != "at_date" {
        return Err(AppError::new("invoice.bad_autopost").on_field("autoPost"));
    }
    let post_on = if mode == "at_date" {
        let day = input
            .post_on
            .as_deref()
            .map(str::trim)
            .filter(|day| !day.is_empty())
            .ok_or_else(|| AppError::new("invoice.autopost_needs_a_day").on_field("postOn"))?;
        chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .map_err(|_| AppError::new("invoice.bad_post_on").on_field("postOn"))?;
        // Asked today, while a person is here to fill it in: on the day itself
        // the job can only leave the draft where it is.
        crate::needs::card_of(handle, &found).await?;
        Some(day.to_string())
    } else {
        None
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "UPDATE type::record('invoice', $id) SET
                 auto_post = $auto_post, post_on = $post_on ?? NONE,
                 post_refused = NONE, post_refused_params = NONE, version = version + 1
             WHERE state = 'draft' AND {READ_IN};"
        ))
        .bind("id", found.row.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("auto_post", mode.to_string())
        .bind("post_on", post_on)
        .run()
        .await?;
    get(handle, &found.row.id).await
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DueDraft {
    id: String,
    version: i64,
    post_on: String,
}

/// Post drafts whose day has arrived, when the document and its partner both
/// opted in. A late job still dates the invoice on `post_on`. One that is
/// refused stays a draft with its reason on it, and the rest are posted. A
/// failure that is not about the draft, a database that is down among them,
/// stops the run.
pub async fn autopost_due(ctx: &Ctx) -> Result<u32> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version, post_on FROM invoice
             WHERE state = 'draft' AND (auto_post ?? 'no') = 'at_date'
               AND post_on != NONE AND post_on <= $today
               AND (partner.auto_post ?? false) = true
               AND {READ_IN}"
        ))
        .bind(("today", today))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let due: Vec<DueDraft> = response.take(0).map_err(AppError::from)?;
    let mut posted = 0u32;
    for row in due {
        let issued = issue_on(
            ctx,
            crate::model::Issuing {
                id: row.id.clone(),
                version: row.version,
                rate: None,
            },
            Some(&row.post_on),
        )
        .await;
        match issued {
            Ok(issued) => {
                if let Some(code) = issued.intercompany_warning {
                    tracing::warn!(invoice = row.id, code, "the other company's bill was left");
                }
                posted += 1;
            }
            Err(refused) if refused.status >= 500 => return Err(refused),
            Err(refused) => left(handle, &row.id, &refused).await?,
        }
    }
    Ok(posted)
}

/// Say on the draft why the daily job left it. The same reason a second day
/// writes nothing.
async fn left(handle: &Handle, id: &str, refused: &AppError) -> Result<()> {
    tracing::warn!(invoice = id, code = %refused.code, "a draft was not posted on its day");
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "UPDATE type::record('invoice', $id) SET
                 post_refused = $code, post_refused_params = $params, version = version + 1
             WHERE state = 'draft' AND {READ_IN}
               AND (post_refused != $code OR post_refused_params != $params);"
        ))
        .bind("id", id.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("code", refused.code.clone())
        .bind("params", serde_json::json!(refused.params))
        .run()
        .await
        .map(|_| ())
}

/// The longest a bulletin is taken for a later day: a long weekend with a
/// holiday beside it, when the bank publishes nothing.
const BANK_DAYS_BACK: i64 = 4;

/// The Central Bank's buying rate for `day`: the bulletin the daily job read
/// for it, or for the last day before it the bank published one — a rate a
/// person typed, or one older than a long weekend, is not taken for them.
async fn bank_rate(
    handle: &Handle,
    currency: &str,
    day: chrono::NaiveDate,
) -> Result<Option<xlarge_module_currency::published::RateOn>> {
    let found =
        xlarge_module_currency::published::rate_on(handle, currency, &day.to_string()).await?;
    Ok(found.filter(|rate| {
        rate.source == "tcmb"
            && chrono::NaiveDate::parse_from_str(&rate.day, "%Y-%m-%d")
                .is_ok_and(|on| (day - on).num_days() <= BANK_DAYS_BACK)
    }))
}

/// Credits share the original profile's count. A debit uses its own,
/// across profiles. Recover both from the printed year, even after a
/// change to the seller's three letters.
pub(crate) async fn resume_numbering(
    handle: &Handle,
    key: &str,
    company: &str,
    year: &str,
    profile: &str,
    debit: bool,
) -> Result<()> {
    let company = company::write_company(handle, Some(company))?;
    let profiles = match series_of(profile) {
        "invoice.efatura" => vec!["efatura", "ticari", "kamu"],
        "invoice.export" => vec!["export"],
        _ => vec!["earsiv"],
    };
    series::resume(handle, key, year, async {
        handle
            .conn()
            .query(
                "SELECT VALUE number FROM invoice
                   WHERE company = type::record('company', $company) AND number != NONE
                     AND !$debit AND profile IN $profiles;
                 SELECT VALUE number FROM invoice_note
                   WHERE company = type::record('company', $company)
                     AND (($debit AND direction = 'debit') OR
                          (!$debit AND direction = 'credit' AND profile IN $profiles));",
            )
            .bind(("company", company))
            .bind(("debit", debit))
            .bind(("profiles", profiles))
            .await?
            .check()
    })
    .await
}

/// An invoice's number is the law's sixteen characters (three letters, the
/// year, nine digits): the series is declared fixed, so the owner's screen
/// raises its count and never changes its padding (spec 133).
pub(crate) async fn the_series(handle: &Handle, key: &str) -> Result<()> {
    series::ensure_fixed(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: String::new(),
            padding: 9,
            reset: series::Reset::Yearly,
            show_period: false,
        },
    )
    .await
    .map(|_| ())
}

pub(super) async fn can_cancel(handle: &Handle, whole: &Invoice) -> Result<()> {
    let found = &whole.row;
    if found.state != "issued" {
        return Err(AppError::new("invoice.cannot_move").on_field("state"));
    }
    // Something paid or returned against it is voided first (spec 026). A
    // payment given back whole holds nothing and is no reason to refuse.
    if whole
        .payments
        .iter()
        .any(|payment| payment.live && !payment.held.is_zero())
        || whole.returns.iter().any(|back| back.live)
    {
        return Err(AppError::new("invoice.has_payments").on_field("state"));
    }
    // A price note already reversed this invoice's revenue (spec 178).
    if crate::notes::stands_against(handle, &found.id).await? {
        return Err(AppError::new("invoice.has_a_price_note").on_field("state"));
    }
    Ok(())
}

/// Cancel an issued invoice before it is sent, keeping its number (397, 398).
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Invoice> {
    let handle = ctx.handle();
    let whole = get(handle, &at.id).await?;
    let found = &whole.row;
    stale(found, at.version)?;
    can_cancel(handle, &whole).await?;
    let today = ctx.today().to_string();
    let standing = crate::allocation::standing(handle, &whole, None).await?;
    let differences = standing.closing_fx(
        crate::allocation::minus(0, standing.owed)?,
        crate::allocation::minus(0, standing.base)?,
        format!("cancel:{}", found.id),
        &today,
    )?;
    // The other company's draft is cancelled in this transaction: both go or
    // neither does. A posted bill stays, and the warning rides on the answer
    // (spec 189).
    let billed = crate::intercompany::with_cancel(ctx, &found.id).await?;
    let bill = billed.write.as_ref().map_or("", |write| write.statement);
    let (open, companies) = company::bound(handle);
    let mut cancelling = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('invoice', $id) SET state = 'cancelled', cancelled_on = $today,
                 settlement_fx = array::concat(settlement_fx ?? [], $differences),
                 version = version + 1 WHERE version = $seen AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};
             {bill}",
        ))
        .bind("id", found.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("today", today)
        .bind("seen", standing.version)
        .bind("differences", differences);
    if let Some(write) = billed.write {
        cancelling = cancelling.bind(write.bind, write.values);
    }
    cancelling.run().await?;
    let mut invoice = get(handle, &found.id).await?;
    invoice.intercompany_warning = billed.warning;
    Ok(invoice)
}
