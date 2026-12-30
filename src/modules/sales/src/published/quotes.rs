//! Quote views and actions exposed through sales' published door:
//! customer portal reading and decisions, drafting, sending, payment, and words.

use rust_decimal::Decimal;
use serde::Serialize;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::PricedLine;

/// The company an accepted quote belongs to, for the laboratory request it opens.
pub async fn company_of_quote(handle: &Handle, id: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM type::record('quote', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// A quote as its customer sees it in the portal (spec 018): never a draft
/// (docs/invariants.md 858), and only that customer's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteForCustomer {
    pub id: String,
    /// `TKF-2026-0001`, or `TKF-2026-0001 R1` for a revision.
    pub label: String,
    /// `sent`, `accepted`, `rejected` or `superseded`.
    pub state: String,
    pub currency: String,
    pub sent_on: Option<String>,
    pub valid_until: Option<String>,
    pub decided_on: Option<String>,
    pub note: Option<String>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub lines: Vec<crate::model::Line>,
    /// Sent, and still valid today: the customer may decide it.
    pub open: bool,
    pub version: i64,
}

fn for_customer(quote: crate::model::Quote, today: &str) -> QuoteForCustomer {
    let open = quote.row.state == "sent"
        && quote
            .row
            .valid_until
            .as_deref()
            .is_none_or(|until| until >= today);
    QuoteForCustomer {
        id: quote.row.id,
        label: quote.label,
        state: quote.row.state,
        currency: quote.row.currency,
        sent_on: quote.row.sent_on,
        valid_until: quote.row.valid_until,
        decided_on: quote.row.decided_on,
        note: quote.row.note,
        net: quote.net,
        vat: quote.vat,
        gross: quote.gross,
        lines: quote.lines,
        open,
        version: quote.row.version,
    }
}

/// A customer's quotes, newest first: every one that left draft.
pub async fn quotes_for_customer(
    handle: &Handle,
    partner: &str,
    today: &str,
) -> Result<Vec<QuoteForCustomer>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM quote
             WHERE partner = type::record('partner', $partner) AND state != 'draft'
               AND {READ_IN}
             ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(for_customer(crate::actions::get(handle, &id).await?, today));
    }
    Ok(out)
}

/// One of a customer's quotes; another customer's, or a draft, is not found.
pub async fn quote_for_customer(
    handle: &Handle,
    partner: &str,
    id: &str,
    today: &str,
) -> Result<QuoteForCustomer> {
    let quote = crate::actions::get(handle, id.trim())
        .await
        .map_err(|_| AppError::not_found("sales.no_such_quote").on_field("quote"))?;
    if quote.row.partner != partner || quote.row.state == "draft" {
        return Err(AppError::not_found("sales.no_such_quote").on_field("quote"));
    }
    Ok(for_customer(quote, today))
}

/// A customer's decision on one of their sent, valid quotes, recorded as
/// `who` — the address their code went to. The machine opens the
/// laboratory's request for an accepted one, as it does for a quote accepted
/// in the laboratory (spec 018).
pub async fn decide_for_customer(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    id: &str,
    accept: bool,
    who: &str,
) -> Result<QuoteForCustomer> {
    let today = ctx.today().to_string();
    let found = quote_for_customer(ctx.handle(), partner, id, &today).await?;
    let at = crate::model::At {
        id: found.id.clone(),
        version: found.version,
    };
    let decided = if accept {
        crate::actions::accepting(ctx, at, who, "system").await?
    } else {
        crate::actions::rejecting(ctx, at, who).await?
    };
    Ok(for_customer(decided, &today))
}

/// The customer adds an optional line on a quote of theirs that is still
/// sent. A draft is not theirs to see, and a line that is not optional is
/// already in the total. Adding it twice changes nothing.
pub async fn include_for_customer(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    line_id: &str,
) -> Result<QuoteForCustomer> {
    let today = ctx.today().to_string();
    let hidden = || AppError::not_found("sales.no_such_quote").on_field("line");
    let line = crate::actions::line_row(ctx.handle(), line_id.trim())
        .await
        .map_err(|_| hidden())?;
    let quote = crate::actions::row(ctx.handle(), &line.quote)
        .await
        .map_err(|_| hidden())?;
    if quote.partner != partner || quote.state == "draft" {
        return Err(hidden());
    }
    if quote.state != "sent" {
        return Err(AppError::new("sales.quote_not_open")
            .with("state", format!("sales.quote_state.{}", quote.state))
            .on_field("state"));
    }
    if !line.optional {
        return Err(AppError::new("sales.line_not_optional").on_field("line"));
    }
    crate::actions::choose_line(ctx.handle(), &line.id, &quote.id, partner).await?;
    Ok(for_customer(
        crate::actions::get(ctx.handle(), &quote.id).await?,
        &today,
    ))
}

/// A quote draft for a customer another module names (spec 091): a won
/// lead's quote. Answers its id.
pub async fn draft_quote(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
) -> Result<String> {
    draft_quote_as(ctx, partner, note, &ctx.principal().user).await
}

/// The same draft, written as `by` (an account id), for a caller that is not
/// that person. The stage robot is one (spec 174).
pub async fn draft_quote_as(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    by: &str,
) -> Result<String> {
    let quote = crate::actions::create_as(
        ctx,
        crate::model::NewQuote {
            partner: partner.to_string(),
            currency: None,
            valid_until: None,
            note,
            prepayment_percent: None,
        },
        by,
    )
    .await?;
    Ok(quote.row.id)
}

