//! Where an element stands in a file. A `Name`, an `ID` or a `TaxAmount` may
//! stand at many places of an invoice, so it is asked for by its path from the
//! element it belongs to, and never by the first one in the text.
//!
//! A name is compared without its prefix, and a path is as `rules` writes one:
//! `Item/Name`. A file is not refused here for a namespace it did not declare.

use xlarge_platform::error::{AppError, Result};

/// One element: what its start tag says and what is between its two tags.
#[derive(Clone, Copy)]
pub(crate) struct Element<'a> {
    name: &'a str,
    attributes: &'a str,
    inner: &'a str,
}

/// The file's own element, if it is closed and the only one.
///
/// A file with a DOCTYPE has none. Neither the authority nor the network sends
/// one, and what it declares may look like an invoice before the real one.
pub(crate) fn root(xml: &str) -> Option<Element<'_>> {
    match children(xml)[..] {
        [root] => Some(root),
        _ => None,
    }
}

/// The element an invoice travels in, between two access points and between two
/// integrators of the Turkish authority.
const ENVELOPE: &str = "StandardBusinessDocument";

/// The two places of an envelope that hold an invoice: beside the header, as
/// Peppol's has it, and in the authority's package.
const ENCLOSED: [&str; 2] = ["Invoice", "Package/Elements/ElementList/Invoice"];

/// The file's own invoice, or the one in its envelope. An invoice anywhere else
/// in a file is an attachment or an example, and `bad` is the answer. The
/// authority's package may hold many: taking the first would lose the others
/// without a word, so that is refused and said.
pub(crate) fn invoice<'a>(xml: &'a str, bad: &str) -> Result<Element<'a>> {
    let root = root(xml).ok_or_else(|| AppError::new(bad))?;
    if root.name != ENVELOPE {
        return Ok(root);
    }
    let enclosed: Vec<_> = ENCLOSED.iter().flat_map(|path| root.all(path)).collect();
    match enclosed[..] {
        [one] => Ok(one),
        [] => Err(AppError::new(bad)),
        _ => Err(AppError::new("edocument.many_invoices")),
    }
}

impl<'a> Element<'a> {
    /// Every element at this path, in the order of the file.
    pub(crate) fn all(self, path: &str) -> Vec<Self> {
        let mut at = vec![self];
        for name in path.split('/') {
            at = at
                .into_iter()
                .flat_map(|element| children(element.inner))
                .filter(|child| child.name == name)
                .collect();
        }
        at
    }

    pub(crate) fn first(self, path: &str) -> Option<Self> {
        self.all(path).into_iter().next()
    }

    /// What the first element at this path says, unless it says nothing.
    pub(crate) fn said(self, path: &str) -> Option<String> {
        self.first(path)
            .map(Self::text)
            .filter(|text| !text.is_empty())
    }

    pub(crate) fn text(self) -> String {
        text(self.inner)
    }

    pub(crate) fn attribute(self, name: &str) -> Option<String> {
        let mut rest = self.attributes;
        loop {
            let (key, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (written, left) = after[1..].split_once(quote)?;
            if key.trim() == name {
                return Some(value(written));
            }
            rest = left;
        }
    }
}

/// The elements directly in this text. One that is not closed is left out.
fn children(text: &str) -> Vec<Element<'_>> {
    let mut found = Vec::new();
    let mut open: Option<Element<'_>> = None;
    let (mut depth, mut from) = (0_usize, 0);
    let mut body = 0;
    while let Some((start, end)) = next_tag(text, from) {
        from = end;
        let tag = &text[start + 1..end - 1];
        if tag.starts_with('/') {
            let Some(less) = depth.checked_sub(1) else {
                break;
            };
            depth = less;
            if depth == 0
                && let Some(element) = open.take()
            {
                found.push(Element {
                    inner: &text[body..start],
                    ..element
                });
            }
            continue;
        }
        let closed = tag.ends_with('/');
        if depth == 0 {
            let tag = tag.trim_end_matches('/');
            let (name, attributes) = tag
                .split_once(|c: char| c.is_whitespace())
                .unwrap_or((tag, ""));
            let element = Element {
                name: name.rsplit(':').next().unwrap_or(name),
                attributes,
                inner: "",
            };
            if closed {
                found.push(element);
            } else {
                open = Some(element);
                body = end;
            }
        }
        if !closed {
            depth += 1;
        }
    }
    found
}

