//! Whole files somebody without a key forged from a good lasting one.
//!
//! Each begins as a report with a line of text, signed and made to last, and
//! is then changed by appending bytes. All of them went through once. Each is
//! held against both calls a server makes, and what a viewer shows for it is
//! printed by the ignored test at the end.

use std::path::Path;
use std::process::Command;

use super::changes::reasons;
use super::shown;
use super::tests::{certificate, cover, update};
use super::value::{Dict, Value};
use super::*;
use crate::lasting::{check_carried, make_lasting};
use crate::loaded::check_loaded;
use crate::messages;
use crate::mint::*;
use crate::world::World;

const DRAWING: &str = "BT /F1 14 Tf 10 150 Td (Original amount: 100 EUR) Tj ET";
const PLACE: &str = "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approver) /Rect [10 100 190 190] /F 4 /P 3 0 R >>";
const RESULT: &str = "<< /Type /Annot /Subtype /Widget /FT /Tx /T (Result) /V (100) /Rect [20 40 180 70] /F 4 /P 3 0 R >>";
/// Room for a signature, in bytes.
const ROOM: usize = 8 * 1024;

/// A report with a line of text and these fields: 7 is an empty place for a
/// signature that is seen, 8 a text field without a picture of its own.
fn sheet(fields: &str) -> Vec<u8> {
    let form = if fields.is_empty() {
        String::new()
    } else {
        format!("/AcroForm << /Fields [{fields}] >>")
    };
    update(
        b"%PDF-1.7\n",
        &[
            (1, &format!("<< /Type /Catalog /Pages 2 0 R {form} >>")),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (
                3,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [{fields}] >>"
                ),
            ),
            (4, &stream("", DRAWING)),
            (5, "<< /Title (Report 7) /Producer (ours) >>"),
            (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
            (7, PLACE),
            (8, RESULT),
        ],
        "",
    )
}

