//! Long reports signed by programs that write each in its own way.
//!
//! No real program's file is kept here. These are written the way two of them
//! do it: iText with a table, a line that names it, room left after the byte
//! range, and the information and the metadata written again on each save; and
//! Acrobat with carriage returns, objects packed in a stream, and a compressed
//! cross-reference.

use super::changes::reasons;
use super::forged::{APPROVAL, Desk, dict, seal, stream, waiting};
use super::ours::tests::typeset;
use super::shown;
use super::tests::{certificate, cover, deflate, last_size, last_xref, refusal};
use super::value::{Dict, Value, get};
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
    typeset(&objects)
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
        super::value::Value::List(vec![super::value::Value::Ref(FIELD)].into()),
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
    let highest = objects.iter().map(|(number, _)| *number).max();
    let at = out.len();
    out.extend(
        format!(
            "xref\n{table}trailer\n<</Info 5 0 R/Prev {}/Root 1 0 R/Size {}>>\n%iText-7.2.5\n%iText-pdfSign-7.2.5\nstartxref\n{at}\n%%EOF\n",
            last_xref(before),
            last_size(before).max(highest.unwrap_or(0) as usize + 1)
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
            container + 2
        )
        .into_bytes(),
    );
    out.extend(squeezed);
    out.extend(format!("\r\nendstream\rendobj\rstartxref\r\n{at}\r\n%%EOF\r\n").into_bytes());
    out
}

/// How a program saves: what it puts before its first object, its line end,
/// the line in which it names itself, and what follows the last word.
struct Save {
    before: &'static str,
    line: &'static str,
    note: &'static str,
    after: &'static str,
}

impl Save {
    /// One save with a classic table, as each of them writes it into a file
    /// that has one.
    fn to(&self, before: &[u8], objects: &[(u32, String)]) -> Vec<u8> {
        let Self {
            line, note, after, ..
        } = self;
        let mut out = before.to_vec();
        out.extend(self.before.bytes());
        let file = File::read(before, before).expect("reads");
        let mut objects = objects.to_vec();
        objects.sort_unstable();
        let mut table = format!("0 1{line}0000000000 65535 f\r\n");
        for (number, body) in &objects {
            table.push_str(&format!("{number} 1{line}{:010} 00000 n\r\n", out.len()));
            out.extend(format!("{number} 0 obj{line}{body}{line}endobj{line}").into_bytes());
        }
        let last = objects.last().map_or(0, |(number, _)| *number);
        let mut trailer = file.last().trailer().clone();
        let mut entry = |name: &str, value| trailer.insert(name.as_bytes().to_vec(), value);
        entry("Prev", Value::number(file.last().xref_at()));
        entry(
            "Size",
            Value::number(last_size(before).max(last as usize + 1)),
        );
        let at = out.len();
        let trailer = written(&trailer);
        out.extend(
            format!("xref{line}{table}trailer{line}{trailer}{line}{note}startxref{line}{at}{line}%%EOF{after}")
                .into_bytes(),
        );
        out
    }
}

fn written(dict: &Dict) -> String {
    let mut out = Vec::new();
    Value::Dict(dict.clone()).write(&mut out);
    String::from_utf8(out).expect("text")
}

/// The numbers of our catalog, its first page, the information and the
/// metadata, and the first free one.
fn numbers(original: &[u8]) -> [u32; 5] {
    let file = File::read(original, original).expect("reads");
    let view = file.last();
    let catalog = view.catalog().expect("a catalog");
    let number = |value: Option<&Value>| value.and_then(Value::as_ref).expect("a number");
    [
        view.root().expect("a root"),
        super::changes::pages(view, &catalog).expect("pages")[0],
        number(get(view.trailer(), "Info")),
        number(get(&catalog, "Metadata")),
        view.size() as u32,
    ]
}

/// The dictionary under a number with these entries, or without where there
/// is nothing.
fn with(original: &[u8], number: u32, entries: &str) -> String {
    let file = File::read(original, original).expect("reads");
    let mut found = file.last().numbered(number).expect("a dictionary");
    for (name, value) in &dict(entries) {
        found.insert(name.clone(), value.clone());
    }
    written(&found)
}

