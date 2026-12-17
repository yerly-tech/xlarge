/// A pattern found in the raw text, and what kind it was.
pub(crate) struct Pattern {
    pub(crate) kind: &'static str,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Every pattern of part C found in `text`, in a stable order. `numbers` is
/// false for headers, where a byte count is not a person's number.
pub(crate) fn patterns(text: &str, numbers: bool) -> Vec<Pattern> {
    let mut found = Vec::new();
    for (start, end, kind) in emails(text) {
        found.push(Pattern { kind, start, end });
    }
    for (start, end, kind) in urls(text) {
        found.push(Pattern { kind, start, end });
    }
    for (start, end, kind) in plates(text) {
        found.push(Pattern { kind, start, end });
    }
    for (digits, start, end) in digit_runs(text) {
        if bounded(text, start, end)
            && let Some(kind) = number_kind(&digits, numbers)
        {
            found.push(Pattern { kind, start, end });
        }
    }
    for (start, end) in ibans(text) {
        found.push(Pattern {
            kind: "iban",
            start,
            end,
        });
    }
    found
}

/// Whether a run is a token of its own: no letter or digit touches it on
/// either side. A card number inside a session digest or a long identifier is
/// not a card number.
fn bounded(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

/// What a run of digits is, the checksummed kinds first.
fn number_kind(digits: &str, numbers: bool) -> Option<&'static str> {
    if tckn(digits) {
        return Some("tckn");
    }
    if tax_number(digits) {
        return Some("tax");
    }
    if card(digits) {
        return Some("card");
    }
    if phone(digits) {
        return Some("phone");
    }
    (numbers && digits.len() > 4).then_some("number")
}

/// Digits with the separators a person writes between them, and where the run
/// began and ended in the raw text.
fn digit_runs(text: &str) -> Vec<(String, usize, usize)> {
    let mut runs = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if !ch.is_ascii_digit() {
            continue;
        }
        let mut digits = String::new();
        digits.push(ch);
        let mut end = start + ch.len_utf8();
        loop {
            let mut looked = 0;
            while let Some((_, next)) = chars.peek() {
                if separator(*next) || next.is_whitespace() {
                    chars.next();
                    looked += 1;
                } else {
                    break;
                }
            }
            match chars.peek() {
                Some((at, next)) if next.is_ascii_digit() => {
                    let (at, next) = chars.next().expect("a digit");
                    digits.push(next);
                    end = at + next.len_utf8();
                }
                _ => {
                    let _ = looked;
                    break;
                }
            }
        }
        runs.push((digits, start, end));
    }
    runs
}

/// An IBAN's raw span: a token that begins with two letters and two digits,
/// has 15 to 34 alphanumerics once its spaces and hyphens are gone, and passes
/// its modulo-97 check. A token may be followed by other words, so the **last**
/// prefix that passes the check is taken and the scan stops as soon as the
/// candidate is longer than an IBAN can be. Reading the whole token, never a
/// prefix, keeps a session digest or identifier from looking like one.
fn ibans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + 4 <= bytes.len() {
        let starts_token = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let shape = bytes[at].is_ascii_alphabetic()
            && bytes[at + 1].is_ascii_alphabetic()
            && bytes[at + 2].is_ascii_digit()
            && bytes[at + 3].is_ascii_digit();
        if !starts_token || !shape {
            at += 1;
            continue;
        }
        let mut cursor = at;
        let mut value = String::new();
        let mut last_valid = None;
        while cursor < bytes.len() {
            let byte = bytes[cursor];
            if byte.is_ascii_alphanumeric() {
                value.push(byte.to_ascii_uppercase() as char);
            } else if byte == b' ' || byte == b'-' {
                // A separator belongs to the span only when a digit or letter
                // follows it; the end of the value is the last one of those.
                cursor += 1;
                continue;
            } else {
                break;
            }
            cursor += 1;
            if value.len() > 34 {
                break;
            }
            if (15..=34).contains(&value.len()) && iban(&value) {
                last_valid = Some((at, cursor));
            }
        }
        match last_valid {
            Some((start, end)) => {
                found.push((start, end));
                at = end;
            }
            None => at += 1,
        }
    }
    found
}

/// A separator a person writes inside a number or an IBAN.
fn separator(ch: char) -> bool {
    matches!(ch, '-' | '.' | '/' | '+' | '(' | ')')
}

/// A Turkish ID number: eleven digits, the first not zero, and both checksums.
fn tckn(digits: &str) -> bool {
    let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if d.len() != 11 || d[0] == 0 {
        return false;
    }
    let odd = d[0] + d[2] + d[4] + d[6] + d[8];
    let even = d[1] + d[3] + d[5] + d[7];
    let tenth = (odd * 7).wrapping_sub(even) % 10;
    if tenth != d[9] {
        return false;
    }
    (d[..10].iter().sum::<u32>()) % 10 == d[10]
}

/// A Turkish tax number: ten digits and its own checksum.
fn tax_number(digits: &str) -> bool {
    let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if d.len() != 10 {
        return false;
    }
    let mut sum = 0u32;
    for (i, digit) in d[..9].iter().enumerate() {
        let tmp = (*digit + 9 - i as u32) % 10;
        if tmp != 0 {
            sum += (tmp * 2u32.pow(9 - i as u32)) % 9;
        }
    }
    let check = (10 - (sum % 10)) % 10;
    check == d[9]
}

