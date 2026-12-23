use std::collections::HashMap;

use rust_decimal::Decimal;
use xlarge_module_invoice::published::ToPost;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::Posted;
use crate::ledger::DraftLine;

/// What the document's `other` part has beyond its net: what a supplier return
/// lost by the rate. Nought for every document whose part is inside its net.
pub(super) fn loss(document: &ToPost) -> Decimal {
    (document.other - document.net).max(Decimal::ZERO)
}

impl Posted {
    /// Whether the entry still says what the document comes to. A loss is a
    /// debit of its own beside the gross. An entry written before the profile
    /// had a line for it stands as it was written, so it is right without.
    /// A document at or below nought posts a correction: it is right when the
    /// entry's debits are what the `drafted` correction debits, or, when its
    /// lines cannot be drafted now (an account of its was archived since), when
    /// they are its amount: a refund already posted stays posted. With the lines
    /// drafted, every account the entry and the document both name has to
    /// sit on the same side: the same amount the other way round is wrong.
    pub(crate) fn says(&self, document: &ToPost, drafted: Option<&[DraftLine]>) -> bool {
        let amount = if document.gross <= Decimal::ZERO {
            match drafted {
                Some(lines) => self.gross == lines.iter().map(|line| line.debit).sum::<Decimal>(),
                None => !document.gross.is_zero() && self.gross == -document.gross,
            }
        } else {
            self.gross == document.gross || self.gross == document.gross + loss(document)
        };
        amount && drafted.is_none_or(|lines| self.same_sides(lines))
    }

    fn same_sides(&self, lines: &[DraftLine]) -> bool {
        let mut stands: HashMap<&str, Decimal> = HashMap::new();
        for line in &self.lines {
            *stands.entry(line.account.as_str()).or_default() += line.debit - line.credit;
        }
        let mut wanted: HashMap<&str, Decimal> = HashMap::new();
        for line in lines {
            *wanted.entry(line.account.as_str()).or_default() += line.debit - line.credit;
        }
        wanted.iter().all(|(account, amount)| {
            stands.get(account).is_none_or(|stood| {
                stood.is_zero()
                    || amount.is_zero()
                    || stood.is_sign_negative() == amount.is_sign_negative()
            })
        })
    }
}

/// Whether a document is to be posted: it still stands and some part of it is
/// not nought. A customer return whose withholding cancels a share below
/// nought has a gross of nought and still moves 120, its VAT and the
/// withholding, so the gross alone does not decide.
pub(crate) fn wanted(document: &ToPost) -> bool {
    document.live
        && [
            document.gross,
            document.net,
            document.vat,
            document.other,
            document.withheld,
        ]
        .iter()
        .any(|part| !part.is_zero())
}

/// The entry that stands for a document now: posted from it and not reversed.
pub(crate) async fn standing(handle: &Handle, document: &str) -> Result<Option<Posted>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, math::sum(lines.debit) AS gross,
                    array::map(lines, |$line| {{ account: record::id($line.account),
                        debit: $line.debit, credit: $line.credit }}) AS lines
             FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'{READ_AND}
               AND {{ LET $entry = $this.id;
                   (SELECT VALUE id FROM journal_entry WHERE reverses = $entry
                     AND (ledger ?? 'VUK') = 'VUK'{READ_AND})[0] = NONE }}
             ORDER BY id LIMIT 1"
        ))
        .bind(("document", document.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Posted> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// How many entries were ever posted for a document, reversed or not.
pub(crate) async fn times_posted(handle: &Handle, document: &str) -> Result<usize> {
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

/// Read both standing entries under the same company boundary. The signed
/// movement on the receipt account adds a gain or subtracts a loss.
pub(super) fn receipt<'a>(
    handle: &'a Handle,
    id: &'a str,
) -> xlarge_module_invoice::published::ReceiptAmounts<'a> {
    Box::pin(async move {
        let Some(payment) = standing(handle, &format!("payment:{id}")).await? else {
            return Ok(None);
        };
        let Some(debit) = payment.lines.iter().find(|line| line.debit > Decimal::ZERO) else {
            return Ok(None);
        };
        let difference = standing(handle, &format!("fx:{id}"))
            .await?
            .into_iter()
            .flat_map(|entry| entry.lines)
            .filter(|line| line.account == debit.account)
            .map(|line| line.debit - line.credit)
            .sum::<Decimal>();
        Ok(Some((payment.gross, payment.gross + difference)))
    })
}
