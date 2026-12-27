//! Whole files somebody without a key forged from a good one.
//!
//! Each begins as a report with a line of text, signed and mostly made to last,
//! and is then changed by appending bytes. All of them went through once. What
//! stands behind the signature is cut off: such a file is taken, and nothing of
//! the forgery is in what is kept. What stands before or inside the signed
//! revision is refused. What a viewer shows is asked by the ignored tests.

use std::path::Path;
use std::process::Command;

use super::changes::reasons;
use super::ours::tests::typeset;
use super::shown;
use super::tests::{by_hand, certificate, cover, is_cut_off, paper, reads_on, update, whole};
use super::value::{Dict, Value};
use super::*;
use crate::lasting::{check_carried, make_lasting, renew};
use crate::loaded::check_loaded;
use crate::messages;
use crate::mint::*;
use crate::world::World;

const DRAWING: &str = "BT /F1 14 Tf 10 150 Td (Original amount: 100 EUR) Tj ET";
/// The empty place our own writer puts into the report, under number 7.
const PLACE: &str = "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approver) /Rect [10 100 190 190] /F 4 /P 3 0 R >>";
const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> >>";
/// Room for a signature, in bytes.
const ROOM: usize = 8 * 1024;

/// A report with a line of text.
pub(super) fn sheet() -> Vec<u8> {
    typeset(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, PAGE),
        (4, &stream("", DRAWING)),
        (5, "<< /Title (Report 7) /Producer (ours) >>"),
        (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ])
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
    pub(super) fn new() -> Self {
        Self::on(sheet())
    }

    /// The report with an empty place that is seen.
    pub(super) fn with_a_place() -> Self {
        let place = with_signature_place(&sheet(), 0, [10, 100, 190, 190]);
        Self::on(place.expect("a place"))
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

    /// What is kept of a file somebody loaded.
    pub(super) fn kept(&self, file: &[u8]) -> Result<Vec<u8>, &'static str> {
        let asked = self.world.about_on(&self.sheet, file, NOW, |loaded| {
            check_loaded(loaded, &self.world)
        });
        asked.map(|kept| kept.file)
    }

    /// A signed file is taken, made to last, and made to last once more.
    #[track_caller]
    pub(super) fn lasts(&self, name: &str, signed: &[u8]) -> Vec<u8> {
        let kept = self
            .kept(signed)
            .unwrap_or_else(|key| panic!("{name}: {key}"));
        let lasting = self.lasting(signed);
        assert!(lasting.starts_with(&kept), "{name}");
        assert_eq!(self.verdicts(&lasting), ["accepted"; 2], "{name}");
        let asked = self
            .world
            .about_on(&self.sheet, &lasting, NOW + YEAR, |loaded| {
                renew(loaded, &self.world, &self.world)
            });
        let again = asked.unwrap_or_else(|key| panic!("{name}, again: {key}"));
        assert!(again.starts_with(&lasting), "{name}");
        assert_eq!(self.verdicts(&again), ["accepted"; 2], "{name}, again");
        again
    }

    /// Somebody put something behind the signature of a file with real keys.
    /// All that `tests::is_cut_off` asks, and of the calls a server makes: what
    /// is kept is what was signed, it lasts, and no piece of what makes it last
    /// was taken from the forgery. Stored as it was loaded it does not last.
    #[track_caller]
    pub(super) fn is_cut_off(&self, name: &str, forged: &[u8]) {
        is_cut_off(name, &self.sheet, forged);
        let kept = self
            .kept(forged)
            .unwrap_or_else(|key| panic!("{name}: {key}"));
        assert!(forged.starts_with(&kept), "{name}");
        let behind = &forged[kept.len()..];
        let again = self.lasts(name, forged);
        assert!(again.starts_with(&kept), "{name}");
        let mut file = File::read(&self.sheet, &again).expect("reads");
        let tail = read_tail(&mut file, &again).expect("ours");
        assert!(
            !tail.evidence.is_empty() && tail.stamps.len() == 2,
            "{name}"
        );
        let is_from_there = |piece: &[u8]| {
            let mut places = behind.windows(piece.len());
            // The issuers' own certificates are the same in every file.
            places.any(|found| found == piece) && !self.is_known(piece)
        };
        assert!(
            !tail.evidence.iter().any(|piece| is_from_there(piece.bytes)),
            "{name}"
        );
        assert_eq!(self.verdicts(forged)[0], "accepted", "{name}");
        assert_ne!(self.verdicts(forged)[1], "accepted", "{name}, as stored");
    }

    fn is_known(&self, piece: &[u8]) -> bool {
        let world = &self.world;
        [
            &world.root,
            &world.middle,
            &world.signer,
            &world.stamp_root,
            &world.stamper,
        ]
        .iter()
        .any(|holder| holder.der == piece)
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

    /// The two checks on what was added, each asked alone.
    pub(super) fn alone(&self, file: &[u8]) -> [&'static str; 2] {
        let read = File::read(&self.sheet, file);
        let key = |asked: Result<(), crate::check::Refusal>| {
            asked.map_or_else(|refusal| refusal.key(), |()| "accepted")
        };
        match read {
            Err(refusal) => [refusal.key(); 2],
            Ok(file) => [
                key(reasons(&file).map(|_| ())),
                key(shown::unchanged(&file)),
            ],
        }
    }

    /// The catalog of the last revision with one more change.
    pub(super) fn catalog(&self, file: &[u8], change: impl FnOnce(&mut Dict)) -> String {
        let mut catalog = whole_or_signed(&self.sheet, file);
        change(&mut catalog);
        let mut out = Vec::new();
        Value::Dict(catalog).write(&mut out);
        String::from_utf8(out).expect("text")
    }

    /// Put a stamp into the place that waits for one.
    pub(super) fn stamp(&self, pdf: Vec<u8>, stamper: &Holder) -> Vec<u8> {
        self.world.clock.set(NOW + 60);
        seal(pdf, |message| {
            let digest = crate::algorithm::Hash::Sha256.of(message);
            self.world
                .token_by(stamper, &digest, &[1; 16], &Style::default())
        })
    }
}

