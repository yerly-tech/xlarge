//! Long reports signed by programs that write each in its own way.
//!
//! No real program's file is kept here. These are written the way two of them
//! do it: iText with a table, a line that names it, room left after the byte
//! range, and the information and the metadata written again on each save; and
//! Acrobat with carriage returns, objects packed in a stream, and a compressed
//! cross-reference.

use super::changes::reasons;
use super::forged::{APPROVAL, Desk, seal, stream, waiting};
use super::shown;
use super::tests::{deflate, last_xref, refusal, update};
use super::*;
use crate::mint::*;

const PAGES: u32 = 200;
/// The numbers of the pages' objects start here: a page, its words, its image.
const FIRST: u32 = 10;

/// Two hundred pages, each with a line and a picture of its own.
fn report() -> Vec<u8> {
    let mut noise = 0x9e37_79b9_7f4a_7c15u64;
    let kids: String = (0..PAGES)
        .map(|page| format!("{} 0 R ", FIRST + 3 * page))
        .collect();
    let mut objects = vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R >>".to_string(),
        ),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>"),
        ),
        (5, "<< /Title (Waste flow 7) /Producer (ours) >>".into()),
        (
            6,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ),
        (8, packet("ours")),
    ];
    for page in 0..PAGES {
        let at = FIRST + 3 * page;
        let picture: String = (0..64 * 64)
            .map(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                format!("{:02x}", noise as u8)
            })
            .collect();
        objects.push((
            at,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {} 0 R /Resources << /Font << /F1 6 0 R >> /XObject << /I {} 0 R >> >> >>",
                at + 1,
                at + 2
            ),
        ));
        objects.push((
            at + 1,
            stream(
                "",
                &format!(
                    "BT /F1 14 Tf 10 170 Td (Sample {page}: 6.5) Tj ET q 90 0 0 90 10 40 cm /I Do Q"
                ),
            ),
        ));
        objects.push((
            at + 2,
            stream(
                "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode",
                &format!("{picture}>"),
            ),
        ));
    }
    let objects: Vec<(u32, &str)> = objects
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    update(b"%PDF-1.7\n", &objects, "")
}

fn packet(tool: &str) -> String {
    stream(
        "/Type /Metadata /Subtype /XML",
        &format!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description rdf:about=\"\"><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Waste flow 7</rdf:li></rdf:Alt></dc:title><xmp:CreatorTool>{tool}</xmp:CreatorTool></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
        ),
    )
}

const FIELD: u32 = FIRST + 3 * PAGES;

/// The signature's own objects: the field, the signature, the form.
fn page_with_field(original: &[u8]) -> String {
    let file = File::read(original, original).expect("reads");
    let mut page = file.last().numbered(FIRST).expect("a page").clone();
    page.insert(
        b"Annots".to_vec(),
        super::value::Value::List(vec![super::value::Value::Ref(FIELD, 0)].into()),
    );
    let mut out = Vec::new();
    super::value::Value::Dict(page).write(&mut out);
    String::from_utf8(out).expect("text")
}

/// One save of iText in append mode.
fn like_itext(before: &[u8], objects: &[(u32, String)]) -> Vec<u8> {
    let mut out = before.to_vec();
    out.push(b'\n');
    let mut table = String::from("0 1\n0000000000 65535 f \n");
    for (number, body) in objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").into_bytes());
    }
    let at = out.len();
    out.extend(
        format!(
            "xref\n{table}trailer\n<</Info 5 0 R/Prev {}/Root 1 0 R/Size {}>>\n%iText-7.2.5\n%iText-pdfSign-7.2.5\nstartxref\n{at}\n%%EOF\n",
            last_xref(before),
            FIELD + 10
        )
        .into_bytes(),
    );
    out
}

fn itext_objects(original: &[u8]) -> Vec<(u32, String)> {
    let padded = waiting(APPROVAL).replace(
        "3333333333] /Contents",
        &format!("3333333333]{}/Contents", " ".repeat(48)),
    );
    vec![
        (1, "<</AcroForm<</DA(/Helv 0 Tf 0 g )/DR<</Font<</Helv 6 0 R>>>>/Fields[610 0 R]/SigFlags 3>>/Metadata 8 0 R/Pages 2 0 R/Type/Catalog>>".into()),
        (FIRST, page_with_field(original)),
        (5, "<</ModDate(D:20270115080000+03'00')/Producer(ours; modified using iText\\256 7.2.5 \\2512000-2022)/Title(Waste flow 7)>>".into()),
        (8, packet("iText 7.2.5")),
        (FIELD, format!("<</F 132/FT/Sig/P {FIRST} 0 R/Rect[0 0 0 0]/Subtype/Widget/T(Signature1)/Type/Annot/V 611 0 R>>")),
        (FIELD + 1, padded.replace(" /Filter", " /Reason(No objection to waste stream 7)/Filter")),
    ]
}

