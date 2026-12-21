//! One `.xls` sheet: a BIFF8 workbook inside an OLE compound file.
//!
//! The partner export is text, so the cells that matter are shared strings.
//! A number is still read, from the record's bits, as a decimal. A second
//! sheet refuses the file.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use xlarge_platform::error::Result;
use xlarge_platform::import::MOST_ROWS;

use crate::sheet::{self, Table, day_from_serial, decimal_from_ieee, file, is_day_format};

const OLE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const FREESECT: u32 = 0xFFFF_FFFF;
const FATSECT: u32 = 0xFFFF_FFFD;

const BOF: u16 = 0x0809;
const EOF: u16 = 0x000A;
const BOUNDSHEET: u16 = 0x0085;
const SST: u16 = 0x00FC;
const LABELSST: u16 = 0x00FD;
const LABEL: u16 = 0x0204;
const NUMBER: u16 = 0x0203;
const RK: u16 = 0x027E;
const MULRK: u16 = 0x00BD;
const FORMULA: u16 = 0x0006;
const XF: u16 = 0x00E0;
const FORMAT: u16 = 0x041E;
const CONTINUE: u16 = 0x003C;

pub fn read(bytes: &[u8]) -> Result<Table> {
    let stream = workbook_stream(bytes)?;
    let records = records_of(&stream)?;
    let mut bounds = Vec::new();
    for (at, kind, data) in &records {
        if *kind == BOUNDSHEET {
            if data.len() < 4 {
                return Err(file("erp_import.not_a_workbook"));
            }
            let pos = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
            bounds.push((*at, pos));
        }
    }
    if bounds.is_empty() {
        return Err(file("erp_import.not_a_workbook"));
    }
    if bounds.len() != 1 {
        return Err(file("erp_import.second_sheet"));
    }
    let sheet_at = bounds[0].1;
    let mut strings = Vec::new();
    let mut formats = BTreeMap::new();
    let mut xfs = Vec::new();
    for (at, kind, data) in &records {
        if *at >= sheet_at {
            break;
        }
        match *kind {
            SST => strings = shared_strings(data)?,
            FORMAT => {
                if let Some((id, text)) = format_of(data) {
                    formats.insert(id, text);
                }
            }
            XF if data.len() >= 4 => {
                xfs.push(u16::from_le_bytes([data[2], data[3]]));
            }
            _ => {}
        }
    }
    let mut grid: BTreeMap<u16, BTreeMap<u16, String>> = BTreeMap::new();
    for (at, kind, data) in &records {
        if *at < sheet_at || *kind == BOF || *kind == EOF {
            continue;
        }
        if grid.len() > MOST_ROWS {
            return Err(file("erp_import.too_many_rows").with("most", MOST_ROWS));
        }
        match *kind {
            LABELSST => put(&mut grid, label_sst(data, &strings)?)?,
            LABEL => put(&mut grid, label_of(data)?)?,
            NUMBER => put(&mut grid, number_of(data, &xfs, &formats)?)?,
            RK => put(&mut grid, rk_of(data, &xfs, &formats)?)?,
            MULRK => {
                for cell in mul_rk(data, &xfs, &formats)? {
                    put(&mut grid, cell)?;
                }
            }
            FORMULA => {
                if let Some(cell) = formula_of(data, &xfs, &formats)? {
                    put(&mut grid, cell)?;
                }
            }
            _ => {}
        }
    }
    let mut rows: Vec<Vec<String>> = grid
        .into_values()
        .map(|cols| {
            let width = cols
                .keys()
                .next_back()
                .map(|col| usize::from(*col) + 1)
                .unwrap_or(0);
            let mut cells = vec![String::new(); width];
            for (col, text) in cols {
                if let Some(slot) = cells.get_mut(usize::from(col)) {
                    *slot = text;
                }
            }
            cells
        })
        .filter(|cells| cells.iter().any(|cell| !cell.trim().is_empty()))
        .collect();
    if rows.is_empty() {
        return Err(file("erp_import.empty"));
    }
    if rows.len() - 1 > MOST_ROWS {
        return Err(file("erp_import.too_many_rows").with("most", MOST_ROWS));
    }
    let headers = rows.remove(0);
    let width = headers.len();
    for row in &mut rows {
        if row.len() < width {
            row.resize(width, String::new());
        }
    }
    sheet::finish(headers, rows, b',')
}

fn put(grid: &mut BTreeMap<u16, BTreeMap<u16, String>>, cell: (u16, u16, String)) -> Result<()> {
    grid.entry(cell.0).or_default().insert(cell.1, cell.2);
    Ok(())
}