/// The catalog of a good file, with what makes it last or without.
fn whole_or_signed(sheet: &[u8], file: &[u8]) -> Dict {
    let read = File::read(sheet, file).expect("reads");
    let is_signed = read.bytes.len() == file.len();
    let read = if is_signed { read } else { whole(sheet, file) };
    read.last().catalog().expect("a catalog")
}

pub(super) fn dict(text: &str) -> Dict {
    let read = super::value::Reader::new(text.as_bytes(), 0).value();
    read.expect("reads")
        .as_dict()
        .expect("a dictionary")
        .clone()
}

pub(super) fn form(catalog: &mut Dict) -> Dict {
    let form = super::value::get(catalog, "AcroForm");
    form.map_or_else(Dict::new, |form| form.as_dict().expect("in place").clone())
}

/// The dictionary of a signature or a stamp with an empty place.
pub(super) fn waiting(kind: &str) -> String {
    format!(
        "<< {kind} /Filter /Adobe.PPKLite /ByteRange [0 1111111111 2222222222 3333333333] /Contents <{}> >>",
        "00".repeat(ROOM)
    )
}

pub(super) const STAMP: &str = "/Type /DocTimeStamp /SubFilter /ETSI.RFC3161";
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

const IN_THE_SIGNED: &str = "a gap in the signed revision";

/// A name, the file, and the good file it was made from.
type Forged = (&'static str, Desk, Vec<u8>, Vec<u8>);

/// The revision with the signature and all it needs, before the byte range is
/// written.
fn signing(information: &str) -> Vec<(u32, String)> {
    vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >> >>".into(),
        ),
        (3, PAGE.replace("/Contents", "/Annots [21 0 R] /Contents")),
        (5, information.into()),
        (
            21,
            "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R >>".into(),
        ),
        (22, waiting(APPROVAL)),
    ]
}

fn signing_on(sheet: &[u8], information: &str) -> Vec<u8> {
    let objects = signing(information);
    let objects: Vec<(u32, &str)> = objects
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    update(sheet, &objects, "")
}

