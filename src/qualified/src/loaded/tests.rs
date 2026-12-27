use super::*;
use crate::algorithm::Hash;
use crate::mint::*;
use crate::pdf::{Kind, append_field};
use crate::world::{Clockwork, World, paper};

fn check(world: &World, file: &[u8], now: i64) -> Result<Checked, &'static str> {
    world
        .about(file, now, |loaded| check_loaded(loaded, world))
        .map(|kept| kept.checked)
}

fn signed(world: &World) -> Vec<u8> {
    world.load(|message| world.sign(message, &Style::default()))
}

fn stamped(world: &World) -> Vec<u8> {
    world.load(|message| world.sign_and_stamp(message))
}

#[test]
fn a_file_signed_elsewhere_is_taken_with_every_algorithm() {
    for scheme in EVERY_SCHEME {
        let world = World::new(scheme);
        let checked = check(&world, &signed(&world), NOW).expect("a good file");
        assert_eq!(checked.national_id, NAMED);
        assert_eq!(checked.serial, "03");
        assert_eq!(
            (checked.at, checked.proven, checked.pades),
            (NOW, false, true)
        );
        assert_eq!(world.asked.borrow().len(), 2, "the signer and the issuer");
    }
}

/// One byte in each part of the file, and the refusal it earns.
#[test]
fn one_changed_byte_in_each_region_is_refused() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    let original = paper().len();
    let find = |word: &[u8]| {
        file.windows(word.len())
            .rposition(|found| found == word)
            .expect("in the file")
    };
    let contents = find(b"/Contents <") + 11;
    let certificate = hex::encode(&world.signer.der);
    for (region, at, key) in [
        ("our bytes", original - 40, messages::NOT_OUR_FILE),
        ("the page", find(b"/Annots") + 9, messages::CONTENT_CHANGED),
        (
            "the date of the trailer",
            find(b"/Prev ") + 6,
            messages::UNREADABLE,
        ),
        ("the name of the field", find(b"/T <") + 4, messages::BROKEN),
        (
            "the byte range",
            find(b"/ByteRange [0 ") + 14,
            messages::NOT_COVERED,
        ),
        (
            "the signer's certificate",
            find(certificate.as_bytes()) + 400,
            messages::BROKEN,
        ),
    ] {
        let mut other = file.clone();
        // Another digit where there are digits, so the file still reads.
        other[at] = match other[at] {
            b'0' => b'1',
            b'1'..=b'9' | b'a'..=b'f' => b'0',
            byte => byte ^ 1,
        };
        let refused = check(&world, &other, NOW).expect_err(region);
        assert_eq!(refused, key, "{region}");
    }
    let end = contents
        + file[contents..]
            .iter()
            .position(|byte| *byte == b'>')
            .expect("an end");
    // Every byte that is covered, and the last digit that is not.
    for at in original..file.len() {
        if !(contents..end - 1).contains(&at) {
            let mut other = file.clone();
            other[at] ^= 1;
            assert!(check(&world, &other, NOW).is_err(), "byte {at}");
        }
    }
    // Every byte of the signature: never a panic, never another person.
    for at in (contents..end).step_by(5) {
        let mut other = file.clone();
        other[at] = if other[at] == b'0' { b'7' } else { b'0' };
        if let Ok(checked) = check(&world, &other, NOW) {
            assert_eq!(checked.national_id, NAMED);
        }
    }
}

fn with_signer(change: impl FnOnce(&mut Draft)) -> World {
    let mut world = World::new(Scheme::P256);
    let mut draft = person("Ada", NAMED, 3);
    change(&mut draft);
    world.signer = draft.mint(Scheme::P256, Some(&world.middle));
    world
}

fn refused(world: &World) -> &'static str {
    check(world, &signed(world), NOW).expect_err("a refusal")
}

