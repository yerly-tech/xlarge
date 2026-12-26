//! Files somebody forged, each built here.
//!
//! Whoever attacks this crate writes any bytes after the signature. Every
//! test builds one such file and expects a refusal. The checks on what a page
//! shows are also asked alone, so that neither leans on the other.

use super::tests::{by_hand, cover, deflate, paper, paper_with, read, refusal, update};
use super::*;
use crate::messages;

const PAGE: &str = "/Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R";
const FIELD: &str =
    "/FT /Sig /T (Signature1) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R";
/// A drawing that is also a packet with our title in it.
const PACKET: &str = "<< /Type /Metadata /Subtype /XML /Length 51 >>\nstream\n0 0 9 9 re f %<x><dc:title>Report 7</dc:title></x>  \nendstream";

fn catalog(more: &str) -> String {
    format!("<< /Type /Catalog /Pages 2 0 R {more} >>")
}

/// The information in the last trailer is another object.
fn other_information(mut pdf: Vec<u8>, number: u32) -> Vec<u8> {
    let word = b"/Info 5 0 R";
    let at = pdf
        .windows(word.len())
        .rposition(|found| found == word)
        .expect("a trailer");
    pdf[at + 6] = b'0' + number as u8;
    pdf
}

/// Only the check of what a page shows, with the reasons left out.
fn shown_alone(original: &[u8], signed_in: usize, forged: &[u8]) -> &'static str {
    let read =
        File::read(original, forged).and_then(|file| super::shown::unchanged(&file, signed_in));
    read.map_or_else(|refusal| refusal.key(), |()| "accepted")
}

/// The page's drawing is written again under a reason a signature has.
#[test]
fn an_old_object_gets_no_reason_from_a_new_reference_to_it() {
    let original = paper();
    let same = catalog("/Metadata 8 0 R /AcroForm 20 0 R");
    let in_catalog = catalog("/Metadata 4 0 R /AcroForm 20 0 R");
    let form = catalog("/Metadata 8 0 R /AcroForm 4 0 R");
    let with_kids = format!("<< {FIELD} /V 22 0 R /Kids 4 0 R >>");
    let page = format!("<< {PAGE} /Annots 4 0 R >>");
    let cases: Vec<(&str, Vec<(u32, &str)>)> = vec![
        ("metadata", vec![(1, &in_catalog), (4, PACKET)]),
        (
            "the form",
            vec![
                (1, &form),
                (4, "<< /Fields [21 0 R] /SigFlags 3 >>"),
                (20, ""),
                (23, ""),
            ],
        ),
        (
            "the fields",
            vec![
                (1, &same),
                (20, "<< /Fields 4 0 R /SigFlags 3 >>"),
                (23, ""),
                (4, "[21 0 R]"),
            ],
        ),
        (
            "the kids of a field",
            vec![(1, &same), (21, &with_kids), (24, ""), (4, "[]")],
        ),
        (
            "the annotations",
            vec![(1, &same), (3, &page), (4, "[6 0 R 21 0 R]")],
        ),
        (
            "an annotation",
            vec![
                (1, &same),
                (
                    6,
                    "<< /Type /Annot /Subtype /Widget /FT /Sig /Rect [0 0 0 0] >>",
                ),
            ],
        ),
    ];
    for (name, changes) in cases {
        let forged = by_hand(&original, &changes);
        assert_eq!(
            refusal(&original, &forged),
            messages::CONTENT_CHANGED,
            "{name}"
        );
        assert_eq!(
            shown_alone(&original, 0, &forged),
            messages::CONTENT_CHANGED,
            "{name}, alone"
        );
    }
    let wiped = (4, "<< /Title (Report 7) /Producer (theirs) >>");
    let forged = other_information(by_hand(&original, &[wiped]), 4);
    assert_eq!(refusal(&original, &forged), messages::CONTENT_CHANGED);
    assert_eq!(
        shown_alone(&original, 0, &forged),
        messages::CONTENT_CHANGED
    );
}