fn workbook_stream(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 512 || bytes[..8] != OLE {
        return Err(file("erp_import.not_a_workbook"));
    }
    let sector_shift = u16_at(bytes, 0x1E)?;
    let mini_shift = u16_at(bytes, 0x20)?;
    if !(9..=12).contains(&sector_shift) || mini_shift > 12 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let sector_size = 1usize << sector_shift;
    let mini_size = 1usize << mini_shift;
    let major = u16_at(bytes, 0x1A)?;
    let cutoff = u32_at(bytes, 0x38)? as usize;
    let fat = fat_of(bytes, sector_size)?;
    let directory = chain(bytes, &fat, u32_at(bytes, 0x30)?, sector_size, None)?;
    let mut root: Option<(u32, usize)> = None;
    let mut workbook: Option<(u32, usize)> = None;
    for entry in directory.chunks(128) {
        if entry.len() < 128 || entry[0x42] == 0 {
            continue;
        }
        let name = entry_name(entry)?;
        let start = u32_at(entry, 0x74)?;
        let size = if major >= 4 {
            u64_at(entry, 0x78)? as usize
        } else {
            u32_at(entry, 0x78)? as usize
        };
        if entry[0x42] == 5 {
            root = Some((start, size));
        }
        if name == "Workbook" || name == "Book" {
            workbook = Some((start, size));
        }
    }
    let Some((start, size)) = workbook else {
        return Err(file("erp_import.not_a_workbook"));
    };
    if size >= cutoff {
        return chain(bytes, &fat, start, sector_size, Some(size));
    }
    let Some((root_start, root_size)) = root else {
        return Err(file("erp_import.not_a_workbook"));
    };
    let mini_fat = chain(bytes, &fat, u32_at(bytes, 0x3C)?, sector_size, None)?;
    let mini_fat = words(&mini_fat);
    let mini = chain(bytes, &fat, root_start, sector_size, Some(root_size))?;
    mini_chain(&mini, &mini_fat, start, size, mini_size)
}

fn fat_of(bytes: &[u8], sector_size: usize) -> Result<Vec<u32>> {
    let want = u32_at(bytes, 0x2C)? as usize;
    let mut sectors = Vec::new();
    for index in 0..109 {
        if sectors.len() == want {
            break;
        }
        let id = u32_at(bytes, 0x4C + index * 4)?;
        if id == FREESECT || id >= FATSECT {
            break;
        }
        sectors.push(id);
    }
    let mut difat = u32_at(bytes, 0x44)?;
    let mut guard = 0usize;
    while sectors.len() < want && difat < FATSECT {
        guard += 1;
        if guard > want + 1 {
            return Err(file("erp_import.not_a_workbook"));
        }
        let sector = sector_bytes(bytes, difat, sector_size)?;
        let entries = sector.len() / 4;
        if entries == 0 {
            break;
        }
        for index in 0..entries - 1 {
            if sectors.len() == want {
                break;
            }
            let id = u32::from_le_bytes([
                sector[index * 4],
                sector[index * 4 + 1],
                sector[index * 4 + 2],
                sector[index * 4 + 3],
            ]);
            if id < FATSECT {
                sectors.push(id);
            }
        }
        let last = entries - 1;
        difat = u32::from_le_bytes([
            sector[last * 4],
            sector[last * 4 + 1],
            sector[last * 4 + 2],
            sector[last * 4 + 3],
        ]);
    }
    if sectors.len() != want {
        return Err(file("erp_import.not_a_workbook"));
    }
    let mut fat = Vec::new();
    for id in sectors {
        fat.extend(words(&sector_bytes(bytes, id, sector_size)?));
    }
    Ok(fat)
}

fn chain(
    bytes: &[u8],
    fat: &[u32],
    mut sector: u32,
    sector_size: usize,
    take: Option<usize>,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    while sector < FATSECT {
        if seen > fat.len() {
            return Err(file("erp_import.not_a_workbook"));
        }
        out.extend(sector_bytes(bytes, sector, sector_size)?);
        sector = *fat
            .get(sector as usize)
            .ok_or_else(|| file("erp_import.not_a_workbook"))?;
        seen += 1;
        if take.is_some_and(|size| out.len() >= size) {
            break;
        }
    }
    if let Some(size) = take {
        if out.len() < size {
            return Err(file("erp_import.not_a_workbook"));
        }
        out.truncate(size);
    }
    Ok(out)
}

fn mini_chain(
    mini: &[u8],
    fat: &[u32],
    mut sector: u32,
    size: usize,
    mini_size: usize,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    while sector < FATSECT && out.len() < size {
        if seen > fat.len() {
            return Err(file("erp_import.not_a_workbook"));
        }
        let offset = sector as usize * mini_size;
        let end = offset + mini_size;
        let slice = mini
            .get(offset..end)
            .ok_or_else(|| file("erp_import.not_a_workbook"))?;
        out.extend_from_slice(slice);
        sector = *fat
            .get(sector as usize)
            .ok_or_else(|| file("erp_import.not_a_workbook"))?;
        seen += 1;
    }
    if out.len() < size {
        return Err(file("erp_import.not_a_workbook"));
    }
    out.truncate(size);
    Ok(out)
}