pub(super) fn stream(entries: &str, data: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// An object under the number of the page's drawing, and a trailer, as
/// somebody hides them for a viewer that rebuilds the file.
fn hidden() -> String {
    format!(
        "\n4 0 obj\n{}\nendobj\ntrailer\n<< /Root 1 0 R /Size 99 >>\n",
        stream("", "BT /F1 14 Tf 10 150 Td (FORGED BY REPAIR) Tj ET")
    )
}

/// The report as a server hands it out, and everybody who signs and stamps.
pub(super) struct Desk {
    pub(super) world: World,
    pub(super) sheet: Vec<u8>,
}

impl Desk {
    pub(super) fn new(fields: &str) -> Self {
        Self::on(sheet(fields))
    }

    pub(super) fn on(sheet: Vec<u8>) -> Self {
        Self {
            world: World::new(Scheme::P256),
            sheet,
        }
    }

    pub(super) fn signed(&self) -> Vec<u8> {
        self.world.load_on(&self.sheet, |message| {
            self.world.sign(message, &Style::default())
        })
    }

    pub(super) fn lasting(&self, signed: &[u8]) -> Vec<u8> {
        self.world
            .about_on(&self.sheet, signed, NOW, |loaded| {
                make_lasting(loaded, &self.world, &self.world)
            })
            .expect("made to last")
    }

    /// What the two calls say: on the day after, and two years later without
    /// a network.
    pub(super) fn verdicts(&self, file: &[u8]) -> [&'static str; 2] {
        let ask = |now, by_file: bool| {
            let asked = self.world.about_on(&self.sheet, file, now, |loaded| {
                if by_file {
                    check_carried(loaded).map(|_| ())
                } else {
                    check_loaded(loaded, &self.world).map(|_| ())
                }
            });
            asked.map_or_else(|key| key, |()| "accepted")
        };
        [ask(NOW + DAY, false), ask(NOW + 2 * YEAR, true)]
    }

    /// The two checks on what was added, each asked alone. The signature is
    /// in the first revision of all files here.
    pub(super) fn alone(&self, file: &[u8]) -> [&'static str; 2] {
        let read = File::read(&self.sheet, file);
        let key = |asked: Result<(), crate::check::Refusal>| {
            asked.map_or_else(|refusal| refusal.key(), |()| "accepted")
        };
        match read {
            Err(refusal) => [refusal.key(); 2],
            Ok(file) => [
                key(reasons(&file).map(|_| ())),
                key(shown::unchanged(&file, 0)),
            ],
        }
    }

    /// The catalog of the last revision with one more change.
    pub(super) fn catalog(&self, file: &[u8], change: impl FnOnce(&mut Dict)) -> String {
        let file = File::read(&self.sheet, file).expect("reads");
        let mut catalog = file.last().catalog().expect("a catalog").clone();
        change(&mut catalog);
        let mut out = Vec::new();
        Value::Dict(catalog).write(&mut out);
        String::from_utf8(out).expect("text")
    }

    /// Put a stamp into the place that waits for one.
    fn stamp(&self, pdf: Vec<u8>, stamper: &Holder) -> Vec<u8> {
        self.world.clock.set(NOW + 60);
        seal(pdf, |message| {
            let digest = crate::algorithm::Hash::Sha256.of(message);
            self.world
                .token_by(stamper, &digest, &[1; 16], &Style::default())
        })
    }
}

pub(super) fn dict(text: &str) -> Dict {
    let read = super::value::Reader::new(text.as_bytes(), 0).value();
    read.expect("reads")
        .as_dict()
        .expect("a dictionary")
        .clone()
}

pub(super) fn form(catalog: &mut Dict) -> Dict {
    let form = super::value::get(catalog, "AcroForm").expect("a form");
    form.as_dict().expect("in place").clone()
}

/// The dictionary of a signature or a stamp with an empty place.
pub(super) fn waiting(kind: &str) -> String {
    format!(
        "<< {kind} /Filter /Adobe.PPKLite /ByteRange [0 1111111111 2222222222 3333333333] /Contents <{}> >>",
        "00".repeat(ROOM)
    )
}

const STAMP: &str = "/Type /DocTimeStamp /SubFilter /ETSI.RFC3161";
pub(super) const APPROVAL: &str = "/Type /Sig /SubFilter /ETSI.CAdES.detached";

/// Write the byte range of the last signature and the signature itself.
pub(super) fn seal(pdf: Vec<u8>, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
    let mut pdf = cover(pdf);
    let word = b"/Contents <00";
    let start = pdf
        .windows(word.len())
        .rposition(|found| found == word)
        .expect("a place")
        + word.len()
        - 3;
    let end = start + 2 * ROOM + 2;
    let digits = hex::encode(sign(&[&pdf[..start], &pdf[end..]].concat()));
    pdf[start + 1..start + 1 + digits.len()].copy_from_slice(digits.as_bytes());
    pdf
}

fn last(pdf: &[u8], word: &[u8]) -> usize {
    pdf.windows(word.len())
        .rposition(|found| found == word)
        .expect("in the file")
}

/// Push the last cross-reference's address away from its word.
fn with_a_gap(mut pdf: Vec<u8>, spaces: usize) -> Vec<u8> {
    let at = last(&pdf, b"startxref") + b"startxref".len();
    pdf.splice(at..at, std::iter::repeat_n(b' ', spaces));
    pdf
}

fn information(producer: &str) -> String {
    format!("<< /Title (Report 7) /Producer (v7{producer}) >>")
}

/// A name, the file, and the good file it was made from.
type Forged = (&'static str, Desk, Vec<u8>, Vec<u8>);

fn repaired() -> Vec<Forged> {
    let mut found: Vec<Forged> = Vec::new();
    let mut add = |name, forge: &dyn Fn(&Desk, &[u8]) -> Vec<u8>| {
        let desk = Desk::new("");
        let lasting = desk.lasting(&desk.signed());
        let forged = forge(&desk, &lasting);
        found.push((name, desk, forged, lasting));
    };
    add(
        "a gap after startxref and objects in a string",
        &|_, good| with_a_gap(update(good, &[(5, &information(&hidden()))], ""), 16 * 1024),
    );
    add(
        "spaces after the last end and objects in a string",
        &|_, good| {
            let mut pdf = update(good, &[(5, &information(&hidden()))], "");
            pdf.extend(std::iter::repeat_n(b' ', 16 * 1024));
            pdf
        },
    );
    add("a gap in the signed revision", &|desk, _| {
        let objects = [
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >> >>"
                    .to_string(),
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [21 0 R] >>".to_string(),
            ),
            (5, information(&hidden())),
            (
                21,
                "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R >>".to_string(),
            ),
            (22, waiting(APPROVAL)),
        ];
        let objects: Vec<(u32, &str)> = objects
            .iter()
            .map(|(number, body)| (*number, body.as_str()))
            .collect();
        let pdf = with_a_gap(update(&desk.sheet, &objects, ""), 16 * 1024);
        seal(pdf, |message| desk.world.sign(message, &Style::default()))
    });
    found
}

/// The empty place in the report filled by a stamp that draws.
fn stamped(own: bool) -> Forged {
    let desk = Desk::new("7 0 R");
    let lasting = desk.lasting(&desk.signed());
    let filled = PLACE.replace(">>", "/V 40 0 R /AP << /N 41 0 R >> >>");
    let picture = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 180 90] /Resources << /Font << /F1 6 0 R >> >>",
        "1 g 0 0 180 90 re f 0 g BT /F1 12 Tf 5 40 Td (FORGED APPROVED 999999 EUR) Tj ET",
    );
    let pdf = update(
        &lasting,
        &[(7, &filled), (40, &waiting(STAMP)), (41, &picture)],
        "",
    );
    let stranger = World::new(Scheme::P256);
    let stamper = if own {
        &stranger.stamper
    } else {
        &desk.world.stamper
    };
    let forged = desk.stamp(pdf, stamper);
    let name = if own {
        "a picture under a stamp of one's own"
    } else {
        "a picture under a bought stamp"
    };
    (name, desk, forged, lasting)
}