#[test]
fn a_certificate_that_is_not_the_right_one_is_refused() {
    let other_person = with_signer(|draft| draft.subject = subject("Bob", Some("10000000147")));
    assert_eq!(refused(&other_person), messages::NOT_SIGNER);
    assert_eq!(
        refused(&with_signer(|draft| draft.to = NOW - DAY)),
        messages::OUTSIDE_DATES
    );
    assert_eq!(
        refused(&with_signer(|draft| draft.from = NOW + DAY)),
        messages::OUTSIDE_DATES
    );
    let seal = with_signer(|draft| draft.extensions[1] = qualified(FOR_SEALS));
    assert_eq!(refused(&seal), messages::NOT_QUALIFIED);
    let plain = with_signer(|draft| drop(draft.extensions.remove(1)));
    assert_eq!(refused(&plain), messages::NOT_QUALIFIED);
    let encrypts = with_signer(|draft| draft.extensions[0] = usage(0b0010_0000));
    assert_eq!(refused(&encrypts), messages::NOT_FOR_SIGNING);

    let world = World::new(Scheme::P256);
    let mut elsewhere = World::new(Scheme::P256);
    let file = signed(&elsewhere);
    assert_eq!(
        check(&world, &file, NOW),
        Err(messages::NOT_ON_THE_LIST),
        "an unknown root"
    );
    assert!(
        world.asked.borrow().is_empty(),
        "a stranger's addresses are not asked"
    );
    elsewhere.root = World::new(Scheme::P256).root;
    assert_eq!(
        check(&elsewhere, &file, NOW),
        Err(messages::NOT_ON_THE_LIST)
    );
}

#[test]
fn a_source_that_does_not_answer_is_not_good() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    world.ocsp_is_silent.set(true);
    check(&world, &file, NOW).expect("the list answered");
    world.crl_is_silent.set(true);
    assert_eq!(check(&world, &file, NOW), Err(messages::REVOCATION_UNKNOWN));
    let nowhere = with_signer(|draft| draft.extensions.truncate(2));
    assert_eq!(refused(&nowhere), messages::REVOCATION_UNKNOWN);
}

/// A source that says what it is told to.
struct Says(Vec<u8>);

impl Answers for Says {
    fn ocsp(&self, _: &str, _: &[u8]) -> Option<Vec<u8>> {
        Some(self.0.clone())
    }
    fn crl(&self, _: &str) -> Option<Vec<u8>> {
        Some(self.0.clone())
    }
}

#[test]
fn a_stale_answer_and_a_strangers_answer_are_not_good() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    let stranger = World::new(Scheme::P256);
    for (what, answer) in [
        (
            "stale",
            ocsp(
                &Said::good(NOW - 3 * DAY),
                3,
                &world.middle,
                &world.responder,
            ),
        ),
        (
            "a stranger's",
            ocsp(&Said::good(NOW), 3, &world.middle, &stranger.responder),
        ),
        (
            "about another",
            ocsp(&Said::good(NOW), 8, &world.middle, &world.responder),
        ),
        ("not an answer", b"<html>good</html>".to_vec()),
        (
            "a stale list",
            crl(&world.middle, &[], NOW - 3 * DAY, NOW - 2 * DAY, &[]),
        ),
    ] {
        assert_eq!(
            world
                .about(&file, NOW, |loaded| check_loaded(loaded, &Says(answer)))
                .err(),
            Some(messages::REVOCATION_UNKNOWN),
            "{what}"
        );
    }
}

