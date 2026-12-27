use super::*;
use crate::certificate::chain;
use crate::der::sequence;
use crate::evidence::Role;
use crate::messages;
use crate::mint::*;

const MESSAGE: &[u8] = b"the bytes of a report";

fn holder(scheme: Scheme) -> Holder {
    person("Ada", NAMED, 3).mint(scheme, None)
}

fn sign(holder: &Holder, style: &Style) -> Vec<u8> {
    cms(holder, &[], MESSAGE, false, style, |_| None)
}

fn read(bytes: &[u8]) -> Result<Signed, Flaw> {
    check(bytes, Content::Outside(&|hash| hash.of(MESSAGE)))
}

#[test]
fn every_algorithm_of_the_list_is_checked() {
    for scheme in EVERY_SCHEME {
        let holder = holder(scheme);
        let bytes = sign(&holder, &Style::default());
        let signed = read(&bytes).expect("a good signature");
        assert_eq!(signed.signer.der, holder.der, "{scheme:?}");
        assert_eq!(signed.signer.national_id.as_deref(), Some(NAMED));
        assert_eq!(
            check(&bytes, Content::Outside(&|hash| hash.of(b"other bytes"))).err(),
            Some(Flaw::Wrong)
        );
        // The last bytes are the signature value.
        let mut other = bytes.clone();
        let last = other.len() - 1;
        other[last] ^= 1;
        assert_eq!(read(&other).err(), Some(Flaw::Wrong), "{scheme:?}");
    }
}

#[test]
fn sha1_short_keys_and_other_algorithms_are_weak() {
    let rsa = holder(Scheme::Pkcs1(Hash::Sha256));
    let named = |dotted| Some(sequence(&[&name(dotted), &[der::NULL, 0]]));
    let styles = [
        (
            "the digest",
            Style {
                sha1: true,
                ..Style::default()
            },
        ),
        (
            "the certificate's name",
            Style {
                named_by_sha1: true,
                ..Style::default()
            },
        ),
        (
            "sha1WithRSA",
            Style {
                algorithm: named("1.2.840.113549.1.1.5"),
                ..Style::default()
            },
        ),
        (
            "another hash than the digest",
            Style {
                algorithm: named("1.2.840.113549.1.1.13"),
                ..Style::default()
            },
        ),
        (
            "PSS with its SHA-1 defaults",
            Style {
                algorithm: named("1.2.840.113549.1.1.10"),
                ..Style::default()
            },
        ),
        (
            "PSS with a short salt",
            Style {
                algorithm: Some(pss_algorithm(Hash::Sha256, 20)),
                ..Style::default()
            },
        ),
        (
            "an unknown algorithm",
            Style {
                algorithm: named("1.2.3.4"),
                ..Style::default()
            },
        ),
        (
            "a curve's algorithm on another key",
            Style {
                algorithm: Some(sequence(&[&name("1.2.840.10045.4.3.2")])),
                ..Style::default()
            },
        ),
    ];
    for (what, style) in styles {
        assert_eq!(read(&sign(&rsa, &style)).err(), Some(Flaw::Weak), "{what}");
    }

    let short_key = sequence(&[&tlv_integer(&[0x7f; 128]), &tlv_integer(&[1, 0, 1])]);
    let info = sequence(&[
        &sequence(&[&name("1.2.840.113549.1.1.1"), &[der::NULL, 0]]),
        &der::tlv(der::BITS, &[&[0], &short_key[..]].concat()),
    ]);
    let short = Draft {
        info: Some(info),
        ..person("Ada", NAMED, 3)
    }
    .mint(rsa.key.scheme, None);
    assert_eq!(
        read(&sign(&short, &Style::default())).err(),
        Some(Flaw::Weak)
    );

    // The key named alone takes its hash from the digest algorithm.
    let plain = Style {
        algorithm: named("1.2.840.113549.1.1.1"),
        ..Style::default()
    };
    read(&sign(&rsa, &plain)).expect("the common way to write it");
}

fn tlv_integer(body: &[u8]) -> Vec<u8> {
    der::tlv(der::INTEGER, body)
}

#[test]
fn the_signing_certificate_has_to_be_named() {
    let ada = holder(Scheme::P256);
    let other = holder(Scheme::P256);
    let unnamed = Style {
        unnamed: true,
        ..Style::default()
    };
    assert_eq!(read(&sign(&ada, &unnamed)).err(), Some(Flaw::Unnamed));
    let swapped = Style {
        names: Some(other.der.clone()),
        ..Style::default()
    };
    assert_eq!(read(&sign(&ada, &swapped)).err(), Some(Flaw::Wrong));
}

