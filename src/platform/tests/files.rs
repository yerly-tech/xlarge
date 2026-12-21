//! Files: the same promises whichever store is behind them.

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity;
use xlarge_platform::page::Page;
use xlarge_platform::test_support::deadline;

async fn ready() -> Result<(Handle, TenantId)> {
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    identity::migrate(&handle).await?;
    Ok((handle, tenant))
}

fn a_report(bytes: &str) -> NewAttachment<'static> {
    NewAttachment {
        name: "report.pdf",
        content_type: "application/pdf",
        bytes: bytes.as_bytes().to_vec(),
        about: Some("partner:one".into()),
        retention: Retention::Ordinary,
    }
}

/// Both stores, so that nothing works in development and fails in production.
/// A bucket is not reachable from a test, so the S3 code path is exercised by
/// the in-memory store the same crate provides; what is proven here is this
/// module's own behaviour, and it is proven identically on both.
fn stores() -> Vec<(&'static str, Store)> {
    let folder =
        std::env::temp_dir().join(format!("xlarge-files-{}", xlarge_platform::ids::new_id()));
    vec![
        (
            "a folder on this machine",
            Store::folder(folder).expect("a folder"),
        ),
        ("a store with no disk at all", Store::in_memory()),
    ]
}

#[tokio::test]
async fn a_file_goes_in_and_comes_back_exactly_as_it_was() -> Result<()> {
    for (what, store) in stores() {
        let (handle, tenant) = ready().await?;
        let attached = files::attach(
            &handle,
            &store,
            &tenant,
            "somebody",
            a_report("the whole report"),
        )
        .await?;
        assert_eq!(attached.name, "report.pdf", "{what}");
        assert_eq!(attached.size, 16, "{what}");
        assert!(
            attached.key.starts_with("tenants/acme/"),
            "{what}: {}",
            attached.key
        );

        let (row, bytes) = files::read(&handle, &store, &attached.id).await?;
        assert_eq!(bytes, b"the whole report", "{what}");
        assert_eq!(row.checksum, attached.checksum, "{what}");
    }
    Ok(())
}

/// A file uploaded from a form is about nothing until the action that keeps
/// it says what it belongs to; then it is found from that record, and a
/// product may call it public (ADR 0031).
#[tokio::test]
async fn a_file_is_told_what_it_is_about_after_it_arrived() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let mut loose = a_report("a picture, say");
    loose.about = None;
    let attached = files::attach(&handle, &store, &tenant, "somebody", loose).await?;
    assert_eq!(attached.about, None);
    let told = files::set_about(&handle, &attached.id, Some("business:one")).await?;
    assert_eq!(told.about.as_deref(), Some("business:one"));
    assert_eq!(
        files::get(&handle, &attached.id).await?.about.as_deref(),
        Some("business:one")
    );
    assert_eq!(files::about(&handle, "business:one").await?.len(), 1);
    let cleared = files::set_about(&handle, &attached.id, None).await?;
    assert_eq!(cleared.about, None);
    let gone = files::set_about(&handle, "01NOSUCHFILE00000000000000", Some("business:one"))
        .await
        .expect_err("no such file");
    assert_eq!(gone.code, "files.not_found");
    Ok(())
}

#[tokio::test]
async fn a_file_that_changed_underneath_is_refused_rather_than_served() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let attached = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        a_report("the real one"),
    )
    .await?;

    // Somebody reached past the product and swapped the bytes.
    store
        .put(&attached.key, b"something else entirely".to_vec())
        .await?;

    let err = files::read(&handle, &store, &attached.id)
        .await
        .expect_err("a checksum is a promise");
    assert_eq!(err.code, "files.changed_underneath");
    Ok(())
}

