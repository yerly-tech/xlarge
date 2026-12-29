use super::print::laid_out;
use super::render::off_worker_within;
use super::sheet::{quote, sheet_name, to_workbook, to_xlsx};
use super::table::Cell;
use super::*;

/// What an action in this product actually answers with: a balance is a
/// decimal, and a decimal crosses the wire as a string because a float
/// cannot hold one (`docs/module-contract.md` rule 13). The fixture used to
/// carry `1250.5` as a JSON number — a shape nothing in the product emits,
/// which is how a spreadsheet full of text cells passed its own test.
fn partners() -> Table {
    Table::new(
        "Cariler",
        vec![
            Column::new("code", "Kod"),
            Column::new("name", "Unvan"),
            Column::new("balance", "Bakiye").numeric(),
        ],
        vec![
            serde_json::json!({ "code": "C-000001", "name": "Globex", "balance": "1250.5" }),
            serde_json::json!({ "code": "C-000002", "name": "Acme, Kimya", "balance": "0" }),
            serde_json::json!({ "code": "C-000003", "name": "Sirket \"A\"" }),
        ],
    )
}

#[test]
fn a_comma_in_a_name_does_not_become_a_new_column() {
    let csv = to_csv(&partners());
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], "Kod,Unvan,Bakiye");
    assert_eq!(lines[2], "C-000002,\"Acme, Kimya\",0");
    // A quote inside a field is doubled, which is the one rule every reader
    // of these files agrees on.
    assert_eq!(lines[3], "C-000003,\"Sirket \"\"A\"\"\",");
    // Ends with a carriage return and a newline, because that is what the
    // format says and what the older spreadsheets expect.
    assert!(csv.ends_with("\r\n"));
}

#[test]
fn a_cell_a_spreadsheet_would_run_is_written_as_text() {
    assert_eq!(
        quote("=HYPERLINK(\"https://evil.example\")"),
        "\"'=HYPERLINK(\"\"https://evil.example\"\")\""
    );
    assert_eq!(quote("@SUM(A1)"), "'@SUM(A1)");
    assert_eq!(quote("+cmd"), "'+cmd");
    assert_eq!(quote("\t=1+1"), "'\t=1+1");
    // A number with a sign is still a number.
    assert_eq!(quote("-5"), "-5");
    assert_eq!(quote("+3.25"), "+3.25");
    // A line feed or a space before the marker does not hide it.
    assert_eq!(defused("\n=1+1"), format!("{}{}", char::from(39), "\n=1+1"));
    assert_eq!(
        defused("  @SUM(A1)"),
        format!("{}{}", char::from(39), "  @SUM(A1)")
    );
    assert_eq!(quote("Acme"), "Acme");
}

#[test]
fn a_missing_value_is_empty_rather_than_the_word_null() {
    let csv = to_csv(&partners());
    assert!(!csv.contains("null"), "{csv}");
}

#[test]
fn a_json_number_that_would_round_stays_text() {
    let table = partners();
    let cell = |value| {
        let row = serde_json::json!({ "balance": value });
        table.sheet_cell(&row, &table.columns[2])
    };
    for value in [
        serde_json::json!(9_007_199_254_740_993_i64),
        serde_json::json!(-9_007_199_254_740_993_i64),
        serde_json::json!(u64::MAX),
    ] {
        assert_eq!(cell(value.clone()), Cell::Text(value.to_string()));
    }
    assert_eq!(
        cell(serde_json::json!(9_007_199_254_740_992_i64)),
        Cell::Number(9_007_199_254_740_992.0)
    );
    // A JSON fraction is a float already, so writing it as one changes nothing.
    for value in [12.5, 0.1 + 0.2, 1e-7, 1e21, 1e300] {
        assert_eq!(cell(serde_json::json!(value)), Cell::Number(value));
    }
}

/// A quantity, an amount and a rate are decimals, and a decimal is a string
/// on the wire. Deciding a cell's kind by the JSON type therefore made every
/// one of them a text cell: left aligned, flagged "number stored as text",
/// and adding up to nothing. What a column holds is the screen's
/// declaration, and this is where that declaration is spent.
#[test]
fn a_decimal_reaches_a_spreadsheet_as_a_number() {
    let table = partners();
    let (code, balance) = (&table.columns[0], &table.columns[2]);

    assert_eq!(
        table.sheet_cell(&table.rows[0], balance),
        Cell::Number(1250.5)
    );
    assert_eq!(table.sheet_cell(&table.rows[1], balance), Cell::Number(0.0));
    // A row with no balance at all is an empty cell, not a nought.
    assert_eq!(
        table.sheet_cell(&table.rows[2], balance),
        Cell::Text(String::new())
    );
    // A column the screen does not call a number is text, however it reads.
    assert_eq!(
        table.sheet_cell(&table.rows[0], code),
        Cell::Text("C-000001".into())
    );

    // What a spreadsheet cannot hold stays text rather than being rounded
    // into a number that is nearly right: a float has fifteen significant
    // digits and a decimal in this product has twenty-eight.
    let deep = serde_json::json!({ "balance": "1.0000000000000000000000001" });
    assert_eq!(
        table.sheet_cell(&deep, balance),
        Cell::Text("1.0000000000000000000000001".into())
    );
    // And so does anything that is not a number.
    let words = serde_json::json!({ "balance": "not a number" });
    assert_eq!(
        table.sheet_cell(&words, balance),
        Cell::Text("not a number".into())
    );
}

/// A file that does not hold the whole list says so where the list ends, in
/// every shape rather than only in the one that has a footer.
#[test]
fn a_file_that_stopped_short_says_so_on_its_last_line() {
    let whole = to_csv(&partners());
    assert!(!whole.contains('…'), "a whole list said otherwise: {whole}");

    let short = to_csv(&partners().cut_short_at(3));
    let lines: Vec<&str> = short.lines().collect();
    assert_eq!(lines.len(), 5, "header, three rows and the line: {short}");
    assert_eq!(lines[4], "… 3+");

    // The spreadsheet carries it too, which is where nobody could see it
    // before: only the printed page had a footer at all.
    let sheet = to_xlsx(&partners().cut_short_at(3)).expect("a spreadsheet");
    assert_eq!(&sheet[..2], b"PK");
}

#[test]
fn a_spreadsheet_is_a_real_one() {
    let bytes = to_xlsx(&partners()).expect("a spreadsheet");
    // A zip file, which is what an xlsx is. A comma-separated file with the
    // wrong name would open as nonsense.
    assert_eq!(&bytes[..2], b"PK", "not a zip, so not a spreadsheet");
    assert!(bytes.len() > 1000, "suspiciously small: {}", bytes.len());
}

