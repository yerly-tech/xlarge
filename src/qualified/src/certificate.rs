//! One certificate, and the chain from it to a listed root.

use std::cell::RefCell;
use std::collections::BTreeMap;

use x509_parser::prelude::{FromDer, X509Certificate};

use crate::algorithm::{self, Fault, Hash};
use crate::check::national_id;
use crate::der::{self, Item, Malformed, Reader};
use crate::evidence::Role;
use crate::messages;
use crate::work::{SIGNATURE, Work};

/// A certificate is a few kilobytes. This is far more.
const MAX_CERTIFICATE: usize = 64 * 1024;
/// Certificates between the signer and the root.
const MAX_DEPTH: usize = 6;
/// Signatures checked while a chain is looked for.
const MAX_TRIES: usize = 64;
/// Addresses taken from one certificate.
const MAX_ADDRESSES: usize = 4;

/// id-ce, the prefix of the standard extensions.
const ID_CE: &[u8] = &[0x55, 0x1d];
/// 1.3.6.1.5.5.7
const ID_PKIX: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07];
/// 0.4.0.1862.1, the ETSI statements about qualified certificates.
const ID_QCS: &[u8] = &[0x04, 0x00, 0x8e, 0x46, 0x01];

/// The SHA-256 of a certificate.
pub(crate) type Print = [u8; 32];

/// What a key may be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Usage {
    /// Signing documents: digitalSignature or nonRepudiation.
    pub(crate) sign: bool,
    pub(crate) sign_certificates: bool,
    pub(crate) sign_crls: bool,
}

/// The extended purposes under which people sign documents: any purpose,
/// document signing (RFC 9336), e-mail, and the two Microsoft and Adobe gave
/// their own programs before there was a common one.
const DOCUMENTS: &[&[u8]] = &[
    ANY_PURPOSE,
    &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 3, 36],
    &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 3, 4],
    &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 10, 3, 12],
    &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x2f, 1, 1, 5],
];
/// Purposes only a machine has: a web server, signing programs, stamping, and
/// answering about certificates. They follow 1.3.6.1.5.5.7.3.
const MACHINES: [u8; 4] = [1, 3, 8, 9];
/// Logging on to a server, which people do with the card they sign with.
const LOGGING_ON: u8 = 2;
/// 2.5.29.37.0
const ANY_PURPOSE: &[u8] = &[0x55, 0x1d, 0x25, 0];

/// The extended purposes we ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Purpose {
    /// The certificate names purposes, and whether it insists on them.
    is_named: bool,
    is_critical: bool,
    /// One of them is signing documents, or stamping.
    documents: bool,
    stamps: bool,
    /// One of them is something people do: signing documents or logging on.
    people: bool,
    /// All of them are a machine's.
    only_machines: bool,
    /// Critical, and time stamping and nothing else (RFC 3161, 2.3).
    pub(crate) only_stamps: bool,
    pub(crate) answers_ocsp: bool,
}

impl Purpose {
    /// Whether a person may sign a document with it. Purposes that are not
    /// critical are a hint here: national certificates for signatures list
    /// what else the card does, logging on for one. A certificate for a web
    /// server and nothing else is no hint about a person.
    pub(crate) fn lets_a_person_sign(&self) -> bool {
        self.documents || !self.is_critical && !self.only_machines
    }

    /// Whether an authority with it may stand above such a certificate. What
    /// an authority names holds for all below it, whether it insists or not.
    fn lets_issue_for(&self, role: Role) -> bool {
        !self.is_named
            || match role {
                Role::Signer | Role::Unproven => self.people,
                Role::Stamp => self.stamps,
            }
    }
}

/// The parts of a certificate this crate looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Certificate {
    pub(crate) der: Vec<u8>,
    pub(crate) print: Print,
    pub(crate) serial: Vec<u8>,
    pub(crate) issuer: Vec<u8>,
    pub(crate) subject: Vec<u8>,
    pub(crate) not_before: i64,
    pub(crate) not_after: i64,
    /// The SubjectPublicKeyInfo.
    pub(crate) key: Vec<u8>,
    /// The key alone, the bytes a responder names it by.
    pub(crate) key_bits: Vec<u8>,
    pub(crate) key_id: Option<Vec<u8>>,
    pub(crate) usage: Option<Usage>,
    pub(crate) purpose: Purpose,
    /// Whether it is an authority, and how many may stand below it.
    authority: Option<Option<u64>>,
    /// It has a rule this does not follow: a critical extension, or names its
    /// holder may not write certificates for.
    unfollowed: bool,
    /// It says it is qualified for signatures, and not only for seals.
    pub(crate) qualified: bool,
    pub(crate) national_id: Option<String>,
    pub(crate) ocsp_addresses: Vec<String>,
    pub(crate) crl_addresses: Vec<String>,
}