/// A font and a way to draw for a field without a picture of its own.
fn redrawn() -> Forged {
    let desk = Desk::new("8 0 R");
    let lasting = desk.lasting(&desk.signed());
    let catalog = desk.catalog(&lasting, |catalog| {
        let mut form = form(catalog);
        form.insert(
            b"DA".to_vec(),
            Value::Text(b"/Evil 24 Tf 0 g".to_vec().into()),
        );
        form.insert(
            b"DR".to_vec(),
            Value::Dict(dict("<< /Font << /Evil 40 0 R >> >>")),
        );
        catalog.insert(b"AcroForm".to_vec(), Value::Dict(form));
    });
    let forged = update(
        &lasting,
        &[
            (1, &catalog),
            (
                40,
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /zero 41 0 R /one 41 0 R >> /Encoding << /Type /Encoding /Differences [48 /zero /one] >> /FirstChar 48 /LastChar 49 /Widths [1000 1000] /Resources << >> >>",
            ),
            (
                41,
                &stream("", "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
            ),
        ],
        "",
    );
    (
        "a font for a field without a picture",
        desk,
        forged,
        lasting,
    )
}

/// What Poppler reads and draws for a file.
pub(super) fn viewed(name: &str, pdf: &[u8]) -> (String, Vec<u8>) {
    let place = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/forged");
    std::fs::create_dir_all(&place).expect("a folder");
    let file = place.join(format!("{}.pdf", name.replace(' ', "-")));
    std::fs::write(&file, pdf).expect("written");
    let run = |program: &str, before: &[&str], after: &[&str]| {
        Command::new(program)
            .args(before)
            .arg(&file)
            .args(after)
            .output()
            .unwrap_or_else(|_| panic!("{program} is not installed"))
            .stdout
    };
    let text = run("pdftotext", &["-q"], &["-"]);
    let picture = run("pdftoppm", &["-q", "-r", "72", "-f", "1", "-l", "1"], &[]);
    (String::from_utf8_lossy(&text).trim().to_string(), picture)
}

fn all() -> Vec<Forged> {
    let mut all = repaired();
    all.extend([stamped(true), stamped(false), redrawn()]);
    all
}

#[test]
#[ignore = "needs pdftotext and pdftoppm; prints what a viewer shows for each file"]
fn what_a_viewer_shows_for_the_forged_files() {
    for (name, desk, forged, good) in all() {
        let (honest, honest_picture) = viewed("good", &good);
        let (text, picture) = viewed(name, &forged);
        let other = picture
            .iter()
            .zip(&honest_picture)
            .filter(|(one, other)| one != other)
            .count();
        println!("{name}");
        println!("  the two calls: {:?}", desk.verdicts(&forged));
        println!("  the two checks alone: {:?}", desk.alone(&forged));
        println!("  pdftotext: {text:?}, and of the good file {honest:?}");
        println!(
            "  pdftoppm: {other} of {} bytes of the picture are others",
            honest_picture.len()
        );
    }
}

/// No answer but a refusal, from both calls and from each check alone.
pub(super) fn is_refused(name: &str, desk: &Desk, forged: &[u8]) {
    for verdict in desk.verdicts(forged) {
        assert_ne!(verdict, "accepted", "{name}");
    }
    for verdict in desk.alone(forged) {
        assert_ne!(verdict, "accepted", "{name}, alone");
    }
}

#[test]
fn a_file_that_a_viewer_would_rebuild_is_refused() {
    for (name, desk, forged, good) in repaired() {
        is_refused(name, &desk, &forged);
        if name != "a gap in the signed revision" {
            assert_eq!(desk.verdicts(&good), ["accepted"; 2], "{name}");
        }
    }
}

/// The end of every update is written one way. Nothing here hides a word, so
/// this rule stands alone.
#[test]
fn an_update_ends_exactly() {
    let desk = Desk::new("");
    let signed = desk.signed();
    let later = update(&signed, &[], "");
    let end = last(&later, b"startxref");
    let number = String::from_utf8(later[end + 10..later.len() - 7].to_vec()).expect("digits");
    let ending = |before: &str, text: &str| {
        let whole = [
            &later[..end],
            before.as_bytes(),
            text.replace('N', &number).as_bytes(),
        ]
        .concat();
        super::tests::refusal(&desk.sheet, &whole)
    };
    for text in [
        "startxref\nN\n%%EOF",
        "startxref\nN\n%%EOF\n",
        "startxref\rN\r%%EOF\r",
        "startxref\r\nN\r\n%%EOF\r\n",
        "startxref\nN\n%%EOF\n\n",
        "startxref\r\nN\r\n%%EOF\r\n\r\n",
    ] {
        assert_eq!(ending("", text), "accepted", "{text:?}");
    }
    assert_eq!(
        ending("%iText-7.2.5\n%iText-sign-7.2.5\n", "startxref\nN\n%%EOF\n"),
        "accepted",
        "a program names itself"
    );
    for text in [
        "startxref N\n%%EOF\n",
        "startxref\n\nN\n%%EOF\n",
        "startxref \nN\n%%EOF\n",
        "startxref\n N\n%%EOF\n",
        "startxref\nN \n%%EOF\n",
        "startxref\nN\n\n%%EOF\n",
        "startxref\nN\n%%EOF\n\n\n",
        "startxref\nN\n%%EOF\n \n",
        "startxref\nN\n%%EOF ",
        "startxref\n%x\nN\n%%EOF\n",
        "startxref\n+N\n%%EOF\n",
    ] {
        assert_ne!(ending("", text), "accepted", "{text:?}");
    }
    let long = format!("%{}\n", "x".repeat(200));
    let many = "%x\n".repeat(20);
    for before in [
        "         ",
        "% \u{1b}\n",
        "%PDF-1.7\n",
        "%%EOF\n",
        &long,
        &many,
    ] {
        assert_ne!(
            ending(before, "startxref\nN\n%%EOF\n"),
            "accepted",
            "{before:?}"
        );
    }
}

/// Between the parts of an update there is a line end, and in a table nothing
/// but the table.
#[test]
fn an_update_has_no_room_between_its_parts() {
    let desk = Desk::new("");
    let signed = desk.signed();
    let note = information("");
    let good = update(&signed, &[(5, &note)], "");
    assert_eq!(super::tests::refusal(&desk.sheet, &good), "accepted");
    let text = String::from_utf8_lossy(&good[signed.len()..]).into_owned();
    let at = good.len() - text.len();
    let gap = " ".repeat(20);
    for (from, to) in [
        ("5 0 obj", "5  0 obj"),
        ("5 0 obj", "5 0%x\nobj"),
        ("\nendobj\n", "%x\nendobj\n"),
        ("endobj\nxref", "endobj xref"),
        ("endobj\nxref", &format!("endobj{gap}\nxref")),
        ("endobj\nxref", "endobj\n%x\nxref"),
        ("xref\n5 1", "xref\n\n5 1"),
        ("5 1\n", "5  1\n"),
        ("5 1\n", "5 1\n\n"),
        (" n \n", " n  \n"),
        (" n \n", " n\n"),
        ("\ntrailer", " trailer"),
        ("trailer\n", "trailer%x\n"),
        (">>\nstartxref", ">>startxref"),
    ] {
        assert!(text.contains(from), "{from:?}");
        // The table and its address move with what is put in front of them.
        let moved = text.replacen(from, to, 1);
        let table = at + moved.find("xref").expect("a table");
        let old = format!("startxref\n{}", at + text.find("xref").expect("a table"));
        let moved = moved.replace(&old, &format!("startxref\n{table}"));
        let whole = [&good[..at], moved.as_bytes()].concat();
        assert_ne!(
            super::tests::refusal(&desk.sheet, &whole),
            "accepted",
            "{from:?} as {to:?}"
        );
    }
}

/// Every place where bytes are free after the signature, with the usual end.
/// An object or a trailer may stand in none of them. A word that makes
/// neither may: an address ends in "/stream.crl".
#[test]
fn nothing_a_viewer_would_find_is_hidden_after_the_signature() {
    let desk = Desk::new("");
    let signed = desk.signed();
    let catalog = |store: &str| {
        desk.catalog(&signed, |catalog| {
            catalog.insert(b"DSS".to_vec(), Value::Dict(dict(store)));
        })
    };
    let stored = catalog("<< /Certs [40 0 R] >>");
    // A deflate stream that keeps its bytes as they are.
    let packed = |data: &str| {
        let mut out = vec![0x78, 1, 1];
        out.extend((data.len() as u16).to_le_bytes());
        out.extend((!(data.len() as u16)).to_le_bytes());
        out.extend(data.as_bytes());
        let (mut one, mut two) = (1u32, 0u32);
        for byte in data.bytes() {
            one = (one + u32::from(byte)) % 65_521;
            two = (two + one) % 65_521;
        }
        out.extend((two << 16 | one).to_be_bytes());
        out
    };
    let files = |word: &str| {
        let in_a_string = information(word);
        let in_a_name = format!("<< /Certs [40 0 R] /VRI << /{} 40 0 R >> >>", word.trim());
        let whole = certificate(word);
        let kept = stream("", &whole);
        let raw = packed(&whole);
        let marks = "X".repeat(raw.len());
        let marked = stream("/Filter /FlateDecode", &marks);
        let mut squeezed = update(&signed, &[(1, &stored), (40, &marked)], "");
        let at = last(&squeezed, marks.as_bytes());
        squeezed[at..at + raw.len()].copy_from_slice(&raw);
        let mut all = vec![
            ("a string", update(&signed, &[(5, &in_a_string)], "")),
            (
                "a stream",
                update(&signed, &[(1, &stored), (40, &kept)], ""),
            ),
            ("a stream with a filter", squeezed),
        ];
        if !word
            .trim()
            .contains(|sign: char| sign.is_whitespace() || "/%<".contains(sign))
        {
            let named = desk.catalog(&signed, |catalog| {
                catalog.insert(b"DSS".to_vec(), Value::Dict(dict("<< /Certs [40 0 R] >>")));
            });
            let named = named.replace("/DSS << /Certs [40 0 R] >>", &format!("/DSS {in_a_name}"));
            assert!(named.contains(&in_a_name), "{named}");
            let body = stream("", &certificate("x"));
            all.push(("a name", update(&signed, &[(1, &named), (40, &body)], "")));
        }
        all
    };
    for word in [
        "anything else",
        "http://crl.example.com/stream.crl",
        "\nobjects ",
        "\nendobj ",
        " trailer ",
        " xref ",
        "\nstartxref ",
        " %%EOF ",
        " stream ",
        " endstream ",
        "stream",
        "trailer",
        "endobj",
    ] {
        for (place, file) in files(word) {
            let got = super::tests::refusal(&desk.sheet, &file);
            assert_eq!(got, "accepted", "{word:?} in {place}");
        }
    }
    for word in [
        "\n4 0 obj ",
        " 4\t0\tobjects",
        " 4 0%c\nobj ",
        "9\n0 obj ",
        " trailer%c\n<< /Size 9 >> ",
        " << /Root 4 0 R >> ",
        "/Encrypt<<",
        "/Info 4 0 R",
        "/R#6fot 4 0 R",
    ] {
        for (place, file) in files(word) {
            assert_eq!(
                super::tests::refusal(&desk.sheet, &file),
                messages::UNREADABLE,
                "{word:?} in {place}"
            );
        }
    }
}

/// People write reasons and titles. They may, in what they sign.
#[test]
fn a_signer_may_write_about_a_stream() {
    let desk = Desk::new("");
    let sign = |reason: &str| {
        let sig = waiting(APPROVAL).replace("/Filter", &format!("/Reason ({reason}) /Filter"));
        let pdf = update(
            &desk.sheet,
            &[
                (
                    1,
                    "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >> >>",
                ),
                (
                    3,
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [21 0 R] >>",
                ),
                (
                    21,
                    "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R >>",
                ),
                (22, &sig),
            ],
            "",
        );
        let signed = seal(pdf, |message| desk.world.sign(message, &Style::default()));
        desk.verdicts(&signed)[0]
    };
    assert_eq!(
        sign("no objection to waste stream 5 of trailer 7"),
        "accepted"
    );
    assert_eq!(sign("x\ntrailer"), "accepted", "a word is no trailer");
    assert_eq!(sign("4 0 obj"), messages::UNREADABLE);
    assert_eq!(sign("x\ntrailer <<"), messages::UNREADABLE);
    assert_eq!(sign("x << /Root 4 0 R"), messages::UNREADABLE);
}

/// After the signature a trailer names the parts of the file and nothing else.
#[test]
fn a_later_trailer_says_nothing_new() {
    let desk = Desk::new("");
    let signed = desk.signed();
    let with = |more: &str| super::tests::refusal(&desk.sheet, &update(&signed, &[], more));
    assert_eq!(with("/ID [<00> <01>]"), "accepted");
    assert_eq!(with("/Other 4 0 R"), messages::ADDED_AFTER);
    assert_eq!(with("/XRefStm 9"), messages::UNREADABLE);
}

/// Whoever buys a stamp, or makes one, does not draw with it.
#[test]
fn a_stamp_draws_nothing_in_a_place_that_was_empty() {
    for own in [true, false] {
        let (name, desk, forged, good) = stamped(own);
        is_refused(name, &desk, &forged);
        assert_eq!(desk.verdicts(&good), ["accepted"; 2], "{name}");
        // The two checks each say it, so neither leans on the other.
        assert_eq!(desk.alone(&forged), [messages::ADDED_AFTER; 2], "{name}");
    }
}

/// What it is called, the place, the place under it, what changes and whether
/// that is taken.
type Case<'a> = (&'a str, &'a str, Option<&'a str>, Vec<(u32, String)>, bool);

