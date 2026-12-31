//! The two halves of a signature, and the one half of a signature from before.
//!
//! A new signature is made with ECDSA over P-384 and with ML-DSA-65, over the
//! same bytes, and holds only when both hold. A key, a sealed private key and
//! a signature are each one line of text, one part an algorithm, in the order
//! the algorithm's name gives them:
//!
//! `ecdsa-p384-sha384:<base64> ml-dsa-65:<base64>`
//!
//! So a third algorithm is a new name and a longer line, and no new table.
//! Ed25519, which signed before, is read and checked here and never made.
//!
//! Measured on aws-lc-rs 1.19.0: `EcdsaKeyPair::generate`, `to_pkcs8v1`,
//! `PqdsaKeyPair::from_pkcs8` and `ML_DSA_65` are in its default build.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P384_SHA384_FIXED, ECDSA_P384_SHA384_FIXED_SIGNING, ED25519, EcdsaKeyPair, KeyPair,
    ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey, VerificationAlgorithm,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use xlarge_platform::error::{AppError, Result};

/// What a new signature is made with.
pub const TWO_WAYS: &str = "ecdsa-p384-sha384+ml-dsa-65";
/// What a signature that names no algorithm was made with.
pub const BEFORE: &str = "ed25519";

const ECDSA: &str = "ecdsa-p384-sha384";
const ML_DSA: &str = "ml-dsa-65";

/// A key as it is made: the public line, and the private line to be sealed.
pub(crate) struct Made {
    pub public: String,
    pub private: String,
}

fn not_signed<E>(_: E) -> AppError {
    AppError::internal("esign.not_signed")
}

fn line(parts: [(&str, &[u8]); 2]) -> String {
    parts
        .map(|(name, bytes)| format!("{name}:{}", STANDARD.encode(bytes)))
        .join(" ")
}

/// The bytes of each part, when the line has exactly these parts in this
/// order. A part missing, repeated, added or in the other's place is no line.
fn parts<const N: usize>(line: &str, names: [&str; N]) -> Option<[Vec<u8>; N]> {
    let found: Vec<Vec<u8>> = line
        .split(' ')
        .zip(names)
        .filter_map(|(part, name)| {
            let text = part.strip_prefix(name)?.strip_prefix(':')?;
            STANDARD.decode(text).ok()
        })
        .collect();
    (line.split(' ').count() == N)
        .then(|| found.try_into().ok())
        .flatten()
}

/// A fresh key, both halves.
pub(crate) fn make() -> Result<Made> {
    let ecdsa = EcdsaKeyPair::generate(&ECDSA_P384_SHA384_FIXED_SIGNING).map_err(not_signed)?;
    let ml_dsa = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).map_err(not_signed)?;
    Ok(Made {
        public: line([
            (ECDSA, ecdsa.public_key().as_ref()),
            (ML_DSA, ml_dsa.public_key().as_ref()),
        ]),
        private: line([
            (ECDSA, ecdsa.to_pkcs8v1().map_err(not_signed)?.as_ref()),
            (ML_DSA, ml_dsa.to_pkcs8v1().map_err(not_signed)?.as_ref()),
        ]),
    })
}

/// Sign with both halves of an opened private key.
pub(crate) fn sign(private: &[u8], message: &[u8]) -> Result<String> {
    let private = std::str::from_utf8(private).map_err(not_signed)?;
    let [ecdsa, ml_dsa] = parts(private, [ECDSA, ML_DSA]).ok_or_else(|| not_signed(()))?;
    let ecdsa = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &ecdsa)
        .map_err(not_signed)?
        .sign(&SystemRandom::new(), message)
        .map_err(not_signed)?;
    let pair = PqdsaKeyPair::from_pkcs8(&ML_DSA_65_SIGNING, &ml_dsa).map_err(not_signed)?;
    let mut ml_dsa = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let length = pair.sign(message, &mut ml_dsa).map_err(not_signed)?;
    ml_dsa.truncate(length);
    Ok(line([(ECDSA, ecdsa.as_ref()), (ML_DSA, &ml_dsa)]))
}

/// Whether every half of this signature holds over these bytes. An algorithm
/// this build does not know holds nothing.
pub(crate) fn hold(algorithm: &str, public: &str, signature: &str, message: &[u8]) -> bool {
    let holds = |by: &'static dyn VerificationAlgorithm, key: &[u8], sig: &[u8]| {
        UnparsedPublicKey::new(by, key).verify(message, sig).is_ok()
    };
    match algorithm {
        BEFORE => match (STANDARD.decode(public), STANDARD.decode(signature)) {
            (Ok(key), Ok(sig)) => holds(&ED25519, &key, &sig),
            _ => false,
        },
        TWO_WAYS => {
            let names = [ECDSA, ML_DSA];
            let (Some([key_a, key_b]), Some([sig_a, sig_b])) =
                (parts(public, names), parts(signature, names))
            else {
                return false;
            };
            holds(&ECDSA_P384_SHA384_FIXED, &key_a, &sig_a) && holds(&ML_DSA_65, &key_b, &sig_b)
        }
        _ => false,
    }
}

