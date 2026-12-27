//! A CMS signature with CAdES attributes, checked in full.
//!
//! One signer, the digest of what was signed, and the signing certificate's
//! own digest among the signed attributes. That last one ties the signature
//! to one certificate, so another with the same key or number cannot take its
//! place afterwards.

use crate::algorithm::{self, Fault, Hash};
use crate::certificate::Certificate;
use crate::der::{self, Item, Malformed, Reader};

/// Certificates in one signature.
const MAX_CERTIFICATES: usize = 32;

/// 1.2.840.113549.1.7
const PKCS7: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07];
/// 1.2.840.113549.1.9
const PKCS9: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09];
/// id-ct-TSTInfo, below PKCS#9.
const STAMP_CONTENT: &[u8] = &[16, 1, 4];

/// What a signature is over.
#[derive(Clone, Copy)]
pub(crate) enum Content<'a> {
    /// Bytes outside the signature, as in a PDF, by what they hash to.
    Outside(&'a dyn Fn(Hash) -> Vec<u8>),
    /// The statement of a timestamp, inside the signature.
    Stamp,
}

/// Why a signature is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flaw {
    /// Not a structure we can read.
    Unreadable,
    /// It is not over these bytes, or not by this certificate.
    Wrong,
    /// An algorithm or a key we do not accept.
    Weak,
    /// A kind of key we cannot check yet.
    Unknown,
    /// No signed attribute names the signing certificate.
    Unnamed,
}

impl From<Malformed> for Flaw {
    fn from(_: Malformed) -> Self {
        Self::Unreadable
    }
}

impl From<Fault> for Flaw {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Weak => Self::Weak,
            Fault::Unknown => Self::Unknown,
            Fault::Wrong => Self::Wrong,
        }
    }
}

/// A signature that verified.
#[derive(Debug, Clone)]
pub(crate) struct Signed {
    pub(crate) signer: Certificate,
    /// Every certificate the signature carries.
    pub(crate) certificates: Vec<Certificate>,
    /// The signature value, the bytes a signature timestamp is over.
    pub(crate) value: Vec<u8>,
    /// The timestamps over it.
    pub(crate) stamps: Vec<Vec<u8>>,
    /// The content, when it is inside.
    pub(crate) content: Vec<u8>,
}

/// Check `bytes`, which may be followed by zeros and nothing else.
pub(crate) fn check(bytes: &[u8], content: Content<'_>) -> Result<Signed, Flaw> {
    let (closed, padding) = der::definite(bytes)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(Flaw::Unreadable);
    }
    let mut fields = der::whole(&closed, der::SEQUENCE)?.inside();
    if fields.take(der::OID)?.body.strip_prefix(PKCS7) != Some(&[2]) {
        return Err(Flaw::Unreadable);
    }
    let data = fields.take(0xa0)?;
    fields.end()?;
    let mut fields = der::whole(data.body, der::SEQUENCE)?.inside();
    fields.take(der::INTEGER)?;
    fields.take(der::SET)?;
    let mut inner = fields.take(der::SEQUENCE)?.inside();
    let kind = inner.take(der::OID)?;
    let held = match inner.maybe(0xa0)? {
        Some(held) => Some(der::whole(held.body, der::OCTETS)?.body),
        None => None,
    };
    let inside = |hash: Hash| hash.of(held.unwrap_or_default());
    let (expected, digest): (_, &dyn Fn(Hash) -> Vec<u8>) = match (content, held) {
        (Content::Outside(digest), None) => ([PKCS7, &[1]].concat(), digest),
        (Content::Stamp, Some(_)) => ([PKCS9, STAMP_CONTENT].concat(), &inside),
        _ => return Err(Flaw::Unreadable),
    };
    if kind.body != expected {
        return Err(Flaw::Unreadable);
    }
    let certificates = match fields.maybe(0xa0)? {
        Some(certificates) => read_certificates(certificates.inside())?,
        None => Vec::new(),
    };
    fields.maybe(0xa1)?;
    let signers = fields.take(der::SET)?.inside().all(der::SEQUENCE)?;
    fields.end()?;
    let [signer] = signers[..] else {
        return Err(Flaw::Unreadable);
    };
    let signature = SignerInfo::read(signer)?;
    let signer = signature.check(&expected, digest, &certificates)?;
    Ok(Signed {
        signer,
        value: signature.value.to_vec(),
        stamps: signature
            .unsigned
            .iter()
            .filter(|(name, _)| *name == [16, 2, 14])
            .map(|(_, value)| value.whole.to_vec())
            .collect(),
        certificates,
        content: held.unwrap_or_default().to_vec(),
    })
}

/// The certificates among CertificateChoices. The other kinds are skipped.
fn read_certificates(mut choices: Reader<'_>) -> Result<Vec<Certificate>, Flaw> {
    let mut found = Vec::new();
    while !choices.done() {
        let choice = choices.any()?;
        if choice.tag == der::SEQUENCE {
            if found.len() >= MAX_CERTIFICATES {
                return Err(Flaw::Unreadable);
            }
            found.extend(Certificate::read(choice.whole));
        }
    }
    Ok(found)
}

/// An attribute's name after the PKCS#9 prefix, and its value.
type Attribute<'a> = (&'a [u8], Item<'a>);

