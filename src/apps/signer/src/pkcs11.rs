//! PKCS#11 to the card. The private key stays on the device.

use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Mutex;

use cryptoki::context::{CInitializeArgs, CInitializeFlags, Pkcs11};
use cryptoki::mechanism::Mechanism;
use cryptoki::object::{
    Attribute, AttributeType, CertificateType, KeyType, ObjectClass, ObjectHandle,
};
use cryptoki::session::{Session, UserType};
use cryptoki::types::AuthPin;

use crate::{Digest, Error};

/// SHA-256 DigestInfo prefix (RFC 8017 §9.2, DER). An RSA card is given a
/// digest, so PKCS#11 `CKM_SHA256_RSA_PKCS` would hash again.
const SHA256_DIGEST_INFO: &[u8] = &[
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// prime256v1 (1.2.840.10045.3.1.7), DER. The PDF check verifies P-256.
const P256_OID: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

/// Something that can sign a digest without exposing the private key.
pub trait Card: Send + Sync {
    /// Sign `digest`. The private key does not appear in the result.
    fn sign_digest(&self, digest: &Digest) -> Result<Vec<u8>, Error>;

    /// The certificate the page sends with the digest request. The private
    /// key is not part of it.
    fn certificate(&self) -> Result<Vec<u8>, Error>;
}

/// A stand-in used when the test is not talking to a card.
pub struct FakeCard {
    signed: Mutex<Vec<[u8; 32]>>,
}

impl FakeCard {
    /// An empty stand-in.
    pub fn new() -> Self {
        Self {
            signed: Mutex::new(Vec::new()),
        }
    }

    /// Digests this stand-in was asked to sign, in order.
    pub fn signed(&self) -> Vec<[u8; 32]> {
        self.signed.lock().expect("the fake-card lock").clone()
    }
}

impl Default for FakeCard {
    fn default() -> Self {
        Self::new()
    }
}

impl Card for FakeCard {
    fn sign_digest(&self, digest: &Digest) -> Result<Vec<u8>, Error> {
        self.signed
            .lock()
            .expect("the fake-card lock")
            .push(digest.0);
        let mut out = b"fake-sig:".to_vec();
        out.extend_from_slice(&digest.0);
        Ok(out)
    }

    fn certificate(&self) -> Result<Vec<u8>, Error> {
        Ok(b"fake-certificate".to_vec())
    }
}

/// A real PKCS#11 module: SoftHSM in tests, a card on the signer's computer.
pub struct Pkcs11Card {
    /// `None` after the module is released. The library stays mapped:
    /// SoftHSM 2.7 faults in `dlclose`.
    pkcs11: Option<Pkcs11>,
    slot: cryptoki::slot::Slot,
    pin: String,
}

impl Pkcs11Card {
    /// Load `module`, find a token, and keep the PIN for each sign.
    ///
    /// The PIN is not returned and is not written to a log. It is never sent
    /// to the server.
    pub fn open(module: &Path, pin: &str) -> Result<Self, Error> {
        let pkcs11 = Pkcs11::new(module).map_err(card_err)?;
        if let Err(err) = pkcs11.initialize(CInitializeArgs::new(CInitializeFlags::OS_LOCKING_OK)) {
            release_module(pkcs11, false);
            return Err(card_err(err));
        }
        let slot = match pkcs11.get_slots_with_token() {
            Ok(slots) => match slots.into_iter().next() {
                Some(slot) => slot,
                None => {
                    release_module(pkcs11, true);
                    return Err(Error::Card("no token in the module".into()));
                }
            },
            Err(err) => {
                release_module(pkcs11, true);
                return Err(card_err(err));
            }
        };
        Ok(Self {
            pkcs11: Some(pkcs11),
            slot,
            pin: pin.to_string(),
        })
    }

    fn with_session<T>(&self, body: impl FnOnce(&Session) -> Result<T, Error>) -> Result<T, Error> {
        let Some(pkcs11) = self.pkcs11.as_ref() else {
            return Err(Error::Card("the module is already closed".into()));
        };
        let session = pkcs11.open_rw_session(self.slot).map_err(card_err)?;
        let pin = AuthPin::new(self.pin.clone().into());
        session
            .login(UserType::User, Some(&pin))
            .map_err(card_err)?;
        body(&session)
    }

    /// Generate an RSA key, sign `digest`, and check it, in one session.
    ///
    /// SoftHSM drops object handles when the session that created them
    /// closes, so the check cannot be a later call.
    #[cfg(test)]
    fn rsa_round_trip_for_tests(&self, digest: &Digest) -> Result<Vec<u8>, Error> {
        self.with_session(|session| {
            let public_template = [
                Attribute::Token(true),
                Attribute::Private(false),
                Attribute::Verify(true),
                Attribute::ModulusBits(2048.into()),
                Attribute::PublicExponent(vec![0x01, 0x00, 0x01]),
                Attribute::Label(b"xlarge-signer-test".to_vec()),
            ];
            let private_template = [
                Attribute::Token(true),
                Attribute::Private(true),
                Attribute::Sign(true),
                Attribute::Sensitive(true),
                Attribute::Extractable(false),
                Attribute::Label(b"xlarge-signer-test".to_vec()),
            ];
            let (public, private) = session
                .generate_key_pair(
                    &Mechanism::RsaPkcsKeyPairGen,
                    &public_template,
                    &private_template,
                )
                .map_err(card_err)?;
            let signature = session
                .sign(&Mechanism::RsaPkcs, private, &digest_info(digest))
                .map_err(card_err)?;
            session
                .verify(
                    &Mechanism::RsaPkcs,
                    public,
                    &digest_info(digest),
                    &signature,
                )
                .map_err(card_err)?;
            let other = Digest([1u8; 32]);
            if session
                .verify(
                    &Mechanism::RsaPkcs,
                    public,
                    &digest_info(&other),
                    &signature,
                )
                .is_ok()
            {
                return Err(Error::Card("a different digest verified".into()));
            }
            Ok(signature)
        })
    }

    /// Put a P-256 private key and its certificate on the token.
    ///
    /// `pkcs8` is the fixture's PKCS#8 document. `public_point` is the
    /// uncompressed point from that same key (0x04, then X, then Y). The
    /// private key is written onto the token and is not returned. A
    /// laboratory's card already holds its key; only the SoftHSM test calls
    /// this.
    pub fn import_p256_for_tests(
        &self,
        pkcs8: &[u8],
        public_point: &[u8],
        certificate: &[u8],
    ) -> Result<(), Error> {
        if certificate.is_empty() {
            return Err(Error::Card("the fixture certificate is empty".into()));
        }
        let scalar = p256_scalar(pkcs8)?;
        let point = ec_point_der(public_point)?;
        let subject = certificate_subject(certificate)?;
        let id = b"xlarge-fixture".to_vec();
        self.with_session(|session| {
            session
                .create_object(&[
                    Attribute::Class(ObjectClass::PUBLIC_KEY),
                    Attribute::KeyType(KeyType::EC),
                    Attribute::Token(true),
                    Attribute::Private(false),
                    Attribute::Verify(true),
                    Attribute::Label(id.clone()),
                    Attribute::Id(id.clone()),
                    Attribute::EcParams(P256_OID.to_vec()),
                    Attribute::EcPoint(point.clone()),
                ])
                .map_err(|err| Error::Card(format!("the public key: {err}")))?;
            session
                .create_object(&[
                    Attribute::Class(ObjectClass::PRIVATE_KEY),
                    Attribute::KeyType(KeyType::EC),
                    Attribute::Token(true),
                    Attribute::Private(true),
                    Attribute::Sensitive(true),
                    Attribute::Extractable(false),
                    Attribute::Sign(true),
                    Attribute::Label(id.clone()),
                    Attribute::Id(id.clone()),
                    Attribute::EcParams(P256_OID.to_vec()),
                    Attribute::Value(scalar.to_vec()),
                ])
                .map_err(|err| Error::Card(format!("the private key: {err}")))?;
            session
                .create_object(&[
                    Attribute::Class(ObjectClass::CERTIFICATE),
                    Attribute::CertificateType(CertificateType::X_509),
                    Attribute::Token(true),
                    Attribute::Private(false),
                    Attribute::Label(id.clone()),
                    Attribute::Id(id),
                    Attribute::Subject(subject),
                    Attribute::Value(certificate.to_vec()),
                ])
                .map_err(|err| Error::Card(format!("the certificate: {err}")))?;
            Ok(())
        })
    }
}

impl Drop for Pkcs11Card {
    fn drop(&mut self) {
        // Sessions from `with_session` are already closed.
        if let Some(pkcs11) = self.pkcs11.take() {
            release_module(pkcs11, true);
        }
    }
}

/// Shut a module down without unmapping it.
///
/// SoftHSM 2.7 faults inside `dlclose`. `C_Finalize` still runs when the
/// module was initialized, and one handle is kept so libloading never unmaps
/// it. The signer loads one module for the life of the process.
fn release_module(pkcs11: Pkcs11, initialized: bool) {
    if initialized {
        let keep = pkcs11.clone();
        let _ = pkcs11.finalize();
        std::mem::forget(keep);
    } else {
        std::mem::forget(pkcs11);
    }
}

impl Card for Pkcs11Card {
    fn sign_digest(&self, digest: &Digest) -> Result<Vec<u8>, Error> {
        self.with_session(|session| {
            let key = private_signing_key(session)?;
            let kind = signing_key_type(session, key)?;
            if kind == KeyType::EC {
                // CKM_ECDSA signs the digest as it is and returns r || s.
                // The PDF check verifies the ASN.1 form.
                let raw = session
                    .sign(&Mechanism::Ecdsa, key, &digest.0)
                    .map_err(card_err)?;
                return ecdsa_der(&raw);
            }
            if kind == KeyType::RSA {
                return session
                    .sign(&Mechanism::RsaPkcs, key, &digest_info(digest))
                    .map_err(card_err);
            }
            Err(Error::Card(
                "the key is not one this helper signs with".into(),
            ))
        })
    }

    fn certificate(&self) -> Result<Vec<u8>, Error> {
        self.with_session(certificate_value)
    }
}

fn digest_info(digest: &Digest) -> Vec<u8> {
    let mut out = Vec::with_capacity(SHA256_DIGEST_INFO.len() + 32);
    out.extend_from_slice(SHA256_DIGEST_INFO);
    out.extend_from_slice(&digest.0);
    out
}

fn certificate_value(session: &Session) -> Result<Vec<u8>, Error> {
    let found = session
        .find_objects(&[Attribute::Class(ObjectClass::CERTIFICATE)])
        .map_err(card_err)?;
    let object = found
        .into_iter()
        .next()
        .ok_or_else(|| Error::Card("no certificate on the token".into()))?;
    let attributes = session
        .get_attributes(object, &[AttributeType::Value])
        .map_err(card_err)?;
    attributes
        .into_iter()
        .find_map(|attribute| match attribute {
            Attribute::Value(bytes) if !bytes.is_empty() => Some(bytes),
            _ => None,
        })
        .ok_or_else(|| Error::Card("the certificate has no value".into()))
}

fn private_signing_key(session: &Session) -> Result<ObjectHandle, Error> {
    let found = session
        .find_objects(&[
            Attribute::Class(ObjectClass::PRIVATE_KEY),
            Attribute::Sign(true),
        ])
        .map_err(card_err)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| Error::Card("no signing key on the token".into()))
}