/// The same without a key: a further revision after a good signature.
#[test]
fn nobody_replaces_a_page_after_the_signature() {
    let original = paper();
    let form = "/AcroForm 20 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >>";
    let signed = by_hand(&original, &[]);
    read(&original, &signed).expect("signed");
    let in_catalog = catalog(&format!("{form} /Metadata 4 0 R"));
    let stored = catalog(&format!("{form} /Metadata 8 0 R /DSS << /Certs [4 0 R] >>"));
    let store = catalog(&format!("{form} /Metadata 8 0 R /DSS 4 0 R"));
    let page = format!("<< {PAGE} /Annots 4 0 R >>");
    let cases: Vec<(&str, Vec<(u32, &str)>)> = vec![
        ("metadata", vec![(1, &in_catalog), (4, PACKET)]),
        (
            "a certificate",
            vec![(1, &stored), (4, "<< /Length 0 >>\nstream\n\nendstream")],
        ),
        ("the evidence", vec![(1, &store), (4, "<< /Certs [] >>")]),
        ("the annotations", vec![(3, &page), (4, "[6 0 R 21 0 R]")]),
    ];
    for (name, changes) in cases {
        let forged = update(&signed, &changes, "");
        assert_eq!(refusal(&original, &forged), messages::ADDED_AFTER, "{name}");
        assert_eq!(
            shown_alone(&original, 0, &forged),
            messages::ADDED_AFTER,
            "{name}, alone"
        );
    }
    let wiped = (4, "<< /Title (Report 7) /Producer (theirs) >>");
    let forged = other_information(update(&signed, &[wiped], ""), 4);
    assert_eq!(refusal(&original, &forged), messages::ADDED_AFTER);
    assert_eq!(shown_alone(&original, 0, &forged), messages::ADDED_AFTER);
}

/// A list of annotations that came with the signature is a page's list too.
#[test]
fn a_list_that_came_with_the_signature_takes_no_note_later() {
    let original = paper();
    let page = format!("<< {PAGE} /Annots 26 0 R >>");
    let signed = by_hand(&original, &[(3, &page), (26, "[6 0 R 21 0 R]")]);
    read(&original, &signed).expect("signed");
    assert_eq!(shown_alone(&original, 0, &signed), "accepted");
    let note = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 200 200] >>";
    let forged = update(&signed, &[(26, "[6 0 R 21 0 R 27 0 R]"), (27, note)], "");
    assert_eq!(refusal(&original, &forged), messages::ADDED_AFTER);
    assert_eq!(shown_alone(&original, 0, &forged), messages::ADDED_AFTER);
}

