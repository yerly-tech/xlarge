//! What typst writes and the shape in `ours`, held together: each kind of page
//! the product prints is printed here and asked. A typst that writes another
//! shape fails here and not at a customer.

use xlarge_platform::report::{Block, Line, Paper, Table, to_labels, to_pdf};

use super::*;
use crate::pdf::forged::{Desk, sheet, stream};
use crate::pdf::tests::{deflate, last_xref, update};

/// A file with these objects in the shape of ours, for a page no report has.
/// Numbers that are left out hold nothing. The catalog is the first object
/// and the information the fifth.
pub(crate) fn typeset(objects: &[(u32, &str)]) -> Vec<u8> {
    let last = objects.iter().map(|(number, _)| *number).max().unwrap_or(0);
    let objects: BTreeMap<u32, &str> = objects.iter().copied().collect();
    let mut out = HEADER.to_vec();
    let mut places = Vec::new();
    for number in 1..=last {
        places.push(out.len());
        let body = objects.get(&number).unwrap_or(&"<< >>");
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").into_bytes());
    }
    let xref_at = out.len();
    out.extend(table(&places).into_bytes());
    out.extend(
        format!(
            "<< /Size {} /Root 1 0 R /Info 5 0 R /ID [(a) (a)] >>",
            last + 1
        )
        .into_bytes(),
    );
    out.extend(ending(xref_at).into_bytes());
    out
}

pub(crate) fn typst(source: &str) -> Vec<u8> {
    let engine = typst_as_lib::TypstEngine::builder()
        .main_file(source.to_string())
        .fonts(xlarge_platform::fonts::typst())
        .build();
    let document = engine
        .compile::<typst_layout::PagedDocument>()
        .output
        .expect("typst compiled the page");
    typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default()).expect("typst wrote the pdf")
}

pub(crate) fn report(rows: usize) -> Table {
    // turkish-on-purpose: a title is printed as a string of its own kind.
    let mut text = String::from(
        "title = 'Rapor (7) \\ ığ'\ncolumns = [{ field = 'name', label = 'Name' }, { field = 'result', label = 'Result', numeric = true }]\nrows = [",
    );
    for row in 0..rows {
        text.push_str(&format!("{{ name = 'S-{row}', result = '6.5' }},"));
    }
    text.push(']');
    toml::from_str(&text).expect("a table")
}

/// Two by two points, one of them seen through.
pub(crate) fn picture() -> Vec<u8> {
    let sum = |bytes: &[u8]| {
        !bytes.iter().fold(u32::MAX, |sum, byte| {
            (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
                (sum >> 1) ^ (0xedb8_8320 * (sum & 1))
            })
        })
    };
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let points = [0, 1, 2, 3, 255, 4, 5, 6, 128, 0, 7, 8, 9, 255, 1, 1, 1, 0];
    for (name, data) in [
        (b"IHDR", vec![0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]),
        (b"IDAT", deflate(&points)),
        (b"IEND", vec![]),
    ] {
        png.extend((data.len() as u32).to_be_bytes());
        let named = [&name[..], &data].concat();
        png.extend(&named);
        png.extend(sum(&named).to_be_bytes());
    }
    png
}

/// Each kind of page the product prints.
pub(crate) fn printed() -> Vec<(&'static str, Vec<u8>)> {
    let line = |label: &str, value: &str| Line {
        label: label.into(),
        value: value.into(),
    };
    let print = |table: Table| to_pdf(&table).expect("printed");
    let small = print(report(3));
    let invoice = report(3)
        .with_heading(vec![line("Invoice", "1")])
        .with_closing(vec![line("Total", "9.00")])
        .with_footer("Printed")
        .with_marks(vec!["A mark".into()])
        .with_qr("BCD\n002\n1\nSCT", Some("Pay".into()));
    let signed = report(3).with_blocks(vec![
        Block::Table,
        Block::Text {
            label: None,
            text: "One.\nTwo.".into(),
        },
        Block::Signatures {
            lines: vec![line("Approved by", "Ann")],
        },
    ]);
    let links = "#set document(title: \"Links\", author: \"Lab\", keywords: (\"waste\",), date: datetime(year: 2027, month: 1, day: 15))
#set heading(numbering: \"1.\")
#outline()
= One <one>
#link(\"https://example.com/a(b)\")[an address], @one, #link((page: 2, x: 0pt, y: 0pt))[a page] #footnote[Below.]
#pagebreak()
= Two
$ x^2 $";
    vec![
        ("an empty page", typst("")),
        ("a report", small.clone()),
        ("a till's roll", print(report(3).with_paper(Paper::Roll))),
        ("a long report", print(report(1500))),
        (
            "pictures",
            print(
                report(3)
                    .with_logo(Some(picture()))
                    .with_watermark(Some("DRAFT".into())),
            ),
        ),
        ("an invoice", print(invoice)),
        ("a page people sign", print(signed)),
        (
            "with another file's pages",
            print(report(3).with_extra_pdfs(vec![small, typst(links)])),
        ),
        ("labels", to_labels(&report(3)).expect("printed")),
        ("links", typst(links)),
    ]
}

