//! OCSP answers and CRLs, checked and not believed.
//!
//! An answer counts when the certificate's issuer signed it, or a responder
//! the issuer delegated, when it is about this certificate, and when it is in
//! date for the moment asked about. Anything else is no answer, and no answer
//! is never "good".

use crate::algorithm::{self, Hash, SHA1};
use crate::certificate::{Certificate, full_names};
use crate::der::{self, Item, Malformed, Reader};

/// How far two clocks may be apart.
pub(crate) const SKEW: i64 = 5 * 60;
/// How long an answer that names no next one is in date.
const DEFAULT_LIFE: i64 = 24 * 3600;
/// The longest answer that is read. National CRLs run to several megabytes.
pub(crate) const MAX_ANSWER: usize = 24 * 1024 * 1024;
/// Certificates beside an OCSP answer.
const MAX_RESPONDERS: usize = 8;

/// 1.3.6.1.5.5.7.48.1.1, the basic OCSP response, and the nonce beside it.
const BASIC: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x30, 0x01, 0x01];
const NONCE: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x30, 0x01, 0x02];

/// id-ce, the extensions beside one revocation and of a whole list.
const REASON: &[u8] = &[0x55, 0x1d, 21];
const INVALID_SINCE: &[u8] = &[0x55, 0x1d, 24];
const ONLY_CHANGES: &[u8] = &[0x55, 0x1d, 27];
const PART_OF: &[u8] = &[0x55, 0x1d, 28];

/// What an answer says about one certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Good,
    Revoked {
        at: i64,
        reason: Option<u8>,
    },
    /// Something was said about it that has to be understood and is not.
    Unclear,
}

impl Status {
    fn is_better_than(self, other: Self) -> bool {
        match (self, other) {
            (Self::Good, _) => true,
            (Self::Revoked { at, .. }, Self::Revoked { at: other, .. }) => other < at,
            (Self::Revoked { .. }, Self::Unclear) => true,
            _ => false,
        }
    }
}

/// A usable answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: Status,
    this_update: i64,
    until: i64,
}

impl Answer {
    /// Whether the answer says something about `moment` and was there at
    /// `known`: it was in date at the moment, or was given after it.
    pub(crate) fn is_about(&self, moment: i64, known: i64) -> bool {
        self.this_update <= known.saturating_add(SKEW)
            && (self.this_update >= moment || self.until >= moment)
    }
}

/// The name a certificate has in OCSP: SHA-1 of its issuer, and its number.
/// Every responder answers this form (RFC 6960, 4.3). The answer's worth is
/// in who signed it, not in this name.
fn certificate_id(certificate: &Certificate, issuer: &Certificate) -> Vec<u8> {
    der::sequence(&[
        &der::sequence(&[&der::tlv(der::OID, SHA1), &[der::NULL, 0]]),
        &der::tlv(der::OCTETS, &algorithm::sha1_name(&issuer.subject)),
        &der::tlv(der::OCTETS, &algorithm::sha1_name(&issuer.key_bits)),
        &der::tlv(der::INTEGER, &certificate.serial),
    ])
}

/// An OCSP question about `certificate`.
pub(crate) fn question(certificate: &Certificate, issuer: &Certificate, nonce: &[u8]) -> Vec<u8> {
    let nonce = der::sequence(&[
        &der::tlv(der::OID, NONCE),
        &der::tlv(der::OCTETS, &der::tlv(der::OCTETS, nonce)),
    ]);
    let request = der::sequence(&[&certificate_id(certificate, issuer)]);
    der::sequence(&[&der::sequence(&[
        &der::sequence(&[&request]),
        &der::tlv(0xa2, &der::sequence(&[&nonce])),
    ])])
}

/// Read an OCSP answer. `nonce` is the one we sent, when we asked just now; a
/// responder may leave it out, but may not answer with another.
pub(crate) fn ocsp(
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
    nonce: Option<&[u8]>,
) -> Option<Answer> {
    if bytes.len() > MAX_ANSWER {
        return None;
    }
    read_ocsp(bytes, certificate, issuer, nonce).ok()
}

