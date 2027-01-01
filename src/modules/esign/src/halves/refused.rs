//! What `hold` refuses, each beside what it accepts. Whatever a line of text
//! is, the answer is yes or no: it neither stops the program nor keeps it busy.

use std::time::{Duration, Instant};

use aws_lc_rs::signature::Ed25519KeyPair;

use super::*;

const MESSAGE: &[u8] = b"pH 7.1";
/// The order of P-384: `r` and `s` are at least one and below it.
const ORDER: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf\
                     581a0db248b0a77aecec196accc52973";
/// The order of Ed25519's group, the lowest byte first as a signature has it.
const ED25519_ORDER: &str = "edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010";
/// Far above what any check takes, and far below what a person calls stuck.
const TOO_LONG: Duration = Duration::from_secs(20);

/// A key, and its signature of `MESSAGE` in two halves.
struct Signed {
    key: Made,
    whole: String,
    ecdsa: Vec<u8>,
    ml_dsa: Vec<u8>,
}

fn signed() -> Signed {
    let key = make().expect("a key");
    let whole = sign(key.private.as_bytes(), MESSAGE).expect("signed");
    let [ecdsa, ml_dsa] = parts(&whole, [ECDSA, ML_DSA]).expect("two halves");
    Signed {
        key,
        whole,
        ecdsa,
        ml_dsa,
    }
}

impl Signed {
    fn holds(&self, signature: &str) -> bool {
        in_time(|| hold(TWO_WAYS, &self.key.public, signature, MESSAGE))
    }

    /// The same signature with other bytes for its ECDSA half.
    fn with_ecdsa(&self, bytes: &[u8]) -> String {
        line([(ECDSA, bytes), (ML_DSA, &self.ml_dsa)])
    }

    fn with_ml_dsa(&self, bytes: &[u8]) -> String {
        line([(ECDSA, &self.ecdsa), (ML_DSA, bytes)])
    }
}

fn in_time(asked: impl FnOnce() -> bool) -> bool {
    let start = Instant::now();
    let answer = asked();
    assert!(start.elapsed() < TOO_LONG, "{:?}", start.elapsed());
    answer
}

fn halves(line: &str) -> [&str; 2] {
    let (a, b) = line.split_once(' ').expect("two halves");
    [a, b]
}

fn order() -> Vec<u8> {
    hex::decode(ORDER).expect("hex")
}

/// `a - b`, or `a + b` when `add`, the highest byte first, and what is carried.
fn sum(a: &[u8], b: &[u8], add: bool) -> (Vec<u8>, bool) {
    let mut out = vec![0; a.len()];
    let mut carry = 0_i32;
    for at in (0..a.len()).rev() {
        let other = i32::from(b[at]);
        let value = i32::from(a[at]) + carry + if add { other } else { -other };
        out[at] = u8::try_from(value.rem_euclid(256)).expect("a byte");
        carry = value.div_euclid(256);
    }
    (out, carry != 0)
}

/// An Ed25519 key and its signature of `MESSAGE`, as they were made before.
fn from_before() -> (String, Vec<u8>) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).expect("a seed");
    (
        STANDARD.encode(pair.public_key().as_ref()),
        pair.sign(MESSAGE).as_ref().to_vec(),
    )
}

#[test]
fn a_public_key_put_together_from_two_keys_checks_neither_ones_signature() {
    let (one, two) = (signed(), signed());
    let ([one_a, one_b], [two_a, two_b]) = (halves(&one.key.public), halves(&two.key.public));
    assert!(one.holds(&one.whole) && two.holds(&two.whole));
    for public in [format!("{one_a} {two_b}"), format!("{two_a} {one_b}")] {
        for signature in [&one.whole, &two.whole] {
            assert!(!hold(TWO_WAYS, &public, signature, MESSAGE));
        }
    }
    for public in [
        String::new(),
        one_a.to_owned(),
        one_b.to_owned(),
        format!("{one_b} {one_a}"),
        format!("{one_a} {one_a}"),
        format!("{one_a} {one_b} {one_b}"),
        format!("{ECDSA}: {one_b}"),
        format!("{one_a} {ML_DSA}:"),
    ] {
        assert!(!hold(TWO_WAYS, &public, &one.whole, MESSAGE), "{public}");
    }
}

