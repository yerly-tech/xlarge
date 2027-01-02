use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::{event, ids, notify, series};

use crate::model::{At, LineRow, Quote, QuoteRow};

use super::{ACCEPTED, a_draft, get, label, line_row, lines_of, places_of, row};

/// Refused once the quote's last valid day has passed, in the workspace's day.
pub(super) fn still_valid(row: &QuoteRow, today: &str) -> Result<()> {
    match &row.valid_until {
        Some(until) if until.as_str() < today => Err(AppError::new("sales.quote_expired")
            .with("validUntil", until)
            .on_field("validUntil")),
        _ => Ok(()),
    }
}

/// No row came back from a move at a version: somebody else moved it first.
pub(crate) fn moved(changed: &[String]) -> Result<()> {
    if changed.is_empty() {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    Ok(())
}

pub(super) fn has_lines<T>(lines: &[T]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("sales.quote_has_no_lines"));
    }
    Ok(())
}

pub(super) fn can_request_payment(ctx: &Ctx, quote: &QuoteRow, action: &str) -> Result<()> {
    if quote.prepayment_percent.is_some() {
        if !ctx.workspace_has("payment") {
            return Err(AppError::new("sales.prepayment_unavailable")
                .with("module", "payment")
                .on_field("prepaymentPercent"));
        }
        ctx.ask_before_the_money(action, &["payment", "invoice"])?;
    }
    Ok(())
}

/// Send a draft: it has lines, and its last valid day has not passed.
pub async fn send(ctx: &Ctx, at: At) -> Result<Quote> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    a_draft(&before)?;
    can_request_payment(ctx, &before, "sales.send")?;
    let today = ctx.today().to_string();
    still_valid(&before, &today)?;
    has_lines(&lines_of(handle, std::slice::from_ref(&before.id)).await?)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('quote', $id)
             SET state = 'sent', sent_on = $today, version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", at.id.clone()))
        .bind(("version", at.version))
        .bind(("today", today))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    get(handle, &at.id).await
}

pub(super) fn a_sent_one(row: &QuoteRow) -> Result<()> {
    if row.state == "sent" {
        Ok(())
    } else {
        Err(AppError::new("sales.quote_not_sent")
            .with("state", format!("sales.quote_state.{}", row.state))
            .on_field("state"))
    }
}

/// The customer said yes. Written with the event that says so, in one
/// transaction: the laboratory opens its request from that event, so the
/// acceptance and the work it asks for cannot come apart, and a refusal there
/// never undoes the customer's yes. The owner and the managers are told.
pub async fn accept(ctx: &Ctx, at: At) -> Result<Quote> {
    let principal = ctx.principal();
    accepting(ctx, at, &principal.user.clone(), &principal.user.clone()).await
}