/// A spreadsheet that stops in the middle is refused by the zip reader
/// rather than panicking out of it.
#[test]
fn a_truncated_spreadsheet_is_refused_rather_than_panicking() {
    let bytes = to_xlsx(&partners()).expect("a spreadsheet");
    let half = bytes[..bytes.len() / 2].to_vec();
    let opened = std::panic::catch_unwind(|| zip::ZipArchive::new(std::io::Cursor::new(half)));
    let refused = opened.expect("a truncated spreadsheet must not panic");
    assert!(
        refused.is_err(),
        "a spreadsheet that stops in the middle was read as a zip"
    );
}

/// Several tables are one spreadsheet, a sheet each, and two of one
/// name are told apart (spec 038).
#[test]
fn several_tables_are_one_spreadsheet_a_sheet_each() {
    let bytes = to_workbook(&[partners(), partners(), samples_for_a_sheet()]).expect("a workbook");
    assert_eq!(&bytes[..2], b"PK");
    // The sheets' names are in the workbook's own list of them.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    let mut book = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("xl/workbook.xml").expect("the workbook"),
        &mut book,
    )
    .expect("text");
    for name in [
        "name=\"Cariler\"",
        "name=\"Cariler (2)\"",
        "name=\"Labels\"",
    ] {
        assert!(book.contains(name), "{name}: {book}");
    }
}

fn samples_for_a_sheet() -> Table {
    let mut table = samples();
    table.title = "Labels".into();
    table
}

#[test]
fn a_sheet_name_excel_would_refuse_is_made_acceptable() {
    assert_eq!(sheet_name("Cariler"), "Cariler");
    assert_eq!(sheet_name("2026/09 [taslak]"), "202609 taslak");
    assert_eq!(sheet_name(""), "Sheet1");
    assert_eq!(sheet_name(&"x".repeat(50)).chars().count(), 31);
}

#[test]
fn a_shape_nobody_offers_is_refused() {
    assert_eq!("pdf".parse::<Shape>().expect("a shape"), Shape::Pdf);
    let err = "docx".parse::<Shape>().expect_err("not offered");
    assert_eq!(err.code, "report.unknown_shape");
}

#[test]
fn a_pdf_is_a_pdf() {
    let bytes = to_pdf(&partners()).expect("a printed page");
    assert_eq!(&bytes[..5], b"%PDF-", "not a pdf at all");
    assert!(bytes.len() > 1000, "suspiciously small: {}", bytes.len());
    assert_fonts_are_ours(&bytes);
}

/// A page holds nothing a viewer could take for the file itself, so that a
/// signature on it can be held against our bytes. One that never did is what
/// typst wrote, byte for byte.
#[test]
fn a_page_never_says_what_the_file_is_made_of() {
    let as_typst_wrote = |table: &Table| {
        let document = laid_out(table).expect("laid out");
        typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default()).expect("a pdf")
    };
    let finds = |pdf: &[u8]| {
        let found = xlarge_pdf_words::Rebuilt::read(pdf, 0..pdf.len());
        let count = lopdf::Document::load_mem(pdf).expect("opens").objects.len();
        (found.headings.len() - count, found.trailers.len())
    };
    let plain = to_pdf(&partners()).expect("a printed page");
    assert_eq!(plain, as_typst_wrote(&partners()));
    assert_eq!(finds(&plain), (0, 1));

    let titled = one_row("Lot 4 0 objects, trailer << /Root 1 0 R", Paper::A4);
    assert_ne!(finds(&as_typst_wrote(&titled)), (0, 1));
    let page = to_pdf(&titled).expect("a printed page");
    assert_eq!(finds(&page), (0, 1));
    // The outline says the title as it was typed.
    let read = lopdf::Document::load_mem(&page).expect("opens");
    let titles = read.objects.values().filter_map(|object| {
        let title = object.as_dict().ok()?.get(b"Title").ok()?;
        title.as_str().ok().map(<[u8]>::to_vec)
    });
    assert!(
        titles
            .into_iter()
            .any(|title| title == titled.title.as_bytes())
    );
    assert_fonts_are_ours(&page);
}

/// Eight by eight points in grey, turned, with a colour profile and a comment.
fn jpeg(comment: &str) -> Vec<u8> {
    let plain = hex::decode("ffd8ffe000104a46494600010100000100010000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffc0000b080008000801011100ffc40014000100000000000000000000000000000003ffc4001910000105000000000000000000000000000006092532a3ffda0008010100003f0024d36dd22f33ffd9").expect("digits");
    let segment = |code: u8, data: &[u8]| {
        let length = u16::try_from(data.len() + 2).expect("short").to_be_bytes();
        [&[0xff, code][..], &length, data].concat()
    };
    let turned = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    [
        &plain[..20],
        &segment(0xe1, turned),
        &segment(0xe2, b"ICC_PROFILE\0\x01\x01colours"),
        &segment(0xfe, comment.as_bytes()),
        &plain[20..],
    ]
    .concat()
}

/// A JPEG stands in the page as it is. Only one whose texts could be taken for
/// a part of the file loses them, and keeps its colours and the way up.
#[test]
fn a_picture_is_kept_as_it_is_or_loses_its_texts() {
    let page = |picture: &[u8]| {
        to_pdf(&partners().with_logo(Some(picture.to_vec()))).expect("a printed page")
    };
    let holds = |page: &[u8], part: &[u8]| page.windows(part.len()).any(|found| found == part);
    let plain = jpeg("a logo of 40 objects");
    let with_it = page(&plain);
    assert!(holds(&with_it, &plain), "the picture was written anew");

    let noisy = jpeg("1 0 obj << /Root 1 0 R >>");
    let kept = crate::pictures::without_metadata(&noisy)
        .expect("reads")
        .expect("a picture");
    let without = page(&noisy);
    assert!(holds(&without, &kept));
    assert!(!holds(&without, b"1 0 obj <<"));
    for part in [&b"ICC_PROFILE\0\x01\x01colours"[..], b"Exif\0\0MM"] {
        assert!(holds(&kept, part));
    }
    // The texts and nothing else: the comment and what says that it is one.
    let gone = "1 0 obj << /Root 1 0 R >>".len() + 4;
    assert_eq!(noisy.len() - kept.len(), gone);
    assert_eq!(page(&kept).len(), without.len());
}

/// The page embeds fonts, and every one is in `crate::fonts`' set.
fn assert_fonts_are_ours(pdf: &[u8]) {
    let embedded = crate::fonts::embedded_in(pdf).expect("lopdf opens the pdf");
    assert!(!embedded.is_empty(), "the page embeds no font at all");
    assert_eq!(
        crate::fonts::outside_the_set(pdf).expect("lopdf opens the pdf"),
        Vec::<String>::new(),
        "embedded: {embedded:?}"
    );
}

