use super::*;
use crate::der::{self, sequence};
use crate::loaded::check_loaded;
use crate::mint::*;
use crate::world::{Clockwork, World};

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
