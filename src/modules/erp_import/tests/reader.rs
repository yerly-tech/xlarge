//! The sample exports and the reader. Nothing here opens a workspace.

use std::path::PathBuf;

use chrono::NaiveDate;
use xlarge_module_erp_import::{Table, read};

use crate::book;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/server/tests/fixtures/erp_import")
}

fn cell(text: &str) -> String {
    text.to_string()
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().copied().map(cell).collect()
}

fn partners() -> Table {
    Table {
        headers: row(&[
            "External ID",
            "Name",
            "Tax ID",
            "Email",
            "Phone",
            "Street",
            "City",
            "Customer",
            "Supplier",
            "Related Company/External ID",
        ]),
        rows: vec![
            row(&[
                "partner_acme",
                "Acme",
                "1234567890",
                "",
                "",
                "",
                "",
                "yes",
                "no",
                "",
            ]),
            row(&[
                "partner_bolt",
                "Bolt",
                "10000000146",
                "",
                "",
                "",
                "",
                "no",
                "yes",
                "",
            ]),
            row(&["", "Nobody", "", "", "", "", "", "yes", "no", ""]),
            row(&["partner_bad", "Bad", "123", "", "", "", "", "yes", "no", ""]),
            row(&[
                "partner_ada",
                "Ada",
                "",
                "",
                "",
                "",
                "",
                "yes",
                "no",
                "partner_acme",
            ]),
            row(&[
                "partner_mail",
                "Mail",
                "",
                "not-an-email",
                "",
                "",
                "",
                "yes",
                "no",
                "",
            ]),
        ],
    }
}

fn products() -> Table {
    Table {
        headers: row(&[
            "External ID",
            "Internal Reference",
            "Name",
            "Barcode",
            "Product Type",
            "Unit of Measure",
        ]),
        rows: vec![
            row(&[
                "product_bolt",
                "BOLT",
                "Bolt",
                "8690000000001",
                "Storable Product",
                "kg",
            ]),
            row(&["product_service", "", "Visit", "", "Service", "h"]),
            row(&["product_dozen", "DOZEN", "Dozen", "", "Consumable", "Dozen"]),
            row(&[
                "product_copy",
                "COPY",
                "Copy",
                "8690000000001",
                "Consumable",
                "kg",
            ]),
        ],
    }
}

fn accounts() -> Table {
    Table {
        headers: row(&["Code", "Account Name", "Type", "Deprecated"]),
        rows: vec![
            row(&["120", "Trade receivables", "Receivable", ""]),
            row(&["120.01", "Acme receivable", "Receivable", ""]),
            row(&["131200", "Six digits", "Receivable", ""]),
            row(&["199", "Suspense", "Current Assets", "yes"]),
            row(&["900", "Off balance", "Off-Balance Sheet", ""]),
        ],
    }
}

fn invoices() -> Table {
    let line = |id, number, partner, day, due, total, residual, status, kind, price, tax| {
        row(&[
            id,
            number,
            partner,
            day,
            due,
            "TRY",
            total,
            residual,
            status,
            kind,
            "product_bolt",
            "BOLT",
            "1",
            price,
            tax,
        ])
    };
    Table {
        headers: row(&[
            "External ID",
            "Number",
            "Partner",
            "Date",
            "Due Date",
            "Currency",
            "Total",
            "Residual",
            "Status",
            "Type",
            "Product",
            "Internal Reference",
            "Quantity",
            "Unit Price",
            "Tax",
        ]),
        rows: vec![
            line(
                "invoice_1",
                "INV/2024/0001",
                "partner_acme",
                "2024-06-01",
                "2024-07-01",
                "120",
                "40",
                "posted",
                "out_invoice",
                "100",
                "20",
            ),
            line(
                "invoice_settled",
                "INV/2024/0002",
                "partner_acme",
                "2024-06-02",
                "2024-07-02",
                "120",
                "0",
                "posted",
                "out_invoice",
                "100",
                "20",
            ),
            line(
                "invoice_draft",
                "INV/2024/0003",
                "partner_acme",
                "2024-06-03",
                "2024-07-03",
                "120",
                "120",
                "draft",
                "out_invoice",
                "100",
                "20",
            ),
            line(
                "invoice_cancelled",
                "INV/2024/0004",
                "partner_acme",
                "2024-06-04",
                "2024-07-04",
                "120",
                "120",
                "cancelled",
                "out_invoice",
                "100",
                "20",
            ),
            line(
                "invoice_credit",
                "RINV/2024/0005",
                "partner_acme",
                "2024-06-05",
                "2024-07-05",
                "120",
                "120",
                "posted",
                "out_refund",
                "100",
                "20",
            ),
            line(
                "invoice_bill",
                "BILL/2024/0007",
                "partner_bolt",
                "2024-06-06",
                "2024-07-06",
                "25",
                "25",
                "posted",
                "in_invoice",
                "25",
                "0",
            ),
        ],
    }
}

