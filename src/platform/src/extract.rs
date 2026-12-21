//! Words inside an attachment, from the formats this workspace can open.
//!
//! A word document, a spreadsheet and an open document are zip files of XML,
//! read with the zip crate and quick-xml; a PDF's words sit in its content
//! streams, read with `lopdf` (pure Rust, text only). The work is bounded: a
//! file larger than `MOST_BYTES`, an entry larger than `MOST_ENTRY`, more
//! entries than `MOST_ENTRIES`, a PDF with more pages than `MOST_PDF_PAGES`
//! or more objects than the object cap, or a pass longer than `MOST_TIME`
//! keeps no words. Those limits are what a hostile file meets first.

use std::io::{Cursor, Read};
use std::time::{Duration, Instant};

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use zip::ZipArchive;

/// The most characters kept. A search wants the words, not the whole book.
const MOST_CHARS: usize = 8_000;

/// The most bytes this reader is handed at all.
pub const MOST_BYTES: usize = 32 * 1_048_576;

/// The most bytes read from one zip entry. Past this the entry is left.
const MOST_ENTRY: u64 = 1_048_576;

/// The most bytes read from one file's entries altogether.
const MOST_TOTAL: u64 = 8 * 1_048_576;

/// How many entries a file may be asked about.
const MOST_ENTRIES: usize = 64;

/// How long one file's words may take. A file past this keeps none.
pub const MOST_TIME: Duration = Duration::from_secs(2);

/// The most pages a PDF may have. More than this is a hostile file: its
/// words are not read. A search keeps `MOST_CHARS` characters either way.
pub const MOST_PDF_PAGES: usize = 500;

/// The most objects a PDF may carry. A small file of empty objects is how a
/// hostile PDF spends the time limit before a page is read.
const MOST_PDF_OBJECTS: usize = 8_000;

/// Words read from `bytes`, or none when the file is not one this workspace
/// can read, or when those bytes are not one this reader can open.
pub fn words(name: &str, content_type: &str, bytes: &[u8]) -> Option<String> {
    if bytes.len() > MOST_BYTES {
        return None;
    }
    let started = Instant::now();
    let text = match kind(name, content_type)? {
        Kind::Docx => zip_text(bytes, is_docx_part, docx_words, started)?,
        Kind::Xlsx => xlsx(bytes, started)?,
        Kind::Odt => zip_text(bytes, |path| path == "content.xml", odf_words, started)?,
        Kind::Ods => zip_text(bytes, |path| path == "content.xml", odf_words, started)?,
        Kind::Pdf => pdf(bytes, started)?,
    };
    if started.elapsed() > MOST_TIME {
        return None;
    }
    let squashed = squash(&text);
    if squashed.is_empty() {
        None
    } else {
        Some(cap(squashed))
    }
}

enum Kind {
    Docx,
    Xlsx,
    Odt,
    Ods,
    Pdf,
}

fn kind(name: &str, content_type: &str) -> Option<Kind> {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let content_type = content_type.to_ascii_lowercase();
    if name.ends_with(".docx") || content_type.contains("wordprocessingml.document") {
        Some(Kind::Docx)
    } else if name.ends_with(".xlsx") || content_type.contains("spreadsheetml.sheet") {
        Some(Kind::Xlsx)
    } else if name.ends_with(".odt") || content_type.contains("opendocument.text") {
        Some(Kind::Odt)
    } else if name.ends_with(".ods") || content_type.contains("opendocument.spreadsheet") {
        Some(Kind::Ods)
    } else if name.ends_with(".pdf") || content_type.contains("application/pdf") {
        Some(Kind::Pdf)
    } else {
        None
    }
}

fn is_docx_part(path: &str) -> bool {
    path == "word/document.xml"
        || path == "word/footnotes.xml"
        || path == "word/endnotes.xml"
        || (path.starts_with("word/header") && path.ends_with(".xml"))
        || (path.starts_with("word/footer") && path.ends_with(".xml"))
}

fn is_worksheet(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("xl/worksheets/") else {
        return false;
    };
    rest.starts_with("sheet") && rest.ends_with(".xml") && !rest.contains('/')
}

