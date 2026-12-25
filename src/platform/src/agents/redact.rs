// turkish-on-purpose: the matching is made for Turkish, and these are the names, suffixes and
// words it is measured on.
//! Part C of spec 148: names, numbers and addresses become references before
//! a model sees the person's words.
//!
//! The model is never sent a value of the workspace. A name this workspace can
//! show the person, and every pattern a person writes that identifies somebody
//! (an e-mail, a phone, an IBAN, a Turkish ID or tax number, a plate, a card, a
//! URL, or a long number that is neither a date nor an amount), is replaced
//! with a reference:
//!
//! - `@n1`, `@n2`, … stand for a record's id. The table is the run's
//!   [`turn::References`], the same one a tool's answer uses, so a tool given a
//!   reference is given the id with the person's authority and never sees the
//!   name;
//! - `@p1`, `@p2`, … stand for an exact pattern value, kept only in the run.
//!   A tool may use one as a filter value; it is resolved on the server.
//!   A display name that is also a long number, such as a sample code, is a
//!   name (`@n`) rather than that number. A number that is not a name stays
//!   `@p`. An e-mail, a phone, an IBAN, a card, a plate or a URL still wins
//!   over a name inside it.
//!
//! Dates and amounts stay: they are a condition the person wrote, not an
//! identity. A date is `24.10.2026`, `2026-10-24` or a day with a month name;
//! an amount is a number with a currency (`₺`, `TL`, `USD`, …) or a decimal
//! comma/point (`1.250,00`). A plain long number (`12345`) is a reference: it
//! may be a card, an account or somebody's number, and none of those may leave.
//!
//! **The common-word rule.** A one-word display name that is also an ordinary
//! Turkish word — `Ay` (moon), `Deniz` (sea), `Ada` (island) — is replaced only
//! when it is capitalised in the sentence, when it carries a suffix apostrophe
//! (`Ay'ın`, `Deniz'e`, `Ada'ya`), or when it is part of a longer matched name
//! (`Deniz Yılmaz`, `Ada Kafe`). A lowercase `ay` in "bu ay" stays, and so does
//! an ordinary `deniz` or `ada`. The list is deliberately short: it names the
//! words this product's own records use both as a name and as a common word.
//!
//! Matching is the guard's, not a second copy of it: Turkish letters are folded
//! to ASCII (`İ`, `I`, `ı` and `i` are one letter; `ç` is `c`, `ğ` is `g`, `ş`
//! is `s`, `ö` is `o`, `ü` is `u`), case is folded, and spaces and punctuation
//! are ignored. So `Ahmet Yılmaz'ın`, `ahmet yilmaz`, `AHMET YILMAZ` and
//! `Ahmet  Yılmaz` are one name, and a multi-word name is matched as one name.
//! Where a module ever declares a full-text index over its display names, this
//! uses that index; today the workspace has none, so it uses the guard's name
//! index — the same rows, read once per run as the workspace's own request
//! user, so the database's permissions apply.
//!
//! Several records may share one display name. The model is not called: the
//! person is shown a card with the candidates (their display name and kind,
//! nothing else) and the next ask names the chosen record. The model never sees
//! the candidates.

use serde::Serialize;

use super::guard::{self, DisplayName};
use super::turn::References;

/// The one-word names that are also ordinary words, folded. See the module
/// doc for the rule and why the list is short.
pub const COMMON: [&str; 3] = ["ay", "deniz", "ada"];

/// One record a person may choose between when a display name is not unique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// The display name, as the person reads it.
    pub name: String,
    /// The table it lives in (`partner`, `product`, …).
    pub kind: String,
    /// The record's id, which the next ask names. The model never sees it.
    pub id: String,
}

/// What rewriting the person's words came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    /// The words the model may see, with every known name and pattern a
    /// reference.
    Words(String),
    /// More than one record has this display name: the person chooses, and no
    /// model is called until they do.
    Choose(Vec<Candidate>),
}

