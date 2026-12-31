use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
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

#[derive(Deserialize, SurrealValue)]
struct Head {
    head: Option<String>,
    head_number: Option<String>,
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
            "BEGIN; SELECT number, day, created_at, ledger ?? 'VUK' AS ledger, journal ?? 'general' AS journal, description,
                    seal, seal_previous, lines.debit AS debits
             FROM journal_entry
             WHERE journal = $journal AND company = type::record('company', $company)
             ORDER BY created_at, number;
             SELECT head, head_number FROM type::record('journal_watermark', [$company, 'VUK', $journal]);
             SELECT head, head_number FROM type::record('journal_watermark', [$company, 'TFRS_IFRS', $journal]);
             COMMIT;",
        )
        .bind(("journal", journal.to_string()))
        .bind(("company", company))
        .await?
        .check()?;
    let rows: Vec<SealedRow> = response.take(1)?;
    let base_head = response.take(2)?;
    let mirror_head = response.take(3)?;
    let (base, mirrors) = rows.into_iter().partition(|row| row.ledger == "VUK");
    // Preserve the journal's VUK count on success. A failure names the
    // broken entry and the number checked in its own ledger.
    let report = verify(journal, base, base_head);
    if !report.ok {
        return Ok(report);
    }
    let mirror = verify(journal, mirrors, mirror_head);
    Ok(if mirror.ok { report } else { mirror })
}

fn verify(journal: &str, rows: Vec<SealedRow>, expected: Option<Head>) -> SealReport {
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
        let Some(link) = row.seal_previous.clone() else {
            broken.get_or_insert(row.number);
            continue;
        };
        if let Some(other) = successors.insert(link, row) {
            broken.get_or_insert(other.number);
        }
    }
    // Before the first posting after an upgrade there may be no kept
    // seal. Find the uncited seal independently of the forward walk.
    let expected = expected.unwrap_or(Head {
        head: None,
        head_number: None,
    });
    let end = expected.head.or_else(|| {
        successors
            .values()
            .filter_map(|row| row.seal.as_ref())
            .find(|seal| !successors.contains_key(*seal))
            .cloned()
    });
    let mut last = None;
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
        last = Some(row.number);
        previous = digest;
        checked += 1;
    }
    // A disconnected chain or a cycle has no path from the first seal.
    let broken = broken.or_else(|| successors.into_values().next().map(|row| row.number));
    // Read the anchor in the same snapshot. Even a valid shorter chain
    // must not pass when its last entry was removed or stripped.
    let broken = broken.or_else(|| {
        let wrong_number = expected.head_number.is_some() && expected.head_number != last;
        (wrong_number || end.unwrap_or_default() != previous)
            .then(|| expected.head_number.or(last).unwrap_or_default())
    });
    SealReport {
        journal: journal.to_string(),
        checked,
        ok: broken.is_none(),
        broken,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(number: &str, previous: &str) -> SealedRow {
        SealedRow {
            ledger: "VUK".into(),
            journal: "general".into(),
            day: "2026-12-31".into(),
            number: number.into(),
            description: "closing".into(),
            seal: Some(seal_digest(
                previous,
                number,
                "2026-12-31",
                "general",
                "1",
                "closing",
            )),
            seal_previous: Some(previous.into()),
            debits: vec![Decimal::ONE],
        }
    }

    #[test]
    fn a_matching_head_cannot_hide_changes_to_the_chain() {
        let first = || entry("one", "");
        let link = first().seal.unwrap();
        let last = || entry("two", &link);
        let check = |rows| {
            verify(
                "general",
                rows,
                Some(Head {
                    head: last().seal,
                    head_number: Some("two".into()),
                }),
            )
            .ok
        };
        assert!(check(vec![last(), first()]));
        assert!(!check(vec![first(), last(), entry("fork", &link)]));
        assert!(!check(vec![first(), last(), entry("another", "")]));
        assert!(!check(vec![last()]));
        let mut changed = first();
        changed.debits.push(Decimal::ONE);
        assert!(!check(vec![changed, last()]));
        let mut stripped = last();
        stripped.seal = None;
        stripped.seal_previous = None;
        assert!(!check(vec![stripped, first()]));
    }
}
