//! An incremental PAdES update of a PDF this product already wrote (spec 159).
//!
//! Typst writes the file. This appends a signature dictionary, a byte range
//! and a `/Contents` placeholder, then the revocation evidence in a DSS
//! dictionary (PAdES B-LT) and, when the file is tagged, a structure element
//! for the signature widget. It does not rewrite the original bytes and it
//! does not use a PDF library.

use sha2::{Digest, Sha256};

/// Hex digits reserved for the CMS (8 KiB of signature and timestamp).
const CONTENTS_HEX: usize = 16_384;

/// One dictionary entry, then the dictionary, in the order the file wrote them.
type Entry = (Vec<u8>, Vec<u8>);
type Dict = Vec<Entry>;

/// Revocation evidence embedded for long-term validation (PAdES B-LT).
///
/// OCSP when that source answered, otherwise the CRL. Empty means the file
/// carries no DSS dictionary.
#[derive(Debug, Clone, Default)]
pub struct ValidationData {
    /// The OCSP response, DER.
    pub ocsp: Option<Vec<u8>>,
    /// The CRL, DER.
    pub crl: Option<Vec<u8>>,
}

/// A PDF with a signature placeholder and the digest of its byte ranges.
pub struct Prepared {
    pdf: Vec<u8>,
    digest: [u8; 32],
    contents_at: usize,
}

impl Prepared {
    /// SHA-256 of the two byte ranges. The `/Contents` hex is outside them.
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

/// Append a signature dictionary to `original` and hash the byte ranges.
///
/// `at` is the signing time, seconds since the Unix epoch, written as `/M`.
/// The original bytes stay a prefix of the result.
pub fn prepare(original: &[u8], at: i64) -> Result<Prepared, &'static str> {
    prepare_with(original, at, &ValidationData::default())
}

