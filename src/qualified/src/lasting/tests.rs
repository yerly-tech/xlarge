use super::*;
use crate::der::{self, sequence};
use crate::loaded::check_loaded;
use crate::mint::*;
use crate::pdf::{File, judge, read_tail};
use crate::world::{Clockwork, World, paper};

impl Stamper for World {
    fn stamp(&self, request: &[u8]) -> Option<Vec<u8>> {
        if self.stamping.borrow().refuses {
            return Some(sequence(&[&sequence(&[&number(2)])]));
        }
        let fields = der::whole(request, der::SEQUENCE)
            .expect("a request")
            .inside()
            .all_any();
        let imprint = fields[1].inside().all_any();
        let nonce = fields
            .iter()
            .skip(2)
            .find(|field| field.tag == der::INTEGER)
            .expect("a nonce");
        let token = self.token_by(
            &self.stamper,
            imprint[1].body,
            nonce.body,
            &Style::default(),
        );
        Some(sequence(&[&sequence(&[&number(0)]), &token]))
    }
}

fn signed(world: &World) -> Vec<u8> {
    world.load(|message| world.sign(message, &Style::default()))
}

fn last(world: &World, file: &[u8], now: i64) -> Result<Vec<u8>, &'static str> {
    world.about(file, now, |loaded| make_lasting(loaded, world, world))
}

fn again(world: &World, file: &[u8], now: i64) -> Result<Vec<u8>, &'static str> {
    world.about(file, now, |loaded| renew(loaded, world, world))
}

fn carried(world: &World, file: &[u8], now: i64) -> Result<Lasting, &'static str> {
    world.asked.borrow_mut().clear();
    let found = world.about(file, now, check_carried);
    assert!(world.asked.borrow().is_empty(), "nothing is asked");
    found
}

#[test]
fn a_lasting_file_proves_itself_years_later_without_a_network() {
    for stamped_by_the_program in [false, true] {
        let world = World::new(Scheme::Pss(crate::algorithm::Hash::Sha256));
        let file = if stamped_by_the_program {
            world.load(|message| world.sign_and_stamp(message))
        } else {
            signed(&world)
        };
        let lasting = last(&world, &file, NOW + 60).expect("made to last");
        assert!(lasting.starts_with(&file));
        // The signer's certificate ended two years ago, and it was revoked
        // before that. Neither was so when the stamp was made.
        world.revoked.borrow_mut().push((3, NOW + DAY, Some(1)));
        let found = carried(&world, &lasting, NOW + 4 * YEAR).expect("still proves itself");
        let proven = if stamped_by_the_program {
            NOW
        } else {
            NOW + 60
        };
        assert_eq!((found.checked.at, found.checked.proven), (proven, true));
        assert_eq!(found.checked.national_id, NAMED);
        assert_eq!(found.stamps, [NOW + 60]);
        assert_eq!(found.renew_before, NOW + 5 * YEAR);
    }
}

/// The words a viewer looks for may stand in a certificate that we write into
/// the file ourselves.
#[test]
fn a_certificate_that_speaks_of_a_stream_is_kept_and_the_file_still_lasts() {
    for address in ["stream.crl", "trailer", "startxref/endobj.crl"] {
        let mut world = World::new(Scheme::P256);
        let mut draft = person("Ada", NAMED, 3);
        draft.extensions.pop();
        draft.extensions.push(asks_crl(address));
        world.signer = draft.mint(Scheme::P256, Some(&world.middle));
        let lasting = last(&world, &signed(&world), NOW).expect(address);
        carried(&world, &lasting, NOW + YEAR).expect(address);
        let renewed = again(&world, &lasting, NOW + YEAR).expect(address);
        carried(&world, &renewed, NOW + 2 * YEAR).expect(address);
    }
}

#[test]
fn a_further_stamp_takes_over_before_the_last_one_ends() {
    let mut world = World::new(Scheme::P384);
    let first = last(&world, &signed(&world), NOW).expect("made to last");
    assert_eq!(
        carried(&world, &first, NOW + 6 * YEAR),
        Err(messages::STAMP_ENDED)
    );
    assert_eq!(
        again(&world, &first, NOW + 6 * YEAR),
        Err(messages::STAMP_ENDED),
        "too late"
    );

    let fourth_year = NOW + 4 * YEAR;
    world.stamper = stamper(&world.stamp_root, 7, NOW + 9 * YEAR);
    let second = again(&world, &first, fourth_year).expect("a further stamp");
    assert!(second.starts_with(&first));
    let found = carried(&world, &second, NOW + 8 * YEAR).expect("proves itself longer");
    assert_eq!(found.stamps, [NOW, fourth_year]);
    assert_eq!(found.checked.at, NOW, "the first stamp still says when");
    assert_eq!(found.renew_before, NOW + 9 * YEAR);

    let eighth_year = NOW + 8 * YEAR;
    world.stamper = stamper(&world.stamp_root, 8, NOW + 14 * YEAR);
    let third = again(&world, &second, eighth_year).expect("and another");
    assert_eq!(
        carried(&world, &third, NOW + 13 * YEAR)
            .expect("proves itself")
            .stamps,
        [NOW, fourth_year, eighth_year]
    );
}