fn repaired() -> Vec<Forged> {
    let mut found: Vec<Forged> = Vec::new();
    let mut add = |name, forge: &dyn Fn(&Desk, &[u8]) -> Vec<u8>| {
        let desk = Desk::new();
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
    add(IN_THE_SIGNED, &|desk, _| {
        let pdf = with_a_gap(signing_on(&desk.sheet, &information(&hidden())), 16 * 1024);
        seal(pdf, |message| desk.world.sign(message, &Style::default()))
    });
    found
}

/// The empty place in the report filled by a stamp that draws.
fn stamped(own: bool) -> Forged {
    let desk = Desk::with_a_place();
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
    all.extend([stamped(true), stamped(false)]);
    all
}

/// What a viewer shows for what is kept of a forged file, and for what is made
/// of it, is what it shows for the good one.
pub(super) fn is_shown_as_signed(name: &str, desk: &Desk, forged: &[u8], good: &[u8]) {
    // The tests run beside each other, so each file has a name of its own.
    let seen = |what: &str, pdf: &[u8]| viewed(&format!("{name} {what}"), pdf);
    let honest = seen("good", good);
    let kept = desk.kept(forged).expect(name);
    assert!(honest == seen("kept", &kept), "{name}");
    let lasting = desk.lasts(name, forged);
    assert!(honest == seen("lasting", &lasting), "{name}, lasting");
    let loaded = seen("loaded", forged);
    println!(
        "{name}: pdftotext reads {:?} in what was loaded, {:?} in what is kept; the picture is {}",
        loaded.0,
        honest.0,
        if loaded.1 == honest.1 {
            "the same"
        } else {
            "another"
        }
    );
}

#[test]
#[ignore = "needs pdftotext and pdftoppm; prints what a viewer shows for each file"]
fn what_a_viewer_shows_for_the_forged_files() {
    for (name, desk, forged, good) in all() {
        if name != IN_THE_SIGNED {
            is_shown_as_signed(name, &desk, &forged, &good);
        }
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
fn a_file_that_a_viewer_would_rebuild_is_refused_or_cut_off() {
    for (name, desk, forged, good) in repaired() {
        if name == IN_THE_SIGNED {
            is_refused(name, &desk, &forged);
        } else {
            desk.is_cut_off(name, &forged);
            assert_eq!(desk.verdicts(&good), ["accepted"; 2], "{name}");
        }
    }
}

/// The end of every update is written one way. Nothing here hides a word, so
/// this rule stands alone.
#[test]
fn an_update_ends_exactly() {
    let desk = Desk::new();
    let signed = desk.signed();
    let later = update(&signed, &[], "");
    let end = last(&later, b"startxref");
    let number = String::from_utf8(later[end + 10..later.len() - 7].to_vec()).expect("digits");
    // A revision of its own, and the one with the signature.
    let ending = |before: &str, text: &str| {
        let whole = [
            &later[..end],
            before.as_bytes(),
            text.replace('N', &number).as_bytes(),
        ]
        .concat();
        let alone = reads_on(&desk.sheet, &signed, &whole);
        let mut pdf = signing_on(&desk.sheet, &information(""));
        let end = last(&pdf, b"startxref");
        let number = String::from_utf8(pdf[end + 10..pdf.len() - 7].to_vec()).expect("digits");
        pdf.truncate(end);
        pdf.extend(before.bytes());
        pdf.extend(text.replace('N', &number).bytes());
        let signs = super::tests::refusal(&desk.sheet, &cover(pdf));
        assert_eq!(
            alone == "accepted",
            signs == "accepted",
            "{before:?} {text:?}"
        );
        signs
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
    let desk = Desk::new();
    let signed = desk.signed();
    let note = information("");
    let good = update(&signed, &[(5, &note)], "");
    assert_eq!(reads_on(&desk.sheet, &signed, &good), "accepted");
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
            reads_on(&desk.sheet, &signed, &whole),
            "accepted",
            "{from:?} as {to:?}"
        );
        is_cut_off(from, &desk.sheet, &whole);
    }
}

/// Every place where bytes are free in a revision, with the usual end.
/// An object or a trailer may stand in none of them. A word that makes
/// neither may: an address ends in "/stream.crl".
#[test]
fn nothing_a_viewer_would_find_is_hidden_in_a_revision() {
    let desk = Desk::new();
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
            let got = reads_on(&desk.sheet, &signed, &file);
            assert_eq!(got, "accepted", "{word:?} in {place}");
            is_cut_off(word, &desk.sheet, &file);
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
                reads_on(&desk.sheet, &signed, &file),
                messages::UNREADABLE,
                "{word:?} in {place}"
            );
            is_cut_off(word, &desk.sheet, &file);
        }
    }
}