/// Everything a page takes from somewhere else, changed in its own place.
#[test]
fn what_a_page_shows_is_followed_wherever_it_leads() {
    let original = update(
        b"%PDF-1.7\n",
        &[
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [12 0 R] >> /OCProperties << /D 13 0 R >> >>",
            ),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources 5 0 R /MediaBox 11 0 R >>",
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents [4 0 R] /Annots 9 0 R >>",
            ),
            (4, "<< /Length 10 0 R >>\nstream\n/F Do\nendstream"),
            (5, "<< /XObject << /F 6 0 R >> /Font << /G 7 0 R >> >>"),
            (
                6,
                "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 1 >>\nstream\nn\nendstream",
            ),
            (
                7,
                "<< /Type /Font /Subtype /Type3 /CharProcs << /a 8 0 R >> >>",
            ),
            (8, "<< /Length 1 >>\nstream\nn\nendstream"),
            (9, "[12 0 R]"),
            (10, "5"),
            (11, "[0 0 200 200]"),
            (
                12,
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (Result) /V (6.5) /Rect [0 0 9 9] >>",
            ),
            (13, "<< /OFF [] >>"),
        ],
        "",
    );
    let original = other_information(original, 0);
    let signature = "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange [0 1111111111 2222222222 3333333333] /Contents <616263000000> >>";
    let field = format!("<< {FIELD} /V 22 0 R >>");
    let sign = |changes: &[(u32, &str)]| {
        let mut objects = vec![
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [12 0 R 21 0 R] /SigFlags 3 >> /OCProperties << /D 13 0 R >> >>",
            ),
            (9, "[12 0 R 21 0 R]"),
            (21, field.as_str()),
            (22, signature),
        ];
        for (number, body) in changes {
            objects.retain(|(known, _)| known != number);
            objects.push((*number, *body));
        }
        cover(other_information(update(&original, &objects, ""), 0))
    };
    let good = sign(&[]);
    read(&original, &good).expect("a signature and nothing else");
    assert_eq!(shown_alone(&original, 0, &good), "accepted");
    let changes = [
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources 5 0 R /MediaBox [0 0 9 9] >>",
        ),
        (4, "<< /Length 5 >>\nstream\n/F Dx\nendstream"),
        (5, "<< /XObject << /F 8 0 R >> /Font << /G 7 0 R >> >>"),
        (
            6,
            "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 1 >>\nstream\nW\nendstream",
        ),
        (8, "<< /Length 1 >>\nstream\nW\nendstream"),
        (9, "[21 0 R]"),
        (10, "4"),
        (11, "[0 0 200 100]"),
        (
            12,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (Result) /V (9.5) /Rect [0 0 9 9] >>",
        ),
        (13, "<< /OFF [21 0 R] >>"),
        (
            21,
            "<< /FT /Sig /T (S) /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /F 132 /P 3 0 R /V 22 0 R >>",
        ),
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [12 0 R 21 0 R] /NeedAppearances true >> /OCProperties << /D 13 0 R >> >>",
        ),
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] >> /OCProperties << /D 13 0 R >> >>",
        ),
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [12 0 R 21 0 R] >> >>",
        ),
    ];
    for (number, body) in changes {
        assert_ne!(
            refusal(&original, &sign(&[(number, body)])),
            "accepted",
            "{number}: {body}"
        );
        assert_ne!(
            shown_alone(&original, 0, &sign(&[(number, body)])),
            "accepted",
            "{number}: {body}, alone"
        );
        let after = other_information(update(&good, &[(number, body)], ""), 0);
        assert_ne!(
            refusal(&original, &after),
            "accepted",
            "{number}: {body}, after"
        );
        assert_ne!(
            shown_alone(&original, 0, &after),
            "accepted",
            "{number}: {body}, after, alone"
        );
    }
}

/// Stamping programs note their name and the hour where it stood before.
#[test]
fn a_later_save_may_note_the_program_where_it_was_noted() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let information = "<< /Title (Report 7) /Producer (theirs again) /ModDate (D:2027) >>";
    let packet = "<< /Type /Metadata /Subtype /XML /Length 52 >>\nstream\n<x:x><y>later</y><dc:title>Report 7</dc:title></x:x>\nendstream";
    let later = update(&signed, &[(5, information), (8, packet)], "");
    read(&original, &later).expect("the same words in the same place");
    assert_eq!(shown_alone(&original, 0, &later), "accepted");
    let other_kind = packet.replace("/Subtype /XML", "/Subtype /Form");
    let elsewhere = "<< /Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Metadata 30 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >> >>";
    let not_a_stream = "<< /Type /Metadata /Subtype /XML >>";
    for (name, changes) in [
        ("another kind of stream", vec![(8, other_kind.as_str())]),
        ("no stream", vec![(8, not_a_stream)]),
        ("another place", vec![(1, elsewhere), (30, packet)]),
        ("information that is a list", vec![(5, "[]")]),
    ] {
        assert_ne!(
            refusal(&original, &update(&signed, &changes, "")),
            "accepted",
            "{name}"
        );
    }
}