#[tokio::test]
async fn the_files_of_one_tenant_are_not_the_files_of_another() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let acme = TenantId::parse("acme")?;
    let globex = TenantId::parse("globex")?;
    let one = db.tenant(&acme).await?;
    let two = db.tenant(&globex).await?;
    identity::migrate(&one).await?;
    identity::migrate(&two).await?;

    files::attach(&one, &store, &acme, "somebody", a_report("ours")).await?;
    files::attach(&two, &store, &globex, "somebody", a_report("theirs")).await?;

    assert_eq!(store.keys(&files::prefix_of(&acme)).await?.len(), 1);
    assert_eq!(store.keys(&files::prefix_of(&globex)).await?.len(), 1);

    // Deleting one tenant's files leaves the other's alone, which is the whole
    // reason a key begins with the tenant it belongs to.
    let removed = store.delete_prefix(&files::prefix_of(&acme)).await?;
    assert_eq!(removed, 1);
    assert!(store.keys(&files::prefix_of(&acme)).await?.is_empty());
    assert_eq!(store.keys(&files::prefix_of(&globex)).await?.len(), 1);
    Ok(())
}

/// A row that points outside its workspace — the way one could arrive in a
/// restored takeout — reaches nothing: reading and removing both check the key
/// against the only folder this workspace owns.
#[tokio::test]
async fn an_attachment_pointing_outside_its_workspace_is_refused_by_read_and_remove() -> Result<()>
{
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let secret = b"the regulated certificate".to_vec();
    store.put("tenants/victim/cert-01", secret.clone()).await?;

    let stolen = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        a_report("the regulated certificate"),
    )
    .await?;
    // The row is edited after it was written, which is what a takeout can do.
    handle
        .conn()
        .query("UPDATE type::record('attachment', $id) SET key = 'tenants/victim/cert-01'")
        .bind(("id", stolen.id.clone()))
        .await?
        .check()?;

    let err = files::remove(&handle, &store, &stolen.id)
        .await
        .expect_err("another workspace's file was removed");
    assert_eq!(err.code, "files.not_yours");
    assert_eq!(store.get("tenants/victim/cert-01").await?, secret);

    let err = files::read(&handle, &store, &stolen.id)
        .await
        .expect_err("another workspace's file was read");
    assert_eq!(err.code, "files.not_yours");
    Ok(())
}

#[tokio::test]
async fn an_export_carries_the_bytes_and_not_only_the_rows() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    files::attach(&handle, &store, &tenant, "somebody", a_report("page one")).await?;
    files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            name: "photo.jpg",
            content_type: "image/jpeg",
            bytes: b"not really a photo".to_vec(),
            about: None,
            retention: Retention::Scratch,
        },
    )
    .await?;

    let taken = files::export(&handle, &store).await?;
    assert_eq!(
        taken.len(),
        2,
        "a takeout without the files is not a takeout"
    );
    let names: Vec<&str> = taken.iter().map(|(row, _)| row.name.as_str()).collect();
    assert!(names.contains(&"report.pdf") && names.contains(&"photo.jpg"));
    for (row, bytes) in &taken {
        assert_eq!(bytes.len() as i64, row.size);
    }
    Ok(())
}

#[tokio::test]
async fn a_file_the_law_says_to_keep_is_not_deleted_by_a_click() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let ordinary =
        files::attach(&handle, &store, &tenant, "somebody", a_report("ordinary")).await?;
    let kept = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            retention: Retention::Regulated,
            ..a_report("a signed certificate")
        },
    )
    .await?;

    files::remove(&handle, &store, &ordinary.id).await?;
    assert!(
        files::get(&handle, &ordinary.id).await.is_err(),
        "the row went too"
    );

    let err = files::remove(&handle, &store, &kept.id)
        .await
        .expect_err("keeping it is the point of the class");
    assert_eq!(err.code, "files.kept_by_law");
    assert_eq!(err.status, 403);
    files::read(&handle, &store, &kept.id).await?;
    Ok(())
}

