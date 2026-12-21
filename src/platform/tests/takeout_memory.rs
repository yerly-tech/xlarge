//! A takeout holds one file at a time (spec 012), counted rather than
//! promised: this test binary counts every byte it allocates, and the most it
//! holds at once while a workspace with 120 MB of files is taken out and put
//! back has to stay near one file.
//!
//! Before spec 012 the whole takeout was one string, every file in it about
//! three times over: 63 MB of files peaked at 211 MB, and the nightly takeout
//! ran in 256 MiB (512 MiB since 2026-10-27). A binary of its own, because an
//! allocator is a whole program's.
//!
//! The rows have the same bound. On 2026-10-27 a takeout of about 40 MB was
//! killed at 251 MB, because the export was read whole and copied once per
//! pass. A workspace whose rows are larger than the ceiling below is taken
//! out holding less than that ceiling. The two tests share one allocator, so
//! they take a turn each: the peak is the process's, and the two would count
//! each other's bytes.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity;
use xlarge_platform::tenant::{self, NewTenant};

/// Every byte allocated and not yet freed, and the most there has been.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = HELD.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// unsafe_code: a counting allocator implements GlobalAlloc, an unsafe trait.
#[allow(unsafe_code)]
// SAFETY: every call forwards to the system allocator. `alloc` counts a
// non-null block of `layout.size()`. `dealloc` and `realloc` run only with
// a pointer and layout that `alloc` or `realloc` returned.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `layout` is the one the caller asked to allocate. The
        // system allocator's contract is this trait's.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` are the pair this allocator handed out.
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` and `layout` are the pair this allocator handed out,
        // and `new_size` is the size the caller asked to grow or shrink to.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                HELD.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        moved
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most held above what was held when it started.
fn measured() -> impl Fn() -> usize {
    let start = HELD.load(Ordering::Relaxed);
    PEAK.store(start, Ordering::Relaxed);
    move || PEAK.load(Ordering::Relaxed).saturating_sub(start)
}

const MB: usize = 1024 * 1024;
const FILE: usize = 10 * MB;
const FILES: usize = 12;
/// What a takeout may hold while it writes. It was a quarter of the 256 MiB
/// the nightly container had, and half of what the files in this test come
/// to: a takeout that held them all could not pass. The container is 512 MiB
/// since 2026-10-27, and the ceiling stays 64 MiB. The rows test uses it too:
/// the workspace's rows are larger than it, and the takeout still has to stay
/// under it.
const AT_MOST: usize = 64 * MB;

/// The two tests share the counting allocator, which has one peak for the
/// whole process. A tokio lock, so one test can wait while the other is
/// mid-export: a standard lock held across that wait is what clippy refuses.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn a_takeout_of_120_mb_of_files_holds_one_file_at_a_time() -> Result<()> {
    let _turn = ONE_AT_A_TIME.lock().await;
    let root = std::env::temp_dir().join(format!("xlarge-takeout-{}", std::process::id()));
    let store = Store::folder(root.join("files"))?;
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "big".into(),
            name: "Big".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let id = TenantId::parse("big")?;
    let handle = db.tenant(&id).await?;
    identity::migrate(&handle).await?;
    for n in 0..FILES {
        files::attach(
            &handle,
            &store,
            &id,
            "someone",
            NewAttachment {
                name: &format!("scan-{n}.pdf"),
                content_type: "application/pdf",
                bytes: vec![n as u8; FILE],
                about: None,
                retention: Retention::Regulated,
            },
        )
        .await?;
    }

    let path = root.join("big.xlarge");
    let out = measured();
    {
        let file = std::fs::File::create(&path).expect("a file to write to");
        let mut writer = std::io::BufWriter::new(file);
        assert_eq!(
            tenant::export_to(&db, &store, "big", &mut writer).await?,
            FILES
        );
        writer.flush().expect("written");
    }
    let taken_out = out();

    let back = measured();
    let open = || std::fs::File::open(&path).map(std::io::BufReader::new);
    let restored = tenant::import_from(&db, &store, "big_back", "Big", open).await?;
    let put_back = back();

    // Every file came back, and a file is still its own bytes.
    let handle = db.tenant(&restored.id()?).await?;
    let attachments = files::list(&handle).await?;
    assert_eq!(attachments.len(), FILES);
    let one = attachments
        .iter()
        .find(|a| a.name == "scan-7.pdf")
        .expect("scan 7");
    let (_, bytes) = files::read(&handle, &store, &one.id).await?;
    assert_eq!(bytes.len(), FILE);
    assert!(bytes.iter().all(|b| *b == 7));

    let _ = std::fs::remove_dir_all(&root);
    eprintln!(
        "{} MB of files: taken out holding at most {} MB, put back holding at most {} MB",
        FILE * FILES / MB,
        taken_out / MB,
        put_back / MB
    );
    assert!(
        taken_out < AT_MOST,
        "taking out held {} MB at once",
        taken_out / MB
    );
    assert!(
        put_back < AT_MOST,
        "putting back held {} MB at once",
        put_back / MB
    );
    Ok(())
}

/// One record's text. SurrealDB groups at most its export batch, 1000 records,
/// into one statement and builds that statement beside the rows. A thousand
/// records of this size is about a megabyte, and the copies of that one
/// statement stay under [`AT_MOST`]. A larger record makes that one statement
/// the thing that crosses the ceiling, which is the database building it, not
/// the takeout holding every statement. Eighty batches are more than the
/// ceiling, which is what shows they were not all held at once.
const ROW_BYTES: usize = 1024;
const ROWS_PER_INSERT: usize = 1000;
const INSERTS: usize = 80;
const MARKER: &str = "TAKEOUT-ROWS-MARKER";

#[tokio::test]
async fn a_takeout_of_rows_larger_than_the_ceiling_stays_under_it() -> Result<()> {
    let _turn = ONE_AT_A_TIME.lock().await;
    let root = std::env::temp_dir().join(format!("xlarge-takeout-rows-{}", std::process::id()));
    let store = Store::folder(root.join("files"))?;
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "wide".into(),
            name: "Wide".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let id = TenantId::parse("wide")?;
    let handle = db.tenant(&id).await?;
    identity::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE note SCHEMALESS;
             DEFINE FIELD body ON note TYPE string;
             DEFINE INDEX note_body ON note FIELDS body UNIQUE;
             DEFINE USER takeout_probe ON DATABASE PASSWORD 'secret' ROLES EDITOR;",
        )
        .await?
        .check()?;
    for batch in 0..INSERTS {
        handle.conn().query(insert_note(batch)).await?.check()?;
    }

    let path = root.join("wide.xlarge");
    let out = measured();
    {
        let file = std::fs::File::create(&path).expect("a file to write to");
        let mut writer = std::io::BufWriter::new(file);
        tenant::export_to(&db, &store, "wide", &mut writer).await?;
        writer.flush().expect("written");
    }
    let taken_out = out();

    let file = std::fs::File::open(&path).expect("the takeout");
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut first)
        .expect("the first line");
    let _ = std::fs::remove_dir_all(&root);

    let rows = INSERTS * ROWS_PER_INSERT * ROW_BYTES;
    eprintln!(
        "{} MB of rows: taken out holding at most {} MB",
        rows / MB,
        taken_out / MB
    );
    assert!(
        first.len() > AT_MOST,
        "the takeout's rows were {} MB, under the {} MB ceiling",
        first.len() / MB,
        AT_MOST / MB
    );
    assert!(
        first.starts_with(r#"{"format":"xlarge-takeout/2""#),
        "not a takeout: {}",
        &first[..first.len().min(80)]
    );
    assert!(
        first.contains(MARKER),
        "the marker row was not in the takeout"
    );
    let banner = "-- Indexes, after the rows they index (surql::indexes_last).";
    let rows_at = first.find("INSERT").expect("a row");
    let index_at = first.find(banner).expect("the indexes");
    assert!(rows_at < index_at, "an index was written before the rows");
    assert!(
        first[index_at..].contains("DEFINE INDEX"),
        "the index was not moved to the end"
    );
    assert!(
        !first.contains("DEFINE USER"),
        "the database user was carried"
    );
    assert!(
        taken_out < AT_MOST,
        "taking out held {} MB at once, over the {} MB ceiling",
        taken_out / MB,
        AT_MOST / MB
    );
    Ok(())
}

fn insert_note(batch: usize) -> String {
    let mut sql = String::with_capacity(ROWS_PER_INSERT * (ROW_BYTES + 32));
    sql.push_str("INSERT INTO note [");
    for i in 0..ROWS_PER_INSERT {
        if i > 0 {
            sql.push(',');
        }
        let n = batch * ROWS_PER_INSERT + i;
        let prefix = format!("{n:07}-");
        sql.push_str("{ body: '");
        sql.push_str(&prefix);
        if n == 0 {
            sql.push_str(MARKER);
        }
        let written = prefix.len() + if n == 0 { MARKER.len() } else { 0 };
        sql.extend(std::iter::repeat_n('a', ROW_BYTES - written));
        sql.push_str("' }");
    }
    sql.push_str("];");
    sql
}