/// The id of the draft `key` names, when it has already been written.
pub async fn quote_id(handle: &Handle, key: &str) -> Result<Option<String>> {
    crate::actions::id_if_any(handle, key).await
}

/// A draft the caller can find again by `key`. The same key is the same
/// draft: a second call writes nothing (design rule 8). The stage robot's
/// key is the deal and the day it entered the stage.
pub async fn draft_quote_by_key(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    by: &str,
    key: &str,
    company: &str,
) -> Result<String> {
    let quote = crate::actions::create_keyed(
        ctx,
        crate::model::NewQuote {
            partner: partner.to_string(),
            currency: None,
            valid_until: None,
            note,
            prepayment_percent: None,
        },
        by,
        key,
        company,
    )
    .await?;
    Ok(quote.row.id)
}

/// A quote another module sent, as much of it as that module needs to keep.
#[derive(Debug, Clone)]
pub struct SentQuote {
    pub id: String,
    pub state: String,
    pub lines: i64,
    pub gross: Decimal,
}

fn sent_of(quote: crate::model::Quote) -> SentQuote {
    SentQuote {
        id: quote.row.id,
        state: quote.row.state,
        lines: i64::try_from(quote.lines.len()).unwrap_or(0),
        gross: quote.gross,
    }
}

/// Draft a quote of `company`, put these lines on it, and send it. The lines
/// are the caller's, at the prices the caller names, and so is the company:
/// that of the record it is written from.
pub async fn send_quote(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    lines: Vec<PricedLine>,
    company: &str,
) -> Result<SentQuote> {
    let by = &ctx.principal().user;
    let key = xlarge_platform::ids::new_id();
    let id = draft_quote_by_key(ctx, partner, note, by, &key, company).await?;
    for line in lines {
        let description = line
            .description
            .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
        let vat_code = line
            .vat_code
            .ok_or_else(|| AppError::new("field.required").on_field("vatCode"))?;
        crate::actions::add_line(
            ctx,
            crate::model::NewLine {
                id: id.clone(),
                version: None,
                panel: None,
                product: line.product,
                variant: None,
                description: Some(description),
                qty: line.qty,
                unit: None,
                unit_price: Some(line.unit_price),
                discount: None,
                vat_code: Some(vat_code),
            },
        )
        .await?;
    }
    let drafted = crate::actions::get(ctx.handle(), &id).await?;
    let sent = crate::actions::send(
        ctx,
        crate::model::At {
            id,
            version: drafted.row.version,
        },
    )
    .await?;
    Ok(sent_of(sent))
}

/// The quote as it stands now.
pub async fn quote_sent(handle: &Handle, id: &str) -> Result<SentQuote> {
    Ok(sent_of(crate::actions::get(handle, id).await?))
}

/// What a payment needs of a quote (spec 185): its currency, how many places
/// that currency writes, and the gross a pay link would ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteToPay {
    pub order: Option<String>,
    pub partner: String,
    pub id: String,
    /// What the payer knows it by: `TKF-2026-0001`, or with its revision.
    pub label: String,
    pub currency: String,
    pub places: i64,
    pub gross: Decimal,
    /// `draft`, `sent`, `accepted`, `rejected` or `superseded`.
    pub state: String,
}

impl QuoteToPay {
    /// Its customer has it and has not said no: it may be paid.
    pub fn stands(&self) -> bool {
        matches!(self.state.as_str(), "sent" | "accepted")
    }
}

/// The quote a pay link would collect.
pub async fn quote_to_pay(handle: &Handle, id: &str) -> Result<QuoteToPay> {
    let quote = crate::actions::get(handle, id).await?;
    Ok(QuoteToPay {
        order: quote.orders.into_iter().next().map(|order| order.id),
        partner: quote.row.partner,
        id: quote.row.id,
        label: quote.label,
        currency: quote.row.currency,
        places: quote.places,
        gross: quote.gross,
        state: quote.row.state,
    })
}

/// The customer said yes. A quote already accepted is returned as it is,
/// except that a pending down payment is resumed with the same intent.
pub async fn accept_sent(ctx: &xlarge_platform::context::Ctx, id: &str) -> Result<SentQuote> {
    let quote = crate::actions::get(ctx.handle(), id).await?;
    if quote.row.state == "accepted" && !quote.payment_pending {
        return Ok(sent_of(quote));
    }
    let accepted = crate::actions::accept(
        ctx,
        crate::model::At {
            id: quote.row.id,
            version: quote.row.version,
        },
    )
    .await?;
    Ok(sent_of(accepted))
}

/// What a ready text may say of a quote (spec 122): its number, its customer
/// and the day it is good until, each by its placeholder's name.
pub async fn quote_words(
    handle: &Handle,
    id: &str,
) -> Result<Option<std::collections::BTreeMap<String, String>>> {
    let Ok(quote) = crate::actions::get(handle, id).await else {
        return Ok(None);
    };
    let mut words = std::collections::BTreeMap::new();
    words.insert("quote.code".to_string(), quote.row.code.clone());
    words.insert("quote.partner".to_string(), quote.row.partner_name.clone());
    if let Some(until) = quote.row.valid_until {
        words.insert("quote.valid_until".to_string(), until);
    }
    Ok(Some(words))
}