/// An Ed25519 public key occupies 32 bytes.
pub(crate) fn old_public_key(public: &str) -> bool {
    STANDARD.decode(public).is_ok_and(|bytes| bytes.len() == 32)
}

/// Whether this has the shape of a signature from before: 64 bytes in base64.
/// A two-way one with its names taken off does not.
pub(crate) fn is_from_before(signature: &str) -> bool {
    STANDARD
        .decode(signature)
        .is_ok_and(|bytes| bytes.len() == 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half(line: &str, at: usize) -> &str {
        line.split(' ').nth(at).expect("two halves")
    }

    /// Each half is needed: forged, missing, swapped, doubled or of another
    /// key, the other half alone holds nothing.
    #[test]
    fn a_signature_holds_only_when_both_halves_do() {
        let (key, other) = (make().expect("a key"), make().expect("another"));
        let message = b"pH 7.1";
        let good = sign(key.private.as_bytes(), message).expect("signed");
        let foreign = sign(other.private.as_bytes(), message).expect("signed");
        let elsewhere = sign(key.private.as_bytes(), b"pH 7.2").expect("signed");
        let holds = |signature: &str| hold(TWO_WAYS, &key.public, signature, message);
        assert!(holds(&good));
        let (a, b) = (half(&good, 0), half(&good, 1));
        for forged in [
            format!("{} {b}", half(&foreign, 0)),
            format!("{a} {}", half(&foreign, 1)),
            format!("{} {b}", half(&elsewhere, 0)),
            format!("{a} {}", half(&elsewhere, 1)),
            foreign.clone(),
            elsewhere.clone(),
            a.to_string(),
            b.to_string(),
            format!("{b} {a}"),
            format!("{a} {a}"),
            format!("{good} {b}"),
            format!("{a}  {b}"),
            String::new(),
        ] {
            assert!(!holds(&forged), "{forged}");
        }
        for algorithm in [BEFORE, ECDSA, ML_DSA, "ml-dsa-65+ecdsa-p384-sha384", ""] {
            assert!(!hold(algorithm, &key.public, &good, message), "{algorithm}");
            assert!(!hold(algorithm, half(&key.public, 0), a, message));
            assert!(!hold(algorithm, half(&key.public, 1), b, message));
        }
        assert!(!hold(TWO_WAYS, &other.public, &good, message));
    }

    /// A key and a signature of the version before, as it wrote them.
    #[test]
    fn a_signature_from_before_is_checked_as_it_was() {
        const PUBLIC: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
        const SIGNATURE: &str = "oFrZjTyAxb9qMBIesbx0fChie7vUC33Cq+j4EyUzA/uxmpxOqVtWuIDGd0amuRFP5iRPqfyD7eU27Zg9HhX2Dw==";
        assert!(is_from_before(SIGNATURE));
        assert!(hold(BEFORE, PUBLIC, SIGNATURE, b"pH 7.1"));
        assert!(!hold(BEFORE, PUBLIC, SIGNATURE, b"pH 7.2"));
        assert!(!hold(TWO_WAYS, PUBLIC, SIGNATURE, b"pH 7.1"));
    }

    /// The room a key and a signature take, which the columns must hold.
    #[test]
    fn a_key_and_a_signature_are_as_long_as_the_columns_were_made_for() {
        let key = make().expect("a key");
        let signature = sign(key.private.as_bytes(), b"pH 7.1").expect("signed");
        let bytes = |line: &str| {
            parts(line, [ECDSA, ML_DSA])
                .expect("two parts")
                .map(|part| part.len())
        };
        assert_eq!(bytes(&key.public), [97, 1952]);
        assert_eq!(bytes(&signature), [96, 3309]);
        assert_eq!(signature.len(), 4569);
        assert_eq!(key.public.len(), 2765);
    }

    /// What one signature costs, printed: `just test-release
    /// xlarge-module-esign "what_a_signature_costs -- --ignored --nocapture"`.
    #[test]
    #[ignore = "a measurement"]
    fn what_a_signature_costs() {
        const TIMES: u32 = 200;
        let each = |name: &str, run: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            (0..TIMES).for_each(|_| run());
            println!("{name}: {:?}", start.elapsed() / TIMES);
        };
        let key = make().expect("a key");
        let signature = sign(key.private.as_bytes(), b"pH 7.1").expect("signed");
        each("make a key", &mut || drop(make()));
        each("sign", &mut || {
            drop(sign(key.private.as_bytes(), b"pH 7.1"));
        });
        each("check", &mut || {
            assert!(hold(TWO_WAYS, &key.public, &signature, b"pH 7.1"));
        });
    }
}

#[cfg(test)]
mod refused;