#[test]
fn a_revoked_certificate_signs_only_before_and_only_with_proof() {
    let world = World::new(Scheme::P256);
    let (plain, stamped) = (signed(&world), stamped(&world));
    let later = NOW + 5 * DAY;
    world.revoked.borrow_mut().push((3, NOW + DAY, Some(1)));
    assert_eq!(
        check(&world, &plain, later),
        Err(messages::REVOKED),
        "nothing proves it was signed before"
    );
    let checked = check(&world, &stamped, later).expect("the stamp came first");
    assert_eq!((checked.at, checked.proven), (NOW, true));

    world.revoked.replace(vec![(3, NOW - DAY, Some(4))]);
    for file in [&plain, &stamped] {
        assert_eq!(
            check(&world, file, later),
            Err(messages::REVOKED),
            "revoked first"
        );
        assert_eq!(check(&world, file, NOW), Err(messages::REVOKED));
    }
    world.ocsp_is_silent.set(true);
    assert_eq!(
        check(&world, &stamped, NOW),
        Err(messages::REVOKED),
        "by the list"
    );
    world.revoked.replace(vec![(2, NOW - DAY, None)]);
    assert_eq!(
        check(&world, &stamped, NOW),
        Err(messages::REVOKED),
        "the issuer itself"
    );
}

#[test]
fn a_stamp_we_do_not_trust_proves_no_time() {
    let mut world = World::new(Scheme::P256);
    let file = stamped(&world);
    let later = NOW + 5 * DAY;
    // Its key may have been stolen, so its times mean nothing.
    world.revoked.borrow_mut().push((6, NOW + DAY, Some(1)));
    let checked = check(&world, &file, later).expect("judged as of now");
    assert_eq!((checked.at, checked.proven), (later, false));
    // Out of use since, but honest until then.
    world.revoked.replace(vec![(6, NOW + DAY, Some(5))]);
    assert!(check(&world, &file, later).expect("a good stamp").proven);
    world.revoked.borrow_mut().clear();
    world.stamp_root = World::new(Scheme::P256).stamp_root;
    assert!(
        !check(&world, &file, later)
            .expect("judged as of now")
            .proven
    );

    let world = World::new(Scheme::P256);
    world.stamping.replace(Clockwork {
        other_message: true,
        ..Clockwork::default()
    });
    assert_eq!(
        check(&world, &stamped(&world), NOW),
        Err(messages::BAD_STAMP)
    );
    world.stamping.replace(Clockwork {
        off: DAY,
        ..Clockwork::default()
    });
    assert_eq!(
        check(&world, &stamped(&world), NOW),
        Err(messages::BAD_STAMP),
        "from tomorrow"
    );
    world.stamping.replace(Clockwork {
        other_policy: true,
        ..Clockwork::default()
    });
    assert!(
        !check(&world, &stamped(&world), NOW)
            .expect("judged as of now")
            .proven
    );
}

#[test]
fn the_flaws_of_a_signature_have_their_own_sentences() {
    let world = World::new(Scheme::P256);
    let with = |style: Style| {
        check(
            &world,
            &world.load(|message| world.sign(message, &style)),
            NOW,
        )
        .err()
    };
    assert_eq!(
        with(Style {
            sha1: true,
            ..Style::default()
        }),
        Some(messages::WEAK)
    );
    assert_eq!(
        with(Style {
            unnamed: true,
            ..Style::default()
        }),
        Some(messages::UNNAMED)
    );
    assert_eq!(
        with(Style {
            twice: true,
            ..Style::default()
        }),
        Some(messages::SIGNATURE_UNREADABLE)
    );
    assert_eq!(
        with(Style {
            open: true,
            ..Style::default()
        }),
        None
    );
    let other = world.load(|_| world.sign(b"another file", &Style::default()));
    assert_eq!(check(&world, &other, NOW), Err(messages::BROKEN));
    let nothing = world.load(|_| Vec::new());
    assert_eq!(
        check(&world, &nothing, NOW),
        Err(messages::SIGNATURE_UNREADABLE)
    );
}

