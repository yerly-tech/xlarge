//! Hostile bytes at the import module's readers: every one is refused, and none of them
//! stops the process. A fixed seed makes a failure the same bytes every run.

use std::io::{Cursor, Write};
use std::time::{Duration, Instant};

/// A run of 2,000 hostile inputs takes well under a second alone. The budget
/// catches a quadratic or runaway reader, not a slow machine: under a full
/// test run beside other builds the same loop measured 2.3 s, so a tight
/// wall-clock limit failed on load alone.
const HOSTILE_BUDGET: Duration = xlarge_platform::db::TEST_BUDGET;

use xlarge_module_erp_import::{plan_pdfs, read};
use xlarge_platform::db::{Db, TenantId};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn bytes(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len).map(|_| rng.next() as u8).collect()
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::default());
    for (name, body) in entries {
        zip.start_file(*name, options).expect("a zip entry");
        zip.write_all(body).expect("zip bytes");
    }
    zip.finish().expect("a zip").into_inner()
}

const WORKBOOK: &str =
    "<workbook><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";

fn xlsx_sheet(sheet: &[u8]) -> Vec<u8> {
    zip(&[
        ("xl/workbook.xml", WORKBOOK.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}

const UNDEFINED: [u8; 7] = [0x81, 0x8D, 0x8E, 0x8F, 0x90, 0x9D, 0x9E];

fn csv_hostile(rng: &mut Rng, which: usize) -> Vec<u8> {
    let mark = UNDEFINED[which % UNDEFINED.len()];
    match which % 8 {
        0 => Vec::new(),
        1 => {
            let len = 1 + rng.below(64);
            let mut out = bytes(rng, len);
            out[0] = mark;
            out
        }
        2 => {
            let base = b"name,amount\nAcme,1\n";
            let mut out = base[..rng.below(base.len())].to_vec();
            out.push(mark);
            out
        }
        3 => {
            let mut out = b"name,amount\nAcme,1\n".to_vec();
            let at = rng.below(out.len());
            out[at] ^= 1 << rng.below(8);
            out.push(mark);
            out
        }
        4 => {
            let digits = "9".repeat(1 + rng.below(4096));
            let mut out = format!("name,amount\nAcme,{digits}\n").into_bytes();
            out.push(mark);
            out
        }
        5 => {
            let mut out = vec![0xF0, 0x28, 0x8C, 0x28, mark];
            let len = rng.below(32);
            out.extend(bytes(rng, len));
            out
        }
        6 => {
            let mut out = vec![b'"'; 1 + rng.below(4096)];
            out.push(mark);
            out
        }
        _ => {
            let mut out = String::from("name\n");
            for row in 1..=10_001 {
                out.push_str(&format!("r{row}\n"));
            }
            out.into_bytes()
        }
    }
}

fn xlsx_hostile(rng: &mut Rng, which: usize) -> Vec<u8> {
    let base = crate::book::xlsx(&[vec!["Name".into()], vec!["Acme".into()]]);
    match which % 8 {
        0 => Vec::new(),
        1 => {
            let len = 1 + rng.below(64);
            bytes(rng, len)
        }
        2 => base[..rng.below(base.len())].to_vec(),
        3 => {
            let mut out = base;
            // The end-of-central-directory signature: a zip with this byte
            // changed is not a zip at all.
            let at = out.len() - 22 + rng.below(4);
            out[at] ^= 1 << rng.below(8);
            out
        }
        4 => xlsx_sheet(
            b"<worksheet><sheetData>\
              <row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Name</t></is></c></row>\
              <row r=\"2\"><c r=\"ZZZZZZZZZZZ\" t=\"inlineStr\"><is><t>x</t></is></c></row>\
              </sheetData></worksheet>",
        ),
        5 => {
            let huge = "9".repeat(64 + rng.below(4096));
            let body = format!(
                "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>{huge}</v></c></row></sheetData></worksheet>"
            );
            xlsx_sheet(body.as_bytes())
        }
        6 => {
            let mut out =
                b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>".to_vec();
            out.push(0xFF);
            out.extend_from_slice(b"</t></is></c></row></sheetData></worksheet>");
            xlsx_sheet(&out)
        }
        _ => {
            let body = format!(
                "<worksheet><sheetData>{}</sheetData></worksheet>",
                "<row>".repeat(1 + rng.below(4096))
            );
            xlsx_sheet(body.as_bytes())
        }
    }
}

fn sst_at(base: &[u8]) -> usize {
    base.windows(2)
        .position(|pair| pair == [0xFC, 0x00])
        .expect("the sample holds an SST record")
}

fn xls_hostile(rng: &mut Rng, which: usize) -> Vec<u8> {
    let base = crate::book::xls(&[vec!["Name".into()], vec!["Acme".into()]]);
    match which % 8 {
        0 => Vec::new(),
        1 => {
            let len = 1 + rng.below(64);
            bytes(rng, len)
        }
        2 => base[..rng.below(base.len())].to_vec(),
        3 => {
            let mut out = base;
            let at = rng.below(8);
            out[at] ^= 1 << rng.below(8);
            out
        }
        4 => {
            // A finite number whose exact value needs more than a decimal's
            // 96-bit coefficient.
            let bits = (1125u64 << 52) | 0x000F_FFFF_FFFF_FFFF;
            crate::book::xls_number(bits, 0)
        }
        5 => {
            let mut out = base;
            let at = sst_at(&out);
            out[at + 8..at + 12].copy_from_slice(&u32::MAX.to_le_bytes());
            out
        }
        6 => {
            let mut out = base;
            let at = sst_at(&out);
            out[at + 12..at + 14].copy_from_slice(&u16::MAX.to_le_bytes());
            out
        }
        _ => crate::book::xls_number(0x7FF0_0000_0000_0000, 0),
    }
}

const RPC: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":[{\"External ID\":\"partner_acme\",\"Name\":\"Acme\"}]}";

fn json_hostile(rng: &mut Rng, which: usize) -> Vec<u8> {
    match which % 8 {
        0 => Vec::new(),
        1 => {
            let len = rng.below(64);
            let mut out = vec![0xFF];
            out.extend(bytes(rng, len));
            out
        }
        2 => RPC.as_bytes()[..rng.below(RPC.len())].to_vec(),
        3 => {
            let mut out = RPC.as_bytes().to_vec();
            let at = if which.is_multiple_of(2) {
                0
            } else {
                out.len() - 1
            };
            out[at] ^= 1 << rng.below(8);
            out
        }
        4 => b"{\"jsonrpc\":\"2.0\",\"result\":[{\"n\":1e999999}]}".to_vec(),
        5 => b"{\"jsonrpc\":\"2.0\",\"result\":[\"\xFF\xFE\"]}".to_vec(),
        6 => {
            let mut out = b"{\"jsonrpc\":\"2.0\",\"result\":".to_vec();
            out.extend(std::iter::repeat_n(b'[', 512));
            out.extend(std::iter::repeat_n(b']', 512));
            out.push(b'}');
            out
        }
        _ => b"{\"jsonrpc\":\"2.0\",\"result\":[{\"x\":true}]}".to_vec(),
    }
}

#[test]
fn hostile_csv_is_refused_and_never_panics() {
    let started = Instant::now();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for which in 0..2_000 {
        let input = csv_hostile(&mut rng, which);
        let answer = read("export.csv", &input);
        assert!(answer.is_err(), "read {which}: {:?}", input);
    }
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the hostile run took {:?}",
        started.elapsed()
    );
}

#[test]
fn hostile_xlsx_is_refused_and_never_panics() {
    let started = Instant::now();
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for which in 0..2_000 {
        let input = xlsx_hostile(&mut rng, which);
        let answer = read("export.xlsx", &input);
        assert!(answer.is_err(), "read {which}: {:?}", input);
    }
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the hostile run took {:?}",
        started.elapsed()
    );
}

#[test]
fn hostile_xls_is_refused_and_never_panics() {
    let started = Instant::now();
    let mut rng = Rng(0xA24B_AED4_963E_E407);
    for which in 0..2_000 {
        let input = xls_hostile(&mut rng, which);
        let answer = read("export.xls", &input);
        assert!(answer.is_err(), "read {which}: {:?}", input);
    }
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the hostile run took {:?}",
        started.elapsed()
    );
}

