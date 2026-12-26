//! OCSP answers and CRLs, checked and not believed.
//!
//! An answer counts when the certificate's issuer signed it, or a responder
//! the issuer delegated, when it is about this certificate, and when it is in
//! date for the moment asked about. Anything else is no answer, and no answer
//! is never "good".

use std::collections::{BTreeMap, BTreeSet};

use crate::algorithm::{self, Hash, SHA1};
use crate::certificate::{Certificate, full_names};
use crate::der::{self, Item, Malformed, Reader};

/// How far two clocks may be apart.
const SKEW: i64 = 5 * 60;
/// How long an answer that names no next one is in date.
const DEFAULT_LIFE: i64 = 24 * 3600;
/// The longest list that is read. National CRLs run to several megabytes.
const MAX_LIST: usize = 24 * 1024 * 1024;
/// The longest OCSP answer. Real ones are a few kilobytes, with the
/// responder's certificates.
const MAX_OCSP: usize = 128 * 1024;
/// Certificates that are read beside an OCSP answer. A real one carries its
/// responder's and at most the one above it.
const MAX_BESIDE: usize = 4;
/// Those of them that may be the responder's: a renewed one has the same name.
const MAX_RESPONDERS: usize = 2;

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

/// The first and the last moment of something.
pub(crate) type Span = (i64, i64);

/// The dates of an answer, of either kind. The rules about them are here and
/// nowhere else. An answer that breaks one is no answer, so it says neither
/// "good" nor anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dates {
    this_update: i64,
    until: i64,
    /// When it was signed. For a list that is the day it is of.
    produced_at: i64,
    /// The certificate that signed it.
    signer: Span,
    /// The certificate it is about.
    about: Span,
}

/// Whether two clocks may agree on this order.
pub(crate) fn is_not_after(earlier: i64, later: i64) -> bool {
    earlier <= later.saturating_add(SKEW)
}

impl Dates {
    /// Whether an honest answer can have these dates, whenever it is read. The
    /// two ends are of one clock, so there is nothing to forgive.
    fn are_in_order(&self, status: Status) -> bool {
        self.this_update <= self.until
            && is_not_after(self.this_update, self.produced_at)
            // Before a certificate began, nobody could say what became of it.
            && is_not_after(self.about.0, self.this_update)
            && self.signer.0 <= self.produced_at
            && self.produced_at <= self.signer.1
            // Once it has ended its issuer may forget it.
            && (status != Status::Good || is_not_after(self.this_update, self.about.1))
    }

    /// Whether the answer says something about `moment` and was there at
    /// `known`: it was in date at the moment, or was given after it. Who
    /// signed it has to be in date at `used`.
    fn fit(&self, moment: i64, known: i64, used: i64) -> bool {
        is_not_after(self.this_update, known)
            && is_not_after(self.produced_at, known)
            && (self.this_update >= moment || self.until >= moment)
            && is_not_after(self.signer.0, used)
            && is_not_after(used, self.signer.1)
    }
}

/// A usable answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: Status,
    dates: Dates,
}

impl Answer {
    fn new(status: Status, dates: Dates) -> Option<Self> {
        dates.are_in_order(status).then_some(Self { status, dates })
    }

    /// Whether it can be heard about `moment` by somebody who has it since
    /// `known` and uses it then.
    pub(crate) fn is_about(&self, moment: i64, known: i64) -> bool {
        self.is_about_for(moment, known, known)
    }

    /// The same when it is used for another time than it was known at.
    pub(crate) fn is_about_for(&self, moment: i64, known: i64, used: i64) -> bool {
        self.dates.fit(moment, known, used)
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
#[cfg(test)]
pub(crate) fn ocsp(
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
    nonce: Option<&[u8]>,
) -> Option<Answer> {
    let signer = Signers::read(bytes, issuer)?.who_signed(issuer)?;
    ocsp_by(signer, bytes, certificate, issuer, nonce)
}

/// The same when it is known who signed the answer.
pub(crate) fn ocsp_by(
    signer: Span,
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
    nonce: Option<&[u8]>,
) -> Option<Answer> {
    read_ocsp(signer, bytes, certificate, issuer, nonce).ok()
}

/// An OCSP answer, and those who may have signed it by what they say.
pub(crate) struct Signers<'a> {
    basic: Basic<'a>,
    /// The issuer itself may be the one.
    issuer: bool,
    delegates: Vec<Certificate>,
}

impl<'a> Signers<'a> {
    pub(crate) fn read(bytes: &'a [u8], issuer: &Certificate) -> Option<Self> {
        let basic = Basic::read(bytes).ok()?;
        let delegates = basic
            .beside
            .iter()
            .take(MAX_BESIDE)
            .filter_map(|item| Certificate::read(item.whole))
            .filter(|found| {
                is_responder(&basic.responder, found)
                    && found.issuer == issuer.subject
                    && found.purpose.answers_ocsp
                    && found.is_valid_at(basic.produced_at)
                    && !found.is_authority()
                    && !found.is_unfollowed()
                    && found.usage.is_none_or(|usage| usage.sign)
            })
            .take(MAX_RESPONDERS)
            .collect();
        Some(Self {
            issuer: is_responder(&basic.responder, issuer),
            basic,
            delegates,
        })
    }

