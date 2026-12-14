//! The Ed25519 key this crate's tests sign a release with. The published package
//! leaves this file out.

use std::path::Path;

use crate::signature::{ReleaseKeys, Side};

// A key that exists only in this file: the test signs with the secret half
// and the plan checks with the public half, so the good path is proven
// against a real Minisign signature and no key of the product's is used
// (spec 147, task 5). Both crates that sign and hash are test-only: the
// binary links the verifier alone (ADR 0044).
const SEED: [u8; 32] = [7u8; 32];
const KEY_ID: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

pub(crate) fn sign(content: &[u8]) -> (String, String) {
    sign_with(&SEED, &KEY_ID, content)
}

/// A Minisign key pair grown from `seed` with the id `key_id` signs
/// `content`: `(public key file, signature file)`.
pub(crate) fn sign_with(seed: &[u8; 32], key_id: &[u8; 8], content: &[u8]) -> (String, String) {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use base64::Engine;
    use blake2::{Blake2b512, Digest};

    let key = Ed25519KeyPair::from_seed_unchecked(seed).expect("a test key");
    let mut public = vec![0x45, 0x64];
    public.extend_from_slice(key_id);
    public.extend_from_slice(key.public_key().as_ref());
    let public_line = base64::engine::general_purpose::STANDARD.encode(&public);

    let hash = Blake2b512::digest(content);
    let signature = key.sign(&hash);
    let mut boxed = vec![0x45, 0x44];
    boxed.extend_from_slice(key_id);
    boxed.extend_from_slice(signature.as_ref());
    let signature_line = base64::engine::general_purpose::STANDARD.encode(&boxed);

    let trusted = "timestamp:1700000000\tfile:release.json";
    let mut global = signature.as_ref().to_vec();
    global.extend_from_slice(trusted.as_bytes());
    let global = key.sign(&global);
    let global_line = base64::engine::general_purpose::STANDARD.encode(global.as_ref());

    (
        format!("untrusted comment: minisign public key\n{public_line}\n"),
        format!(
            "untrusted comment: signature from minisign secret key\n{signature_line}\n\
             trusted comment: {trusted}\n{global_line}\n"
        ),
    )
}

/// Both signatures of `content`, written beside `path` by the test keys
/// (Ed25519 here, ML-DSA-87 from [`crate::fake::MLDSA_TEST_SEED`]); the
/// keys that check them come back.
pub(crate) fn sign_beside(path: &Path, content: &[u8]) -> ReleaseKeys {
    std::fs::write(Side::Ed25519.path_beside(path), sign(content).1).expect("signature");
    std::fs::write(
        Side::MlDsa87.path_beside(path),
        crate::fake::mldsa_test_sign(&crate::fake::MLDSA_TEST_SEED, content),
    )
    .expect("ML-DSA signature");
    crate::fake::release_keys()
}
