//! What an exemption code is called on the tax authority's file.
//!
//! A line without VAT names its code and the reason in words. The words are
//! the dated list's own, and the country package keeps that list. Invoice owns
//! the question (ADR 0050); the crate with the list answers. The answer is
//! copied onto the line when its invoice is issued, so a later list does not
//! change an issued file.

use std::sync::OnceLock;

static PORT: OnceLock<&'static dyn ExemptionList> = OnceLock::new();

/// What the host supplies: a code's name on the list, or none.
pub trait ExemptionList: Send + Sync {
    fn name_of(&self, code: &str) -> Option<String>;
}

/// The host calls this once, from the place it builds the registry.
pub fn wire(list: &'static dyn ExemptionList) {
    let _ = PORT.set(list);
}

/// Whether the host wired the list. Its own test asks.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The reason in words. Without a list, or for a code it does not have, the
/// code in a plain phrase: the file asks for text, and a blank is refused.
pub(crate) fn reason(code: &str) -> String {
    PORT.get()
        .and_then(|list| list.name_of(code))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        // turkish-on-purpose: the file is the tax authority's, in Turkish.
        .unwrap_or_else(|| format!("KDV istisna kodu {code}"))
}

/// A code of the list titled istisna. The others go with another type:
/// special bases (8xx), registered exports (7xx), and the two that are no
/// exemption (351 and 555).
pub(crate) fn exempts(code: &str) -> bool {
    !matches!(code, "151" | "351" | "555") && !code.starts_with(['7', '8'])
}