#[test]
fn a_clear_pdf_s_pages_are_counted_and_an_encrypted_one_is_refused() {
    let one = b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n%%EOF";
    assert_eq!(pdf_page_count(one).expect("one page"), 1);
    let tree = b"%PDF-1.4\n<< /Type /Pages /Count 2 >>\n";
    assert_eq!(pdf_page_count(tree).expect("a page tree"), 2);
    let pages = pdf_page_count(b"not a pdf").expect_err("not a pdf");
    assert_eq!(pages.code, "report.not_a_pdf");
    let locked = b"%PDF-1.4\n/Encrypt 5 0 R\n<< /Type /Page >>";
    let locked = pdf_page_count(locked).expect_err("encrypted");
    assert_eq!(locked.code, "report.pdf_unreadable");
    let printed = to_pdf(&partners()).expect("a printed page");
    assert_eq!(
        pdf_page_count(&printed).expect("the pages of a typeset pdf"),
        laid_out(&partners()).expect("laid out").pages().len()
    );
}

/// Extra PDFs are appended in the order they were given. Swapping them
/// swaps the pages. None leaves the page as it was.
#[test]
fn extra_pdfs_are_appended_in_order() {
    let wide = to_pdf(&one_row("EXTRAALPHA", Paper::A4)).expect("an a4 page");
    let narrow = to_pdf(&one_row("EXTRABETA", Paper::Roll)).expect("a roll");
    let plain = laid_out(&partners()).expect("the page alone");
    let empty = laid_out(&partners().with_extra_pdfs(Vec::new())).expect("nothing appended");
    assert_eq!(empty.pages().len(), plain.pages().len());
    assert_eq!(words_on(&empty), words_on(&plain));

    let appended = laid_out(&partners().with_extra_pdfs(vec![wide.clone(), narrow.clone()]))
        .expect("both appended");
    let wide_pages = pdf_page_count(&wide).expect("a4 pages");
    let narrow_pages = pdf_page_count(&narrow).expect("roll pages");
    assert_eq!(
        appended.pages().len(),
        plain.pages().len() + wide_pages + narrow_pages
    );
    let widths = pdf_image_widths(&appended);
    assert_eq!(widths.len(), wide_pages + narrow_pages);
    assert!(
        widths[0] > widths[widths.len() - 1],
        "the wider page is not first: {widths:?}"
    );

    let swapped = laid_out(&partners().with_extra_pdfs(vec![narrow, wide])).expect("swapped");
    let swapped_widths = pdf_image_widths(&swapped);
    assert!(
        swapped_widths[0] < swapped_widths[swapped_widths.len() - 1],
        "swapping the files did not swap the pages: {swapped_widths:?}"
    );
}

fn one_row(title: &str, paper: Paper) -> Table {
    Table::new(
        title,
        vec![Column::new("name", "Name")],
        vec![serde_json::json!({ "name": title })],
    )
    .with_paper(paper)
}

/// The natural width of each appended PDF page, in the order printed.
fn pdf_image_widths(document: &typst_layout::PagedDocument) -> Vec<f64> {
    fn walk(frame: &typst::layout::Frame, into: &mut Vec<f64>) {
        for (_, item) in frame.items() {
            match item {
                typst::layout::FrameItem::Group(group) => walk(&group.frame, into),
                typst::layout::FrameItem::Image(image, _, _)
                    if image.format()
                        == typst::visualize::ImageFormat::Vector(
                            typst::visualize::VectorFormat::Pdf,
                        ) =>
                {
                    into.push(image.width());
                }
                _ => {}
            }
        }
    }
    let mut widths = Vec::new();
    for page in document.pages() {
        walk(&page.frame, &mut widths);
    }
    widths
}

/// How many pictures a laid-out page drew.
fn frame_images(frame: &typst::layout::Frame) -> usize {
    frame
        .items()
        .map(|(_, item)| match item {
            typst::layout::FrameItem::Group(group) => frame_images(&group.frame),
            typst::layout::FrameItem::Image(_, _, _) => 1,
            _ => 0,
        })
        .sum()
}

fn images_on(document: &typst_layout::PagedDocument) -> usize {
    document
        .pages()
        .iter()
        .map(|page| frame_images(&page.frame))
        .sum()
}

fn frame_words(frame: &typst::layout::Frame, into: &mut String) {
    for (_, item) in frame.items() {
        match item {
            typst::layout::FrameItem::Group(group) => frame_words(&group.frame, into),
            typst::layout::FrameItem::Text(text) => {
                into.push_str(text.text.as_str());
                into.push(' ');
            }
            _ => {}
        }
    }
}

fn words_on(document: &typst_layout::PagedDocument) -> String {
    let mut words = String::new();
    for page in document.pages() {
        frame_words(&page.frame, &mut words);
    }
    words
}

/// A document's heading and closing are printed with it: a quote's number
/// and customer above its lines, what it comes to under them (spec 013).
#[test]
fn a_document_s_heading_and_closing_are_on_the_page() {
    let line = |label: &str, value: &str| Line {
        label: label.into(),
        value: value.into(),
    };
    let quote = partners()
        .with_heading(vec![
            line("Quote", "TKF-2026-0001"),
            line("Customer", "Deniz Su"),
        ])
        .with_closing(vec![
            line("Amount", "4803.34"),
            line("Total", "5730.67 TRY"),
        ]);
    let words = words_on(&laid_out(&quote).expect("a laid out page"));
    for said in ["TKF-2026-0001", "Deniz", "4803.34", "5730.67", "Total"] {
        assert!(words.contains(said), "{said} is not on the page: {words}");
    }
    let plain = words_on(&laid_out(&partners()).expect("a laid out page"));
    assert!(
        !plain.contains("TKF"),
        "a table with no heading printed one"
    );
    assert_eq!(&to_pdf(&quote).expect("a pdf")[..5], b"%PDF-");
}