/// What is given back to store is the file up to the end of its signature: a
/// second person's signature behind it, a stamp or anything else is not in it.
#[test]
fn what_is_kept_ends_where_the_signature_ends() {
    let world = World::new(Scheme::P256);
    let once = signed(&world);
    let paper = paper();
    let file = File::read(&paper, &once).expect("reads");
    let prepared = append_field(&file, &[], Kind::Approval, 12 * 1024).expect("a field");
    let signature = world.sign(&prepared.covered(), &Style::default());
    let twice = prepared.embed(&signature).expect("fits");
    let words = [&once[..], b"APPROVED TOTAL: 999,999.00 EUR"].concat();
    for loaded in [&once, &twice, &words] {
        let kept = world
            .about(loaded, NOW, |loaded| check_loaded(loaded, &world))
            .expect("taken");
        assert!(kept.file == once);
        assert_eq!(kept.checked.national_id, NAMED);
    }
}

/// The hour a key was stolen is often known only after a signature with it.
#[test]
fn a_key_that_was_stolen_before_it_signed_is_refused() {
    let world = World::new(Scheme::P256);
    let file = stamped(&world);
    let later = NOW + 2 * DAY;
    for reason in [Some(1), Some(2), None] {
        world.revoked.replace(vec![(3, NOW + DAY, reason)]);
        for by_list in [false, true] {
            world.ocsp_is_silent.set(by_list);
            world.beside.replace(vec![invalid_since(NOW - 2 * DAY)]);
            assert_eq!(
                check(&world, &file, later),
                Err(messages::REVOKED),
                "{reason:?} {by_list}"
            );
            world.beside.replace(vec![invalid_since(NOW + 60)]);
            check(&world, &file, later).expect("stolen after the stamp");
        }
    }
    // The issuer's own key is held to the same.
    world.revoked.replace(vec![(2, NOW + DAY, Some(2))]);
    world.beside.replace(vec![invalid_since(NOW - DAY)]);
    assert_eq!(check(&world, &file, later), Err(messages::REVOKED));
}

/// Something about this certificate was said that has to be understood and is
/// not. Another source that says "good" does not outweigh it.
#[test]
fn an_answer_with_an_unknown_critical_part_is_not_good() {
    let world = World::new(Scheme::P256);
    let file = stamped(&world);
    world.revoked.replace(vec![(3, NOW + DAY, None)]);
    world.beside.replace(vec![strange()]);
    for by_list in [false, true] {
        world.ocsp_is_silent.set(by_list);
        assert_eq!(
            check(&world, &file, NOW + 2 * DAY),
            Err(messages::REVOCATION_UNKNOWN)
        );
    }
}

const WEB_SERVER: &str = "1.3.6.1.5.5.7.3.1";
const WEB_CLIENT: &str = "1.3.6.1.5.5.7.3.2";
const MAIL: &str = "1.3.6.1.5.5.7.3.4";
const DOCUMENTS: &str = "1.3.6.1.5.5.7.3.36";
const ANYTHING: &str = "2.5.29.37.0";

#[test]
fn a_certificate_for_another_purpose_does_not_sign() {
    let with = |critical, purposes: &[&str]| {
        let world = with_signer(|draft| draft.extensions.push(purpose(critical, purposes)));
        check(&world, &signed(&world), NOW).map(|_| ())
    };
    for purposes in [&[WEB_SERVER][..], &[STAMPING], &[WEB_CLIENT, WEB_SERVER]] {
        assert_eq!(
            with(true, purposes),
            Err(messages::NOT_FOR_SIGNING),
            "{purposes:?}"
        );
    }
    for purposes in [&[DOCUMENTS][..], &[MAIL, WEB_CLIENT], &[ANYTHING]] {
        with(true, purposes).expect("a purpose that signs documents");
    }
    with(false, &[WEB_CLIENT]).expect("a hint, as national certificates write it");
}

fn with_middle(change: impl FnOnce(&mut Vec<Extension>)) -> World {
    let mut world = World::new(Scheme::P256);
    let mut extensions = vec![
        authority(Some(0)),
        usage(ISSUES),
        asks_ocsp(),
        asks_crl("root"),
    ];
    change(&mut extensions);
    world.middle = Draft::new("Test issuer", 2, extensions).mint(Scheme::P256, Some(&world.root));
    world.signer = person("Ada", NAMED, 3).mint(Scheme::P256, Some(&world.middle));
    world.responder = Draft::new("R", 4, vec![usage(SIGNS), purpose(false, &[ANSWERING])])
        .mint(Scheme::P256, Some(&world.middle));
    world
}

