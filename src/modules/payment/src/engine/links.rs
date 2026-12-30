//! The pay link a quote or invoice screen opens and reads.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::{InvoiceToPay, invoice_to_pay};
use xlarge_platform::company::{READ_AND, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::rows::enabled;
use super::{Attempt, Standing, begin, existing_document, load, minor_of};

fn invoice_due(invoice: &InvoiceToPay) -> bool {
    invoice.issued && invoice.open > Decimal::ZERO
}

/// The pay link for one quote or invoice. The amount is what is still owed,
/// in that document's currency. A link already opened is returned as it is.
pub async fn open_link(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
) -> Result<Attempt> {
    let document_id = document_id.trim();
    if !matches!(document_kind, "quote" | "invoice") || document_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("documentKind"));
    }
    if let Some(existing) = existing_document(ctx.handle(), document_kind, document_id).await? {
        return load(ctx.handle(), &existing).await;
    }
    let (currency, places, amount) = if document_kind == "quote" {
        let quote = xlarge_module_sales::published::quote_to_pay(ctx.handle(), document_id).await?;
        if quote.gross <= Decimal::ZERO {
            return Err(AppError::new("payment.nothing_due"));
        }
        // PayTR's link has a page a customer pays on: not for a draft, nor for
        // a quote that was said no to.
        if provider == "paytr" && !quote.stands() {
            return Err(AppError::new("payment.quote_not_sent").on_field("documentId"));
        }
        (quote.currency, quote.places, quote.gross)
    } else {
        let invoice = invoice_to_pay(ctx.handle(), document_id).await?;
        if !invoice_due(&invoice) {
            return Err(AppError::new("payment.nothing_due"));
        }
        (invoice.currency, invoice.places, invoice.open)
    };
    begin(
        ctx,
        provider,
        document_kind,
        document_id,
        minor_of(amount, places)?,
        &currency,
    )
    .await
}

/// The link a quote or invoice screen shows. Missing input, and a document
/// with no transaction yet, are an empty list: the screen still opens.
pub async fn for_document(ctx: &Ctx, input: &serde_json::Value) -> Result<Vec<LinkView>> {
    let Some((kind, id)) = asked(input) else {
        return Ok(Vec::new());
    };
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT link, state, provider, id,
                    IF dealt_at != NONE {{ NONE }}
                    ELSE IF unrecorded != NONE {{ 'payment.note.unrecorded' }}
                    ELSE IF state = 'done' AND document_kind = 'invoice'
                        AND (invoice_payment ?? '') = '' {{ $not_yet }}
                    ELSE {{ NONE }} AS unrecorded
             FROM payment_transaction
             WHERE document_kind = $kind AND document_id = $id {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("kind", kind))
        .bind(("id", id))
        .bind(("not_yet", super::paytr::NOT_YET))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        listed.push(viewed(ctx, row).await?);
    }
    Ok(listed)
}

/// One pay link, as the screen lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub link: String,
    pub state: String,
    /// The payer's page, to send to them. PayTR's alone has one, and only
    /// where this server knows the workspace's address.
    pub page: Option<String>,
    /// The code of whether the money is a test's or real. PayTR's alone.
    pub mode: Option<&'static str>,
    /// The code of what is still open about it, when something is.
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Row {
    link: String,
    state: String,
    provider: String,
    /// The code of why its money is not on the invoice.
    unrecorded: Option<String>,
}

async fn viewed(ctx: &Ctx, row: Row) -> Result<LinkView> {
    let unrecorded = row.unrecorded;
    if row.provider != "paytr" {
        return Ok(LinkView {
            link: row.link,
            state: row.state,
            page: None,
            mode: None,
            note: unrecorded,
        });
    }
    let (page, unplaced) = super::paytr::of_document(ctx, &row.link).await?;
    let standing = match page.standing {
        Standing::Waiting => Some("payment.note.waiting"),
        Standing::Refused => Some("payment.note.refused"),
        Standing::Closed => Some("payment.note.closed"),
        _ => None,
    };
    Ok(LinkView {
        page: crate::settings::address_at(ctx, &format!("/pay/{}", row.link)),
        mode: Some(if page.test {
            "payment.mode.test"
        } else {
            "payment.mode.live"
        }),
        note: unplaced.or(unrecorded).or(standing.map(str::to_string)),
        link: row.link,
        state: row.state,
    })
}

/// What the screen offers for one quote or invoice.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Offers {
    /// PayTR is on, and this document has no payment yet. A quote is one its
    /// customer was sent and has not said no to. An invoice still has money due.
    pub paytr: bool,
}

/// Whether a pay link with PayTR can be opened for the quote or invoice on
/// screen.
pub async fn offers(ctx: &Ctx, input: &serde_json::Value) -> Result<Offers> {
    let Some((kind, id)) = asked(input) else {
        return Ok(Offers::default());
    };
    let paytr = enabled(ctx.handle(), "paytr").await?
        && existing_document(ctx.handle(), &kind, &id).await?.is_none()
        && if kind == "quote" {
            quote_stands(ctx, &id).await?
        } else {
            match invoice_to_pay(ctx.handle(), &id).await {
                Ok(invoice) => invoice_due(&invoice),
                Err(err) if err.status == 404 => false,
                Err(err) => return Err(err),
            }
        };
    Ok(Offers { paytr })
}

async fn quote_stands(ctx: &Ctx, id: &str) -> Result<bool> {
    match xlarge_module_sales::published::quote_to_pay(ctx.handle(), id).await {
        Ok(quote) => Ok(quote.stands()),
        Err(err) if err.status == 404 => Ok(false),
        Err(err) => Err(err),
    }
}

/// Open the pay link with PayTR for the document whose screen this is. A
/// record's id is never two documents', so it says which of the two it is.
pub async fn open_paytr_link(ctx: &Ctx, id: &str) -> Result<Attempt> {
    let kind = kind_on_screen(ctx, id).await?;
    open_link(ctx, "paytr", kind, id).await
}

/// Which of the two documents this id is. One that is neither, or is another
/// company's, is refused as the quote that is not there.
pub(crate) async fn kind_on_screen(ctx: &Ctx, id: &str) -> Result<&'static str> {
    match invoice_to_pay(ctx.handle(), id).await {
        Ok(_) => return Ok("invoice"),
        Err(err) if err.status == 404 => {}
        Err(err) => return Err(err),
    }
    xlarge_module_sales::published::quote_to_pay(ctx.handle(), id).await?;
    Ok("quote")
}

fn field<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn asked(input: &serde_json::Value) -> Option<(String, String)> {
    let kind = match field(input, "documentKind") {
        Some(kind @ ("quote" | "invoice")) => kind,
        _ if field(input, "quote").is_some() => "quote",
        _ if field(input, "invoice").is_some() => "invoice",
        _ => return None,
    };
    let id = ["documentId", "document_id", kind, "id"]
        .iter()
        .find_map(|key| field(input, key))?;
    Some((kind.to_string(), id.to_string()))
}