fn signing_key_type(session: &Session, key: ObjectHandle) -> Result<KeyType, Error> {
    let attributes = session
        .get_attributes(key, &[AttributeType::KeyType])
        .map_err(card_err)?;
    attributes
        .into_iter()
        .find_map(|attribute| match attribute {
            Attribute::KeyType(kind) => Some(kind),
            _ => None,
        })
        .ok_or_else(|| Error::Card("the key has no type".into()))
}

/// `r || s` (32 bytes each) as an ASN.1 ECDSA signature.
fn ecdsa_der(raw: &[u8]) -> Result<Vec<u8>, Error> {
    if raw.len() != 64 {
        return Err(Error::Card(format!(
            "the card's signature is {} bytes, not a p-256 signature",
            raw.len()
        )));
    }
    let r = der_integer(&raw[..32]);
    let s = der_integer(&raw[32..]);
    let mut body = Vec::with_capacity(r.len() + s.len());
    body.extend_from_slice(&r);
    body.extend_from_slice(&s);
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(0x30);
    push_der_len(&mut out, body.len());
    out.extend_from_slice(&body);
    Ok(out)
}

fn der_integer(bytes: &[u8]) -> Vec<u8> {
    let mut start = 0;
    while start + 1 < bytes.len() && bytes[start] == 0 {
        start += 1;
    }
    let rest = &bytes[start..];
    let mut body = Vec::with_capacity(rest.len() + 1);
    if rest.first().is_some_and(|byte| byte & 0x80 != 0) {
        body.push(0);
    }
    body.extend_from_slice(rest);
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(0x02);
    push_der_len(&mut out, body.len());
    out.extend_from_slice(&body);
    out
}

