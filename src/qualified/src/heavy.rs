//! The most one upload may cost, measured.
//!
//! Each file is as heavy as the limits allow, or a little heavier. It is
//! written first and then judged in a process of its own, so that the memory
//! of building it is not counted. Run it in a release build:
//! `just test-release xlarge-qualified "the_heaviest -- --ignored --nocapture"`

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use crate::der;
use crate::evidence::Answers;
use crate::lasting::check_carried;
use crate::loaded::{Loaded, Trust, check_loaded};
use crate::mint::*;
use crate::pdf::{Evidence, File, Kind, append_evidence, append_field, typeset};
use crate::world::{World, paper};

const MIB: usize = 1024 * 1024;
const LATER: i64 = NOW + 100;

struct Silent;

impl Answers for Silent {
    fn ocsp(&self, _: &str, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn crl(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
}

/// A list of the stamps' authority of about this many bytes.
fn long_list(world: &World, bytes: usize, name: u64) -> Vec<u8> {
    let revoked: Vec<Entry> = (0..bytes as u64 / 23)
        .map(|step| (name * 1_000_000 + step, NOW - DAY, Vec::new()))
        .collect();
    crl_of(&world.stamp_root, &revoked, NOW - 60, NOW + DAY, &[])
}

fn kept(world: &World, more: Vec<(Evidence, Vec<u8>)>) -> Vec<u8> {
    let signed = world.load(|message| world.sign(message, &Style::default()));
    let mut evidence: Vec<(Evidence, Vec<u8>)> = [&world.middle, &world.stamper]
        .iter()
        .map(|holder| (Evidence::Certificate, holder.der.clone()))
        .collect();
    for issuer in [&world.root, &world.middle, &world.stamp_root] {
        let list = crl_of(issuer, &[], NOW - 60, NOW + DAY, &[]);
        evidence.push((Evidence::Crl, list));
    }
    evidence.extend(more);
    let paper = paper();
    let file = File::read(&paper, &signed).expect("reads");
    append_evidence(&file, &evidence).expect("evidence")
}

fn stamped(
    world: &World,
    mut pdf: Vec<u8>,
    times: i64,
    by: impl Fn(i64) -> Option<Holder>,
) -> Vec<u8> {
    let paper = paper();
    for time in 0..times {
        world.clock.set(NOW + time);
        // Past the last revision that may follow a signature nothing is read,
        // so what stands there may as well be empty.
        let Ok(file) = File::read(&paper, &pdf) else {
            pdf = revision(pdf, 0, b"");
            continue;
        };
        let prepared = append_field(&file, &[], Kind::Stamp, 4096).expect("a field");
        let digest = prepared.digest(crate::algorithm::Hash::Sha256);
        let other = by(time);
        let stamper = other.as_ref().unwrap_or(&world.stamper);
        let token = world.token_by(stamper, &digest, &[1; 16], &Style::default());
        pdf = prepared.embed(&token).expect("fits");
    }
    pdf
}

/// One more revision with one object, or with none.
fn revision(pdf: Vec<u8>, number: u32, body: &[u8]) -> Vec<u8> {
    let object = [(number, body)];
    objects(pdf, &object[usize::from(body.is_empty())..])
}

fn objects(mut pdf: Vec<u8>, bodies: &[(u32, &[u8])]) -> Vec<u8> {
    let tail = String::from_utf8_lossy(&pdf[pdf.len() - 300..]).into_owned();
    let before = tail
        .split_whitespace()
        .rev()
        .nth(1)
        .expect("the last cross-reference");
    let highest = bodies.iter().map(|(number, _)| *number as usize + 1).max();
    let size = crate::pdf::last_size(tail.as_bytes()).max(highest.unwrap_or(0));
    if !pdf.ends_with(b"\n") {
        pdf.push(b'\n');
    }
    let mut table = String::new();
    for (number, body) in bodies {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", pdf.len()));
        pdf.extend(format!("{number} 0 obj\n").into_bytes());
        pdf.extend(*body);
        pdf.extend(b"\nendobj\n");
    }
    let end = pdf.len();
    pdf.extend(
        format!("xref\n{table}trailer\n<< /Size {size} /Root 1 0 R /Prev {before} >>\nstartxref\n{end}\n%%EOF\n")
            .into_bytes(),
    );
    pdf
}

/// A form with something large in it, and revisions that all have it.
fn in_every_revision(large: &[u8], times: usize) -> Vec<u8> {
    let form = [
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /DR << ".to_vec(),
        large.to_vec(),
        b" >> >> >>".to_vec(),
    ]
    .concat();
    (1..times).fold(revision(paper(), 1, &form), |pdf, _| revision(pdf, 0, b""))
}

/// The same where every revision is read: the large thing came with the
/// signature, beside the reason for it, and evidence follows.
fn after_a_signature(world: &World, large: &[u8], times: usize) -> Vec<u8> {
    let mut place = [
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [9 0 R] /DR << ".to_vec(),
        large.to_vec(),
        b" >> >> >>".to_vec(),
    ]
    .concat();
    place.shrink_to_fit();
    let paper = paper();
    let page =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [9 0 R] >>";
    let field = b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (S) /V 8 0 R /Rect [0 0 0 0] /F 132 /P 3 0 R >>";
    let room = 8 * 1024;
    let waiting = format!(
        "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /ByteRange [0 1111111111 2222222222 3333333333] /Contents <{}> >>",
        "00".repeat(room)
    );
    let mut pdf = objects(
        paper,
        &[(1, &place), (3, page), (8, waiting.as_bytes()), (9, field)],
    );
    let word = b"/Contents <00";
    let start = pdf
        .windows(word.len())
        .rposition(|found| found == word)
        .expect("a place")
        + word.len()
        - 3;
    let end = start + 2 * room + 2;
    let range = format!("{start:010} {end:010} {:010}", pdf.len() - end);
    let word = b"1111111111 2222222222 3333333333";
    let at = pdf
        .windows(word.len())
        .rposition(|found| found == word)
        .expect("a range");
    pdf[at..at + range.len()].copy_from_slice(range.as_bytes());
    let covered = [&pdf[..start], &pdf[end..]].concat();
    let digits = hex::encode(world.sign(&covered, &Style::default()));
    pdf[start + 1..start + 1 + digits.len()].copy_from_slice(digits.as_bytes());
    (0..times).fold(pdf, |pdf, _| revision(pdf, 0, b""))
}

/// Answers about every certificate, each with eight of them beside it that
/// could all be the responder's. The keys are as long as an authority's.
fn with_answers(world: &World, count: i64) -> Vec<u8> {
    let long = |common: &str, serial, extensions, issuer: Option<&Holder>| {
        let draft = Draft {
            key: Some(Key::long()),
            ..Draft::new(common, serial, extensions)
        };
        draft.mint(Scheme::P256, issuer)
    };
    let serials: Vec<u64> = (100..130).chain([6]).collect();
    let responders: Vec<u8> = (0..8)
        .flat_map(|step| {
            let extensions = vec![usage(SIGNS), purpose(false, &[ANSWERING])];
            long("R", 50 + step, extensions, Some(&world.stamp_root)).der
        })
        .collect();
    let responder = long(
        "R",
        50,
        vec![usage(SIGNS), purpose(false, &[ANSWERING])],
        Some(&world.stamp_root),
    );
    let answers = (0..count)
        .map(|step| {
            let said = Said::good(NOW - 60 - step);
            (
                Evidence::Ocsp,
                ocsp_beside(&said, &serials, &world.stamp_root, &responder, &responders),
            )
        })
        .collect();
    kept(world, answers)
}

fn with_an_object(body: &[u8]) -> Vec<u8> {
    revision(paper(), 9, body)
}

/// A report of many pages, and what comes after it.
fn long_report(pages: u32) -> Vec<u8> {
    let kids: String = (0..pages)
        .map(|page| format!("{} 0 R ", 6 + page))
        .collect();
    let tree = format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, tree),
        (
            3,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ),
    ];
    bodies.extend((0..pages).map(|page| {
        let body = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>";
        (6 + page, body.to_string())
    }));
    let bodies: Vec<(u32, &str)> = bodies
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    typeset(&bodies)
}