struct SignerInfo<'a> {
    named: Item<'a>,
    digest: Item<'a>,
    /// The signed attributes as they were signed: a SET.
    attributes: Vec<u8>,
    signed: Vec<Attribute<'a>>,
    algorithm: Item<'a>,
    value: &'a [u8],
    unsigned: Vec<Attribute<'a>>,
}

impl<'a> SignerInfo<'a> {
    fn read(info: Item<'a>) -> Result<Self, Flaw> {
        let mut fields = info.inside();
        fields.take(der::INTEGER)?;
        let named = fields.any()?;
        let digest = fields.take(der::SEQUENCE)?;
        // CAdES has no signature without signed attributes.
        let signed = fields.maybe(0xa0)?.ok_or(Flaw::Unnamed)?;
        let mut attributes = signed.whole.to_vec();
        attributes[0] = der::SET;
        let algorithm = fields.take(der::SEQUENCE)?;
        let value = fields.take(der::OCTETS)?.body;
        let unsigned = match fields.maybe(0xa1)? {
            Some(unsigned) => read_attributes(unsigned.inside(), false)?,
            None => Vec::new(),
        };
        fields.end()?;
        Ok(Self {
            named,
            digest,
            attributes,
            signed: read_attributes(signed.inside(), true)?,
            algorithm,
            value,
            unsigned,
        })
    }

    fn attribute(&self, name: &[u8]) -> Option<Item<'a>> {
        self.signed
            .iter()
            .find(|(found, _)| *found == name)
            .map(|(_, value)| *value)
    }

    fn check(
        &self,
        kind: &[u8],
        content_digest: &dyn Fn(Hash) -> Vec<u8>,
        certificates: &[Certificate],
    ) -> Result<Certificate, Flaw> {
        let hash = Hash::named(&self.digest)?;
        let content = self.attribute(&[3]).ok_or(Flaw::Unreadable)?;
        if content.tag != der::OID || content.body != kind {
            return Err(Flaw::Unreadable);
        }
        let digest = self.attribute(&[4]).ok_or(Flaw::Unreadable)?;
        if digest.tag != der::OCTETS || digest.body != content_digest(hash) {
            return Err(Flaw::Wrong);
        }
        let Some(name) = self.attribute(&[16, 2, 47]) else {
            // The older attribute names the certificate by SHA-1.
            return Err(match self.attribute(&[16, 2, 12]) {
                Some(_) => Flaw::Weak,
                None => Flaw::Unnamed,
            });
        };
        let signer = certificates
            .iter()
            .find(|certificate| self.names(certificate) && is_named(&name, certificate) == Ok(true))
            .ok_or(Flaw::Wrong)?;
        algorithm::verify(
            &signer.key,
            &self.algorithm,
            Some(hash),
            &self.attributes,
            self.value,
        )?;
        Ok(signer.clone())
    }

    /// Whether the signer identifier is this certificate's.
    fn names(&self, certificate: &Certificate) -> bool {
        match self.named.tag {
            der::SEQUENCE => is_issuer_and_serial(self.named.inside(), certificate, false),
            0x80 => certificate.key_id.as_deref() == Some(self.named.body),
            _ => false,
        }
    }
}

fn is_issuer_and_serial(mut fields: Reader<'_>, certificate: &Certificate, general: bool) -> bool {
    let Ok(issuer) = fields.take(der::SEQUENCE) else {
        return false;
    };
    let issuer = if general {
        // GeneralNames with one directoryName.
        match der::whole(issuer.body, 0xa4) {
            Ok(name) => name.body,
            Err(_) => return false,
        }
    } else {
        issuer.whole
    };
    fields.take(der::INTEGER).is_ok_and(|serial| {
        fields.done() && issuer == certificate.issuer && serial.body == certificate.serial
    })
}

/// Whether SigningCertificateV2 (RFC 5035) names this certificate first.
fn is_named(attribute: &Item<'_>, certificate: &Certificate) -> Result<bool, Flaw> {
    let list = der::whole(attribute.whole, der::SEQUENCE)?
        .inside()
        .take(der::SEQUENCE)?;
    let mut fields = list.inside().take(der::SEQUENCE)?.inside();
    let hash = match fields.maybe(der::SEQUENCE)? {
        Some(algorithm) => Hash::named(&algorithm)?,
        None => Hash::Sha256,
    };
    if fields.take(der::OCTETS)?.body != hash.of(&certificate.der) {
        return Ok(false);
    }
    Ok(match fields.maybe(der::SEQUENCE)? {
        Some(number) => is_issuer_and_serial(number.inside(), certificate, true),
        None => true,
    })
}

/// Attributes we know by name have one value; a signed one appears once.
fn read_attributes(attributes: Reader<'_>, signed: bool) -> Result<Vec<Attribute<'_>>, Flaw> {
    let mut found: Vec<Attribute<'_>> = Vec::new();
    for attribute in attributes.all(der::SEQUENCE)? {
        let mut fields = attribute.inside();
        let name = fields.take(der::OID)?;
        let mut values = fields.take(der::SET)?.inside();
        fields.end()?;
        let Some(name) = name.body.strip_prefix(PKCS9) else {
            continue;
        };
        if signed && found.iter().any(|(known, _)| *known == name) {
            return Err(Flaw::Unreadable);
        }
        found.push((name, values.any()?));
        if signed {
            values.end()?;
        }
        while !values.done() {
            found.push((name, values.any()?));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
