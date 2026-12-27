//! A signed file that proves itself for years: PAdES B-LTA.
//!
//! The evidence goes in, a document timestamp goes over it, and the evidence
//! for that timestamp follows. Each further stamp repeats this before the last
//! one ends, so an unbroken line of stamps leads from today back to the
//! moment of the signature.

use crate::algorithm::Hash;
use crate::check::Refusal;
use crate::evidence::{Answers, Found, random};
use crate::loaded::{Behind, Case, Checked, Loaded, bad_stamp, ends, policies};
use crate::messages;
use crate::pdf::{Evidence, Kind, STAMP_ROOM, append_evidence, append_field};
use crate::revocation::is_not_after;
use crate::stamp;

/// How far a fresh stamp may be from our clock.
const FRESH: i64 = 10 * 60;

/// A timestamp server. This crate opens no socket.
pub trait Stamper {
    /// The body of the response to an RFC 3161 request.
    fn stamp(&self, request: &[u8]) -> Option<Vec<u8>>;
}

/// What a lasting file proves without a network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lasting {
    pub checked: Checked,
    /// The time of each document timestamp, oldest first.
    pub stamps: Vec<i64>,
    /// When the last stamp's certificate ends. Call [`renew`] before it.
    pub renew_before: i64,
}

/// Check a loaded file and make it last.
///
/// The result begins with what [`check_loaded`](crate::check_loaded) keeps:
/// what stands behind the signature is left out, also a stamp of ours, so a
/// stored lasting file goes to [`renew`]. The result has been read back and
/// proves itself: it passes [`check_carried`].
pub fn make_lasting(
    loaded: &Loaded<'_>,
    answers: &dyn Answers,
    stamper: &dyn Stamper,
) -> Result<Vec<u8>, Refusal> {
    let case = Case::open(loaded, Behind::CutOff)?;
    let (_, found) = case.take_in(answers)?;
    add_stamp(&case, found, answers, stamper)
}

/// Add a further stamp to a lasting file, with the evidence for the last one.
pub fn renew(
    loaded: &Loaded<'_>,
    answers: &dyn Answers,
    stamper: &dyn Stamper,
) -> Result<Vec<u8>, Refusal> {
    let case = Case::open(loaded, Behind::Ours)?;
    judge_carried(&case)?;
    let last = case
        .stamps
        .last()
        .ok_or_else(|| Refusal::new(messages::EVIDENCE_MISSING))?;
    let (_, found) = case.stamp_path(&case.court(Some(answers)), &last.stamp)?;
    add_stamp(&case, found, answers, stamper)
}

/// Check a lasting file from what it carries and the listed roots.
pub fn check_carried(loaded: &Loaded<'_>) -> Result<Lasting, Refusal> {
    judge_carried(&Case::open(loaded, Behind::Ours)?)
}

/// Walk back from today: each stamp has to have been good until the next one
/// took over, and the first one says when the signature was there.
fn judge_carried(case: &Case<'_>) -> Result<Lasting, Refusal> {
    // Behind each stamp stands a revision with the evidence for it.
    if !case.is_whole {
        return Err(Refusal::new(messages::EVIDENCE_MISSING));
    }
    let court = case.court(None);
    let missing = |refusal: Refusal| match refusal.key() {
        messages::REVOCATION_UNKNOWN => Refusal::new(messages::EVIDENCE_MISSING),
        _ => refusal,
    };
    let mut known = case.loaded.now;
    let mut renew_before = None;
    for proof in case.stamps.iter().rev() {
        if !is_not_after(proof.stamp.at, known) {
            return Err(Refusal::new(messages::BAD_STAMP));
        }
        let (path, _) = case.stamp_path(&court, &proof.stamp).map_err(missing)?;
        if ends(&path) < known {
            return Err(Refusal::new(messages::STAMP_ENDED));
        }
        renew_before.get_or_insert(ends(&path));
        known = proof.stamp.at;
    }
    let Some(renew_before) = renew_before else {
        return Err(Refusal::new(messages::EVIDENCE_MISSING));
    };
    let moment = case.carried_moment(&court, known);
    let (checked, _) = case.signer(&court, Some(moment)).map_err(missing)?;
    Ok(Lasting {
        checked,
        stamps: case.stamps.iter().map(|proof| proof.stamp.at).collect(),
        renew_before,
    })
}

fn add_stamp(
    case: &Case<'_>,
    found: Found,
    answers: &dyn Answers,
    stamper: &dyn Stamper,
) -> Result<Vec<u8>, Refusal> {
    let loaded = &case.loaded;
    let found = case.missing(found);
    let prepared = append_field(&case.file, &borrowed(&found), Kind::Stamp, STAMP_ROOM)?;
    let covered = |hash| prepared.digest(hash);
    let nonce = random()?;
    let policies = policies(loaded.trust.stamp_policies)?;
    let request = stamp::request_for(
        &covered(Hash::Sha256),
        policies.first().map(Vec::as_slice),
        &nonce,
    );
    let reply = stamper
        .stamp(&request)
        .ok_or_else(|| Refusal::new(messages::NO_TIMESTAMP))?;
    let token = stamp::granted(&reply).ok_or_else(|| Refusal::new(messages::NO_TIMESTAMP))?;
    let stamp = stamp::read_over(token, &covered).map_err(bad_stamp)?;
    if !stamp.answers(&nonce) || (stamp.at - loaded.now).abs() > FRESH {
        return Err(Refusal::new(messages::BAD_STAMP));
    }
    let stamped = prepared.embed(token)?;

    // The stamp's own evidence can only follow it.
    let now = loaded.now.max(stamp.at);
    let again = |file| Loaded {
        file,
        now,
        ..*loaded
    };
    let case = Case::open(&again(&stamped), Behind::Ours)?;
    let (path, found) = case.stamp_path(&case.court(Some(answers)), &stamp)?;
    if ends(&path) < now {
        return Err(Refusal::new(messages::STAMP_NOT_TRUSTED));
    }
    let found = case.missing(found);
    let finished = append_evidence(&case.file, &borrowed(&found))?;
    check_carried(&again(&finished))?;
    Ok(finished)
}

fn borrowed(found: &Found) -> Vec<(Evidence, &[u8])> {
    found
        .iter()
        .map(|(kind, bytes)| (*kind, &**bytes))
        .collect()
}

#[cfg(test)]
mod tests;
