//! DER, read as hostile input and written plainly.
//!
//! Every length is checked against what is left, so a reader never runs past
//! its bytes. Some signing programs write the outer layers of a signature
//! with open lengths; `definite` closes them and leaves what is inside a closed
//! layer, and so everything that was signed, as it was.

/// The bytes are not the structure that was expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Malformed;

type Read<T> = Result<T, Malformed>;

pub(crate) const BOOLEAN: u8 = 0x01;
pub(crate) const INTEGER: u8 = 0x02;
pub(crate) const BITS: u8 = 0x03;
pub(crate) const OCTETS: u8 = 0x04;
pub(crate) const NULL: u8 = 0x05;
pub(crate) const OID: u8 = 0x06;
pub(crate) const ENUMERATED: u8 = 0x0a;
pub(crate) const UTC_TIME: u8 = 0x17;
pub(crate) const TIME: u8 = 0x18;
pub(crate) const SEQUENCE: u8 = 0x30;
pub(crate) const SET: u8 = 0x31;

/// One value: its tag, its content, and all of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Item<'a> {
    pub(crate) tag: u8,
    pub(crate) body: &'a [u8],
    pub(crate) whole: &'a [u8],
}

impl<'a> Item<'a> {
    pub(crate) fn inside(&self) -> Reader<'a> {
        Reader(self.body)
    }

    /// A positive whole number that fits.
    pub(crate) fn number(&self) -> Read<u64> {
        match self.body {
            [] | [0x80..=0xff, ..] => Err(Malformed),
            [0, rest @ ..] | rest if rest.len() <= 8 => {
                Ok(rest.iter().fold(0, |sum, byte| sum << 8 | u64::from(*byte)))
            }
            _ => Err(Malformed),
        }
    }

    /// The bytes of a bit string that is a whole number of bytes.
    pub(crate) fn bits(&self) -> Read<&'a [u8]> {
        match self.body.split_first() {
            Some((0, bytes)) => Ok(bytes),
            _ => Err(Malformed),
        }
    }

    /// Seconds since 1970, from a UTCTime or a GeneralizedTime in UTC.
    /// Parts of a second are dropped.
    pub(crate) fn time(&self) -> Read<i64> {
        let text = self.body.strip_suffix(b"Z").ok_or(Malformed)?;
        let (year, rest) = match self.tag {
            UTC_TIME => {
                let (year, rest) = text.split_at_checked(2).ok_or(Malformed)?;
                let year = digits(year)?;
                (if year < 50 { 2000 + year } else { 1900 + year }, rest)
            }
            TIME => {
                let (year, rest) = text.split_at_checked(4).ok_or(Malformed)?;
                (digits(year)?, rest)
            }
            _ => return Err(Malformed),
        };
        let (clock, fraction) = rest.split_at_checked(10).ok_or(Malformed)?;
        if let Some((point, fraction)) = fraction.split_first()
            && (*point != b'.' || fraction.is_empty() || !fraction.iter().all(u8::is_ascii_digit))
        {
            return Err(Malformed);
        }
        let part = |at: usize| digits(&clock[at..at + 2]);
        let (month, day) = (part(0)?, part(2)?);
        let (hour, minute, second) = (part(4)?, part(6)?, part(8)?);
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 60
        {
            return Err(Malformed);
        }
        Ok(days(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
    }
}

fn digits(text: &[u8]) -> Read<i64> {
    if !text.iter().all(u8::is_ascii_digit) {
        return Err(Malformed);
    }
    Ok(text
        .iter()
        .fold(0, |sum, byte| sum * 10 + i64::from(byte - b'0')))
}

/// Howard Hinnant's days_from_civil: days since 1970-01-01.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The values that are left.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn done(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }

    pub(crate) fn any(&mut self) -> Read<Item<'a>> {
        let (item, rest) = split(self.0)?;
        self.0 = rest;
        Ok(item)
    }

    pub(crate) fn take(&mut self, tag: u8) -> Read<Item<'a>> {
        let item = self.any()?;
        if item.tag == tag {
            Ok(item)
        } else {
            Err(Malformed)
        }
    }

    /// The next value when it has this tag.
    pub(crate) fn maybe(&mut self, tag: u8) -> Read<Option<Item<'a>>> {
        if self.peek() == Some(tag) {
            self.any().map(Some)
        } else {
            Ok(None)
        }
    }

    pub(crate) fn end(&self) -> Read<()> {
        if self.done() { Ok(()) } else { Err(Malformed) }
    }

    /// Everything that is left, as values of one tag.
    pub(crate) fn all(mut self, tag: u8) -> Read<Vec<Item<'a>>> {
        let mut items = Vec::new();
        while !self.done() {
            items.push(self.take(tag)?);
        }
        Ok(items)
    }
}

