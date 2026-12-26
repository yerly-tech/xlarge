use std::io::Write;

use super::*;
use crate::check::Refusal;
use crate::messages;

const PAGE: &str =
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [6 0 R] >>";
const DRAWING: &str = "<< /Length 20 >>\nstream\n0 0 50 50 re f % 6.5\nendstream";
const NOTE: &str = "<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /Contents (seen) >>";
const PLACE: &str =
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approver) /Rect [10 10 90 40] /F 4 /P 3 0 R >>";

/// The least that is a certificate, with `text` in it. All of it is ASCII, so
/// it can stand in the text of a test.
pub(super) fn certificate(text: &str) -> String {
    String::from_utf8(piece(Evidence::Certificate, text)).expect("a short text")
}

/// The same of any kind.
pub(super) fn piece(kind: Evidence, text: &str) -> Vec<u8> {
    use crate::der::{ENUMERATED, INTEGER, OCTETS, SEQUENCE, TIME, sequence, tlv};
    let text = tlv(0x16, text.as_bytes());
    let empty = sequence(&[]);
    let time = tlv(TIME, b"20270115080000Z");
    let signature = tlv(crate::der::BITS, &[0]);
    match kind {
        Evidence::Certificate => {
            let signed = sequence(&[&tlv(INTEGER, &[1]), &empty, &text]);
            sequence(&[&signed, &empty, &signature])
        }
        Evidence::Crl => {
            let signed = sequence(&[&empty, &sequence(&[&text]), &time]);
            sequence(&[&signed, &empty, &signature])
        }
        Evidence::Ocsp => {
            let signed = sequence(&[&text, &time, &empty]);
            let basic = sequence(&[&signed, &empty, &signature]);
            let named = crate::mint::name("1.3.6.1.5.5.7.48.1.1");
            let answer = tlv(SEQUENCE, &[named, tlv(OCTETS, &basic)].concat());
            sequence(&[&tlv(ENUMERATED, &[0]), &tlv(0xa0, &answer)])
        }
    }
}

/// Append objects the way a program with a classic table does.
pub(super) fn update(before: &[u8], objects: &[(u32, &str)], trailer: &str) -> Vec<u8> {
    let mut out = before.to_vec();
    let mut table = String::new();
    let text = String::from_utf8_lossy(before);
    let mut size = text
        .rfind("/Size ")
        .and_then(|at| text[at + 6..].split(' ').next()?.parse().ok())
        .unwrap_or(9);
    for (number, body) in objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").into_bytes());
        size = size.max(number + 1);
    }
    let at = out.len();
    let previous = if before.starts_with(b"%PDF") && before.len() > 20 {
        format!("/Prev {}", last_xref(before))
    } else {
        String::new()
    };
    out.extend(
        format!(
            "xref\n{table}trailer\n<< /Size {size} /Root 1 0 R /Info 5 0 R {previous} {trailer} >>\nstartxref\n{at}\n%%EOF\n"
        )
        .into_bytes(),
    );
    out
}

pub(super) fn last_xref(pdf: &[u8]) -> usize {
    let text = String::from_utf8_lossy(pdf);
    let tail = &text[text.rfind("startxref").expect("a cross-reference") + 9..];
    tail.split_whitespace()
        .next()
        .and_then(|number| number.parse().ok())
        .expect("a number")
}

/// One page with a drawing, a note and, in the second form, a drawn place
/// for a signature.
pub(super) fn paper_with(catalog: &str, page: &str) -> Vec<u8> {
    update(
        b"%PDF-1.7\n",
        &[
            (1, catalog),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page),
            (4, DRAWING),
            (5, "<< /Title (Report 7) /Producer (ours) >>"),
            (6, NOTE),
            (7, PLACE),
            (
                8,
                "<< /Type /Metadata /Subtype /XML /Length 45 >>\nstream\n<x:x><dc:title>Report 7</dc:title></x:x>     \nendstream",
            ),
        ],
        "",
    )
}

pub(super) fn paper() -> Vec<u8> {
    paper_with("<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R >>", PAGE)
}

fn paper_with_a_place() -> Vec<u8> {
    paper_with(
        "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [7 0 R] >> >>",
        &PAGE.replace("[6 0 R]", "[6 0 R 7 0 R]"),
    )
}

