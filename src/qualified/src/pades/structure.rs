use super::parser::{
    entry, first_ref, insert_ref, object_dict, object_value, parse_dict, parse_ref, parse_u32,
    replace_ref, set_entry, take_entry,
};
use super::writer::write_inline_dict;
use super::{Dict, Entry};

pub(super) struct StructureUpdate {
    pub(super) struct_parent: u32,
    pub(super) form_id: u32,
    pub(super) form: Dict,
    pub(super) rewritten: Vec<(u32, Dict)>,
}

/// The widget joins the existing structure tree. Elements keep their object
/// numbers, so a parent's `/P` still names the element it did.
pub(super) fn structure_update(
    pdf: &[u8],
    offsets: &[(u32, usize)],
    catalog: &[Entry],
    old_page: u32,
    new_page: u32,
    field_id: u32,
    form_id: u32,
) -> Result<StructureUpdate, &'static str> {
    let root_id = entry(catalog, b"StructTreeRoot")
        .and_then(parse_ref)
        .ok_or("the pdf has no structure tree")?;
    let mut root = object_dict(pdf, offsets, root_id)?;
    let struct_parent = entry(&root, b"ParentTreeNextKey")
        .and_then(parse_u32)
        .unwrap_or(0);
    let root_kids = entry(&root, b"K").ok_or("the structure tree has no children")?;
    let doc_id = first_ref(root_kids).ok_or("the structure tree has no document")?;
    let mut walk = Walk {
        pdf,
        offsets,
        old_page,
        new_page,
        form_id,
        seen: Vec::new(),
        rewritten: Vec::new(),
    };
    walk.rewrite(doc_id)?;
    let mut rewritten = walk.rewritten;
    note_struct_parent(&mut root, struct_parent, form_id)?;
    rewritten.push((root_id, root));
    let form = vec![
        (b"Type".to_vec(), b"/StructElem".to_vec()),
        (b"S".to_vec(), b"/Form".to_vec()),
        (b"P".to_vec(), format!("{doc_id} 0 R").into_bytes()),
        (
            b"K".to_vec(),
            format!("<< /Type /OBJR /Obj {field_id} 0 R /Pg {new_page} 0 R >>").into_bytes(),
        ),
    ];
    Ok(StructureUpdate {
        struct_parent,
        form_id,
        form,
        rewritten,
    })
}

struct Walk<'a> {
    pdf: &'a [u8],
    offsets: &'a [(u32, usize)],
    old_page: u32,
    new_page: u32,
    form_id: u32,
    seen: Vec<u32>,
    rewritten: Vec<(u32, Dict)>,
}

impl Walk<'_> {
    fn rewrite(&mut self, id: u32) -> Result<(), &'static str> {
        if self.seen.contains(&id) {
            return Ok(());
        }
        self.seen.push(id);
        if self.seen.len() > 64 {
            return Err("the structure tree is too deep");
        }
        let value = object_value(self.pdf, self.offsets, id)?;
        if !value.starts_with(b"<<") {
            for child in all_refs(&value) {
                self.rewrite(child)?;
            }
            return Ok(());
        }
        let mut dict = parse_dict(&value)?;
        let kind = entry(&dict, b"Type").unwrap_or(b"");
        if kind != b"/StructElem" && kind != b"/StructTreeRoot" {
            return Ok(());
        }
        repoint_page(&mut dict, self.old_page, self.new_page);
        let kids_raw = take_entry(&mut dict, b"K").unwrap_or_default();
        let children = all_refs(&kids_raw);
        // The walk starts at the document element, which is the first one seen.
        let kids = if self.seen.len() == 1 {
            append_kid(&kids_raw, self.form_id)
        } else {
            kids_raw
        };
        if !kids.is_empty() {
            set_entry(&mut dict, b"K", kids);
        }
        self.rewritten.push((id, dict));
        for child in children {
            self.rewrite(child)?;
        }
        Ok(())
    }
}

fn repoint_page(dict: &mut Dict, old: u32, new: u32) {
    for (_, value) in dict.iter_mut() {
        let mut current = value.clone();
        while let Some(updated) = replace_ref(&current, old, new) {
            current = updated;
        }
        *value = current;
    }
}

fn note_struct_parent(root: &mut Dict, key: u32, form_id: u32) -> Result<(), &'static str> {
    set_entry(
        root,
        b"ParentTreeNextKey",
        format!("{}", key + 1).into_bytes(),
    );
    match take_entry(root, b"ParentTree") {
        None => {
            set_entry(
                root,
                b"ParentTree",
                format!("<< /Nums [ {key} {form_id} 0 R ] >>").into_bytes(),
            );
            Ok(())
        }
        Some(value) if value.starts_with(b"<<") => {
            let mut tree = parse_dict(&value)?;
            let nums = take_entry(&mut tree, b"Nums").ok_or("the parent tree has no numbers")?;
            if !nums.starts_with(b"[") {
                return Err("the parent tree is not a list");
            }
            set_entry(&mut tree, b"Nums", append_nums(&nums, key, form_id)?);
            set_entry(root, b"ParentTree", write_inline_dict(&tree));
            Ok(())
        }
        Some(_) => Err("the parent tree is not a dictionary"),
    }
}

fn append_nums(nums: &[u8], key: u32, form_id: u32) -> Result<Vec<u8>, &'static str> {
    let end = nums
        .iter()
        .rposition(|byte| *byte == b']')
        .ok_or("the parent tree is broken")?;
    let mut out = nums[..end].to_vec();
    if out
        .last()
        .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'[')
    {
        out.push(b' ');
    }
    out.extend(format!("{key} {form_id} 0 R]").into_bytes());
    Ok(out)
}

fn append_kid(existing: &[u8], id: u32) -> Vec<u8> {
    if let Some(updated) = insert_ref(existing, id) {
        return updated;
    }
    if existing.is_empty() {
        return format!("[{id} 0 R]").into_bytes();
    }
    let mut out = b"[".to_vec();
    out.extend_from_slice(existing);
    out.extend(format!(" {id} 0 R]").into_bytes());
    out
}

fn all_refs(bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() && (index == 0 || !bytes[index - 1].is_ascii_digit()) {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let Ok(number) = std::str::from_utf8(&bytes[start..index])
                .unwrap_or("")
                .parse::<u32>()
            else {
                continue;
            };
            let mut cursor = index;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'0') {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if bytes.get(cursor) == Some(&b'R') {
                    out.push(number);
                    index = cursor + 1;
                }
            }
            continue;
        }
        index += 1;
    }
    out
}