/// Accept a sent quote on somebody's word: `who` is what the quote records as
/// having decided it, and `by` the account the laboratory's request is opened
/// under. A person in the laboratory is both; a customer in the portal is the
/// address their code went to, and the machine opens the request (spec 018).
pub(crate) async fn accepting(ctx: &Ctx, at: At, who: &str, by: &str) -> Result<Quote> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    if before.state == "accepted" && before.prepayment_percent.is_some() {
        if crate::prepay::pending(handle, &before.id).await? {
            can_request_payment(ctx, &before, "sales.accept")?;
            resume_payment(ctx, &before.id).await;
        }
        return get(handle, &at.id).await;
    }
    a_sent_one(&before)?;
    can_request_payment(ctx, &before, "sales.accept")?;
    let today = ctx.today().to_string();
    still_valid(&before, &today)?;
    let lines = lines_of(handle, std::slice::from_ref(&before.id)).await?;
    // A panel line of three is three samples to expect.
    // An optional line that was not added is not work the laboratory opens.
    let samples: Decimal = lines
        .iter()
        .filter(|line| line.included && line.kind == "panel")
        .map(|line| line.qty)
        .sum();
    let panels: Vec<String> = lines
        .iter()
        .filter(|line| line.included)
        .filter_map(|line| line.item.clone())
        .collect();
    let quote_label = label(&before.code, before.revision);
    let company = crate::published::company_of_quote(handle, &before.id)
        .await?
        .ok_or_else(|| AppError::not_found("sales.quote_not_found"))?;
    let payload = serde_json::json!({
        "quote": before.id,
        "company": company,
        "code": quote_label,
        "partner": before.partner,
        "samples": samples,
        "panels": panels,
        "by": by,
    });
    let outbox = event::statement();
    let (open, companies) = company::bound(handle);
    let moved = if let Some(percent) = before.prepayment_percent {
        let sold_by = quote_author(handle, &before.id).await?;
        commit_prepaid(
            ctx,
            &at,
            &before,
            who,
            &sold_by,
            percent,
            &lines,
            payload,
            company.clone(),
        )
        .await?
    } else {
        let mut committed = handle
            .guarded(format!(
                "LET $moved = UPDATE type::record('quote', $id) SET
                     state = 'accepted', decided_on = $today, decided_by = $who,
                     version = version + 1
                 WHERE version = $version AND {READ_IN} RETURN VALUE record::id(id);
                 IF array::len($moved) = 1 {{ {outbox} }};
                 RETURN $moved;"
            ))
            .bind("xl_open", open)
            .bind("xl_companies", companies)
            .bind("id", at.id.clone())
            .bind("version", at.version)
            .bind("today", today)
            .bind("who", who.to_string())
            .bind("event_name", ACCEPTED)
            .bind("event_payload", payload)
            .bind("script_depth", i64::from(event::script_depth()))
            .run()
            .await?;
        committed.answer()?
    };
    if moved.is_empty() {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    let told = [Role::Owner, Role::Manager];
    // The quote is accepted by now, so a failed read tells both.
    let told = notify::roles_to_tell(handle, &company, &told)
        .await
        .unwrap_or(told.to_vec());
    for role in told {
        let mut message = notify::Message::to(notify::To::Role(role), "sales.told.quote_accepted")
            .with(serde_json::json!({ "quote": quote_label, "partner": before.partner_name }))
            .pointing_at("sales.quote")
            .in_company(company.clone());
        message.about = Some(before.id.clone());
        let told = notify::raise(handle, message).await;
        if let Err(err) = told {
            tracing::error!(
                code = err.code,
                "the managers were not told a quote was accepted"
            );
        }
    }
    if before.prepayment_percent.is_some() {
        resume_payment(ctx, &before.id).await;
    }
    get(handle, &at.id).await
}

async fn resume_payment(ctx: &Ctx, quote: &str) {
    if let Err(err) = crate::prepay::resume(ctx, quote).await {
        tracing::error!(
            code = err.code,
            quote,
            "the accepted quote's down payment is still pending"
        );
    }
}

pub(super) fn advance(gross: Decimal, places: u32, percent: i64) -> Result<i64> {
    let amount = crate::prepay::prepaid_minor(crate::prepay::minor_of(gross, places)?, percent);
    if amount <= 0 {
        return Err(AppError::new("sales.prepayment_empty").on_field("prepaymentPercent"));
    }
    Ok(amount)
}