/// A layout's parts are printed in its order (spec 038): a paragraph put
/// above the table is above it, the signatures carry their names, a part
/// left out is not there, and a draft says so on its face.
#[test]
fn a_layout_prints_its_parts_in_its_order() {
    let line = |label: &str, value: &str| Line {
        label: label.into(),
        value: value.into(),
    };
    let report = partners()
        .with_heading(vec![line("Quote", "TKF-2026-0001")])
        .with_blocks(vec![
            Block::Text {
                label: Some("Note".into()),
                text: "Results relate only to the items tested.\nSecond line.".into(),
            },
            Block::Table,
            Block::Lines {
                lines: vec![line("Report no", "DR-S-000001")],
            },
            Block::Signatures {
                lines: vec![line("Measured by", "Ann"), line("Approved by", "Ben")],
            },
        ]);
    let words = words_on(&laid_out(&report).expect("a laid out page"));
    let at = |said: &str| {
        words
            .find(said)
            .unwrap_or_else(|| panic!("{said} is not on the page: {words}"))
    };
    assert!(
        at("relate") < at("Globex"),
        "the paragraph is not above the table"
    );
    assert!(at("Second") > at("relate"));
    assert!(
        at("Globex") < at("DR-S-000001"),
        "the lines are not under the table"
    );
    assert!(at("DR-S-000001") < at("Ben"));
    assert!(
        !words.contains("TKF"),
        "a heading the layout left out was printed: {words}"
    );
    assert!(!words.contains("DRAFT"));

    let draft = report.with_watermark(Some("DRAFT".into()));
    let words = words_on(&laid_out(&draft).expect("a laid out page"));
    assert!(words.contains("DRAFT"), "{words}");
    assert_eq!(&to_pdf(&draft).expect("a pdf")[..5], b"%PDF-");
}

#[test]
fn what_a_slot_says_is_printed_on_the_page() {
    let plain = to_pdf(&partners()).expect("a printed page");
    let marked = to_pdf(&partners().with_marks(vec![
        "Accredited by nobody yet: a test of the line where the mark goes.".into(),
    ]))
    .expect("a printed page with a mark");
    assert_eq!(&marked[..5], b"%PDF-");
    assert!(
        marked.len() > plain.len(),
        "the mark did not reach the page: {} bytes with, {} without",
        marked.len(),
        plain.len()
    );
}

fn samples() -> Table {
    Table::new(
        "Labels",
        vec![
            Column::new("code", "Number"),
            Column::new("description", "What it is"),
            Column::new("storedAt", "Kept"),
        ],
        vec![
            serde_json::json!({ "code": "S-000001", "description": "Well water", "storedAt": "Fridge 2" }),
            // turkish-on-purpose: a label prints what the laboratory typed.
            serde_json::json!({ "code": "S-000002", "description": "Kuyu suyu, İzmir" }),
            serde_json::json!({ "code": "", "description": "No number yet" }),
        ],
    )
}

/// Fifty thousand labels is the audit's size: the QR
/// codes and the layout take seconds, and those seconds must not be spent
/// on the one thread that answers the rest of the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn fifty_thousand_labels_are_drawn_off_the_async_worker() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    let longest = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let pulsing = {
        let longest = longest.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut last = std::time::Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let gap = u64::try_from(last.elapsed().as_millis()).unwrap_or(u64::MAX);
                longest.fetch_max(gap, Ordering::Relaxed);
                last = std::time::Instant::now();
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
    };
    let rows: Vec<serde_json::Value> = (0..50_000)
        .map(|n| {
            serde_json::json!({
                "code": format!("L-{n:06}"),
                "description": format!("Label {n}"),
            })
        })
        .collect();
    let table = Table::new(
        "Labels",
        vec![
            Column::new("code", "Number"),
            Column::new("description", "What it is"),
        ],
        rows,
    );
    let drawing = tokio::spawn(async move {
        off_worker_within(crate::db::TEST_BUDGET, move || to_labels(&table)).await
    });
    let bytes = drawing
        .await
        .expect("the drawing task")
        .expect("fifty thousand labels");
    // One more tick after the drawing, so a blocking one is seen.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let gap = longest.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    pulsing.await.expect("the pulse");
    assert_eq!(&bytes[..5], b"%PDF-");
    assert!(
        gap < 5_000,
        "the drawing held the one async worker for {gap} ms without a tick"
    );
}

/// A drawing that runs past its deadline is answered, not waited for.
#[tokio::test]
async fn a_drawing_past_its_deadline_is_refused() {
    let refused = off_worker_within(std::time::Duration::from_secs(1), || {
        std::thread::sleep(std::time::Duration::from_millis(1_200));
        Ok(vec![b'x'])
    })
    .await
    .expect_err("a drawing past its deadline");
    assert_eq!(refused.code, "report.render_too_long");
    assert_eq!(refused.status, 503);
}

/// The export route's own door to a drawing is the one that leaves the
/// async workers.
#[tokio::test]
async fn a_table_is_drawn_through_the_off_worker_door() {
    let bytes = render_off_worker(partners(), Shape::Pdf)
        .await
        .expect("a printed page");
    assert_eq!(&bytes[..5], b"%PDF-");
}

#[test]
fn a_label_is_one_sticker_per_row() {
    let laid_out = labels(&samples()).expect("labels");
    assert_eq!(
        laid_out.pages().len(),
        3,
        "one label per row, no more and no fewer"
    );
    let bytes = to_labels(&samples()).expect("labels as a pdf");
    assert_eq!(&bytes[..5], b"%PDF-", "not a pdf at all");
    assert_fonts_are_ours(&bytes);
    assert_eq!("label".parse::<Shape>().expect("a shape"), Shape::Label);
    assert_eq!(Shape::Label.extension(), "pdf");
    assert_eq!(Shape::Label.content_type(), "application/pdf");
}

#[test]
fn a_label_carries_its_first_column_as_a_qr_code() {
    let svg = String::from_utf8(qr_svg("S-000001").expect("a qr code")).expect("text");
    assert!(svg.contains("<svg"), "not an svg: {svg}");
    // A QR code of other text draws other squares.
    let other = String::from_utf8(qr_svg("S-000002").expect("a qr code")).expect("text");
    assert_ne!(svg, other);
    // And more than a QR code can hold is refused by name, not typeset
    // into something no scanner reads.
    let too_long = "x".repeat(5000);
    assert_eq!(
        qr_svg(&too_long).expect_err("too long").code,
        "report.label_too_long"
    );
}

/// A payment code is drawn on the page, and its label is printed. The
/// payload itself stays in the picture: this checks the picture is there,
/// and the invoice's own test reads the text back.
#[test]
fn a_payment_code_is_drawn_under_the_totals() {
    let payload = "BCD\n002\n1\nSCT\n\nAcme\nDE89370400440532013000\nEUR1.00\n\n\nN-1";
    let page = partners().with_qr(payload, Some("Pay by SEPA transfer".into()));
    let laid = laid_out(&page).expect("a page");
    assert_eq!(images_on(&laid), 1);
    assert!(words_on(&laid).contains("Pay by SEPA transfer"));
    let plain = laid_out(&partners()).expect("no code");
    assert_eq!(images_on(&plain), 0);
    let bytes = to_pdf(&page).expect("a pdf");
    assert_eq!(&bytes[..5], b"%PDF-");
}