    /// How many signatures are checked at most to find out.
    pub(crate) fn signatures(&self) -> u64 {
        u64::from(self.issuer) + 2 * self.delegates.len() as u64
    }

    /// From when to when the certificate of whoever signed it is valid.
    pub(crate) fn who_signed(&self, issuer: &Certificate) -> Option<Span> {
        let signed = |by: &Certificate| {
            let Basic {
                signed, signature, ..
            } = &self.basic;
            algorithm::verify(
                &by.key,
                &self.basic.algorithm,
                None,
                signed.whole,
                signature,
            )
            .is_ok()
        };
        if self.issuer && signed(issuer) {
            return Some(issuer.span());
        }
        self.delegates
            .iter()
            .find(|found| signed(found) && found.is_signed_by(issuer).is_ok())
            .map(Certificate::span)
    }
}

/// Whether an answer names this certificate's number at all. This is asked
/// before anybody's signature is checked.
pub(crate) fn mentions(bytes: &[u8], certificate: &Certificate) -> bool {
    Basic::read(bytes).is_ok_and(|basic| {
        basic.answers.iter().any(|answer| {
            let id = answer.inside().take(der::SEQUENCE);
            id.is_ok_and(|id| is_number(id, certificate))
        })
    })
}

fn is_number(id: Item<'_>, certificate: &Certificate) -> bool {
    let mut fields = id.inside();
    let mut last = None;
    while let Ok(field) = fields.any() {
        last = Some(field);
    }
    last.is_some_and(|number| number.tag == der::INTEGER && number.body == certificate.serial)
}

/// The parts of a basic OCSP answer.
struct Basic<'a> {
    signed: Item<'a>,
    algorithm: Item<'a>,
    signature: &'a [u8],
    /// Certificates beside the answer.
    beside: Vec<Item<'a>>,
    responder: Item<'a>,
    produced_at: i64,
    answers: Vec<Item<'a>>,
    extensions: Option<Item<'a>>,
}

impl<'a> Basic<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, Malformed> {
        if bytes.len() > MAX_OCSP {
            return Err(Malformed);
        }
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
        let found = Self {
            signed,
            algorithm,
            signature,
            beside,
            responder: fields.any()?,
            produced_at: fields.take(der::TIME)?.time()?,
            answers: fields.take(der::SEQUENCE)?.inside().all(der::SEQUENCE)?,
            extensions: fields.maybe(0xa1)?,
        };
        fields.end()?;
        Ok(found)
    }
}

fn read_ocsp(
    signer: Span,
    bytes: &[u8],
    certificate: &Certificate,
    issuer: &Certificate,
    nonce: Option<&[u8]>,
) -> Result<Answer, Malformed> {
    let Basic {
        produced_at,
        answers,
        extensions,
        ..
    } = Basic::read(bytes)?;
    if let Some(extensions) = extensions {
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

    let mut found = None;
    for answer in answers {
        if let Some(answer) = single(answer, certificate, issuer, produced_at, signer)? {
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
    signer: Span,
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
    let dates = Dates {
        this_update,
        until,
        produced_at,
        signer,
        about: certificate.span(),
    };
    Answer::new(status, dates).map(Some).ok_or(Malformed)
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
    let number = BTreeSet::from([certificate.serial.clone()]);
    List::read(bytes, issuer, &number)?.about(certificate)
}

/// Whether these bytes are one OCSP answer, whatever it says.
pub(crate) fn is_answer(bytes: &[u8]) -> bool {
    Basic::read(bytes).is_ok()
}

/// Whether these bytes are one list, whatever it says.
pub(crate) fn is_list(bytes: &[u8]) -> bool {
    let read = || {
        let mut fields = ListParts::read(bytes)?.rest;
        fields.any()?.time()?;
        if let Some(der::UTC_TIME | der::TIME) = fields.peek() {
            fields.any()?.time()?;
        }
        fields.maybe(der::SEQUENCE)?;
        fields.maybe(0xa0)?;
        fields.end()
    };
    read().is_ok()
}

/// Whether a list says it is this issuer's. Whether it is, the signature says.
pub(crate) fn is_list_of(bytes: &[u8], issuer: &Certificate) -> bool {
    ListParts::read(bytes).is_ok_and(|parts| parts.issuer.whole == issuer.subject)
}

struct ListParts<'a> {
    signed: Item<'a>,
    algorithm: Item<'a>,
    signature: &'a [u8],
    issuer: Item<'a>,
    /// What follows the issuer's name.
    rest: Reader<'a>,
}

impl<'a> ListParts<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, Malformed> {
        if bytes.len() > MAX_LIST {
            return Err(Malformed);
        }
        let mut fields = der::whole(bytes, der::SEQUENCE)?.inside();
        let signed = fields.take(der::SEQUENCE)?;
        let algorithm = fields.take(der::SEQUENCE)?;
        let signature = fields.take(der::BITS)?.bits()?;
        fields.end()?;
        let mut rest = signed.inside();
        rest.maybe(der::INTEGER)?;
        if rest.take(der::SEQUENCE)?.whole != algorithm.whole {
            return Err(Malformed);
        }
        Ok(Self {
            signed,
            algorithm,
            signature,
            issuer: rest.take(der::SEQUENCE)?,
            rest,
        })
    }
}