impl Certificate {
    pub(crate) fn read(der: &[u8]) -> Option<Self> {
        if der.len() > MAX_CERTIFICATE {
            return None;
        }
        let (rest, parsed) = X509Certificate::from_der(der).ok()?;
        if !rest.is_empty() {
            return None;
        }
        // The algorithm is written twice, and only one of them is signed.
        let (_, inner, outer, _) = parts(der).ok()?;
        if inner.whole != outer.whole {
            return None;
        }
        let mut found = Self {
            der: der.to_vec(),
            print: Hash::Sha256.of(der).try_into().ok()?,
            serial: parsed.raw_serial().to_vec(),
            issuer: parsed.issuer().as_raw().to_vec(),
            subject: parsed.subject().as_raw().to_vec(),
            not_before: parsed.validity().not_before.timestamp(),
            not_after: parsed.validity().not_after.timestamp(),
            key: parsed.public_key().raw.to_vec(),
            key_bits: parsed.public_key().subject_public_key.data.to_vec(),
            key_id: None,
            usage: None,
            purpose: Purpose::default(),
            authority: None,
            unfollowed: false,
            qualified: false,
            national_id: national_id(&parsed),
            ocsp_addresses: Vec::new(),
            crl_addresses: Vec::new(),
        };
        let mut seen = Vec::new();
        for extension in parsed.extensions() {
            let oid = extension.oid.as_bytes().to_vec();
            if seen.contains(&oid) {
                return None;
            }
            found
                .extension(&oid, extension.critical, extension.value)
                .ok()?;
            seen.push(oid);
        }
        Some(found)
    }

    fn extension(&mut self, oid: &[u8], critical: bool, value: &[u8]) -> Result<(), Malformed> {
        if let Some(&[number]) = oid.strip_prefix(ID_CE) {
            match number {
                14 => self.key_id = Some(der::whole(value, der::OCTETS)?.body.to_vec()),
                15 => self.usage = Some(usage(value)?),
                19 => self.authority = authority(value)?,
                // Which names an authority may certify (RFC 5280, 4.2.1.10).
                // It should be critical. One that is not is still a rule.
                30 => self.unfollowed = true,
                31 => self.crl_addresses = crl_addresses(value)?,
                37 => self.purpose = purpose(value, critical)?,
                // Names, policies and the issuer's key change nothing here.
                17 | 18 | 32 | 35 => {}
                _ => self.unfollowed |= critical,
            }
            return Ok(());
        }
        match oid.strip_prefix(ID_PKIX) {
            Some([1, 1]) => self.ocsp_addresses = ocsp_addresses(value)?,
            Some([1, 3]) => self.qualified = is_qualified(value)?,
            _ => self.unfollowed |= critical,
        }
        Ok(())
    }

    /// From when to when it is valid.
    pub(crate) fn span(&self) -> (i64, i64) {
        (self.not_before, self.not_after)
    }

    pub(crate) fn is_valid_at(&self, moment: i64) -> bool {
        self.not_before <= moment && moment <= self.not_after
    }

    /// Whether `issuer` signed this certificate.
    pub(crate) fn is_signed_by(&self, issuer: &Self) -> Result<(), Fault> {
        if self.issuer != issuer.subject {
            return Err(Fault::Wrong);
        }
        let (signed, _, algorithm, signature) = parts(&self.der)?;
        algorithm::verify(&issuer.key, &algorithm, None, signed, signature)
    }

    /// Whether this may sign a certificate with `below` authorities under it.
    ///
    /// Below the roots an authority has to say that its key signs
    /// certificates (RFC 5280, 4.2.1.3), and the purposes it names hold for
    /// everybody under it. A root is on the list because the caller put it
    /// there: old ones say nothing about their key, and what one says counts.
    fn may_issue(&self, below: u64, is_root: bool, role: Role) -> bool {
        let signs = match self.usage {
            Some(usage) => usage.sign_certificates,
            None => is_root,
        };
        self.authority
            .is_some_and(|limit| limit.is_none_or(|limit| below <= limit))
            && signs
            && (is_root || self.purpose.lets_issue_for(role))
    }

    /// Whether it has a rule this crate does not follow.
    pub(crate) fn is_unfollowed(&self) -> bool {
        self.unfollowed
    }

    pub(crate) fn is_authority(&self) -> bool {
        self.authority.is_some()
    }
}