#[test]
fn hostile_json_is_refused_and_never_panics() {
    let started = Instant::now();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for which in 0..2_000 {
        let input = json_hostile(&mut rng, which);
        let answer = read("reply.json", &input);
        assert!(answer.is_err(), "read {which}: {:?}", input);
    }
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the hostile run took {:?}",
        started.elapsed()
    );
}

fn one_deflated_entry(name: &str, body: &[u8]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());
    zip.start_file(name, options).expect("a zip entry");
    zip.write_all(body).expect("zip bytes");
    zip.finish().expect("a zip").into_inner()
}

#[test]
fn a_highly_compressed_workbook_entry_is_refused_before_it_is_unpacked() {
    let body = vec![b'a'; 16 * 1_048_576 + 1];
    let input = one_deflated_entry("xl/workbook.xml", &body);
    assert!(
        input.len() < 100_000,
        "the bomb stays small: {}",
        input.len()
    );
    assert_eq!(
        read("bomb.xlsx", &input).expect_err("a zip bomb").code,
        "erp_import.zip_bomb"
    );
}

#[tokio::test]
async fn a_highly_compressed_pdf_entry_is_refused_before_it_is_unpacked() {
    let db = Db::in_memory().await.expect("a database");
    let tenant = TenantId::parse("acme").expect("a tenant");
    let handle = db.tenant(&tenant).await.expect("a workspace handle");
    let body = vec![b'a'; 16 * 1_048_576 + 1];
    let input = one_deflated_entry("invoice_1.pdf", &body);
    assert!(
        input.len() < 100_000,
        "the bomb stays small: {}",
        input.len()
    );
    assert_eq!(
        plan_pdfs(&handle, "pdfs.zip", &input, &[])
            .await
            .expect_err("a zip bomb")
            .code,
        "erp_import.zip_bomb"
    );
}