/// A place nobody sees may hold a stamp. A place that is seen holds nothing
/// new after the signature, by whatever road it is filled.
#[test]
fn only_a_hidden_place_is_filled_after_the_signature() {
    let hidden = PLACE.replace("/F 4", "/F 6");
    let flat = PLACE.replace("[10 100 190 190]", "[0 0 0 0]");
    let parent = "<< /FT /Sig /T (Approver) /Kids [9 0 R] >>";
    let kid = PLACE.replace("/FT /Sig /T (Approver)", "/Parent 7 0 R");
    let hidden_kid = kid.replace("/F 4", "/F 6");
    let filled = |place: &str| place.replacen(" >>", " /V 40 0 R >>", 1);
    let seen = |place: &str| place.replace("/F 6", "/F 4");
    let cases: Vec<Case<'_>> = vec![
        ("hidden", &hidden, None, vec![(7, filled(&hidden))], true),
        ("flat", &flat, None, vec![(7, filled(&flat))], true),
        (
            "no picture yet",
            PLACE,
            None,
            vec![(7, filled(PLACE))],
            false,
        ),
        (
            "shown now",
            &hidden,
            None,
            vec![(7, filled(&seen(&hidden)))],
            false,
        ),
        (
            "a hidden kid",
            parent,
            Some(&hidden_kid),
            vec![(7, filled(parent))],
            true,
        ),
        (
            "a kid that is seen",
            parent,
            Some(&kid),
            vec![(7, filled(parent))],
            false,
        ),
        (
            "a kid that is shown now",
            parent,
            Some(&hidden_kid),
            vec![(7, filled(parent)), (9, seen(&hidden_kid))],
            false,
        ),
    ];
    for (name, place, kid, changes, is_taken) in cases {
        for kind in [STAMP, APPROVAL] {
            let mut sheet = sheet("7 0 R");
            let mut objects = vec![(7, place)];
            objects.extend(kid.map(|kid| (9, kid)));
            sheet = update(&sheet, &objects, "");
            let desk = Desk::on(sheet);
            let signed = desk.signed();
            let sig = waiting(kind);
            let mut changes: Vec<(u32, &str)> = changes
                .iter()
                .map(|(number, body)| (*number, body.as_str()))
                .collect();
            changes.push((40, &sig));
            let pdf = cover(update(&signed, &changes, ""));
            let alone = desk.alone(&pdf);
            assert_eq!(alone[1] == "accepted", is_taken, "{name} {kind}: {alone:?}");
            let expected = match (is_taken, kind) {
                (false, _) => messages::ADDED_AFTER,
                (true, STAMP) => "accepted",
                (true, _) => messages::MORE_THAN_ONE,
            };
            assert_eq!(alone[0], expected, "{name} {kind}");
        }
    }
}