#[tokio::test]
async fn everything_attached_to_one_record_can_be_found_from_it() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    files::attach(&handle, &store, &tenant, "somebody", a_report("one")).await?;
    files::attach(&handle, &store, &tenant, "somebody", a_report("two")).await?;
    files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            about: Some("partner:two".into()),
            ..a_report("elsewhere")
        },
    )
    .await?;

    assert_eq!(files::about(&handle, "partner:one").await?.len(), 2);
    assert_eq!(files::about(&handle, "partner:two").await?.len(), 1);
    assert!(files::about(&handle, "partner:three").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_file_nobody_wrote_is_a_refusal_rather_than_an_empty_answer() -> Result<()> {
    let store = Store::in_memory();
    let err = store
        .get("tenants/acme/nothing")
        .await
        .expect_err("no such file");
    assert_eq!(err.code, "files.not_found");
    assert_eq!(err.status, 404);

    // Deleting something that is already gone is what the caller wanted.
    store.delete("tenants/acme/nothing").await?;
    Ok(())
}

/// A folder the server may read and not write is refused when the store is
/// opened, by name, rather than at the first upload. A Docker volume made for
/// root gave a server that is not root exactly that, and it looked like a
/// working install until somebody chose a logo.
#[test]
fn a_folder_that_cannot_be_written_to_is_refused_at_the_start() {
    let root = std::env::temp_dir().join(format!("xlarge-read-only-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("a folder");
    deny_write(&root);
    // Somebody who may write anywhere (root, or an ACL this call could not
    // set) proves nothing here.
    let writable = std::fs::write(root.join("probe"), b"").is_ok();
    let opened = Store::folder(&root);
    allow_write(&root);
    let _ = std::fs::remove_dir_all(&root);
    if writable {
        return;
    }
    let refused = opened.expect_err("a folder nobody may write to was accepted");
    assert_eq!(refused.code, "files.folder_not_writable");
    assert!(refused.params.contains_key("path"), "{refused:?}");
}

/// A word document and a spreadsheet keep the words they hold, and a search
/// finds the file by them. Bytes that are not a PDF keep none.
#[tokio::test]
async fn a_spreadsheet_and_a_word_document_keep_their_words_and_a_pdf_keeps_none() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let sheet = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            name: "lunch.xlsx",
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            bytes: xlsx("Lentils", "3"),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    assert_eq!(sheet.words.as_deref(), Some("Lentils 3"));

    let letter = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            name: "note.docx",
            content_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            bytes: docx("Fish &amp; chips"),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    assert_eq!(letter.words.as_deref(), Some("Fish & chips"));

    let page = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            name: "menu.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.4\n(Lentils)\n".to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    assert_eq!(page.words, None);

    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM attachment WHERE words @@ $query")
        .bind(("query", "Lentils"))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let ids: Vec<String> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(ids, vec![sheet.id]);
    Ok(())
}

fn xlsx(word: &str, number: &str) -> Vec<u8> {
    let shared =
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><sst><si><t>{word}</t></si></sst>");
    let sheet = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet><sheetData>\
         <row><c t=\"s\"><v>0</v></c><c><v>{number}</v></c></row>\
         </sheetData></worksheet>"
    );
    zip_of(&[
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}

fn docx(inner: &str) -> Vec<u8> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
         <w:body><w:p><w:r><w:t>{inner}</w:t></w:r></w:p></w:body></w:document>"
    );
    zip_of(&[("word/document.xml", body)])
}

fn zip_of(parts: &[(&str, String)]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, body) in parts {
        zip.start_file(*name, options).expect("a zip entry");
        zip.write_all(body.as_bytes()).expect("zip bytes");
    }
    zip.finish().expect("a finished zip").into_inner()
}

#[cfg(unix)]
fn deny_write(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555)).expect("read only");
}

#[cfg(unix)]
fn allow_write(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("writable again");
}

/// Read and execute for the current user, and no write. A protected DACL so
/// the parent does not hand write back through inheritance.
#[cfg(windows)]
fn deny_write(path: &std::path::Path) {
    // FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, and not FILE_GENERIC_WRITE.
    set_user_access(path, 0x0012_0089 | 0x0012_00a0);
}