fn push_der_len(out: &mut Vec<u8>, len: usize) {
    if len < 128 {
        out.push(len as u8);
    } else {
        out.push(0x81);
        out.push(len as u8);
    }
}

/// The 32-byte scalar inside a P-256 PKCS#8 document.
fn p256_scalar(pkcs8: &[u8]) -> Result<[u8; 32], Error> {
    let (tag, body, rest) = read_tlv(pkcs8)?;
    if tag != 0x30 || !rest.is_empty() {
        return Err(Error::Card("the fixture key is not pkcs8".into()));
    }
    let mut left = body;
    let mut private = None;
    while !left.is_empty() {
        let (tag, field, next) = read_tlv(left)?;
        if tag == 0x04 && private.is_none() {
            private = Some(field);
        }
        left = next;
    }
    let private = private.ok_or_else(|| Error::Card("the fixture key is not pkcs8".into()))?;
    let (tag, inner, rest) = read_tlv(private)?;
    if tag != 0x30 || !rest.is_empty() {
        return Err(Error::Card("the fixture key is not a p-256 key".into()));
    }
    let mut left = inner;
    let mut fields = Vec::new();
    while !left.is_empty() {
        let (tag, field, next) = read_tlv(left)?;
        fields.push((tag, field));
        left = next;
    }
    let Some((0x04, scalar)) = fields.get(1).copied() else {
        return Err(Error::Card("the fixture key is not a p-256 key".into()));
    };
    let scalar = match scalar.len() {
        32 => scalar,
        33 if scalar[0] == 0 => &scalar[1..],
        _ => return Err(Error::Card("the fixture key is not a p-256 key".into())),
    };
    let mut out = [0u8; 32];
    out.copy_from_slice(scalar);
    Ok(out)
}