/// People write reasons and titles. They may, in what they sign.
#[test]
fn a_signer_may_write_about_a_stream() {
    let desk = Desk::new();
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

#[test]
fn a_later_trailer_is_cut_off() {
    let desk = Desk::new();
    let signed = desk.signed();
    for more in [
        "/ID [(a) (b)]",
        "/ID [(b) (a)]",
        "/Other 4 0 R",
        "/XRefStm 9",
    ] {
        let later = update(&signed, &[], more);
        is_cut_off(more, &desk.sheet, &later);
        let read = reads_on(&desk.sheet, &signed, &later);
        assert_eq!(read != "accepted", more.contains("XRefStm"), "{more}");
    }
}

/// A viewer that is told of more numbers than it has room for, or of fewer than
/// there are, gives up the cross-reference and rebuilds the file.
#[test]
fn the_size_is_one_more_than_the_highest_number() {
    let desk = Desk::new();
    let signed = desk.signed();
    let note = information("");
    let as_table = |number| update(&signed, &[(number, &note)], "");
    let catalog = desk.catalog(&signed, |_| {}).into_bytes();
    let as_stream = super::hidden::Appended::new(vec![(1, catalog)]).after(&signed);
    let with = |good: &[u8], size: usize| {
        let word = format!("/Size {}", super::tests::last_size(good));
        let at = last(good, word.as_bytes());
        let mut pdf = good.to_vec();
        pdf.splice(at..at + word.len(), format!("/Size {size}").bytes());
        reads_on(&desk.sheet, &signed, &pdf)
    };
    for good in [as_table(5), as_stream] {
        let size = super::tests::last_size(&good);
        assert_eq!(with(&good, size), "accepted");
        for size in [
            0,
            size - 1,
            size + 1,
            2_147_483_647,
            2_147_483_648,
            9_999_999_999,
        ] {
            assert_eq!(with(&good, size), messages::UNREADABLE, "{size}");
        }
    }
    // The right size for a number no viewer has room for.
    for number in [2_000_000, 2_147_483_646, u32::MAX - 1] {
        let far = as_table(number);
        assert_eq!(
            reads_on(&desk.sheet, &signed, &far),
            messages::TOO_LARGE,
            "{number}"
        );
    }
    // A free row does not stand past the end either.
    let good = as_table(5);
    let row = "xref\n5 1\n";
    let at = last(&good, row.as_bytes());
    for (number, expected) in [(0, "accepted"), (90, messages::UNREADABLE)] {
        let free = format!("xref\n{number} 1\n0000000000 65535 f\r\n5 1\n");
        let mut pdf = good.clone();
        pdf.splice(at..at + row.len(), free.bytes());
        assert_eq!(reads_on(&desk.sheet, &signed, &pdf), expected, "{number}");
    }
}

/// Whoever buys a stamp, or makes one, does not draw with it.
#[test]
fn a_stamp_draws_nothing_in_a_place_that_was_empty() {
    for own in [true, false] {
        let (name, desk, forged, good) = stamped(own);
        desk.is_cut_off(name, &forged);
        assert_eq!(desk.verdicts(&good), ["accepted"; 2], "{name}");
    }
}

/// A place that came with the signature and stayed empty waits for somebody
/// else, whether it is seen or not. No file with one is taken, and in the
/// place of ours nothing is filled behind the signature.
#[test]
fn a_place_is_not_filled_after_the_signature() {
    let hidden = PLACE.replace("/F 4", "/F 6");
    let flat = PLACE.replace("[10 100 190 190]", "[0 0 0 0]");
    let parent = "<< /FT /Sig /T (Approver) /Kids [9 0 R] >>";
    let hidden_kid = hidden.replace("/FT /Sig /T (Approver)", "/Parent 7 0 R");
    let filled = |place: &str| place.replacen(" >>", " /V 40 0 R >>", 1);
    let seen = |place: &str| place.replace("/F 6", "/F 4");
    // The place, what is under it and what changes.
    for (place, kid, changes) in [
        (&*hidden, None, vec![(7, filled(&hidden))]),
        (&flat, None, vec![(7, filled(&flat))]),
        (&hidden, None, vec![(7, filled(&seen(&hidden)))]),
        (parent, Some(&hidden_kid), vec![(7, filled(parent))]),
        (
            parent,
            Some(&hidden_kid),
            vec![(7, filled(parent)), (9, seen(&hidden_kid))],
        ),
    ] {
        for kind in [STAMP, APPROVAL] {
            let desk = Desk::new();
            let note = if kid.is_some() { 9 } else { 7 };
            let page = PAGE.replace("/Contents", &format!("/Annots [{note} 0 R] /Contents"));
            let mut objects = vec![
                (
                    1,
                    "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [7 0 R] >> >>",
                ),
                (3, &page),
                (7, place),
            ];
            objects.extend(kid.map(|kid| (9, kid.as_str())));
            let before = update(&desk.sheet, &objects, "");
            let signed = super::tests::sign(&desk.sheet, &before, Kind::Approval);
            let sig = waiting(kind);
            let mut changes: Vec<(u32, &str)> = changes
                .iter()
                .map(|(number, body)| (*number, body.as_str()))
                .collect();
            changes.push((40, &sig));
            let later = cover(update(&signed, &changes, ""));
            for pdf in [&signed, &later] {
                let read = File::read(&desk.sheet, pdf).expect("reads");
                assert!(read.bytes == signed, "{changes:?}");
                let given = reasons(&read).expect_err("an empty place").key();
                assert_eq!(given, messages::SOMETHING_ADDED, "{kind} {changes:?}");
            }
        }
    }
    let desk = Desk::with_a_place();
    let signed = desk.signed();
    for kind in [STAMP, APPROVAL] {
        for flags in ["/F 4", "/F 6", "/F 132"] {
            let place = filled(PLACE).replace("/F 4", flags);
            let objects = [(7, place.as_str()), (40, &waiting(kind))];
            let pdf = cover(update(&signed, &objects, ""));
            is_cut_off(flags, &desk.sheet, &pdf);
        }
    }
}

/// A new field is a widget. Another kind of note is drawn by its own rules,
/// also when its rectangle is a point.
#[test]
fn a_field_is_no_other_kind_of_note() {
    let desk = Desk::new();
    let with = |kind: &str| {
        let pdf = super::tests::sign(&desk.sheet, &desk.sheet, Kind::Approval);
        let word = b"/Subtype /Widget";
        let at = last(&pdf, word);
        let mut pdf = pdf;
        pdf[at..at + word.len()].copy_from_slice(format!("/Subtype {kind}").as_bytes());
        desk.alone(&pdf)
    };
    assert_eq!(with("/Widget"), ["accepted"; 2]);
    let refused = [messages::SOMETHING_ADDED, messages::CONTENT_CHANGED];
    assert_eq!(with("/Link  "), refused);
    assert_eq!(with("/Stamp "), refused);
}

/// A place is hidden when every viewer says so. A flag written as a fraction
/// or past a viewer's room is none there.
#[test]
fn a_hidden_place_is_hidden_for_everybody() {
    let desk = Desk::new();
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

/// PDFBox writes how fields are drawn into any form it opens. No field of ours
/// listens to it, and nothing else about a form changes.
#[test]
fn the_form_gains_its_fields_and_little_else() {
    let original = paper();
    let with = |entry: &str| {
        let form = format!("<< /Fields [21 0 R] {entry} >>");
        let pdf = by_hand(&original, &[(20, &form), (23, "")]);
        let file = File::read(&original, &pdf).expect("reads");
        [
            reasons(&file).map_or_else(|refusal| refusal.key(), |_| "accepted"),
            shown::unchanged(&file).map_or_else(|refusal| refusal.key(), |()| "accepted"),
        ]
    };
    for entry in [
        "/DR << /Font << /Helv 6 0 R >> >>",
        "/DA (/Helv 0 Tf 0 g )",
        "/SigFlags 1",
        "/NeedAppearances false",
    ] {
        assert_eq!(with(entry), ["accepted"; 2], "{entry}");
    }
    for entry in ["/NeedAppearances true", "/Q 2", "/CO []", "/XFA (x)"] {
        assert_eq!(with(entry), [messages::CONTENT_CHANGED; 2], "{entry}");
    }
    // Behind the signature none of it is looked at.
    for desk in [Desk::new(), Desk::with_a_place()] {
        let signed = desk.signed();
        for entry in ["/NeedAppearances true", "/DA (/Helv 0 Tf 0 g )", "/XFA (x)"] {
            let catalog = desk.catalog(&signed, |catalog| {
                let mut form = form(catalog);
                for (name, value) in &dict(&format!("<< {entry} >>")) {
                    form.insert(name.clone(), value.clone());
                }
                catalog.insert(b"AcroForm".to_vec(), Value::Dict(form));
            });
            is_cut_off(entry, &desk.sheet, &update(&signed, &[(1, &catalog)], ""));
        }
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

/// The objects of the signed revision, with the signature still to come.
fn signed_objects(desk: &Desk, signed: &[u8]) -> Vec<(u32, String)> {
    let file = File::read(&desk.sheet, signed).expect("reads");
    let objects = file.revisions[0].objects.iter();
    objects
        .map(|(number, object)| {
            let dict = object.value.as_dict().expect("a dictionary");
            let is_signature = super::value::get(dict, "ByteRange").is_some();
            let body = if is_signature {
                waiting(APPROVAL)
            } else {
                super::honest::written(dict)
            };
            (*number, body)
        })
        .collect()
}

/// These objects and those that were there, but for the ones they replace.
fn among(objects: Vec<(u32, String)>, others: &[(u32, String)]) -> Vec<(u32, String)> {
    let mut all = objects;
    for (number, body) in others {
        if all.iter().all(|(known, _)| known != number) {
            all.push((*number, body.clone()));
        }
    }
    all
}

/// The signed revision with whole objects among its own, each under some
/// number and for some reason.
fn made_up(noise: &mut Noise, desk: &Desk, signed: &[u8]) -> Vec<u8> {
    let numbers = [3, 4, 5, 6, 7, 8, 9, 10, 40, 41, 42];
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
        let catalog = desk.catalog(signed, |catalog| {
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
    let objects = among(objects, &signed_objects(desk, signed));
    let objects: Vec<(u32, &str)> = objects
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    cover(update(&desk.sheet, &objects, ""))
}

/// The signed revision with a compressed cross-reference, its rows and the
/// streams it leads to: mostly written well, and then sometimes damaged.
fn streamed(noise: &mut Noise, desk: &Desk, signed: &[u8]) -> Vec<u8> {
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
    let mut objects: Vec<(u32, String)> = Vec::new();
    for number in [80, 81] {
        let entries = format!("{} {}", noise.one_of(&types), noise.one_of(&entries));
        // Half of them are what a store may hold.
        let known = if noise.below(2) == 0 { 2 } else { bodies.len() };
        let body = &bodies[noise.below(known)];
        objects.push((number, stream(&entries, body)));
    }
    let stores = [
        "<< /Certs [80 0 R 81 0 R] >>",
        "<< /Certs [80 0 R 81 0 R] >>",
        "<< /Certs [80 0 R] /OCSPs [81 0 R] >>",
        "<< /Certs [80 0 R] /VRI << /A 81 0 R >> >>",
        "<< /VRI << /A << /Cert [80 0 R 81 0 R] >> >> >>",
    ];
    let store = Value::Dict(dict(noise.one_of(&stores)));
    let catalog = desk.catalog(signed, |catalog| {
        // The drawing of the signature is the other place for a stream.
        if noise.below(2) == 0 {
            catalog.insert(b"DSS".to_vec(), store);
        }
    });
    objects.push((1, catalog));
    let mut objects = among(objects, &signed_objects(desk, signed));
    let field = objects.iter_mut().find(|(_, body)| body.contains("/FT"));
    if let Some((_, field)) = field.filter(|_| noise.below(2) == 0) {
        *field = field.replacen("/F ", "/AP << /N 80 0 R /D 81 0 R >> /F ", 1);
    }
    let objects = objects
        .into_iter()
        .map(|(number, body)| (number, body.into_bytes()));
    let mut appended = super::hidden::Appended::new(objects.collect());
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
    let file = cover(appended.after(&desk.sheet));
    if noise.below(2) == 0 {
        return file;
    }
    changed(noise, &file, desk.sheet.len())
}

/// A page typst wrote, with an empty place.
fn printed() -> Desk {
    let page = super::ours::tests::typst("Original amount: 100 EUR");
    Desk::on(with_signature_place(&page, 0, [70, 100, 190, 190]).expect("a place"))
}

const MINUTES: u64 = 15;

/// Fifteen minutes of files that are nearly right. None panics or takes long,
/// and none is taken of which a viewer shows otherwise than the signed one what
/// is kept.
///
/// What comes with the signature is judged here without its key: more is taken
/// than a server would take, and it still has to look the same.
#[test]
#[ignore = "runs for fifteen minutes; needs pdftotext and pdftoppm"]
fn random_changes_are_refused_or_change_nothing() {
    let start = std::time::Instant::now();
    let desks: Vec<(Desk, Vec<u8>, Vec<u8>, _)> = [Desk::new(), Desk::with_a_place(), printed()]
        .into_iter()
        .map(|desk| {
            let signed = desk.signed();
            let lasting = desk.lasting(&signed);
            let shown = viewed("fuzz", &signed);
            assert!(shown == viewed("fuzz", &lasting) && shown.0.contains("100 EUR"));
            (desk, signed, lasting, shown)
        })
        .collect();
    let mut noise = Noise(0x2545_f491_4f6c_dd1d);
    let (mut tried, mut taken, mut longest) = ([0u32; 5], [0u32; 5], 0);
    while start.elapsed().as_secs() < MINUTES * 60 {
        let which = noise.below(desks.len());
        let (desk, signed, lasting, shown) = &desks[which];
        // The last way gets as much time as the others together.
        // Whole revisions are written for the numbers of the first two.
        let ways = if which == 2 { 3 } else { 8 };
        let way = noise.below(ways).min(4);
        let file = match way {
            0 => changed(&mut noise, signed, 0),
            1 => changed(&mut noise, lasting, signed.len()),
            2 => changed(&mut noise, signed, desk.sheet.len()),
            3 => made_up(&mut noise, desk, signed),
            _ => streamed(&mut noise, desk, signed),
        };
        if file == *signed || file == *lasting {
            continue;
        }
        if way == 1 {
            assert_ne!(desk.verdicts(&file)[1], "accepted", "as stored");
        }
        let judged = || {
            let began = std::time::Instant::now();
            let kept = match way {
                0 | 1 => desk.kept(&file).ok(),
                _ => File::read(&desk.sheet, &file)
                    .and_then(|file| judge(&file).map(|_| file.bytes.to_vec()))
                    .ok(),
            };
            (kept, began.elapsed().as_millis())
        };
        let (kept, mut took) = judged();
        // A busy machine may have stopped us. The file is slow when it is slow
        // each time.
        for _ in 0..4 {
            if took >= 5 {
                took = took.min(judged().1);
            }
        }
        longest = longest.max(took);
        assert!(longest < 2000, "{longest} ms");
        tried[way] += 1;
        if way == 1 {
            assert!(kept.as_ref() == Some(signed), "what follows is cut off");
        }
        if let Some(kept) = kept {
            taken[way] += 1;
            assert!(
                kept == *signed || *shown == viewed("fuzz", &kept),
                "see target/forged/fuzz.pdf"
            );
        }
    }
    println!(
        "anywhere, after the signature, in the signed revision, whole objects in it, compressed ones: {tried:?} tried, {taken:?} taken, longest {longest} ms"
    );
}
