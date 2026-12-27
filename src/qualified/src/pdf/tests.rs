use std::io::Write;

use super::changes::Signature;
use super::ours::tests::{typeset, typst};
use super::*;
use crate::check::Refusal;
use crate::messages;

const PAGE: &str =
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [6 0 R] >>";
const DRAWING: &str = "<< /Length 20 >>\nstream\n0 0 50 50 re f % 6.5\nendstream";
const NOTE: &str = "<< /Type /Annot /Subtype /Link /Rect [1 1 9 9] /Contents (seen) >>";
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
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let mut table = String::new();
    let mut size = last_size(before) as u32;
    for (number, body) in objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").into_bytes());
        size = size.max(number + 1);
    }
    let at = out.len();
    let previous = last_xref(before);
    out.extend(
        format!(
            "xref\n{table}trailer\n<< /Size {size} /Root 1 0 R /Info 5 0 R /Prev {previous} {trailer} >>\nstartxref\n{at}\n%%EOF\n"
        )
        .into_bytes(),
    );
    out
}

/// What the last trailer says the size is.
pub(crate) fn last_size(pdf: &[u8]) -> usize {
    let text = String::from_utf8_lossy(pdf);
    let tail = &text[text.rfind("/Size ").expect("a size") + 6..];
    let end = tail.find(|digit: char| !digit.is_ascii_digit());
    tail[..end.expect("an end")].parse().expect("a number")
}

pub(super) fn last_xref(pdf: &[u8]) -> usize {
    let text = String::from_utf8_lossy(pdf);
    let tail = &text[text.rfind("startxref").expect("a cross-reference") + 9..];
    tail.split_whitespace()
        .next()
        .and_then(|number| number.parse().ok())
        .expect("a number")
}

/// One page with a drawing and a note, in the shape of ours.
pub(super) fn paper_with(catalog: &str, page: &str) -> Vec<u8> {
    typeset(&[
        (1, catalog),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, page),
        (4, DRAWING),
        (5, "<< /Title (Report 7) /Producer (ours) >>"),
        (6, NOTE),
        (7, "<< /Type /StructElem /S /Document /P 1 0 R /K [] >>"),
        (
            8,
            "<< /Type /Metadata /Subtype /XML /Length 45 >>\nstream\n<x:x><dc:title>Report 7</dc:title></x:x>     \nendstream",
        ),
    ])
}

pub(super) fn paper() -> Vec<u8> {
    paper_with("<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R >>", PAGE)
}

/// The same with an empty place for a signature, under number 9.
fn paper_with_a_place() -> Vec<u8> {
    with_signature_place(&paper(), 0, [10, 10, 90, 40]).expect("a place")
}

/// A page behind a compressed cross-reference and an object stream.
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

/// What the product hands out.
pub(super) fn typst_page() -> Vec<u8> {
    typst(
        "#set document(title: \"Report 7\", author: \"Lab\", keywords: (\"waste\", \"pH\"))\n#set page(width: 140pt, height: 90pt)\n= Hello\n",
    )
}

pub(super) fn sign(original: &[u8], before: &[u8], kind: Kind) -> Vec<u8> {
    let file = File::read(original, before).expect("reads");
    append_field(&file, &[], kind, 64)
        .expect("a place for the signature")
        .embed(b"a signature")
        .expect("fits")
}

pub(super) fn read(original: &[u8], signed: &[u8]) -> Result<Signature, Refusal> {
    judge(&File::read(original, signed)?)
}

/// A good file of ours with all that stands behind its signature.
pub(super) fn whole<'a>(original: &[u8], lasting: &'a [u8]) -> File<'a> {
    let mut file = File::read(original, lasting).expect("reads");
    read_tail(&mut file, lasting).expect("ours");
    file
}

/// What the reader of one revision says to each that stands behind `before`,
/// whoever wrote it and whatever it says.
pub(super) fn reads_on(original: &[u8], before: &[u8], more: &[u8]) -> &'static str {
    let read = || {
        let mut file = File::read(original, before)?;
        file.bytes = more;
        while file.end() < more.len() {
            let revision = file.revision(file.end())?;
            file.revisions.push(revision);
        }
        Ok(())
    };
    read().map_or_else(|refusal: Refusal| refusal.key(), |()| "accepted")
}