/// Where the next start or end tag begins and ends. A comment, a note to a
/// program and a part written as plain text are stepped over. At a declaration
/// the reading ends, so nothing around it or after it is an element.
fn next_tag(text: &str, mut from: usize) -> Option<(usize, usize)> {
    'next: loop {
        let start = from + text[from..].find('<')?;
        let rest = &text[start..];
        for (opens, closes) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
            if let Some(inside) = rest.strip_prefix(opens) {
                from = start + opens.len() + inside.find(closes)? + closes.len();
                continue 'next;
            }
        }
        if rest.starts_with("<!") {
            return None;
        }
        let mut quote = None;
        for (at, c) in rest.char_indices() {
            match (quote, c) {
                (None, '>') => return Some((start, start + at + 1)),
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), _) if open == c => quote = None,
                _ => {}
            }
        }
        return None;
    }
}

/// What stands between two tags, as any reader of XML reads it, with no space
/// around it: a part written as plain text is itself, a comment and a note to a
/// program are nothing, and an entity is its letter. An element inside is no
/// part of a text; it stays as it was typed, so an amount with one is no number.
pub(crate) fn text(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(at) = rest.find('<') {
        decode(&rest[..at], &mut out);
        rest = &rest[at..];
        rest = if let Some(inside) = rest.strip_prefix("<![CDATA[") {
            let (plain, after) = inside.split_once("]]>").unwrap_or((inside, ""));
            lines(plain, &mut out);
            after
        } else if let Some(inside) = rest.strip_prefix("<!--") {
            inside.split_once("-->").map_or("", |(_, after)| after)
        } else if let Some(inside) = rest.strip_prefix("<?") {
            inside.split_once("?>").map_or("", |(_, after)| after)
        } else {
            out.push('<');
            &rest[1..]
        };
    }
    decode(rest, &mut out);
    out.trim().to_string()
}

/// The value of an attribute, its entities read.
pub(crate) fn value(written: &str) -> String {
    let mut out = String::with_capacity(written.len());
    decode(written, &mut out);
    out
}

/// Each entity as its letter. One that nobody defined, and a number that is no
/// letter, stay as they were typed: `R&D;` in a seller's name costs nobody the
/// bill, and a person sees what was sent. Where a number or a date is asked for,
/// what is left of it is neither, and is refused there.
fn decode(written: &str, out: &mut String) {
    let mut rest = written;
    while let Some(at) = rest.find('&') {
        lines(&rest[..at], out);
        rest = &rest[at + 1..];
        let named = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .and_then(|end| {
                let after = rest[end..].strip_prefix(';')?;
                Some((letter(&rest[..end])?, after))
            });
        if let Some((letter, after)) = named {
            out.push(letter);
            rest = after;
        } else {
            out.push('&');
        }
    }
    lines(rest, out);
}

/// The letter of `amp`, `#252` or `#xFC`, if it is one a file may hold.
fn letter(name: &str) -> Option<char> {
    match name {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        _ => {}
    }
    let number = name.strip_prefix('#')?;
    let code = match number.strip_prefix('x') {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => number.parse(),
    };
    char::from_u32(code.ok()?).filter(|c| {
        matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
    })
}

/// The end of a line is one letter, whichever machine wrote the file.
fn lines(written: &str, out: &mut String) {
    for (at, line) in written.split('\r').enumerate() {
        if at > 0 && !line.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_followed_and_nothing_else_is() {
        let xml = r#"<?xml version="1.0"?><!-- <a>no</a> --><r>
            <x:b n='1 > 0' id="two"><a>inner</a></x:b><a/>
            <![CDATA[<a>no</a>]]><a >own &amp; only</a></r>"#;
        let root = root(xml).expect("a file");
        assert_eq!(root.all("a").len(), 2);
        assert_eq!(root.said("a"), None, "the first one says nothing");
        assert_eq!(root.all("a")[1].text(), "own & only");
        assert_eq!(root.said("b/a").as_deref(), Some("inner"));
        let b = root.first("b").expect("b");
        assert_eq!(b.attribute("n").as_deref(), Some("1 > 0"));
        assert_eq!(b.attribute("id").as_deref(), Some("two"));
        assert_eq!(b.attribute("d"), None);
        assert!(root.first("inner").is_none());
    }

    #[test]
    fn a_file_cut_short_has_no_element() {
        assert!(super::root("<r><a>1</a>").is_none());
        assert!(super::root("</r><r/>").is_none());
        assert!(super::root("<r a=\"").is_none());
    }
}
