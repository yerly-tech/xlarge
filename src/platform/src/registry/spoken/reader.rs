//! Match only whole sentences against the checked declarations.
use super::normal_form;
use crate::manifest::SpokenDecl;
use std::{collections::BTreeMap, ops::Range};

pub const MAX_BYTES: usize = 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct Capture<'a> {
    pub words: &'a str,
    pub span: Range<usize>,
}

pub type Fields<'a> = BTreeMap<&'a str, Capture<'a>>;

pub struct Hit<'a> {
    pub entry: &'a SpokenDecl,
    pub fields: Fields<'a>,
}

pub enum Reading<'a> {
    None,
    One(Hit<'a>),
    /// Two witnesses suffice to refuse a guess even with many possible splits.
    Ambiguous(Vec<Hit<'a>>),
}

pub fn read<'a>(
    sentence: &'a str,
    lang: &str,
    entries: impl IntoIterator<Item = &'a SpokenDecl>,
) -> Reading<'a> {
    if sentence.len() > MAX_BYTES {
        return Reading::None;
    }
    let words: Vec<_> = sentence
        .split_whitespace()
        .map(|word| {
            let start = word.as_ptr() as usize - sentence.as_ptr() as usize;
            (normal_form(lang, word), start..start + word.len())
        })
        .collect();
    let mut hits = Vec::<Hit>::new();
    for entry in entries {
        for phrase in entry.phrases.get(lang).into_iter().flatten() {
            for fields in splits(sentence, lang, &words, phrase) {
                if hits
                    .iter()
                    .any(|hit| hit.entry.action == entry.action && hit.fields == fields)
                {
                    continue;
                }
                hits.push(Hit { entry, fields });
                if hits.len() == 2 {
                    return Reading::Ambiguous(hits);
                }
            }
        }
    }
    hits.pop().map_or(Reading::None, Reading::One)
}

// Each column holds at most two ways to consume that prefix. A placeholder
// ending here can start at any earlier reachable column. Carry those starts
// forward once instead of retrying the remaining phrase for every split.
fn splits<'a>(
    sentence: &'a str,
    lang: &str,
    words: &[(String, Range<usize>)],
    phrase: &'a str,
) -> Vec<Fields<'a>> {
    let mut states = vec![Vec::new(); words.len() + 1];
    states[0].push(Fields::new());
    for token in phrase.split_whitespace() {
        let mut next = vec![Vec::new(); words.len() + 1];
        if let Some(field) = token.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            // Two adjacent slots cannot consume one word or form a new field name.
            if field.contains(['{', '}']) {
                return Vec::new();
            }
            let mut starts = Vec::new();
            for (i, (_, range)) in words.iter().enumerate() {
                for path in states[i].drain(..).take(2 - starts.len()) {
                    starts.push((range.start, path));
                }
                for (start, path) in &starts {
                    let span = *start..range.end;
                    let mut fields = path.clone();
                    fields.insert(
                        field,
                        Capture {
                            words: &sentence[span.clone()],
                            span,
                        },
                    );
                    next[i + 1].push(fields);
                }
            }
        } else {
            let literal = normal_form(lang, token);
            for (i, (word, _)) in words.iter().enumerate() {
                if *word == literal {
                    next[i + 1] = std::mem::take(&mut states[i]);
                }
            }
        }
        states = next;
    }
    states.pop().unwrap_or_default()
}