fn read_ocsp(
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
    nonce: Option<&[u8]>,
) -> Result<Answer, Malformed> {
    let mut fields = der::whole(bytes, der::SEQUENCE)?.inside();
    if fields.take(der::ENUMERATED)?.body != [0] {
        return Err(Malformed);
    }
    let mut fields = der::whole(fields.take(0xa0)?.body, der::SEQUENCE)?.inside();
    if fields.take(der::OID)?.body != BASIC {
        return Err(Malformed);
    }
    let mut basic = der::whole(fields.take(der::OCTETS)?.body, der::SEQUENCE)?.inside();
    let signed = basic.take(der::SEQUENCE)?;
    let algorithm = basic.take(der::SEQUENCE)?;
    let signature = basic.take(der::BITS)?.bits()?;
    let beside = match basic.maybe(0xa0)? {
        Some(list) => der::whole(list.body, der::SEQUENCE)?
            .inside()
            .all(der::SEQUENCE)?,
        None => Vec::new(),
    };
    basic.end()?;

    let mut fields = signed.inside();
    fields.maybe(0xa0)?;
    let responder = fields.any()?;
    let produced_at = fields.take(der::TIME)?.time()?;
    let answers = fields.take(der::SEQUENCE)?.inside().all(der::SEQUENCE)?;
    if let Some(extensions) = fields.maybe(0xa1)? {
        for (name, critical, value) in read_extensions(extensions.body)? {
            if name == NONCE {
                let answered = der::whole(value, der::OCTETS).map_or(value, |inner| inner.body);
                if nonce.is_some_and(|nonce| nonce != answered) {
                    return Err(Malformed);
                }
            } else if critical {
                return Err(Malformed);
            }
        }
    }
    fields.end()?;

    let delegated = beside
        .iter()
        .take(MAX_RESPONDERS)
        .filter_map(|item| Certificate::read(item.whole))
        .filter(|found| {
            found.purpose.answers_ocsp
                && found.is_valid_at(produced_at)
                && !found.is_authority()
                && !found.is_unfollowed()
                && found.usage.is_none_or(|usage| usage.sign)
                && found.is_signed_by(issuer).is_ok()
        });
    let is_signed = std::iter::once(issuer.clone())
        .chain(delegated)
        .filter(|found| is_responder(&responder, found))
        .any(|found| {
            algorithm::verify(&found.key, &algorithm, None, signed.whole, signature).is_ok()
        });
    if !is_signed {
        return Err(Malformed);
    }
    let mut found = None;
    for answer in answers {
        if let Some(answer) = single(answer, certificate, issuer, produced_at)? {
            // Two answers about one certificate: the worse one counts.
            if found.is_none_or(|known: Answer| known.status.is_better_than(answer.status)) {
                found = Some(answer);
            }
        }
    }
    found.ok_or(Malformed)
}

fn is_responder(name: &Item<'_>, certificate: &Certificate) -> bool {
    match name.tag {
        0xa1 => name.body == certificate.subject,
        0xa2 => der::whole(name.body, der::OCTETS)
            .is_ok_and(|key| key.body == algorithm::sha1_name(&certificate.key_bits)),
        _ => false,
    }
}

/// One SingleResponse, when it is about this certificate.
fn single(
    answer: Item<'_>,
    certificate: &Certificate,
    issuer: &Certificate,
    produced_at: i64,
) -> Result<Option<Answer>, Malformed> {
    let mut fields = answer.inside();
    if !is_about(fields.take(der::SEQUENCE)?, certificate, issuer)? {
        return Ok(None);
    }
    let status = fields.any()?;
    let this_update = fields.take(der::TIME)?.time()?;
    let until = match fields.maybe(0xa0)? {
        Some(next) => der::whole(next.body, der::TIME)?.time()?,
        None => this_update.saturating_add(DEFAULT_LIFE),
    };
    let beside = fields.maybe(0xa1)?.map(|list| list.body);
    fields.end()?;
    let status = match status.tag {
        0x80 => Status::Good,
        0xa1 => {
            let mut fields = status.inside();
            let at = fields.take(der::TIME)?.time()?;
            let reason = match fields.maybe(0xa0)? {
                Some(reason) => reason_code(reason.body)?,
                None => None,
            };
            Status::Revoked { at, reason }
        }
        // "Unknown" is not an answer.
        _ => return Err(Malformed),
    };
    let status = with_beside(status, beside);
    if this_update > produced_at.saturating_add(SKEW) || until < this_update {
        return Err(Malformed);
    }
    Ok(usable(status, this_update, until, certificate))
}