fn opening(debit: &str) -> Table {
    Table {
        headers: row(&["Code", "Debit", "Credit", "Partner"]),
        rows: vec![
            row(&["120", debit, "", "partner_acme"]),
            row(&["320", "", "25", "partner_bolt"]),
            row(&["500", "", "15", ""]),
        ],
    }
}

fn csv(delimiter: char, table: &Table) -> Vec<u8> {
    let mut out = String::new();
    write_line(&mut out, delimiter, &table.headers);
    for row in &table.rows {
        write_line(&mut out, delimiter, row);
    }
    out.into_bytes()
}

fn write_line(out: &mut String, delimiter: char, cells: &[String]) {
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push(delimiter);
        }
        if cell.contains(delimiter) || cell.contains('"') || cell.contains('\n') {
            out.push('"');
            out.push_str(&cell.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(cell);
        }
    }
    out.push('\n');
}

fn rpc() -> String {
    "{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 1,\n  \"result\": [\n    {\n      \"External ID\": \"partner_acme\",\n      \"Name\": \"Acme\",\n      \"Tax ID\": \"1234567890\",\n      \"Customer\": \"yes\",\n      \"Supplier\": \"no\"\n    },\n    {\n      \"External ID\": \"partner_bolt\",\n      \"Name\": \"Bolt\",\n      \"Tax ID\": \"10000000146\",\n      \"Customer\": \"no\",\n      \"Supplier\": \"yes\"\n    }\n  ]\n}\n".to_string()
}

fn pdf() -> Vec<u8> {
    let stream = b"BT /F1 24 Tf 40 100 Td (invoice_1) Tj ET";
    let objects = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n"
            .to_string(),
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
            stream.len(),
            std::str::from_utf8(stream).expect("the page text")
        ),
    ];
    let mut body = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0u32];
    for object in &objects {
        offsets.push(body.len() as u32);
        body.extend(object.as_bytes());
    }
    let xref_at = body.len();
    body.extend(format!("xref\n0 {}\n", offsets.len()).as_bytes());
    body.extend(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        body.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    body.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    body
}

/// Writes a missing sample and refuses a sample that no longer matches.
fn committed(name: &str, bytes: &[u8]) -> Vec<u8> {
    let path = fixtures().join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the fixture folder");
    }
    match std::fs::read(&path) {
        Ok(found) => {
            assert_eq!(found, bytes, "{name} drifted from the sample writer");
            found
        }
        Err(_) => {
            std::fs::write(&path, bytes).expect("create the sample");
            std::fs::read(&path).expect("the sample reads back")
        }
    }
}

