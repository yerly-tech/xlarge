//! The signature algorithms qualified cards and their issuers use.
//!
//! RSA of 2048 bits and up with PKCS#1 v1.5 or PSS, ECDSA on P-256 and P-384,
//! each with SHA-256, SHA-384 or SHA-512. Everything else is refused, and a
//! weak algorithm has a sentence of its own.

use aws_lc_rs::digest;
use aws_lc_rs::signature::{self, UnparsedPublicKey, VerificationAlgorithm};

use crate::der::{self, Item, Malformed, Reader};

/// 1.3.14.3.2.26
pub(crate) const SHA1: &[u8] = &[0x2b, 0x0e, 0x03, 0x02, 0x1a];
const SHA2: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02];
const PKCS1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01];
const ECDSA_SHA2: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03];
const EC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
/// The curves of cards in other countries: P-521, and the brainpool curves of
/// 256 bits and up (RFC 5639).
const P521: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x23];
const BRAINPOOL: &[u8] = &[0x2b, 0x24, 0x03, 0x03, 0x02, 0x08, 0x01, 0x01];
const BRAINPOOL_LONG: std::ops::RangeInclusive<u8> = 7..=14;
/// Ed25519 and Ed448 (RFC 8410), as a key and as an algorithm.
const EDWARDS: [&[u8]; 2] = [&[0x2b, 0x65, 0x70], &[0x2b, 0x65, 0x71]];

// What follows the PKCS#1 prefix.
const RSA_KEY: u8 = 1;
const MGF1: u8 = 8;
const RSA_PSS: u8 = 10;

/// Why a signature did not verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The algorithm or the key is not one we accept.
    Weak,
    /// Nothing is wrong with the kind of key, and we cannot check it yet.
    Unknown,
    /// The signature is not this key's over these bytes.
    Wrong,
}

impl From<Malformed> for Fault {
    fn from(_: Malformed) -> Self {
        Self::Wrong
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    /// The hash an AlgorithmIdentifier names.
    pub(crate) fn named(algorithm: &Item<'_>) -> Result<Self, Fault> {
        let mut fields = algorithm.inside();
        let oid = fields.take(der::OID)?.body;
        fields.maybe(der::NULL)?;
        fields.end()?;
        match oid.strip_prefix(SHA2) {
            Some([1]) => Ok(Self::Sha256),
            Some([2]) => Ok(Self::Sha384),
            Some([3]) => Ok(Self::Sha512),
            _ => Err(Fault::Weak),
        }
    }

    pub(crate) fn of(self, bytes: &[u8]) -> Vec<u8> {
        digest::digest(self.function(), bytes).as_ref().to_vec()
    }

    /// The hash of many bytes, taken in as they come.
    pub(crate) fn running(self) -> digest::Context {
        digest::Context::new(self.function())
    }

    fn function(self) -> &'static digest::Algorithm {
        match self {
            Self::Sha256 => &digest::SHA256,
            Self::Sha384 => &digest::SHA384,
            Self::Sha512 => &digest::SHA512,
        }
    }

    /// The AlgorithmIdentifier.
    pub(crate) fn identifier(self) -> Vec<u8> {
        let last = match self {
            Self::Sha256 => 1,
            Self::Sha384 => 2,
            Self::Sha512 => 3,
        };
        let oid = der::tlv(der::OID, &[SHA2, &[last]].concat());
        der::sequence(&[&oid, &[der::NULL, 0]])
    }