/// Evidence that is there stays as it is. Its lists may grow.
#[test]
fn a_piece_of_evidence_is_not_written_again() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let with = |store: &str| {
        format!(
            "<< /Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Metadata 8 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >> {store} >>"
        )
    };
    let first = with("/DSS 30 0 R");
    let kept = update(
        &signed,
        &[
            (1, &first),
            (30, "<< /Certs 31 0 R >>"),
            (31, "[32 0 R]"),
            (32, "<< /Length 1 >>\nstream\nx\nendstream"),
        ],
        "",
    );
    read(&original, &kept).expect("evidence");
    let new = (33, "<< /Length 1 >>\nstream\ny\nendstream");
    read(
        &original,
        &update(&kept, &[(31, "[32 0 R 33 0 R]"), new], ""),
    )
    .expect("a longer list");
    for (name, changes) in [
        (
            "another certificate",
            vec![(32, "<< /Length 1 >>\nstream\nz\nendstream")],
        ),
        (
            "a list that is a certificate",
            vec![
                (30, "<< /Certs [31 0 R] >>"),
                (31, "<< /Length 1 >>\nstream\nz\nendstream"),
            ],
        ),
    ] {
        assert_eq!(
            refusal(&original, &update(&kept, &changes, "")),
            messages::ADDED_AFTER,
            "{name}"
        );
    }
}

#[test]
fn a_page_with_a_drawing_of_its_own_is_read() {
    // The helper above builds the page the forged files are about.
    let original = paper_with(
        &catalog("/Metadata 8 0 R"),
        &format!("<< {PAGE} /Annots [6 0 R] >>"),
    );
    assert_eq!(refusal(&original, &by_hand(&original, &[])), "accepted");
}

/// A revision whose cross-reference is a stream and whose objects are partly
/// in an object stream, both written as the test says.
struct Packed<'t> {
    plain: Vec<(u32, String)>,
    container: String,
    held: Vec<u8>,
    inside: Vec<u32>,
    reference: &'t str,
}

const CONTAINER: u32 = 40;

impl Packed<'_> {
    fn write(&self, before: &[u8]) -> Vec<u8> {
        let mut out = before.to_vec();
        let mut rows: Vec<(u32, [u8; 4])> = Vec::new();
        let row = |at: usize| [1, (at >> 8) as u8, at as u8, 0];
        for (number, body) in &self.plain {
            rows.push((*number, row(out.len())));
            out.extend(format!("{number} 0 obj\n{body}\nendobj\n").into_bytes());
        }
        rows.push((CONTAINER, row(out.len())));
        out.extend(
            format!(
                "{CONTAINER} 0 obj\n<< {} /Length {} >>\nstream\n",
                self.container,
                self.held.len()
            )
            .into_bytes(),
        );
        out.extend(&self.held);
        out.extend(b"\nendstream\nendobj\n");
        for (index, number) in self.inside.iter().enumerate() {
            rows.push((*number, [2, 0, CONTAINER as u8, index as u8]));
        }
        let at = out.len();
        rows.push((41, row(at)));
        rows.sort_unstable();
        let index: String = rows
            .iter()
            .map(|(number, _)| format!("{number} 1 "))
            .collect();
        let data: Vec<u8> = rows.iter().flat_map(|(_, row)| *row).collect();
        let entries = if self.reference.is_empty() {
            format!("/Type /XRef /W [1 2 1] /Index [{index}] /Size 42")
        } else {
            self.reference.replace("INDEX", &index)
        };
        out.extend(
            format!(
                "41 0 obj\n<< {entries} /Root 1 0 R /Info 5 0 R /Prev {} /Length {} >>\nstream\n",
                super::tests::last_xref(before),
                data.len()
            )
            .into_bytes(),
        );
        out.extend(data);
        out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").into_bytes());
        cover(out)
    }
}