/// The status, with what the extensions beside it add.
///
/// The invalidity date is when the key is thought to have left its holder's
/// hands (RFC 5280, 5.3.2). It is often earlier than the day that became
/// known, and then it is the one that counts. An extension that has to be
/// understood and is not makes the whole statement one we cannot use.
fn with_beside(status: Status, extensions: Option<&[u8]>) -> Status {
    let Some(extensions) = extensions else {
        return status;
    };
    let read = || -> Result<Status, Malformed> {
        let mut status = status;
        for (name, critical, value) in read_extensions(extensions)? {
            match (name, &mut status) {
                (REASON, Status::Revoked { reason, .. }) => *reason = reason_code(value)?,
                (INVALID_SINCE, Status::Revoked { at, .. }) => {
                    *at = (*at).min(der::whole(value, der::TIME)?.time()?);
                }
                _ if critical => return Err(Malformed),
                _ => {}
            }
        }
        Ok(status)
    };
    read().unwrap_or(Status::Unclear)
}

/// Once a certificate has ended its issuer may forget it, so a later "good"
/// says nothing.
fn usable(
    status: Status,
    this_update: i64,
    until: i64,
    certificate: &Certificate,
) -> Option<Answer> {
    if status == Status::Good && this_update > certificate.not_after.saturating_add(SKEW) {
        return None;
    }
    Some(Answer {
        status,
        this_update,
        until,
    })
}

/// Whether a CertID names this certificate, by whichever hash it uses.
fn is_about(
    id: Item<'_>,
    certificate: &Certificate,
    issuer: &Certificate,
) -> Result<bool, Malformed> {
    let mut fields = id.inside();
    let algorithm = fields.take(der::SEQUENCE)?;
    let name = fields.take(der::OCTETS)?.body;
    let key = fields.take(der::OCTETS)?.body;
    let serial = fields.take(der::INTEGER)?.body;
    fields.end()?;
    let hash = |bytes: &[u8]| {
        if algorithm
            .inside()
            .take(der::OID)
            .is_ok_and(|oid| oid.body == SHA1)
        {
            Some(algorithm::sha1_name(bytes))
        } else {
            Hash::named(&algorithm).ok().map(|hash| hash.of(bytes))
        }
    };
    Ok(serial == certificate.serial
        && hash(&issuer.subject).as_deref() == Some(name)
        && hash(&issuer.key_bits).as_deref() == Some(key))
}

fn reason_code(value: &[u8]) -> Result<Option<u8>, Malformed> {
    match der::whole(value, der::ENUMERATED)?.body {
        [reason] => Ok(Some(*reason)),
        _ => Err(Malformed),
    }
}

type Extension<'a> = (&'a [u8], bool, &'a [u8]);

fn read_extensions(list: &[u8]) -> Result<Vec<Extension<'_>>, Malformed> {
    der::whole(list, der::SEQUENCE)?
        .inside()
        .all(der::SEQUENCE)?
        .into_iter()
        .map(read_extension)
        .collect()
}

