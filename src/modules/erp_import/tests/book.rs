//! Sample workbooks. The committed `.xls` and `.xlsx` are what this writes,
//! so a second run that drifts from the writer fails instead of rewriting them.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FREESECT: u32 = 0xFFFF_FFFF;
const FATSECT: u32 = 0xFFFF_FFFD;

pub fn xls(rows: &[Vec<String>]) -> Vec<u8> {
    ole(&biff_text(rows))
}

pub fn xls_two_sheets() -> Vec<u8> {
    let mut buf = Vec::new();
    record(&mut buf, 0x0809, &bof(0x0005));
    record(&mut buf, 0x0085, &boundsheet(0));
    record(&mut buf, 0x0085, &boundsheet(0));
    record(&mut buf, 0x000A, &[]);
    ole(&buf)
}

/// One header `Value` and one number cell, with the built-in or custom format.
pub fn xls_number(bits: u64, ifmt: u16) -> Vec<u8> {
    let mut strings = Vec::new();
    let header = sst_index(&mut strings, "Value");
    let mut buf = Vec::new();
    record(&mut buf, 0x0809, &bof(0x0005));
    let mut xf = vec![0u8; 20];
    xf[2..4].copy_from_slice(&ifmt.to_le_bytes());
    record(&mut buf, 0x00E0, &xf);
    record(&mut buf, 0x00FC, &sst(&strings, 1));
    let bounds_at = buf.len();
    record(&mut buf, 0x0085, &boundsheet(0));
    record(&mut buf, 0x000A, &[]);
    let sheet_at = buf.len() as u32;
    buf[bounds_at + 4..bounds_at + 8].copy_from_slice(&sheet_at.to_le_bytes());
    record(&mut buf, 0x0809, &bof(0x0010));
    record(&mut buf, 0x00FD, &label_sst(0, 0, header));
    let mut number = Vec::new();
    number.extend(1u16.to_le_bytes());
    number.extend(0u16.to_le_bytes());
    number.extend(0u16.to_le_bytes());
    number.extend(bits.to_le_bytes());
    record(&mut buf, 0x0203, &number);
    record(&mut buf, 0x000A, &[]);
    ole(&buf)
}

pub fn xlsx(rows: &[Vec<String>]) -> Vec<u8> {
    xlsx_parts(rows, 1, CompressionMethod::Stored)
}

pub fn xlsx_deflated(rows: &[Vec<String>]) -> Vec<u8> {
    xlsx_parts(rows, 1, CompressionMethod::Deflated)
}

pub fn xlsx_two_sheets() -> Vec<u8> {
    xlsx_parts(&[vec!["Only".to_string()]], 2, CompressionMethod::Stored)
}

fn xlsx_parts(rows: &[Vec<String>], sheets: usize, method: CompressionMethod) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut index = std::collections::BTreeMap::new();
    let mut cells = Vec::new();
    for row in rows {
        let mut cols = Vec::new();
        for cell in row {
            let id = *index.entry(cell.clone()).or_insert_with(|| {
                let id = strings.len();
                strings.push(cell.clone());
                id
            });
            cols.push(id);
        }
        cells.push(cols);
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(DateTime::default());
    let mut names = vec![
        ("[Content_Types].xml".to_string(), content_types(sheets)),
        ("_rels/.rels".to_string(), rels_root()),
        ("xl/workbook.xml".to_string(), workbook_xml(sheets)),
        (
            "xl/_rels/workbook.xml.rels".to_string(),
            workbook_rels(sheets),
        ),
        ("xl/sharedStrings.xml".to_string(), shared_xml(&strings)),
        ("xl/styles.xml".to_string(), styles_xml()),
    ];
    for sheet in 1..=sheets {
        let body = if sheet == 1 {
            sheet_xml(&cells)
        } else {
            sheet_xml(&[])
        };
        names.push((format!("xl/worksheets/sheet{sheet}.xml"), body));
    }
    for (name, body) in names {
        zip.start_file(name, options).expect("a zip entry");
        zip.write_all(body.as_bytes()).expect("zip bytes");
    }
    zip.finish().expect("a finished zip").into_inner()
}