/// The signature's own objects, and what its dictionary points at beside them.
fn signature_objects(beside: &[(u32, &str)]) -> Vec<(u32, String)> {
    let pointed: String = beside
        .iter()
        .map(|(number, _)| format!("/X{number} {number} 0 R "))
        .collect();
    let mut objects = vec![
        (
            1,
            catalog("/Metadata 8 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >>"),
        ),
        (21, format!("<< {FIELD} /V 22 0 R >>")),
        (
            22,
            format!(
                "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached {pointed}/ByteRange [0 1111111111 2222222222 3333333333] /Contents <616263000000> >>"
            ),
        ),
    ];
    objects.extend(
        beside
            .iter()
            .map(|(number, body)| (*number, body.to_string())),
    );
    objects
}

const HONEST: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [6 0 R 21 0 R] >>";

/// The honest page in an object stream. Every case below is one step from it.
fn honest() -> Packed<'static> {
    let held = format!("3 0 {HONEST}");
    Packed {
        plain: signature_objects(&[]),
        container: "/Type /ObjStm /N 1 /First 4".into(),
        held: held.into_bytes(),
        inside: vec![3],
        reference: "",
    }
}

/// One stream that holds two pages: the honest one for who ignores the
/// predictor, a forged one for who applies it.
#[test]
fn a_stream_that_reads_two_ways_is_refused() {
    let original = paper();
    read(&original, &honest().write(&original)).expect("the honest page");
    let forged = HONEST.replace("4 0 R", "30 0 R");
    let mut row = b"\x003 0      %".to_vec();
    row.extend(format!("{forged}\n{HONEST}").into_bytes());
    let columns = row.len() - 1;
    let drawing = "<< /Length 14 >>\nstream\n0 0 9 9 re f  \nendstream";
    let predictor = format!("<< /Predictor 12 /Columns {columns} >>");
    for (name, parameters) in [
        ("behind a reference", "31 0 R".to_string()),
        ("behind a reference in a list", "[31 0 R]".to_string()),
        ("in place", predictor.clone()),
    ] {
        let two = Packed {
            plain: signature_objects(&[(30, drawing), (31, &predictor)]),
            container: format!(
                "/Type /ObjStm /N 1 /First 10 /Filter /FlateDecode /DecodeParms {parameters}"
            ),
            held: deflate(&row),
            ..honest()
        };
        let forged = two.write(&original);
        assert_ne!(refusal(&original, &forged), "accepted", "{name}");
        assert_ne!(
            shown_alone(&original, 0, &forged),
            "accepted",
            "{name}, alone"
        );
    }
}