/// A new field is a widget. Another kind of note is drawn by its own rules,
/// also when its rectangle is a point.
#[test]
fn a_field_is_no_other_kind_of_note() {
    let desk = Desk::new("");
    let lasting = desk.lasting(&desk.signed());
    let with = |kind: &str| {
        let file = File::read(&desk.sheet, &lasting).expect("reads");
        let prepared = append_field(&file, &[], Kind::Stamp, 64).expect("a field");
        let pdf = prepared.embed(b"a stamp").expect("fits");
        let word = b"/Subtype /Widget";
        let at = last(&pdf, word);
        let mut pdf = pdf;
        pdf[at..at + word.len()].copy_from_slice(format!("/Subtype {kind}").as_bytes());
        desk.alone(&pdf)
    };
    assert_eq!(with("/Widget"), ["accepted"; 2]);
    assert_eq!(with("/Link  "), [messages::ADDED_AFTER; 2]);
    assert_eq!(with("/Stamp "), [messages::ADDED_AFTER; 2]);
}

/// A place is hidden when every viewer says so. A flag written as a fraction
/// or past a viewer's room is none there.
#[test]
fn a_hidden_place_is_hidden_for_everybody() {
    let desk = Desk::new("");
    let with = |flags: &str| {
        let field = PLACE
            .replace("/F 4", &format!("/F {flags}"))
            .replace(" >>", " /V 22 0 R >>");
        let objects = [
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >> >>",
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [21 0 R] >>",
            ),
            (21, &field),
            (22, &waiting(APPROVAL)),
        ];
        desk.alone(&cover(update(&desk.sheet, &objects, "")))
    };
    assert_eq!(with("2"), ["accepted"; 2]);
    assert_eq!(with("+6"), ["accepted"; 2]);
    for flags in ["2.0", "2.", "4294967298", "65538", "-2", "4"] {
        for verdict in with(flags) {
            assert_ne!(verdict, "accepted", "{flags}");
        }
    }
}

