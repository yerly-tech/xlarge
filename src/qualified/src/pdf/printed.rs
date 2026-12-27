//! Every page the product prints can be signed, whatever stands on it.
//!
//! A title, a name or a picture may hold the words a viewer looks for that
//! rebuilds the file. The reader refuses a page where they stand, so the
//! printer has to write none. Pages with such words everywhere are printed
//! here, chosen and at random, each gets a place and a signature in it, and
//! the check has to take each.

use xlarge_pdf_words::without_words;
use xlarge_platform::report::{Block, Line, Paper, Table, to_labels, to_pdf};

use super::forged::{APPROVAL, Desk, seal, stream, waiting};
use super::honest::{DRAWN, Save, numbers, with};
use super::ours::tests::{picture, report, typeset, typst, verdict};
use super::*;
use crate::messages;
use crate::mint::*;

/// What some viewer takes for a part of the file.
const WORDS: [&str; 12] = [
    "4 0 obj",
    "Lot 4 0 objects",
    "Section 12 0 objectives",
    "Order 1 0 obj << >> endobj",
    "Report trailer << >>",
    "Path /Root 1 0 R",
    "See /Info 5 0 R",
    "Key /Encrypt 1 0 R",
    "<< /R#6fot << >>",
    "(4 0 obj) \\ trailer<<",
    "4 0 % x\nobj",
    "trailer\n<< /Root 1 0 R /Size 9 >>\nstartxref\n9\n%%EOF",
];
/// Eight by eight points, from dark to light.
const JPEG: &str = "ffd8ffe000104a46494600010100000100010000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffc0000b080008000801011100ffc40014000100000000000000000000000000000003ffc4001910000105000000000000000000000000000006092532a3ffda0008010100003f0024d36dd22f33ffd9";
/// Where its header ends and where the numbers of its table begin.
const HEADER: usize = 20;
const TABLE: usize = 25;

fn segment(code: u8, data: &[u8]) -> Vec<u8> {
    let length = (data.len() as u16 + 2).to_be_bytes();
    [&[0xff, code][..], &length, data].concat()
}

/// A picture with these words in a comment, or in the numbers it is packed
/// with, where nothing can be left out.
fn jpeg(words: &str, in_its_table: bool) -> Vec<u8> {
    let plain = hex::decode(JPEG).expect("digits");
    if in_its_table {
        let mut changed = plain;
        let words = words.replace('\0', " ");
        changed[TABLE..TABLE + words.len()].copy_from_slice(words.as_bytes());
        return changed;
    }
    let comment = segment(0xfe, words.as_bytes());
    [&plain[..HEADER], &comment, &plain[HEADER..]].concat()
}

/// A drawing with the words as text and as a picture inside it.
fn svg(words: &str) -> Vec<u8> {
    use std::fmt::Write;
    let mut inside = String::new();
    for bytes in jpeg(words, false).chunks(3) {
        const SIGNS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bits = bytes
            .iter()
            .fold(0u32, |bits, byte| bits << 8 | u32::from(*byte));
        let bits = bits << (8 * (3 - bytes.len()));
        for at in 0..4 {
            let sign = SIGNS[(bits >> (18 - 6 * at)) as usize & 63];
            let sign = if at > bytes.len() {
                '='
            } else {
                char::from(sign)
            };
            let _ = write!(inside, "{sign}");
        }
    }
    let words = words.replace('&', "&amp;").replace('<', "&lt;");
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"90\" height=\"30\"><title>{words}</title><text x=\"1\" y=\"9\">{words}</text><image width=\"8\" height=\"8\" href=\"data:image/jpeg;base64,{inside}\"/></svg>").into_bytes()
}

/// A report that has the words wherever it takes any.
fn with_words(words: &str, logo: Vec<u8>) -> Table {
    let line = || Line {
        label: words.into(),
        value: words.into(),
    };
    let mut table = report(2);
    table.title = words.into();
    table.columns[0].label = words.into();
    table.rows[0]["name"] = words.into();
    table
        .with_heading(vec![line()])
        .with_closing(vec![line()])
        .with_footer(words)
        .with_marks(vec![words.into()])
        .with_qr(words, Some(words.into()))
        .with_watermark(Some(words.into()))
        .with_logo(Some(logo))
}

/// The page with a visible place, and a signature in that place.
fn is_taken(name: &str, page: Vec<u8>) {
    assert_eq!(verdict(&page), "ours", "{name}");
    let [_, on, _, _, place] = numbers(&page);
    let desk = Desk::on(with_signature_place(&page, 0, [70, 10, 130, 40]).expect(name));
    let (signature, picture) = (place + 1, place + 2);
    let filled = format!("<< /V {signature} 0 R /P {on} 0 R /AP << /N {picture} 0 R >> /F 132 >>");
    let save = Save {
        before: "\n",
        line: "\n",
        note: "",
        after: "\n",
    };
    let signed = save.to(
        &desk.sheet,
        &[
            (place, with(&desk.sheet, place, &filled)),
            (signature, waiting(APPROVAL)),
            (picture, stream(DRAWN, "q Q")),
        ],
    );
    let signed = seal(signed, |message| {
        desk.world.sign(message, &Style::default())
    });
    assert_eq!(desk.verdicts(&signed)[0], "accepted", "{name}");
}