/// A long report signed, and then saved so many times: with nothing, or with
/// another stamp, which is a new note on its first page.
fn long_and_saved(world: &World, paper: &[u8], times: i64, stamps: bool) -> Vec<u8> {
    let mut pdf = world.load_on(paper, |message| world.sign(message, &Style::default()));
    for time in 0..times {
        if stamps {
            world.clock.set(NOW + time);
            let file = File::read(paper, &pdf).expect("reads");
            let prepared = append_field(&file, &[], Kind::Stamp, 4096).expect("a field");
            let digest = prepared.digest(crate::algorithm::Hash::Sha256);
            let token = world.token_by(&world.stamper, &digest, &[1; 16], &Style::default());
            pdf = prepared.embed(&token).expect("fits");
        } else {
            let file = File::read(paper, &pdf).expect("reads");
            pdf = append_evidence(&file, &[(Evidence::Certificate, world.middle.der.clone())])
                .expect("evidence");
        }
    }
    pdf
}

/// Words a viewer looks for when it rebuilds a file, as many as fit.
fn full_of(text: &str) -> Vec<u8> {
    let bytes = text.repeat(90 * MIB / text.len());
    with_an_object(&[b"(".to_vec(), bytes.into_bytes(), b")".to_vec()].concat())
}

/// A stamp over so many bytes that are written in pieces of a few, one inside
/// the other. Its signature holds.
fn in_pieces(world: &World, bytes: usize, piece: usize, deep: usize) -> Vec<u8> {
    let content = vec![b'x'; bytes];
    let token = cms(
        &world.stamper,
        &[],
        &content,
        true,
        &Style::default(),
        |_| None,
    );
    let held = der::tlv(der::OCTETS, &content);
    let at = token
        .windows(16)
        .position(|found| found == &held[..16])
        .expect("the content");
    // The four values around the content are open as well.
    let mut open = Vec::with_capacity(bytes * 3);
    let mut from = 0;
    for tag in [der::SEQUENCE, 0xa0, der::SEQUENCE, der::SEQUENCE, 0xa0] {
        let head = |at: usize| token[at] == tag && matches!(token[at + 1], 0x83 | 0x84);
        let next = (from..at).find(|at| head(*at)).expect("a long value");
        open.extend(&token[from..next]);
        open.extend([tag, 0x80]);
        from = next + 2 + usize::from(token[next + 1] & 0x7f);
    }
    open.extend(&token[from..at]);
    open.extend([der::OCTETS | 0x20, 0x80].repeat(deep));
    for piece in content.chunks(piece) {
        open.extend([der::OCTETS, piece.len() as u8]);
        open.extend(piece);
    }
    open.extend([0, 0].repeat(deep + 2));
    // What follows the content, and the ends of what was opened before it.
    open.extend(&token[at + held.len()..]);
    open.extend([0; 6]);
    assert!(crate::stamp::is_token(&open));
    open
}