/// No entry that says how a stream opens is dropped when it is not what it
/// should be.
#[test]
fn an_entry_that_opens_a_stream_is_never_ignored() {
    let original = paper();
    let page = format!("3 0 {HONEST}");
    let packed = deflate(page.as_bytes());
    let right = "/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode";
    let with = |container: &str, held: &[u8], beside: &[(u32, &str)]| {
        let made = Packed {
            plain: signature_objects(beside),
            container: container.to_string(),
            held: held.to_vec(),
            ..honest()
        };
        refusal(&original, &made.write(&original))
    };
    assert_eq!(with(right, &packed, &[]), "accepted");
    assert_eq!(
        with(&format!("{right} /DecodeParms null"), &packed, &[]),
        "accepted"
    );
    assert_eq!(
        with(&format!("{right} /DecodeParms [null]"), &packed, &[]),
        "accepted"
    );
    assert_eq!(
        with(
            &format!("{right} /DecodeParms << /Predictor 1 >>"),
            &packed,
            &[]
        ),
        "accepted"
    );
    let long = [&packed[..], b"3 0 (more)"].concat();
    let short = &packed[..packed.len() - 6];
    let two = format!("3 0 {HONEST} (nobody named this)");
    // What it shows, its dictionary, its data and the objects beside it.
    type Case<'a> = (&'a str, String, &'a [u8], Vec<(u32, &'a str)>);
    let cases: Vec<Case> = vec![
        (
            "the kind",
            right.replace("/ObjStm", "30 0 R"),
            &packed,
            vec![(30, "/ObjStm")],
        ),
        (
            "the count",
            right.replace("/N 1", "/N 30 0 R"),
            &packed,
            vec![(30, "1")],
        ),
        (
            "the start",
            right.replace("/First 4", "/First 30 0 R"),
            &packed,
            vec![(30, "4")],
        ),
        (
            "the filter",
            right.replace("/FlateDecode", "30 0 R"),
            &packed,
            vec![(30, "/FlateDecode")],
        ),
        (
            "a word for parameters",
            format!("{right} /DecodeParms /None"),
            &packed,
            vec![],
        ),
        (
            "a number for parameters",
            format!("{right} /DecodeParms 12"),
            &packed,
            vec![],
        ),
        (
            "a parameter nobody knows",
            format!("{right} /DecodeParms << /Predicter 12 >>"),
            &packed,
            vec![],
        ),
        (
            "a predictor behind a reference",
            format!("{right} /DecodeParms << /Predictor 30 0 R >>"),
            &packed,
            vec![(30, "12")],
        ),
        (
            "parameters without a filter",
            "/Type /ObjStm /N 1 /First 4 /DecodeParms << /Predictor 12 >>".into(),
            page.as_bytes(),
            vec![],
        ),
        (
            "a stream in another file",
            format!("{right} /F (other.bin)"),
            &packed,
            vec![],
        ),
        ("bytes after the packed ones", right.into(), &long, vec![]),
        ("packed bytes that stop early", right.into(), short, vec![]),
        (
            "bytes between the objects",
            "/Type /ObjStm /N 1 /First 4".into(),
            two.as_bytes(),
            vec![],
        ),
    ];
    for (name, container, held, beside) in cases {
        assert_ne!(with(&container, held, &beside), "accepted", "{name}");
    }
    let right = "/Type /XRef /W [1 2 1] /Index [INDEX] /Size 42";
    for (name, reference, beside) in [
        ("as it should be", right.to_string(), vec![]),
        (
            "a word among the widths",
            right.replace("[1 2 1]", "[1 2 /Wide 1]"),
            vec![],
        ),
        (
            "a width behind a reference",
            right.replace("[1 2 1]", "[1 2 30 0 R 1]"),
            vec![(30, "1")],
        ),
        (
            "the widths behind a reference",
            right.replace("[1 2 1]", "30 0 R"),
            vec![(30, "[1 2 1]")],
        ),
        (
            "the index behind a reference",
            right.replace("[INDEX]", "30 0 R"),
            vec![(30, "[1 1]")],
        ),
        (
            "the size behind a reference",
            right.replace("42", "30 0 R"),
            vec![(30, "42")],
        ),
        (
            "parameters without a filter",
            format!("{right} /DecodeParms << /Predictor 12 /Columns 3 >>"),
            vec![],
        ),
        (
            "parameters behind a reference",
            format!("{right} /DecodeParms 30 0 R"),
            vec![(30, "<< /Predictor 12 /Columns 3 >>")],
        ),
    ] {
        let made = Packed {
            plain: signature_objects(&beside),
            reference: &reference,
            ..honest()
        };
        let got = refusal(&original, &made.write(&original));
        assert_eq!(
            got == "accepted",
            name == "as it should be",
            "{name}: {got}"
        );
    }
}