#[test]
fn a_page_with_any_words_on_it_can_be_signed() {
    let print = |table: &Table| to_pdf(table).expect("printed");
    for words in WORDS {
        is_taken(words, print(&with_words(words, jpeg(words, false))));
    }
    let words = WORDS[3];
    let table = with_words(words, jpeg(words, true));
    is_taken("a table of a picture", print(&table));
    is_taken("a drawing", print(&with_words(words, svg(words))));
    is_taken(
        "a till's roll",
        print(&with_words(words, picture()).with_paper(Paper::Roll)),
    );
    is_taken(
        "labels",
        to_labels(&with_words(words, picture())).expect("printed"),
    );
    let signed = with_words(words, picture()).with_blocks(vec![
        Block::Table,
        Block::Text {
            label: Some(words.into()),
            text: words.into(),
        },
        Block::Signatures {
            lines: vec![Line {
                label: words.into(),
                value: words.into(),
            }],
        },
    ]);
    is_taken("a page people sign", print(&signed));
}

/// What no report has yet: a title of the document, addresses, and places with
/// a name.
#[test]
fn what_else_typst_writes_as_text_can_be_signed() {
    // In the metadata a sign is an entity, and words go on behind a tag.
    let signs = ["4%<\n0 obj & more", "\n0 obj > 4%", "'4%' /Root 1 0 R <"];
    for words in WORDS[..10].iter().chain(&signs) {
        let words = words.replace('\\', "\\\\");
        let source = format!(
            "#set document(title: \"{words}\", author: \"{words}\", keywords: (\"{words}\",), description: \"{words}\")
#set page(width: 300pt, height: 300pt)
#outline()
#heading(\"{words}\") #label(\"{words}\")
#link(\"https://example.com/{words}\")[{{}}] #link(label(\"{words}\"))[here]
#figure(rect(), alt: \"{words}\", caption: \"{words}\")
#image(bytes(\"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>\"), alt: \"{words}\")"
        );
        let page = typst(&source);
        assert_ne!(verdict(&page), "ours", "{words}: typst writes it as it is");
        let quiet = without_words(page.clone());
        let [before, after] = [&page, &quiet].map(|page| {
            let at = |word: &[u8]| page.windows(word.len()).position(|found| found == word);
            let packet = at(b"<?xpacket begin").expect("one")..at(b"<?xpacket end").expect("one");
            super::xmp::described(&page[packet])
        });
        assert_eq!(before, after, "{words}");
        is_taken(&words, quiet);
    }
}

/// One page of somebody else's PDF. Its drawing is called by this name, and its
/// picture and a text beside it hold the words.
fn of_somebody_else(name: &str) -> Vec<u8> {
    let picture = "<< /Type /XObject /Subtype /Image /Width 4 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 8 >>\nstream\n4 0 obj \nendstream";
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /XObject << /{name} 6 0 R >> /Properties << /Words << /ActualText (trailer << /Root 1 0 R >>) >> >> >> >>"
    );
    typeset(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, &page),
        (4, &stream("", &format!("q 90 0 0 90 9 9 cm /{name} Do Q"))),
        (5, "<< /Title (4 0 obj) >>"),
        (6, picture),
    ])
}

/// What of somebody else's PDF comes into ours are the drawings of its pages
/// with all they use: texts, pictures, fonts and names. A name cannot be
/// written in other words, and the person hears of it before anybody signs.
#[test]
fn a_page_with_somebody_else_s_pdf_can_be_signed_or_does_not_go_out() {
    let print = |name: &str| {
        let extra = of_somebody_else(name);
        to_pdf(&report(1).with_extra_pdfs(vec![extra])).expect("printed")
    };
    let page = print("Picture");
    assert_eq!(ready_to_sign(&page), Ok(()));
    is_taken("somebody else's pdf", page);
    // A name of `/Encrypt` is refused when the PDF is added.
    for name in ["Info", "Root"] {
        let page = print(name);
        let said = [
            ready_to_sign(&page),
            with_signature_place(&page, 0, [70, 10, 130, 40]).map(|_| ()),
        ];
        for said in said {
            let key = said.expect_err(name).key();
            assert_eq!(key, messages::CANNOT_GO_OUT);
            for language in ["tr", "en", "de"] {
                assert!(!messages::sentence(key, language).is_empty());
            }
        }
    }
}

#[test]
fn a_page_with_random_words_can_be_signed() {
    const PARTS: [&str; 18] = [
        "4", " ", "0", "obj", "\n", "%", "trailer", "<<", "/Root", "1 0 R", "(", ")", "\\",
        "/Info", ">>", "stream", "ı", "Waste",
    ];
    let mut noise = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |most: usize| {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        noise as usize % most
    };
    for turn in 0..24 {
        let words: String = (0..14).map(|_| PARTS[next(PARTS.len())]).collect();
        let logo = jpeg(&words, turn % 3 == 0);
        is_taken(&words, to_pdf(&with_words(&words, logo)).expect("printed"));
    }
}