fn read_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), Error> {
    if input.len() < 2 {
        return Err(Error::Card("the fixture key is not pkcs8".into()));
    }
    let tag = input[0];
    let (len, rest) = read_der_len(&input[1..])?;
    if rest.len() < len {
        return Err(Error::Card("the fixture key is not pkcs8".into()));
    }
    let (body, rest) = rest.split_at(len);
    Ok((tag, body, rest))
}

fn read_der_len(input: &[u8]) -> Result<(usize, &[u8]), Error> {
    let Some((first, rest)) = input.split_first() else {
        return Err(Error::Card("the fixture key is not pkcs8".into()));
    };
    if *first < 0x80 {
        return Ok((*first as usize, rest));
    }
    let width = (*first & 0x7f) as usize;
    if width == 0 || width > 3 || rest.len() < width {
        return Err(Error::Card("the fixture key is not pkcs8".into()));
    }
    let mut len = 0usize;
    for byte in &rest[..width] {
        len = (len << 8) | *byte as usize;
    }
    Ok((len, &rest[width..]))
}

/// The certificate's subject name, DER, which PKCS#11 requires on the object.
fn certificate_subject(certificate: &[u8]) -> Result<Vec<u8>, Error> {
    let (tag, body, rest) = read_tlv(certificate)?;
    if tag != 0x30 || !rest.is_empty() {
        return Err(Error::Card("the fixture certificate is not der".into()));
    }
    let (tag, tbs, _) = read_tlv(body)?;
    if tag != 0x30 {
        return Err(Error::Card("the fixture certificate is not der".into()));
    }
    let mut left = tbs;
    if left.first() == Some(&0xa0) {
        let (_, _, next) = read_tlv(left)?;
        left = next;
    }
    // serial, signature algorithm, issuer, validity. The subject is next.
    for _ in 0..4 {
        let (_, _, next) = read_tlv(left)?;
        left = next;
    }
    let (tag, subject, _) = read_tlv(left)?;
    if tag != 0x30 {
        return Err(Error::Card("the fixture certificate has no subject".into()));
    }
    let mut out = Vec::with_capacity(subject.len() + 2);
    out.push(0x30);
    push_der_len(&mut out, subject.len());
    out.extend_from_slice(subject);
    Ok(out)
}