/// Where the byte range of the first signature after our bytes ends, found
/// without this crate.
fn covered_to(original: &[u8], file: &[u8]) -> usize {
    let word = b"/ByteRange";
    let mut words = file[original.len()..].windows(word.len());
    let at = original.len() + words.position(|found| found == word).expect("a range");
    let text = String::from_utf8_lossy(&file[at + word.len()..at + 120]).into_owned();
    let inside = text.split(['[', ']']).nth(1).expect("a list");
    let numbers: Vec<usize> = inside
        .split_whitespace()
        .map(|number| number.parse().expect("a number"))
        .collect();
    numbers[2] + numbers[3]
}

/// Somebody put something behind the signature. The file is taken, what is
/// kept of it are the bytes the signature covers and not one more, and what we
/// write behind them is what we write for a file that never had it. A stored
/// file that has it does not last.
#[track_caller]
pub(super) fn is_cut_off(name: &str, original: &[u8], forged: &[u8]) {
    let kept = &forged[..covered_to(original, forged)];
    assert!(kept.len() < forged.len(), "{name}: nothing is behind it");
    let read = File::read(original, forged).unwrap_or_else(|refusal| {
        panic!("{name}: {}", refusal.key());
    });
    assert_eq!(judge(&read).err(), None, "{name}");
    assert!(read.bytes == kept, "{name}: other bytes are kept");
    let alone = File::read(original, kept).expect("reads");
    let certificate = certificate("ours");
    let evidence = [(Evidence::Certificate, certificate.as_bytes())];
    let [one, other] = [&read, &alone].map(|file| {
        let prepared = append_field(file, &evidence, Kind::Stamp, STAMP_ROOM).expect("a field");
        prepared.embed(b"a stamp").expect("fits")
    });
    assert!(one == other && one.starts_with(kept), "{name}");
    let mut alone = alone;
    assert!(read_tail(&mut alone, &one).is_ok(), "{name}, what we wrote");
    // It is ours up to the first byte that is not.
    let mut read = read;
    assert!(read_tail(&mut read, forged).is_err(), "{name}, as ours");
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
    for original in [paper(), paper_with_a_place(), typst_page()] {
        let signed = sign(&original, &original, Kind::Approval);
        assert!(signed.starts_with(&original));
        let approval = read(&original, &signed).expect("a signature and nothing else");
        assert!(approval.contents.starts_with(b"a signature"));
        assert!(approval.pades);

        let mut file = File::read(&original, &signed).expect("reads");
        assert_eq!(file.bytes.len(), signed.len());
        let [answer, list, certificate] =
            [Evidence::Ocsp, Evidence::Crl, Evidence::Certificate].map(|kind| piece(kind, "x"));
        let evidence = [(Evidence::Ocsp, &answer[..]), (Evidence::Crl, &list)];
        let stamped = append_field(&file, &evidence, Kind::Stamp, STAMP_ROOM)
            .and_then(|prepared| prepared.embed(b"a stamp"))
            .expect("evidence and a stamp");
        read_tail(&mut file, &stamped).expect("ours");
        let more = append_evidence(&file, &[(Evidence::Certificate, &certificate)])
            .expect("more evidence");
        let mut file = File::read(&original, &more).expect("reads");
        let tail = read_tail(&mut file, &more).expect("ours");
        assert_eq!((tail.revisions, tail.stamps.len()), (2, 1));
        assert!(tail.stamps[0].token.starts_with(b"a stamp"));
        assert_eq!(tail.stamps[0].end, stamped.len());
        let found: Vec<_> = tail
            .evidence
            .iter()
            .map(|item| (item.kind, item.revision, item.bytes))
            .collect();
        assert_eq!(
            found,
            [
                (Evidence::Ocsp, 0, &answer[..]),
                (Evidence::Crl, 0, &list),
                (Evidence::Certificate, 1, &certificate),
            ]
        );
    }
}

/// The writer knows the bytes before it and the pieces, and nothing else.
#[test]
fn the_same_pieces_give_the_same_bytes() {
    let original = typst_page();
    let signed = sign(&original, &original, Kind::Approval);
    let list = piece(Evidence::Crl, "x");
    let write = |list: &[u8]| {
        let file = File::read(&original, &signed).expect("reads");
        append_evidence(&file, &[(Evidence::Crl, list)]).expect("evidence")
    };
    assert!(write(&list) == write(&list));
    // Another piece shows in more than its own place.
    let other = piece(Evidence::Crl, "y");
    let (one, two) = (write(&list), write(&other));
    let differing = one.iter().zip(&two).filter(|(one, two)| one != two).count();
    assert!(differing > 1, "{differing}");
}

#[test]
fn a_program_that_writes_everything_its_own_way_is_read() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let approval = read(&original, &signed).expect("a signature and nothing else");
    assert_eq!(approval.contents, b"abc\0\0\0");
}