/// Such a stamp beside the notes on a signature. The store has a note on ever
/// so many signatures beside it.
fn beside_the_notes(world: &World, bytes: usize, piece: usize, deep: usize) -> Vec<u8> {
    let open = in_pieces(world, bytes, piece, deep);
    let paper = paper();
    let signed = world.load(|message| world.sign(message, &Style::default()));
    let file = File::read(&paper, &signed).expect("reads");
    let view = file.last();
    let number = view.size() as u32;
    let notes = "/A << >> "
        .repeat(190_000)
        .split_inclusive("A ")
        .enumerate()
        .fold(String::new(), |notes, (step, note)| {
            notes + &note.replace("/A", &format!("/A{step}"))
        });
    let store = format!("/DSS << /VRI << {notes} /S << /TS {number} 0 R >> >> >>");
    let mut catalog = Vec::new();
    crate::pdf::write_dict(&view.catalog().expect("a catalog"), &mut catalog);
    let catalog = [&catalog[..catalog.len() - 2], store.as_bytes(), b" >>"].concat();
    let head = format!("<< /Length {} >>\nstream\n", open.len());
    let stream = [head.as_bytes(), &open, b"\nendstream"].concat();
    let root = view.root().expect("a root");
    objects(signed, &[(root, &catalog), (number, &stream)])
}

/// As many such stamps over the file as fit, each as long as one may be.
fn long_stamps(world: &World) -> Vec<u8> {
    let token = in_pieces(world, 4 * MIB - 1024, 2, 1);
    let paper = paper();
    let signed = world.load(|message| world.sign(message, &Style::default()));
    (0..5).fold(signed, |pdf, _| {
        let file = File::read(&paper, &pdf).expect("reads");
        let prepared = append_field(&file, &[], Kind::Stamp, token.len()).expect("a field");
        prepared.embed(&token).expect("fits")
    })
}

const STILL_READ: &str = "the same as large as it is still read";