pub(crate) fn verdict(pdf: &[u8]) -> &'static str {
    Original::read(pdf, &Work::new()).map_or_else(|refusal| refusal.key(), |_| "ours")
}

#[test]
fn what_typst_writes_has_the_shape_of_ours() {
    for (name, pdf) in printed() {
        assert_eq!(verdict(&pdf), "ours", "{name}");
        let with_a_place = with_signature_place(&pdf, 0, [70, 10, 130, 40]).expect(name);
        assert_eq!(verdict(&with_a_place), "ours", "{name}, with a place");
        assert_eq!(
            with_signature_place(&with_a_place, 0, [1, 1, 9, 9]).map_err(|refusal| refusal.key()),
            Err(messages::MORE_THAN_ONE),
            "{name}"
        );
    }
    let page = typst("x");
    for (page_number, sides) in [(1, [1, 1, 9, 9]), (0, [9, 1, 9, 9]), (0, [1, 9, 9, 1])] {
        assert!(with_signature_place(&page, page_number, sides).is_err());
    }
}

/// The same bytes with one thing changed, and every address after it right.
fn moved(pdf: &[u8], from: &str, to: &str) -> Vec<u8> {
    let at = pdf
        .windows(from.len())
        .position(|found| found == from.as_bytes())
        .unwrap_or_else(|| panic!("{from:?}"));
    let xref_at = last_xref(pdf);
    let mut out = [&pdf[..at], to.as_bytes(), &pdf[at + from.len()..xref_at]].concat();
    let places: Vec<usize> = Rebuilt::read(&out, 0..out.len()).headings;
    let trailer = &pdf[xref_at..];
    let word = b"trailer\n";
    let entries = trailer
        .windows(word.len())
        .position(|found| found == word)
        .expect("a trailer")
        + word.len();
    let end = trailer.len() - ending(xref_at).len();
    let xref_at = out.len();
    out.extend(table(&places).into_bytes());
    out.extend(&trailer[entries..end]);
    out.extend(ending(xref_at).into_bytes());
    out
}

