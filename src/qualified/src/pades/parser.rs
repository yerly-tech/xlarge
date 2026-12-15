use super::{Dict, Entry};

pub(super) fn object_dict(
    pdf: &[u8],
    offsets: &[(u32, usize)],
    id: u32,
) -> Result<Dict, &'static str> {
    let value = object_value(pdf, offsets, id)?;
    parse_dict(&value)
}

pub(super) fn object_value(
    pdf: &[u8],
    offsets: &[(u32, usize)],
    id: u32,
) -> Result<Vec<u8>, &'static str> {
    let offset = offsets
        .iter()
        .find(|(number, _)| *number == id)
        .map(|(_, offset)| *offset)
        .ok_or("the pdf is missing an object")?;
    let mut i = offset;
    skip_ws(pdf, &mut i);
    read_u32(pdf, &mut i).ok_or("the pdf object is broken")?;
    skip_ws(pdf, &mut i);
    read_u32(pdf, &mut i).ok_or("the pdf object is broken")?;
    skip_ws(pdf, &mut i);
    if pdf.get(i..).is_none_or(|rest| !rest.starts_with(b"obj")) {
        return Err("the pdf object is broken");
    }
    i += 3;
    skip_ws(pdf, &mut i);
    let start = i;
    parse_value(pdf, &mut i)?;
    Ok(pdf[start..i].to_vec())
}

pub(super) fn entry<'a>(entries: &'a [Entry], name: &[u8]) -> Option<&'a [u8]> {
    entries
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_slice())
}

pub(super) fn take_entry(entries: &mut Dict, name: &[u8]) -> Option<Vec<u8>> {
    let index = entries.iter().rposition(|(key, _)| key == name)?;
    Some(entries.remove(index).1)
}

pub(super) fn set_entry(entries: &mut Dict, name: &[u8], value: Vec<u8>) {
    if let Some(slot) = entries.iter_mut().rev().find(|(key, _)| key == name) {
        slot.1 = value;
    } else {
        entries.push((name.to_vec(), value));
    }
}

pub(super) fn insert_ref(annots: &[u8], id: u32) -> Option<Vec<u8>> {
    let end = annots.iter().rposition(|byte| *byte == b']')?;
    let mut out = annots[..end].to_vec();
    out.extend(format!(" {id} 0 R").into_bytes());
    out.extend_from_slice(&annots[end..]);
    Some(out)
}

pub(super) fn replace_ref(bytes: &[u8], old: u32, new: u32) -> Option<Vec<u8>> {
    let from = format!("{old} 0 R").into_bytes();
    let to = format!("{new} 0 R").into_bytes();
    let mut start = 0;
    while let Some(offset) = bytes[start..]
        .windows(from.len())
        .position(|window| window == from.as_slice())
    {
        let at = start + offset;
        let boundary = at == 0 || !bytes[at - 1].is_ascii_digit();
        if boundary {
            let mut out = bytes[..at].to_vec();
            out.extend_from_slice(&to);
            out.extend_from_slice(&bytes[at + from.len()..]);
            return Some(out);
        }
        start = at + 1;
    }
    None
}

pub(super) fn first_ref(bytes: &[u8]) -> Option<u32> {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_digit()) {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let number = std::str::from_utf8(&bytes[start..i]).ok()?.parse().ok()?;
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'0') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'R') {
                    return Some(number);
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

pub(super) fn parse_ref(raw: &[u8]) -> Option<u32> {
    let mut i = 0;
    skip_ws(raw, &mut i);
    let number = read_u32(raw, &mut i)?;
    skip_ws(raw, &mut i);
    let generation = read_u32(raw, &mut i)?;
    skip_ws(raw, &mut i);
    if generation == 0 && raw.get(i) == Some(&b'R') {
        Some(number)
    } else {
        None
    }
}

pub(super) fn parse_u32(raw: &[u8]) -> Option<u32> {
    let mut i = 0;
    skip_ws(raw, &mut i);
    read_u32(raw, &mut i)
}

pub(super) fn parse_dict(bytes: &[u8]) -> Result<Dict, &'static str> {
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i..).is_none_or(|rest| !rest.starts_with(b"<<")) {
        return Err("the pdf object is not a dictionary");
    }
    i += 2;
    let mut entries = Vec::new();
    loop {
        skip_ws(bytes, &mut i);
        if bytes.get(i..).is_some_and(|rest| rest.starts_with(b">>")) {
            return Ok(entries);
        }
        if bytes.get(i) != Some(&b'/') {
            return Err("the pdf dictionary is broken");
        }
        i += 1;
        let name_at = i;
        while i < bytes.len() && !is_delim(bytes[i]) {
            i += 1;
        }
        let name = bytes[name_at..i].to_vec();
        skip_ws(bytes, &mut i);
        let value_at = i;
        parse_value(bytes, &mut i)?;
        entries.push((name, bytes[value_at..i].to_vec()));
    }
}

