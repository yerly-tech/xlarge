use super::*;

fn tiny_pdf() -> Vec<u8> {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let bodies: [&[u8]; 3] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ];
    let mut offsets = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(pdf.len());
        let number = index + 1;
        pdf.extend(format!("{number} 0 obj\n").into_bytes());
        pdf.extend_from_slice(body);
        pdf.extend(b"\nendobj\n");
    }
    let xref_at = pdf.len();
    pdf.extend(b"xref\n0 4\n");
    pdf.extend(b"0000000000 65535 f\r\n");
    for offset in offsets {
        pdf.extend(format!("{offset:010} 00000 n\r\n").into_bytes());
    }
    pdf.extend(
        format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF").into_bytes(),
    );
    pdf
}

#[test]
fn an_incremental_update_keeps_the_original_and_skips_the_contents() {
    let original = tiny_pdf();
    let prepared = prepare(&original, 1_700_000_000).expect("prepared");
    assert!(prepared.pdf.starts_with(&original));
    assert_eq!(pdf_date(0), "D:19700101000000Z");
    assert_eq!(pdf_date(1_700_000_000), "D:20231114221320Z");
    let (start, end) = contents_hex(&prepared.pdf).expect("contents");
    let (range1, range2, range2_len) = read_byte_range(&prepared.pdf).expect("range");
    assert_eq!(range1, start);
    assert_eq!(range2, end);
    assert_eq!(range2 + range2_len, prepared.pdf.len());
    assert_eq!(
        byte_range_digest(&prepared.pdf).expect("digest"),
        prepared.digest()
    );
    let signed = embed_signature(prepared, b"sig-bytes").expect("fits");
    assert_eq!(
        byte_range_digest(&signed).expect("digest"),
        byte_range_digest(&{
            let mut same = signed.clone();
            let (hex_at, _) = contents_hex(&same).expect("contents");
            same[hex_at] ^= 1;
            same
        })
        .expect("digest")
    );
    assert!(
        signed
            .windows(b"/Type /Sig".len())
            .any(|window| window == b"/Type /Sig")
    );
    assert!(
        signed
            .windows(b"/ByteRange".len())
            .any(|window| window == b"/ByteRange")
    );
    assert!(
        !signed
            .windows(b"/StructParent".len())
            .any(|window| window == b"/StructParent"),
        "an untagged file does not grow a structure tree"
    );
}