/// One save of Acrobat: what may be packed is, the rest is plain.
fn like_acrobat(before: &[u8], plain: &[(u32, String)], packed: &[(u32, String)]) -> Vec<u8> {
    let mut out = before.to_vec();
    if out.ends_with(b"%%EOF") {
        out.extend(b"\r\n");
    }
    let container = FIELD + 5;
    let mut rows: Vec<(u32, [u8; 5])> = Vec::new();
    let row = |at: usize| [1, (at >> 16) as u8, (at >> 8) as u8, at as u8, 0];
    for (number, body) in plain {
        rows.push((*number, row(out.len())));
        out.extend(format!("{number} 0 obj\r{body}\rendobj\r").into_bytes());
    }
    let (mut header, mut held) = (String::new(), String::new());
    for (index, (number, body)) in packed.iter().enumerate() {
        header.push_str(&format!("{number} {} ", held.len()));
        held.push_str(body);
        rows.push((
            *number,
            [2, 0, (container >> 8) as u8, container as u8, index as u8],
        ));
    }
    let squeezed = deflate(format!("{header}{held}").as_bytes());
    rows.push((container, row(out.len())));
    out.extend(
        format!(
            "{container} 0 obj\r<</Filter/FlateDecode/First {}/Length {}/N {}/Type/ObjStm>>stream\r\n",
            header.len(),
            squeezed.len(),
            packed.len()
        )
        .into_bytes(),
    );
    out.extend(squeezed);
    out.extend(b"\r\nendstream\rendobj\r");
    let at = out.len();
    rows.push((container + 1, row(at)));
    rows.sort_unstable();
    let index: String = rows
        .iter()
        .map(|(number, _)| format!("{number} 1 "))
        .collect();
    let mut data = Vec::new();
    let mut above = [0u8; 5];
    for (_, row) in &rows {
        data.push(2);
        data.extend((0..5).map(|at: usize| row[at].wrapping_sub(above[at])));
        above = *row;
    }
    let squeezed = deflate(&data);
    out.extend(
        format!(
            "{} 0 obj\r<</DecodeParms<</Columns 5/Predictor 12>>/Filter/FlateDecode/Index[{index}]/Info 5 0 R/Length {}/Prev {}/Root 1 0 R/Size {}/Type/XRef/W[1 3 1]>>stream\r\n",
            container + 1,
            squeezed.len(),
            last_xref(before),
            FIELD + 10
        )
        .into_bytes(),
    );
    out.extend(squeezed);
    out.extend(format!("\r\nendstream\rendobj\rstartxref\r\n{at}\r\n%%EOF\r\n").into_bytes());
    out
}

fn accepted_twice(original: &[u8], file: &[u8]) {
    assert_eq!(refusal(original, file), "accepted");
    let file = File::read(original, file).expect("reads");
    reasons(&file).expect("a reason for each");
    shown::unchanged(&file, 0).expect("nothing a page shows is changed");
}

#[test]
fn a_long_report_signed_by_either_program_is_taken_and_lasts() {
    let desk = Desk::on(report());
    let sign = |pdf| seal(pdf, |message| desk.world.sign(message, &Style::default()));
    let objects = itext_objects(&desk.sheet);

    let itext = sign(like_itext(&desk.sheet, &objects));
    accepted_twice(&desk.sheet, &itext);
    let lasting = desk.lasting(&itext);
    assert_eq!(desk.verdicts(&lasting), ["accepted"; 2]);
    // Evidence the way iText saves it: the same two notes, and the store.
    let store = objects[0].1.replace("/Metadata", "/DSS 616 0 R/Metadata");
    let later = like_itext(
        &itext,
        &[
            (1, store),
            (5, objects[2].1.replace("0800", "0900")),
            (8, packet("iText 7.2.6")),
            (616, "<</Certs[617 0 R]>>".into()),
            (617, stream("", "a certificate")),
        ],
    );
    accepted_twice(&desk.sheet, &later);

    let acrobat = sign(like_acrobat(
        &desk.sheet,
        &[objects[2].clone(), objects[3].clone(), objects[5].clone()],
        &[objects[0].clone(), objects[1].clone(), objects[4].clone()],
    ));
    accepted_twice(&desk.sheet, &acrobat);
    let lasting = desk.lasting(&acrobat);
    assert_eq!(desk.verdicts(&lasting), ["accepted"; 2]);
}