#[allow(clippy::too_many_arguments)]
async fn commit_prepaid(
    ctx: &Ctx,
    at: &At,
    before: &QuoteRow,
    who: &str,
    sold_by: &str,
    percent: i64,
    lines: &[LineRow],
    payload: serde_json::Value,
    company: String,
) -> Result<Vec<String>> {
    let handle = ctx.handle();
    let places = places_of(handle, &before.currency).await?;
    let worked =
        crate::totals::work_out_with_discount(lines.to_vec(), places, before.loyalty_discount)?;
    let amount = advance(worked.gross, places, percent)?;
    let accepted_version = at
        .version
        .checked_add(1)
        .ok_or_else(|| AppError::conflict("sales.stale").on_field("version"))?;
    let key = crate::prepay::acceptance_key(handle, &before.id, accepted_version);
    let company = company::write_company(handle, Some(&company))?;
    let series = crate::orders::the_series(handle, &company).await?;
    let period = series::period_now(handle, &series, ctx.timezone()).await?;
    let take = series::taking(&series, &period, "code")?;
    let source = xlarge_platform::utm::of(handle, "quote", &before.id).await?;
    let has_source = source.is_some();
    let source = source.unwrap_or_default();
    let outbox = event::statement();
    let utm = xlarge_platform::utm::remember_statement();
    let (open, companies) = company::bound(handle);
    let _one_at_a_time = series::hold(handle).await;
    let mut committed = handle
        .guarded(format!(
            "LET $quote = type::record('quote', $id);
             LET $moved = UPDATE $quote SET
                 state = 'accepted', decided_on = $today, decided_by = $who,
                 version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE record::id(id);
             IF array::len($moved) = 1 {{
                 {outbox};
                 {take}
                 CREATE type::record('sales_order', $key) SET
                     company = type::record('company', $company),
                     code = $code, quote = $quote, partner = $quote.partner,
                     currency = $quote.currency, note = $quote.note,
                     loyalty_discount = $quote.loyalty_discount ?? 0,
                     prepayment_percent = $quote.prepayment_percent,
                     prepayment_state = 'due',
                     salesperson = type::record('app_user', $sold_by),
                     created_by = type::record('app_user', $sold_by);
                 LET $placed = (SELECT VALUE team FROM sales_team_on
                     WHERE kind = 'quote' AND document = $id);
                 IF array::len($placed) > 0 {{
                     UPSERT type::record('sales_team_on', ['order', $key]) SET
                         company = type::record('company', $company),
                         kind = 'order', document = $key, team = $placed[0];
                 }};
                 LET $added = SELECT VALUE record::id(line) FROM quote_line_choice
                     WHERE quote = $quote;
                 FOR $line IN (
                     SELECT * FROM quote_line WHERE quote = $quote
                       AND ((optional ?? false) = false OR record::id(id) IN $added)
                     ORDER BY position
                 ) {{
                     CREATE sales_order_line SET
                         sales_order = type::record('sales_order', $key),
                         position = $line.position, panel = $line.panel,
                         product = $line.product, variant = $line.variant,
                         description = $line.description, qty = $line.qty,
                         unit = $line.unit, unit_price = $line.unit_price,
                         discount = $line.discount, vat_code = $line.vat_code,
                         vat_rate = $line.vat_rate;
                 }};
                 IF count(SELECT id FROM sales_order_line
                     WHERE sales_order = type::record('sales_order', $key)) = 0 {{
                     THROW '{{\"code\":\"sales.nothing_to_order\"}}'
                 }};
                 CREATE type::record('sales_payment_intent', $key) SET
                     quote = $quote, order = type::record('sales_order', $key),
                     accepted_version = $accepted_version, key = $key,
                     amount_minor = $amount, currency = $quote.currency,
                     state = 'pending';
                 IF $has_source {{
                     {utm}
                 }};
             }};
             RETURN $moved;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .bind("today", ctx.today().to_string())
        .bind("who", who.to_string())
        .bind("sold_by", sold_by.to_string())
        .bind("company", company)
        .bind("key", key.clone())
        .bind("accepted_version", accepted_version)
        .bind("amount", amount)
        .bind("event_name", ACCEPTED)
        .bind("event_payload", payload)
        .bind("script_depth", i64::from(event::script_depth()))
        .bind("has_source", has_source)
        .bind("row", format!("order_{key}"))
        .bind("kind", "order")
        .bind("ref", key.clone())
        .bind("source", source.source)
        .bind("medium", source.medium)
        .bind("campaign", source.campaign)
        .run()
        .await?;
    committed.answer()
}

/// The account that wrote the quote, which becomes the order's salesperson.
async fn quote_author(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(created_by) FROM ONLY type::record('quote', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found
        .filter(|id| !id.is_empty())
        .ok_or_else(|| AppError::not_found("sales.no_such_person").on_field("salesperson"))
}

/// The customer said no.
pub async fn reject(ctx: &Ctx, at: At) -> Result<Quote> {
    let who = ctx.principal().user.clone();
    rejecting(ctx, at, &who).await
}

/// Reject a sent quote on somebody's word, recorded as `who`.
pub(crate) async fn rejecting(ctx: &Ctx, at: At, who: &str) -> Result<Quote> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    a_sent_one(&before)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('quote', $id)
             SET state = 'rejected', decided_on = $today, decided_by = $who,
                 version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", at.id.clone()))
        .bind(("version", at.version))
        .bind(("today", ctx.today().to_string()))
        .bind(("who", who.to_string()))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    get(handle, &at.id).await
}

/// A new revision of a sent or rejected quote: the same number with the next
/// revision count, its lines copied, as a draft. A sent quote it replaces can
/// no longer be accepted (superseded); an accepted one is not revised, because
/// its work has been opened.
pub async fn revise(ctx: &Ctx, at: At) -> Result<Quote> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    if !["sent", "rejected"].contains(&before.state.as_str()) {
        return Err(AppError::new("sales.quote_not_revisable")
            .with("state", format!("sales.quote_state.{}", before.state))
            .on_field("state"));
    }
    let company = crate::wall::quote_company(handle, &at.id).await?;
    let company = company::write_company(handle, Some(&company))?;
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $old = type::record('quote', $from);
             IF $old.version != $version {{ THROW '{{\"code\":\"sales.stale\",\"field\":\"version\"}}' }};
             LET $revisions = SELECT VALUE revision FROM quote
                 WHERE code = $old.code AND {READ_IN};
             LET $revision = IF array::len($revisions) = 0 THEN 1 ELSE math::max($revisions) + 1 END;
             IF $old.state = 'sent' {{
                 UPDATE type::record('quote', $from) SET
                     state = 'superseded', version = version + 1;
             }};
             CREATE type::record('quote', $id) SET
                 company = $old.company ?? type::record('company', 'the'),
                 code = $old.code, revision = $revision, partner = $old.partner,
                 currency = $old.currency, valid_until = $old.valid_until, note = $old.note,
                 loyalty_discount = $old.loyalty_discount ?? 0,
                 prepayment_percent = $old.prepayment_percent,
                 created_by = type::record('app_user', $by);
             LET $placed = (SELECT VALUE team FROM sales_team_on WHERE kind = 'quote' AND document = $from);
             IF array::len($placed) > 0 {{
                 UPSERT type::record('sales_team_on', ['quote', $id]) SET
                     company = $old.company ?? type::record('company', 'the'),
                     kind = 'quote', document = $id, team = $placed[0];
             }};
             FOR $line IN (SELECT * FROM quote_line WHERE quote = $old ORDER BY position) {{
                 CREATE quote_line SET
                     quote = type::record('quote', $id), position = $line.position,
                     panel = $line.panel, product = $line.product, variant = $line.variant,
                     description = $line.description, qty = $line.qty, unit = $line.unit,
                     unit_price = $line.unit_price, discount = $line.discount,
                     vat_code = $line.vat_code, vat_rate = $line.vat_rate,
                     optional = $line.optional ?? false;
             }};
             FOR $choice IN (
                 SELECT line.position AS position, added_by
                 FROM quote_line_choice WHERE quote = $old
             ) {{
                 CREATE quote_line_choice SET
                     line = (SELECT VALUE id FROM quote_line
                             WHERE quote = type::record('quote', $id)
                               AND position = $choice.position ORDER BY id LIMIT 1)[0],
                     quote = type::record('quote', $id),
                     added_by = $choice.added_by;
             }};",
        ))
        .bind("company", company)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("from", at.id.clone())
        .bind("version", at.version)
        .bind("id", id.clone())
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &id).await
}