#[test]
fn a_payment_code_can_stand_alone_without_table_columns() {
    let page = Table::new("Invoice", vec![], vec![]).with_qr("pay", Some("Pay by QR code".into()));
    let laid = laid_out(&page).expect("a page without a table");
    assert_eq!(images_on(&laid), 1);
    assert!(words_on(&laid).contains("Pay by QR code"));
}

/// A counter receipt is the same page at two widths (spec 088): A4, and an
/// 80 mm roll. Both carry the sale's number and its totals.
#[test]
fn a_receipt_prints_at_eighty_millimetres_and_on_a4() {
    let line = |label: &str, value: &str| Line {
        label: label.into(),
        value: value.into(),
    };
    let receipt = Table::new(
        "Receipt",
        vec![
            Column::new("name", "Product"),
            Column::new("qty", "Quantity").numeric(),
            Column::new("gross", "Total").numeric(),
        ],
        vec![serde_json::json!({
            "name": "Filter paper",
            "qty": "3",
            "gross": "360.00",
        })],
    )
    .with_heading(vec![line("Number", "SAT-2026-0001")])
    .with_closing(vec![
        line("Before VAT", "300.00"),
        line("VAT", "20% 60.00"),
        line("Total", "360.00 TRY"),
    ]);
    let roll_table = receipt.clone().with_paper(Paper::Roll);
    let a4 = laid_out(&receipt).expect("an A4 page");
    let roll = laid_out(&roll_table).expect("a roll");
    let size = |document: &typst_layout::PagedDocument| {
        let page = &document.pages()[0];
        let frame = page.frame.size();
        (frame.x.to_mm(), frame.y.to_mm())
    };
    let (a4_w, a4_h) = size(&a4);
    let (roll_w, roll_h) = size(&roll);
    assert!(
        (a4_w - 210.0).abs() < 0.5 && (a4_h - 297.0).abs() < 0.5,
        "A4 is 210 × 297 mm, got {a4_w:.1} × {a4_h:.1}"
    );
    assert!(
        (roll_w - 80.0).abs() < 0.5,
        "the roll is 80 mm wide, got {roll_w:.1}"
    );
    assert!(
        roll_h < a4_h,
        "a short sale does not fill an A4 page: roll {roll_h:.1} mm, A4 {a4_h:.1} mm"
    );
    for (name, document) in [("A4", &a4), ("roll", &roll)] {
        let words = words_on(document);
        assert!(
            words.contains("SAT-2026-0001"),
            "{name} left the number off: {words}"
        );
        assert!(
            words.contains("360.00"),
            "{name} left the total off: {words}"
        );
    }
    assert_eq!(&to_pdf(&receipt).expect("an A4 pdf")[..5], b"%PDF-");
    assert_eq!(&to_pdf(&roll_table).expect("a roll pdf")[..5], b"%PDF-");
    assert_eq!("roll".parse::<Paper>().expect("a paper"), Paper::Roll);
    assert_eq!(
        "poster".parse::<Paper>().expect_err("not a paper").code,
        "report.unknown_paper"
    );
}

/// Every CSV writer in the workspace defuses a cell a spreadsheet would run.
/// A new writer that forgets is found here, rather than in the mail of whoever
/// opened the file.
#[test]
fn every_csv_writer_defuses_a_formula() {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the source tree") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let mut writers = 0;
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let mut from = 0;
        while let Some(at) = text[from..].find("csv::Writer") {
            let at = from + at;
            // One writer belongs to one function. Take the whole of it: from
            // its own `fn` to the `}` that closes it at the start of a line.
            let begin = [
                "\nfn ",
                "\npub fn ",
                "\nasync fn ",
                "\npub async fn ",
                "\npub(crate) fn ",
                "\npub(super) fn ",
            ]
            .iter()
            .filter_map(|marker| text[..at].rfind(marker).map(|found| found + 1))
            .max()
            .unwrap_or(0);
            let end = text[at..]
                .find("\n}")
                .map_or(text.len(), |found| at + found + 2);
            let function = &text[begin..end];
            let name = function.lines().next().unwrap_or("a writer");
            assert!(
                function.contains("defused"),
                "{}: {name} writes a CSV without defusing a formula",
                path.display()
            );
            writers += 1;
            from = at + "csv::Writer".len();
        }
    }
    assert!(
        writers > 0,
        "no CSV writer found; the scan looked in the wrong place"
    );
}

#[test]
fn the_payment_code_stays_with_the_last_line_at_the_page_boundary() {
    let lines = |count: usize| {
        Table::new(
            "Invoice",
            vec![Column::new("item", "Item")],
            (1..=count)
                .map(|i| serde_json::json!({"item":format!("Line-{i}")}))
                .collect(),
        )
    };
    // With the bundled fonts, 43 single-line rows fill an A4 page.
    for (n, pages) in [(42, 1), (43, 1), (44, 2)] {
        let plain = laid_out(&lines(n)).unwrap();
        assert_eq!(plain.pages().len(), pages, "{n} rows");
        let invoice = lines(n).with_qr("pay", Some("Transfer".into()));
        let paid = laid_out(&invoice).unwrap();
        assert_eq!(paid.pages().len(), 2);
        assert_eq!(images_on(&paid), 1);
        let last = &paid.pages()[1].frame;
        assert_eq!(frame_images(last), 1);
        let mut text = String::new();
        frame_words(last, &mut text);
        assert!(
            text.contains("Transfer") && text.contains(&format!("Line-{n}")),
            "{n} rows: {text}"
        );
    }
}

/// What stands inside the margins of a page: the words, and how many pictures.
/// A part taller than its page is laid out in full and runs off the paper, so
/// what the page was given says nothing; only where each thing stands does.
fn inside_the_margins(page: &typst::layout::Frame) -> (Vec<String>, usize) {
    use typst::layout::{Abs, Frame, FrameItem, Point};
    fn walk(frame: &Frame, from: Point, end: Point, words: &mut Vec<String>, pictures: &mut usize) {
        for (at, item) in frame.items() {
            let at = from + *at;
            match item {
                FrameItem::Group(group) => walk(&group.frame, at, end, words, pictures),
                FrameItem::Text(text) if at.y <= end.y && at.x + text.width() <= end.x => {
                    words.extend(text.text.split_whitespace().map(str::to_owned));
                }
                FrameItem::Image(_, size, _) if at.y + size.y <= end.y => *pictures += 1,
                _ => {}
            }
        }
    }
    let margin = Abs::cm(2.0) - Abs::pt(0.01);
    let end = Point::new(page.width() - margin, page.height() - margin);
    let (mut words, mut pictures) = (Vec::new(), 0);
    walk(page, Point::zero(), end, &mut words, &mut pictures);
    (words, pictures)
}