fn pdf_hostile(rng: &mut Rng, which: usize) -> Vec<u8> {
    let base = zip(&[(
        "invoice_1.pdf",
        b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n",
    )]);
    match which % 8 {
        0 => Vec::new(),
        1 => {
            let len = 1 + rng.below(64);
            bytes(rng, len)
        }
        2 => base[..rng.below(base.len())].to_vec(),
        3 => {
            let mut out = base;
            let at = out.len() - 22 + rng.below(4);
            out[at] ^= 1 << rng.below(8);
            out
        }
        4 => {
            let mut out = base;
            out[rng.below(4)] ^= 1 << rng.below(8);
            out
        }
        5 => {
            let mut out = base;
            let at = out.len() - 22 + 10;
            out[at..at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
            out
        }
        6 => {
            let mut out = base;
            let at = out.len() - 22 + 16;
            out[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            out
        }
        _ => base[..base.len() - 22].to_vec(),
    }
}

#[tokio::test]
async fn hostile_pdf_zip_is_refused_and_never_panics() {
    let db = Db::in_memory().await.expect("a database");
    let tenant = TenantId::parse("acme").expect("a tenant");
    let handle = db.tenant(&tenant).await.expect("a workspace handle");
    let started = Instant::now();
    let mut rng = Rng(0x853C_49E6_748F_EA9B);
    for which in 0..2_000 {
        let input = pdf_hostile(&mut rng, which);
        let answer = plan_pdfs(&handle, "pdfs.zip", &input, &[]).await;
        assert!(answer.is_err(), "read {which}: {:?}", input);
    }
    assert!(
        started.elapsed() < HOSTILE_BUDGET,
        "the hostile run took {:?}",
        started.elapsed()
    );
}