/// Values that are not what they should be, in the signature's own objects.
#[test]
fn a_value_that_is_not_what_it_should_be_is_not_skipped() {
    let original = paper();
    let field = |more: &str| {
        format!(
            "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /P 3 0 R /AP << /N 24 0 R >> {more} >>"
        )
    };
    let sig = |range: &str| {
        format!(
            "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange {range} /Contents <616263000000> >>"
        )
    };
    let range = "1111111111 2222222222 3333333333";
    for (name, number, body, accepted) in [
        (
            "the right rectangle",
            21,
            field("/Rect [0 0 0 0] /F 4"),
            true,
        ),
        (
            "one point, written twice",
            21,
            field("/Rect [1.50 2 +1.5 2.0] /F 4"),
            true,
        ),
        (
            "a line thinner than a float can tell from none",
            21,
            field("/Rect [1 0 1.0000000000000000000001 1] /F 4"),
            false,
        ),
        (
            "a word in the rectangle",
            21,
            field("/Rect [0 /Wide 0 0 0] /F 4"),
            false,
        ),
        (
            "a side behind a reference",
            21,
            field("/Rect [0 0 0 0 30 0 R] /F 4"),
            false,
        ),
        (
            "flags that are a word",
            21,
            field("/Rect [0 0 0 0] /F /Hidden"),
            false,
        ),
        ("the right range", 22, sig(&format!("[0 {range}]")), true),
        (
            "junk after the range",
            22,
            sig(&format!("[0 {range} /Junk]")),
            false,
        ),
        (
            "junk in the range",
            22,
            sig(&format!("[0 (x) {range}]")),
            false,
        ),
        (
            "a negative start",
            22,
            sig(&format!("[-1 0 {range}]")),
            false,
        ),
    ] {
        let signed = by_hand(&original, &[(number, &body)]);
        assert_eq!(
            refusal(&original, &signed) == "accepted",
            accepted,
            "{name}"
        );
    }
    let signed = by_hand(&original, &[]);
    for (name, trailer) in [
        ("an id that is a word", "/ID /None"),
        ("a stream beside the table", "/XRefStm /None"),
    ] {
        assert_ne!(
            refusal(&original, &update(&signed, &[], trailer)),
            "accepted",
            "{name}"
        );
    }
}

/// A table after a stream is a mixture the standard has no room for: one
/// reader follows it and another does not.
#[test]
fn a_table_does_not_follow_a_stream() {
    let original = super::tests::packed_paper();
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [21 0 R] >>";
    let mut objects = signature_objects(&[]);
    objects[0].1 = catalog("/AcroForm << /Fields [21 0 R] /SigFlags 3 >>");
    objects.push((3, page.into()));
    let objects: Vec<(u32, &str)> = objects
        .iter()
        .map(|(n, body)| (*n, body.as_str()))
        .collect();
    let mixed = cover(other_information(update(&original, &objects, ""), 0));
    assert_eq!(refusal(&original, &mixed), messages::UNREADABLE);
}

/// `22 1 obj` is not what `22 0 R` leads to.
#[test]
fn a_reference_leads_to_the_object_with_both_its_numbers() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let text = |pdf: &[u8]| pdf.iter().map(|byte| *byte as char).collect::<String>();
    let bytes = |text: String| text.chars().map(|letter| letter as u8).collect::<Vec<u8>>();
    let table = |text: &str| {
        let at = text.find("\n22 0 obj").expect("the signature") + 1;
        let line = format!("22 1\n{at:010} 00000 n");
        assert!(text.contains(&line));
        text.replace(&line, &line.replace("00000 n", "00001 n"))
    };
    let renamed = bytes(table(&text(&signed)).replace("\n22 0 obj", "\n22 1 obj"));
    assert_eq!(refusal(&original, &renamed), messages::UNREADABLE);
    let pointed = bytes(text(&signed).replace("/V 22 0 R", "/V 22 1 R"));
    assert_eq!(refusal(&original, &pointed), messages::UNREADABLE);
    let both = bytes(
        table(&text(&signed))
            .replace("\n22 0 obj", "\n22 1 obj")
            .replace("/V 22 0 R", "/V 22 1 R"),
    );
    assert_eq!(
        refusal(&original, &both),
        messages::UNREADABLE,
        "a new object begins at nothing"
    );
}