/// Record that an optional line was added. The priced row is not updated, so a
/// sent quote stays what was sent; the choice is what puts the line in the
/// total. A second add of the same line changes nothing.
pub async fn include_line(ctx: &Ctx, at: At) -> Result<Quote> {
    let handle = ctx.handle();
    let line = line_row(handle, &at.id).await?;
    if line.version != at.version {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    let quote = row(handle, &line.quote).await?;
    if !matches!(quote.state.as_str(), "draft" | "sent") {
        return Err(AppError::new("sales.quote_not_open")
            .with("state", format!("sales.quote_state.{}", quote.state))
            .on_field("state"));
    }
    if !line.optional {
        return Err(AppError::new("sales.line_not_optional").on_field("line"));
    }
    choose_line(handle, &line.id, &quote.id, &ctx.principal().user).await?;
    get(handle, &quote.id).await
}

/// The choice row for one optional line. Already there is a success: adding
/// it twice does not write a second row and does not move the line's version.
pub(crate) async fn choose_line(
    handle: &Handle,
    line: &str,
    quote: &str,
    added_by: &str,
) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM quote_line_choice
             WHERE line = type::record('quote_line', $line)",
        )
        .bind(("line", line.to_string()))
        .await
        .map_err(AppError::from)?;
    let existing: Vec<String> = response.take(0).map_err(AppError::from)?;
    if !existing.is_empty() {
        return Ok(());
    }
    handle
        .conn()
        .query(
            "CREATE quote_line_choice SET
                 line = type::record('quote_line', $line),
                 quote = type::record('quote', $quote),
                 added_by = $by",
        )
        .bind(("line", line.to_string()))
        .bind(("quote", quote.to_string()))
        .bind(("by", added_by.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}