/// The same page behind a compressed cross-reference and an object stream.
pub(super) fn packed_paper() -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ];
    let mut header = String::new();
    let mut held = String::new();
    for (index, body) in bodies.iter().enumerate() {
        header.push_str(&format!("{} {} ", index + 1, held.len()));
        held.push_str(body);
        held.push(' ');
    }
    let packed = deflate(format!("{header}{held}").as_bytes());
    let container_at = out.len();
    out.extend(
        format!(
            "4 0 obj\n<< /Type /ObjStm /N 3 /First {} /Filter /FlateDecode /Length {} >>\nstream\n",
            header.len(),
            packed.len()
        )
        .into_bytes(),
    );
    out.extend(packed);
    out.extend(b"\nendstream\nendobj\n");
    let at = out.len();
    let mut rows = Vec::new();
    let mut above = [0u8; 4];
    for row in [
        [0, 0, 0, 0],
        [2, 0, 4, 0],
        [2, 0, 4, 1],
        [2, 0, 4, 2],
        [1, (container_at >> 8) as u8, container_at as u8, 0],
        [1, (at >> 8) as u8, at as u8, 0],
    ] {
        rows.push(2);
        rows.extend((0..4).map(|index: usize| u8::wrapping_sub(row[index], above[index])));
        above = row;
    }
    let packed = deflate(&rows);
    out.extend(
        format!(
            "5 0 obj\n<< /Type /XRef /W [1 2 1] /Size 6 /Root 1 0 R /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 4 >> /Length {} >>\nstream\n",
            packed.len()
        )
        .into_bytes(),
    );
    out.extend(packed);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF").into_bytes());
    out
}

pub(super) fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("in memory");
    encoder.finish().expect("in memory")
}

/// What the product hands out: a classic table, no form, no packed objects,
/// and no line end after the last word.
pub(super) fn typst_page() -> Vec<u8> {
    let engine = typst_as_lib::TypstEngine::builder()
        .main_file(
            "#set document(title: \"Report 7\", author: \"Lab\", keywords: (\"waste\", \"pH\"))\n#set page(width: 140pt, height: 90pt)\n= Hello\n",
        )
        .fonts(xlarge_platform::fonts::typst())
        .build();
    let document = engine
        .compile::<typst_layout::PagedDocument>()
        .output
        .expect("typst compiled the page");
    typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default()).expect("typst wrote the pdf")
}

pub(super) fn sign(original: &[u8], before: &[u8], kind: Kind) -> Vec<u8> {
    let file = File::read(original, before).expect("reads");
    append_field(&file, &[], kind, 64)
        .expect("a place for the signature")
        .embed(b"a signature")
        .expect("fits")
}

pub(super) fn read<'a>(original: &[u8], signed: &'a [u8]) -> Result<Judged<'a>, Refusal> {
    judge(&File::read(original, signed)?)
}

pub(super) fn refusal(original: &[u8], signed: &[u8]) -> &'static str {
    match read(original, signed) {
        Ok(_) => "accepted",
        Err(refusal) => refusal.key(),
    }
}