/// The page of the last of these words and the page of the code, once every
/// word and the one code were found on the paper exactly once.
fn printed_once(table: &Table, expected: &[String], what: &str) -> (usize, usize) {
    let pages: Vec<_> = laid_out(table)
        .expect("a laid out page")
        .pages()
        .iter()
        .map(|page| inside_the_margins(&page.frame))
        .collect();
    let mut found = std::collections::HashMap::<&str, Vec<usize>>::new();
    for (number, (words, _)) in pages.iter().enumerate() {
        for word in words {
            found.entry(word).or_default().push(number);
        }
    }
    let wrong: Vec<_> = expected
        .iter()
        .filter(|word| found.get(word.as_str()).map(Vec::len) != Some(1))
        .collect();
    assert!(wrong.is_empty(), "{what}: lost or doubled {wrong:?}");
    let codes: Vec<usize> = pages.iter().map(|(_, pictures)| *pictures).collect();
    assert_eq!(codes.iter().sum::<usize>(), 1, "{what}: codes {codes:?}");
    let last = expected.last().expect("a word");
    (
        found[last.as_str()][0],
        codes.iter().position(|count| *count == 1).expect("a code"),
    )
}

/// An invoice of these rows, one word each, that carries a payment code.
fn paid_rows(count: usize) -> (Table, Vec<String>) {
    let rows: Vec<String> = (1..=count).map(|i| format!("row{i}")).collect();
    let table = Table::new(
        "Invoice",
        vec![Column::new("item", "Item")],
        rows.iter()
            .map(|word| serde_json::json!({ "item": word }))
            .collect(),
    )
    .with_qr("pay", Some("Transfer".into()));
    (table, rows)
}

#[test]
fn a_long_closing_text_and_its_payment_code_all_reach_the_paper() {
    // Up to the two thousand characters a document's own words may have.
    for (lines, filler) in (1..=80)
        .map(|lines| (lines, "due in thirty days"))
        .chain([(60, "payable within thirty day"), (80, "due in thirty d")])
    {
        let (invoice, mut words) = paid_rows(3);
        let said: Vec<String> = (1..=lines).map(|i| format!("line{i}")).collect();
        let text: Vec<String> = said.iter().map(|word| format!("{word} {filler}")).collect();
        words.extend(said);
        let invoice = invoice.with_blocks(vec![
            Block::Table,
            Block::Text {
                label: Some("Terms".into()),
                text: text.join("\n"),
            },
        ]);
        let (last, code) = printed_once(&invoice, &words, &format!("{lines} lines"));
        // Fifty lines and the code fit on one page, so they are not parted.
        assert!(
            last == code || (lines > 50 && code == last + 1),
            "{lines} lines: the text ends on page {last}, the code is on page {code}"
        );
    }
}

#[test]
fn a_tall_last_row_and_its_payment_code_all_reach_the_paper() {
    let columns = || {
        vec![
            Column::new("item", "Item"),
            Column::new("note", "Note"),
            Column::new("place", "Place"),
            Column::new("amount", "Amount").numeric(),
        ]
    };
    // A hundred words here and the code fill a page; three hundred words, of
    // 3491 characters, are taller than one by themselves.
    for count in (20..100).step_by(20).chain(100..=120).chain([200, 300]) {
        let words: Vec<String> = (1..=count).map(|i| format!("w{i:03}abcdef")).collect();
        let mut note = words.join(" ");
        if count == 300 {
            note.push_str(&" x".repeat((3491 - note.len()) / 2));
        }
        let row = |note: &str| serde_json::json!({"item":"Water","note":note,"place":"Well","amount":"1250.50"});
        let invoice = Table::new(
            "Invoice",
            columns(),
            vec![row("short"), row("short"), row(&note)],
        )
        .with_qr("pay", Some("Transfer".into()));
        let (last, code) = printed_once(&invoice, &words, &format!("{count} words"));
        assert!(
            last == code || (count > 100 && code == last + 1),
            "{count} words: the row ends on page {last}, the code is on page {code}"
        );
    }
}

/// One run of letters on the paper: where it starts and ends, where it stands,
/// and how big it is.
#[derive(Debug, Clone)]
struct Stood {
    page: usize,
    left: f64,
    right: f64,
    base: f64,
    size: f64,
    text: String,
}

