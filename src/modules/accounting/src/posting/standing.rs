use rust_decimal::Decimal;
use xlarge_module_invoice::published::ToPost;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::Posted;

/// What the document's `other` part has beyond its net: what a supplier return
/// lost by the rate. Nought for every document whose part is inside its net.
pub(super) fn loss(document: &ToPost) -> Decimal {
    (document.other - document.net).max(Decimal::ZERO)
}

impl Posted {
    /// A payment can debit the partner if previous rounded payments already
    /// credited more than the invoice. The journal stores positive amounts.
    pub(crate) fn booked_amount(&self, document: &str) -> Decimal {
        if document.starts_with("payment:") && self.debits_partner {
            -self.gross
        } else {
            self.gross
        }
    }

    /// Whether the entry still says what the document comes to. A loss is a
    /// debit of its own beside the gross. An entry written before the profile
    /// had a line for it stands as it was written, so it is right without.
    pub(crate) fn says(&self, document: &ToPost) -> bool {
        if document.document.starts_with("payment:") {
            return self.booked_amount(&document.document) == document.net;
        }
        self.gross == document.gross || self.gross == document.gross + loss(document)
    }
}

/// The entry that stands for a document now: posted from it and not reversed.
pub(crate) async fn standing(handle: &Handle, document: &str) -> Result<Option<Posted>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, math::sum(lines.debit) AS gross,
                    count(lines[WHERE partner != NONE AND debit > 0dec]) > 0 AS debits_partner
             FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'{READ_AND}
               AND {{ LET $entry = $this.id;
                   (SELECT VALUE id FROM journal_entry WHERE reverses = $entry
                     AND (ledger ?? 'VUK') = 'VUK'{READ_AND})[0] = NONE }}
             LIMIT 1"
        ))
        .bind(("document", document.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Posted> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

pub(super) async fn times_posted(handle: &Handle, document: &str) -> Result<usize> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT count() AS n FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'{READ_AND} GROUP ALL"
        ))
        .bind(("document", document.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(counted.and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}