/// A signature another program writes: every object by hand, the form in an
/// object of its own, the information and the metadata written again.
pub(super) fn by_hand(original: &[u8], changes: &[(u32, &str)]) -> Vec<u8> {
    let mut objects: Vec<(u32, &str)> = vec![
        (
            1,
            "<< /Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Metadata 8 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >> >>",
        ),
        (
            3,
            "<</Annots[6 0 R 21 0 R]/Contents 4 0 R/MediaBox[0 0 200.0 200]/Parent 2 0 R/Type/Page>>",
        ),
        (
            5,
            "<< /Title (Report\\0407) /Producer (theirs) /ModDate (D:2026) >>",
        ),
        (
            8,
            "<< /Type /Metadata /Subtype /XML /Length 50 >>\nstream\n<x:x><y>now</y><dc:title>Report 7</dc:title></x:x>\nendstream",
        ),
        (
            20,
            "<< /Fields [21 0 R] /SigFlags 3 /DA (/Helv 0 Tf 0 g) /DR << /Font 23 0 R >> >>",
        ),
        (
            21,
            "<< /FT /Sig /T (Signature1) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R /AP << /N 24 0 R >> >>",
        ),
        (
            22,
            "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange [0 1111111111 2222222222 3333333333] /M (D:2026) /Contents <616263000000> >>",
        ),
        (
            23,
            "<< /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        ),
        (
            24,
            "<< /Type /XObject /Subtype /Form /BBox [0 0 0 0] /Length 0 >>\nstream\n\nendstream",
        ),
    ];
    for (number, body) in changes {
        objects.retain(|(known, _)| known != number);
        if !body.is_empty() {
            objects.push((*number, body));
        }
    }
    cover(update(original, &objects, ""))
}

/// Write the byte range of the last signature in the file.
pub(super) fn cover(mut pdf: Vec<u8>) -> Vec<u8> {
    let find = |pdf: &[u8], word: &[u8]| pdf.windows(word.len()).rposition(|found| found == word);
    let Some(range_at) = find(&pdf, b"1111111111 2222222222 3333333333") else {
        return pdf;
    };
    let Some(at) = find(&pdf, b"/Contents <") else {
        return pdf;
    };
    let start = at + 10;
    let end = start
        + pdf[start..]
            .iter()
            .position(|byte| *byte == b'>')
            .expect("an end")
        + 1;
    let numbers = format!("{start:010} {end:010} {:010}", pdf.len() - end);
    pdf[range_at..range_at + numbers.len()].copy_from_slice(numbers.as_bytes());
    pdf
}

#[test]
fn a_signature_is_read_from_every_form_of_file() {
    for original in [paper(), paper_with_a_place(), packed_paper(), typst_page()] {
        let signed = sign(&original, &original, Kind::Approval);
        assert!(signed.starts_with(&original));
        let judged = read(&original, &signed).expect("a signature and nothing else");
        assert!(judged.approval.contents.starts_with(b"a signature"));
        assert!(judged.approval.pades);
        assert_eq!(judged.approval.end, signed.len());
        assert!(judged.stamps.is_empty() && judged.evidence.is_empty());

        let file = File::read(&original, &signed).expect("reads");
        let [answer, list, certificate] =
            [Evidence::Ocsp, Evidence::Crl, Evidence::Certificate].map(|kind| piece(kind, "x"));
        let evidence = [
            (Evidence::Ocsp, answer.clone()),
            (Evidence::Crl, list.clone()),
        ];
        let kept = append_evidence(&file, &evidence).expect("evidence");
        let stamped = sign(&original, &kept, Kind::Stamp);
        let file = File::read(&original, &stamped).expect("reads");
        let more = append_evidence(&file, &[(Evidence::Certificate, certificate.clone())])
            .expect("more evidence");
        let judged = read(&original, &more).expect("evidence and a stamp");
        assert_eq!(judged.stamps.len(), 1);
        assert_eq!(judged.stamps[0].revision, 2);
        let found: Vec<_> = judged
            .evidence
            .iter()
            .map(|item| (item.kind, item.revision, &*item.bytes))
            .collect();
        assert_eq!(
            found,
            [
                (Evidence::Ocsp, 1, &answer[..]),
                (Evidence::Crl, 1, &list),
                (Evidence::Certificate, 3, &certificate),
            ]
        );
    }
}

#[test]
fn a_program_that_writes_everything_its_own_way_is_read() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let judged = read(&original, &signed).expect("a signature and nothing else");
    assert_eq!(judged.approval.contents, b"abc\0\0\0");
}

#[test]
fn a_field_we_left_empty_may_show_the_signature() {
    let original = paper_with_a_place();
    let form = "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [7 0 R] /SigFlags 3 >> >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 7 0 R]");
    let filled = PLACE.replace(">>", "/V 22 0 R /AP << /N 24 0 R >> >>");
    let parts = [
        (1, form),
        (3, page.as_str()),
        (7, filled.as_str()),
        (20, ""),
        (21, ""),
        (23, ""),
    ];
    read(&original, &by_hand(&original, &parts)).expect("a signature in its place");

    let moved = filled.replace("[10 10 90 40]", "[0 0 200 200]");
    let parts = [
        (1, form),
        (3, page.as_str()),
        (7, moved.as_str()),
        (20, ""),
        (21, ""),
        (23, ""),
    ];
    assert_eq!(
        refusal(&original, &by_hand(&original, &parts)),
        messages::CONTENT_CHANGED
    );
}

