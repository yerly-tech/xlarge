//! Whether a certificate was good at a moment, and what proves it.
//!
//! The answers come from the network while a file is being taken in, and from
//! the file itself ever after. The judgement is the same.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};

use crate::certificate::{Certificate, Links, Print};
use crate::check::Refusal;
use crate::messages;
use crate::pdf::Evidence;
use crate::revocation::{self, Answer, List, Signers, Span, Status};
use crate::work::{SIGNATURE, Work};

/// Where revocation answers come from. This crate opens no socket.
///
/// The addresses are the certificate's own, and are asked only once its chain
/// reaches a listed root. `None` means that nobody answered, which is never
/// taken for "good".
pub trait Answers {
    /// The body of the response to an OCSP question sent to `address`.
    fn ocsp(&self, address: &str, question: &[u8]) -> Option<Vec<u8>>;
    /// The CRL at `address`.
    fn crl(&self, address: &str) -> Option<Vec<u8>>;
}

/// One answer the file carries.
#[derive(Debug, Clone)]
pub(crate) struct Piece<'a> {
    pub(crate) kind: Evidence,
    pub(crate) bytes: Cow<'a, [u8]>,
    /// The time of the first stamp over it.
    pub(crate) stamped: Option<i64>,
}

/// Something to write into the file.
pub(crate) type Found = Vec<(Evidence, Rc<[u8]>)>;

/// The certificate whose standing is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Signer,
    /// The signer, when no trusted time says how old the signature is.
    Unproven,
    /// A stamp loses its worth when its key may have been stolen, even if
    /// that came to light after the stamp (RFC 3161, 4).
    Stamp,
}

/// A certificate and its issuer.
type Pair = (Print, Print);

/// An answer in the file and the time of the first stamp over it.
type Carried = Rc<[(Answer, Option<i64>)]>;

/// A list in the file as one issuer's, or that it is not that issuer's.
type Listed = Option<Rc<List>>;

/// An answer of the network, and what to write into the file for it.
type Given = (Answer, Evidence, Rc<[u8]>);

/// What the network said about one certificate.
#[derive(Default)]
struct Asked {
    answers: Vec<Given>,
    /// Nobody had a usable answer, so nobody is asked again.
    is_over: bool,
}

/// One question about one file. Each signature, each answer and each list is
/// read and checked once, however many stamps lean on it.
pub(crate) struct Court<'a> {
    carried: &'a [Piece<'a>],
    network: Option<&'a dyn Answers>,
    pool: &'a [Certificate],
    now: i64,
    work: &'a Work,
    links: Links<'a>,
    /// The numbers a list may be asked about.
    numbers: BTreeSet<Vec<u8>>,
    about: RefCell<BTreeMap<Pair, Carried>>,
    lists: RefCell<BTreeMap<(usize, Print), Listed>>,
    /// Who signed an answer in the file, for one issuer, or nobody.
    signed: RefCell<BTreeMap<(usize, Print), Option<Span>>>,
    asked: RefCell<BTreeMap<Pair, Asked>>,
}

