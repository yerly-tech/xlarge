//! What a metadata packet says about the document.
//!
//! Signing programs write the packet again to note their own name and the
//! hour. The title, the author and the description are what a reader shows,
//! so those have to stay. This is not an XML reader: it compares words, and a
//! packet it cannot follow is not equal to anything.

/// The elements a reader shows: what every one shows, and what Acrobat has in
/// its window for the rest, the rights and who wrote the description.
const SHOWN: &[&str] = &[
    "title",
    "creator",
    "description",
    "subject",
    "Keywords",
    "rights",
    "Marked",
    "UsageTerms",
    "WebStatement",
    "AuthorsPosition",
    "CaptionWriter",
];

/// The shown elements and their words, sorted. `None` means the packet uses
/// something this does not follow.
#[derive(Debug)]
pub(super) struct Described(Option<Vec<(String, String)>>);

impl PartialEq for Described {
    fn eq(&self, other: &Self) -> bool {
        matches!((&self.0, &other.0), (Some(one), Some(two)) if one == two)
    }
}

pub(super) fn described(packet: &[u8]) -> Described {
    Described(read(packet))
}

fn read(packet: &[u8]) -> Option<Vec<(String, String)>> {
    let text = std::str::from_utf8(packet).ok()?;
    if text.contains("<!") {
        return None;
    }
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))?;
        let name = &rest[..end];
        let tag_end = end_of_tag(rest)?;
        // A shown value may also be written as an attribute. iText does that
        // with the keywords.
        let inside = rest.get(end..tag_end)?;
        match name.chars().next() {
            Some('?') => {}
            Some(_) => shown_beside(inside, &mut found)?,
            None if inside.contains('=') => return None,
            None => {}
        }
        let local = name.rsplit(':').next().unwrap_or(name);
        let empty = rest[..tag_end].ends_with('/');
        rest = &rest[tag_end + 1..];
        if name.is_empty() || empty || !SHOWN.contains(&local) {
            continue;
        }
        let close = format!("</{name}");
        let close_at = rest.find(&close)?;
        let words = words(&rest[..close_at])?;
        if !words.is_empty() {
            found.push((local.to_string(), words));
        }
        rest = &rest[close_at + close.len()..];
    }
    // iText 7 and 8 write the keywords a second time, one by one.
    let keywords: Vec<String> = values(&found, "Keywords")
        .map(|words| {
            words
                .split([',', ';', ' '])
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    found.retain(|(name, words)| name != "subject" || !keywords.contains(words));
    found.sort();
    Some(found)
}

fn values<'f>(found: &'f [(String, String)], name: &'f str) -> impl Iterator<Item = &'f String> {
    let named = found.iter().filter(move |(other, _)| other == name);
    named.map(|(_, words)| words)
}

/// Add the shown values among the attributes of a tag.
fn shown_beside(attributes: &str, found: &mut Vec<(String, String)>) -> Option<()> {
    let mut rest = attributes.trim_end_matches('/').trim();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|sign| matches!(sign, '"' | '\''))?;
        let (value, after) = after[1..].split_once(quote)?;
        let name = name.trim_end();
        if name.contains(char::is_whitespace) {
            return None;
        }
        let words = words(value)?;
        if let Some((_, local)) = name.rsplit_once(':')
            && SHOWN.contains(&local)
            && !words.is_empty()
        {
            found.push((local.to_string(), words));
        }
        rest = after.trim_start();
    }
    Some(())
}

/// Where the tag that `rest` begins in ends. The sign that ends it may also
/// stand inside the quotes of an attribute. Quotes anywhere else, and a tag
/// inside a tag, are not XML, and readers differ about what is not.
fn end_of_tag(rest: &str) -> Option<usize> {
    if rest.starts_with('?') {
        return rest.find("?>").map(|at| at + 1);
    }
    let mut quote = None;
    let mut last = ' ';
    for (at, letter) in rest.char_indices() {
        match (quote, letter) {
            (_, '<') => return None,
            (None, '>') => return Some(at),
            (None, '"' | '\'') if last == '=' => quote = Some(letter),
            (None, '"' | '\'') => return None,
            (Some(open), _) if open == letter => quote = None,
            _ => {}
        }
        if !letter.is_whitespace() {
            last = letter;
        }
    }
    None
}

fn is_a_language(attributes: &str) -> bool {
    let value = attributes.trim_start().strip_prefix("xml:lang=");
    let inside = |quote| value.and_then(|value| value.strip_prefix(quote)?.strip_suffix(quote));
    inside('"').or_else(|| inside('\'')).is_some_and(|name| {
        name.bytes()
            .all(|sign| sign == b'-' || sign.is_ascii_alphanumeric())
    })
}

