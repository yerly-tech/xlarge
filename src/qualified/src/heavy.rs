//! The most one upload may cost, measured.
//!
//! Each file is as heavy as the limits allow, or a little heavier. It is
//! written first and then judged in a process of its own, so that the memory
//! of building it is not counted. Run it in a release build:
//! `cargo test --release -p xlarge-qualified --lib heavy -- --ignored --nocapture`

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use crate::evidence::Answers;
use crate::lasting::check_carried;
use crate::loaded::{Loaded, Trust, check_loaded};
use crate::mint::*;
use crate::pdf::{Evidence, File, Kind, append_evidence, append_field};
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
        let file = File::read(&paper, &pdf).expect("reads");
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
fn revision(mut pdf: Vec<u8>, number: u32, body: &[u8]) -> Vec<u8> {
    let tail = String::from_utf8_lossy(&pdf[pdf.len() - 40..]).into_owned();
    let before = tail
        .split_whitespace()
        .rev()
        .nth(1)
        .expect("the last cross-reference");
    let at = pdf.len();
    let mut table = String::new();
    if !body.is_empty() {
        pdf.extend(format!("{number} 0 obj\n").into_bytes());
        pdf.extend(body);
        pdf.extend(b"\nendobj\n");
        table = format!("{number} 1\n{at:010} 00000 n \n");
    }
    let end = pdf.len();
    pdf.extend(
        format!("xref\n{table}trailer\n<< /Size 10 /Root 1 0 R /Prev {before} >>\nstartxref\n{end}\n%%EOF\n")
            .into_bytes(),
    );
    pdf
}

fn with_an_object(body: &[u8]) -> Vec<u8> {
    revision(paper(), 9, body)
}

fn files(world: &World) -> Vec<(&'static str, Vec<u8>)> {
    // Three lists of 23 MiB, five hundred of 38 KiB and 61 stamps over them.
    let mut lists: Vec<(Evidence, Vec<u8>)> = (1..=3)
        .map(|name| (Evidence::Crl, long_list(world, 23 * MIB, name)))
        .collect();
    lists.extend((4..504).map(|name| (Evidence::Crl, long_list(world, 38 * 1024, name))));
    let many_lists = stamped(world, kept(world, lists), 61, |_| None);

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
    let many_people = stamped(world, kept(world, small), 61, own);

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

    let values = [b"[".to_vec(), b"0 ".repeat(45 * MIB), b"]".to_vec()].concat();
    let text = [b"<".to_vec(), b"41".repeat(45 * MIB), b">".to_vec()].concat();
    let comment = [b"[1 %".to_vec(), vec![b'x'; 90 * MIB], b"\n]".to_vec()].concat();
    vec![
        ("many lists under many stamps", many_lists),
        ("many stamping certificates", many_people),
        ("a large form in every revision", large_form),
        ("one object of many values", with_an_object(&values)),
        ("one long string", with_an_object(&text)),
        ("one long comment", with_an_object(&comment)),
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
    for (name, pdf) in files(&world) {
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
            // Three times the file, or of a small one what a server spares.
            let most = 3 * pdf.len().max(32 * MIB);
            assert!(peak < most, "{name}: {} MiB", peak / MIB);
        }
    }
}

#[test]
#[ignore = "the other half of the measurement above"]
fn one_file_in_a_process_of_its_own() {
    let read = |name: &str| std::fs::read(place().join(name)).expect("run the other test");
    let (pdf, root, stamp_root, paper) = (read("file"), read("root"), read("stamp_root"), paper());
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