/// [`prepare`](prepare), also embedding `validation` and the widget's place
/// in a tagged structure tree.
pub(crate) fn prepare_with(
    original: &[u8],
    at: i64,
    validation: &ValidationData,
) -> Result<Prepared, &'static str> {
    let xref_at = last_startxref(original)?;
    let offsets = read_xref_table(original, xref_at)?;
    let trailer_at = trailer_keyword(original, xref_at)?;
    let trailer = read_trailer(original, trailer_at)?;
    let catalog = object_dict(original, &offsets, trailer.root)?;
    let path = page_path(original, &offsets, &catalog)?;
    let base = trailer.size;
    let mut next = base;
    let sig_id = next;
    next += 1;
    let field_id = next;
    next += 1;
    let node_ids: Vec<u32> = (0..path.len())
        .map(|_| {
            let id = next;
            next += 1;
            id
        })
        .collect();
    let page_id = *node_ids.last().ok_or("the pdf has no page")?;
    let old_page = *path.last().ok_or("the pdf has no page")?;
    let form_id = if entry(&catalog, b"StructTreeRoot")
        .and_then(parse_ref)
        .is_some()
    {
        let id = next;
        next += 1;
        Some(id)
    } else {
        None
    };
    let structure = match form_id {
        Some(form_id) => Some(structure_update(
            original, &offsets, &catalog, old_page, page_id, field_id, form_id,
        )?),
        None => None,
    };
    let ocsp_id = validation.ocsp.as_ref().map(|_| {
        let id = next;
        next += 1;
        id
    });
    let crl_id = validation.crl.as_ref().map(|_| {
        let id = next;
        next += 1;
        id
    });
    let dss_id = if ocsp_id.is_some() || crl_id.is_some() {
        let id = next;
        next += 1;
        Some(id)
    } else {
        None
    };
    let catalog_id = next;

    let mut pdf = original.to_vec();
    if !pdf.ends_with(b"\n") {
        pdf.push(b'\n');
    }
    let (sig_bytes, br_at_in_sig, contents_at_in_sig) = signature_object(sig_id, at);
    let sig_at = pdf.len();
    pdf.extend_from_slice(&sig_bytes);
    let contents_at = sig_at + contents_at_in_sig;
    let br_at = sig_at + br_at_in_sig;

    let mut field = vec![
        (b"Type".to_vec(), b"/Annot".to_vec()),
        (b"Subtype".to_vec(), b"/Widget".to_vec()),
        (b"FT".to_vec(), b"/Sig".to_vec()),
        (b"Rect".to_vec(), b"[0 0 0 0]".to_vec()),
        (b"V".to_vec(), format!("{sig_id} 0 R").into_bytes()),
        (b"T".to_vec(), b"(Qualified)".to_vec()),
        (b"F".to_vec(), b"132".to_vec()),
        (b"P".to_vec(), format!("{page_id} 0 R").into_bytes()),
    ];
    if let Some(update) = &structure {
        field.push((
            b"StructParent".to_vec(),
            format!("{}", update.struct_parent).into_bytes(),
        ));
    }
    let field_at = pdf.len();
    pdf.extend(write_object(field_id, &field));

    let mut node_at = Vec::new();
    for (index, old_id) in path.iter().copied().enumerate() {
        let mut dict = object_dict(original, &offsets, old_id)?;
        let is_page = index + 1 == path.len();
        if is_page {
            let annots = match take_entry(&mut dict, b"Annots") {
                Some(old) => insert_ref(&old, field_id).ok_or("the page annotations are broken")?,
                None => format!("[{field_id} 0 R]").into_bytes(),
            };
            set_entry(&mut dict, b"Annots", annots);
        } else {
            let child = path[index + 1];
            let kids = take_entry(&mut dict, b"Kids").ok_or("the page tree has no kids")?;
            let kids = replace_ref(&kids, child, node_ids[index + 1])
                .ok_or("the page tree does not name its page")?;
            set_entry(&mut dict, b"Kids", kids);
        }
        if index > 0 {
            set_entry(
                &mut dict,
                b"Parent",
                format!("{} 0 R", node_ids[index - 1]).into_bytes(),
            );
        }
        node_at.push(pdf.len());
        pdf.extend(write_object(node_ids[index], &dict));
    }

    let mut placed: Vec<(u32, usize)> = vec![(sig_id, sig_at), (field_id, field_at)];
    for (id, offset) in node_ids.iter().copied().zip(node_at) {
        placed.push((id, offset));
    }
    if let Some(update) = &structure {
        let at = pdf.len();
        pdf.extend(write_object(update.form_id, &update.form));
        placed.push((update.form_id, at));
        for (id, dict) in &update.rewritten {
            let at = pdf.len();
            pdf.extend(write_object(*id, dict));
            placed.push((*id, at));
        }
    }
    if let (Some(id), Some(bytes)) = (ocsp_id, validation.ocsp.as_deref()) {
        let at = pdf.len();
        pdf.extend(write_stream(id, "OCSP", bytes));
        placed.push((id, at));
    }
    if let (Some(id), Some(bytes)) = (crl_id, validation.crl.as_deref()) {
        let at = pdf.len();
        pdf.extend(write_stream(id, "CRL", bytes));
        placed.push((id, at));
    }
    if let Some(id) = dss_id {
        let at = pdf.len();
        pdf.extend(write_object(id, &dss_dict(ocsp_id, crl_id)));
        placed.push((id, at));
    }

    let mut catalog_dict = catalog;
    set_entry(
        &mut catalog_dict,
        b"Pages",
        format!("{} 0 R", node_ids[0]).into_bytes(),
    );
    catalog_dict.retain(|(name, _)| name != b"AcroForm");
    set_entry(
        &mut catalog_dict,
        b"AcroForm",
        format!("<< /Fields [{field_id} 0 R] /SigFlags 3 >>").into_bytes(),
    );
    if let Some(id) = dss_id {
        set_entry(&mut catalog_dict, b"DSS", format!("{id} 0 R").into_bytes());
    }
    let catalog_at = pdf.len();
    pdf.extend(write_object(catalog_id, &catalog_dict));
    placed.push((catalog_id, catalog_at));

    let xref_new = pdf.len();
    write_xref(&mut pdf, &placed);
    let new_size = catalog_id + 1;
    pdf.extend(
        format!("trailer\n<< /Size {new_size} /Prev {xref_at} /Root {catalog_id} 0 R").into_bytes(),
    );
    if let Some(info) = &trailer.info {
        pdf.extend(b" /Info ");
        pdf.extend_from_slice(info);
    }
    if let Some(file_id) = &trailer.file_id {
        pdf.extend(b" /ID ");
        pdf.extend_from_slice(file_id);
    }
    pdf.extend(format!(" >>\nstartxref\n{xref_new}\n%%EOF\n").into_bytes());

    let range1_len = contents_at;
    let range2_start = contents_at + CONTENTS_HEX;
    let range2_len = pdf.len() - range2_start;
    patch_four(&mut pdf, br_at, 0, range1_len, range2_start, range2_len);
    let digest = hash_ranges(&pdf, range1_len, range2_start, range2_len);
    Ok(Prepared {
        pdf,
        digest,
        contents_at,
    })
}