/// The one value these bytes are.
pub(crate) fn whole(bytes: &[u8], tag: u8) -> Read<Item<'_>> {
    let mut reader = Reader(bytes);
    let item = reader.take(tag)?;
    reader.end()?;
    Ok(item)
}

fn split(bytes: &[u8]) -> Read<(Item<'_>, &[u8])> {
    let (tag, header, length) = head(bytes)?;
    let end = header
        .checked_add(length.ok_or(Malformed)?)
        .ok_or(Malformed)?;
    let (whole, rest) = bytes.split_at_checked(end).ok_or(Malformed)?;
    let item = Item {
        tag,
        body: &whole[header..],
        whole,
    };
    Ok((item, rest))
}

/// The tag, where the content starts, and its length when it is written.
fn head(bytes: &[u8]) -> Read<(u8, usize, Option<usize>)> {
    let [tag, first, ..] = *bytes else {
        return Err(Malformed);
    };
    if tag & 0x1f == 0x1f {
        return Err(Malformed);
    }
    if first < 0x80 {
        return Ok((tag, 2, Some(first.into())));
    }
    let count = usize::from(first & 0x7f);
    if count == 0 {
        return Ok((tag, 2, None));
    }
    if count > 4 {
        return Err(Malformed);
    }
    let length = bytes
        .get(2..2 + count)
        .ok_or(Malformed)?
        .iter()
        .fold(0usize, |sum, byte| sum << 8 | usize::from(*byte));
    Ok((tag, 2 + count, Some(length)))
}

/// The first value in `bytes` with every open length closed, and what follows.
pub(crate) fn definite(bytes: &[u8]) -> Read<(Vec<u8>, &[u8])> {
    close(bytes, 0)
}

fn close(bytes: &[u8], depth: usize) -> Read<(Vec<u8>, &[u8])> {
    const MAX_DEPTH: usize = 16;
    const PIECES: u8 = OCTETS | 0x20;
    let (tag, header, length) = head(bytes)?;
    if length.is_some() {
        let (item, rest) = split(bytes)?;
        return Ok((item.whole.to_vec(), rest));
    }
    if tag & 0x20 == 0 || depth > MAX_DEPTH {
        return Err(Malformed);
    }
    let mut rest = &bytes[header..];
    let mut body = Vec::new();
    while !rest.starts_with(&[0, 0]) {
        let (item, after) = close(rest, depth + 1)?;
        if tag == PIECES {
            body.extend_from_slice(whole(&item, OCTETS)?.body);
        } else {
            body.extend(item);
        }
        rest = after;
    }
    let tag = if tag == PIECES { OCTETS } else { tag };
    Ok((tlv(tag, &body), &rest[2..]))
}

pub(crate) fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if body.len() < 0x80 {
        out.push(body.len() as u8);
    } else {
        let bytes = body.len().to_be_bytes();
        let skip = bytes.iter().take_while(|byte| **byte == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
    out.extend_from_slice(body);
    out
}

pub(crate) fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, &parts.concat())
}