/// Our packet as iText and Acrobat write it: what is one word becomes an
/// attribute.
fn rewritten(original: &[u8], number: u32) -> String {
    let file = File::read(original, original).expect("reads");
    let object = file.last().object(number).expect("a packet");
    let packet = file.stream(&object).expect("opens").into_owned();
    let packet = String::from_utf8(packet).expect("text");
    let (from, to) = ("<pdf:Keywords>", "</pdf:Keywords>");
    let at = packet.find(from).expect("our keywords");
    let end = packet.find(to).expect("their end");
    let words = &packet[at + from.len()..end];
    let attributes = format!("<rdf:Description pdf:Keywords=\"{words}\" pdf:Producer=\"theirs\"");
    let packet = format!("{}{}", &packet[..at], &packet[end + to.len()..]).replacen(
        "<rdf:Description",
        &attributes,
        1,
    );
    stream("/Type /Metadata /Subtype /XML", &packet)
}

const EMPTY: &str = "/Type /XObject /Subtype /Form /BBox [0 0 0 0]";
const DRAWN: &str = "/Type /XObject /Subtype /Form /BBox [0 0 60 30]";

/// A name, how it saves, and what it writes.
type Program = (&'static str, Save, Vec<(u32, String)>);

/// What each program writes for a signature. `place` is the empty field the
/// report has for one.
fn programs(original: &[u8], place: Option<u32>) -> Vec<Program> {
    let [root, page, information, metadata, free] = numbers(original);
    let (signature, picture) = (free, free + 1);
    let field = place.unwrap_or(free + 2);
    let is_new = place.is_none();
    let in_form = |more: &str| {
        let form = format!("/AcroForm << /Fields [{field} 0 R] /SigFlags 3 {more} >>");
        (root, with(original, root, &format!("<< {form} >>")))
    };
    // A field of its own, or what is written into the empty one.
    let widget = |seen: &str, hidden: &str| {
        let filled = format!("/V {signature} 0 R /P {page} 0 R /AP << /N {picture} 0 R >>");
        match place {
            Some(place) => (
                place,
                with(original, place, &format!("<< {filled} {seen} >>")),
            ),
            None => (
                field,
                format!(
                    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature1) /Rect [0 0 0 0] {filled} {hidden} >>"
                ),
            ),
        }
    };
    let on_page = is_new.then(|| {
        (
            page,
            with(original, page, &format!("<< /Annots [{field} 0 R] >>")),
        )
    });
    let sig = |more: &str| {
        (
            signature,
            waiting(APPROVAL).replacen("/Filter", &format!("{more} /Filter"), 1),
        )
    };
    let drawing = |seen: bool| {
        let entries = if is_new || !seen { EMPTY } else { DRAWN };
        (picture, stream(entries, "q Q"))
    };
    let noted = (
        information,
        with(
            original,
            information,
            "<< /Producer (theirs; modified using iText) /ModDate (D:20270115080000+03'00') >>",
        ),
    );
    let with_page = |mut objects: Vec<(u32, String)>| {
        objects.extend(on_page.clone());
        objects
    };
    vec![
        (
            "iText 5",
            Save {
                before: "\n",
                line: "\n",
                note: "%iText-5.5.13.3\n",
                after: "\n",
            },
            with_page(vec![
                in_form("/DA (/Helv 0 Tf 0 g )"),
                widget("/F 132", "/F 132"),
                sig(
                    "/M (D:20270115080000+03'00') /Reason (Report 7) /Prop_Build << /App << /Name /x >> >>",
                ),
                drawing(true),
                noted.clone(),
                (metadata, rewritten(original, metadata)),
            ]),
        ),
        (
            "OpenPDF",
            Save {
                before: "\n",
                line: "\n",
                note: "",
                after: "\n",
            },
            with_page(vec![
                in_form(""),
                widget("/F 132", "/F 132"),
                sig(""),
                drawing(true),
                noted,
            ]),
        ),
        (
            "PDFBox",
            Save {
                before: "\r\n",
                line: "\n",
                note: "",
                after: "\n",
            },
            with_page(vec![
                in_form(
                    "/DA (/Helv 0 Tf 0 g ) /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
                ),
                widget("/F 4 /Rect [0.0 0.0 0.0 0.0]", "/F 4"),
                sig("/Name (Ada)"),
                drawing(false),
            ]),
        ),
        (
            "Acrobat",
            Save {
                before: "\r",
                line: "\r",
                note: "",
                after: "\r\n",
            },
            with_page(vec![
                in_form(""),
                widget(
                    "/F 132 /NM (0b1c-7) /Ff 0 /Border [0 0 0] /BS << /W 1 /S /S >> /M (D:20270115080000+03'00') /MK << >>",
                    "/F 132 /NM (0b1c-7) /Ff 0 /BS << /W 0 >> /M (D:20270115080000+03'00') /MK << >>",
                ),
                sig("/M (D:20270115080000+03'00')"),
                drawing(true),
                (metadata, rewritten(original, metadata)),
            ]),
        ),
        (
            "one line end more",
            Save {
                before: "\n",
                line: "\r\n",
                note: "",
                after: "\r\n\r\n",
            },
            with_page(vec![
                in_form(""),
                widget("", "/F 132"),
                sig(""),
                drawing(true),
            ]),
        ),
    ]
}