/// Write the CMS into the `/Contents` placeholder.
pub fn embed_signature(prepared: Prepared, signature: &[u8]) -> Result<Vec<u8>, &'static str> {
    let hex = hex::encode(signature);
    if hex.len() > CONTENTS_HEX {
        return Err("the signature does not fit");
    }
    let mut pdf = prepared.pdf;
    let at = prepared.contents_at;
    pdf[at..at + hex.len()].copy_from_slice(hex.as_bytes());
    Ok(pdf)
}

/// SHA-256 of the whole file, the digest the qualified row stores.
pub fn file_digest(pdf: &[u8]) -> [u8; 32] {
    Sha256::digest(pdf).into()
}

/// The hex digits of the signature `/Contents`, as byte offsets `[start, end)`.
pub fn contents_hex(pdf: &[u8]) -> Result<(usize, usize), &'static str> {
    let tag = b"/Contents <";
    let at = pdf
        .windows(tag.len())
        .rposition(|window| window == tag)
        .ok_or("the file has no signature contents")?;
    let start = at + tag.len();
    let end = pdf[start..]
        .iter()
        .position(|byte| *byte == b'>')
        .ok_or("the signature contents do not end")?
        + start;
    Ok((start, end))
}

/// Recompute the signature dictionary's byte-range digest.
pub fn byte_range_digest(pdf: &[u8]) -> Result<[u8; 32], &'static str> {
    let (range1_len, range2_start, range2_len) = read_byte_range(pdf)?;
    if range2_start < range1_len || range2_start + range2_len > pdf.len() {
        return Err("the byte range is outside the file");
    }
    Ok(hash_ranges(pdf, range1_len, range2_start, range2_len))
}

fn hash_ranges(pdf: &[u8], range1_len: usize, range2_start: usize, range2_len: usize) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(&pdf[..range1_len]);
    hasher.update(&pdf[range2_start..range2_start + range2_len]);
    hasher.finalize().into()
}

fn signature_object(id: u32, at: i64) -> (Vec<u8>, usize, usize) {
    let mut head = format!(
        "{id} 0 obj\n<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange ["
    )
    .into_bytes();
    let br_at = head.len();
    head.extend(b"0000000000 0000000000 0000000000 0000000000");
    head.extend(b"] /Contents <");
    let contents_at = head.len();
    head.extend(std::iter::repeat_n(b'0', CONTENTS_HEX));
    let date = pdf_date(at);
    head.extend(format!("> /M ({date}) >>\nendobj\n").into_bytes());
    (head, br_at, contents_at)
}

fn pdf_date(at: i64) -> String {
    let days = at.div_euclid(86_400);
    let tod = at.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    format!("D:{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z")
}

/// Howard Hinnant's civil_from_days. `days` is days since the Unix epoch.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year as i32, month as u32, day as u32)
}

mod parser;
mod structure;
mod trailer;
mod writer;

use parser::{entry, insert_ref, object_dict, parse_ref, replace_ref, set_entry, take_entry};
use structure::structure_update;
use trailer::{
    last_startxref, page_path, read_byte_range, read_trailer, read_xref_table, trailer_keyword,
};
use writer::{dss_dict, patch_four, write_object, write_stream, write_xref};

#[cfg(test)]
mod tests;
