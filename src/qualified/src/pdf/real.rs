//! Files that real programs wrote after a page of ours.
//!
//! `fixtures/programs` holds the smallest of them. Each program ran once, on
//! 2026-12-26, with a throwaway key; the name of a file says which. The value
//! of the signature is blanked, and the tests put one of their own there, so
//! that the whole check is asked and not only the shape.
//!
//! The ignored test asks the same of a folder of any size: `target/programs`
//! gets the pages, a program signs them into `target/programs/signed` under a
//! name that begins with that of the page, and the test says what it makes of
//! each.

use std::path::{Path, PathBuf};

use super::forged::Desk;
use super::ours::tests::printed;
use super::tests::{is_cut_off, refusal, typst_page};
use super::*;
use crate::mint::*;

fn folder(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(name)
}

/// The files of a folder, in the order of their names.
fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<(String, Vec<u8>)> = entries
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "pdf"))
        .map(|path| {
            let name = path.file_stem().expect("a name").to_string_lossy();
            (name.into_owned(), std::fs::read(&path).expect("reads"))
        })
        .collect();
    files.sort();
    files
}

/// A file and the page of ours it begins with.
fn on_its_page(file: &[u8]) -> Desk {
    let end = b"%%EOF";
    let ours = file.windows(end.len()).position(|word| word == end);
    Desk::on(file[..ours.expect("our end") + end.len()].to_vec())
}

/// The file with a signature of ours where the program put its own.
fn signed_again(desk: &Desk, file: &[u8]) -> Option<Vec<u8>> {
    let read = File::read(&desk.sheet, file).ok()?;
    let found = judge(&read).ok()?;
    let covered = [&read.bytes[..found.gap.start], &read.bytes[found.gap.end..]].concat();
    let digits = hex::encode(desk.world.sign(&covered, &Style::default()));
    let room = found.gap.start + 1..found.gap.end - 1;
    let from = if file[found.gap.start] == b'<' {
        room.start
    } else {
        found.gap.start
    };
    let mut file = file.to_vec();
    file[room].fill(b'0');
    file[from..from + digits.len()].copy_from_slice(digits.as_bytes());
    Some(file)
}

/// What a real program wrote is taken, with a signature in the place where the
/// program put its own, and it is made to last and renewed. Where the program
/// added evidence and a stamp behind the signature (the name ends in `stamp`),
/// they are cut off and the file lasts by ours.
#[test]
fn what_a_real_program_wrote_is_taken() {
    let found = files(&folder("fixtures/programs"));
    assert!(found.len() >= 16);
    for (name, file) in found {
        let desk = on_its_page(&file);
        assert_eq!(desk.alone(&file), ["accepted"; 2], "{name}");
        assert_eq!(refusal(&desk.sheet, &file), "accepted", "{name}");
        // iText 8 saves the empty field first, when it is told to add one.
        let read = File::read(&desk.sheet, &file).expect("reads");
        let revisions = 1 + usize::from(name.contains("field-first"));
        assert_eq!(read.revisions.len(), revisions, "{name}");
        let signed = signed_again(&desk, &file).expect("a signature");
        if name.ends_with("stamp") {
            desk.is_cut_off(&name, &signed);
        } else {
            assert_eq!(read.bytes.len(), file.len(), "{name}");
            desk.lasts(&name, &signed);
        }
    }
}

/// Files that were forged with other tools and went through once. A name says
/// where the forgery stands: behind the signature, and it is cut off, or inside
/// what was signed.
#[test]
fn what_somebody_forged_with_other_tools_is_cut_off_or_refused() {
    let found = files(&folder("fixtures/forged"));
    assert!(found.len() >= 6);
    for (name, file) in found {
        let desk = on_its_page(&file);
        if name.starts_with("inside") {
            assert_ne!(refusal(&desk.sheet, &file), "accepted", "{name}");
            continue;
        }
        is_cut_off(&name, &desk.sheet, &file);
        desk.is_cut_off(&name, &signed_again(&desk, &file).expect("a signature"));
    }
}

/// The same seen by a viewer, words and pictures and what is read aloud.
#[test]
#[ignore = "needs pdftotext, pdftoppm and pdfinfo; prints what is read in each file"]
fn what_a_viewer_reads_in_the_files_that_were_forged() {
    let aloud = |pdf: &[u8]| {
        super::forged::viewed("aloud", pdf);
        let read = std::process::Command::new("pdfinfo")
            .arg("-struct-text")
            .arg(folder("../../target/forged/aloud.pdf"))
            .output();
        String::from_utf8_lossy(&read.expect("pdfinfo is not installed").stdout).into_owned()
    };
    for (name, file) in files(&folder("fixtures/forged")) {
        if name.starts_with("inside") {
            continue;
        }
        let desk = on_its_page(&file);
        let file = signed_again(&desk, &file).expect("a signature");
        let kept = desk.kept(&file).expect("taken");
        let good = desk.signed();
        super::forged::is_shown_as_signed(&name, &desk, &file, &good);
        assert_eq!(aloud(&kept), aloud(&good), "{name}");
        let lasting = desk.lasts(&name, &file);
        assert!(aloud(&lasting).contains("100.00 EUR"), "{name}");
        assert!(!aloud(&lasting).contains("999,999"), "{name}");
        assert!(aloud(&file).contains("999,999"), "{name} as it was loaded");
    }
}