#[test]
fn an_update_that_hides_or_replaces_content_is_refused() {
    let original = paper();
    let field = "<< /FT /Sig /T (Signature1) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R";
    let sig = "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange [0 1111111111 2222222222 3333333333] /Contents <616263000000>";
    let cases: Vec<(&str, u32, String, &str)> = vec![
        ("the drawing under its old number", 4, DRAWING.replace("6.5", "9.5"), messages::CONTENT_CHANGED),
        ("the note", 6, NOTE.replace("seen", "gone"), messages::CONTENT_CHANGED),
        ("the page tree", 2, "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>".into(), messages::CONTENT_CHANGED),
        ("the page's contents", 3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 24 0 R /Annots [6 0 R 21 0 R] >>".into(), messages::CONTENT_CHANGED),
        ("the page's size", 3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Annots [6 0 R 21 0 R] >>".into(), messages::CONTENT_CHANGED),
        ("a note taken away", 3, PAGE.replace("[6 0 R]", "[21 0 R]"), messages::CONTENT_CHANGED),
        ("a note added", 3, PAGE.replace("[6 0 R]", "[6 0 R 21 0 R 24 0 R]"), messages::CONTENT_CHANGED),
        ("an action on opening", 1, "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm 20 0 R /OpenAction 24 0 R >>".into(), messages::CONTENT_CHANGED),
        ("other pages", 1, "<< /Type /Catalog /Pages 24 0 R /Metadata 8 0 R /AcroForm 20 0 R >>".into(), messages::CONTENT_CHANGED),
        (
            "objects behind the extensions",
            1,
            "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm 20 0 R /Extensions << /X 25 0 R >> >>".into(),
            messages::SOMETHING_ADDED,
        ),
        ("no metadata", 1, "<< /Type /Catalog /Pages 2 0 R /AcroForm 20 0 R >>".into(), messages::CONTENT_CHANGED),
        ("another title", 5, "<< /Title (Report 8) /Producer (ours) >>".into(), messages::CONTENT_CHANGED),
        ("another title in the metadata", 8, "<< /Type /Metadata /Subtype /XML /Length 40 >>\nstream\n<x:x><dc:title>Report 8</dc:title></x:x>\nendstream".into(), messages::CONTENT_CHANGED),
        ("a text field", 20, "<< /Fields [21 0 R 30 0 R] /SigFlags 3 >>".into(), messages::SOMETHING_ADDED),
        ("a reader that redraws", 20, "<< /Fields [21 0 R] /NeedAppearances true >>".into(), messages::CONTENT_CHANGED),
        ("a form in another language", 20, "<< /Fields [21 0 R] /XFA 24 0 R >>".into(), messages::CONTENT_CHANGED),
        ("an object nothing uses", 25, "(hidden)".into(), messages::SOMETHING_ADDED),
        ("an action on the field", 21, format!("{field} /AA << /E 24 0 R >> >>"), messages::SOMETHING_ADDED),
        ("a drawing on the page", 21, format!("{field} >>").replace("[0 0 0 0]", "[0 0 200 200]"), messages::DRAWN),
        ("a field that is not a signature", 21, format!("{field} >>").replace("/FT /Sig", "/FT /Tx"), messages::CONTENT_CHANGED),
        ("a field nobody signed", 21, format!("{field} >>").replace("/V 22 0 R", ""), messages::SOMETHING_ADDED),
        ("a certifying signature", 22, format!("{sig} /Reference [<< /TransformMethod /DocMDP >>] >>"), messages::CERTIFYING),
        ("permissions", 1, "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm 20 0 R /Perms << /DocMDP 22 0 R >> >>".into(), messages::CERTIFYING),
        ("another kind of signature", 22, format!("{sig} >>").replace("ETSI.CAdES.detached", "adbe.x509.rsa_sha1"), messages::SIGNATURE_UNREADABLE),
        ("contents that are not digits", 22, format!("{sig} >>").replace("<616263000000>", "(abc)"), messages::NOT_COVERED),
        ("a range with a hole", 22, format!("{sig} >>").replace("[0 1111111111", "[5 1111111111"), messages::NOT_COVERED),
        ("a range that stops early", 22, format!("{sig} >>").replace("1111111111 2222222222 3333333333", "300 400 20"), messages::NOT_COVERED),
        ("a range past the end", 22, format!("{sig} >>").replace("1111111111 2222222222 3333333333", "9999999999 9999999999 9999999999"), messages::NOT_COVERED),
    ];
    for (name, number, body, expected) in cases {
        let signed = by_hand(&original, &[(number, &body)]);
        assert_eq!(refusal(&original, &signed), expected, "{name}");
    }
}

#[test]
fn nothing_but_evidence_may_follow_the_signature() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    read(&original, &signed).expect("signed");
    let page = "<</Annots[6 0 R 21 0 R 30 0 R]/Contents 4 0 R/MediaBox[0 0 200.0 200]/Parent 2 0 R/Type/Page>>";
    for (name, objects) in [
        ("a new drawing", vec![(4, DRAWING.replace("6.5", "9.5"))]),
        ("a new note", vec![(3, page.to_string()), (30, NOTE.to_string())]),
        ("another appearance", vec![(24, "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream".into())]),
        ("the signature itself", vec![(22, "<< /Type /Sig >>".into())]),
        ("a loose object", vec![(30, "(hidden)".into())]),
        ("the field drawn", vec![(21, "<< /FT /Sig /T (Signature1) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 200 200] /F 132 /P 3 0 R /AP << /N 24 0 R >> >>".into())]),
    ] {
        let objects: Vec<(u32, &str)> = objects.iter().map(|(n, body)| (*n, body.as_str())).collect();
        assert_eq!(
            refusal(&original, &update(&signed, &objects, "")),
            messages::ADDED_AFTER,
            "{name}"
        );
    }
    let catalog = |more: &str| {
        format!(
            "<< /Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Metadata 8 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >> {more} >>"
        )
    };
    // Evidence is a store of streams, not a door to anything else.
    let loose = catalog("/DSS << /Certs [30 0 R] /Names 31 0 R >>");
    let objects = [
        (1, loose.as_str()),
        (30, "<< /Length 1 >>\nstream\nx\nendstream"),
        (31, "(x)"),
    ];
    assert_eq!(
        refusal(&original, &update(&signed, &objects, "")),
        messages::ADDED_AFTER
    );
}

#[test]
fn an_object_the_signature_shows_cannot_be_swapped_as_evidence() {
    let original = paper_with_a_place();
    let form = "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [7 0 R] >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 7 0 R]");
    let filled = PLACE.replace(">>", "/V 22 0 R /AP << /N 24 0 R >> >>");
    let shared = format!("{form} /DSS << /Certs [24 0 R] >> >>");
    let drawing =
        "<< /Type /XObject /Subtype /Form /BBox [0 0 80 30] /Length 1 >>\nstream\nQ\nendstream";
    let sign = |catalog: &str, drawing: &str| {
        by_hand(
            &original,
            &[
                (1, catalog),
                (3, &page),
                (7, &filled),
                (20, ""),
                (21, ""),
                (23, ""),
                (24, drawing),
            ],
        )
    };
    // A drawing is no certificate, and does not become one.
    let both = sign(&shared, drawing);
    assert_eq!(refusal(&original, &both), messages::SOMETHING_ADDED);
    let signed = sign(&format!("{form} >>"), drawing);
    read(&original, &signed).expect("a drawing");
    for swapped in [
        drawing.replace("\nQ\n", "\nq\n"),
        super::forged::stream("", &certificate("x")),
    ] {
        let swapped = update(&signed, &[(1, &shared), (24, &swapped)], "");
        assert_eq!(refusal(&original, &swapped), messages::ADDED_AFTER);
    }

    // Neither can an object that was left out on purpose arrive later.
    let hole = drawing.replace("/Length", "/Resources 40 0 R /Length");
    let signed = sign(&format!("{form} >>"), &hole);
    let later = format!("{form} /DSS << /Certs [40 0 R] >> >>");
    let objects = [(1, later.as_str()), (40, drawing)];
    assert_eq!(
        refusal(&original, &update(&signed, &objects, "")),
        messages::ADDED_AFTER
    );
}