/// An object identifier from its dotted form.
pub(crate) fn oid(dotted: &str) -> Read<Vec<u8>> {
    let arcs: Vec<u64> = dotted
        .split('.')
        .map(|arc| arc.parse().map_err(|_| Malformed))
        .collect::<Read<_>>()?;
    let [first, second, rest @ ..] = &arcs[..] else {
        return Err(Malformed);
    };
    if *first > 2 || *first < 2 && *second > 39 || *second > u64::MAX - 80 {
        return Err(Malformed);
    }
    let mut body = Vec::new();
    for arc in std::iter::once(&(first * 40 + second)).chain(rest) {
        let mut groups = vec![(arc & 0x7f) as u8];
        let mut left = arc >> 7;
        while left > 0 {
            groups.push(0x80 | (left & 0x7f) as u8);
            left >>= 7;
        }
        body.extend(groups.iter().rev());
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_read_to_the_second() {
        let time = |tag, text: &str| {
            let bytes = tlv(tag, text.as_bytes());
            whole(&bytes, tag).expect("reads").time()
        };
        assert_eq!(time(TIME, "20231114221320Z"), Ok(1_700_000_000));
        assert_eq!(time(TIME, "20231114221320.75Z"), Ok(1_700_000_000));
        assert_eq!(time(UTC_TIME, "700101000000Z"), Ok(0));
        assert_eq!(time(UTC_TIME, "240229000000Z"), Ok(1_709_164_800));
        for text in [
            "",
            "Z",
            "20231114221320",
            "20231314221320Z",
            "2023111422132Z",
            "20231114221320.Z",
            "+0231114221320Z",
        ] {
            assert_eq!(time(TIME, text), Err(Malformed), "{text}");
        }
    }

    #[test]
    fn a_number_and_a_dotted_name_are_read_and_written() {
        let number = |body: &[u8]| whole(&tlv(INTEGER, body), INTEGER).map(|item| item.number());
        assert_eq!(number(&[1, 0]), Ok(Ok(256)));
        assert_eq!(number(&[0, 0xff]), Ok(Ok(255)));
        assert_eq!(
            number(&[0, 255, 255, 255, 255, 255, 255, 255, 255]),
            Ok(Ok(u64::MAX))
        );
        for body in [&[][..], &[0x80], &[1; 9]] {
            assert_eq!(number(body), Ok(Err(Malformed)));
        }
        assert_eq!(
            oid("1.2.840.10045.3.1.7"),
            Ok(vec![0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7])
        );
        assert_eq!(oid("2.16.840"), Ok(vec![0x60, 0x86, 0x48]));
        for text in ["", "1", "3.1", "1.40", "1.x", "2.18446744073709551615"] {
            assert_eq!(oid(text), Err(Malformed), "{text}");
        }
    }

    #[test]
    fn open_lengths_are_closed_and_signed_bytes_stay() {
        // SEQUENCE (open) { OCTET STRING (open) { 01, 02 }, SET (closed) }, then a rest.
        let set = [0x31, 0x81, 0x01, 0x05];
        let mut open = vec![0x30, 0x80, 0x24, 0x80, 4, 1, 1, 4, 1, 2, 0, 0];
        open.extend(set);
        open.extend([0, 0, 0xff]);
        let (closed, rest) = definite(&open).expect("closes");
        assert_eq!(closed, sequence(&[&[4, 2, 1, 2], &set]));
        assert_eq!(rest, [0xff]);
        let deep = [0x30u8, 0x80].repeat(1000);
        assert_eq!(definite(&deep), Err(Malformed));
    }

    #[test]
    fn a_length_past_the_end_is_refused() {
        for bytes in [
            &[][..],
            &[0x30],
            &[0x30, 5, 0],
            &[0x30, 0x84, 0xff, 0xff, 0xff, 0xff],
            &[0x30, 0x85, 0, 0, 0, 0, 0],
            &[0x1f, 1, 0],
            &[0x30, 0x80, 0],
        ] {
            assert_eq!(Reader(bytes).any(), Err(Malformed));
        }
        assert_eq!(whole(&[5, 0, 0], 5), Err(Malformed));
        let long = tlv(OCTETS, &[7; 70_000]);
        assert_eq!(whole(&long, OCTETS).expect("reads").body.len(), 70_000);
    }
}