/// A list whose signature holds, and what it says about the numbers that may
/// be asked. A list is long, so it is read once for all of them.
pub(crate) struct List {
    this_update: i64,
    until: i64,
    issuer: Span,
    /// The part of the issuer's certificates it is about.
    part: Option<Vec<u8>>,
    revoked: BTreeMap<Vec<u8>, Status>,
    is_followed: bool,
}

impl List {
    pub(crate) fn read(
        bytes: &[u8],
        issuer: &Certificate,
        numbers: &BTreeSet<Vec<u8>>,
    ) -> Option<Self> {
        Self::read_all(bytes, issuer, numbers).ok()
    }

    fn read_all(
        bytes: &[u8],
        issuer: &Certificate,
        numbers: &BTreeSet<Vec<u8>>,
    ) -> Result<Self, Malformed> {
        let parts = ListParts::read(bytes)?;
        if parts.issuer.whole != issuer.subject
            || issuer.usage.is_some_and(|usage| !usage.sign_crls)
        {
            return Err(Malformed);
        }
        let mut fields = parts.rest;
        let this_update = fields.any()?.time()?;
        let until = match fields.peek() {
            Some(der::UTC_TIME | der::TIME) => fields.any()?.time()?,
            _ => this_update.saturating_add(DEFAULT_LIFE),
        };
        let entries = fields.maybe(der::SEQUENCE)?;
        let mut part = None;
        if let Some(extensions) = fields.maybe(0xa0)? {
            for (name, critical, value) in read_extensions(extensions.body)? {
                match name {
                    PART_OF => part = Some(value.to_vec()),
                    // It says what changed since a whole list, and a number
                    // that is not on it says nothing, critical or not.
                    ONLY_CHANGES => return Err(Malformed),
                    _ if critical => return Err(Malformed),
                    _ => {}
                }
            }
        }
        fields.end()?;
        algorithm::verify(
            &issuer.key,
            &parts.algorithm,
            None,
            parts.signed.whole,
            parts.signature,
        )
        .map_err(|_| Malformed)?;
        let mut list = Self {
            this_update,
            until,
            issuer: issuer.span(),
            part,
            revoked: BTreeMap::new(),
            is_followed: true,
        };
        if let Some(entries) = entries {
            list.enter(entries.inside(), numbers)?;
        }
        Ok(list)
    }

    fn enter(
        &mut self,
        mut entries: Reader<'_>,
        numbers: &BTreeSet<Vec<u8>>,
    ) -> Result<(), Malformed> {
        while !entries.done() {
            let mut entry = entries.take(der::SEQUENCE)?.inside();
            let number = entry.take(der::INTEGER)?.body;
            let since = entry.any()?;
            let beside = entry.maybe(der::SEQUENCE)?.map(|list| list.whole);
            entry.end()?;
            if let Some(beside) = beside {
                self.is_followed &= is_known(beside)?;
            }
            if numbers.contains(number) {
                let status = Status::Revoked {
                    at: since.time()?,
                    reason: None,
                };
                let status = with_beside(status, beside);
                let known = self.revoked.get(number);
                if known.is_none_or(|known| known.is_better_than(status)) {
                    self.revoked.insert(number.to_vec(), status);
                }
            }
        }
        Ok(())
    }

    /// What the list says about one certificate. A list with a part anywhere
    /// that has to be understood and is not says "good" about nobody (RFC
    /// 5280, 5.3).
    pub(crate) fn about(&self, certificate: &Certificate) -> Option<Answer> {
        if let Some(part) = &self.part
            && !covers(part, certificate).unwrap_or(false)
        {
            return None;
        }
        let status = match (self.is_followed, self.revoked.get(&certificate.serial)) {
            (true, status) => status.copied().unwrap_or(Status::Good),
            (false, Some(_)) => Status::Unclear,
            (false, None) => return None,
        };
        let dates = Dates {
            this_update: self.this_update,
            until: self.until,
            produced_at: self.this_update,
            signer: self.issuer,
            about: certificate.span(),
        };
        Answer::new(status, dates)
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