impl<'a> Court<'a> {
    pub(crate) fn new(
        carried: &'a [Piece<'a>],
        network: Option<&'a dyn Answers>,
        pool: &'a [Certificate],
        now: i64,
        work: &'a Work,
    ) -> Self {
        Self {
            carried,
            network,
            pool,
            now,
            work,
            links: Links::new(work),
            numbers: pool.iter().map(|found| found.serial.clone()).collect(),
            about: RefCell::default(),
            lists: RefCell::default(),
            signed: RefCell::default(),
            asked: RefCell::default(),
        }
    }

    /// The chain from `leaf` to a listed root, by its signatures and dates.
    pub(crate) fn chain(
        &self,
        leaf: &Certificate,
        roots: &[Certificate],
        moment: i64,
        role: Role,
    ) -> Result<Vec<Certificate>, Refusal> {
        self.links
            .chain(leaf, self.pool, roots, moment, role)
            .map_err(Refusal::new)
    }

    /// The chain from `leaf` to a listed root, good at `moment`, and what
    /// was fetched to know it.
    pub(crate) fn try_chain(
        &self,
        leaf: &Certificate,
        roots: &[Certificate],
        moment: i64,
        role: Role,
    ) -> Result<(Vec<Certificate>, Found), Refusal> {
        let path = self.chain(leaf, roots, moment, role)?;
        let mut found = Found::new();
        for link in path.windows(2) {
            found.extend(self.standing(&link[0], &link[1], moment, role)?);
        }
        Ok((path, found))
    }

    /// Every usable answer is heard. One "revoked" outweighs any "good".
    fn standing(
        &self,
        certificate: &Certificate,
        issuer: &Certificate,
        moment: i64,
        role: Role,
    ) -> Result<Found, Refusal> {
        let mut heard: Vec<Answer> = Vec::new();
        let mut found = Found::new();
        if let Some(network) = self.network
            && let Some((answer, kind, bytes)) = self.ask(network, certificate, issuer, moment)?
        {
            heard.push(answer);
            found.push((kind, bytes));
        }
        for (answer, stamped) in self.carried_about(certificate, issuer)?.iter() {
            // Whoever gave an answer has to be in date when it is used: when
            // it was stamped, or, for the evidence of the last stamp, which
            // nothing covers yet, at the moment it is about.
            let (known, used) = match (stamped, role) {
                (Some(at), _) => (*at, *at),
                // Evidence no stamp covers proves nothing about the signer
                // once the network is gone.
                (None, Role::Signer | Role::Unproven) if self.network.is_none() => continue,
                (None, _) => (self.now, moment),
            };
            if answer.is_about_for(moment, known, used) {
                heard.push(*answer);
            }
        }
        if heard.is_empty() {
            return Err(Refusal::new(messages::REVOCATION_UNKNOWN));
        }
        if heard.iter().any(|answer| is_against(answer, moment, role)) {
            return Err(Refusal::new(messages::REVOKED));
        }
        if heard.iter().any(|answer| answer.status == Status::Unclear) {
            return Err(Refusal::new(messages::REVOCATION_UNKNOWN));
        }
        Ok(found)
    }

    /// What the file carries about this certificate from this issuer.
    fn carried_about(
        &self,
        certificate: &Certificate,
        issuer: &Certificate,
    ) -> Result<Carried, Refusal> {
        let pair = (certificate.print, issuer.print);
        if let Some(known) = self.about.borrow().get(&pair) {
            return Ok(known.clone());
        }
        let mut about = Vec::new();
        for (index, piece) in self.carried.iter().enumerate() {
            let answer = match piece.kind {
                Evidence::Ocsp => {
                    self.work.bytes(piece.bytes.len())?;
                    let signer = if revocation::mentions(&piece.bytes, certificate) {
                        self.signer_of(index, issuer)?
                    } else {
                        None
                    };
                    signer.and_then(|signer| {
                        revocation::ocsp_by(signer, &piece.bytes, certificate, issuer, None)
                    })
                }
                Evidence::Crl => self
                    .list(index, certificate, issuer)?
                    .and_then(|list| list.about(certificate)),
                Evidence::Certificate => None,
            };
            about.extend(answer.map(|answer| (answer, piece.stamped)));
        }
        let about: Carried = about.into();
        self.about.borrow_mut().insert(pair, about.clone());
        Ok(about)
    }

    /// Who signed an answer in the file. It is found out once for all the
    /// certificates of one issuer.
    fn signer_of(&self, index: usize, issuer: &Certificate) -> Result<Option<Span>, Refusal> {
        let place = (index, issuer.print);
        if let Some(known) = self.signed.borrow().get(&place) {
            return Ok(*known);
        }
        let signer = self.who_signed(&self.carried[index].bytes, issuer)?;
        self.signed.borrow_mut().insert(place, signer);
        Ok(signer)
    }

    /// Who signed an answer, for the price of the signatures that are checked.
    fn who_signed(&self, bytes: &[u8], issuer: &Certificate) -> Result<Option<Span>, Refusal> {
        let Some(signers) = Signers::read(bytes, issuer) else {
            return Ok(None);
        };
        self.work.spend(signers.signatures() * SIGNATURE)?;
        Ok(signers.who_signed(issuer))
    }

    /// A list in the file, when this issuer signed it.
    fn list(
        &self,
        index: usize,
        certificate: &Certificate,
        issuer: &Certificate,
    ) -> Result<Option<Rc<List>>, Refusal> {
        let place = (index, issuer.print);
        // A number nobody expected is looked up by itself.
        let is_expected = self.numbers.contains(&certificate.serial);
        if is_expected && let Some(known) = self.lists.borrow().get(&place) {
            return Ok(known.clone());
        }
        let bytes = &self.carried[index].bytes;
        let mut list = None;
        if revocation::is_list_of(bytes, issuer) {
            self.work.spend(SIGNATURE + 2 * bytes.len() as u64)?;
            let one = BTreeSet::from([certificate.serial.clone()]);
            let numbers = if is_expected { &self.numbers } else { &one };
            list = List::read(bytes, issuer, numbers).map(Rc::new);
        }
        if is_expected {
            self.lists.borrow_mut().insert(place, list.clone());
        }
        Ok(list)
    }

    /// The network's answer for this moment. One that was given for another
    /// moment is used again when it fits this one too.
    fn ask(
        &self,
        network: &dyn Answers,
        certificate: &Certificate,
        issuer: &Certificate,
        moment: i64,
    ) -> Result<Option<Given>, Refusal> {
        let pair = (certificate.print, issuer.print);
        let mut asked = self.asked.borrow_mut().remove(&pair).unwrap_or_default();
        let fitting = |asked: &Asked| {
            let mut answers = asked.answers.iter();
            answers
                .find(|(answer, ..)| answer.is_about(moment, self.now))
                .cloned()
        };
        let mut found = fitting(&asked);
        if found.is_none() && !asked.is_over {
            self.round(network, certificate, issuer, moment, &mut asked)?;
            found = fitting(&asked);
            asked.is_over = found.is_none();
        }
        self.asked.borrow_mut().insert(pair, asked);
        Ok(found)
    }

    /// The responders first, then the lists, until one answers.
    fn round(
        &self,
        network: &dyn Answers,
        certificate: &Certificate,
        issuer: &Certificate,
        moment: i64,
        asked: &mut Asked,
    ) -> Result<(), Refusal> {
        for address in &certificate.ocsp_addresses {
            let nonce = random()?;
            let question = revocation::question(certificate, issuer, &nonce);
            let Some(bytes) = network.ocsp(address, &question) else {
                continue;
            };
            let signer = self.who_signed(&bytes, issuer)?;
            let answer = signer.and_then(|signer| {
                revocation::ocsp_by(signer, &bytes, certificate, issuer, Some(&nonce))
            });
            if let Some(answer) = answer {
                asked.answers.push((answer, Evidence::Ocsp, bytes.into()));
                if answer.is_about(moment, self.now) {
                    return Ok(());
                }
            }
        }
        for address in &certificate.crl_addresses {
            let Some(bytes) = network.crl(address) else {
                continue;
            };
            self.work.spend(SIGNATURE + 2 * bytes.len() as u64)?;
            if let Some(answer) = revocation::crl(&bytes, certificate, issuer) {
                asked.answers.push((answer, Evidence::Crl, bytes.into()));
                if answer.is_about(moment, self.now) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// Whether a revocation spoils what was done at `moment`.
///
/// ETSI EN 319 102-1 V1.3.1, 5.5.4, step 4 a: a signature outlives a revocation
/// only when a trusted time before it says the signature was there. Without one
/// the best time known is now, so a key that was stolen counts as stolen from
/// the start, also when the answer names a later hour.
fn is_against(answer: &Answer, moment: i64, role: Role) -> bool {
    // The time is the earlier one of the revocation and of the day the key
    // is thought to have been stolen.
    let Status::Revoked { at, reason } = answer.status else {
        return false;
    };
    // Affiliation changed, superseded, out of use, privilege withdrawn: the
    // key was in good hands until then.
    let harmless = matches!(reason, Some(3 | 4 | 5 | 9));
    at <= moment || role != Role::Signer && !harmless
}

/// Sixteen random bytes that are a positive number of that length.
pub(crate) fn random() -> Result<[u8; 16], Refusal> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Refusal::new(messages::REVOCATION_UNKNOWN))?;
    bytes[0] = bytes[0] & 0x7f | 0x40;
    Ok(bytes)
}
