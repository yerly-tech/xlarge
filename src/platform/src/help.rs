// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
//! How to do things here: the help articles a build ships, and the search over
//! them (spec 036).
//!
//! An article is a Markdown file a module ships beside its screens, in each of
//! the product's languages, with a little TOML in front of it saying which
//! article it is, which module it belongs to and which screens it is about:
//!
//! ```text
//! +++
//! id = "partners.start"
//! module = "partners"
//! lang = "tr"
//! title = "Müşteri ve tedarikçi kaydı"
//! screens = ["partners.list", "partners.form"]
//! +++
//! A paragraph. **Bold** words.
//!
//! ## A heading
//! 1. A step
//! - A point
//! ```
//!
//! The text is turned into blocks here — headings, paragraphs, steps and
//! points, with bold words marked — and a client draws the blocks. No HTML
//! crosses: an article is the product's own words, and a client that put
//! them into a page as markup would be one stray `<` away from running them.
//!
//! The search reads the articles this process already parsed. Nothing is
//! written to a workspace's database or the platform's, so two servers of two
//! builds never disagree about what an article says, and a new build's
//! articles are searched the moment it starts. There is no second copy of the
//! text in an embedded engine (spec 154): the first ask does not keep one.
//!
//! Made for Turkish: a capital İ lowered any other way becomes an i with a
//! dot above that no stem matches, and a word typed without Turkish letters
//! ("musteri") has to find "müşteri". The text and the query are lowered here
//! the Turkish way and folded to plain letters. A Turkish word then loses its
//! suffixes ("numuneler" finds "numune", "tekliflerimi" finds "teklif"), and
//! from five letters on the root loses its last letter too, since a root
//! changes as it is inflected ("kaydı", "kaydetmek"). Each word is looked for
//! on its own. A three-letter word needs a matching ending to answer a
//! longer word. "tax" matches "taxes" and "ein" cannot answer "Einrichtung".
//! A Turkish "how do I" is such an ending: "kes" matches "keserim".
//! For German nouns in "-ung", we also look for the exact infinitive,
//! so "Einrichtung" finds "einrichten".
//! Title matches count twice. Ties go by the number of title matches, then
//! total root length. For a single search term a whole word breaks a tie
//! before the article id does.

/// The language an article falls back to when it has not been written in the
/// one asked for.
pub const FALLBACK: &str = "en";

/// The most words of a query looked for, and the shortest. A query is a few
/// words typed into a box; a paragraph pasted into it is cut, not refused.
const MOST_WORDS: usize = 8;
const SHORTEST_WORD: usize = 3;

mod answer;
mod article;
mod library;
mod meaning;
mod search;

pub use answer::*;
pub use article::*;
pub use library::*;
pub use meaning::*;
pub use search::*;

#[cfg(test)]
use article::step_of;
#[cfg(test)]
use search::words_of;

#[cfg(test)]
mod tests;