#[test]
fn a_field_we_left_empty_may_show_the_signature() {
    let original = paper_with_a_place();
    let form = "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [9 0 R] /SigFlags 3 >> >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 9 0 R]");
    let filled = PLACE.replace(">>", "/V 22 0 R /AP << /N 24 0 R >> >>");
    let parts = [
        (1, form),
        (3, page.as_str()),
        (9, filled.as_str()),
        (20, ""),
        (21, ""),
        (23, ""),
    ];
    read(&original, &by_hand(&original, &parts)).expect("a signature in its place");

    let moved = filled.replace("[10 10 90 40]", "[0 0 200 200]");
    let parts = [
        (1, form),
        (3, page.as_str()),
        (9, moved.as_str()),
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
fn what_follows_the_signature_is_cut_off() {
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
        is_cut_off(name, &original, &update(&signed, &objects, ""));
    }
    let catalog = |more: &str| {
        format!(
            "<< /Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Metadata 8 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >> {more} >>"
        )
    };
    let loose = catalog("/DSS << /Certs [30 0 R] /Names 31 0 R >>");
    let objects = [
        (1, loose.as_str()),
        (30, "<< /Length 1 >>\nstream\nx\nendstream"),
        (31, "(x)"),
    ];
    is_cut_off("a store", &original, &update(&signed, &objects, ""));
}

#[test]
fn an_object_the_signature_shows_cannot_be_swapped_as_evidence() {
    let original = paper_with_a_place();
    let form = "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [9 0 R] /SigFlags 3 >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 9 0 R]");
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
                (9, &filled),
                (20, ""),
                (21, ""),
                (23, ""),
                (24, drawing),
            ],
        )
    };
    // No evidence stands before the signature.
    let both = sign(&shared, drawing);
    assert_eq!(refusal(&original, &both), messages::CONTENT_CHANGED);
    let signed = sign(&format!("{form} >>"), drawing);
    read(&original, &signed).expect("a drawing");
    for swapped in [
        drawing.replace("\nQ\n", "\nq\n"),
        super::forged::stream("", &certificate("x")),
    ] {
        let swapped = update(&signed, &[(1, &shared), (24, &swapped)], "");
        is_cut_off("a drawing", &original, &swapped);
    }

    // Our own evidence does not become what was left out on purpose.
    let hole = drawing.replace("/Length", "/Resources 40 0 R /Length");
    let signed = sign(&format!("{form} >>"), &hole);
    assert_eq!(refusal(&original, &signed), messages::SOMETHING_ADDED);
}

#[test]
fn one_signature_is_asked_for() {
    let original = paper();
    let once = sign(&original, &original, Kind::Approval);
    let twice = sign(&original, &once, Kind::Approval);
    is_cut_off("another signature behind it", &original, &twice);
    assert_eq!(refusal(&once, &twice), messages::NOT_WRITTEN_HERE);
    assert_eq!(refusal(&original, &original), messages::NO_SIGNATURE);
    let stamp = sign(&original, &original, Kind::Stamp);
    assert_eq!(refusal(&original, &stamp), messages::SOMETHING_ADDED);
    // Two that each cover all but themselves.
    let catalog =
        "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm << /Fields [21 0 R 25 0 R] >> >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 21 0 R 25 0 R]");
    let field =
        "<< /FT /Sig /T (Two) /V 26 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R >>";
    let first = by_hand(
        &original,
        &[
            (1, catalog),
            (3, &page),
            (20, ""),
            (23, ""),
            (25, field),
            (
                26,
                "<< /Type /Sig /SubFilter /ETSI.CAdES.detached /ByteRange [0 0000000001 0000000002 0000000003] /Contents <616263> >>",
            ),
        ],
    );
    let at = |word: &[u8]| first.windows(word.len()).rposition(|found| found == word);
    let start = at(b"/Contents <616263>").expect("the second") + 10;
    let range = at(b"0000000001 0000000002").expect("its range");
    let mut both = first.clone();
    let numbers = format!(
        "{start:010} {:010} {:010}",
        start + 8,
        both.len() - start - 8
    );
    both[range..range + numbers.len()].copy_from_slice(numbers.as_bytes());
    // Which of them is by hand and which by `cover` is the same to the reader.
    let both = cover_first(both);
    assert_eq!(refusal(&original, &both), messages::MORE_THAN_ONE);
}