/// Rewrite one piece of the person's words against a run's names and
/// references.
pub fn rewrite(
    names: &[DisplayName],
    text: &str,
    chosen: &[String],
    references: &mut References,
) -> Rewrite {
    if text.is_empty() {
        return Rewrite::Words(String::new());
    }
    let mut edits = Vec::new();

    // Patterns first: a name inside an e-mail address is part of the address,
    // not a name of its own.
    let mut patterns: Vec<guard::Pattern> = guard::patterns(text, true)
        .into_iter()
        .filter(|found| !(found.kind == "number" && kept_as_condition(text, found)))
        .map(|mut found| {
            // A phone is usually written with its `+`; keep the sign with the
            // value, so a tool is handed the number as the person wrote it.
            if found.kind == "phone" && text[..found.start].ends_with('+') {
                found.start -= 1;
            }
            found
        })
        .collect();
    patterns.sort_by_key(|found| {
        (
            std::cmp::Reverse(found.end.saturating_sub(found.start)),
            found.start,
        )
    });
    let mut paired: Vec<(usize, usize, &'static str)> = Vec::new();
    for found in patterns {
        if paired
            .iter()
            .any(|(start, end, _)| found.start < *end && *start < found.end)
        {
            continue;
        }
        paired.push((found.start, found.end, found.kind));
    }
    paired.sort_by_key(|(start, _, _)| *start);

    // The names, grouped by their folded form so two records with one name are
    // one match with two candidates.
    let (plain, at) = guard::folded(text);
    let map = guard::RawMap::new(&at, plain.len());
    let mut groups: Vec<(String, Vec<&DisplayName>)> = Vec::new();
    for name in names {
        if name.folded.len() < guard::SHORTEST_NAME {
            continue;
        }
        match groups.iter_mut().find(|(folded, _)| *folded == name.folded) {
            Some((_, entries)) => entries.push(name),
            None => groups.push((name.folded.clone(), vec![name])),
        }
    }
    groups.sort_by(|(left, _), (right, _)| {
        right.len().cmp(&left.len()).then_with(|| left.cmp(right))
    });

    let mut occurrences = Vec::new();
    for (folded, entries) in &groups {
        // A common key can only come from a one-word display name: folding
        // "Ada" is "ada", and "Ada Kafe" is "adakafe".
        let one_word_common = COMMON.contains(&folded.as_str());
        for start in guard::matches(&plain, folded) {
            let Some(raw_start) = map.start(start) else {
                continue;
            };
            let Some(raw_end) = map.end(start + folded.len()) else {
                continue;
            };
            if !boundary(text, raw_start, raw_end) {
                continue;
            }
            let suffix = crate::names::suffix_end(text, raw_end);
            let has_suffix = suffix > raw_end;
            let capital = text[raw_start..]
                .chars()
                .next()
                .is_some_and(char::is_uppercase);
            if one_word_common && !capital && !has_suffix {
                continue;
            }
            let chosen_entry = entries
                .iter()
                .copied()
                .find(|entry| chosen.iter().any(|id| id == &entry.id));
            let entry = match (entries.len(), chosen_entry) {
                (1, _) => entries[0],
                (_, Some(entry)) => entry,
                (_, None) => {
                    occurrences.push(Occurrence {
                        start: raw_start,
                        end: suffix,
                        entries: entries.to_vec(),
                        entry: None,
                    });
                    continue;
                }
            };
            occurrences.push(Occurrence {
                start: raw_start,
                end: suffix,
                entries: Vec::new(),
                entry: Some(entry),
            });
        }
    }

    // A match that touches an e-mail, a phone or another of those that win over
    // a name is none, so it must not take the place of a name beside it.
    occurrences.retain(|found| {
        !paired
            .iter()
            .any(|(start, end, kind)| *kind != "number" && found.start < *end && *start < found.end)
    });

    // turkish-on-purpose: the overlapping names and the words around them are Turkish.
    // A longer name wins where two names overlap: `Deniz Yılmaz` is one name,
    // not `Deniz` and `Yılmaz`.
    occurrences.sort_by_key(|found| {
        (
            std::cmp::Reverse(found.end.saturating_sub(found.start)),
            found.start,
        )
    });
    let mut accepted: Vec<Occurrence> = Vec::new();
    for found in occurrences {
        let taken = accepted
            .iter()
            .any(|other| found.start < other.end && other.start < found.end);
        if !taken {
            accepted.push(found);
        }
    }
    // A known display name wins over a number pattern on the same span
    // (spec 150): a sample code such as 24-118 is a name, so the model is
    // told @n. An e-mail, a phone, an IBAN, a card, a plate or a URL still
    // wins over a name inside it. A number that is not a name stays @p.
    paired.retain(|(start, end, kind)| {
        *kind != "number"
            || !accepted
                .iter()
                .any(|name| name.start < *end && *start < name.end)
    });
    let mut pattern_edits = Vec::new();
    for (start, end, _) in paired {
        let value = text[start..end].to_string();
        let reference = references.keep_value(&value);
        pattern_edits.push(Edit {
            start,
            end,
            replacement: reference,
        });
    }
    accepted.retain(|found| !pattern_spans_overlap(&pattern_edits, found.start, found.end));
    accepted.sort_by_key(|found| found.start);

    for found in accepted {
        if let Some(entry) = found.entry {
            let reference = references.keep_name(&entry.id, &entry.display);
            edits.push(Edit {
                start: found.start,
                end: found.end,
                replacement: reference,
            });
        } else {
            let mut candidates: Vec<Candidate> = found
                .entries
                .into_iter()
                .map(|entry| Candidate {
                    name: entry.display.clone(),
                    kind: entry.kind.clone(),
                    id: entry.id.clone(),
                })
                .collect();
            candidates.sort_by(|left, right| {
                left.name
                    .cmp(&right.name)
                    .then_with(|| left.kind.cmp(&right.kind))
                    .then_with(|| left.id.cmp(&right.id))
            });
            return Rewrite::Choose(candidates);
        }
    }

    edits.extend(pattern_edits);
    edits.sort_by_key(|edit| edit.start);
    Rewrite::Words(apply(text, &edits))
}

/// One accepted name match: its raw span, and either the one record it stands
/// for or the candidates when several records share the name.
struct Occurrence<'a> {
    start: usize,
    end: usize,
    entries: Vec<&'a DisplayName>,
    entry: Option<&'a DisplayName>,
}