#[test]
fn the_sample_files_read_as_the_same_rows() {
    let partners = partners();
    let comma = committed("partners.csv", &csv(',', &partners));
    let semi = committed("partners-semicolon.csv", &csv(';', &partners));
    let xls = committed("partners.xls", &book::xls(&partners_grid(&partners)));
    let xlsx = committed("partners.xlsx", &book::xlsx(&partners_grid(&partners)));
    let from_comma = read("partners.csv", &comma).expect("csv");
    let from_semi = read("partners-semicolon.csv", &semi).expect("semicolon");
    let from_xls = read("partners.xls", &xls).expect("xls");
    let from_xlsx = read("partners.xlsx", &xlsx).expect("xlsx");
    assert_eq!(from_comma, partners);
    assert_eq!(from_semi, partners);
    assert_eq!(from_xls, partners);
    assert_eq!(from_xlsx, partners);
    assert_eq!(from_comma.rows[0][0], "partner_acme");
    assert_eq!(from_comma.rows[0][2], "1234567890");
    assert_eq!(from_comma.rows[1][0], "partner_bolt");
    assert_eq!(from_comma.rows[1][2], "10000000146");
    assert_eq!(from_comma.rows[2][0], "");
    assert_eq!(from_comma.rows[3][2], "123");
    assert_eq!(from_comma.rows[4][9], "partner_acme");
    assert_eq!(from_comma.rows[5][3], "not-an-email");

    let products = products();
    let products_file = committed("products.csv", &csv(',', &products));
    let read_products = read("products.csv", &products_file).expect("products");
    assert_eq!(read_products, products);
    assert_eq!(read_products.rows[0][3], "8690000000001");

    let accounts = accounts();
    let accounts_file = committed("accounts.csv", &csv(',', &accounts));
    let read_accounts = read("accounts.csv", &accounts_file).expect("accounts");
    assert_eq!(read_accounts, accounts);
    assert_eq!(read_accounts.rows[1][0], "120.01");

    let invoices = invoices();
    let invoices_file = committed("invoices.csv", &csv(',', &invoices));
    assert_eq!(
        read("invoices.csv", &invoices_file).expect("invoices"),
        invoices
    );

    let balanced = opening("40");
    let off = opening("41");
    let opening_file = committed("opening.csv", &csv(',', &balanced));
    let off_file = committed("opening-off.csv", &csv(',', &off));
    assert_eq!(
        read("opening.csv", &opening_file).expect("opening"),
        balanced
    );
    assert_eq!(
        read("opening-off.csv", &off_file).expect("opening off"),
        off
    );

    let decimal = committed("decimal-semicolon.csv", b"Debit;\n1.234,56\n");
    let decimal = read("decimal-semicolon.csv", &decimal).expect("decimal");
    let debit = decimal
        .headers
        .iter()
        .position(|header| header == "Debit")
        .expect("Debit");
    assert_eq!(decimal.rows.len(), 1);
    assert_eq!(decimal.rows[0][debit], "1234.56");

    let pdf = committed("pdfs/invoice_1.pdf", &pdf());
    assert!(pdf.starts_with(b"%PDF-"));
    let rpc = committed("rpc-partners.json", rpc().as_bytes());
    let rpc = std::str::from_utf8(&rpc).expect("utf-8");
    assert!(rpc.contains("\"jsonrpc\": \"2.0\""));
    assert!(rpc.contains("partner_acme"));
    assert!(rpc.contains("partner_bolt"));
    assert!(!rpc.contains("\"vat\""));
    assert!(!rpc.contains("customer_rank"));

    let deflated = book::xlsx_deflated(&partners_grid(&partners));
    assert_eq!(
        read("partners.xlsx", &deflated).expect("deflated"),
        partners
    );
}

fn partners_grid(table: &Table) -> Vec<Vec<String>> {
    let mut rows = vec![table.headers.clone()];
    rows.extend(table.rows.clone());
    rows
}

#[test]
fn a_second_sheet_an_ambiguous_date_and_row_10001_are_refused() {
    let xlsx = book::xlsx_two_sheets();
    assert_eq!(
        read("two.xlsx", &xlsx).expect_err("xlsx").code,
        "erp_import.second_sheet"
    );
    let xls = book::xls_two_sheets();
    assert_eq!(
        read("two.xls", &xls).expect_err("xls").code,
        "erp_import.second_sheet"
    );

    let slash = b"Day\n01/03/2026\n";
    assert_eq!(
        read("days.csv", slash).expect_err("slash").code,
        "erp_import.ambiguous_date"
    );
    let dash = b"Day\n01-03-2016\n";
    assert_eq!(
        read("days.csv", dash).expect_err("dash").code,
        "erp_import.ambiguous_date"
    );

    let mut many = String::from("Name\n");
    for index in 1..=10_001 {
        many.push_str(&format!("r{index}\n"));
    }
    assert_eq!(
        read("many.csv", many.as_bytes())
            .expect_err("csv rows")
            .code,
        "erp_import.too_many_rows"
    );

    let mut rows = vec![vec!["Name".to_string()]];
    for index in 1..=10_001 {
        rows.push(vec![format!("r{index}")]);
    }
    let workbook = book::xlsx(&rows);
    assert_eq!(
        read("many.xlsx", &workbook).expect_err("xlsx rows").code,
        "erp_import.too_many_rows"
    );
}