/// DER OCTET STRING around an uncompressed P-256 point. PKCS#11 stores
/// `CKA_EC_POINT` that way.
fn ec_point_der(point: &[u8]) -> Result<Vec<u8>, Error> {
    if point.len() != 65 || point[0] != 0x04 {
        return Err(Error::Card("the public key is not a p-256 point".into()));
    }
    let mut out = Vec::with_capacity(2 + point.len());
    out.push(0x04);
    out.push(point.len() as u8);
    out.extend_from_slice(point);
    Ok(out)
}

fn card_err(error: impl std::fmt::Display) -> Error {
    Error::Card(error.to_string())
}

/// Where SoftHSM lives on this machine, if it does.
#[cfg(test)]
fn softhsm_module() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PKCS11_MODULE") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Some(path);
        }
    }
    const CANDIDATES: &[&str] = &[
        "/opt/homebrew/lib/softhsm/libsofthsm2.so",
        "/usr/local/lib/softhsm/libsofthsm2.so",
        "/usr/lib/softhsm/libsofthsm2.so",
        "/usr/lib/x86_64-linux-gnu/softhsm/libsofthsm2.so",
        "/usr/lib/aarch64-linux-gnu/softhsm/libsofthsm2.so",
    ];
    CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
}

/// `softhsm2-util` on PATH.
#[cfg(test)]
fn softhsm_util() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let unix = dir.join("softhsm2-util");
            let windows = dir.join("softhsm2-util.exe");
            if unix.is_file() {
                Some(unix)
            } else if windows.is_file() {
                Some(windows)
            } else {
                None
            }
        })
    })
}