#[test]
fn a_second_signature_or_none_is_refused() {
    let original = paper();
    let once = sign(&original, &original, Kind::Approval);
    let twice = sign(&original, &once, Kind::Approval);
    assert_eq!(refusal(&original, &twice), messages::MORE_THAN_ONE);
    assert_eq!(refusal(&once, &twice), messages::MORE_THAN_ONE);
    assert_eq!(refusal(&original, &original), messages::NO_SIGNATURE);
    let stamp = sign(&original, &original, Kind::Stamp);
    assert_eq!(refusal(&original, &stamp), messages::SOMETHING_ADDED);
}

#[test]
fn another_file_or_a_rewritten_one_is_refused() {
    let original = paper();
    let mut other = sign(&original, &original, Kind::Approval);
    other[40] ^= 1;
    assert_eq!(refusal(&original, &other), messages::NOT_OUR_FILE);
    assert_eq!(
        refusal(&original, &original[..original.len() - 9]),
        messages::NOT_OUR_FILE
    );
    assert_eq!(refusal(b"", b"%PDF-1.7"), messages::NOT_OUR_FILE);
}

#[test]
fn bytes_that_belong_to_nothing_are_refused() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    for (name, bytes) in [
        ("words at the end", [&signed[..], b"hello"].concat()),
        ("another file at the end", [&signed[..], &original].concat()),
        ("another end", [&signed[..], b"%%EOF\n"].concat()),
        (
            "an object the table does not name",
            cover_hidden(&original, "31 0 obj\n(hidden)\nendobj\n"),
        ),
        (
            "a second copy the table does not name",
            cover_hidden(&original, &format!("4 0 obj\n{DRAWING}\nendobj\n")),
        ),
    ] {
        assert_eq!(refusal(&original, &bytes), messages::UNREADABLE, "{name}");
    }
    let spaces = [&signed[..], b" "].concat();
    assert_eq!(refusal(&original, &spaces), messages::NOT_COVERED);
    let freed = update(&signed, &[], "");
    let freed = String::from_utf8_lossy(&freed[signed.len()..])
        .replace("xref\ntrailer", "xref\n6 1\n0000000000 00001 f \ntrailer");
    let freed = [&signed[..], freed.as_bytes()].concat();
    assert_eq!(refusal(&original, &freed), messages::CONTENT_CHANGED);
}