/// A card number: 13 to 19 digits and Luhn's checksum.
fn card(digits: &str) -> bool {
    let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&d.len()) {
        return false;
    }
    luhn(&d)
}

fn luhn(d: &[u32]) -> bool {
    let mut sum = 0;
    for (at, digit) in d.iter().rev().enumerate() {
        if at % 2 == 1 {
            let doubled = digit * 2;
            sum += if doubled > 9 { doubled - 9 } else { doubled };
        } else {
            sum += digit;
        }
    }
    sum % 10 == 0
}

/// A Turkish phone number, written with or without its country code.
fn phone(digits: &str) -> bool {
    match digits.len() {
        12 => digits.starts_with("90"),
        11 => digits.starts_with('0') || digits.starts_with('5'),
        10 => digits.starts_with('5'),
        _ => false,
    }
}

/// An IBAN: its shape and its modulo-97 check. The value is compact and upper
/// case; `pay` checks the subscription transfer's IBAN with it too.
pub(crate) fn iban(value: &str) -> bool {
    let bytes = value.as_bytes();
    if !(15..=34).contains(&bytes.len())
        || !bytes[..2].iter().all(u8::is_ascii_alphabetic)
        || !bytes[2..4].iter().all(u8::is_ascii_digit)
        || !bytes[4..].iter().all(u8::is_ascii_alphanumeric)
        || (value.starts_with("TR") && value.len() != 26)
    {
        return false;
    }
    let rearranged = format!("{}{}", &value[4..], &value[..4]);
    let mut rest = 0u64;
    for ch in rearranged.bytes() {
        match ch {
            b'0'..=b'9' => rest = (rest * 10 + u64::from(ch - b'0')) % 97,
            b'A'..=b'Z' => rest = (rest * 100 + u64::from(ch - b'A' + 10)) % 97,
            _ => return false,
        }
    }
    rest == 1
}

/// E-mail addresses in the raw text.
fn emails(text: &str) -> Vec<(usize, usize, &'static str)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b'@' {
            continue;
        }
        let mut start = at;
        while start > 0 && local_byte(bytes[start - 1]) {
            start -= 1;
        }
        if start == at {
            continue;
        }
        let mut end = at + 1;
        while end < bytes.len() && domain_byte(bytes[end]) {
            end += 1;
        }
        let domain = &text[at + 1..end];
        let tld = domain
            .rsplit_once('.')
            .map(|(_, tld)| tld)
            .unwrap_or_default();
        let local = &text[start..at];
        if !domain.contains('.') || tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if local.starts_with('.') || local.ends_with('.') {
            continue;
        }
        if (start > 0 && boundary_byte(bytes[start - 1]))
            || (end < bytes.len() && boundary_byte(bytes[end]))
        {
            continue;
        }
        found.push((start, end, "email"));
    }
    found
}

fn local_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn domain_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-')
}

fn boundary_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'%' | b'+' | b'-' | b'@')
}

/// URLs in the raw text: an `http`, `https` or `www.` address.
fn urls(text: &str) -> Vec<(usize, usize, &'static str)> {
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for prefix in ["http://", "https://", "www."] {
        let mut from = 0;
        while let Some(relative) = lower[from..].find(prefix) {
            let start = from + relative;
            let after = start + prefix.len();
            if after < lower.len()
                && lower.as_bytes()[after].is_ascii_alphanumeric()
                && (start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric())
            {
                let mut end = after;
                while end < lower.len()
                    && !lower.as_bytes()[end].is_ascii_whitespace()
                    && !matches!(lower.as_bytes()[end], b'"' | b'\\' | b')' | b']' | b'}')
                {
                    end += 1;
                }
                found.push((start, end, "url"));
            }
            from = after;
        }
    }
    found
}

/// Turkish plates: a city's two digits, one to three letters, one to five
/// digits, with or without the spaces.
fn plates(text: &str) -> Vec<(usize, usize, &'static str)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + 2 <= bytes.len() {
        if !bytes[at].is_ascii_digit()
            || !bytes[at + 1].is_ascii_digit()
            || (at > 0 && bytes[at - 1].is_ascii_alphanumeric())
        {
            at += 1;
            continue;
        }
        let city: u32 = text[at..at + 2].parse().unwrap_or(0);
        if !(1..=81).contains(&city) {
            at += 1;
            continue;
        }
        let mut cursor = at + 2;
        while cursor < bytes.len() && bytes[cursor] == b' ' {
            cursor += 1;
        }
        let letters = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_alphabetic() {
            cursor += 1;
        }
        let count = cursor - letters;
        if !(1..=3).contains(&count) {
            at += 1;
            continue;
        }
        while cursor < bytes.len() && bytes[cursor] == b' ' {
            cursor += 1;
        }
        let digits = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        let number = cursor - digits;
        if !(1..=5).contains(&number)
            || (cursor < bytes.len() && bytes[cursor].is_ascii_alphanumeric())
        {
            at += 1;
            continue;
        }
        found.push((at, cursor, "plate"));
        at = cursor;
    }
    found
}