/// Prepare a throwaway SoftHSM token. The caller must keep `dir` alive.
#[cfg(test)]
fn init_softhsm(dir: &Path) -> Result<PathBuf, Error> {
    let util =
        softhsm_util().ok_or_else(|| Error::Card("softhsm2-util is not installed".into()))?;
    let tokens = dir.join("tokens");
    std::fs::create_dir_all(&tokens)?;
    let conf = dir.join("softhsm2.conf");
    std::fs::write(
        &conf,
        format!(
            "directories.tokendir = {}\nobjectstore.backend = file\nlog.level = ERROR\n",
            tokens.display()
        ),
    )?;
    let status = std::process::Command::new(util)
        .env("SOFTHSM2_CONF", &conf)
        .args([
            "--init-token",
            "--free",
            "--label",
            "xlarge-signer-test",
            "--pin",
            "1234",
            "--so-pin",
            "1234",
        ])
        .status()
        .map_err(|source| Error::Card(source.to_string()))?;
    if !status.success() {
        return Err(Error::Card("softhsm2-util --init-token failed".into()));
    }
    Ok(conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cryptoki_is_the_current_release() {
        let workspace = include_str!("../../../../Cargo.toml");
        assert!(
            workspace.contains("cryptoki = \"0.12.1\""),
            "a new PKCS#11 crate starts at the current cryptoki release"
        );
        let crate_toml = include_str!("../Cargo.toml");
        assert!(
            crate_toml.contains("cryptoki = { workspace = true }"),
            "cryptoki is taken from the workspace, as the other crates are"
        );
    }

    #[test]
    fn a_fake_card_signs_the_digest_and_not_a_key() {
        let card = FakeCard::new();
        let digest = Digest([7u8; 32]);
        let signature = card.sign_digest(&digest).expect("signs");
        assert!(signature.starts_with(b"fake-sig:"));
        assert!(!signature.windows(5).any(|w| w == b"BEGIN"));
        assert_eq!(card.signed(), vec![[7u8; 32]]);
    }

    #[test]
    // unsafe_code: SoftHSM reads SOFTHSM2_CONF; env::set_var is unsafe in Rust 2024.
    #[allow(unsafe_code)]
    fn softhsm_signs_a_digest_or_skips() {
        let Some(module) = softhsm_module() else {
            eprintln!(
                "softhsm2 is not installed; skipping PKCS#11 tests (spec 159). Install softhsm2 to run them."
            );
            return;
        };
        let Some(_) = softhsm_util() else {
            eprintln!(
                "softhsm2 is not installed; skipping PKCS#11 tests (spec 159). Install softhsm2 to run them."
            );
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "xlarge-signer-softhsm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("a folder");
        let conf = init_softhsm(&dir).expect("a token");
        // SAFETY: this test is the only thread that loads SoftHSM, and the
        // variable is removed before the test returns.
        unsafe {
            std::env::set_var("SOFTHSM2_CONF", &conf);
        }
        let result = (|| {
            let card = Pkcs11Card::open(&module, "1234")?;
            let digest = Digest::from_hex(
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            )?;
            let signature = card.rsa_round_trip_for_tests(&digest)?;
            assert!(!signature.is_empty(), "the card returned a signature");
            assert_ne!(
                signature.as_slice(),
                digest.0.as_slice(),
                "the private key is not the digest"
            );
            // Finalize while the token folder still exists.
            drop(card);
            Ok::<(), Error>(())
        })();
        // SAFETY: same as the set: this test owns the process environment
        // for SoftHSM, and nothing else in the test reads the variable after.
        unsafe {
            std::env::remove_var("SOFTHSM2_CONF");
        }
        let _ = std::fs::remove_dir_all(&dir);
        result.expect("SoftHSM signed and verified");
    }

    #[test]
    fn a_p256_signature_is_asn1() {
        let mut raw = [0u8; 64];
        raw[31] = 1;
        raw[63] = 2;
        let der = ecdsa_der(&raw).expect("der");
        assert_eq!(der, [0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02]);

        raw[0] = 0x80;
        let der = ecdsa_der(&raw).expect("der");
        assert_eq!(der[0], 0x30);
        assert_eq!(&der[2..4], &[0x02, 0x21]);
        assert_eq!(der[4], 0x00);
        assert_eq!(der[5], 0x80);
    }

    #[test]
    fn a_pkcs8_p256_key_yields_its_scalar() {
        let mut scalar = [0x11u8; 32];
        scalar[0] = 0xab;
        let mut ec = vec![0x02, 0x01, 0x01, 0x04, 0x20];
        ec.extend_from_slice(&scalar);
        let mut private = vec![0x30, ec.len() as u8];
        private.extend_from_slice(&ec);
        let alg = [
            0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
            0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07,
        ];
        let mut body = vec![0x02, 0x01, 0x00];
        body.extend_from_slice(&alg);
        body.push(0x04);
        body.push(private.len() as u8);
        body.extend_from_slice(&private);
        let mut pkcs8 = vec![0x30, body.len() as u8];
        pkcs8.extend_from_slice(&body);
        assert_eq!(p256_scalar(&pkcs8).expect("scalar"), scalar);
    }
}