/// A signed update with bytes in front that its table keeps quiet about.
fn cover_hidden(original: &[u8], hidden: &str) -> Vec<u8> {
    let before = [original, hidden.as_bytes()].concat();
    by_hand(&before, &[])
}

/// Cut anywhere, flipped anywhere, or not a PDF at all: a refusal each time.
#[test]
fn truncated_and_random_files_are_refused_and_nothing_panics() {
    let mut noise = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        noise
    };
    for original in [paper(), packed_paper()] {
        let signed = sign(&original, &original, Kind::Approval);
        for end in original.len()..signed.len() {
            assert_ne!(
                refusal(&original, &signed[..end]),
                "accepted",
                "cut at {end}"
            );
        }
        for end in 0..original.len() {
            let _ = refusal(&original[..end], &signed);
            let _ = refusal(&original[..end], &original[..end]);
        }
        for at in 0..signed.len() {
            for flip in [1u8, 0x10, 0x80] {
                let mut other = signed.clone();
                other[at] ^= flip;
                let _ = refusal(&original, &other);
                let _ = refusal(&other[..original.len()], &other);
            }
        }
        for length in 0..600usize {
            let tail: Vec<u8> = (0..length).map(|_| next() as u8).collect();
            let loaded = [&original[..], &tail].concat();
            assert_ne!(refusal(&original, &loaded), "accepted");
            assert_ne!(refusal(&tail, &tail), "accepted");
        }
    }
}

#[test]
fn a_small_file_that_opens_into_a_huge_one_is_refused() {
    let original = paper();
    let bomb = deflate(&vec![0u8; 80 * 1024 * 1024]);
    let mut loaded = original.clone();
    let at = loaded.len();
    loaded.extend(
        format!(
            "20 0 obj\n<< /Type /XRef /W [1 2 1] /Size 21 /Root 1 0 R /Prev {} /Filter /FlateDecode /Length {} >>\nstream\n",
            last_xref(&original),
            bomb.len()
        )
        .into_bytes(),
    );
    loaded.extend(bomb);
    loaded.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF").into_bytes());
    assert_eq!(refusal(&original, &loaded), messages::TOO_LARGE);
}
