//! The signer list, the four certificate checks, the signed PDF and the
//! timestamp account (spec 159).
//!
//! The laboratory names a person, a national id and a document kind. A
//! certificate is accepted when it chains to a root we treat as on BTK's
//! list, says it is a qualified certificate, is inside its dates, is not
//! revoked, and carries the national id of a named signer for that kind.
//! The PDF is signed on a card stand-in; the key never comes here. Neither
//! community server depends on this crate.
//!
//! A PDF signed with any other program is checked by [`check_loaded`], made
//! to last by [`make_lasting`] and [`renew`], and checked years later by
//! [`check_carried`]. The README says what each of them decides.

mod account;
mod algorithm;
mod certificate;
mod check;
mod cms;
mod der;
mod evidence;
#[cfg(test)]
mod heavy;
mod issue;
mod lasting;
mod loaded;
mod messages;
#[cfg(test)]
mod mint;
#[cfg(test)]
mod openssl_tests;
mod pades;
mod pdf;
mod revocation;
mod signed_data;
mod signers;
mod stamp;
mod timestamp;
mod work;
#[cfg(test)]
mod world;

pub use account::{
    Account, BillLine, Desk, HostKey, Provider, Servers, granted_response, request_imprint,
};
pub use check::{Accepted, Refusal, Revocation, Revoked, Roots, check};
pub use cms::{SignedPdf, check_signed_pdf, signing_digest};
pub use evidence::Answers;
pub use issue::{
    Card, FakeCard, IssueError, Issued, Presented, QualifiedRow, Request, card_digest, issue,
    still_the_file,
};
pub use lasting::{Lasting, Stamper, check_carried, make_lasting, renew};
pub use loaded::{Checked, Kept, Loaded, Trust, check_loaded};
pub use messages::{
    ADDED_AFTER, BAD_STAMP, BROKEN, CANNOT_GO_OUT, CERTIFYING, CONTENT_CHANGED, DRAWN,
    EVIDENCE_MISSING, MEANING, MORE_THAN_ONE, NO_CARD, NO_SIGNATURE, NO_TIMESTAMP,
    NO_TIMESTAMP_ACCOUNT, NOT_CHECKED_YET, NOT_COVERED, NOT_FOR_SIGNING, NOT_ON_THE_LIST,
    NOT_OUR_FILE, NOT_QUALIFIED, NOT_SIGNER, NOT_WRITTEN_HERE, OUTSIDE_DATES, REVOCATION_UNKNOWN,
    REVOKED, SIGNATURE_UNREADABLE, SOMETHING_ADDED, STAMP_ENDED, STAMP_NOT_TRUSTED, TOO_LARGE,
    UNNAMED, UNREADABLE, WEAK, sentence,
};
pub use pades::{byte_range_digest, contents_hex, embed_signature, file_digest, prepare};
pub use pdf::{ready_to_sign, with_signature_place};
pub use signers::{DocumentKind, Signer, SignerList};
pub use timestamp::{FakeTimestamp, SilentTimestamp, Timestamp, imprint};