fn sector_bytes(bytes: &[u8], sector: u32, sector_size: usize) -> Result<Vec<u8>> {
    let offset = (sector as usize + 1) * sector_size;
    let end = offset + sector_size;
    bytes
        .get(offset..end)
        .map(|slice| slice.to_vec())
        .ok_or_else(|| file("erp_import.not_a_workbook"))
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect()
}

fn entry_name(entry: &[u8]) -> Result<String> {
    let n = u16_at(entry, 0x40)? as usize;
    if !(2..=64).contains(&n) || !n.is_multiple_of(2) {
        return Ok(String::new());
    }
    let mut units = Vec::new();
    for index in (0..n - 2).step_by(2) {
        units.push(u16::from_le_bytes([entry[index], entry[index + 1]]));
    }
    String::from_utf16(&units).map_err(|_| file("erp_import.not_a_workbook"))
}

struct Record {
    at: usize,
    kind: u16,
    data: Vec<u8>,
}

fn records_of(stream: &[u8]) -> Result<Vec<(usize, u16, Vec<u8>)>> {
    let mut at = 0usize;
    let mut out: Vec<Record> = Vec::new();
    while at + 4 <= stream.len() {
        let kind = u16::from_le_bytes([stream[at], stream[at + 1]]);
        let len = u16::from_le_bytes([stream[at + 2], stream[at + 3]]) as usize;
        let start = at;
        at += 4;
        let data = stream
            .get(at..at + len)
            .ok_or_else(|| file("erp_import.not_a_workbook"))?
            .to_vec();
        at += len;
        if kind == CONTINUE {
            if let Some(prev) = out.last_mut() {
                prev.data.extend_from_slice(&data);
            }
            continue;
        }
        out.push(Record {
            at: start,
            kind,
            data,
        });
    }
    Ok(out
        .into_iter()
        .map(|record| (record.at, record.kind, record.data))
        .collect())
}

fn shared_strings(data: &[u8]) -> Result<Vec<String>> {
    if data.len() < 8 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let unique = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let mut at = 8usize;
    // The count is four bytes from the file. Reserving room for it before a
    // string has been read would let a file ask for gigabytes it does not
    // hold; each string that is really there grows the list instead.
    let mut out = Vec::with_capacity(unique.min(data.len().saturating_sub(8) / 3));
    for _ in 0..unique {
        out.push(xl_string(data, &mut at, true)?);
    }
    Ok(out)
}

fn format_of(data: &[u8]) -> Option<(u16, String)> {
    if data.len() < 5 {
        return None;
    }
    let id = u16::from_le_bytes([data[0], data[1]]);
    let mut at = 2usize;
    let text = xl_string(data, &mut at, true).ok()?;
    Some((id, text))
}

fn label_sst(data: &[u8], strings: &[String]) -> Result<(u16, u16, String)> {
    if data.len() < 10 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let col = u16::from_le_bytes([data[2], data[3]]);
    let index = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;
    let text = strings
        .get(index)
        .cloned()
        .ok_or_else(|| file("erp_import.not_a_workbook"))?;
    Ok((row, col, text))
}

fn label_of(data: &[u8]) -> Result<(u16, u16, String)> {
    if data.len() < 8 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let col = u16::from_le_bytes([data[2], data[3]]);
    let mut at = 6usize;
    let text = xl_string(data, &mut at, true)?;
    Ok((row, col, text))
}

fn number_of(
    data: &[u8],
    xfs: &[u16],
    formats: &BTreeMap<u16, String>,
) -> Result<(u16, u16, String)> {
    if data.len() < 14 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let col = u16::from_le_bytes([data[2], data[3]]);
    let ixfe = u16::from_le_bytes([data[4], data[5]]);
    let bits = u64::from_le_bytes([
        data[6], data[7], data[8], data[9], data[10], data[11], data[12], data[13],
    ]);
    let text = number_text(decimal_from_ieee(bits)?, ixfe, xfs, formats)?;
    Ok((row, col, text))
}

fn rk_of(data: &[u8], xfs: &[u16], formats: &BTreeMap<u16, String>) -> Result<(u16, u16, String)> {
    if data.len() < 10 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let col = u16::from_le_bytes([data[2], data[3]]);
    let ixfe = u16::from_le_bytes([data[4], data[5]]);
    let rk = u32::from_le_bytes([data[6], data[7], data[8], data[9]]);
    let text = number_text(rk_value(rk)?, ixfe, xfs, formats)?;
    Ok((row, col, text))
}