/// Every object of a signed file, written again in many shapes behind every
/// reference a further revision may bring. Only the program's own notes, the
/// information and the metadata, are taken, and only in their own shape.
#[test]
fn no_object_of_a_signed_file_is_written_again_for_any_reason() {
    let original = paper();
    let signed = by_hand(&original, &[]);
    let base = "/Pages 2 0 R /Type/Catalog /AcroForm 20 0 R /Extensions << /ESIC << /BaseVersion /1.7 /ExtensionLevel 5 >> >>";
    let bodies = [
        "null",
        "[]",
        "(x)",
        "<< >>",
        "<< /Title (Report 7) /Producer (x) >>",
        "<< /Fields [21 0 R] /SigFlags 3 >>",
        "<< /Certs [] >>",
        "[21 0 R]",
        "[6 0 R 21 0 R]",
        "<< /Length 0 >>\nstream\n\nendstream",
        "<< /Type /StructElem /S /Form /P 1 0 R >>",
        "<< /Type /ObjStm /N 0 /First 0 /Length 0 >>\nstream\n\nendstream",
        PACKET,
    ];
    let mut tried = 0;
    for number in (2..=8).chain(20..=24) {
        let pointers = [
            "/Metadata 8 0 R".to_string(),
            format!("/Metadata {number} 0 R"),
            format!("/Metadata 8 0 R /DSS {number} 0 R"),
            format!("/Metadata 8 0 R /DSS << /Certs [{number} 0 R] >>"),
            format!("/Metadata 8 0 R /DSS << /CRLs {number} 0 R >>"),
            format!("/Metadata 8 0 R /DSS << /VRI << /A << /Cert [{number} 0 R] >> >> >>"),
            format!("/Metadata 8 0 R /StructTreeRoot {number} 0 R"),
        ];
        for pointer in &pointers {
            let catalog = format!("<< {base} {pointer} >>");
            for body in bodies {
                let forged = update(&signed, &[(1, &catalog), (number, body)], "");
                for forged in [other_information(forged.clone(), number % 10), forged] {
                    let own_place =
                        number == 5 && body.contains("/Title") || number == 8 && body == PACKET;
                    let got = refusal(&original, &forged);
                    assert!(
                        got != "accepted" || own_place,
                        "{number}: {body} by {pointer}"
                    );
                    tried += 1;
                }
            }
        }
    }
    assert_eq!(tried, 12 * 7 * 13 * 2);
}

/// Both kinds of cross-reference may point at a second one in other files.
/// None in an update does.
#[test]
fn a_stream_does_not_name_a_second_cross_reference() {
    let original = paper();
    let with = |more: &str| {
        let reference = format!("/Type /XRef /W [1 2 1] /Index [INDEX] /Size 42 {more}");
        let made = Packed {
            reference: &reference,
            ..honest()
        };
        refusal(&original, &made.write(&original))
    };
    assert_eq!(with(""), "accepted");
    assert_eq!(with("/XRefStm 9"), messages::UNREADABLE);
    assert_eq!(with("/XRefStm /None"), messages::UNREADABLE);
}

/// An outline names its place in the structure tree under /SE, which grows.
/// The same word anywhere else leads to something a page may show.
#[test]
fn only_an_outline_may_point_at_what_grows() {
    let with = |place: &str| {
        let original = paper_with(
            &catalog(&format!("/Metadata 8 0 R /Outlines << /First {place} >>")),
            &format!("<< {PAGE} /Annots [6 0 R] >>"),
        );
        let same = catalog(&format!(
            "/Metadata 8 0 R /Outlines << /First {place} >> /AcroForm 20 0 R"
        ));
        let grown = "<< /S /Document /P 1 0 R /K [] >>";
        let forged = by_hand(&original, &[(1, &same), (7, grown)]);
        shown_alone(&original, 0, &forged)
    };
    assert_eq!(
        with("<< /Title (One) /Parent 6 0 R /SE 7 0 R >>"),
        "accepted"
    );
    for place in [
        "<< /SE 7 0 R >>",
        "<< /Type /Font /Title (One) /Parent 6 0 R /SE 7 0 R >>",
        "<< /Title (One) /SE 7 0 R >>",
    ] {
        assert_eq!(with(place), messages::CONTENT_CHANGED, "{place}");
    }
}