/// Every run of letters on the paper, once none was found outside the margins
/// or over another. A space at the end of a line may stand where it likes.
fn all_on_paper(table: &Table, what: &str) -> Vec<Stood> {
    use typst::layout::{Frame, FrameItem, Point};
    fn walk(frame: &Frame, from: Point, page: usize, into: &mut Vec<Stood>) {
        for (at, item) in frame.items() {
            let at = from + *at;
            match item {
                FrameItem::Group(group) => walk(&group.frame, at, page, into),
                FrameItem::Text(run) => {
                    let said = run.text.trim_end().len();
                    let width: f64 = run
                        .glyphs
                        .iter()
                        .filter(|glyph| usize::from(glyph.range.start) < said)
                        .map(|glyph| glyph.x_advance.at(run.size).to_pt())
                        .sum();
                    if said > 0 {
                        into.push(Stood {
                            page,
                            left: at.x.to_pt(),
                            right: at.x.to_pt() + width,
                            base: at.y.to_pt(),
                            size: run.size.to_pt(),
                            text: run.text[..said].to_owned(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    let margin = match table.paper {
        Paper::A4 => 20.0,
        Paper::Roll => 3.0,
    } * 72.0
        / 25.4;
    let document = laid_out(table).expect("a laid out page");
    let mut all = Vec::new();
    for (number, page) in document.pages().iter().enumerate() {
        let from = all.len();
        walk(&page.frame, Point::zero(), number, &mut all);
        let (width, height) = (page.frame.width().to_pt(), page.frame.height().to_pt());
        for (at, one) in all.iter().enumerate().skip(from) {
            assert!(
                one.left >= margin - 0.1 && one.right <= width - margin + 0.1 && one.base < height,
                "{what}: off the paper: {one:?}"
            );
            for other in &all[from..at] {
                assert!(
                    (one.base - other.base).abs() >= 0.7 * one.size.min(other.size)
                        || one.left >= other.right - 0.05
                        || other.left >= one.right - 0.05,
                    "{what}: {one:?} lies over {other:?}"
                );
            }
        }
    }
    all
}

/// A receipt or an invoice of one line: its words, and as many figures.
fn figured(paper: Paper, words: &[&str], figures: &[&str]) -> Table {
    let labels = ["Net", "Tax", "Total", "Paid", "Still to be paid"];
    let mut columns: Vec<Column> = Vec::new();
    let mut row = serde_json::Map::new();
    for (at, word) in words.iter().enumerate() {
        columns.push(Column::new(format!("w{at}"), "Item"));
        row.insert(format!("w{at}"), serde_json::json!(word));
    }
    for (at, figure) in figures.iter().enumerate() {
        columns.push(Column::new(format!("f{at}"), labels[at]).numeric());
        row.insert(format!("f{at}"), serde_json::json!(figure));
    }
    Table::new("Receipt", columns, vec![serde_json::Value::Object(row)]).with_paper(paper)
}

#[test]
fn a_figure_is_never_cut_and_never_lies_over_another() {
    for paper in [Paper::A4, Paper::Roll] {
        for count in 1..=5 {
            for digits in [4, 12, 20, 26, 34, 48] {
                for words in [&[][..], &["Filter paper"], &["Filter paper", "Shelf"]] {
                    // Each figure its own, so one printed for another is seen.
                    let figures: Vec<String> = (1..=count)
                        .map(|at| {
                            format!("{at}{}.00", "2345678901".repeat(5).split_at(digits - 1).0)
                        })
                        .collect();
                    let given: Vec<&str> = figures.iter().map(String::as_str).collect();
                    let table = figured(paper, words, &given).with_closing(vec![Line {
                        label: "The whole amount to be paid by the day named above".into(),
                        value: format!("7{}", figures[0]),
                    }]);
                    let what = format!("{paper:?}, {count} figures of {digits}, {words:?}");
                    let stood = all_on_paper(&table, &what);
                    for figure in figures.iter().chain([&format!("7{}", figures[0])]) {
                        let found: Vec<_> =
                            stood.iter().filter(|run| run.text == *figure).collect();
                        assert_eq!(found.len(), 1, "{what}: {figure} in {stood:?}");
                        assert!(found[0].size >= 6.0, "{what}: too small to read");
                    }
                }
            }
        }
    }
}

#[test]
fn figures_get_smaller_then_stand_under_their_words_then_one_to_a_line() {
    let of = |digits: usize| format!("{}.00", "1234567890".repeat(6).split_at(digits).0);
    let stood = |digits: usize| {
        let (net, tax) = (of(digits), of(digits).replacen('1', "9", 1));
        let table = figured(Paper::Roll, &["Filter"], &[&net, &tax]);
        let all = all_on_paper(&table, &format!("{digits} digits"));
        let one = |text: &str| {
            all.iter()
                .find(|run| run.text == text)
                .cloned()
                .expect("a run")
        };
        (one("Filter"), one(&net), one(&tax))
    };
    let (word, net, tax) = stood(12);
    assert_eq!((word.base, net.base, net.size), (net.base, tax.base, 7.0));
    let (word, net, tax) = stood(28);
    assert_eq!((word.base, net.base), (net.base, tax.base));
    assert!((6.0..7.0).contains(&net.size), "{net:?}");
    let (word, net, tax) = stood(32);
    assert!(
        word.base < net.base && net.base == tax.base,
        "{net:?} {tax:?}"
    );
    let (word, net, tax) = stood(48);
    assert!(
        word.base < net.base && net.base < tax.base,
        "{net:?} {tax:?}"
    );
    assert_eq!(net.size, 7.0);
}

#[test]
fn a_word_with_no_space_in_it_breaks_inside_its_own_column() {
    let long = format!("{}END", "W".repeat(140));
    let line = |label: &str, value: &str| Line {
        label: label.into(),
        value: value.into(),
    };
    for paper in [Paper::A4, Paper::Roll] {
        let columns = vec![
            Column::new("item", "Item"),
            Column::new("note", "Note"),
            Column::new("place", "Place"),
            Column::new("amount", "Amount").numeric(),
        ];
        let row = |note: &str, place: &str, amount: &str| serde_json::json!({"item":"Water","note":note,"place":place,"amount":amount});
        let rows = vec![row("short", "Hall", "10.00"), row(&long, "Well", "1250.50")];
        let table = Table::new(format!("Invoice {long}"), columns, rows)
            .with_paper(paper)
            .with_marks(vec![long.clone()])
            .with_footer(long.clone())
            .with_qr("pay", Some(long.clone()))
            .with_blocks(vec![
                Block::Lines {
                    lines: vec![line("Customer", &long), line(&long, "a customer")],
                },
                Block::Table,
                Block::Totals {
                    lines: vec![line("Total", "1260.50"), line(&long, "0.00")],
                },
                Block::Text {
                    label: Some(long.clone()),
                    text: format!("Thanks {long} again\n{long}"),
                },
                Block::Signatures {
                    lines: vec![line("Prepared by", &long), line(&long, "A. Person")],
                },
            ]);
        let stood = all_on_paper(&table, &format!("{paper:?}"));
        let pages = stood.last().map_or(0, |run| run.page) + 1;
        let said: String = stood.iter().map(|run| run.text.as_str()).collect();
        // Twelve in the document, and the footer's on each page.
        assert_eq!(said.matches("END").count(), 12 + pages, "{paper:?}: {said}");
        let letters = said.matches('W').count() - ["Water", "Water", "Well"].len();
        assert_eq!(letters, 140 * (12 + pages), "{paper:?}");
        for whole in ["Hall", "Well", "10.00", "1250.50", "1260.50"] {
            assert_eq!(
                stood.iter().filter(|run| run.text == whole).count(),
                1,
                "{whole}"
            );
        }
    }
}

#[test]
fn a_word_that_fits_is_not_broken_and_one_with_a_hyphen_breaks_there() {
    let columns = vec![Column::new("a", "A"), Column::new("b", "B")];
    let note = "a donaudampfschiff goes by a-very-long-address-with-many-hyphens-in-it-and-more@example.com";
    let table = Table::new(
        "Words",
        columns,
        vec![serde_json::json!({"a": note, "b": "x"})],
    )
    .with_paper(Paper::Roll);
    let stood = all_on_paper(&table, "words");
    assert!(
        stood
            .iter()
            .any(|run| run.text.contains("donaudampfschiff"))
    );
    assert!(stood.iter().any(|run| run.text.ends_with('-')), "{stood:?}");
}

#[test]
fn a_long_line_at_the_bottom_of_a_roll_is_all_on_the_paper() {
    let footer = "A company with a very long name for its trade and industry, limited · 2026-12-28 18:40 · printed at the counter by hand";
    let table = figured(Paper::Roll, &["Filter"], &["1.00"]);
    let short = laid_out(&table.clone().with_footer("Thanks")).unwrap();
    let long = laid_out(&table.clone().with_footer(footer)).unwrap();
    let height = |it: &typst_layout::PagedDocument| it.pages()[0].frame.height().to_pt();
    assert!(height(&long) > height(&short) + 6.0);
    assert_eq!(long.pages().len(), 1);
    let stood = all_on_paper(&table.with_footer(footer), "a long footer");
    let said: Vec<&str> = stood.iter().flat_map(|run| run.text.split(' ')).collect();
    assert!(
        footer.split(' ').all(|word| said.contains(&word)),
        "{said:?}"
    );
}

#[test]
fn short_rows_keep_their_payment_code_beside_what_stands_before_it() {
    for count in [1, 42, 43, 44, 200] {
        let (invoice, rows) = paid_rows(count);
        let (last, code) = printed_once(&invoice, &rows, &format!("{count} rows"));
        assert_eq!(last, code, "{count} rows");

        let mut words = rows;
        words.push("total9".into());
        let invoice = invoice.with_closing(vec![Line {
            label: "Total".into(),
            value: "total9".into(),
        }]);
        let (last, code) = printed_once(&invoice, &words, &format!("{count} rows and a total"));
        assert_eq!(last, code, "{count} rows and a total");
    }
}

/// The rows of a long invoice, with a column of words and two of figures.
fn long_invoice(count: usize) -> Table {
    Table::new(
        "Invoice",
        vec![
            Column::new("item", "Item"),
            Column::new("net", "Net").numeric(),
            Column::new("total", "Total").numeric(),
        ],
        (1..=count)
            .map(|i| serde_json::json!({ "item": format!("row{i}"), "net": "10.00", "total": "12.00" }))
            .collect(),
    )
}

#[test]
fn a_foot_of_several_lines_is_whole_on_every_page_with_its_number() {
    // A4 is 841.9 points high, and a printer leaves the last 4 mm blank.
    let lowest = 841.89 - 4.0 * 72.0 / 25.4 + 0.1;
    for lines in [2, 5, 9] {
        let facts: Vec<String> = (1..=lines)
            .map(|i| format!("fact{i} of the company"))
            .collect();
        let what = format!("a foot of {lines} lines");
        let stood = all_on_paper(&long_invoice(100).with_footer(facts.join("\n")), &what);
        let pages = stood.iter().map(|run| run.page).max().unwrap() + 1;
        assert!(pages > 1, "{what}: one page");
        for page in 0..pages {
            let here: Vec<&Stood> = stood.iter().filter(|run| run.page == page).collect();
            let said: String = here.iter().map(|run| format!("{} ", run.text)).collect();
            for fact in (1..=lines).map(|i| format!("fact{i} ")) {
                assert!(
                    said.contains(&fact),
                    "{what}, page {page}: no {fact}: {said}"
                );
            }
            let number = format!("{} / {pages}", page + 1);
            assert!(
                said.contains(&number),
                "{what}, page {page}: no {number}: {said}"
            );
            assert!(
                here.iter().all(|run| run.base <= lowest),
                "{what}: too low: {here:?}"
            );
        }
        let rows = stood
            .iter()
            .filter(|run| run.text.starts_with("row"))
            .count();
        assert_eq!(rows, 100, "{what}");
    }
}

#[test]
fn a_foot_too_tall_for_a_foot_is_begun_on_every_page_and_printed_whole_once() {
    let lowest = 841.89 - 4.0 * 72.0 / 25.4 + 0.1;
    let lines = |count: usize| -> String {
        let facts: Vec<String> = (1..=count)
            .map(|i| format!("fact{i} of the company"))
            .collect();
        facts.join("\n")
    };
    let words = |count: usize| -> String {
        let facts: Vec<String> = (1..=count).map(|i| format!("fact{i} said")).collect();
        facts.join(" ")
    };
    for (what, foot, facts, rows) in [
        ("40 lines, 3 rows", lines(40), 40, 3),
        ("40 lines, 100 rows", lines(40), 40, 100),
        ("250 lines, 3 rows", lines(250), 250, 3),
        ("one paragraph, 3 rows", words(900), 900, 3),
    ] {
        let stood = all_on_paper(&long_invoice(rows).with_footer(foot), what);
        let pages = stood.iter().map(|run| run.page).max().unwrap() + 1;
        let said = |page: Option<usize>| -> String {
            stood
                .iter()
                .filter(|run| page.is_none_or(|page| run.page == page))
                .map(|run| format!("{} ", run.text))
                .collect()
        };
        for page in 0..pages {
            let here = said(Some(page));
            assert!(here.contains("fact1 "), "{what}, page {page}: {here}");
            let number = format!("{} / {pages}", page + 1);
            assert!(
                here.contains(&number),
                "{what}, page {page}: no {number}: {here}"
            );
        }
        assert!(
            stood.iter().all(|run| run.base <= lowest),
            "{what}: too low"
        );
        let all = said(None);
        for fact in 1..=facts {
            assert!(all.contains(&format!("fact{fact} ")), "{what}: no {fact}");
        }
        assert_eq!(all.matches(&format!("fact{facts} ")).count(), 1, "{what}");
        let printed = stood
            .iter()
            .filter(|run| run.text.starts_with("row"))
            .count();
        assert_eq!(printed, rows, "{what}");
    }
}

#[test]
fn an_ordinary_foot_moves_nothing_on_the_page() {
    let body = |footer: &str| -> Vec<(usize, f64, f64, String)> {
        all_on_paper(&long_invoice(100).with_footer(footer), footer)
            .into_iter()
            .filter(|run| run.size > 8.5)
            .map(|run| (run.page, run.left, run.base, run.text))
            .collect()
    };
    let bare = body("");
    assert_eq!(bare, body("The company"));
    assert_eq!(bare, body("The company\nits address"));
    assert_eq!(bare, body("The company\nits address\nits number"));
}

#[test]
fn the_columns_titles_stand_on_every_page_of_a_long_table() {
    for (count, many) in [(3, false), (200, true)] {
        let stood = all_on_paper(&long_invoice(count), &format!("{count} rows"));
        let pages = stood.iter().map(|run| run.page).max().unwrap() + 1;
        assert_eq!(pages > 1, many, "{count} rows on {pages} pages");
        for page in 0..pages {
            for title in ["Item", "Net", "Total"] {
                let times = stood
                    .iter()
                    .filter(|run| run.page == page && run.text == title)
                    .count();
                assert_eq!(times, 1, "{count} rows, page {page}: {title}");
            }
        }
    }
}