fn mul_rk(
    data: &[u8],
    xfs: &[u16],
    formats: &BTreeMap<u16, String>,
) -> Result<Vec<(u16, u16, String)>> {
    if data.len() < 6 {
        return Err(file("erp_import.not_a_workbook"));
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let first = u16::from_le_bytes([data[2], data[3]]);
    let last = u16::from_le_bytes([data[data.len() - 2], data[data.len() - 1]]);
    let mut at = 4usize;
    let mut out = Vec::new();
    let mut col = first;
    while col <= last && at + 6 <= data.len() - 2 {
        let ixfe = u16::from_le_bytes([data[at], data[at + 1]]);
        let rk = u32::from_le_bytes([data[at + 2], data[at + 3], data[at + 4], data[at + 5]]);
        at += 6;
        out.push((row, col, number_text(rk_value(rk)?, ixfe, xfs, formats)?));
        if col == u16::MAX {
            break;
        }
        col += 1;
    }
    Ok(out)
}

fn formula_of(
    data: &[u8],
    xfs: &[u16],
    formats: &BTreeMap<u16, String>,
) -> Result<Option<(u16, u16, String)>> {
    if data.len() < 14 {
        return Ok(None);
    }
    // A cached string, bool or error is marked with 0xFFFF in the high bytes.
    if data[12] == 0xFF && data[13] == 0xFF {
        return Ok(None);
    }
    let row = u16::from_le_bytes([data[0], data[1]]);
    let col = u16::from_le_bytes([data[2], data[3]]);
    let ixfe = u16::from_le_bytes([data[4], data[5]]);
    let bits = u64::from_le_bytes([
        data[6], data[7], data[8], data[9], data[10], data[11], data[12], data[13],
    ]);
    let text = number_text(decimal_from_ieee(bits)?, ixfe, xfs, formats)?;
    Ok(Some((row, col, text)))
}

fn number_text(
    value: Decimal,
    ixfe: u16,
    xfs: &[u16],
    formats: &BTreeMap<u16, String>,
) -> Result<String> {
    let ifmt = xfs.get(usize::from(ixfe)).copied().unwrap_or(0);
    let custom = formats.get(&ifmt).map(String::as_str);
    if is_day_format(ifmt, custom) {
        return day_from_serial(value);
    }
    Ok(value.normalize().to_string())
}

fn rk_value(rk: u32) -> Result<Decimal> {
    let mut value = if rk & 2 == 0 {
        decimal_from_ieee((u64::from(rk) & !3) << 32)?
    } else {
        let shifted = rk >> 2;
        let signed = if shifted & 0x2000_0000 != 0 {
            (shifted | 0xC000_0000) as i32
        } else {
            shifted as i32
        };
        Decimal::from(signed)
    };
    if rk & 1 != 0 {
        value =
            Decimal::try_from_i128_with_scale(value.mantissa(), value.scale().saturating_add(2))
                .map_err(|_| file("erp_import.not_a_number"))?;
    }
    Ok(value)
}

/// An XLUnicodeRichExtendedString when `rich` is set, else an XLUnicodeString.
fn xl_string(data: &[u8], at: &mut usize, rich: bool) -> Result<String> {
    if *at + 3 > data.len() {
        return Err(file("erp_import.not_a_workbook"));
    }
    let chars = u16::from_le_bytes([data[*at], data[*at + 1]]) as usize;
    let flags = data[*at + 2];
    *at += 3;
    let wide = flags & 0x01 != 0;
    let runs = if rich && flags & 0x08 != 0 {
        let n = u16_at(data, *at)? as usize;
        *at += 2;
        n
    } else {
        0
    };
    let ext = if rich && flags & 0x04 != 0 {
        let n = u32_at(data, *at)? as usize;
        *at += 4;
        n
    } else {
        0
    };
    let text = if wide {
        if *at + chars * 2 > data.len() {
            return Err(file("erp_import.not_a_workbook"));
        }
        let mut units = Vec::with_capacity(chars);
        for _ in 0..chars {
            units.push(u16::from_le_bytes([data[*at], data[*at + 1]]));
            *at += 2;
        }
        String::from_utf16(&units).map_err(|_| file("erp_import.not_a_workbook"))?
    } else {
        if *at + chars > data.len() {
            return Err(file("erp_import.not_a_workbook"));
        }
        let bytes = &data[*at..*at + chars];
        *at += chars;
        bytes.iter().map(|byte| char::from(*byte)).collect()
    };
    *at += runs * 4 + ext;
    if *at > data.len() {
        return Err(file("erp_import.not_a_workbook"));
    }
    Ok(text)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let slice = bytes
        .get(at..at + 2)
        .ok_or_else(|| file("erp_import.not_a_workbook"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .ok_or_else(|| file("erp_import.not_a_workbook"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64> {
    let slice = bytes
        .get(at..at + 8)
        .ok_or_else(|| file("erp_import.not_a_workbook"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}
