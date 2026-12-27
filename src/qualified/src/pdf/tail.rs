//! What stands behind the signature of a lasting file: ours, byte for byte.
//!
//! Nothing there is explained. The pieces are read out of each revision:
//! certificates, answers, lists and the token of the stamp. The revision is
//! then written again from them, by the writer that wrote it (`append`) and
//! over the same bytes before it, and the two are compared. One byte that
//! differs is a refusal, so a viewer finds nothing there that we would not have
//! written.
//!
//! The revisions come in pairs: a stamp over everything before it, with the
//! evidence that was found by then, and the evidence for that stamp.
//!
//! The last evidence has no stamp over it. Somebody may put other certificates
//! and answers there in the way we write them. That shows nothing on any page,
//! and what it proves is asked of each piece (`evidence`).

use std::ops::Range;

use super::append::written_again;
use super::file::{File, MAX_FILE, Revision};
use super::value::{Value, get};
use crate::certificate::is_certificate;
use crate::check::Refusal;
use crate::messages;
use crate::revocation::{is_answer, is_list};

/// Certificates, answers and lists in one file. A signature with its stamps
/// needs some dozens after many years.
const MAX_EVIDENCE: usize = 512;

/// What kind of evidence a stream in the store is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Evidence {
    Certificate,
    Ocsp,
    Crl,
}

impl Evidence {
    /// The lists of a store and what each is made of.
    pub(super) const LISTS: [(&'static str, Self); 3] = [
        ("Certs", Self::Certificate),
        ("OCSPs", Self::Ocsp),
        ("CRLs", Self::Crl),
    ];

    /// Whether these bytes are one of this kind, to the last of them.
    fn is(self, bytes: &[u8]) -> bool {
        match self {
            Self::Certificate => is_certificate(bytes),
            Self::Ocsp => is_answer(bytes),
            Self::Crl => is_list(bytes),
        }
    }
}

/// One piece of evidence and the revision that brought it.
#[derive(Debug, Clone)]
pub(crate) struct Carried<'a> {
    pub(crate) kind: Evidence,
    /// Counted from the first one behind the signature.
    pub(crate) revision: usize,
    pub(crate) bytes: &'a [u8],
}

/// A timestamp over the whole file before it.
#[derive(Debug, Clone)]
pub(crate) struct Stamped {
    pub(crate) revision: usize,
    /// The token, with its padding.
    pub(crate) token: Vec<u8>,
    /// The bytes that are not covered.
    pub(crate) gap: Range<usize>,
    /// Where the covered bytes end.
    pub(crate) end: usize,
}

/// What we wrote behind the signature, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Tail<'a> {
    /// How many revisions there are.
    pub(crate) revisions: usize,
    pub(crate) stamps: Vec<Stamped>,
    pub(crate) evidence: Vec<Carried<'a>>,
}

/// Read on behind the signature, where only our own revisions may stand.
pub(crate) fn read_tail<'a>(file: &mut File<'a>, whole: &'a [u8]) -> Result<Tail<'a>, Refusal> {
    let refuse = |key| Err(Refusal::new(key));
    if whole.len() > MAX_FILE {
        return refuse(messages::TOO_LARGE);
    }
    file.bytes = whole;
    let mut tail = Tail::default();
    while file.end() < whole.len() {
        let (start, index) = (file.end(), tail.revisions);
        let revision = file
            .revision(start)
            .map_err(|refusal| match refusal.key() {
                messages::TOO_LARGE => refusal,
                _ => Refusal::new(messages::ADDED_AFTER),
            })?;
        let (evidence, token) = pieces(whole, &revision);
        if tail.evidence.len() + evidence.len() > MAX_EVIDENCE {
            return refuse(messages::TOO_LARGE);
        }
        let (again, gap) = written_again(file, &evidence, token.as_deref())?;
        if whole[start..revision.end] != again
            || token.is_some() != index.is_multiple_of(2)
            || !evidence.iter().all(|(kind, bytes)| kind.is(bytes))
        {
            return refuse(messages::ADDED_AFTER);
        }
        tail.stamps.extend(token.map(|token| Stamped {
            revision: index,
            token,
            gap,
            end: revision.end,
        }));
        tail.evidence
            .extend(evidence.into_iter().map(|(kind, bytes)| Carried {
                kind,
                revision: index,
                bytes,
            }));
        file.revisions.push(revision);
        tail.revisions += 1;
    }
    Ok(tail)
}

/// What a revision of ours is made of. Of any other one it is something, and
/// the revision written from that is another.
#[allow(clippy::type_complexity)]
fn pieces<'a>(
    whole: &'a [u8],
    revision: &Revision,
) -> (Vec<(Evidence, &'a [u8])>, Option<Vec<u8>>) {
    let named = |value: Option<&Value>| {
        let object = revision.objects.get(&value?.as_ref()?)?;
        Some(object.clone())
    };
    let store = named(get(&revision.trailer, "Root"))
        .and_then(|catalog| named(get(catalog.value.as_dict()?, "DSS")));
    let mut evidence = Vec::new();
    for (name, kind) in Evidence::LISTS {
        let list = store
            .as_ref()
            .and_then(|store| get(store.value.as_dict()?, name)?.as_list());
        for item in list.unwrap_or_default() {
            let bytes = named(Some(item)).and_then(|object| whole.get(object.data.clone()?));
            evidence.extend(bytes.map(|bytes| (kind, bytes)));
        }
    }
    let token = revision.objects.values().find_map(|object| {
        let dict = object.value.as_dict()?;
        get(dict, "ByteRange")?;
        match get(dict, "Contents")? {
            Value::Text(token) => Some(token.to_vec()),
            _ => None,
        }
    });
    (evidence, token)
}