/// The files each review of this check sent, and every step away from what
/// typst writes: none is ours.
#[test]
fn a_file_with_another_shape_is_not_ours() {
    let page = sheet();
    assert_eq!(verdict(&page), "ours");
    assert_eq!(verdict(&moved(&page, "100 EUR", "200 EUR")), "ours");
    let line = |entries: &str| format!("/Contents 4 0 R {entries}");
    let note = |entries: &str| line(&format!("/Annots [<< {entries} >>]"));
    let steps = [
        ("another header", "%PDF-1.7", "%PDF-1.4".to_string()),
        ("a comment", "2 0 obj\n", "2 0 obj\n% x\n".into()),
        ("a comment between", "\n2 0 obj", "\n%\n2 0 obj".into()),
        ("room between", "\n2 0 obj", "\n\n2 0 obj".into()),
        (
            "a number twice",
            "\n4 0 obj",
            "\n3 0 obj\n<< >>\nendobj\n4 0 obj".into(),
        ),
        ("another generation", "\n4 0 obj", "\n4 1 obj".into()),
        (
            "a generation beside it",
            "\n4 0 obj",
            "\n4 1 obj\n<< >>\nendobj\n4 0 obj".into(),
        ),
        ("a number left out", "\n6 0 obj", "\n7 0 obj".into()),
        (
            "an object in a title",
            "(Report 7)",
            "(\n4 0 obj [])".into(),
        ),
        (
            "a trailer in a title",
            "(Report 7)",
            "(trailer << >>)".into(),
        ),
        ("a root in a title", "(Report 7)", "(<< /Root 4 0 R)".into()),
        (
            "a kind behind a reference",
            "/Type /Page ",
            "/Type 6 0 R ".into(),
        ),
        ("a field in the page", "/Contents 4 0 R", line("/FT /Sig")),
        (
            "a list of notes elsewhere",
            "/Contents 4 0 R",
            line("/Annots 6 0 R"),
        ),
        (
            "a note in its list",
            "/Contents 4 0 R",
            note("/Type /Annot /Subtype /Link"),
        ),
        (
            "a note that is no link",
            "/Contents 4 0 R",
            line("/Annots [6 0 R]"),
        ),
        (
            "a form",
            "/Pages 2 0 R",
            "/Pages 2 0 R /AcroForm << /Fields [] >>".into(),
        ),
        (
            "a form elsewhere",
            "/Pages 2 0 R",
            "/Pages 2 0 R /AcroForm 6 0 R".into(),
        ),
        ("packed objects", "/Type /Font", "/Type /ObjStm".into()),
        ("a second catalog", "/Type /Font", "/Type /Catalog".into()),
        (
            "a second root",
            "/Type /Font",
            "/Type /Font /Root 1 0 R".into(),
        ),
        ("another size", "/Size 7", "/Size 8".into()),
        ("an earlier table", "/Size 7", "/Size 7 /Prev 9".into()),
        ("a second table", "/Size 7", "/Size 7 /XRefStm 9".into()),
        ("a lock", "/Size 7", "/Size 7 /Encrypt 6 0 R".into()),
        (
            "a length elsewhere",
            "/Length",
            "/Length 6 0 R /Other".into(),
        ),
    ];
    for (name, from, to) in steps {
        let changed = if from.starts_with("/Size") {
            let text = String::from_utf8_lossy(&page[last_xref(&page)..]).replace(from, &to);
            [&page[..last_xref(&page)], text.as_bytes()].concat()
        } else {
            moved(&page, from, &to)
        };
        assert_eq!(verdict(&changed), messages::NOT_WRITTEN_HERE, "{name}");
    }
    let with_a_place = with_signature_place(&page, 0, [10, 100, 190, 190]).expect("a place");
    for (name, from, to) in [
        ("a hidden place", "/F 4", "/F 2"),
        ("a place with a picture", "/F 4", "/F 4 /AP << /N 6 0 R >>"),
        ("a signed place", "/F 4", "/F 4 /V 6 0 R"),
        ("a text field", "/FT /Sig", "/FT /Tx"),
        ("a place of no size", "[10 100 190 190]", "[0 0 0 0]"),
        ("a place on no page", "/Annots [7 0 R]", ""),
        ("two fields", "/Fields [7 0 R]", "/Fields [7 0 R 6 0 R]"),
        (
            "a form that draws",
            "/SigFlags 1",
            "/SigFlags 1 /DA (/F1 9 Tf)",
        ),
        ("another field", "/Type /Font", "/FT /Sig"),
    ] {
        assert_eq!(
            verdict(&moved(&with_a_place, from, to)),
            messages::NOT_WRITTEN_HERE,
            "{name}"
        );
    }
    let note = |body: &str| {
        let drawing = stream("", "BT ET");
        verdict(&typeset(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [6 0 R] >>",
            ),
            (4, &drawing),
            (6, body),
        ]))
    };
    let address = "/A << /Type /Action /S /URI /URI (https://example.com) >>";
    assert_eq!(note(&format!("<< /Subtype /Link {address} >>")), "ours");
    for body in [
        "<< /Subtype /FreeText /DA (/Evil 18 Tf) /Contents (100 EUR) >>",
        "<< /Subtype /Widget /FT /Tx /T (Result) >>",
        "<< /Subtype /Widget /Parent 2 0 R >>",
        "<< /Subtype /Link /AP << /N 4 0 R >> >>",
        "<< /Subtype /Link /A << /Type /Action /S /JavaScript /URI (x) >> >>",
        "<< /Subtype /Link /AA << >> >>",
        "<< >>",
    ] {
        assert_eq!(note(body), messages::NOT_WRITTEN_HERE, "{body}");
    }
    // More than one revision, ours or not.
    let desk = Desk::on(page.clone());
    for more in [
        update(&page, &[], ""),
        desk.signed(),
        [&page[..], b"\n"].concat(),
        crate::pdf::tests::packed_paper(),
        Vec::new(),
        b"%PDF-1.7\n".to_vec(),
    ] {
        assert_eq!(verdict(&more), messages::NOT_WRITTEN_HERE);
    }
}

/// A file that names packed objects many times costs one look at its first
/// comment.
#[test]
fn a_heavy_file_that_is_not_ours_is_refused_at_once() {
    let page = sheet();
    let comments = format!("\n{}2 0 obj", "%/ObjStm\n".repeat(25_000));
    let work = Work::new();
    let read = Original::read(&moved(&page, "\n2 0 obj", &comments), &work);
    assert_eq!(
        read.err().map(|refusal| refusal.key()),
        Some(messages::NOT_WRITTEN_HERE)
    );
    // Two readings of the bytes were counted, and hardly anything was read.
    assert!(work.values(29_000_000).is_ok());
}
