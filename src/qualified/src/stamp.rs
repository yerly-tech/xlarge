//! RFC 3161: the request, the reply, and what a token proves.

use crate::algorithm::Hash;
use crate::certificate::Certificate;
use crate::der::{self, Malformed};
use crate::signed_data::{self, Content, Flaw};

/// The longest reply that is read.
pub(crate) const MAX_REPLY: usize = 256 * 1024;

/// A token whose signature and imprint hold. Whether its certificate is one
/// we trust is a separate question.
#[derive(Debug, Clone)]
pub(crate) struct Stamp {
    /// The time it proves.
    pub(crate) at: i64,
    pub(crate) policy: Vec<u8>,
    nonce: Option<Vec<u8>>,
    pub(crate) signer: Certificate,
    pub(crate) certificates: Vec<Certificate>,
}

/// A request to stamp `message`.
#[cfg(test)]
pub(crate) fn request(message: &[u8], policy: Option<&[u8]>, nonce: &[u8]) -> Vec<u8> {
    request_for(&Hash::Sha256.of(message), policy, nonce)
}

/// A request to stamp what has this SHA-256, asking for the certificate back.
pub(crate) fn request_for(digest: &[u8], policy: Option<&[u8]>, nonce: &[u8]) -> Vec<u8> {
    let hash = Hash::Sha256;
    let policy = policy.map(|policy| der::tlv(der::OID, policy));
    der::sequence(&[
        &der::tlv(der::INTEGER, &[1]),
        &der::sequence(&[&hash.identifier(), &der::tlv(der::OCTETS, digest)]),
        policy.as_deref().unwrap_or_default(),
        &der::tlv(der::INTEGER, nonce),
        &der::tlv(der::BOOLEAN, &[0xff]),
    ])
}

/// The token in a reply that was granted.
pub(crate) fn granted(reply: &[u8]) -> Option<&[u8]> {
    if reply.len() > MAX_REPLY {
        return None;
    }
    let read = || -> Result<&[u8], Malformed> {
        let mut fields = der::whole(reply, der::SEQUENCE)?.inside();
        let status = fields.take(der::SEQUENCE)?;
        // 0 is granted, 1 is granted with changes the reply names.
        if status.inside().take(der::INTEGER)?.number()? > 1 {
            return Err(Malformed);
        }
        let token = fields.take(der::SEQUENCE)?.whole;
        fields.end()?;
        Ok(token)
    };
    read().ok()
}

/// Whether these bytes are a token whose signature holds, whatever it is over.
pub(crate) fn is_token(bytes: &[u8]) -> bool {
    signed_data::check(bytes, Content::Stamp).is_ok()
}

/// Check a token over `message`. Zeros may follow it, as in a PDF.
pub(crate) fn read(token: &[u8], message: &[u8]) -> Result<Stamp, Flaw> {
    read_over(token, &|hash| hash.of(message))
}

/// Check a token over a message that is known by what it hashes to.
pub(crate) fn read_over(token: &[u8], message: &dyn Fn(Hash) -> Vec<u8>) -> Result<Stamp, Flaw> {
    let signed = signed_data::check(token, Content::Stamp)?;
    let mut fields = der::whole(&signed.content, der::SEQUENCE)?.inside();
    if fields.take(der::INTEGER)?.number()? != 1 {
        return Err(Flaw::Unreadable);
    }
    let policy = fields.take(der::OID)?.body.to_vec();
    let mut imprint = fields.take(der::SEQUENCE)?.inside();
    let hash = Hash::named(&imprint.take(der::SEQUENCE)?)?;
    let digest = imprint.take(der::OCTETS)?.body;
    imprint.end()?;
    if digest != message(hash) {
        return Err(Flaw::Wrong);
    }
    fields.take(der::INTEGER)?;
    let at = fields.take(der::TIME)?.time()?;
    fields.maybe(der::SEQUENCE)?;
    fields.maybe(der::BOOLEAN)?;
    let nonce = fields.maybe(der::INTEGER)?.map(|nonce| nonce.body.to_vec());
    fields.maybe(0xa0)?;
    if let Some(extensions) = fields.maybe(0xa1)? {
        // An extension that has to be understood is one we do not follow.
        for extension in extensions.inside().all(der::SEQUENCE)? {
            let mut extension = extension.inside();
            extension.take(der::OID)?;
            if extension
                .maybe(der::BOOLEAN)?
                .is_some_and(|critical| critical.body != [0])
            {
                return Err(Flaw::Unreadable);
            }
        }
    }
    fields.end()?;
    let signer = &signed.signer;
    // RFC 3161, 2.3: the certificate is for time stamping and nothing else.
    if !signer.purpose.only_stamps
        || signer.usage.is_some_and(|usage| !usage.sign)
        || signer.is_authority()
        || signer.is_unfollowed()
        || !signer.is_valid_at(at)
    {
        return Err(Flaw::Wrong);
    }
    Ok(Stamp {
        at,
        policy,
        nonce,
        signer: signed.signer,
        certificates: signed.certificates,
    })
}

impl Stamp {
    /// Whether this is the answer to the request with this nonce.
    pub(crate) fn answers(&self, nonce: &[u8]) -> bool {
        self.nonce.as_deref() == Some(nonce)
    }
}

#[cfg(test)]
mod tests;