/// Write the byte range of the first of two signatures.
fn cover_first(mut pdf: Vec<u8>) -> Vec<u8> {
    let at = |word: &[u8]| pdf.windows(word.len()).position(|found| found == word);
    let start = at(b"/Contents <616263000000>").expect("the first") + 10;
    let range = at(b"/ByteRange [0 ").expect("its range") + 14;
    let end = start + 14;
    let numbers = format!("{start:010} {end:010} {:010}", pdf.len() - end);
    pdf[range..range + numbers.len()].copy_from_slice(numbers.as_bytes());
    pdf
}

/// iText 8 saves an empty field before it signs in it. That is the one thing
/// that may come before the signed revision.
#[test]
fn an_empty_field_may_be_saved_before_it_is_signed() {
    let original = paper();
    let catalog = "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /AcroForm 20 0 R >>";
    let page = PAGE.replace("[6 0 R]", "[6 0 R 21 0 R]");
    let field = "<< /FT /Sig /T (S) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R >>";
    let form = "<< /Fields [21 0 R] >>";
    let signed_field = field.replace("/FT", "/V 22 0 R /FT");
    let signature = "<< /Type /Sig /SubFilter /ETSI.CAdES.detached /ByteRange [0 1111111111 2222222222 3333333333] /Contents <616263000000> >>";
    let first: Vec<(u32, &str)> = vec![(1, catalog), (3, &page), (20, form), (21, field)];
    let then: Vec<(u32, &str)> = vec![(21, &signed_field), (22, signature)];
    let with = |first: &[(u32, &str)], more: &[(u32, &str)], then: &[(u32, &str)]| {
        let mut objects = first.to_vec();
        for (number, body) in more {
            objects.retain(|(known, _)| known != number);
            objects.push((*number, body));
        }
        let before = update(&original, &objects, "");
        refusal(&original, &cover(update(&before, then, "")))
    };
    assert_eq!(with(&first, &[], &then), "accepted");
    let seen = field.replace("[0 0 0 0]", "[0 0 90 90]");
    let two = "<< /Fields [21 0 R 24 0 R] >>";
    let both = PAGE.replace("[6 0 R]", "[6 0 R 21 0 R 24 0 R]");
    let stored = catalog.replace(" >>", " /DSS << /Certs [24 0 R] >> >>");
    let whole = certificate("x");
    let kept = super::forged::stream("", &whole);
    let title = "<< /Title (Report 8) /Producer (ours) >>";
    let right = "<< /Title (Report 7) /Producer (ours) >>";
    let back = (5, right);
    let mut restored = then.clone();
    restored.push(back);
    for (name, more, then) in [
        ("a field that is seen", vec![(21, &*seen)], &then),
        (
            "two fields",
            vec![(3, &*both), (20, two), (24, field)],
            &then,
        ),
        ("evidence", vec![(1, &*stored), (24, &*kept)], &then),
        ("a loose object", vec![(24, "(hidden)")], &then),
        ("another title", vec![(5, title)], &then),
        ("another title for a while", vec![(5, title)], &restored),
        ("a drawing for a while", vec![(4, "<< >>")], &then),
    ] {
        assert_ne!(with(&first, &more, then), "accepted", "{name}");
    }
    // Nothing but a field, and the field that is signed.
    assert_ne!(
        with(
            &[],
            &[back],
            &[
                (1, catalog),
                (3, &page),
                (20, form),
                (21, &signed_field),
                (22, signature)
            ]
        ),
        "accepted"
    );
    let other = [
        (20, two),
        (3, &*both),
        (24, &*signed_field),
        (22, signature),
    ];
    assert_ne!(with(&first, &[], &other), "accepted", "in another field");
    // One revision before the signed one, and not two.
    let before = update(&update(&original, &first, ""), &[(21, field)], "");
    let late = cover(update(&before, &then, ""));
    assert_eq!(refusal(&original, &late), messages::SOMETHING_ADDED);
}

