//! A PDF of ours, signed with another program and loaded back.

use crate::certificate::Certificate;
use crate::check::Refusal;
use crate::der;
use crate::evidence::{Answers, Court, Found, Piece, Role, is_not_after};
use crate::messages;
use crate::pdf::{Evidence, File, Judged, Signature, judge};
use crate::signed_data::{self, Content, Flaw, Signed};
use crate::stamp::{self, Stamp};

/// Certificates, answers and lists in one file.
const MAX_EVIDENCE: usize = 512;
/// Timestamps over one signature value.
const MAX_SIGNATURE_STAMPS: usize = 4;

/// Whom to trust. All of it is the caller's configuration, in DER.
#[derive(Debug, Clone, Copy)]
pub struct Trust<'a> {
    /// The roots a signer's certificate may end at.
    pub signer_roots: &'a [&'a [u8]],
    /// The roots a timestamp's certificate may end at.
    pub stamp_roots: &'a [&'a [u8]],
    /// Authorities below the roots, for files that leave them out.
    pub intermediates: &'a [&'a [u8]],
    /// Accepted timestamp policies, as dotted numbers. The first is the one
    /// that is asked for. None listed means any policy of a listed provider.
    pub stamp_policies: &'a [&'a str],
}

/// A file somebody loaded, and what it is held against.
#[derive(Debug, Clone, Copy)]
pub struct Loaded<'a> {
    /// The bytes we handed out.
    pub original: &'a [u8],
    /// The bytes that came back.
    pub file: &'a [u8],
    /// The national ids that may sign this document.
    pub named: &'a [&'a str],
    pub trust: Trust<'a>,
    /// Seconds since the Unix epoch.
    pub now: i64,
}

/// Who signed, with what, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The national id the certificate carries.
    pub national_id: String,
    /// The certificate's serial number, hex.
    pub serial: String,
    /// SHA-256 of the certificate, hex.
    pub certificate: String,
    /// The moment the certificate was judged at.
    pub at: i64,
    /// Whether a timestamp proves that moment. Otherwise it is `now`.
    pub proven: bool,
    /// Whether the signature has the PAdES form, and not Acrobat's older one.
    pub pades: bool,
}

/// Check a loaded file: ours, whole, and signed by a named person with a
/// certificate that was good.
pub fn check_loaded(loaded: &Loaded<'_>, answers: &dyn Answers) -> Result<Checked, Refusal> {
    let case = Case::open(loaded)?;
    Ok(case.take_in(answers)?.0)
}

/// A stamp in the file and the revision that holds it.
pub(crate) struct Proof {
    pub(crate) stamp: Stamp,
    pub(crate) revision: usize,
}

/// A file whose signatures hold. Whom they belong to is still open.
pub(crate) struct Case<'a> {
    pub(crate) loaded: Loaded<'a>,
    pub(crate) file: File<'a>,
    signed: Signed,
    pades: bool,
    /// Stamps over the signature value.
    signature_stamps: Vec<Stamp>,
    /// Stamps over the whole file, oldest first.
    pub(crate) stamps: Vec<Proof>,
    pub(crate) carried: Vec<Piece>,
    pub(crate) pool: Vec<Certificate>,
    signer_roots: Vec<Certificate>,
    pub(crate) stamp_roots: Vec<Certificate>,
}