#[test]
fn an_issuer_is_held_to_what_its_own_certificate_allows() {
    let good = with_middle(|_| ());
    check(&good, &signed(&good), NOW).expect("the issuer as it should be");
    let mail = with_middle(|extensions| extensions.push(purpose(false, &[MAIL, WEB_CLIENT])));
    check(&mail, &signed(&mail), NOW).expect("an issuer for people");
    for (what, world) in [
        (
            "no key usage",
            with_middle(|extensions| drop(extensions.remove(1))),
        ),
        (
            "a key usage without certificates",
            with_middle(|extensions| extensions[1] = usage(0b0000_0010)),
        ),
        (
            "for stamps only",
            with_middle(|extensions| extensions.push(purpose(true, &[STAMPING]))),
        ),
        (
            "for web servers",
            with_middle(|extensions| extensions.push(purpose(false, &[WEB_SERVER]))),
        ),
        (
            "not an authority",
            with_middle(|extensions| drop(extensions.remove(0))),
        ),
    ] {
        assert_eq!(refused(&world), messages::NOT_ON_THE_LIST, "{what}");
    }
}

/// A key may be only for PSS, and then only with the hash it names.
#[test]
fn a_key_for_one_hash_does_not_sign_with_another() {
    let with = |hash: Hash, salt: u64| {
        let mut world = World::new(Scheme::P256);
        let scheme = Scheme::Pss(Hash::Sha256);
        let mut draft = person("Ada", NAMED, 3);
        draft.info = Some(Key::new(scheme).info_for_pss(hash, salt));
        world.signer = draft.mint(scheme, Some(&world.middle));
        check(&world, &signed(&world), NOW).map(|_| ())
    };
    with(Hash::Sha256, 32).expect("the hash the key names");
    with(Hash::Sha256, 20).expect("a longer salt than the key asks for");
    assert_eq!(with(Hash::Sha384, 48), Err(messages::WEAK));
    assert_eq!(
        with(Hash::Sha256, 48),
        Err(messages::WEAK),
        "a shorter salt"
    );
}

/// The network with another answer about the signer's certificate.
struct Instead<'w>(&'w World, Vec<u8>);

impl Answers for Instead<'_> {
    fn ocsp(&self, address: &str, question: &[u8]) -> Option<Vec<u8>> {
        // The number 3, and then the extensions of the question.
        let is_signer = question.windows(4).any(|part| part == [2, 1, 3, 0xa2]);
        if is_signer {
            Some(self.1.clone())
        } else {
            self.0.ocsp(address, question)
        }
    }
    fn crl(&self, address: &str) -> Option<Vec<u8>> {
        self.0.crl(address).filter(|_| !address.ends_with("issuer"))
    }
}