#[test]
fn an_empty_half_or_one_in_the_others_name_is_refused() {
    let good = signed();
    assert!(good.holds(&good.whole));
    let [a, b] = halves(&good.whole);
    for signature in [
        good.with_ecdsa(&[]),
        good.with_ml_dsa(&[]),
        format!("{ECDSA}: {ML_DSA}:"),
        format!("{ECDSA} {ML_DSA}"),
        format!(" {b}"),
        format!("{a} "),
        " ".to_owned(),
        // The right bytes, each under the other's name.
        line([(ECDSA, &good.ml_dsa), (ML_DSA, &good.ecdsa)]),
        line([(ML_DSA, &good.ecdsa), (ECDSA, &good.ml_dsa)]),
        // Each half twice, in every arrangement that has room for one more.
        format!("{a} {a} {b}"),
        format!("{a} {b} {b}"),
        format!("{a} {b} {a}"),
        format!("{} {}", good.whole, good.whole),
        // The name in other letters, or longer.
        good.whole.replacen("ecdsa", "ECDSA", 1),
        good.whole.replacen("ml-dsa-65", "ml-dsa-87", 1),
        good.whole.replacen(ECDSA, "ecdsa-p384-sha384x", 1),
        good.whole.replacen(':', "::", 1),
    ] {
        assert!(!good.holds(&signature), "{signature}");
    }
}

#[test]
fn the_name_of_the_algorithm_is_taken_as_it_is_written() {
    let new = signed();
    let (public, old) = from_before();
    let old = STANDARD.encode(old);
    assert!(new.holds(&new.whole));
    assert!(hold(BEFORE, &public, &old, MESSAGE));

    let [key_a, key_b] = parts(&new.key.public, [ECDSA, ML_DSA]).expect("two halves");
    let bare = |bytes: &[u8]| STANDARD.encode(bytes);
    // A signature made two ways, whole or one half of it, called an old one.
    for (key, signature) in [
        (new.key.public.clone(), new.whole.clone()),
        (public.clone(), new.whole.clone()),
        (bare(&key_a), bare(&new.ecdsa)),
        (bare(&key_b), bare(&new.ml_dsa)),
        (public.clone(), bare(&new.ecdsa)),
        (public.clone(), bare(&new.ecdsa[..64])),
        (bare(&key_a[1..33]), bare(&new.ecdsa[..64])),
    ] {
        assert!(!hold(BEFORE, &key, &signature, MESSAGE), "{signature}");
    }
    // And an old one called two-way, bare or dressed as one.
    let dressed = format!("{ECDSA}:{old} {ML_DSA}:{old}");
    let dressed_key = format!("{ECDSA}:{public} {ML_DSA}:{public}");
    for (key, signature) in [
        (&public, &old),
        (&new.key.public, &old),
        (&dressed_key, &dressed),
        (&new.key.public, &dressed),
    ] {
        assert!(!hold(TWO_WAYS, key, signature, MESSAGE), "{signature}");
    }
    for name in [
        "",
        " ",
        "none",
        "Ed25519",
        "ed25519 ",
        "ed25519\0",
        "ecdsa-p384-sha384+ml-dsa-65 ",
        "ECDSA-P384-SHA384+ML-DSA-65",
        "ecdsa-p384-sha384+ml-dsa-65+ed25519",
        "ecdsa-p384-sha384",
        "ml-dsa-65",
    ] {
        assert!(
            !hold(name, &new.key.public, &new.whole, MESSAGE),
            "{name:?}"
        );
        assert!(!hold(name, &public, &old, MESSAGE), "{name:?}");
    }
}

#[test]
fn a_number_of_the_ecdsa_half_that_is_zero_or_too_large_is_refused() {
    let good = signed();
    assert!(good.holds(&good.with_ecdsa(&good.ecdsa)));
    let (r, s) = good.ecdsa.split_at(48);
    let (zero, order, most) = (vec![0; 48], order(), vec![0xff; 48]);
    let mut one = zero.clone();
    one[47] = 1;
    let (above, _) = sum(&order, &one, true);
    for bad in [&zero, &order, &above, &most] {
        for pair in [[bad, s], [r, bad], [bad, bad]] {
            assert!(!good.holds(&good.with_ecdsa(&pair.concat())), "{pair:?}");
        }
    }
    assert!(!good.holds(&good.with_ecdsa(&[s, r].concat())));
}

/// `(r, n - s)` holds wherever `(r, s)` does, which is so of ECDSA itself. So
/// the text of a signature is not the only one there is for its document.
#[test]
fn the_other_ecdsa_value_holds_for_the_same_document_and_no_other() {
    let good = signed();
    let (r, s) = good.ecdsa.split_at(48);
    let (other, below) = sum(&order(), s, false);
    assert!(!below && other != s);
    let twin = good.with_ecdsa(&[r, &other].concat());
    assert_ne!(twin, good.whole);
    assert!(good.holds(&twin));
    assert!(!hold(TWO_WAYS, &good.key.public, &twin, b"pH 7.2"));
    assert!(!hold(TWO_WAYS, &signed().key.public, &twin, MESSAGE));
}