fn content_types(sheets: usize) -> String {
    let mut overrides = String::new();
    for sheet in 1..=sheets {
        overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{sheet}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         {overrides}\
         <Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>\
         </Types>"
    )
}

fn rels_root() -> String {
    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
     <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
     </Relationships>"
        .to_string()
}

fn workbook_xml(sheets: usize) -> String {
    let mut body = String::from(
        "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    for sheet in 1..=sheets {
        body.push_str(&format!(
            "<sheet name=\"Sheet{sheet}\" sheetId=\"{sheet}\" r:id=\"rId{sheet}\"/>"
        ));
    }
    body.push_str("</sheets></workbook>");
    body
}

fn workbook_rels(sheets: usize) -> String {
    let mut body = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for sheet in 1..=sheets {
        body.push_str(&format!(
            "<Relationship Id=\"rId{sheet}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{sheet}.xml\"/>"
        ));
    }
    let next = sheets + 1;
    let strings = next + 1;
    body.push_str(&format!(
        "<Relationship Id=\"rId{next}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/>\
         <Relationship Id=\"rId{strings}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
         </Relationships>"
    ));
    body
}

fn shared_xml(strings: &[String]) -> String {
    let mut body = format!(
        "<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{}\" uniqueCount=\"{}\">",
        strings.len(),
        strings.len()
    );
    for text in strings {
        body.push_str("<si><t>");
        body.push_str(&xml_escape(text));
        body.push_str("</t></si>");
    }
    body.push_str("</sst>");
    body
}

fn styles_xml() -> String {
    "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
     <fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
     <fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills>\
     <borders count=\"1\"><border/></borders>\
     <cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellXfs>\
     </styleSheet>"
        .to_string()
}

fn sheet_xml(cells: &[Vec<usize>]) -> String {
    let mut body = String::from(
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (row_index, row) in cells.iter().enumerate() {
        let row_number = row_index + 1;
        body.push_str(&format!("<row r=\"{row_number}\">"));
        for (col, id) in row.iter().enumerate() {
            let reference = cell_ref(col, row_number);
            body.push_str(&format!("<c r=\"{reference}\" t=\"s\"><v>{id}</v></c>"));
        }
        body.push_str("</row>");
    }
    body.push_str("</sheetData></worksheet>");
    body
}

fn cell_ref(col: usize, row: usize) -> String {
    let mut n = col + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    letters.reverse();
    let letters = String::from_utf8(letters).expect("column letters");
    format!("{letters}{row}")
}

fn xml_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn biff_text(rows: &[Vec<String>]) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut total = 0u32;
    let mut placed = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        for (col, cell) in row.iter().enumerate() {
            total += 1;
            let id = sst_index(&mut strings, cell);
            placed.push(label_sst(row_index as u16, col as u16, id));
        }
    }
    let mut buf = Vec::new();
    record(&mut buf, 0x0809, &bof(0x0005));
    record(&mut buf, 0x00FC, &sst(&strings, total));
    let bounds_at = buf.len();
    record(&mut buf, 0x0085, &boundsheet(0));
    record(&mut buf, 0x000A, &[]);
    let sheet_at = buf.len() as u32;
    buf[bounds_at + 4..bounds_at + 8].copy_from_slice(&sheet_at.to_le_bytes());
    record(&mut buf, 0x0809, &bof(0x0010));
    for cell in placed {
        record(&mut buf, 0x00FD, &cell);
    }
    record(&mut buf, 0x000A, &[]);
    buf
}

fn sst_index(strings: &mut Vec<String>, cell: &str) -> u32 {
    if let Some(found) = strings.iter().position(|have| have == cell) {
        return found as u32;
    }
    strings.push(cell.to_string());
    (strings.len() - 1) as u32
}

fn sst(strings: &[String], total: u32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(total.to_le_bytes());
    data.extend((strings.len() as u32).to_le_bytes());
    for text in strings {
        assert!(
            text.is_ascii(),
            "the sample writer stores ASCII shared strings"
        );
        data.extend((text.len() as u16).to_le_bytes());
        data.push(0);
        data.extend(text.as_bytes());
    }
    data
}