pub(super) fn parse_value(bytes: &[u8], i: &mut usize) -> Result<(), &'static str> {
    skip_ws(bytes, i);
    let byte = bytes.get(*i).copied().ok_or("the pdf object is broken")?;
    match byte {
        b'<' if bytes.get(*i + 1) == Some(&b'<') => {
            *i += 2;
            loop {
                skip_ws(bytes, i);
                if bytes.get(*i..).is_some_and(|rest| rest.starts_with(b">>")) {
                    *i += 2;
                    return Ok(());
                }
                if bytes.get(*i) != Some(&b'/') {
                    return Err("the pdf dictionary is broken");
                }
                *i += 1;
                while *i < bytes.len() && !is_delim(bytes[*i]) {
                    *i += 1;
                }
                skip_ws(bytes, i);
                parse_value(bytes, i)?;
            }
        }
        b'<' => {
            *i += 1;
            while *i < bytes.len() && bytes[*i] != b'>' {
                *i += 1;
            }
            if bytes.get(*i) != Some(&b'>') {
                return Err("the pdf string is broken");
            }
            *i += 1;
            Ok(())
        }
        b'[' => {
            *i += 1;
            loop {
                skip_ws(bytes, i);
                if bytes.get(*i) == Some(&b']') {
                    *i += 1;
                    return Ok(());
                }
                parse_value(bytes, i)?;
            }
        }
        b'(' => parse_literal(bytes, i),
        b'/' => {
            *i += 1;
            while *i < bytes.len() && !is_delim(bytes[*i]) {
                *i += 1;
            }
            Ok(())
        }
        b't' | b'f' | b'n' => {
            let word = if byte == b't' {
                b"true".as_slice()
            } else if byte == b'f' {
                b"false".as_slice()
            } else {
                b"null".as_slice()
            };
            if bytes.get(*i..).is_some_and(|rest| rest.starts_with(word)) {
                *i += word.len();
                Ok(())
            } else {
                Err("the pdf object is broken")
            }
        }
        b'+' | b'-' | b'0'..=b'9' | b'.' => {
            if byte == b'+' || byte == b'-' {
                *i += 1;
            }
            let mut saw_digit = false;
            while bytes.get(*i).is_some_and(|item| item.is_ascii_digit()) {
                saw_digit = true;
                *i += 1;
            }
            if bytes.get(*i) == Some(&b'.') {
                *i += 1;
                while bytes.get(*i).is_some_and(|item| item.is_ascii_digit()) {
                    saw_digit = true;
                    *i += 1;
                }
            }
            if !saw_digit {
                return Err("the pdf object is broken");
            }
            let after_number = *i;
            skip_ws(bytes, i);
            if read_u32(bytes, i).is_some() {
                skip_ws(bytes, i);
                if bytes.get(*i) == Some(&b'R')
                    && bytes.get(*i + 1).is_none_or(|next| is_delim(*next))
                {
                    *i += 1;
                    return Ok(());
                }
            }
            *i = after_number;
            Ok(())
        }
        _ => Err("the pdf object is broken"),
    }
}

fn parse_literal(bytes: &[u8], i: &mut usize) -> Result<(), &'static str> {
    *i += 1;
    let mut depth = 1;
    while *i < bytes.len() {
        match bytes[*i] {
            b'\\' => {
                *i += 1;
                if *i < bytes.len() {
                    *i += 1;
                }
            }
            b'(' => {
                depth += 1;
                *i += 1;
            }
            b')' => {
                depth -= 1;
                *i += 1;
                if depth == 0 {
                    return Ok(());
                }
            }
            _ => *i += 1,
        }
    }
    Err("the pdf string is broken")
}
fn is_delim(byte: u8) -> bool {
    matches!(
        byte,
        b' ' | b'\t'
            | b'\n'
            | b'\r'
            | b'\x0c'
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

pub(super) fn skip_ws(bytes: &[u8], i: &mut usize) {
    while bytes
        .get(*i)
        .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'%')
    {
        if bytes[*i] == b'%' {
            while bytes
                .get(*i)
                .is_some_and(|byte| *byte != b'\n' && *byte != b'\r')
            {
                *i += 1;
            }
        } else {
            *i += 1;
        }
    }
}

pub(super) fn skip_spaces(bytes: &[u8], i: &mut usize) {
    while bytes
        .get(*i)
        .is_some_and(|byte| *byte == b' ' || *byte == b'\t')
    {
        *i += 1;
    }
}

pub(super) fn read_u32(bytes: &[u8], i: &mut usize) -> Option<u32> {
    let start = *i;
    while bytes.get(*i).is_some_and(|byte| byte.is_ascii_digit()) {
        *i += 1;
    }
    if *i == start {
        return None;
    }
    std::str::from_utf8(&bytes[start..*i]).ok()?.parse().ok()
}

pub(super) fn read_usize(bytes: &[u8], i: &mut usize) -> Option<usize> {
    read_u32(bytes, i).map(|number| number as usize)
}
