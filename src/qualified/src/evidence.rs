//! Whether a certificate was good at a moment, and what proves it.
//!
//! The answers come from the network while a file is being taken in, and from
//! the file itself ever after. The judgement is the same.

use aws_lc_rs::rand::{SecureRandom, SystemRandom};

use crate::certificate::{Certificate, chain};
use crate::check::Refusal;
use crate::messages;
use crate::pdf::Evidence;
use crate::revocation::{self, Answer, SKEW, Status};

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
pub(crate) struct Piece {
    pub(crate) kind: Evidence,
    pub(crate) bytes: Vec<u8>,
    /// The time of the first stamp over it.
    pub(crate) stamped: Option<i64>,
}

/// Something to write into the file.
pub(crate) type Found = Vec<(Evidence, Vec<u8>)>;

/// The certificate whose standing is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Signer,
    /// A stamp loses its worth when its key may have been stolen, even if
    /// that came to light after the stamp (RFC 3161, 4).
    Stamp,
}

pub(crate) struct Court<'a> {
    pub(crate) carried: &'a [Piece],
    pub(crate) network: Option<&'a dyn Answers>,
    pub(crate) pool: &'a [Certificate],
    pub(crate) now: i64,
}

impl Court<'_> {
    /// The chain from `leaf` to a listed root, good at `moment`, and what
    /// was fetched to know it.
    pub(crate) fn try_chain(
        &self,
        leaf: &Certificate,
        roots: &[Certificate],
        moment: i64,
        role: Role,
    ) -> Result<(Vec<Certificate>, Found), Refusal> {
        let path = chain(leaf, self.pool, roots, moment, role).map_err(Refusal::new)?;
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
        if let Some(network) = self.network {
            if let Some((answer, bytes)) = self.ask_ocsp(network, certificate, issuer, moment)? {
                heard.push(answer);
                found.push((Evidence::Ocsp, bytes));
            } else if let Some((answer, bytes)) = self.ask_crl(network, certificate, issuer, moment)
            {
                heard.push(answer);
                found.push((Evidence::Crl, bytes));
            }
        }
        for piece in self.carried {
            let known = match (piece.stamped, role) {
                (Some(at), _) => at,
                // Evidence no stamp covers proves nothing about the signer
                // once the network is gone.
                (None, Role::Signer) if self.network.is_none() => continue,
                (None, _) => self.now,
            };
            let answer = match piece.kind {
                Evidence::Ocsp => revocation::ocsp(&piece.bytes, certificate, issuer, None),
                Evidence::Crl => revocation::crl(&piece.bytes, certificate, issuer),
                Evidence::Certificate => None,
            };
            heard.extend(answer.filter(|answer| answer.is_about(moment, known)));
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

    fn ask_ocsp(
        &self,
        network: &dyn Answers,
        certificate: &Certificate,
        issuer: &Certificate,
        moment: i64,
    ) -> Result<Option<(Answer, Vec<u8>)>, Refusal> {
        for address in &certificate.ocsp_addresses {
            let nonce = random()?;
            let question = revocation::question(certificate, issuer, &nonce);
            if let Some(bytes) = network.ocsp(address, &question)
                && let Some(answer) = revocation::ocsp(&bytes, certificate, issuer, Some(&nonce))
                && answer.is_about(moment, self.now)
            {
                return Ok(Some((answer, bytes)));
            }
        }
        Ok(None)
    }

    fn ask_crl(
        &self,
        network: &dyn Answers,
        certificate: &Certificate,
        issuer: &Certificate,
        moment: i64,
    ) -> Option<(Answer, Vec<u8>)> {
        certificate.crl_addresses.iter().find_map(|address| {
            let bytes = network.crl(address)?;
            let answer = revocation::crl(&bytes, certificate, issuer)?;
            answer.is_about(moment, self.now).then_some((answer, bytes))
        })
    }
}

fn is_against(answer: &Answer, moment: i64, role: Role) -> bool {
    // The time is the earlier one of the revocation and of the day the key
    // is thought to have been stolen.
    let Status::Revoked { at, reason } = answer.status else {
        return false;
    };
    // Affiliation changed, superseded, out of use, privilege withdrawn: the
    // key was in good hands until then.
    let harmless = matches!(reason, Some(3 | 4 | 5 | 9));
    at <= moment || role == Role::Stamp && !harmless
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

/// Whether two clocks may agree on this order.
pub(crate) fn is_not_after(earlier: i64, later: i64) -> bool {
    earlier <= later.saturating_add(SKEW)
}
