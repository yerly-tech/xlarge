//! Plain sentences in three languages (spec 159).

use std::collections::HashMap;
use std::sync::OnceLock;

const EN: &str = include_str!("../i18n/en.toml");
const TR: &str = include_str!("../i18n/tr.toml");
const DE: &str = include_str!("../i18n/de.toml");

/// The dictionary key for a refusal.
pub const REVOKED: &str = "qualified.revoked";
pub const NOT_SIGNER: &str = "qualified.not_signer";
pub const REVOCATION_UNKNOWN: &str = "qualified.revocation_unknown";
pub const NOT_QUALIFIED: &str = "qualified.not_qualified";
pub const NOT_ON_THE_LIST: &str = "qualified.not_on_the_list";
pub const OUTSIDE_DATES: &str = "qualified.outside_dates";
/// What a qualified signature is, in plain words.
pub const MEANING: &str = "qualified.meaning";
/// The card did not answer.
pub const NO_CARD: &str = "qualified.no_card";
/// Signing was refused because the timestamp account is missing.
pub const NO_TIMESTAMP_ACCOUNT: &str = "qualified.no_timestamp_account";
/// Neither timestamp provider returned a stamp.
pub const NO_TIMESTAMP: &str = "qualified.no_timestamp";
/// The file is not a PDF we can read to its last byte.
pub const UNREADABLE: &str = "qualified.unreadable";
/// A size, a count or a depth is over its limit.
pub const TOO_LARGE: &str = "qualified.too_large";
/// The original is not an unchanged prefix.
pub const NOT_OUR_FILE: &str = "qualified.not_our_file";
/// The file to hold the loaded one against does not have the shape of ours.
pub const NOT_WRITTEN_HERE: &str = "qualified.not_written_here";
/// A page has something of somebody else's PDF in it that would be refused
/// once it comes back signed.
pub const CANNOT_GO_OUT: &str = "qualified.cannot_go_out";
/// Nothing was signed.
pub const NO_SIGNATURE: &str = "qualified.no_signature";
/// There is a second approval signature.
pub const MORE_THAN_ONE: &str = "qualified.more_than_one";
/// Something a reader sees was replaced, added or removed.
pub const CONTENT_CHANGED: &str = "qualified.content_changed";
/// An object was added that no signature needs.
pub const SOMETHING_ADDED: &str = "qualified.something_added";
/// What stands behind the signature of a stored file is not what we wrote.
pub const ADDED_AFTER: &str = "qualified.added_after";
/// The byte range leaves something out.
pub const NOT_COVERED: &str = "qualified.not_covered";
/// A visible signature where the original has no place for one.
pub const DRAWN: &str = "qualified.drawn";
/// A certifying signature, not an approval.
pub const CERTIFYING: &str = "qualified.certifying";
/// The signature is not a CMS we can read.
pub const SIGNATURE_UNREADABLE: &str = "qualified.signature_unreadable";
/// SHA-1, a short key, or an algorithm outside the list.
pub const WEAK: &str = "qualified.weak";
/// The signature does not verify over the file.
pub const BROKEN: &str = "qualified.broken";
/// No signed attribute names the signing certificate.
pub const UNNAMED: &str = "qualified.unnamed";
/// The key usage does not allow signing documents.
pub const NOT_FOR_SIGNING: &str = "qualified.not_for_signing";
/// The chain has a rule, or a key on a curve, that is not checked yet.
pub const NOT_CHECKED_YET: &str = "qualified.not_checked_yet";
/// A timestamp does not hold, or answers another question.
pub const BAD_STAMP: &str = "qualified.bad_stamp";
/// A stamp whose certificate does not chain to a listed root, or whose policy is not accepted.
pub const STAMP_NOT_TRUSTED: &str = "qualified.stamp_not_trusted";
/// The last stamp was not renewed before its certificate ended.
pub const STAMP_ENDED: &str = "qualified.stamp_ended";
/// A certificate, an answer or a stamp is not in the file.
pub const EVIDENCE_MISSING: &str = "qualified.evidence_missing";

fn table(file: &'static str) -> &'static HashMap<String, String> {
    static EN_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    static TR_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    static DE_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    let cell = match file {
        TR => &TR_MAP,
        DE => &DE_MAP,
        _ => &EN_MAP,
    };
    cell.get_or_init(|| toml::from_str(file).expect("the qualified dictionary"))
}

/// The sentence for `key` in `language` (`tr`, `en`, `de`).
pub fn sentence(key: &str, language: &str) -> &'static str {
    let file = match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    };
    table(file).get(key).map(String::as_str).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_a_sentence_in_each_language() {
        let mut english: Vec<_> = table(EN).keys().collect();
        english.sort();
        assert!(english.len() > 20);
        for language in [TR, DE] {
            let mut keys: Vec<_> = table(language).keys().collect();
            keys.sort();
            assert_eq!(keys, english);
            for key in keys {
                assert!(!table(language)[key].is_empty(), "{key}");
                assert_ne!(table(language)[key], table(EN)[key], "{key}");
            }
        }
    }

    #[test]
    fn the_screen_says_the_refusals_and_the_meaning_in_three_languages() {
        // turkish-on-purpose: spec 159 names these three refusals; the test measures them.
        assert_eq!(
            sentence(REVOKED, "tr"),
            "Bu sertifika iptal edilmiş. İmza alınmadı."
        );
        assert_eq!(
            sentence(NOT_SIGNER, "tr"),
            "Bu kişi bu belge için imzacı değil. İmza alınmadı."
        );
        assert_eq!(
            sentence(REVOCATION_UNKNOWN, "tr"),
            "İptal durumu kontrol edilemedi. İmza alınmadı."
        );
        for key in [MEANING, NO_CARD, NO_TIMESTAMP_ACCOUNT, NO_TIMESTAMP] {
            let english = sentence(key, "en");
            let turkish = sentence(key, "tr");
            let german = sentence(key, "de");
            assert!(!english.is_empty(), "{key}");
            assert!(!turkish.is_empty(), "{key}");
            assert!(!german.is_empty(), "{key}");
            assert_ne!(english, turkish, "{key}");
            assert_ne!(english, german, "{key}");
        }
    }
}