/// Ed25519 has one value and no other: `s` plus the order is refused.
#[test]
fn a_signature_from_before_has_no_second_value_and_no_other_length() {
    let (public, good) = from_before();
    let holds = |bytes: &[u8]| hold(BEFORE, &public, &STANDARD.encode(bytes), MESSAGE);
    assert!(holds(&good));
    let mut s: Vec<u8> = good[32..].to_vec();
    s.reverse();
    let mut order = hex::decode(ED25519_ORDER).expect("hex");
    order.reverse();
    let (mut second, over) = sum(&s, &order, true);
    assert!(!over, "it fits in its place");
    second.reverse();
    assert!(!holds(&[&good[..32], &second].concat()));
    assert!(!holds(&[&good[..32], &[0; 32]].concat()));
    assert!(!holds(&[&good[..], &[0]].concat()));
    assert!(!holds(&good[..63]));
    assert!(!holds(&[]));
    assert!(!holds(&[0; 64]));
}

#[test]
fn a_half_with_bytes_added_taken_or_in_another_form_is_refused() {
    let good = signed();
    assert!(good.holds(&good.whole));
    let der = {
        // The same two numbers as ASN.1 writes them.
        let number = |bytes: &[u8]| {
            let mut value: Vec<u8> = bytes.iter().copied().skip_while(|b| *b == 0).collect();
            if value.first().is_some_and(|b| *b > 0x7f) {
                value.insert(0, 0);
            }
            let length = u8::try_from(value.len()).expect("short");
            [vec![2, length], value].concat()
        };
        let both = [number(&good.ecdsa[..48]), number(&good.ecdsa[48..])].concat();
        let length = u8::try_from(both.len()).expect("short");
        [vec![0x30, length], both].concat()
    };
    for bytes in [
        [&good.ecdsa[..], &[0]].concat(),
        [&[0], &good.ecdsa[..]].concat(),
        [&good.ecdsa[..], &good.ecdsa[..]].concat(),
        good.ecdsa[..95].to_vec(),
        good.ecdsa[1..].to_vec(),
        good.ecdsa[..48].to_vec(),
        // Each number one byte wider: the same values.
        [&[0], &good.ecdsa[..48], &[0], &good.ecdsa[48..]].concat(),
        der,
    ] {
        assert!(!good.holds(&good.with_ecdsa(&bytes)), "{}", bytes.len());
    }
    let length = good.ml_dsa.len();
    for bytes in [
        [&good.ml_dsa[..], &[0]].concat(),
        [&[0], &good.ml_dsa[..]].concat(),
        [&good.ml_dsa[..], &good.ml_dsa[..]].concat(),
        good.ml_dsa[..length - 1].to_vec(),
        good.ml_dsa[1..].to_vec(),
        vec![0; length],
        vec![0xff; length],
    ] {
        assert!(!good.holds(&good.with_ml_dsa(&bytes)), "{}", bytes.len());
    }
}

#[test]
fn no_byte_of_either_half_can_be_changed() {
    let good = signed();
    assert!(good.holds(&good.whole));
    for at in 0..good.ecdsa.len() {
        let mut bytes = good.ecdsa.clone();
        bytes[at] ^= 1;
        assert!(!good.holds(&good.with_ecdsa(&bytes)), "ECDSA {at}");
    }
    for at in 0..good.ml_dsa.len() {
        let mut bytes = good.ml_dsa.clone();
        bytes[at] ^= 1;
        assert!(!good.holds(&good.with_ml_dsa(&bytes)), "ML-DSA {at}");
    }
}