#[test]
fn the_form_says_nothing_new_about_a_field_without_a_picture() {
    let (name, desk, forged, good) = redrawn();
    is_refused(name, &desk, &forged);
    assert_eq!(desk.verdicts(&good), ["accepted"; 2], "{name}");
    assert_eq!(desk.alone(&forged), [messages::ADDED_AFTER; 2], "{name}");
}

/// What is said for all fields is taken only where no field listens: PDFBox
/// writes both into any form it opens.
#[test]
fn the_form_gains_its_fields_and_little_else_after_the_signature() {
    let free_text = "<< /Type /Annot /Subtype /FreeText /Contents (100) /DA (/Helv 9 Tf) /Rect [20 40 180 70] >>";
    let unlisted = RESULT;
    let kid_of_text = "<< /FT /Tx /T (Result) /V (100) /Kids [9 0 R] >>";
    for (name, fields, notes, objects, leans) in [
        ("no other field", "", "", vec![], false),
        ("a place for a signature", "7 0 R", "7 0 R", vec![], false),
        ("a text field", "8 0 R", "8 0 R", vec![], true),
        (
            "a text field the form does not list",
            "",
            "8 0 R",
            vec![(8, unlisted)],
            true,
        ),
        ("a text field nobody shows", "8 0 R", "", vec![], true),
        (
            "a text field above its widget",
            "8 0 R",
            "9 0 R",
            vec![
                (8, kid_of_text),
                (
                    9,
                    "<< /Type /Annot /Subtype /Widget /Parent 8 0 R /Rect [20 40 180 70] >>",
                ),
            ],
            true,
        ),
        ("free text", "", "8 0 R", vec![(8, free_text)], true),
    ] {
        let base = sheet(fields);
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [{notes}] >>"
        );
        let mut all = vec![(3, page.as_str())];
        all.extend(objects);
        let desk = Desk::on(update(&base, &all, ""));
        let signed = desk.signed();
        let with = |entry: &str, value: Value| {
            let catalog = desk.catalog(&signed, |catalog| {
                let mut form = form(catalog);
                form.insert(entry.as_bytes().to_vec(), value);
                catalog.insert(b"AcroForm".to_vec(), Value::Dict(form));
            });
            desk.alone(&update(&signed, &[(1, &catalog)], ""))
        };
        let expected = if leans {
            [messages::ADDED_AFTER; 2]
        } else {
            ["accepted"; 2]
        };
        let font = Value::Dict(dict("<< /Font << /Helv 6 0 R >> >>"));
        assert_eq!(with("DR", font), expected, "{name}");
        let appearance = Value::Text(b"/Helv 0 Tf 0 g ".to_vec().into());
        assert_eq!(with("DA", appearance), expected, "{name}");
        for (entry, value) in [
            ("NeedAppearances", Value::Bool(true)),
            ("NeedAppearances", Value::Bool(false)),
            ("Q", Value::number(2)),
            ("CO", Value::List(Vec::new().into())),
            ("XFA", Value::Text(b"x".to_vec().into())),
        ] {
            assert_eq!(
                with(entry, value),
                [messages::ADDED_AFTER; 2],
                "{name} {entry}"
            );
        }
        assert_eq!(
            with("SigFlags", Value::number(1)),
            ["accepted"; 2],
            "{name}"
        );
    }
}

/// Random numbers that are the same on every machine.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, most: usize) -> usize {
        (self.next() % most.max(1) as u64) as usize
    }

    fn one_of<'t, T>(&mut self, things: &'t [T]) -> &'t T {
        &things[self.below(things.len())]
    }
}