#[test]
fn a_recorded_reply_cannot_amplify_a_small_file_into_a_huge_grid() {
    // Every row names a different key, so the header union grows to the
    // column limit even though each row is tiny.
    let rows: Vec<String> = (0..300)
        .map(|index| format!("{{\"column_{index}\":{index}}}"))
        .collect();
    let wide = format!("{{\"jsonrpc\":\"2.0\",\"result\":[{}]}}", rows.join(","));
    assert_eq!(
        read("wide.json", wide.as_bytes())
            .expect_err("too many columns")
            .code,
        "erp_import.too_many_columns"
    );

    // Rows times columns is bounded before the grid is built.
    let keys: Vec<String> = (0..240).map(|index| format!("\"k{index}\":1")).collect();
    let row = format!("{{{}}}", keys.join(","));
    let rows = vec![row.as_str(); 2_100];
    let tall = format!("{{\"jsonrpc\":\"2.0\",\"result\":[{}]}}", rows.join(","));
    assert_eq!(
        read("tall.json", tall.as_bytes())
            .expect_err("too many cells")
            .code,
        "erp_import.too_many_cells"
    );

    // One cell cannot be arbitrarily large either.
    let long = "x".repeat(64 * 1024 + 1);
    let fat = format!("{{\"jsonrpc\":\"2.0\",\"result\":[{{\"Name\":\"{long}\"}}]}}");
    assert_eq!(
        read("fat.json", fat.as_bytes())
            .expect_err("a cell too large")
            .code,
        "erp_import.cell_too_large"
    );
}

#[test]
fn a_day_and_a_number_are_read_and_a_parenthesis_stays_text() {
    let dotted = read("days.csv", b"Day\n15.01.2026\n").expect("dotted");
    assert_eq!(dotted.rows[0][0], "2026-01-15");
    let iso = read("days.csv", b"Day\n2024-06-01\n").expect("iso");
    assert_eq!(iso.rows[0][0], "2024-06-01");
    let kept = read("money.csv", b"Amount\n(40)\n").expect("parentheses");
    assert_eq!(kept.rows[0][0], "(40)");
    let two_ways = read("money.csv", b"Amount;\n12.345\n").expect_err("thousands");
    assert_eq!(two_ways.code, "imports.number_two_ways");

    let bits = 1234.56_f64.to_bits();
    let number = book::xls_number(bits, 0);
    let read_number = read("number.xls", &number).expect("number");
    assert_eq!(read_number.rows[0][0], "1234.56");

    let day = NaiveDate::from_ymd_opt(2024, 6, 1).expect("a day");
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 31).expect("the epoch");
    let excel = (day - epoch).num_days() + 1;
    let serial = (excel as f64).to_bits();
    let dated = book::xls_number(serial, 14);
    let read_dated = read("dated.xls", &dated).expect("a date cell");
    assert_eq!(read_dated.rows[0][0], "2024-06-01");
}

/// The recorded reply is the two partners in `partners.csv`. Counting
/// sockets around the read is the proof that the test, and the reader,
/// open none: a live call would add one.
///
/// The count is every socket of this process. The other tests of this
/// binary run on their own threads and open sockets of their own; on a
/// busy machine one of those changes the count between the two reads.
/// The count therefore runs in a process whose only test is this one.
#[test]
fn the_recorded_reply_matches_the_two_partners_and_opens_no_socket() {
    if std::env::var_os("XLARGE_ERP_IMPORT_READER_SOCKET_PROBE").is_none() {
        recorded_reply();
        let exe = std::env::current_exe().expect("the test binary");
        let output = std::process::Command::new(exe)
            .arg("reader::the_recorded_reply_matches_the_two_partners_and_opens_no_socket")
            .arg("--exact")
            .arg("--test-threads=1")
            .env("XLARGE_ERP_IMPORT_READER_SOCKET_PROBE", "1")
            .output()
            .expect("the socket probe");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "the socket probe failed\n{stdout}{stderr}"
        );
        return;
    }

    let before = open_sockets();
    recorded_reply();
    assert_eq!(open_sockets(), before, "the reader opened a socket");
}