fn files(world: &World) -> Vec<(&'static str, Vec<u8>)> {
    // Three lists of 23 MiB, five hundred of 38 KiB and 61 stamps over them.
    let mut lists: Vec<(Evidence, Vec<u8>)> = (1..=3)
        .map(|name| (Evidence::Crl, long_list(world, 23 * MIB, name)))
        .collect();
    lists.extend((4..504).map(|name| (Evidence::Crl, long_list(world, 38 * 1024, name))));
    let many_lists = stamped(world, kept(world, lists.clone()), 61, |_| None);

    // A different stamping certificate each time, and a full store of short
    // lists and answers.
    let own = |time: i64| {
        Some(stamper(
            &world.stamp_root,
            100 + time as u64,
            NOW + 5 * YEAR,
        ))
    };
    let small: Vec<(Evidence, Vec<u8>)> = (0..500)
        .map(|step| {
            let said = Said::good(NOW - 60 - step);
            (
                Evidence::Ocsp,
                ocsp(&said, 6, &world.stamp_root, &world.stamp_root),
            )
        })
        .collect();
    let many_people = stamped(world, kept(world, small.clone()), 61, own);
    // The same as far as a file may go on after its signature.
    let few_stamps = stamped(world, kept(world, lists), 18, |_| None);
    let few_people = stamped(world, kept(world, small), 18, own);

    // A form as large as it may be, which every later revision looks at again.
    let form = [
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /DR << /X [".to_vec(),
        b"0 ".repeat(249_000),
        b"] >> >> >>".to_vec(),
    ]
    .concat();
    let mut large_form = revision(paper(), 1, &form);
    for _ in 0..62 {
        large_form = revision(large_form, 0, b"");
    }

    // Eleven strings as long as one may be, and a list of numbers, in the form
    // of the first revision.
    let strings = [
        b"/X [".to_vec(),
        [b"(".to_vec(), vec![b'x'; 8 * MIB - 1], b")".to_vec()]
            .concat()
            .repeat(11),
        b"]".to_vec(),
    ]
    .concat();
    let references = [b"/X [".to_vec(), b"1 ".repeat(249_000), b"]".to_vec()].concat();

    let values = [b"[".to_vec(), b"0 ".repeat(45 * MIB), b"]".to_vec()].concat();
    let text = [b"<".to_vec(), b"41".repeat(45 * MIB), b">".to_vec()].concat();
    let comment = [b"[1 %".to_vec(), vec![b'x'; 90 * MIB], b"\n]".to_vec()].concat();
    vec![
        (
            "a stamp beside the notes in pieces of six",
            beside_the_notes(world, 66 * MIB, 6, 1),
        ),
        (
            "the same in pieces of two",
            beside_the_notes(world, 44 * MIB, 2, 1),
        ),
        (
            "the same in pieces of six, twelve deep",
            beside_the_notes(world, 66 * MIB, 6, 12),
        ),
        (STILL_READ, beside_the_notes(world, 12 * MIB, 2, 10)),
        ("five stamps in pieces of two", long_stamps(world)),
        ("many lists under many stamps", many_lists),
        ("many stamping certificates", many_people),
        ("the lists under as many stamps as may be", few_stamps),
        (
            "the certificates under as many stamps as may be",
            few_people,
        ),
        ("a large form in every revision", large_form),
        (
            "long strings in 62 revisions",
            in_every_revision(&strings, 62),
        ),
        (
            "the same after a signature",
            after_a_signature(world, &strings, 19),
        ),
        (
            "a list of 249 thousand in 62 revisions",
            in_every_revision(&references, 62),
        ),
        (
            "the same after a signature, notes of the page",
            after_a_signature(world, &references, 19),
        ),
        (
            "answers with many certificates",
            stamped(world, with_answers(world, 500), 30, own),
        ),
        (
            "the same as far as it may go on",
            stamped(world, with_answers(world, 500), 18, own),
        ),
        ("one object of many values", with_an_object(&values)),
        ("one long string", with_an_object(&text)),
        ("one long comment", with_an_object(&comment)),
        ("a string of numbers", full_of("1 ")),
        ("a string of objects", full_of("1 0 obj ")),
        ("a string of comments", full_of("1%\n")),
        ("a string of names", full_of("/Root<<")),
        (
            "a stream without an end",
            with_an_object(
                &[
                    b"<< /Length 8 0 R >>\nstream\n".to_vec(),
                    vec![b'e'; 90 * MIB],
                ]
                .concat(),
            ),
        ),
    ]
}

fn place() -> PathBuf {
    let place = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/heavy");
    std::fs::create_dir_all(&place).expect("a folder");
    place
}

#[test]
#[ignore = "writes 90 MiB files and measures; run it in a release build"]
fn the_heaviest_uploads_stay_within_time_and_memory() {
    let world = World::new(Scheme::P256);
    let place = place();
    std::fs::write(place.join("root"), &world.root.der).expect("written");
    std::fs::write(place.join("stamp_root"), &world.stamp_root.der).expect("written");
    let mut all: Vec<(&str, Vec<u8>, Vec<u8>)> = files(&world)
        .into_iter()
        .map(|(name, pdf)| (name, paper(), pdf))
        .collect();
    let long = long_report(195_000);
    for (name, times, stamps) in [
        ("195 thousand pages, only signed", 0, false),
        ("the same, saved twenty times", 20, false),
        ("the same, stamped seventeen times", 17, true),
    ] {
        let pdf = long_and_saved(&world, &long, times, stamps);
        all.push((name, long.clone(), pdf));
    }
    // What our own long report takes when nothing but a signature is added.
    let mut long_alone = 0;
    for (name, paper, pdf) in all {
        std::fs::write(place.join("paper"), &paper).expect("written");
        std::fs::write(place.join("file"), &pdf).expect("written");
        let mut command = if cfg!(target_os = "macos") {
            let mut command = Command::new("/usr/bin/time");
            command
                .arg("-l")
                .arg(std::env::current_exe().expect("this test"));
            command
        } else {
            Command::new(std::env::current_exe().expect("this test"))
        };
        let output = command
            .args([
                "--exact",
                "heavy::one_file_in_a_process_of_its_own",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .expect("runs");
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        assert!(output.status.success(), "{name}: {said}");
        let number = |before: bool, word: &str| -> usize {
            said.lines()
                .find(|line| line.contains(word))
                .and_then(|line| {
                    let at = line.find(word)?;
                    let part = if before {
                        &line[..at]
                    } else {
                        &line[at + word.len()..]
                    };
                    part.split_whitespace().next()?.parse().ok()
                })
                .unwrap_or_else(|| panic!("{word}: {said}"))
        };
        let peak = if cfg!(target_os = "macos") {
            number(true, "maximum resident set size")
        } else {
            number(false, "VmHWM:") * 1024
        };
        let longest = number(false, "longest ms:");
        println!(
            "{name}: {} MiB, {longest} ms, peak {} MiB",
            pdf.len() / MIB,
            peak / MIB
        );
        for line in said.lines().filter(|line| line.contains("outcome")) {
            println!("  {line}");
        }
        if !cfg!(debug_assertions) {
            assert!(longest < 2000, "{name}: {longest} ms");
            if name.ends_with("only signed") {
                long_alone = peak;
                continue;
            }
            // Three times the file, or of a small one what a server spares. The
            // stamp that is still read has ever so many notes beside it, which
            // take as much again as the file.
            let times = if name == STILL_READ { 4 } else { 3 };
            let most = long_alone + times * pdf.len().max(32 * MIB);
            assert!(peak < most, "{name}: {} MiB", peak / MIB);
        }
    }
}

#[test]
#[ignore = "the other half of the measurement above"]
fn one_file_in_a_process_of_its_own() {
    let read = |name: &str| std::fs::read(place().join(name)).expect("run the other test");
    let (pdf, root, stamp_root) = (read("file"), read("root"), read("stamp_root"));
    let paper = read("paper");
    let loaded = Loaded {
        original: &paper,
        file: &pdf,
        named: &[NAMED],
        trust: Trust {
            signer_roots: &[&root],
            stamp_roots: &[&stamp_root],
            intermediates: &[],
            stamp_policies: &[POLICY],
        },
        now: LATER,
    };
    let start = Instant::now();
    let carried = check_carried(&loaded)
        .map(|_| ())
        .map_err(|refusal| refusal.key());
    let first = start.elapsed().as_millis();
    let start = Instant::now();
    let taken = check_loaded(&loaded, &Silent)
        .map(|_| ())
        .map_err(|refusal| refusal.key());
    let second = start.elapsed().as_millis();
    println!("longest ms: {}", first.max(second));
    println!(
        "outcome from the file alone {carried:?} in {first} ms, on taking it in {taken:?} in {second} ms"
    );
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        print!("{status}");
    }
}