/// What programs and forgers write, to be put anywhere.
const PIECES: &[&str] = &[
    " ",
    "\n",
    "\r",
    "\0",
    "%",
    "(",
    ")",
    "<",
    ">",
    "<<",
    ">>",
    "[",
    "]",
    "/",
    "0",
    "1",
    "9",
    "-",
    ".",
    "\n4 0 obj\n",
    "endobj\n",
    "stream\n",
    "\nendstream",
    "trailer\n",
    "xref\n",
    "startxref\n",
    "%%EOF\n",
    "/AP << /N 4 0 R >>",
    "/Rect [0 0 200 200]",
    "/F 4",
    "/F 2",
    "/V 4 0 R",
    "/DA (/F1 40 Tf)",
    "/Subtype /Link",
    "/Annots [7 0 R]",
    "/Contents 41 0 R",
    "/NeedAppearances true",
    "/Length 0",
    "/Type /XRef",
    "/Kids [7 0 R]",
    "/Parent 8 0 R",
    "/OC 6 0 R",
    "/Border [0 0 90]",
    "/MK << /BG [0] >>",
    "/XRefStm 9",
    "/Prev 0",
    "/Size 5",
    "/Filter [null]",
    "/Filter /FlateDecode",
    "/Filter [/FlateDecode null]",
    "/DecodeParms [null]",
    "/DecodeParms << /Predictor 12 >>",
    "/W [1 8 0]",
    "/W [0 4 0]",
    "/Index [3 2]",
    "/Type /ObjStm",
    "/N 1 /First 4",
    "/Extends 80 0 R",
    "/VRI << /A 80 0 R /B 81 0 R >>",
    "/Root 80 0 R",
    "81 0 obj\n",
    "3 0 obj<<",
    "trailer<</Root 80 0 R>>",
    "\n%\n",
];

/// Whole objects for a revision made up on the spot.
const BODIES: &[&str] = &[
    "null",
    "[7 0 R]",
    "[8 0 R 7 0 R]",
    "<< /Title (Report 7) /Producer (x) /ModDate (D:2027) >>",
    "<< /Fields [7 0 R] /SigFlags 3 >>",
    "<< /Certs [41 0 R] /OCSPs [40 0 R] >>",
    "<< /Length 27 >>\nstream\n0 g 0 0 200 200 re f % pic \nendstream",
    "<< /Type /XObject /Subtype /Form /BBox [0 0 200 200] /Length 27 >>\nstream\n0 g 0 0 200 200 re f % pic \nendstream",
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (N) /Rect [0 0 200 200] /F 4 /AP << /N 41 0 R >> >>",
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (N) /Rect [0 0 0 0] /F 132 /V 42 0 R /AP << /N 41 0 R >> >>",
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approver) /Rect [10 100 190 190] /F 4 /P 3 0 R /V 42 0 R /AP << /N 41 0 R >> >>",
    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approver) /Rect [10 100 190 190] /F 2 /P 3 0 R /V 42 0 R /AP << /N 41 0 R >> >>",
    "<< /Type /DocTimeStamp /Filter /Adobe.PPKLite /SubFilter /ETSI.RFC3161 /ByteRange [0 1111111111 2222222222 3333333333] /Contents <616263000000> >>",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>",
];

fn changed(noise: &mut Noise, good: &[u8], from: usize) -> Vec<u8> {
    let mut pdf = good.to_vec();
    for _ in 0..=noise.below(3) {
        let at = from + noise.below(pdf.len() - from);
        let end = (at + noise.below(40)).min(pdf.len());
        match noise.below(7) {
            0 => pdf[at] ^= 1 << noise.below(8),
            1 => pdf[at] = noise.next() as u8,
            2 => drop(pdf.splice(at..at, noise.one_of(PIECES).bytes())),
            3 => drop(pdf.splice(at..end, noise.one_of(PIECES).bytes())),
            4 => drop(pdf.drain(at..end)),
            5 => {
                let copy = pdf[at..end].to_vec();
                let to = from + noise.below(pdf.len() - from);
                pdf.splice(to..to, copy);
            }
            _ => {
                // The same length, so that every address still fits.
                let piece = noise.one_of(PIECES).as_bytes();
                let end = (at + piece.len()).min(pdf.len());
                pdf[at..end].copy_from_slice(&piece[..end - at]);
            }
        }
        if pdf.len() <= from {
            return pdf;
        }
    }
    pdf
}

/// A revision of whole objects, each under some number and for some reason.
fn made_up(noise: &mut Noise, desk: &Desk, good: &[u8]) -> Vec<u8> {
    let numbers = [3, 4, 5, 6, 7, 8, 40, 41, 42];
    let mut objects: Vec<(u32, String)> = Vec::new();
    for _ in 0..=noise.below(3) {
        let number = *noise.one_of(&numbers);
        if objects.iter().all(|(known, _)| *known != number) {
            objects.push((number, noise.one_of(BODIES).to_string()));
        }
    }
    if noise.below(3) > 0 {
        let entries = [
            "/DSS << /Certs [40 0 R] >>",
            "/DSS 40 0 R",
            "/Metadata 41 0 R",
            "/Extensions << >>",
            "/Version /2.0",
        ];
        let more = dict(&format!("<< {} >>", noise.one_of(&entries)));
        let in_form = [
            "/DA (/F1 40 Tf 0 g)",
            "/DR << /Font << /F1 40 0 R >> >>",
            "/SigFlags 1",
            "/Fields [7 0 R 8 0 R 40 0 R]",
            "/Fields [7 0 R 40 0 R]",
            "/NeedAppearances false",
        ];
        let said = dict(&format!("<< {} >>", noise.one_of(&in_form)));
        let which = noise.below(3);
        let catalog = desk.catalog(good, |catalog| {
            if which > 0 {
                more.iter().for_each(|(name, value)| {
                    catalog.insert(name.clone(), value.clone());
                });
            }
            if which < 2 {
                let mut form = form(catalog);
                said.iter().for_each(|(name, value)| {
                    form.insert(name.clone(), value.clone());
                });
                catalog.insert(b"AcroForm".to_vec(), Value::Dict(form));
            }
        });
        objects.push((1, catalog));
    }
    let objects: Vec<(u32, &str)> = objects
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    cover(update(good, &objects, ""))
}