    fn length(self) -> u64 {
        match self {
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scheme {
    Pkcs1,
    Pss,
    Ecdsa,
}

/// Verify `signature` over `message`.
///
/// `key` is a SubjectPublicKeyInfo and `algorithm` the AlgorithmIdentifier beside
/// the signature. A CMS may name only the key there and the hash elsewhere, so
/// the hash can come from `digest`; when both name one they have to agree.
pub(crate) fn verify(
    key: &[u8],
    algorithm: &Item<'_>,
    digest: Option<Hash>,
    message: &[u8],
    signature: &[u8],
) -> Result<(), Fault> {
    // The key first: what is said about it does not depend on what somebody
    // wrote beside the signature.
    let mut fields = der::whole(key, der::SEQUENCE)?.inside();
    let mut key_algorithm = fields.take(der::SEQUENCE)?.inside();
    let bits = fields.take(der::BITS)?.bits()?;
    fields.end()?;
    let kind = key_algorithm.take(der::OID)?.body;
    if EDWARDS.contains(&kind) || kind == EC_KEY && is_another_curve(key_algorithm) {
        return Err(Fault::Unknown);
    }
    let (scheme, named) = scheme(algorithm)?;
    let hash = match (named, digest) {
        (Some(named), Some(digest)) if named != digest => return Err(Fault::Weak),
        (Some(hash), _) | (None, Some(hash)) => hash,
        (None, None) => return Err(Fault::Weak),
    };
    let method = if kind == EC_KEY {
        ecdsa(scheme, key_algorithm.take(der::OID)?.body, hash)?
    } else {
        // A key for PSS may name the one hash it is for, and the shortest
        // salt (RFC 4055, 3.3). Our salts are as long as the hash.
        if kind.strip_prefix(PKCS1) == Some(&[RSA_PSS]) && !key_algorithm.done() {
            let (named, salt) = pss_parameters(&mut key_algorithm)?;
            if named != hash || salt > hash.length() {
                return Err(Fault::Weak);
            }
        }
        key_algorithm.maybe(der::NULL)?;
        rsa(scheme, kind, bits, hash)?
    };
    key_algorithm.end()?;
    UnparsedPublicKey::new(method, bits)
        .verify(message, signature)
        .map_err(|_| Fault::Wrong)
}

/// Whether a key is on a sound curve that is not among ours.
fn is_another_curve(mut parameters: Reader<'_>) -> bool {
    parameters.take(der::OID).is_ok_and(|curve| {
        let brainpool = curve.body.strip_prefix(BRAINPOOL);
        curve.body == P521 || matches!(brainpool, Some([last]) if BRAINPOOL_LONG.contains(last))
    })
}

fn ecdsa(
    scheme: Scheme,
    curve: &[u8],
    hash: Hash,
) -> Result<&'static dyn VerificationAlgorithm, Fault> {
    if scheme != Scheme::Ecdsa {
        return Err(Fault::Weak);
    }
    Ok(match (curve, hash) {
        (P256, Hash::Sha256) => &signature::ECDSA_P256_SHA256_ASN1,
        (P256, Hash::Sha384) => &signature::ECDSA_P256_SHA384_ASN1,
        (P256, Hash::Sha512) => &signature::ECDSA_P256_SHA512_ASN1,
        (P384, Hash::Sha256) => &signature::ECDSA_P384_SHA256_ASN1,
        (P384, Hash::Sha384) => &signature::ECDSA_P384_SHA384_ASN1,
        (P384, Hash::Sha512) => &signature::ECDSA_P384_SHA512_ASN1,
        _ => return Err(Fault::Weak),
    })
}

fn rsa(
    scheme: Scheme,
    kind: &[u8],
    key: &[u8],
    hash: Hash,
) -> Result<&'static dyn VerificationAlgorithm, Fault> {
    // A key that is only for PSS does not sign the older way.
    let fits = matches!(
        (kind.strip_prefix(PKCS1), scheme),
        (Some([RSA_KEY]), Scheme::Pkcs1 | Scheme::Pss) | (Some([RSA_PSS]), Scheme::Pss)
    );
    let modulus = der::whole(key, der::SEQUENCE)
        .and_then(|key| key.inside().take(der::INTEGER))
        .map_err(|_| Fault::Weak)?
        .body;
    let modulus = modulus.strip_prefix(&[0]).unwrap_or(modulus);
    let short = modulus.len() < 256 || modulus.len() == 256 && modulus[0] & 0x80 == 0;
    if !fits || short || modulus.len() > 1024 {
        return Err(Fault::Weak);
    }
    Ok(match (scheme == Scheme::Pss, hash) {
        (false, Hash::Sha256) => &signature::RSA_PKCS1_2048_8192_SHA256,
        (false, Hash::Sha384) => &signature::RSA_PKCS1_2048_8192_SHA384,
        (false, Hash::Sha512) => &signature::RSA_PKCS1_2048_8192_SHA512,
        (true, Hash::Sha256) => &signature::RSA_PSS_2048_8192_SHA256,
        (true, Hash::Sha384) => &signature::RSA_PSS_2048_8192_SHA384,
        (true, Hash::Sha512) => &signature::RSA_PSS_2048_8192_SHA512,
    })
}

fn scheme(algorithm: &Item<'_>) -> Result<(Scheme, Option<Hash>), Fault> {
    let mut fields = algorithm.inside();
    let oid = fields.take(der::OID)?.body;
    if let Some(last) = oid.strip_prefix(PKCS1) {
        return Ok(match last {
            [RSA_KEY] => (Scheme::Pkcs1, None),
            [RSA_PSS] => (Scheme::Pss, Some(pss_hash(fields)?)),
            [11] => (Scheme::Pkcs1, Some(Hash::Sha256)),
            [12] => (Scheme::Pkcs1, Some(Hash::Sha384)),
            [13] => (Scheme::Pkcs1, Some(Hash::Sha512)),
            _ => return Err(Fault::Weak),
        });
    }
    if oid == EC_KEY {
        return Ok((Scheme::Ecdsa, None));
    }
    match oid.strip_prefix(ECDSA_SHA2) {
        Some([2]) => Ok((Scheme::Ecdsa, Some(Hash::Sha256))),
        Some([3]) => Ok((Scheme::Ecdsa, Some(Hash::Sha384))),
        Some([4]) => Ok((Scheme::Ecdsa, Some(Hash::Sha512))),
        _ => Err(Fault::Weak),
    }
}

/// RSASSA-PSS-params (RFC 4055). The defaults are SHA-1, so the hash and the
/// mask have to be written, and the salt is as long as the hash.
fn pss_hash(mut fields: Reader<'_>) -> Result<Hash, Fault> {
    let (hash, salt) = pss_parameters(&mut fields)?;
    fields.end()?;
    if salt != hash.length() {
        return Err(Fault::Weak);
    }
    Ok(hash)
}

/// The hash and the length of the salt.
fn pss_parameters(fields: &mut Reader<'_>) -> Result<(Hash, u64), Fault> {
    let mut parameters = fields.maybe(der::SEQUENCE)?.ok_or(Fault::Weak)?.inside();
    let hash = parameters.maybe(0xa0)?.ok_or(Fault::Weak)?;
    let hash = Hash::named(&der::whole(hash.body, der::SEQUENCE)?)?;
    let mask = parameters.maybe(0xa1)?.ok_or(Fault::Weak)?;
    let mut mask = der::whole(mask.body, der::SEQUENCE)?.inside();
    if mask.take(der::OID)?.body.strip_prefix(PKCS1) != Some(&[MGF1])
        || Hash::named(&mask.take(der::SEQUENCE)?)? != hash
    {
        return Err(Fault::Weak);
    }
    let salt = parameters.maybe(0xa2)?.ok_or(Fault::Weak)?;
    let salt = der::whole(salt.body, der::INTEGER)?.number()?;
    if let Some(trailer) = parameters.maybe(0xa3)?
        && der::whole(trailer.body, der::INTEGER)?.number()? != 1
    {
        return Err(Fault::Weak);
    }
    parameters.end()?;
    Ok((hash, salt))
}

/// SHA-1, for naming a certificate in an OCSP question and nothing else.
pub(crate) fn sha1_name(bytes: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, bytes)
        .as_ref()
        .to_vec()
}