/// An answer whose dates cannot be is no answer. The file is not taken, and
/// nobody is told that the certificate was revoked either.
#[test]
fn an_answer_with_impossible_dates_leaves_the_standing_unknown() {
    let world = World::new(Scheme::P256);
    let file = signed(&world);
    let responder = |from: i64, to: i64| {
        Draft {
            from,
            to,
            ..Draft::new("R", 4, vec![usage(SIGNS), purpose(false, &[ANSWERING])])
        }
        .mint(Scheme::P256, Some(&world.middle))
    };
    let far = NOW + 100 * DAY;
    let said = |from: i64, produced: i64, until: i64| Said {
        from,
        produced,
        until: Some(until),
        ..Said::good(NOW)
    };
    let usual = responder(NOW - YEAR, NOW + YEAR);
    let begins = NOW - YEAR;
    for (what, said, by, expected) in [
        ("as it should be", said(NOW, NOW, far), &usual, None),
        (
            "from before the certificate",
            said(begins - 10 * DAY, begins, NOW + 10 * DAY),
            &usual,
            Some(messages::REVOCATION_UNKNOWN),
        ),
        (
            "by a responder of the future",
            said(NOW, NOW + 150 * DAY, far),
            &responder(far, NOW + 200 * DAY),
            Some(messages::REVOCATION_UNKNOWN),
        ),
        (
            "by a responder that has ended",
            said(NOW - 150 * DAY, NOW - 150 * DAY, far),
            &responder(begins, NOW - 100 * DAY),
            Some(messages::REVOCATION_UNKNOWN),
        ),
        (
            "that ends before it begins",
            said(NOW, NOW, NOW - DAY),
            &usual,
            Some(messages::REVOCATION_UNKNOWN),
        ),
    ] {
        let network = Instead(&world, ocsp(&said, 3, &world.middle, by));
        assert_eq!(
            world
                .about(&file, NOW, |loaded| check_loaded(loaded, &network))
                .err(),
            expected,
            "{what}"
        );
    }
}

/// Without a trusted time nothing says that the signature came first, also
/// when the issuer names a later hour for a key that was stolen.
#[test]
fn a_stolen_key_counts_from_the_start_when_nothing_proves_the_time() {
    let world = World::new(Scheme::P256);
    let (plain, stamped) = (signed(&world), stamped(&world));
    let at = NOW + 60;
    for (reason, unproven) in [
        (Some(1), Err(messages::REVOKED)),
        (Some(2), Err(messages::REVOKED)),
        (None, Err(messages::REVOKED)),
        (Some(4), Ok(())),
    ] {
        let said = Said {
            revoked: Some((at, reason)),
            ..Said::good(NOW)
        };
        let network = Instead(&world, ocsp(&said, 3, &world.middle, &world.responder));
        let ask = |file: &[u8]| {
            world
                .about(file, NOW, |loaded| check_loaded(loaded, &network))
                .map(|_| ())
        };
        assert_eq!(ask(&plain), unproven, "{reason:?}");
        assert_eq!(ask(&stamped), Ok(()), "{reason:?}, after the stamp");
    }
}

/// Purposes that are not critical are a hint, but a certificate for a web
/// server and nothing else is no person's.
#[test]
fn a_hint_that_names_only_machines_is_taken() {
    let with = |purposes: &[&str]| {
        let world = with_signer(|draft| draft.extensions.push(purpose(false, purposes)));
        check(&world, &signed(&world), NOW).map(|_| ())
    };
    for purposes in [&[WEB_SERVER][..], &[STAMPING], &[ANSWERING, WEB_SERVER]] {
        assert_eq!(
            with(purposes),
            Err(messages::NOT_FOR_SIGNING),
            "{purposes:?}"
        );
    }
    with(&[WEB_SERVER, WEB_CLIENT]).expect("a person's too");
}

/// An issuer for people logging on is an issuer for people, and whether its
/// certificate insists on that changes nothing.
#[test]
fn an_issuers_purposes_are_read_one_way() {
    for critical in [false, true] {
        let with = |purposes: &[&str]| {
            let world = with_middle(|extensions| extensions.push(purpose(critical, purposes)));
            check(&world, &signed(&world), NOW).map(|_| ())
        };
        for purposes in [
            &[WEB_CLIENT][..],
            &[DOCUMENTS],
            &[MAIL, WEB_CLIENT],
            &[ANYTHING],
        ] {
            assert_eq!(with(purposes), Ok(()), "{purposes:?} {critical}");
        }
        for purposes in [&[WEB_SERVER][..], &[STAMPING], &[ANSWERING]] {
            assert_eq!(
                with(purposes),
                Err(messages::NOT_ON_THE_LIST),
                "{purposes:?} {critical}"
            );
        }
    }
}