/// The signed part, the algorithm inside it, the one beside it, the signature.
type Parts<'a> = (&'a [u8], Item<'a>, Item<'a>, &'a [u8]);

/// Whether these bytes are one certificate, whatever it says.
pub(crate) fn is_certificate(bytes: &[u8]) -> bool {
    parts(bytes).is_ok()
}

fn parts(certificate: &[u8]) -> Result<Parts<'_>, Malformed> {
    let mut fields = der::whole(certificate, der::SEQUENCE)?.inside();
    let signed = fields.take(der::SEQUENCE)?;
    let algorithm = fields.take(der::SEQUENCE)?;
    let signature = fields.take(der::BITS)?.bits()?;
    fields.end()?;
    let mut inner = signed.inside();
    inner.maybe(0xa0)?;
    inner.take(der::INTEGER)?;
    let named = inner.take(der::SEQUENCE)?;
    Ok((signed.whole, named, algorithm, signature))
}

fn usage(value: &[u8]) -> Result<Usage, Malformed> {
    let (_, flags) = der::whole(value, der::BITS)?
        .body
        .split_first()
        .ok_or(Malformed)?;
    let first = flags.first().copied().unwrap_or(0);
    Ok(Usage {
        sign: first & 0b1100_0000 != 0,
        sign_certificates: first & 0b0000_0100 != 0,
        sign_crls: first & 0b0000_0010 != 0,
    })
}

fn authority(value: &[u8]) -> Result<Option<Option<u64>>, Malformed> {
    let mut fields = der::whole(value, der::SEQUENCE)?.inside();
    let is_authority = fields
        .maybe(der::BOOLEAN)?
        .is_some_and(|flag| flag.body != [0]);
    let limit = fields
        .maybe(der::INTEGER)?
        .map(|limit| limit.number())
        .transpose()?;
    Ok(is_authority.then_some(limit))
}

fn purpose(value: &[u8], critical: bool) -> Result<Purpose, Malformed> {
    let purposes = der::whole(value, der::SEQUENCE)?.inside().all(der::OID)?;
    let is = |item: &Item<'_>, last: u8| item.body.strip_prefix(ID_PKIX) == Some(&[3, last]);
    let any = purposes.iter().any(|item| item.body == ANY_PURPOSE);
    let documents = purposes.iter().any(|item| DOCUMENTS.contains(&item.body));
    Ok(Purpose {
        is_named: true,
        is_critical: critical,
        documents,
        people: documents || purposes.iter().any(|item| is(item, LOGGING_ON)),
        only_machines: purposes
            .iter()
            .all(|item| MACHINES.iter().any(|last| is(item, *last))),
        stamps: any || purposes.iter().any(|item| is(item, 8)),
        only_stamps: critical && matches!(&purposes[..], [only] if is(only, 8)),
        answers_ocsp: purposes.iter().any(|item| is(item, 9)),
    })
}

/// QCStatements (ETSI EN 319 412-5): compliance, and when the certificate
/// says what it is for, signatures among it.
fn is_qualified(value: &[u8]) -> Result<bool, Malformed> {
    let mut complies = false;
    let mut signs = true;
    for statement in der::whole(value, der::SEQUENCE)?
        .inside()
        .all(der::SEQUENCE)?
    {
        let mut fields = statement.inside();
        match fields.take(der::OID)?.body.strip_prefix(ID_QCS) {
            Some([1]) => complies = true,
            Some([6]) => {
                let kinds = fields.take(der::SEQUENCE)?.inside().all(der::OID)?;
                signs = kinds
                    .iter()
                    .any(|kind| kind.body.strip_prefix(ID_QCS) == Some(&[6, 1]));
            }
            _ => {}
        }
    }
    Ok(complies && signs)
}

/// The web address in a GeneralName.
fn address(name: &Item<'_>) -> Option<String> {
    let text = (name.tag == 0x86).then(|| std::str::from_utf8(name.body).ok())??;
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then(|| text.to_string())
}

fn ocsp_addresses(value: &[u8]) -> Result<Vec<String>, Malformed> {
    let mut found = Vec::new();
    for access in der::whole(value, der::SEQUENCE)?
        .inside()
        .all(der::SEQUENCE)?
    {
        let mut fields = access.inside();
        let is_ocsp = fields.take(der::OID)?.body.strip_prefix(ID_PKIX) == Some(&[48, 1]);
        let name = fields.any()?;
        if is_ocsp && found.len() < MAX_ADDRESSES {
            found.extend(address(&name));
        }
    }
    Ok(found)
}

