use super::{Dict, Entry};

pub(super) fn write_object(id: u32, entries: &[Entry]) -> Vec<u8> {
    let mut out = format!("{id} 0 obj\n<<\n").into_bytes();
    for (name, value) in entries {
        out.extend(b"  /");
        out.extend_from_slice(name);
        out.push(b' ');
        out.extend_from_slice(value);
        out.push(b'\n');
    }
    out.extend(b">>\nendobj\n");
    out
}

fn write_entry(pdf: &mut Vec<u8>, offset: usize) {
    pdf.extend(format!("{offset:010} 00000 n\r\n").into_bytes());
}

pub(super) fn write_xref(pdf: &mut Vec<u8>, placed: &[(u32, usize)]) {
    let mut entries = placed.to_vec();
    entries.sort_by_key(|(id, _)| *id);
    pdf.extend(b"xref\n");
    let mut index = 0;
    while index < entries.len() {
        let start = entries[index].0;
        let mut end = index;
        while end + 1 < entries.len() && entries[end + 1].0 == entries[end].0 + 1 {
            end += 1;
        }
        let count = end - index + 1;
        pdf.extend(format!("{start} {count}\n").into_bytes());
        for (_, offset) in &entries[index..=end] {
            write_entry(pdf, *offset);
        }
        index = end + 1;
    }
}

pub(super) fn write_stream(id: u32, kind: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "{id} 0 obj\n<< /Type /{kind} /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    out.extend_from_slice(data);
    out.extend(b"\nendstream\nendobj\n");
    out
}

pub(super) fn dss_dict(ocsp_id: Option<u32>, crl_id: Option<u32>) -> Dict {
    let mut entries = vec![(b"Type".to_vec(), b"/DSS".to_vec())];
    if let Some(id) = ocsp_id {
        entries.push((b"OCSPs".to_vec(), format!("[{id} 0 R]").into_bytes()));
    }
    if let Some(id) = crl_id {
        entries.push((b"CRLs".to_vec(), format!("[{id} 0 R]").into_bytes()));
    }
    entries
}

pub(super) fn write_inline_dict(entries: &[Entry]) -> Vec<u8> {
    let mut out = b"<<".to_vec();
    for (name, value) in entries {
        out.extend(b" /");
        out.extend_from_slice(name);
        out.push(b' ');
        out.extend_from_slice(value);
    }
    out.extend(b" >>");
    out
}

pub(super) fn patch_four(pdf: &mut [u8], at: usize, a: usize, b: usize, c: usize, d: usize) {
    let text = format!("{a:010} {b:010} {c:010} {d:010}");
    pdf[at..at + text.len()].copy_from_slice(text.as_bytes());
}