#[test]
fn only_one_whole_signature_is_read() {
    let ada = holder(Scheme::P384);
    let good = sign(&ada, &Style::default());
    let open = Style {
        open: true,
        ..Style::default()
    };
    read(&sign(&ada, &open)).expect("open lengths are closed");
    read(&[&good[..], &[0; 40]].concat()).expect("padding");
    for bytes in [
        [&good[..], b"x"].concat(),
        sign(
            &ada,
            &Style {
                twice: true,
                ..Style::default()
            },
        ),
        Vec::new(),
        vec![0; 40],
        cms(&ada, &[], MESSAGE, true, &Style::default(), |_| None),
    ] {
        assert_eq!(read(&bytes).err(), Some(Flaw::Unreadable));
    }
    for end in 0..good.len() {
        assert!(read(&good[..end]).is_err());
    }
    for at in 0..good.len() {
        for flip in [1u8, 0x80, 0xff] {
            let mut other = good.clone();
            other[at] ^= flip;
            let _ = read(&other);
        }
    }
}

struct Line {
    root: Holder,
    middle: Holder,
    leaf: Holder,
}

fn line(root: Draft, middle: Draft, leaf: Draft) -> Line {
    let root = root.mint(Scheme::P384, None);
    let middle = middle.mint(Scheme::Pss(Hash::Sha256), Some(&root));
    let leaf = leaf.mint(Scheme::P256, Some(&middle));
    Line { root, middle, leaf }
}

fn drafts() -> (Draft, Draft, Draft) {
    (
        Draft::new("Root", 1, vec![authority(None), usage(ISSUES)]),
        Draft::new("Issuer", 2, vec![authority(Some(0)), usage(ISSUES)]),
        person("Ada", NAMED, 3),
    )
}

fn climb(line: &Line, at: i64) -> Result<usize, &'static str> {
    let read = |holder: &Holder| Certificate::read(&holder.der).expect("reads");
    chain(
        &read(&line.leaf),
        &[read(&line.middle)],
        &[read(&line.root)],
        at,
        Role::Signer,
    )
    .map(|path| path.len())
}

#[test]
fn the_chain_climbs_through_an_intermediate_to_a_listed_root() {
    let (root, middle, leaf) = drafts();
    let good = line(root, middle, leaf);
    assert_eq!(climb(&good, NOW), Ok(3));
    let read = |holder: &Holder| Certificate::read(&holder.der).expect("reads");
    let leaf = read(&good.leaf);
    assert_eq!(
        chain(&leaf, &[], &[read(&good.root)], NOW, Role::Signer),
        Err(messages::NOT_ON_THE_LIST),
        "the intermediate is missing"
    );
    assert_eq!(
        chain(
            &leaf,
            &[read(&good.middle), read(&good.root)],
            &[],
            NOW,
            Role::Signer
        ),
        Err(messages::NOT_ON_THE_LIST),
        "a root in the file is not a listed root"
    );
    for at in [NOW - 2 * YEAR, NOW + 3 * YEAR] {
        assert_eq!(climb(&good, at), Err(messages::OUTSIDE_DATES));
    }
}

#[test]
fn a_link_that_may_not_issue_breaks_the_chain() {
    let with = |change: &dyn Fn(&mut (Draft, Draft, Draft))| {
        let mut parts = drafts();
        change(&mut parts);
        climb(&line(parts.0, parts.1, parts.2), NOW)
    };
    let missing = Err(messages::NOT_ON_THE_LIST);
    assert_eq!(
        with(&|parts| parts.1.extensions = vec![usage(ISSUES)]),
        missing,
        "not an authority"
    );
    assert_eq!(
        with(&|parts| parts.1.extensions[1] = usage(SIGNS)),
        missing,
        "may not sign certificates"
    );
    assert_eq!(
        with(&|parts| parts.0.extensions[0] = authority(Some(0))),
        missing,
        "too long a path"
    );
    let unknown = ("1.2.3.4", true, vec![5, 0]);
    assert_eq!(
        with(&|parts| parts.1.extensions.push(unknown.clone())),
        Err(messages::NOT_CHECKED_YET),
        "an unknown rule"
    );
    assert_eq!(
        with(&|parts| parts.1.to = NOW - DAY),
        Err(messages::OUTSIDE_DATES)
    );
    let sha1 = sequence(&[&name("1.2.840.10045.4.1")]);
    assert_eq!(
        with(&|parts| parts.1.algorithm = Some(sha1.clone())),
        Err(messages::WEAK)
    );
}

#[test]
fn a_certificate_for_seals_is_not_qualified_for_signatures() {
    let read = |extension| {
        let draft = Draft::new("Ada", 3, vec![extension]);
        Certificate::read(&draft.mint(Scheme::P256, None).der).expect("reads")
    };
    assert!(read(qualified(FOR_SIGNATURES)).qualified);
    assert!(!read(qualified(FOR_SEALS)).qualified);
    // The words alone, outside a statement, say nothing.
    let quoted = (
        "1.3.6.1.5.5.7.1.3",
        false,
        sequence(&[&sequence(&[&name("1.2.3"), &name("0.4.0.1862.1.1")])]),
    );
    assert!(!read(quoted).qualified);
}