/// A revision with a compressed cross-reference, its rows and the streams it
/// leads to: mostly written well, and then sometimes damaged.
fn streamed(noise: &mut Noise, desk: &Desk, good: &[u8]) -> Vec<u8> {
    let types = [
        "",
        "",
        "/Type /ObjStm",
        "/Type /XRef",
        "/Type /EmbeddedFile",
    ];
    let entries = [
        "",
        "",
        "",
        "/N 1 /First 4",
        "/W [1 4 0]",
        "/Root 80 0 R",
        "/Filter [null]",
        "/Subtype /Form",
    ];
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 81 0 R >>";
    let bodies = [
        certificate("x"),
        certificate("a longer one"),
        certificate("\n4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n"),
        certificate("trailer<</Root 80 0 R>>"),
        format!("3 0 {page}"),
        "BT /F1 14 Tf 10 150 Td (FORGED) Tj ET".to_owned(),
    ];
    let mut objects: Vec<(u32, Vec<u8>)> = Vec::new();
    for number in [80, 81] {
        let entries = format!("{} {}", noise.one_of(&types), noise.one_of(&entries));
        // Half of them are what a store may hold.
        let known = if noise.below(2) == 0 { 2 } else { bodies.len() };
        let body = &bodies[noise.below(known)];
        objects.push((number, stream(&entries, body).into_bytes()));
    }
    let stores = [
        "<< /Certs [80 0 R 81 0 R] >>",
        "<< /Certs [80 0 R 81 0 R] >>",
        "<< /Certs [80 0 R] /OCSPs [81 0 R] >>",
        "<< /Certs [80 0 R] /VRI << /A 81 0 R >> >>",
        "<< /VRI << /A << /Cert [80 0 R 81 0 R] >> >> >>",
    ];
    let store = Value::Dict(dict(noise.one_of(&stores)));
    let catalog = desk.catalog(good, |catalog| {
        catalog.insert(b"DSS".to_vec(), store);
    });
    objects.push((1, catalog.into_bytes()));
    let mut appended = super::hidden::Appended::new(objects);
    appended.widths = *noise.one_of(&[[1, 4, 0], [1, 4, 0], [1, 4, 2], [1, 5, 2], [1, 8, 0]]);
    if noise.below(4) == 0 {
        let most = *noise.one_of(&[0, 1, 65_535, u64::MAX]);
        appended.free = vec![(79, noise.next().min(most), noise.next().min(65_535))];
    }
    if noise.below(2) == 0 {
        appended.pack = super::tests::deflate;
        appended.more = noise
            .one_of(&["/Filter /FlateDecode", "/Filter [/FlateDecode]"])
            .to_string();
    }
    if noise.below(6) == 0 {
        appended.more.push_str(noise.one_of(PIECES));
    }
    let file = appended.after(good);
    if noise.below(2) == 0 {
        return file;
    }
    changed(noise, &file, good.len())
}

const MINUTES: u64 = 15;

/// Fifteen minutes of files that are nearly right. None panics or takes long,
/// and none is taken that a viewer shows otherwise than the signed one.
///
/// What comes after the signature is judged here without its stamps' keys:
/// more is taken than a server would take, and it still has to look the same.
#[test]
#[ignore = "runs for fifteen minutes; needs pdftotext and pdftoppm"]
fn random_changes_are_refused_or_change_nothing() {
    let start = std::time::Instant::now();
    let desks: Vec<(Desk, Vec<u8>, Vec<u8>, _)> = ["", "7 0 R", "8 0 R", "7 0 R 8 0 R"]
        .iter()
        .map(|fields| {
            let desk = Desk::new(fields);
            let signed = desk.signed();
            let lasting = desk.lasting(&signed);
            let shown = viewed("fuzz", &signed);
            assert!(shown == viewed("fuzz", &lasting) && shown.0.contains("100 EUR"));
            (desk, signed, lasting, shown)
        })
        .collect();
    let mut noise = Noise(0x2545_f491_4f6c_dd1d);
    let (mut tried, mut taken, mut longest) = ([0u32; 4], [0u32; 4], 0);
    while start.elapsed().as_secs() < MINUTES * 60 {
        let (desk, signed, lasting, shown) = &desks[noise.below(desks.len())];
        let good = if noise.below(3) == 0 { signed } else { lasting };
        // The last way gets as much time as the others together.
        let way = noise.below(6).min(3);
        let file = match way {
            0 => changed(&mut noise, good, 0),
            1 => changed(&mut noise, lasting, signed.len()),
            2 => made_up(&mut noise, desk, good),
            _ => streamed(&mut noise, desk, good),
        };
        if file == *good {
            continue;
        }
        let began = std::time::Instant::now();
        let is_taken = if way == 0 {
            desk.verdicts(&file).contains(&"accepted")
        } else {
            super::tests::refusal(&desk.sheet, &file) == "accepted"
        };
        longest = longest.max(began.elapsed().as_millis());
        assert!(longest < 2000, "{longest} ms");
        tried[way] += 1;
        if is_taken {
            taken[way] += 1;
            assert!(
                *shown == viewed("fuzz", &file),
                "see target/forged/fuzz.pdf"
            );
        }
    }
    println!(
        "anywhere, after the signature, whole revisions, compressed ones: {tried:?} tried, {taken:?} taken, longest {longest} ms"
    );
}