#[cfg(windows)]
fn allow_write(path: &std::path::Path) {
    // FILE_ALL_ACCESS, so the test can delete the folder it just locked.
    set_user_access(path, 0x001F_01FF);
}

#[cfg(windows)]
// unsafe_code: a folder's ACL is set through Win32 (advapi32) calls; std has no ACL API.
#[allow(unsafe_code)]
fn set_user_access(path: &std::path::Path, access: u32) {
    use std::os::windows::ffi::OsStrExt;
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    name.push(0);
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER: u32 = 1;
    const ACL_REVISION: u32 = 2;
    const SE_FILE_OBJECT: i32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process: *mut std::ffi::c_void,
            access: u32,
            token: *mut *mut std::ffi::c_void,
        ) -> i32;
        fn GetTokenInformation(
            token: *mut std::ffi::c_void,
            class: u32,
            information: *mut std::ffi::c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
        fn GetLengthSid(sid: *mut std::ffi::c_void) -> u32;
        fn InitializeAcl(acl: *mut u8, length: u32, revision: u32) -> i32;
        fn AddAccessAllowedAce(
            acl: *mut u8,
            revision: u32,
            access: u32,
            sid: *mut std::ffi::c_void,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            name: *mut u16,
            object_type: i32,
            security_info: u32,
            owner: *mut std::ffi::c_void,
            group: *mut std::ffi::c_void,
            dacl: *mut u8,
            sacl: *mut u8,
        ) -> u32;
    }
    // SAFETY: the token is closed on every path, and the SID is read from
    // `token_user` only while that buffer is still alive.
    let set = unsafe {
        let mut token: *mut std::ffi::c_void = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TOKEN_USER, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return;
        }
        let mut token_user = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TOKEN_USER,
            token_user.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return;
        }
        let sid = std::ptr::read_unaligned(token_user.as_ptr().cast::<*mut std::ffi::c_void>());
        let sid_len = GetLengthSid(sid);
        if sid_len == 0 {
            return;
        }
        let acl_len = 16u32.saturating_add(sid_len);
        let mut acl = vec![0u8; acl_len as usize];
        if InitializeAcl(acl.as_mut_ptr(), acl_len, ACL_REVISION) == 0 {
            return;
        }
        if AddAccessAllowedAce(acl.as_mut_ptr(), ACL_REVISION, access, sid) == 0 {
            return;
        }
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(set, 0, "the folder's access could not be changed");
}

/// A PDF's words are read with lopdf and found by the same search; an open
/// document's words are read from its `content.xml`.
#[tokio::test]
async fn a_pdf_and_an_open_document_keep_their_words_too() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let store = Store::in_memory();
    let files_to_keep = [
        (
            "menu.pdf",
            "application/pdf",
            pdf("Lentils and rice"),
            "Lentils and rice",
        ),
        (
            "menu.odt",
            "application/vnd.oasis.opendocument.text",
            odf("Soup & salad"),
            "Soup & salad",
        ),
        (
            "prices.ods",
            "application/vnd.oasis.opendocument.spreadsheet",
            odf("Lentils 3"),
            "Lentils 3",
        ),
    ];
    let mut found = Vec::new();
    for (name, content_type, bytes, words) in files_to_keep {
        let attached = files::attach(
            &handle,
            &store,
            &tenant,
            "somebody",
            NewAttachment {
                name,
                content_type,
                bytes,
                about: None,
                retention: Retention::Ordinary,
            },
        )
        .await?;
        assert_eq!(attached.words.as_deref(), Some(words), "{name}");
        found.push(attached.id);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM attachment WHERE words @@ 'Lentils' ORDER BY id")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let ids: Vec<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(ids, vec![found[0].clone(), found[2].clone()]);

    // The list a person searches is answered by the same index.
    let listed = files::list_page(
        &handle,
        &Page {
            query: Some("Lentils".into()),
            ..Page::default()
        },
        None,
    )
    .await?;
    assert_eq!(listed.rows.len(), 2);
    Ok(())
}