/// The text between the tags, with single spaces and plain letters. A tag in
/// there says at most which language it is in: whatever else stands beside its
/// name, one reader shows it and another does not.
fn words(inner: &str) -> Option<String> {
    let mut plain = String::new();
    let mut left = inner;
    while let Some(at) = left.find('<') {
        plain.push_str(&left[..at]);
        plain.push(' ');
        left = &left[at + 1..];
        let end = end_of_tag(left)?;
        let tag = left[..end].trim_end_matches('/').trim_end();
        if tag
            .find(char::is_whitespace)
            .is_some_and(|at| !is_a_language(&tag[at..]))
        {
            return None;
        }
        left = &left[end + 1..];
    }
    plain.push_str(left);
    let mut out = String::new();
    let mut rest = plain.as_str();
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = at + rest[at..].find(';')?;
        out.push(match &rest[at + 1..end] {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            code => {
                let code = code.strip_prefix('#')?;
                let number = match code.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => code.parse().ok()?,
                };
                char::from_u32(number)?
            }
        });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_may_change_and_the_title_may_not() {
        let packet = |title: &str, tool: &str| {
            described(
                format!(
                    "<x:xmpmeta><rdf:Description><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{title}</rdf:li></rdf:Alt></dc:title><xmp:CreatorTool>{tool}</xmp:CreatorTool></rdf:Description></x:xmpmeta>"
                )
                .as_bytes(),
            )
        };
        assert_eq!(
            packet("Report 7 &amp; 8", "a"),
            packet("Report  7 &#38; 8", "b")
        );
        assert_ne!(packet("Report 7", "a"), packet("Report 8", "a"));
        assert_ne!(
            packet("Report 7", "a"),
            described(b"<rdf:Description/>"),
            "a title that is gone is a change"
        );
        let hidden = b"<!-- --><rdf:Description/>";
        assert_ne!(described(hidden), described(hidden));
        // The sign that ends a tag does not end it inside quotes.
        for (hidden, is_followed) in [
            ("<x:y a=\">\" dc:title=\"Report 8\"/>", true),
            ("<x:y a='>' dc:title='Report 8'/>", true),
            ("<x:y a=\"'>\" dc:title = \"Report 8\"/>", true),
            ("<x:y a dc:title=\"Report 8\"/>", false),
            ("</x:y dc:title=\"Report 8\">", false),
            ("<x:y a=\">\"/><dc:title>Report 7</dc:title>", true),
            (
                "<dc:title><rdf:li a=\">Report 8\">Report 7</rdf:li></dc:title>",
                false,
            ),
            // What one reader finds in a shown element and another does not.
            (
                "<dc:title><rdf:Alt dc:rights=\"Paid\"><rdf:li>Report 7</rdf:li></rdf:Alt></dc:title>",
                false,
            ),
            (
                "<dc:title><rdf:li xml:lang=\"en\"dc:rights=\"Paid\">Report 7</rdf:li></dc:title>",
                false,
            ),
            (
                "<dc:title><rdf:li xml:lang=\"en\" dc:rights=\"Paid\">Report 7</rdf:li></dc:title>",
                false,
            ),
            (
                "<dc:title><rdf:li rdf:value=\"Report 8\"/>Report 7</dc:title>",
                false,
            ),
            (
                "<dc:title><rdf:li xml:lang='tr-TR'>Report 7</rdf:li></dc:title>",
                true,
            ),
            ("<x:y a=\">", false),
            ("<?x '?><dc:title>Report 8</dc:title><?x '?>", true),
            ("<?x a=\">\"?><dc:title>Report 7</dc:title>", true),
            ("<x:y '><dc:title>Report 8</dc:title><x:y '>", false),
            (
                "<x:y></x:y '><dc:title>Report 8</dc:title><x:y a='>'/>",
                false,
            ),
            ("<x:y a=\"<dc:title>Report 8</dc:title>\"/>", false),
        ] {
            let read = described(hidden.as_bytes());
            assert_eq!(
                read == described(hidden.as_bytes()),
                is_followed,
                "{hidden}"
            );
            let ours = read == described(b"<dc:title>Report 7</dc:title>");
            assert_eq!(ours, is_followed && hidden.contains("Report 7"), "{hidden}");
        }
        for more in [
            "<dc:rights>Paid</dc:rights>",
            "<x:y xmpRights:Marked='True'/>",
        ] {
            let title = "<dc:title>Report 7</dc:title>";
            let said = described(format!("{title}{more}").as_bytes());
            assert_ne!(said, described(title.as_bytes()), "{more}");
        }
        assert_ne!(described(b"<dc:title>"), described(b"<dc:title>"));
        assert_ne!(described(&[0xff]), described(&[0xff]));
    }
}
