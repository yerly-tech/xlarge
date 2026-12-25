//! Files somebody forged, each built here.
//!
//! Whoever attacks this crate writes any bytes after the signature. Every
//! test builds one such file and expects a refusal. The checks on what a page
//! shows are also asked alone, so that neither leans on the other.

use super::tests::{by_hand, cover, paper, paper_with, read, refusal, update};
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