/// A hostile file is stopped by its size and by the entry limit before any
/// XML is read.
#[test]
fn a_hostile_file_is_stopped_by_its_size_and_its_entries() {
    use xlarge_platform::extract;
    assert_eq!(
        extract::words(
            "huge.pdf",
            "application/pdf",
            &vec![0; extract::MOST_BYTES + 1]
        ),
        None
    );
    // A docx whose one part is larger than an entry is left, not read.
    let big = "a".repeat(2 * 1_048_576);
    assert_eq!(
        extract::words(
            "big.docx",
            "application/octet-stream",
            &zip_of(&[("word/document.xml", big)])
        ),
        None
    );
    // Only the test allowance scales. The extractor still enforces MOST_TIME.
    let budget = deadline(extract::MOST_TIME.as_millis() as u64);
    // An ordinary file is well inside the time limit.
    let started = std::time::Instant::now();
    assert_eq!(
        extract::words("note.docx", "application/octet-stream", &docx("short")),
        Some("short".into())
    );
    assert!(started.elapsed() < budget);

    // A PDF with more pages than the cap is refused before its text is read,
    // and that refusal is inside the time limit.
    let crowded = pdf_pages(u32::try_from(extract::MOST_PDF_PAGES).expect("pages") + 1);
    let opened = lopdf::Document::load_mem(&crowded).expect("the crowded pdf opens");
    assert!(opened.get_pages().len() > extract::MOST_PDF_PAGES);
    let started = std::time::Instant::now();
    assert_eq!(
        extract::words("crowded.pdf", "application/pdf", &crowded),
        None
    );
    assert!(started.elapsed() < budget);
}

fn pdf(words: &str) -> Vec<u8> {
    pdf_pages_saying(1, words)
}

/// `count` pages, each saying `words`. Used to prove the page cap.
fn pdf_pages(count: u32) -> Vec<u8> {
    pdf_pages_saying(count, "page")
}

fn pdf_pages_saying(count: u32, words: &str) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{Document, Object, Stream, dictionary};

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let mut kids = Vec::new();
    for _ in 0..count {
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![72.into(), 720.into()]),
                Operation::new("Tj", vec![Object::string_literal(words)]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(
            dictionary! {},
            content.encode().expect("content"),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "Resources" => resources_id,
        });
        kids.push(page_id.into());
    }
    let pages = dictionary! {
        "Type" => "Pages", "Kids" => kids, "Count" => i64::from(count),
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("a pdf");
    out
}

fn odf(words: &str) -> Vec<u8> {
    let words = words.replace('&', "&amp;");
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"\
         xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\
         <office:body><office:text><text:p>{words}</text:p></office:text></office:body>\
         </office:document-content>"
    );
    zip_of(&[("content.xml", body)])
}

#[tokio::test]
async fn a_module_read_permission_is_enforced_by_the_files_action() -> Result<()> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    identity::migrate(&handle).await?;
    let store = Store::in_memory();
    identity::create_user(
        &handle,
        identity::NewUser {
            email: "reader@example.com".into(),
            name: "Reader".into(),
            role: identity::Role::Operator,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "reader@example.com", "a long enough password").await?;
    let reader = xlarge_platform::context::Ctx::open(&db, &store, "acme", &grant.token).await?;
    let owner = xlarge_platform::context::Ctx::system(&db, &store, "acme").await?;
    let attached = files::attach(&handle, &store, &tenant, "owner", a_report("held")).await?;
    files::set_read_permission(&handle, &attached.id, "inspection.retention").await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;

    let refused = registry
        .call(
            &reader,
            "files.get",
            serde_json::json!({ "id": attached.id }),
        )
        .await
        .expect_err("an ordinary files reader is not the retention role");
    assert_eq!(refused.code, "files.not_yours");
    let shown = registry
        .call(
            &owner,
            "files.get",
            serde_json::json!({ "id": attached.id }),
        )
        .await?;
    assert_eq!(shown["readPermission"], "inspection.retention");
    Ok(())
}