impl<'a> Case<'a> {
    pub(crate) fn open(loaded: &Loaded<'a>) -> Result<Self, Refusal> {
        let file = File::read(loaded.original, loaded.file)?;
        let Judged {
            approval,
            stamps,
            evidence,
        } = judge(&file)?;
        if evidence.len() > MAX_EVIDENCE {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        let signed = signed_data::check(
            &approval.contents,
            Content::Outside(&covered(loaded.file, &approval)),
        )
        .map_err(|flaw| {
            Refusal::new(match flaw {
                Flaw::Unreadable => messages::SIGNATURE_UNREADABLE,
                Flaw::Wrong => messages::BROKEN,
                Flaw::Weak => messages::WEAK,
                Flaw::Unnamed => messages::UNNAMED,
            })
        })?;
        if signed.stamps.len() > MAX_SIGNATURE_STAMPS {
            return Err(Refusal::new(messages::TOO_LARGE));
        }
        let signature_stamps = signed
            .stamps
            .iter()
            .map(|token| stamp::read(token, &signed.value).map_err(bad_stamp))
            .collect::<Result<Vec<_>, _>>()?;
        let stamps = stamps
            .iter()
            .map(|found| {
                stamp::read(&found.contents, &covered(loaded.file, found))
                    .map(|stamp| Proof {
                        stamp,
                        revision: found.revision,
                    })
                    .map_err(bad_stamp)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut pool = signed.certificates.clone();
        let of_stamps = signature_stamps
            .iter()
            .chain(stamps.iter().map(|proof| &proof.stamp));
        pool.extend(of_stamps.flat_map(|stamp| stamp.certificates.iter().cloned()));
        let stored = evidence
            .iter()
            .filter(|piece| piece.kind == Evidence::Certificate)
            .map(|piece| piece.bytes.as_slice());
        pool.extend(
            stored
                .chain(loaded.trust.intermediates.iter().copied())
                .filter_map(Certificate::read),
        );
        let carried = evidence
            .into_iter()
            .map(|piece| Piece {
                kind: piece.kind,
                stamped: stamps
                    .iter()
                    .find(|proof| proof.revision >= piece.revision)
                    .map(|proof| proof.stamp.at),
                bytes: piece.bytes,
            })
            .collect();
        Ok(Self {
            loaded: *loaded,
            file,
            signed,
            pades: approval.pades,
            signature_stamps,
            stamps,
            carried,
            pool: distinct(pool),
            signer_roots: read_roots(loaded.trust.signer_roots)?,
            stamp_roots: read_roots(loaded.trust.stamp_roots)?,
        })
    }

    pub(crate) fn court<'c>(&'c self, network: Option<&'c dyn Answers>) -> Court<'c> {
        Court {
            carried: &self.carried,
            network,
            pool: &self.pool,
            now: self.loaded.now,
        }
    }

    /// Judge the file today. Returns the evidence that was fetched too.
    pub(crate) fn take_in(&self, answers: &dyn Answers) -> Result<(Checked, Found), Refusal> {
        let court = self.court(Some(answers));
        let now = self.loaded.now;
        let mut found = Found::new();
        let mut proven: Option<i64> = None;
        let stamps = self.stamps.iter().map(|proof| &proof.stamp);
        for stamp in self.signature_stamps.iter().chain(stamps) {
            if !is_not_after(stamp.at, now) {
                return Err(Refusal::new(messages::BAD_STAMP));
            }
            // A stamp we cannot trust proves nothing. The signature is then
            // judged as if it were made now, which is never kinder.
            let Ok((path, fetched)) = self.stamp_path(&court, stamp) else {
                continue;
            };
            if ends(&path) >= now {
                found.extend(fetched);
                proven = Some(proven.map_or(stamp.at, |at| at.min(stamp.at)));
            }
        }
        let (checked, fetched) = self.signer(&court, proven)?;
        found.extend(fetched);
        Ok((checked, found))
    }

    /// The chain of a stamp's certificate, good when it stamped.
    pub(crate) fn stamp_path(
        &self,
        court: &Court<'_>,
        stamp: &Stamp,
    ) -> Result<(Vec<Certificate>, Found), Refusal> {
        let policies = policies(self.loaded.trust.stamp_policies)?;
        if !policies.is_empty() && !policies.contains(&stamp.policy) {
            return Err(Refusal::new(messages::STAMP_NOT_TRUSTED));
        }
        let (path, mut found) = court
            .try_chain(&stamp.signer, &self.stamp_roots, stamp.at, Role::Stamp)
            .map_err(|refusal| match refusal.key() {
                messages::REVOCATION_UNKNOWN => refusal,
                _ => Refusal::new(messages::STAMP_NOT_TRUSTED),
            })?;
        found.extend(certificates(&path));
        Ok((path, found))
    }

    /// The earliest moment a carried stamp over the signature proves, when
    /// the file also carries what shows that stamp was good.
    pub(crate) fn carried_moment(&self, court: &Court<'_>, first: i64) -> i64 {
        self.signature_stamps
            .iter()
            .filter(|stamp| is_not_after(stamp.at, first))
            .filter(|stamp| {
                self.stamp_path(court, stamp)
                    .is_ok_and(|(path, _)| ends(&path) >= first)
            })
            .map(|stamp| stamp.at)
            .fold(first, i64::min)
    }

    /// The signer's certificate at the moment the signature is known to exist.
    pub(crate) fn signer(
        &self,
        court: &Court<'_>,
        proven: Option<i64>,
    ) -> Result<(Checked, Found), Refusal> {
        let at = proven.unwrap_or(self.loaded.now);
        let signer = &self.signed.signer;
        let refuse = |key| Err(Refusal::new(key));
        // What the certificate is comes before what became of it, so nobody
        // is told "not revoked" about a certificate that could never sign.
        crate::certificate::chain(signer, &self.pool, &self.signer_roots, at, Role::Signer)
            .map_err(Refusal::new)?;
        if signer.is_authority()
            || signer.is_unfollowed()
            || !signer.usage.is_some_and(|usage| usage.sign)
            || !signer.purpose.lets_a_person_sign()
        {
            return refuse(messages::NOT_FOR_SIGNING);
        }
        if !signer.qualified {
            return refuse(messages::NOT_QUALIFIED);
        }
        let (path, mut found) = court.try_chain(signer, &self.signer_roots, at, Role::Signer)?;
        found.extend(certificates(&path));
        let Some(national_id) = signer
            .national_id
            .clone()
            .filter(|id| self.loaded.named.contains(&id.as_str()))
        else {
            return refuse(messages::NOT_SIGNER);
        };
        let checked = Checked {
            national_id,
            serial: hex::encode(&signer.serial),
            certificate: hex::encode(crate::algorithm::Hash::Sha256.of(&signer.der)),
            at,
            proven: proven.is_some(),
            pades: self.pades,
        };
        Ok((checked, found))
    }

    /// What was found and the file does not hold yet, once each.
    pub(crate) fn missing(&self, found: Found) -> Found {
        let mut missing = Found::new();
        for (kind, bytes) in found {
            let held = match kind {
                Evidence::Certificate => self
                    .carried
                    .iter()
                    .any(|piece| piece.kind == kind && piece.bytes == bytes),
                _ => false,
            };
            if !held && !missing.iter().any(|(_, known)| *known == bytes) {
                missing.push((kind, bytes));
            }
        }
        missing
    }
}

/// The bytes a signature is over.
fn covered(file: &[u8], signature: &Signature) -> Vec<u8> {
    [
        &file[..signature.gap.start],
        &file[signature.gap.end..signature.end],
    ]
    .concat()
}

pub(crate) fn bad_stamp(flaw: Flaw) -> Refusal {
    Refusal::new(match flaw {
        Flaw::Weak => messages::WEAK,
        _ => messages::BAD_STAMP,
    })
}

/// The last moment the whole chain below the root is in date.
pub(crate) fn ends(path: &[Certificate]) -> i64 {
    let below = path.len().saturating_sub(1).max(1);
    path.iter()
        .take(below)
        .map(|link| link.not_after)
        .min()
        .unwrap_or(i64::MIN)
}

fn certificates(path: &[Certificate]) -> impl Iterator<Item = (Evidence, Vec<u8>)> {
    path.iter()
        .map(|link| (Evidence::Certificate, link.der.clone()))
}

fn distinct(pool: Vec<Certificate>) -> Vec<Certificate> {
    let mut seen = std::collections::BTreeSet::new();
    pool.into_iter()
        .filter(|found| seen.insert(found.der.clone()))
        .collect()
}

fn read_roots(roots: &[&[u8]]) -> Result<Vec<Certificate>, Refusal> {
    roots
        .iter()
        .map(|der| Certificate::read(der).ok_or_else(|| Refusal::new(messages::NOT_ON_THE_LIST)))
        .collect()
}

pub(crate) fn policies(dotted: &[&str]) -> Result<Vec<Vec<u8>>, Refusal> {
    dotted
        .iter()
        .map(|policy| der::oid(policy).map_err(|_| Refusal::new(messages::STAMP_NOT_TRUSTED)))
        .collect()
}

#[cfg(test)]
mod tests;