fn crl_addresses(value: &[u8]) -> Result<Vec<String>, Malformed> {
    let mut found = Vec::new();
    for point in der::whole(value, der::SEQUENCE)?
        .inside()
        .all(der::SEQUENCE)?
    {
        if let Some(name) = point.inside().maybe(0xa0)? {
            found.extend(full_names(name.inside())?);
        }
    }
    found.truncate(MAX_ADDRESSES);
    Ok(found)
}

/// The web addresses in a DistributionPointName.
pub(crate) fn full_names(mut name: Reader<'_>) -> Result<Vec<String>, Malformed> {
    let mut found = Vec::new();
    if let Some(names) = name.maybe(0xa0)? {
        let mut names = names.inside();
        while !names.done() {
            found.extend(address(&names.any()?));
        }
    }
    Ok(found)
}

/// The signatures between certificates, each checked once.
pub(crate) struct Links<'w> {
    work: &'w Work,
    known: RefCell<BTreeMap<(Print, Print), Result<(), Fault>>>,
}

impl<'w> Links<'w> {
    pub(crate) fn new(work: &'w Work) -> Self {
        Self {
            work,
            known: RefCell::default(),
        }
    }

    /// Whether `issuer` signed `certificate`. Nothing when there is no work
    /// left to find out.
    fn hold(&self, certificate: &Certificate, issuer: &Certificate) -> Option<Result<(), Fault>> {
        let pair = (certificate.print, issuer.print);
        if let Some(known) = self.known.borrow().get(&pair) {
            return Some(*known);
        }
        self.work.spend(SIGNATURE).ok()?;
        let found = certificate.is_signed_by(issuer);
        self.known.borrow_mut().insert(pair, found);
        Some(found)
    }

    /// The certificates from `leaf` to a listed root, both included.
    ///
    /// Every link is checked at `moment`: the signature, the dates, the right
    /// to issue and the length of the path. The refusal is the nearest miss.
    pub(crate) fn chain(
        &self,
        leaf: &Certificate,
        pool: &[Certificate],
        roots: &[Certificate],
        moment: i64,
        role: Role,
    ) -> Result<Vec<Certificate>, &'static str> {
        let mut search = Search {
            links: self,
            pool,
            roots,
            moment,
            role,
            tries: 0,
            miss: messages::NOT_ON_THE_LIST,
        };
        let mut path = vec![leaf.clone()];
        if search.climb(&mut path) {
            Ok(path)
        } else {
            Err(search.miss)
        }
    }
}

/// One chain, looked for on its own.
#[cfg(test)]
pub(crate) fn chain(
    leaf: &Certificate,
    pool: &[Certificate],
    roots: &[Certificate],
    moment: i64,
    role: Role,
) -> Result<Vec<Certificate>, &'static str> {
    Links::new(&Work::new()).chain(leaf, pool, roots, moment, role)
}

struct Search<'a> {
    links: &'a Links<'a>,
    pool: &'a [Certificate],
    roots: &'a [Certificate],
    moment: i64,
    role: Role,
    tries: usize,
    miss: &'static str,
}

impl Search<'_> {
    fn climb(&mut self, path: &mut Vec<Certificate>) -> bool {
        let Some(last) = path.last().cloned() else {
            return false;
        };
        let below = path.len() as u64 - 1;
        let (roots, pool) = (self.roots, self.pool);
        let listed = roots.iter().map(|root| (root, true));
        for (issuer, is_root) in listed.chain(pool.iter().map(|other| (other, false))) {
            if issuer.subject != last.issuer
                || path.contains(issuer)
                || !is_root && path.len() >= MAX_DEPTH
                || !issuer.may_issue(below, is_root, self.role)
            {
                continue;
            }
            self.tries += 1;
            if self.tries > MAX_TRIES {
                return false;
            }
            let Some(signed) = self.links.hold(&last, issuer) else {
                self.miss = messages::TOO_LARGE;
                return false;
            };
            match signed {
                Ok(()) => {}
                Err(Fault::Weak) => {
                    self.miss = messages::WEAK;
                    continue;
                }
                Err(Fault::Unknown) => {
                    self.miss = messages::NOT_CHECKED_YET;
                    continue;
                }
                Err(Fault::Wrong) => continue,
            }
            // It is the issuer, and it has a rule for what is below it that
            // we would have to pass over.
            if issuer.is_unfollowed() {
                self.miss = messages::NOT_CHECKED_YET;
                continue;
            }
            path.push(issuer.clone());
            if is_root {
                if path.iter().all(|link| link.is_valid_at(self.moment)) {
                    return true;
                }
                self.miss = messages::OUTSIDE_DATES;
            } else if self.climb(path) {
                return true;
            }
            path.pop();
        }
        false
    }
}