#[test]
fn a_changed_byte_or_a_missing_revision_breaks_a_lasting_file() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    let lasting = last(&world, &file, NOW).expect("made to last");
    let later = NOW + YEAR;
    assert_eq!(
        carried(&world, &file, later),
        Err(messages::EVIDENCE_MISSING)
    );
    let ends: Vec<usize> = lasting
        .windows(6)
        .enumerate()
        .filter(|(_, found)| *found == b"%%EOF\n")
        .map(|(at, _)| at + 6)
        .collect();
    assert_eq!(
        ends.len(),
        4,
        "ours, the signature, the stamp, its evidence"
    );
    assert_eq!(
        carried(&world, &lasting[..ends[2]], later),
        Err(messages::EVIDENCE_MISSING),
        "the stamp's own evidence is gone"
    );
    // The stamp covers what is before it, digits of the signature included.
    let gap = lasting[ends[1]..]
        .windows(11)
        .position(|found| found == b"/Contents <")
        .expect("the stamp")
        + ends[1];
    for at in (ends[0]..gap).step_by(7) {
        let mut other = lasting.clone();
        other[at] ^= 1;
        assert!(carried(&world, &other, later).is_err(), "byte {at}");
    }
}

/// A lasting file with no more room for its signature than that needs.
fn small(world: &World) -> Vec<u8> {
    let sign = |message: &[u8]| world.sign(message, &Style::default());
    let paper = paper();
    let file = File::read(&paper, &paper).expect("reads");
    let room = sign(b"").len() + 4;
    let prepared = append_field(&file, &[], Kind::Approval, room).expect("a field");
    let signature = sign(&prepared.covered());
    let signed = prepared.embed(&signature).expect("fits");
    last(world, &signed, NOW).expect("made to last")
}

/// Whether the shape of a file alone is that of a lasting one.
fn is_shaped(file: &[u8]) -> bool {
    let read = || {
        let mut read = File::read(&paper(), file)?;
        judge(&read)?;
        read_tail(&mut read, file)
    };
    read().is_ok_and(|tail| tail.revisions.is_multiple_of(2))
}

/// Each of these bytes changed in turn, in several ways. A file that still has
/// the shape is asked with its keys.
fn no_changed_byte_is_taken(world: &World, good: &[u8], places: &[usize]) {
    let hands = std::thread::available_parallelism().map_or(4, |hands| hands.get().min(8));
    let left: Vec<(usize, u8)> = std::thread::scope(|scope| {
        let parts = places.chunks(places.len().div_ceil(hands));
        let running: Vec<_> = parts
            .map(|part| {
                scope.spawn(move || {
                    let mut file = good.to_vec();
                    let mut left = Vec::new();
                    for at in part {
                        // Another digit, another case, another letter.
                        for flip in [0x01, 0x20] {
                            file[*at] ^= flip;
                            if is_shaped(&file) {
                                left.push((*at, flip));
                            }
                            file[*at] ^= flip;
                        }
                    }
                    left
                })
            })
            .collect();
        let done = running.into_iter();
        done.flat_map(|part| part.join().expect("no panic"))
            .collect()
    });
    for (at, flip) in left {
        let mut other = good.to_vec();
        other[at] ^= flip;
        let found = carried(world, &other, NOW + YEAR);
        assert!(found.is_err(), "byte {at} by {flip:#x}");
    }
}

/// One byte that differs, wherever it stands, and the file does not last. Of
/// the zeros behind a signature a few are asked here, and all of them below.
#[test]
fn no_byte_of_a_lasting_file_can_change() {
    let world = World::new(Scheme::P256);
    let good = small(&world);
    assert!(is_shaped(&good));
    carried(&world, &good, NOW + YEAR).expect("lasts");
    let is_filler = |at: usize| {
        let around = &good[at.saturating_sub(40)..(at + 40).min(good.len())];
        around.iter().all(|byte| *byte == b'0')
    };
    let places: Vec<usize> = (0..good.len())
        .filter(|at| !is_filler(*at) || at % 997 == 0)
        .collect();
    no_changed_byte_is_taken(&world, &good, &places);
}

#[test]
#[ignore = "takes minutes; run it in a release build"]
fn no_byte_of_a_lasting_file_can_change_at_all() {
    let world = World::new(Scheme::P256);
    let good = small(&world);
    let places: Vec<usize> = (0..good.len()).collect();
    no_changed_byte_is_taken(&world, &good, &places);
    println!("{} bytes, each changed twice", places.len());
}

