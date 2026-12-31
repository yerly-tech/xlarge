use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::model::{SealAsk, SealReport};

use super::JOURNALS;

/// Lowercase hex SHA-256, the same bytes `crypto::sha256` writes.
pub fn seal_digest(
    previous: &str,
    number: &str,
    day: &str,
    journal: &str,
    amount: &str,
    description: &str,
) -> String {
    let text = format!("{previous}|{number}|{day}|{journal}|{amount}|{description}");
    hex::encode(Sha256::digest(text.as_bytes()))
}

#[derive(Deserialize, SurrealValue)]
struct SealedRow {
    ledger: String,
    number: String,
    day: String,
    journal: String,
    description: String,
    seal: Option<String>,
    seal_previous: Option<String>,
    debits: Vec<Decimal>,
}

/// Walk one journal of this company. Entries from before the seal stay an
/// unsealed prefix. After the first seal, each entry's hash has to be the
/// one before it, and the bytes have to match the line again.
pub async fn check_seal(ctx: &Ctx, input: SealAsk) -> Result<SealReport> {
    let journal = input.journal.trim();
    if !JOURNALS.contains(&journal) {
        return Err(AppError::new("accounting.bad_journal").on_field("journal"));
    }
    let handle = ctx.handle();
    let company = company::write_company(handle, None)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT number, day, created_at, ledger ?? 'VUK' AS ledger, journal ?? 'general' AS journal, description,
                    seal, seal_previous, lines.debit AS debits
             FROM journal_entry
             WHERE journal = $journal AND company = type::record('company', $company)
             ORDER BY created_at, number",
        )
        .bind(("journal", journal.to_string()))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SealedRow> = response.take(0).map_err(AppError::from)?;
    let (base, mirrors) = rows.into_iter().partition(|row| row.ledger == "VUK");
    // Preserve the journal's VUK count on success. A failure names the
    // broken entry and the number checked in its own ledger.
    let report = verify(journal, base);
    if !report.ok {
        return Ok(report);
    }
    let mirror = verify(journal, mirrors);
    Ok(if mirror.ok { report } else { mirror })
}

fn verify(journal: &str, rows: Vec<SealedRow>) -> SealReport {
    // Creation time distinguishes the legacy prefix only. Follow the
    // recorded links even when several entries share one clock reading.
    let mut successors = BTreeMap::new();
    let mut broken = None;
    for row in rows {
        if row.seal.is_none() {
            if !successors.is_empty() || row.seal_previous.is_some() {
                broken.get_or_insert(row.number);
            }
            continue;
        }
        let link = row.seal_previous.clone().unwrap_or_default();
        if let Some(other) = successors.insert(link, row) {
            broken.get_or_insert(other.number);
        }
    }
    let mut previous = String::new();
    let mut checked = 0;
    while let Some(row) = successors.remove(&previous) {
        let amount: Decimal = row.debits.iter().copied().sum();
        let digest = seal_digest(
            &previous,
            &row.number,
            &row.day,
            &row.journal,
            &amount.normalize().to_string(),
            &row.description,
        );
        if row.seal.as_deref() != Some(&digest) {
            broken = Some(row.number);
            break;
        }
        previous = digest;
        checked += 1;
    }
    // A disconnected chain or a cycle has no path from the first seal.
    let broken = broken.or_else(|| successors.into_values().next().map(|row| row.number));
    SealReport {
        journal: journal.to_string(),
        checked,
        ok: broken.is_none(),
        broken,
    }
}
