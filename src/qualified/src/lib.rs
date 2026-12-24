//! The signer list, the four certificate checks, the signed PDF and the
//! timestamp account (spec 159).
//!
//! The laboratory names a person, a national id and a document kind. A
//! certificate is accepted when it chains to a root we treat as on BTK's
//! list, says it is a qualified certificate, is inside its dates, is not
//! revoked, and carries the national id of a named signer for that kind.
//! The PDF is signed on a card stand-in; the key never comes here. Neither
//! community server depends on this crate.

mod account;
mod check;
mod cms;
mod issue;
mod messages;
mod pades;
mod pdf;
mod signers;
mod timestamp;

pub use account::{
    Account, BillLine, Desk, HostKey, Provider, Servers, granted_response, request_imprint,
};
pub use check::{Accepted, Refusal, Revocation, Revoked, Roots, check};
pub use cms::{SignedPdf, check_signed_pdf, signing_digest};
pub use issue::{
    Card, FakeCard, IssueError, Issued, Presented, QualifiedRow, Request, card_digest, issue,
    still_the_file,
};
pub use messages::{
    MEANING, NO_CARD, NO_TIMESTAMP, NO_TIMESTAMP_ACCOUNT, NOT_ON_THE_LIST, NOT_QUALIFIED,
    NOT_SIGNER, OUTSIDE_DATES, REVOCATION_UNKNOWN, REVOKED, sentence,
};
pub use pades::{byte_range_digest, contents_hex, embed_signature, file_digest, prepare};
pub use signers::{DocumentKind, Signer, SignerList};
pub use timestamp::{FakeTimestamp, SilentTimestamp, Timestamp, imprint};