/// Our own page, as it is and with one empty place for a signature, signed by
/// each program the way its source says (Acrobat's as its files are).
#[test]
fn a_page_of_ours_signed_by_any_program_is_taken_and_lasts() {
    let plain = super::tests::typst_page();
    let place = numbers(&plain)[4];
    let with_a_place = with_signature_place(&plain, 0, [70, 10, 130, 40]).expect("a place");
    for (original, place) in [(plain, None), (with_a_place, Some(place))] {
        let desk = Desk::on(original);
        for (name, save, objects) in programs(&desk.sheet, place) {
            // A form that names a way to draw is for a page without one.
            let objects: Vec<(u32, String)> = objects;
            let signed = seal(save.to(&desk.sheet, &objects), |message| {
                desk.world.sign(message, &Style::default())
            });
            accepted_twice(&desk.sheet, &signed);
            assert_eq!(desk.verdicts(&signed)[0], "accepted", "{name} {place:?}");
            let lasting = desk.lasting(&signed);
            assert_eq!(desk.verdicts(&lasting), ["accepted"; 2], "{name} {place:?}");
        }
    }
}

/// What a signing program writes into an empty place, and no more.
#[test]
fn an_empty_place_takes_what_a_program_writes_and_nothing_else() {
    let plain = super::tests::typst_page();
    let [root, page, .., place] = numbers(&plain);
    let original = with_signature_place(&plain, 0, [70, 10, 130, 40]).expect("a place");
    let desk = Desk::on(original);
    let written = |entries: &str, from: &str, to: &str| {
        let widget = with(&desk.sheet, place, &format!("<< /V 40 0 R {entries} >>"));
        assert!(widget.contains(from), "{widget}");
        let widget = widget.replacen(from, to, 1);
        let save = Save {
            before: "\n",
            line: "\n",
            note: "",
            after: "\n",
        };
        desk.alone(&cover(save.to(
            &desk.sheet,
            &[
                (place, widget),
                (40, waiting(APPROVAL)),
                (41, "<< /Annots [] >>".into()),
            ][..2 + usize::from([entries, to].concat().contains("41 0 R"))],
        )))
    };
    let filled = |entries: &str| written(entries, "", "");
    // What it is and its flags are not looked up somewhere else.
    for (from, to) in [
        ("/Subtype /Widget", "/Subtype 41 0 R"),
        ("/FT /Sig", "/FT 41 0 R"),
        ("/F 4", "/F 41 0 R"),
        ("/F 4", "/Ff 41 0 R /F 4"),
    ] {
        for verdict in written("", from, to) {
            assert_ne!(verdict, "accepted", "{to}");
        }
    }
    for entries in [
        "",
        "/NM (x)",
        "/F 132",
        "/Border [0 0 0]",
        "/Border [0 0 1]",
        "/Ff 1",
        "/BS << /W 1 >>",
        "/Rect [1 1 1 1]",
        &format!("/P {page} 0 R"),
    ] {
        assert_eq!(filled(entries), ["accepted"; 2], "{entries}");
    }
    for entries in [
        "/NM 5",
        "/F 2",
        "/F 6",
        "/F 36",
        "/F 4.0",
        "/Border [0 0 90]",
        "/Border [9 9 1]",
        "/Border [0 0 1 [3]]",
        "/Border 41 0 R",
        "/Ff (x)",
        "/Rect [0 0 140 90]",
        "/P 41 0 R",
        &format!("/P {root} 0 R"),
        "/A << /S /Named >>",
        "/T (Other)",
        "/FT /Tx",
        "/Parent 41 0 R",
    ] {
        for verdict in filled(entries) {
            assert_ne!(verdict, "accepted", "{entries}");
        }
    }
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
            (617, stream("", &certificate("x"))),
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