fn label_sst(row: u16, col: u16, index: u32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(row.to_le_bytes());
    data.extend(col.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(index.to_le_bytes());
    data
}

fn bof(kind: u16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(0x0600u16.to_le_bytes());
    data.extend(kind.to_le_bytes());
    data.extend(0x0DBBu16.to_le_bytes());
    data.extend(0x07CCu16.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data
}

fn boundsheet(offset: u32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(offset.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    let name = b"Sheet1";
    data.push(name.len() as u8);
    data.push(0);
    data.extend(name);
    data
}

fn record(buf: &mut Vec<u8>, kind: u16, data: &[u8]) {
    assert!(data.len() <= 8224, "a BIFF record stays in one piece");
    buf.extend(kind.to_le_bytes());
    buf.extend((data.len() as u16).to_le_bytes());
    buf.extend(data);
}

/// A version-3 compound file whose workbook sits in the mini stream.
fn ole(stream: &[u8]) -> Vec<u8> {
    assert!(
        stream.len() < 4096,
        "the sample writer keeps the workbook under the mini-stream cutoff"
    );
    let mini_count = stream.len().div_ceil(64).max(1);
    let mut mini = vec![0u8; mini_count * 64];
    mini[..stream.len()].copy_from_slice(stream);
    let container_count = mini.len().div_ceil(512);
    let mut container = vec![0u8; container_count * 512];
    container[..mini.len()].copy_from_slice(&mini);

    let mut header = vec![0u8; 512];
    header[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    put16(&mut header, 0x18, 0x003E);
    put16(&mut header, 0x1A, 3);
    put16(&mut header, 0x1C, 0xFFFE);
    put16(&mut header, 0x1E, 9);
    put16(&mut header, 0x20, 6);
    put32(&mut header, 0x2C, 1);
    put32(&mut header, 0x30, 1);
    put32(&mut header, 0x38, 4096);
    put32(&mut header, 0x3C, 2);
    put32(&mut header, 0x40, 1);
    put32(&mut header, 0x44, ENDOFCHAIN);
    put32(&mut header, 0x48, 0);
    put32(&mut header, 0x4C, 0);
    for index in 1..109 {
        put32(&mut header, 0x4C + index * 4, FREESECT);
    }

    let mut fat = vec![FREESECT; 128];
    fat[0] = FATSECT;
    fat[1] = ENDOFCHAIN;
    fat[2] = ENDOFCHAIN;
    for sector in 0..container_count {
        let id = 3 + sector;
        fat[id] = if sector + 1 == container_count {
            ENDOFCHAIN
        } else {
            (id + 1) as u32
        };
    }
    let mut fat_bytes = Vec::with_capacity(512);
    for word in fat {
        fat_bytes.extend(word.to_le_bytes());
    }

    let mut directory = vec![0u8; 512];
    put_entry(&mut directory[0..128], "Root Entry", 5, 1, 3, mini.len());
    put_entry(
        &mut directory[128..256],
        "Workbook",
        2,
        FREESECT,
        0,
        stream.len(),
    );

    let mut mini_fat = vec![FREESECT; 128];
    for (sector, slot) in mini_fat.iter_mut().enumerate().take(mini_count) {
        *slot = if sector + 1 == mini_count {
            ENDOFCHAIN
        } else {
            (sector + 1) as u32
        };
    }
    let mut mini_fat_bytes = Vec::with_capacity(512);
    for word in mini_fat {
        mini_fat_bytes.extend(word.to_le_bytes());
    }

    let mut file = header;
    file.extend(fat_bytes);
    file.extend(directory);
    file.extend(mini_fat_bytes);
    file.extend(container);
    file
}

fn put_entry(entry: &mut [u8], name: &str, kind: u8, child: u32, start: u32, size: usize) {
    let mut encoded = Vec::new();
    for unit in name.encode_utf16() {
        encoded.extend(unit.to_le_bytes());
    }
    encoded.extend(0u16.to_le_bytes());
    entry[..encoded.len()].copy_from_slice(&encoded);
    put16(entry, 0x40, encoded.len() as u16);
    entry[0x42] = kind;
    entry[0x43] = 1;
    put32(entry, 0x44, FREESECT);
    put32(entry, 0x48, FREESECT);
    put32(entry, 0x4C, child);
    put32(entry, 0x74, start);
    put32(entry, 0x78, size as u32);
}

fn put16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
