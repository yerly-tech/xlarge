//! The company of a signature from before it kept one (spec 189).

use std::collections::BTreeMap;

use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// Give every signature that has none the company of the record it is on, once.
/// A signature names its record by a bare id, whichever module keeps it. Where
/// that says no company, as an annual report does not, it is the one its signer
/// is in, and the first company's when they are in several, or in none.
pub(crate) async fn give_old_signatures_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::distinct(
                     (SELECT VALUE document_id FROM signature WHERE company = NONE))",
        )
        .await
        .map_err(AppError::from)?;
    let documents: Vec<String> = response.take(0).map_err(AppError::from)?;
    if documents.is_empty() {
        return Ok(());
    }
    let mut given: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for document in documents {
            if let Some(company) = company::of_bare_id(handle, &document).await? {
                given.insert(document, company);
            }
        }
    }
    let mut signers: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        let mut response = handle
            .conn()
            .query(
                "RETURN array::distinct((SELECT VALUE record::id(signer) FROM signature
                     WHERE company = NONE AND document_id NOT IN $told))",
            )
            .bind(("told", given.keys().cloned().collect::<Vec<_>>()))
            .await
            .map_err(AppError::from)?;
        let people: Vec<String> = response.take(0).map_err(AppError::from)?;
        for signer in people {
            let of = xlarge_platform::identity::companies_of(handle, &signer).await?;
            if let [only] = of.as_slice() {
                signers.insert(signer, only.clone());
            }
        }
    }
    handle
        .guarded(
            "UPDATE signature SET company = type::record('company',
                     $given[document_id] ?? $signers[record::id(signer)] ?? 'the')
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .bind("signers", signers)
        .run()
        .await?;
    Ok(())
}