/// One replacement in the raw text.
struct Edit {
    start: usize,
    end: usize,
    replacement: String,
}

/// Whether a match is a whole word: no letter or digit touches it.
fn boundary(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

fn pattern_spans_overlap(edits: &[Edit], start: usize, end: usize) -> bool {
    edits
        .iter()
        .any(|edit| start < edit.end && edit.start < end)
}

/// Apply non-overlapping edits, in order.
fn apply(text: &str, edits: &[Edit]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for edit in edits {
        if edit.start < at {
            continue;
        }
        out.push_str(&text[at..edit.start]);
        out.push_str(&edit.replacement);
        at = edit.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Whether a long number is a date, an amount or a percentage the person
/// wrote as a condition, and so stays.
pub(crate) fn kept_as_condition(text: &str, found: &guard::Pattern) -> bool {
    let raw = &text[found.start..found.end];
    is_date(raw)
        || is_amount(text, found.start, found.end, raw)
        || followed_by_percent(text, found.end)
        || preceded_by_percent(text, found.start)
}

/// A date written as numbers: `24.10.2026`, `2026-10-24`, `20261024` or
/// `2026/10`. A day and a month's name (`24 Ekim 2026`) is never one run of
/// more than four digits, so it is not a pattern at all.
fn is_date(raw: &str) -> bool {
    let parts: Vec<&str> = raw
        .split(['.', '/', '-'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() == 2 {
        let numbers: Vec<u32> = parts.iter().filter_map(|part| part.parse().ok()).collect();
        return numbers.len() == 2
            && ((1900..=2100).contains(&numbers[0]) && (1..=12).contains(&numbers[1])
                || (1..=12).contains(&numbers[0]) && (1900..=2100).contains(&numbers[1]));
    }
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| !part.chars().all(|c| c.is_ascii_digit()))
    {
        return is_compact_date(raw);
    }
    let numbers: Vec<u32> = parts.iter().filter_map(|part| part.parse().ok()).collect();
    if numbers.len() != 3 {
        return false;
    }
    let (first, second, third) = (numbers[0], numbers[1], numbers[2]);
    let (day, month, year) = if first >= 1900 {
        (third, second, first)
    } else {
        (first, second, third)
    };
    (1..=31).contains(&day)
        && (1..=12).contains(&month)
        && ((1900..=2100).contains(&year) || year < 100)
}

/// `YYYYMMDD` and `DDMMYYYY`, with a real month and day.
fn is_compact_date(raw: &str) -> bool {
    if raw.len() != 8 || !raw.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let day = |text: &str| text.parse::<u32>().ok();
    let (Some(first), Some(second)) = (day(&raw[0..2]), day(&raw[2..4])) else {
        return false;
    };
    let (Some(third), Some(fourth)) = (day(&raw[4..6]), day(&raw[6..8])) else {
        return false;
    };
    // YYYYMMDD
    if (1900..=2100).contains(&first.saturating_mul(100).saturating_add(second))
        && (1..=12).contains(&third)
        && (1..=31).contains(&fourth)
    {
        return true;
    }
    // DDMMYYYY
    let year = third * 100 + fourth;
    (1..=31).contains(&first) && (1..=12).contains(&second) && (1900..=2100).contains(&year)
}

/// An amount: a currency beside the number, or a decimal with two places
/// (`1.250,00`, `250.00`). A plain `10000` is not an amount; it stays a value
/// reference.
fn is_amount(text: &str, start: usize, end: usize, raw: &str) -> bool {
    if let Some((_, fraction)) = raw.rsplit_once([',', '.'])
        && fraction.len() == 2
        && fraction.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    let before: String = text[..start]
        .chars()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after = text[end..]
        .trim_start()
        .chars()
        .take(12)
        .collect::<String>();
    currency_before(&before) || currency_after(&after)
}

fn followed_by_percent(text: &str, end: usize) -> bool {
    text[end..].trim_start().starts_with('%')
}

fn preceded_by_percent(text: &str, start: usize) -> bool {
    let before = text[..start].trim_end();
    before.ends_with('%')
        || last_word(before).is_some_and(|word| {
            matches!(
                guard::normalized(word).as_str(),
                "yuzde" | "percent" | "prozent"
            )
        })
}

fn currency_before(before: &str) -> bool {
    let before = before.trim_end();
    if before
        .chars()
        .next_back()
        .is_some_and(|c| matches!(c, '₺' | '$' | '€' | '£'))
    {
        return true;
    }
    last_word(before).is_some_and(currency_word)
}

fn currency_after(after: &str) -> bool {
    let after = after.trim_start();
    if after
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '₺' | '$' | '€' | '£'))
    {
        return true;
    }
    first_word(after).is_some_and(currency_word)
}

fn last_word(text: &str) -> Option<&str> {
    text.split(|c: char| !c.is_alphabetic())
        .rfind(|word| !word.is_empty())
}

fn first_word(text: &str) -> Option<&str> {
    text.split(|c: char| !c.is_alphabetic())
        .find(|word| !word.is_empty())
}

fn currency_word(word: &str) -> bool {
    matches!(
        guard::normalized(word).as_str(),
        "tl" | "try" | "usd" | "eur" | "gbp" | "lira" | "dolar" | "euro" | "sterlin"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // turkish-on-purpose: the names, suffixes and common words are the thing measured here.
    fn names() -> Vec<DisplayName> {
        vec![
            DisplayName::new("Ada Kafe", "partner", "partner:ada-kafe"),
            DisplayName::new("Ahmet Yılmaz", "partner", "partner:ahmet"),
            DisplayName::new("Deniz", "contact", "contact:deniz"),
            DisplayName::new("Ay", "contact", "contact:ay"),
            DisplayName::new("Ada", "contact", "contact:ada"),
        ]
    }

    fn words(text: &str) -> String {
        let mut references = References::for_a_run();
        match rewrite(&names(), text, &[], &mut references) {
            Rewrite::Words(words) => words,
            Rewrite::Choose(candidates) => panic!("unexpected choice: {candidates:?}"),
        }
    }

    /// The end of a word and a name's first letter are the name's own letters
    /// once more: the name after them is still seen.
    #[test]
    fn a_name_after_a_word_that_ends_as_it_begins_is_seen() {
        assert_eq!(words("load Ada"), "load @n1");
        assert_eq!(words("Ad Ada"), "Ad @n1");
        assert_eq!(words("tun Deniz"), "tun @n1");
    }

    /// `Ana, ana` would be the longer match and is part of an address.
    #[test]
    fn a_name_beside_an_address_is_not_lost_to_a_match_inside_it() {
        let names = [DisplayName::new("Ana Ana", "contact", "contact:ana")];
        let mut references = References::for_a_run();
        match rewrite(&names, "Ann Ana Ana, ana@b.co", &[], &mut references) {
            Rewrite::Words(words) => assert_eq!(words, "Ann @n1, @p1"),
            Rewrite::Choose(candidates) => panic!("unexpected choice: {candidates:?}"),
        }
    }

    // turkish-on-purpose: every spelling below is a Turkish name and suffix.
    #[test]
    fn a_name_is_one_however_it_is_spelled_and_its_suffix_goes_with_it() {
        // turkish-on-purpose: the suffixes and letters are what this measures.
        for text in [
            "Ahmet Yılmaz'ın faturaları",
            "ahmet yilmaz faturaları",
            "AHMET YILMAZ faturaları",
            "Ahmet  Yılmaz faturaları",
            "Ahmet Yılmaz’ın faturaları",
        ] {
            assert_eq!(words(text), "@n1 faturaları", "{text}");
        }
        assert_eq!(words("Ada Kafe'ye teklif"), "@n1 teklif");
    }

    // turkish-on-purpose: Ay, Deniz and Ada are both names and ordinary words.
    #[test]
    fn a_common_word_is_a_name_only_when_it_is_a_name() {
        assert_eq!(words("Ay'ın raporu"), "@n1 raporu");
        assert_eq!(words("Ay raporu"), "@n1 raporu");
        assert_eq!(words("bu ay raporu"), "bu ay raporu");
        assert_eq!(words("deniz kenarı"), "deniz kenarı");
        assert_eq!(words("Deniz kenarı"), "@n1 kenarı");
        assert_eq!(words("ada kenarı"), "ada kenarı");
        assert_eq!(words("Ada kenarı"), "@n1 kenarı");
    }

    #[test]
    fn a_longer_name_wins_over_a_shorter_one() {
        assert_eq!(words("Ada Kafe'ye teklif"), "@n1 teklif");
        assert_eq!(words("Ada'ya teklif"), "@n1 teklif");
    }

    // turkish-on-purpose: the two Turkish names are what this measures.
    #[test]
    fn two_names_are_two_references_in_the_order_read() {
        assert_eq!(words("Ahmet Yılmaz ve Ada Kafe için"), "@n1 ve @n2 için");
    }

    #[test]
    fn two_records_with_one_name_are_a_choice() {
        let mut references = References::for_a_run();
        let same = vec![
            DisplayName::new("Ada Kafe", "partner", "partner:one"),
            DisplayName::new("Ada Kafe", "contact", "contact:two"),
        ];
        let Rewrite::Choose(candidates) = rewrite(&same, "Ada Kafe'ye", &[], &mut references)
        else {
            panic!("not a choice");
        };
        assert_eq!(
            candidates
                .iter()
                .map(|c| (c.name.as_str(), c.kind.as_str()))
                .collect::<Vec<_>>(),
            [("Ada Kafe", "contact"), ("Ada Kafe", "partner")]
        );
        let Rewrite::Words(words) = rewrite(
            &same,
            "Ada Kafe'ye",
            &["contact:two".into()],
            &mut references,
        ) else {
            panic!("a chance to choose");
        };
        assert_eq!(words, "@n1");
    }

    // turkish-on-purpose: the patterns and the date/amount words are Turkish.
    #[test]
    fn every_pattern_becomes_a_value_reference_and_dates_and_amounts_stay() {
        // turkish-on-purpose: a Turkish ID number and a plate are patterns here.
        assert_eq!(words("mail ada@example.com"), "mail @p1");
        assert_eq!(words("tel +90 555 010 2030"), "tel @p1");
        assert_eq!(words("tckn 10000000146"), "tckn @p1");
        assert_eq!(words("plaka 34 ABC 123"), "plaka @p1");
        assert_eq!(words("kart 4111 1111 1111 1111"), "kart @p1");
        assert_eq!(words("web https://example.com/a"), "web @p1");
        assert_eq!(words("numara 12345"), "numara @p1");
        assert_eq!(words("tarih 24.10.2026"), "tarih 24.10.2026");
        assert_eq!(words("tarih 2026-10-24"), "tarih 2026-10-24");
        assert_eq!(words("tutar 1.250,00 TL"), "tutar 1.250,00 TL");
        assert_eq!(words("tutar 12.500 TL"), "tutar 12.500 TL");
        assert_eq!(words("tutar ₺10000"), "tutar ₺10000");
    }
}