/// Names an issuer may not write certificates for.
fn no_names(critical: bool, field: u8) -> Extension {
    let name = der::tlv(0x82, b"example.test");
    let subtrees = der::tlv(field, &der::sequence(&[&name]));
    ("2.5.29.30", critical, der::sequence(&[&subtrees]))
}

/// A rule we do not follow is said to be that, critical or not. The person
/// reads that the product cannot check it, and not that the issuer is unknown.
#[test]
fn a_chain_with_a_rule_we_cannot_check_says_so() {
    for critical in [true, false] {
        for field in [0xa0, 0xa1] {
            let world = with_middle(|extensions| extensions.push(no_names(critical, field)));
            assert_eq!(
                refused(&world),
                messages::NOT_CHECKED_YET,
                "{critical} {field}"
            );
        }
    }
    let policy = ("2.5.29.54", true, number(0));
    let world = with_middle(|extensions| extensions.push(policy));
    assert_eq!(refused(&world), messages::NOT_CHECKED_YET);
    let world = with_signer(|draft| draft.extensions.push(strange()));
    assert_eq!(refused(&world), messages::NOT_CHECKED_YET);
}

/// A key as other countries' cards have it: on another curve.
fn other_key(dotted: &str) -> Vec<u8> {
    let algorithm = if dotted.starts_with("1.3.101") {
        der::sequence(&[&name(dotted)])
    } else {
        der::sequence(&[&name("1.2.840.10045.2.1"), &name(dotted)])
    };
    der::sequence(&[&algorithm, &der::tlv(der::BITS, &[0; 67])])
}

#[test]
fn a_curve_we_do_not_know_is_not_called_unsafe() {
    // P-521, brainpoolP256r1, brainpoolP384r1, Ed25519.
    for curve in [
        "1.3.132.0.35",
        "1.3.36.3.3.2.8.1.1.7",
        "1.3.36.3.3.2.8.1.1.11",
        "1.3.101.112",
    ] {
        let signer = with_signer(|draft| draft.info = Some(other_key(curve)));
        assert_eq!(refused(&signer), messages::NOT_CHECKED_YET, "{curve}");
        let mut issuer = with_middle(|_| ());
        let draft = Draft {
            info: Some(other_key(curve)),
            ..Draft::new(
                "Test issuer",
                2,
                vec![authority(Some(0)), usage(ISSUES), asks_ocsp()],
            )
        };
        issuer.middle = draft.mint(Scheme::P256, Some(&issuer.root));
        issuer.signer = person("Ada", NAMED, 3).mint(Scheme::P256, Some(&issuer.middle));
        assert_eq!(refused(&issuer), messages::NOT_CHECKED_YET, "{curve} above");
    }
}

/// ETSI EN 319 412-1 writes whose number it is in front of it.
#[test]
fn a_persons_number_is_read_with_and_without_its_country() {
    let with = |written: &str, named: &str| {
        let world = with_signer(|draft| draft.subject = subject("Ada", Some(written)));
        let file = signed(&world);
        world.about(&file, NOW, |loaded| {
            check_loaded(
                &Loaded {
                    named: &[named],
                    ..*loaded
                },
                &world,
            )
            .map(|kept| kept.checked.national_id)
        })
    };
    for written in ["10000000146", "PNOTR-10000000146", "IDCTR-10000000146"] {
        for named in ["10000000146", "PNOTR-10000000146"] {
            assert_eq!(with(written, named), Ok(NAMED.to_string()), "{written}");
        }
    }
    for other in ["PNOEE-38001085718", "IDCDE-L01X00T47", "PNODE-10000000146"] {
        assert_eq!(with(other, other), Ok(other.to_string()));
        assert_eq!(with(other, NAMED), Err(messages::NOT_SIGNER), "{other}");
    }
    for wrong in ["PNOTR-100", "PASTR-10000000146", "pnotr-10000000146"] {
        assert_eq!(with(wrong, NAMED), Err(messages::NOT_SIGNER), "{wrong}");
    }
}