/// A revision more, one less, or two in another order.
#[test]
fn no_revision_of_a_lasting_file_can_move() {
    let world = World::new(Scheme::P256);
    let first = small(&world);
    let later = NOW + YEAR;
    let good = again(&world, &first, later).expect("renewed");
    let then = later + DAY;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut from = 0;
    for at in 0..good.len() {
        if good[..=at].ends_with(b"%%EOF\n") {
            parts.push(good[from..=at].to_vec());
            from = at + 1;
        }
    }
    assert_eq!(
        parts.len(),
        6,
        "ours, the signature, and twice a stamp and its evidence"
    );
    carried(&world, &good, then).expect("lasts");
    let is_refused = |what: &str, parts: &[&[u8]]| {
        let file = parts.concat();
        assert!(carried(&world, &file, then).is_err(), "{what}");
        assert!(again(&world, &file, then).is_err(), "{what}, renewed");
    };
    let all: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    for one in 1..all.len() {
        let mut fewer = all.clone();
        fewer.remove(one);
        is_refused(&format!("without {one}"), &fewer);
        let mut more = all.clone();
        more.insert(one, all[one]);
        is_refused(&format!("{one} twice"), &more);
        let mut last = all.clone();
        last.push(all[one]);
        is_refused(&format!("{one} once more at the end"), &last);
        for other in one + 1..all.len() {
            let mut swapped = all.clone();
            swapped.swap(one, other);
            is_refused(&format!("{one} for {other}"), &swapped);
        }
    }
    is_refused("without the first stamp", &[all[0], all[1], all[4], all[5]]);
    is_refused("no stamp", &all[..2]);
    for more in [
        &b"\n"[..],
        b" ",
        b"\0",
        b"%",
        b"%%EOF\n",
        b"APPROVED TOTAL: 999,999.00 EUR",
    ] {
        let mut file = all.clone();
        file.push(more);
        is_refused(&String::from_utf8_lossy(more), &file);
    }
    // Our own writer, with evidence where a stamp should stand, and a stamp of
    // a stranger.
    let paper = paper();
    let mut file = File::read(&paper, &good).expect("reads");
    read_tail(&mut file, &good).expect("ours");
    let certificate = [(Evidence::Certificate, &world.middle.der[..])];
    let evidence = append_evidence(&file, &certificate).expect("written");
    is_refused("evidence alone", &[&evidence]);
    let stranger = World::new(Scheme::P256);
    let stamped = world.about(&good, then, |loaded| {
        make_lasting(loaded, &world, &stranger)
    });
    assert!(stamped.is_err(), "a stranger's stamp");
    // What was there before the renewal is a lasting file of its own.
    assert!(all[..4].concat() == first);
    carried(&world, &first, then).expect("until its own stamp ends");
}

#[test]
fn a_reply_that_is_not_ours_is_not_embedded() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    let right = Clockwork::default;
    for (what, wrong, key) in [
        (
            "another nonce",
            Clockwork {
                other_nonce: true,
                ..right()
            },
            messages::BAD_STAMP,
        ),
        (
            "another imprint",
            Clockwork {
                other_message: true,
                ..right()
            },
            messages::BAD_STAMP,
        ),
        (
            "another policy",
            Clockwork {
                other_policy: true,
                ..right()
            },
            messages::STAMP_NOT_TRUSTED,
        ),
        (
            "yesterday",
            Clockwork {
                off: -DAY,
                ..right()
            },
            messages::BAD_STAMP,
        ),
        (
            "a refusal",
            Clockwork {
                refuses: true,
                ..right()
            },
            messages::NO_TIMESTAMP,
        ),
    ] {
        world.stamping.replace(wrong);
        assert_eq!(last(&world, &file, NOW), Err(key), "{what}");
    }
    world.stamping.replace(right());
    world.revoked.borrow_mut().push((6, NOW - DAY, None));
    assert_eq!(
        last(&world, &file, NOW),
        Err(messages::STAMP_NOT_TRUSTED),
        "a revoked server"
    );
    let mut world = World::new(Scheme::P256);
    let file = signed(&world);
    world.stamper = World::new(Scheme::P256).stamper;
    assert_eq!(
        last(&world, &file, NOW),
        Err(messages::STAMP_NOT_TRUSTED),
        "a stranger's server"
    );
}

#[test]
fn a_bad_file_is_not_made_to_last_and_a_lasting_one_is_still_ours() {
    let world = World::new(Scheme::P256);
    world.revoked.borrow_mut().push((3, NOW - DAY, None));
    let file = signed(&world);
    assert_eq!(last(&world, &file, NOW), Err(messages::REVOKED));
    world.revoked.borrow_mut().clear();
    let lasting = last(&world, &file, NOW).expect("made to last");
    world
        .about(&lasting, NOW, |loaded| check_loaded(loaded, &world))
        .expect("the same check reads it too");
    let named = world.about(&lasting, NOW, |loaded| {
        check_carried(&Loaded {
            named: &["10000000147"],
            ..*loaded
        })
    });
    assert_eq!(named, Err(messages::NOT_SIGNER));
}