fn recorded_reply() {
    let csv = read(
        "partners.csv",
        &committed("partners.csv", &csv(',', &partners())),
    )
    .expect("csv");
    let reply = read(
        "rpc-partners.json",
        &committed("rpc-partners.json", rpc().as_bytes()),
    )
    .expect("reply");
    assert_eq!(reply.rows.len(), 2);
    for (index, row) in reply.rows.iter().enumerate() {
        for (at, header) in reply.headers.iter().enumerate() {
            let column = csv
                .headers
                .iter()
                .position(|name| name == header)
                .unwrap_or_else(|| panic!("csv has no {header}"));
            assert_eq!(row[at], csv.rows[index][column], "{header}");
        }
        for (at, header) in csv.headers.iter().enumerate() {
            if !reply.headers.contains(header) {
                assert_eq!(csv.rows[index][at], "", "{header}");
            }
        }
    }
    assert_eq!(
        reply.rows[0][column_of(&reply, "External ID")],
        "partner_acme"
    );
    assert_eq!(
        reply.rows[1][column_of(&reply, "External ID")],
        "partner_bolt"
    );

    let write = br#"{"jsonrpc":"2.0","id":1,"method":"call","params":{"service":"object","method":"execute_kw","args":["db",1,"key","res.partner","write",[]]},"result":[{"External ID":"partner_acme"}]}"#;
    assert_eq!(
        read("write.json", write).expect_err("write").code,
        "erp_import.not_search_read"
    );
    let create = br#"{"jsonrpc":"2.0","id":1,"method":"create","result":[]}"#;
    assert_eq!(
        read("create.json", create).expect_err("create").code,
        "erp_import.not_search_read"
    );
    let unsent = br#"{"jsonrpc":"2.0","id":1,"method":"call","params":{"service":"object","method":"execute_kw","args":["db",1,"key","res.partner","search_read",[]]}}"#;
    assert_eq!(
        read("call.json", unsent)
            .expect_err("a call is not a reply")
            .code,
        "erp_import.not_a_reply"
    );
}

fn column_of(table: &Table, name: &str) -> usize {
    table
        .headers
        .iter()
        .position(|header| header == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn open_sockets() -> usize {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let dir = std::fs::read_dir("/dev/fd").expect("this test counts sockets through /dev/fd");
        dir.flatten()
            .filter(|entry| {
                std::fs::metadata(entry.path()).is_ok_and(|meta| meta.file_type().is_socket())
            })
            .count()
    }
    #[cfg(windows)]
    {
        windows_tcp_owned_by_this_process()
    }
}

/// TCP connections this process owns, from the table `GetExtendedTcpTable`
/// keeps. The same question `/dev/fd` answers on Unix for this test: did the
/// reader open a connection it did not have before.
#[cfg(windows)]
// unsafe_code: GetExtendedTcpTable is a Win32 call; std cannot list this process's TCP connections.
#[allow(unsafe_code)]
fn windows_tcp_owned_by_this_process() -> usize {
    #[repr(C)]
    struct Row {
        state: u32,
        local_addr: u32,
        local_port: u32,
        remote_addr: u32,
        remote_port: u32,
        owning_pid: u32,
    }
    const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
    const AF_INET: u32 = 2;
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut std::ffi::c_void,
            size: *mut u32,
            order: i32,
            family: u32,
            class: u32,
            reserved: u32,
        ) -> u32;
    }
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
    }
    // SAFETY: the first call only asks for the size. The second writes at
    // most `size` bytes into `buf`, and the rows are read only up to the
    // count the table itself reports, which is inside that buffer.
    unsafe {
        let mut size = 0u32;
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        );
        if size < 4 {
            return 0;
        }
        let mut buf = vec![0u8; size as usize];
        let rc = GetExtendedTcpTable(
            buf.as_mut_ptr().cast(),
            &mut size,
            0,
            AF_INET,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        );
        if rc != 0 {
            return 0;
        }
        let count = std::ptr::read_unaligned(buf.as_ptr().cast::<u32>()) as usize;
        let row_bytes = std::mem::size_of::<Row>();
        let fit = buf.len().saturating_sub(4) / row_bytes;
        let count = count.min(fit);
        let pid = GetCurrentProcessId();
        let mut owned = 0usize;
        for index in 0..count {
            let row =
                std::ptr::read_unaligned(buf.as_ptr().add(4 + index * row_bytes).cast::<Row>());
            if row.owning_pid == pid {
                owned += 1;
            }
        }
        owned
    }
}
