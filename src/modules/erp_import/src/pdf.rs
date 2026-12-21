//! PDFs that belong to invoices in this load (spec 164).
//!
//! The owner attaches one zip. An entry whose name is an invoice's External
//! ID or the number it shows is kept with that invoice. A second file of the
//! same bytes is left. A different file for an invoice that already has one
//! is refused and the stored file stays. An entry that names nothing is
//! skipped. Nothing is written here.

use std::collections::BTreeSet;
use std::io::Cursor;

use zip::ZipArchive;

use xlarge_platform::archive::{self, Budget};
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::files;

use crate::plan::{self, InvoiceName, Part, PdfDraft};
use crate::sheet;

pub async fn plan(
    handle: &Handle,
    file: &str,
    bytes: &[u8],
    names: &[InvoiceName],
) -> Result<Part> {
    let mut zip = opened(bytes)?;
    let mut budget = Budget::new();
    if budget.entries(zip.len()).is_err() {
        return Err(sheet::file("erp_import.zip_bomb"));
    }
    let mut part = Part::default();
    let mut seen = BTreeSet::new();
    for index in 0..zip.len() {
        let (path, bytes) = {
            let mut entry = zip
                .by_index(index)
                .map_err(|_| sheet::file("erp_import.not_a_zip"))?;
            let path = entry
                .name()
                .map_err(|_| sheet::file("erp_import.not_a_zip"))?
                .replace('\\', "/");
            if entry.is_dir() || skipped(&path) {
                continue;
            }
            let declared = entry.size();
            let bytes = budget
                .read(&mut entry, declared)
                .map_err(|refusal| match refusal {
                    archive::Refusal::Unreadable => sheet::file("erp_import.not_a_zip"),
                    _ => sheet::file("erp_import.zip_bomb"),
                })?;
            (path, bytes)
        };
        let at = (index + 1) as u32;
        let (stem, last) = stems(&path);
        if !is_pdf(&path, &bytes) {
            part.rows.push(plan::done(
                "pdfs",
                file,
                at,
                &stem,
                plan::REFUSE,
                Some(("file", "erp_import.not_a_pdf")),
                None,
            ));
            continue;
        }
        let Some(external_id) = match_invoice(handle, names, &stem, &last).await? else {
            part.rows.push(plan::done(
                "pdfs",
                file,
                at,
                &stem,
                plan::SKIP,
                Some(("", "erp_import.pdf_unmatched")),
                None,
            ));
            continue;
        };
        if !seen.insert(external_id.clone()) {
            part.rows.push(plan::done(
                "pdfs",
                file,
                at,
                &external_id,
                plan::REFUSE,
                Some(("file", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
        match stored(handle, &external_id, &checksum).await? {
            Kept::Leave => part.rows.push(plan::done(
                "pdfs",
                file,
                at,
                &external_id,
                plan::LEAVE,
                None,
                None,
            )),
            Kept::Disagree => part.rows.push(plan::done(
                "pdfs",
                file,
                at,
                &external_id,
                plan::REFUSE,
                Some(("", "erp_import.disagrees")),
                None,
            )),
            Kept::Create => {
                part.rows.push(plan::done(
                    "pdfs",
                    file,
                    at,
                    &external_id,
                    plan::CREATE,
                    None,
                    None,
                ));
                part.pdfs.push(PdfDraft {
                    external_id,
                    name: last_component(&path),
                    bytes,
                });
            }
        }
    }
    Ok(part)
}

fn opened(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|_| sheet::file("erp_import.not_a_zip"))
}

fn skipped(path: &str) -> bool {
    path.split('/').any(|part| part == "__MACOSX")
}

fn stems(path: &str) -> (String, String) {
    let path = path.trim_start_matches('/');
    let stem = strip_pdf(path);
    let last = stem.rsplit('/').next().unwrap_or(&stem).to_string();
    (stem, last)
}

fn strip_pdf(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    match lower.strip_suffix(".pdf") {
        Some(stripped) => path[..stripped.len()].to_string(),
        None => path.to_string(),
    }
}

fn last_component(path: &str) -> String {
    path.trim_start_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

fn is_pdf(path: &str, bytes: &[u8]) -> bool {
    path.to_ascii_lowercase().ends_with(".pdf") && bytes.starts_with(b"%PDF")
}

async fn match_invoice(
    handle: &Handle,
    names: &[InvoiceName],
    stem: &str,
    last: &str,
) -> Result<Option<String>> {
    if let Some(found) = names.iter().find(|name| {
        name.external_id == stem
            || name.external_id == last
            || name.number == stem
            || name.number == last
    }) {
        return Ok(Some(found.external_id.clone()));
    }
    if plan::linked(handle, "invoice", stem).await?.is_some() {
        return Ok(Some(stem.to_string()));
    }
    if last != stem && plan::linked(handle, "invoice", last).await?.is_some() {
        return Ok(Some(last.to_string()));
    }
    Ok(None)
}

enum Kept {
    Create,
    Leave,
    Disagree,
}

async fn stored(handle: &Handle, external_id: &str, checksum: &str) -> Result<Kept> {
    let Some(id) = plan::linked(handle, "invoice", external_id).await? else {
        return Ok(Kept::Create);
    };
    let files = files::about(handle, &format!("invoice:{id}")).await?;
    if files.iter().any(|file| file.checksum == checksum) {
        return Ok(Kept::Leave);
    }
    if files.is_empty() {
        Ok(Kept::Create)
    } else {
        Ok(Kept::Disagree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip that stops in the middle is refused by this module, with its own
    /// error, and never by a panic out of the zip reader.
    #[test]
    fn a_truncated_zip_is_refused_rather_than_panicking() {
        let bytes = b"PK\x03\x04this is not the rest of a zip";
        let opened = std::panic::catch_unwind(|| opened(bytes));
        let refused = opened.expect("a truncated zip must not panic");
        assert_eq!(
            refused.expect_err("a truncated zip").code,
            "erp_import.not_a_zip"
        );
    }
}