/// Read the entries `wanted` names, each through `read`, and join what they
/// say. The total bytes and the entries are bounded.
fn zip_text(
    bytes: &[u8],
    wanted: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<String>,
    started: Instant,
) -> Option<String> {
    if started.elapsed() > MOST_TIME {
        return None;
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .take(MOST_ENTRIES)
        .collect();
    let mut parts = Vec::new();
    let mut spent = 0u64;
    for name in names {
        if started.elapsed() > MOST_TIME {
            return None;
        }
        let path = name.trim_start_matches('/');
        if !wanted(path) {
            continue;
        }
        if let Some(xml) = entry_text(&mut zip, &name, &mut spent)
            && let Some(text) = read(&xml)
        {
            parts.push(text);
        }
    }
    joined(parts)
}

fn entry_text(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str, spent: &mut u64) -> Option<String> {
    let mut entry = zip.by_name(name).ok()?;
    if entry.size() > MOST_ENTRY || *spent + entry.size() > MOST_TOTAL {
        return None;
    }
    let mut buf = Vec::new();
    Read::take(&mut entry, MOST_ENTRY)
        .read_to_end(&mut buf)
        .ok()?;
    *spent += buf.len() as u64;
    String::from_utf8(buf).ok()
}

fn joined(parts: Vec<String>) -> Option<String> {
    let text = parts.join(" ");
    if text.is_empty() { None } else { Some(text) }
}

// ─────────────────────────── word documents ───────────────────────────

fn docx_words(xml: &str) -> Option<String> {
    Some(text_nodes(xml))
}

// ─────────────────────────── spreadsheets ───────────────────────────

/// A workbook's words: shared strings first, then each sheet's cells with
/// their shared strings resolved.
fn xlsx(bytes: &[u8], started: Instant) -> Option<String> {
    if started.elapsed() > MOST_TIME {
        return None;
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .take(MOST_ENTRIES)
        .collect();
    let mut spent = 0u64;
    let shared = names
        .iter()
        .find(|name| name.trim_start_matches('/') == "xl/sharedStrings.xml")
        .and_then(|name| entry_text(&mut zip, name, &mut spent))
        .map(|xml| shared_strings(&xml))
        .unwrap_or_default();
    let mut parts = Vec::new();
    for name in &names {
        let path = name.trim_start_matches('/');
        if !is_worksheet(path) {
            continue;
        }
        if started.elapsed() > MOST_TIME {
            return None;
        }
        if let Some(xml) = entry_text(&mut zip, name, &mut spent) {
            parts.extend(sheet_words(&xml, &shared));
        }
    }
    joined(parts)
}

fn shared_strings(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "si" => {
                    in_si = true;
                    current.clear();
                }
                "t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "t" => in_t = false,
                "si" => {
                    in_si = false;
                    out.push(current.trim().to_string());
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == "t" && in_si {
                    out.push(String::new());
                }
            }
            Ok(Event::Text(text)) => {
                if in_t && let Some(text) = text_of(&text) {
                    current.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if in_t && let Some(text) = general_ref(&reference) {
                    current.push_str(&text);
                }
            }
            Ok(Event::CData(text)) => {
                if in_t {
                    current.push_str(&text);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn sheet_words(xml: &str, shared: &[String]) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = Vec::new();
    let mut cell: Option<String> = None;
    let mut raw = String::new();
    let mut text = String::new();
    let mut in_v = false;
    let mut in_t = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "c" => {
                    cell = attr(&e, "t");
                    raw.clear();
                    text.clear();
                }
                "v" => in_v = true,
                "t" => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "v" => in_v = false,
                "t" => in_t = false,
                "c" => {
                    let piece = match cell.as_deref() {
                        Some("s") => raw
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| shared.get(index).cloned()),
                        Some("inlineStr") => Some(text.clone()),
                        Some("b") | Some("str") | Some("e") => Some(raw.clone()),
                        _ => {
                            if raw.trim().is_empty() {
                                None
                            } else {
                                Some(raw.clone())
                            }
                        }
                    };
                    if let Some(piece) = piece {
                        let piece = squash(&piece);
                        if !piece.is_empty() {
                            out.push(piece);
                        }
                    }
                    cell = None;
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if let Some(word) = text_of(&t) {
                    if in_t {
                        text_append(&mut text, &word);
                    } else if in_v {
                        raw.push_str(&word);
                    }
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if let Some(word) = general_ref(&reference) {
                    if in_t {
                        text_append(&mut text, &word);
                    } else if in_v {
                        raw.push_str(&word);
                    }
                }
            }
            Ok(Event::CData(t)) => {
                if in_t {
                    text_append(&mut text, &t);
                } else if in_v {
                    raw.push_str(&t);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn text_append(target: &mut String, text: &str) {
    if !target.is_empty() {
        target.push(' ');
    }
    target.push_str(text);
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .and_then(|a| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

// ─────────────────────── open document text ───────────────────────

fn odf_words(xml: &str) -> Option<String> {
    Some(text_nodes(xml))
}

// ─────────────────────────── pdf ───────────────────────────

fn pdf(bytes: &[u8], started: Instant) -> Option<String> {
    if started.elapsed() > MOST_TIME {
        return None;
    }
    let document = lopdf::Document::load_mem(bytes).ok()?;
    // The object map and the page tree are what a hostile file inflates.
    // Both are refused before a page's text is read.
    if document.objects.len() > MOST_PDF_OBJECTS {
        return None;
    }
    let pages: Vec<u32> = document.get_pages().into_keys().collect();
    if pages.is_empty() || pages.len() > MOST_PDF_PAGES {
        return None;
    }
    let mut out = String::new();
    for page in pages {
        if started.elapsed() > MOST_TIME {
            return None;
        }
        let piece = document.extract_text(&[page]).ok()?;
        out.push_str(&piece);
        out.push(' ');
        if out.chars().count() >= MOST_CHARS {
            break;
        }
    }
    Some(out)
}

// ─────────────────────────── xml text ───────────────────────────

/// Every text node in `xml`, in order.
fn text_nodes(xml: &str) -> String {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Text(text)) => {
                if let Some(text) = text_of(&text) {
                    out.push_str(&text);
                    out.push(' ');
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if let Some(text) = general_ref(&reference) {
                    out.push_str(&text);
                    out.push(' ');
                }
            }
            Ok(Event::CData(text)) => {
                out.push_str(&text);
                out.push(' ');
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn text_of(text: &quick_xml::events::BytesText<'_>) -> Option<String> {
    Some((**text).to_owned())
}

/// An entity reference as its character: `&amp;`, `&#65;`, `&#x41;`.
fn general_ref(reference: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    let name = &**reference;
    if let Some(hex) = name
        .strip_prefix("#x")
        .or_else(|| name.strip_prefix("#X"))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
    {
        return char::from_u32(hex).map(String::from);
    }
    if let Some(code) = name
        .strip_prefix('#')
        .and_then(|num| num.parse::<u32>().ok())
    {
        return char::from_u32(code).map(String::from);
    }
    quick_xml::escape::resolve_predefined_entity(name).map(String::from)
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cap(text: String) -> String {
    if text.chars().count() <= MOST_CHARS {
        text
    } else {
        text.chars().take(MOST_CHARS).collect()
    }
}