/// One step from what a program wrote there is a refusal again. Each step
/// leaves every address where it was.
#[test]
fn a_step_away_from_what_a_program_wrote_is_refused() {
    let steps = [
        ("plain-itext7-unseen", "/Tabs/S", "/Tabs/X"),
        ("plain-itext7-unseen", "/Tabs/S", "/Tabz/S"),
        // The list of a page's elements was copied, and says something else.
        (
            "plain-itext7-unseen",
            "\n[6 0 R]\nendobj\n4 0",
            "\n[7 0 R]\nendobj\n4 0",
        ),
        (
            "plain-itext7-unseen",
            "[0 28 0 R 1 27 0 R]",
            "[0 27 0 R 1 28 0 R]",
        ),
        (
            "plain-itext7-unseen",
            "[0 28 0 R 1 27 0 R]",
            "[2 28 0 R 1 27 0 R]",
        ),
        (
            "plain-itext7-unseen",
            "[0 28 0 R 1 27 0 R]",
            "[1 27 0 R]         ",
        ),
        ("plain-itext7-unseen", "<</Type/Font>>", "<</Type/Page>>"),
        ("plain-itext7-unseen", "<</Type/Font>>", "<</Name/Font>>"),
        ("plain-itext7-unseen", "<rdf:li>pH<", "<rdf:li>pX<"),
        (
            "plain-itext7-unseen",
            "/Keywords(waste, pH)",
            "/Keywords(waste, pX)",
        ),
        ("plain-itext5-unseen", "/DR<<>>>>", "/DX<<>>>>"),
        ("plain-openpdf1-unseen", "/ID [<52", "/ID [<53"),
        ("plain-openpdf1-unseen", "72>", "7 >"),
        ("plain-itext8-field-first-dss-stamp", "/F 128", "/F 160"),
        ("place-itext8-seen", "/F 132", "/F 128"),
        ("place-itext7-seen", "/F 132", "/F 156"),
        ("place-itext5-seen", "/F 132", "/F 148"),
        // An object right behind our last word begins there.
        ("plain-pyhanko-unseen", "%%EOF14 0 obj", "%%EOF 4 0 obj"),
        ("plain-pyhanko-unseen", "%%EOF14 0 obj\n", "%%EOFx4 0 obj\n"),
    ];
    let found = files(&folder("fixtures/programs"));
    for (name, from, to) in steps {
        let (_, file) = found.iter().find(|(file, _)| file == name).expect(name);
        let desk = on_its_page(file);
        let (ours, theirs) = file.split_at(desk.sheet.len());
        // The words may begin with our own last one.
        let (from, to) = (
            from.trim_start_matches("%%EOF"),
            to.trim_start_matches("%%EOF"),
        );
        assert_eq!(from.len(), to.len(), "{name}: {to}");
        let mut changed = file.clone();
        let places = theirs.windows(from.len()).enumerate();
        let places: Vec<usize> = places
            .filter(|(_, found)| *found == from.as_bytes())
            .map(|(at, _)| ours.len() + at)
            .collect();
        assert!(!places.is_empty(), "{name}: {from}");
        for at in places {
            changed[at..at + to.len()].copy_from_slice(to.as_bytes());
        }
        assert_ne!(refusal(ours, &changed), "accepted", "{name}: {to}");
    }
}

#[test]
#[ignore = "writes the pages for a program to sign, or judges what is there"]
fn what_programs_wrote() {
    let place = folder("../../target/programs");
    std::fs::create_dir_all(place.join("signed")).expect("a folder");
    let mut pages: Vec<(String, Vec<u8>)> = printed()
        .into_iter()
        .filter(|(name, _)| ["a report", "links"].contains(name))
        .map(|(name, page)| (name.replace("a ", ""), page))
        .collect();
    pages.push(("titled".into(), typst_page()));
    for (name, page) in pages {
        let path = |name: &str| place.join(format!("{name}.pdf"));
        if !path(&name).exists() {
            let with_a_place = with_signature_place(&page, 0, [70, 10, 130, 40]).expect("a place");
            std::fs::write(path(&format!("{name}_place")), with_a_place).expect("written");
            std::fs::write(path(&name), &page).expect("written");
        }
    }
    let signed = files(&place.join("signed"));
    for (page, sheet) in files(&place) {
        let desk = Desk::on(sheet);
        for (name, file) in &signed {
            if name.split('-').next() != Some(&page) {
                continue;
            }
            let shape = refusal(&desk.sheet, file);
            let revisions = File::read(&desk.sheet, file).map_or(0, |file| file.revisions.len());
            let whole = signed_again(&desk, file).map_or("", |file| desk.verdicts(&file)[0]);
            let own = desk.verdicts(file)[0];
            println!(
                "{name}: {shape} {:?} {whole}, {revisions} to its signature, its own: {own}",
                desk.alone(file)
            );
        }
    }
}