/// The same bytes written in base64 another way.
#[test]
fn base64_is_read_in_one_spelling() {
    let good = signed();
    assert!(good.holds(&good.whole));
    let mut spellings = Vec::new();
    // A blank of any kind at the start, inside and at the end of each half.
    for blank in [" ", "\n", "\r\n", "\t", "\0", "\u{a0}", "\u{200b}"] {
        for at in [
            0,
            ECDSA.len() + 1,
            ECDSA.len() + 9,
            good.whole.find(' ').expect("a blank"),
            good.whole.len() - 3,
            good.whole.len(),
        ] {
            let mut text = good.whole.clone();
            text.insert_str(at, blank);
            spellings.push(text);
        }
    }
    spellings.push(good.whole.replace(' ', "\n"));
    spellings.push(good.whole.replace(' ', "\u{a0}"));
    // Neither half needs padding, and none may be added.
    for more in ["=", "==", "===", "====", "A", "AA==", "AAA=", "AAAA"] {
        spellings.push(format!("{}{more}", good.whole));
        spellings.push(good.whole.replacen(' ', &format!("{more} "), 1));
    }
    if good.whole.contains(['+', '/']) {
        let [a, b] = halves(&good.whole);
        let web = |half: &str| half.replace('+', "-").replace('/', "_");
        spellings.push(format!("{} {}", web(a), web(b)));
    }
    for text in spellings {
        assert!(!good.holds(&text), "{text:?}");
    }

    // The last letter before the padding has bits that say nothing: set, the
    // decoded bytes would be the same. A key's halves end so, and an old
    // signature.
    let bits = |text: &str| {
        let (body, padding) = text.split_at(text.trim_end_matches('=').len());
        let (rest, last) = body.split_at(body.len() - 1);
        const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let at = LETTERS.find(last).expect("a letter");
        format!("{rest}{}{padding}", &LETTERS[at + 1..at + 2])
    };
    let unpadded = |text: &str| text.trim_end_matches('=').to_owned();
    let public = &good.key.public;
    let [a, b] = halves(public);
    assert!(a.ends_with("==") && b.ends_with('='));
    for other in [
        format!("{} {b}", bits(a)),
        format!("{a} {}", bits(b)),
        format!("{} {b}", unpadded(a)),
        format!("{a} {}", unpadded(b)),
        format!("{a}= {b}"),
    ] {
        assert_ne!(&other, public);
        assert!(!hold(TWO_WAYS, &other, &good.whole, MESSAGE), "{other}");
    }

    let (key, old) = from_before();
    let old = STANDARD.encode(old);
    assert!(hold(BEFORE, &key, &old, MESSAGE) && is_from_before(&old));
    for other in [
        bits(&old),
        unpadded(&old),
        format!("{old}="),
        format!(" {old}"),
        format!("{old}\n"),
        format!("{}\n{}", &old[..64], &old[64..]),
    ] {
        assert!(!hold(BEFORE, &key, &other, MESSAGE), "{other:?}");
        assert!(!is_from_before(&other), "{other:?}");
    }
    assert!(!hold(BEFORE, &bits(&key), &old, MESSAGE));
    assert!(!hold(BEFORE, &unpadded(&key), &old, MESSAGE));
}

#[test]
fn a_very_long_or_odd_line_is_answered_in_time() {
    const MANY: usize = 20_000_000;
    let good = signed();
    let (old_key, _) = from_before();
    let [a, b] = halves(&good.whole);
    let odd = [
        "A".repeat(MANY),
        " ".repeat(MANY),
        ":".repeat(MANY),
        "=".repeat(MANY),
        good.whole.clone() + &" ".repeat(MANY),
        good.whole.clone() + &"A".repeat(MANY),
        format!("{ECDSA}:{} {b}", "A".repeat(MANY)),
        format!("{a} {ML_DSA}:{}", "A".repeat(MANY)),
        format!("{a} ").repeat(MANY / 200),
        "\u{1F58B}".repeat(MANY / 4),
        "\0".repeat(64),
        format!("{ECDSA}:\u{1F58B} {ML_DSA}:\u{e9}"),
        "\u{feff}".to_owned() + &good.whole,
        "{\"sig\":null}".to_owned(),
    ];
    for text in &odd {
        let start: String = text.chars().take(40).collect();
        assert!(!good.holds(text), "{start:?}");
        for (name, key) in [(TWO_WAYS, text), (BEFORE, text), (BEFORE, &old_key)] {
            assert!(!in_time(|| hold(name, key, text, MESSAGE)), "{start:?}");
        }
        assert!(!in_time(|| hold(
            text,
            &good.key.public,
            &good.whole,
            MESSAGE
        )));
        assert!(!in_time(|| is_from_before(text)), "{start:?}");
    }
    // A long document and an empty one are documents like any other.
    for document in [vec![b'x'; MANY], Vec::new()] {
        let signature = sign(good.key.private.as_bytes(), &document).expect("signed");
        let check = |over: &[u8]| in_time(|| hold(TWO_WAYS, &good.key.public, &signature, over));
        assert!(check(&document));
        assert!(!check(&[&document[..], b"x"].concat()));
    }
    assert!(good.holds(&good.whole));
}