fn read_extension(extension: Item<'_>) -> Result<Extension<'_>, Malformed> {
    let mut fields = extension.inside();
    let name = fields.take(der::OID)?.body;
    let critical = fields
        .maybe(der::BOOLEAN)?
        .is_some_and(|flag| flag.body != [0]);
    let value = fields.take(der::OCTETS)?.body;
    fields.end()?;
    Ok((name, critical, value))
}

/// Read a CRL. Only a full list of the issuer's own certificates counts.
pub(crate) fn crl(bytes: &[u8], certificate: &Certificate, issuer: &Certificate) -> Option<Answer> {
    if bytes.len() > MAX_ANSWER {
        return None;
    }
    read_crl(bytes, certificate, issuer).ok().flatten()
}

fn read_crl(
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
) -> Result<Option<Answer>, Malformed> {
    let mut fields = der::whole(bytes, der::SEQUENCE)?.inside();
    let signed = fields.take(der::SEQUENCE)?;
    let algorithm = fields.take(der::SEQUENCE)?;
    let signature = fields.take(der::BITS)?.bits()?;
    fields.end()?;
    let mut fields = signed.inside();
    fields.maybe(der::INTEGER)?;
    if fields.take(der::SEQUENCE)?.whole != algorithm.whole
        || fields.take(der::SEQUENCE)?.whole != issuer.subject
        || issuer.usage.is_some_and(|usage| !usage.sign_crls)
    {
        return Err(Malformed);
    }
    let this_update = fields.any()?.time()?;
    let until = match fields.peek() {
        Some(der::UTC_TIME | der::TIME) => fields.any()?.time()?,
        _ => this_update.saturating_add(DEFAULT_LIFE),
    };
    let entries = fields.maybe(der::SEQUENCE)?;
    if let Some(extensions) = fields.maybe(0xa0)? {
        for (name, critical, value) in read_extensions(extensions.body)? {
            let is_followed = match name {
                PART_OF => covers(value, certificate)?,
                // It says what changed since a whole list, and a number that
                // is not on it says nothing, critical or not.
                ONLY_CHANGES => false,
                _ => !critical,
            };
            if !is_followed {
                return Err(Malformed);
            }
        }
    }
    fields.end()?;
    algorithm::verify(&issuer.key, &algorithm, None, signed.whole, signature)
        .map_err(|_| Malformed)?;
    let status = match entries {
        Some(entries) => find(entries.inside(), &certificate.serial)?,
        None => None,
    };
    let status = status.unwrap_or(Status::Good);
    Ok(usable(status, this_update, until, certificate))
}

/// What a list says about one number. A list with a part anywhere that has to
/// be understood and is not says nothing about anybody (RFC 5280, 5.3).
fn find(mut entries: Reader<'_>, serial: &[u8]) -> Result<Option<Status>, Malformed> {
    let mut found: Option<Status> = None;
    let mut is_followed = true;
    while !entries.done() {
        let mut entry = entries.take(der::SEQUENCE)?.inside();
        let is_ours = entry.take(der::INTEGER)?.body == serial;
        let since = entry.any()?;
        let beside = entry.maybe(der::SEQUENCE)?.map(|list| list.whole);
        entry.end()?;
        if is_ours {
            let status = Status::Revoked {
                at: since.time()?,
                reason: None,
            };
            let status = with_beside(status, beside);
            if found.is_none_or(|known| known.is_better_than(status)) {
                found = Some(status);
            }
        } else if let Some(beside) = beside {
            is_followed &= is_known(beside)?;
        }
    }
    match (is_followed, found) {
        (true, found) => Ok(found),
        (false, Some(_)) => Ok(Some(Status::Unclear)),
        (false, None) => Err(Malformed),
    }
}

/// Whether nothing beside an entry has to be understood and is not.
fn is_known(extensions: &[u8]) -> Result<bool, Malformed> {
    Ok(read_extensions(extensions)?
        .iter()
        .all(|(name, critical, _)| !critical || *name == REASON || *name == INVALID_SINCE))
}

/// IssuingDistributionPoint: the list may be about users only, or
/// authorities only, or one address among several. It has to be the part this
/// certificate is in.
fn covers(value: &[u8], certificate: &Certificate) -> Result<bool, Malformed> {
    let mut fields = der::whole(value, der::SEQUENCE)?.inside();
    while !fields.done() {
        let field = fields.any()?;
        let is_set = field.body != [0];
        let fits = match field.tag {
            0xa0 => {
                let names = full_names(field.inside())?;
                names
                    .iter()
                    .any(|name| certificate.crl_addresses.contains(name))
            }
            0x81 => !is_set || !certificate.is_authority(),
            0x82 => !is_set || certificate.is_authority(),
            // Some reasons only, other issuers' certificates, attributes.
            _ => !is_set,
        };
        if !fits {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
