use super::Entry;
use super::parser::{
    entry, first_ref, object_dict, object_value, parse_dict, parse_ref, parse_u32, parse_value,
    read_u32, read_usize, skip_spaces, skip_ws,
};

pub(super) struct Trailer {
    pub(super) size: u32,
    pub(super) root: u32,
    pub(super) info: Option<Vec<u8>>,
    pub(super) file_id: Option<Vec<u8>>,
}

pub(super) fn last_startxref(pdf: &[u8]) -> Result<usize, &'static str> {
    let tag = b"startxref";
    let at = pdf
        .windows(tag.len())
        .rposition(|window| window == tag)
        .ok_or("the pdf has no cross-reference")?;
    let mut i = at + tag.len();
    skip_ws(pdf, &mut i);
    read_usize(pdf, &mut i).ok_or("the pdf has no cross-reference")
}

pub(super) fn read_xref_table(pdf: &[u8], at: usize) -> Result<Vec<(u32, usize)>, &'static str> {
    let bytes = pdf.get(at..).ok_or("the cross-reference is not a table")?;
    if !bytes.starts_with(b"xref") {
        return Err("the cross-reference is not a table");
    }
    let mut i = at + 4;
    if pdf.get(i) == Some(&b'\r') {
        i += 1;
    }
    if pdf.get(i) == Some(&b'\n') {
        i += 1;
    }
    let mut offsets = Vec::new();
    loop {
        if pdf
            .get(i..)
            .is_some_and(|rest| rest.starts_with(b"trailer"))
        {
            break;
        }
        let start = read_u32(pdf, &mut i).ok_or("the cross-reference is short")?;
        skip_spaces(pdf, &mut i);
        let count = read_u32(pdf, &mut i).ok_or("the cross-reference is short")?;
        if pdf.get(i) == Some(&b'\r') {
            i += 1;
        }
        if pdf.get(i) == Some(&b'\n') {
            i += 1;
        }
        for n in 0..count {
            let entry = pdf.get(i..i + 20).ok_or("the cross-reference is short")?;
            i += 20;
            if entry[17] == b'n' {
                let offset = std::str::from_utf8(&entry[..10])
                    .ok()
                    .and_then(|text| text.parse().ok())
                    .ok_or("the cross-reference entry is not a number")?;
                offsets.push((start + n, offset));
            }
        }
    }
    Ok(offsets)
}

pub(super) fn trailer_keyword(pdf: &[u8], xref_at: usize) -> Result<usize, &'static str> {
    let mut i = xref_at + 4;
    if pdf.get(i) == Some(&b'\r') {
        i += 1;
    }
    if pdf.get(i) == Some(&b'\n') {
        i += 1;
    }
    loop {
        if pdf
            .get(i..)
            .is_some_and(|rest| rest.starts_with(b"trailer"))
        {
            return Ok(i);
        }
        let _start = read_u32(pdf, &mut i).ok_or("the pdf has no trailer")?;
        skip_spaces(pdf, &mut i);
        let count = read_u32(pdf, &mut i).ok_or("the pdf has no trailer")?;
        if pdf.get(i) == Some(&b'\r') {
            i += 1;
        }
        if pdf.get(i) == Some(&b'\n') {
            i += 1;
        }
        i = i
            .checked_add(count as usize * 20)
            .ok_or("the pdf has no trailer")?;
    }
}

pub(super) fn read_trailer(pdf: &[u8], at: usize) -> Result<Trailer, &'static str> {
    let mut i = at + b"trailer".len();
    skip_ws(pdf, &mut i);
    let start = i;
    parse_value(pdf, &mut i)?;
    let entries = parse_dict(&pdf[start..i])?;
    let size = entry(&entries, b"Size")
        .and_then(parse_u32)
        .ok_or("the pdf trailer has no size")?;
    let root = entry(&entries, b"Root")
        .and_then(parse_ref)
        .ok_or("the pdf has no catalog")?;
    Ok(Trailer {
        size,
        root,
        info: entry(&entries, b"Info").map(|raw| raw.to_vec()),
        file_id: entry(&entries, b"ID").map(|raw| raw.to_vec()),
    })
}

pub(super) fn page_path(
    pdf: &[u8],
    offsets: &[(u32, usize)],
    catalog: &[Entry],
) -> Result<Vec<u32>, &'static str> {
    let mut id = entry(catalog, b"Pages")
        .and_then(parse_ref)
        .ok_or("the pdf has no page")?;
    let mut path = Vec::new();
    for _ in 0..16 {
        path.push(id);
        let dict = object_dict(pdf, offsets, id)?;
        let kind = entry(&dict, b"Type").ok_or("the page tree has no type")?;
        if kind == b"/Page" {
            return Ok(path);
        }
        if kind == b"/Pages" {
            let kids = entry(&dict, b"Kids").ok_or("the page tree has no kids")?;
            let kids = if kids.first() == Some(&b'[') {
                kids.to_vec()
            } else {
                let kid_id = parse_ref(kids).ok_or("the page tree has no kids")?;
                object_value(pdf, offsets, kid_id)?
            };
            id = first_ref(&kids).ok_or("the page tree is empty")?;
            continue;
        }
        return Err("the page tree is not a page");
    }
    Err("the page tree is too deep")
}

pub(super) fn read_byte_range(pdf: &[u8]) -> Result<(usize, usize, usize), &'static str> {
    let tag = b"/ByteRange [";
    let at = pdf
        .windows(tag.len())
        .rposition(|window| window == tag)
        .ok_or("the file has no byte range")?;
    let rest = pdf
        .get(at + tag.len()..at + tag.len() + 48)
        .ok_or("the byte range is short")?;
    let rest = std::str::from_utf8(rest).map_err(|_| "the byte range is not text")?;
    let mut nums = rest
        .split(|c: char| c == ']' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .take(4);
    let _zero: usize = nums
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or("the byte range is short")?;
    let range1_len = nums
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or("the byte range is short")?;
    let range2_start = nums
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or("the byte range is short")?;
    let range2_len = nums
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or("the byte range is short")?;
    Ok((range1_len, range2_start, range2_len))
}