/// What stands behind the signature of a stored file is what we write there:
/// a stamp first, in our room for one, and each piece what its list says.
#[test]
fn evidence_we_would_not_write_is_not_ours() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let file = File::read(&original, &signed).expect("reads");
    let good = piece(Evidence::Certificate, "x");
    let stamped = |kind, bytes: &[u8]| {
        let prepared = append_field(&file, &[(kind, bytes)], Kind::Stamp, STAMP_ROOM);
        let pdf = prepared.and_then(|prepared| prepared.embed(b"a stamp"));
        let pdf = pdf.expect("a stamp");
        let mut file = File::read(&original, &pdf).expect("reads");
        read_tail(&mut file, &pdf).map_or_else(|refusal| refusal.key(), |_| "accepted")
    };
    assert_eq!(stamped(Evidence::Certificate, &good), "accepted");
    for (kind, bytes) in [
        (Evidence::Crl, good.clone()),
        (Evidence::Ocsp, good.clone()),
        (Evidence::Certificate, [&good[..], b" "].concat()),
        (Evidence::Certificate, good[..good.len() - 1].to_vec()),
        (Evidence::Certificate, b"0 0 50 50 re f".to_vec()),
    ] {
        assert_eq!(stamped(kind, &bytes), messages::ADDED_AFTER, "{kind:?}");
    }
    // Evidence alone, and a stamp with less room than ours has.
    let alone = append_evidence(&file, &[(Evidence::Certificate, &good)]).expect("evidence");
    let small = sign(&original, &signed, Kind::Stamp);
    for pdf in [alone, small] {
        let mut file = File::read(&original, &pdf).expect("reads");
        let key = read_tail(&mut file, &pdf).expect_err("not ours").key();
        assert_eq!(key, messages::ADDED_AFTER);
    }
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
    assert_eq!(refusal(b"", b"%PDF-1.7"), messages::NOT_WRITTEN_HERE);
}

#[test]
fn bytes_that_belong_to_nothing_are_refused_or_cut_off() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let freed = update(&signed, &[], "");
    let freed = String::from_utf8_lossy(&freed[signed.len()..])
        .replace("xref\ntrailer", "xref\n6 1\n0000000000 00001 f \ntrailer");
    for (name, bytes) in [
        ("words", &b"hello"[..]),
        ("another file", &original),
        ("another end", b"%%EOF\n"),
        ("a space", b" "),
        ("many", &[b' '; 9000]),
        ("a number that is freed", freed.as_bytes()),
    ] {
        is_cut_off(name, &original, &[&signed[..], bytes].concat());
        // A byte range may end at the mark itself, before the line does.
        let at_the_mark = without_the_last_line_end(&signed);
        let glued = [&at_the_mark[..], bytes].concat();
        is_cut_off(name, &original, &glued);
        assert_eq!(covered_to(&original, &glued), signed.len() - 1, "{name}");
    }
    // Whatever the first bytes behind it are, they change nothing.
    let glued = [
        &b"4 0 obj\n<< >>\nendobj\n"[..],
        b" 0 obj\n<< >>\nendobj\n",
        b"obj",
        b"endobj",
        b"stream\n",
        b"trailer\n<< /Root 9 0 R >>\n",
        b"\rtrailer << /Size 1 /Root 9 0 R >>",
        b"xref\n0 1\n",
        b"startxref\n0\n%%EOF\n",
        b"%PDF-1.7\n",
        b"\r\n\r\n\r\n",
    ];
    let bytes: Vec<u8> = (0..=u8::MAX).collect();
    for signed in [without_the_last_line_end(&signed), signed.clone()] {
        for tail in bytes.chunks(1).chain(glued) {
            let loaded = [&signed[..], tail].concat();
            let read = File::read(&original, &loaded).map(|file| file.bytes == signed);
            assert_eq!(read.ok(), Some(true), "{:?}", String::from_utf8_lossy(tail));
        }
    }
    for (name, bytes) in [
        (
            "an object the table does not name",
            "31 0 obj\n(hidden)\nendobj\n".to_string(),
        ),
        (
            "a second copy the table does not name",
            format!("4 0 obj\n{DRAWING}\nendobj\n"),
        ),
    ] {
        let hidden = cover_hidden(&original, &bytes);
        assert_eq!(refusal(&original, &hidden), messages::UNREADABLE, "{name}");
    }
}

/// The same signed file, one byte shorter, and its byte range with it.
fn without_the_last_line_end(signed: &[u8]) -> Vec<u8> {
    let (last, kept) = signed.split_last().expect("bytes");
    assert_eq!(*last, b'\n');
    let mut kept = kept.to_vec();
    let word = b"/ByteRange [0 ";
    let at = kept.windows(word.len()).rposition(|found| found == word);
    let at = at.expect("a byte range") + word.len() + 22;
    let length: usize = String::from_utf8_lossy(&kept[at..at + 10])
        .parse()
        .expect("a number");
    kept[at..at + 10].copy_from_slice(format!("{:010}", length - 1).as_bytes());
    kept
}

/// A signed update with bytes in front that its table keeps quiet about.
fn cover_hidden(original: &[u8], hidden: &str) -> Vec<u8> {
    let before = [original, b"\n", hidden.as_bytes()].concat();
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
    for original in [paper(), paper_with_a_place()] {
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
    let mut loaded = [&original[..], b"\n"].concat();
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
