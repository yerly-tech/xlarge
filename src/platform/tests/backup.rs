//! The rehearsal, as a test: take a copy, lose the workspace, put it back, and
//! check that what comes back is what was there.
//!
//! A backup that has never been restored is a hope. `deploy/README.md` says how
//! to do this on a real machine; this does the same thing on every commit, so
//! the path cannot quietly stop working between rehearsals.

use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{entitlement, notify, series};

fn note(ctx: Ctx, input: serde_json::Value) -> ActionResult {
    Box::pin(async move {
        let text = input
            .get("text")
            .and_then(|value| value.as_str())
            .unwrap_or("nothing")
            .to_string();
        ctx.handle()
            .conn()
            .query("CREATE type::record('note', $id) SET text = $text")
            .bind(("id", xlarge_platform::ids::new_id()))
            .bind(("text", text.clone()))
            .await?
            .check()?;
        Ok(serde_json::json!({ "text": text }))
    })
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .add([ActionDef {
            name: "notes.write",
            permission: "notes.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a note",
            personal: &[],
            handler: note,
        }])
        .expect("one action");
    registry
}

/// A takeout's lines, read back: the first says what it is, each after it is
/// a file (spec 012).
fn lines_of(text: &str) -> (tenant::TakeoutHeader, Vec<tenant::TakeoutFile>) {
    let mut lines = text.lines();
    let header = serde_json::from_str(lines.next().expect("a first line")).expect("a header");
    let files = lines
        .map(|line| serde_json::from_str(line).expect("a file line"))
        .collect();
    (header, files)
}

/// A takeout's lines, written again.
fn written(header: &tenant::TakeoutHeader, files: &[tenant::TakeoutFile]) -> String {
    let mut text = serde_json::to_string(header).expect("json");
    text.push('\n');
    for file in files {
        text.push_str(&serde_json::to_string(file).expect("json"));
        text.push('\n');
    }
    text
}

/// The same takeout as takeouts were written before spec 012: one document,
/// every file in it.
fn as_one_document(header: tenant::TakeoutHeader, files: Vec<tenant::TakeoutFile>) -> String {
    serde_json::to_string_pretty(&tenant::Takeout {
        product: header.product,
        version: header.version,
        tenant: header.tenant,
        taken_at: header.taken_at,
        timezone: header.timezone,
        base_currency: header.base_currency,
        country: header.country,
        rows: header.rows,
        files,
    })
    .expect("json")
}

/// A workspace with something of everything in it: people, rows, a number
/// series, an alert rule, an audited change, and a file.
async fn a_workspace_in_use(db: &Db, store: &Store) -> Result<()> {
    tenant::create(
        db,
        NewTenant {
            key: "acme".into(),
            name: "Acme Kimya".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let id = TenantId::parse("acme")?;
    let handle = db.tenant(&id).await?;
    identity::migrate(&handle).await?;
    entitlement::grant(db, "acme", "notes", Some("for a rehearsal".into()), None).await?;
    handle
        .conn()
        .query("DEFINE TABLE note SCHEMALESS")
        .await?
        .check()?;

    identity::create_user(
        &handle,
        NewUser {
            email: "ahmet@example.com".into(),
            name: "Ahmet".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;

    series::ensure(
        &handle,
        series::NewSeries {
            key: "invoice".into(),
            prefix: "INV-".into(),
            padding: 6,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    series::next(&handle, "invoice", "Europe/Istanbul").await?;
    series::next(&handle, "invoice", "Europe/Istanbul").await?;

    notify::put_rule(
        &handle,
        notify::NewRule {
            key: "notes.many".into(),
            name: "Too many notes".into(),
            query: "SELECT record::id(id) AS id FROM note".into(),
            code: "notes.many".into(),
            level: Some(notify::Level::Warning),
            role: Some(Role::Manager),
            link: None,
        },
    )
    .await?;

    let grant = identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    let ctx = Ctx::open(db, store, "acme", &grant.token).await?;
    registry()
        .call(
            &ctx,
            "notes.write",
            serde_json::json!({ "text": "a real note" }),
        )
        .await?;

    files::attach(
        &handle,
        store,
        &id,
        "ahmet",
        NewAttachment {
            name: "certificate.pdf",
            content_type: "application/pdf",
            bytes: b"a signed certificate".to_vec(),
            about: Some("note:one".into()),
            retention: Retention::Regulated,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_copy_is_taken_the_workspace_is_lost_and_everything_comes_back() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    let source = db.tenant(&TenantId::parse("acme")?).await?;
    source
        .conn()
        .query(
            "UPDATE _schema_version:identity SET backfill = 1;
             CREATE _backfill_import:source SET started = time::now();",
        )
        .await?
        .check()?;
    // Take the copy, the way the guide says to.
    let backup = tenant::export(&db, &store, "acme").await?;
    assert!(
        backup.len() > 1000,
        "a copy of a used workspace is not tiny"
    );

    // Lose the workspace. Not a simulation: the database is removed and the
    // files are deleted.
    tenant::set_state(&db, "acme", tenant::State::Exported).await?;
    tenant::delete(&db, &store, "acme").await?;
    assert!(
        store
            .keys(&files::prefix_of(&TenantId::parse("acme")?))
            .await?
            .is_empty()
    );

    // Put it back under another name, which is what a rehearsal does so that
    // the original is untouched while the copy is checked.
    let restored = tenant::import(&db, &store, "acme_restored", "Acme (restored)", &backup).await?;
    let handle = db.tenant(&restored.id()?).await?;

    let mark: Option<i64> = handle
        .conn()
        .query("RETURN _schema_version:identity.backfill")
        .await?
        .take(0)?;
    assert_eq!(mark, None);
    let importing: Option<bool> = handle
        .conn()
        .query("RETURN record::exists(_backfill_import:source)")
        .await?
        .take(0)?;
    assert!(
        importing == Some(false),
        "an import in the source cannot hold the restored workspace open"
    );
    // The people are there, and they can still sign in with what they knew.
    let people = identity::list_users(&handle).await?;
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].email, "ahmet@example.com");
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;

    // The rows are there.
    let mut response = handle.conn().query("SELECT text FROM note").await?;
    let notes: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["text"], "a real note");

    // The number series carries on rather than starting again, which is the
    // difference between a restore and a new workspace with the same name.
    let next = series::next(&handle, "invoice", "Europe/Istanbul").await?;
    assert!(next.ends_with("000003"), "{next}");

    // The rules are there.
    assert_eq!(notify::rules(&handle).await?.len(), 1);

    // The audit chain came back whole, so "what happened here" still has an
    // answer after a restore.
    assert!(audit::verify(&handle).await?.is_whole());
    assert!(
        audit::all(&handle)
            .await?
            .iter()
            .any(|e| e.action == "notes.write")
    );

    // And the file is there, byte for byte, under the restored workspace's own
    // name rather than the old one's.
    let attachments = files::list(&handle).await?;
    assert_eq!(attachments.len(), 1);
    assert!(attachments[0].key.starts_with("tenants/acme_restored/"));
    let (row, bytes) = files::read(&handle, &store, &attachments[0].id).await?;
    assert_eq!(bytes, b"a signed certificate");
    assert_eq!(
        row.retention, "regulated",
        "a file's class survives a restore"
    );
    Ok(())
}

/// A takeout is a line saying what it is and a line for each file (spec 012),
/// so it is written and read one file at a time.
#[tokio::test]
async fn a_takeout_is_its_first_line_and_a_line_for_each_file() -> Result<()> {
    use base64::Engine;

    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    let takeout = tenant::export(&db, &store, "acme").await?;
    assert_eq!(takeout.lines().count(), 2, "the first line and one file");
    let (header, files) = lines_of(&takeout);
    assert_eq!(header.format, tenant::FORMAT);
    assert_eq!(header.tenant, "acme");
    assert_eq!(header.files, 1);
    assert!(files[0].key.starts_with("tenants/acme/"));
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&files[0].bytes)
            .expect("base64"),
        b"a signed certificate"
    );
    Ok(())
}

/// A takeout written before spec 012 — one document, every file in it — is
/// still a takeout, and restores with its files.
#[tokio::test]
async fn a_takeout_written_as_one_document_still_restores_with_its_files() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    let (header, files) = lines_of(&tenant::export(&db, &store, "acme").await?);
    let before = as_one_document(header, files);
    let restored = tenant::import(&db, &store, "acme_old", "Acme (old)", &before).await?;

    let handle = db.tenant(&restored.id()?).await?;
    let attachments = files::list(&handle).await?;
    assert_eq!(attachments.len(), 1);
    assert!(attachments[0].key.starts_with("tenants/acme_old/"));
    let (_, bytes) = files::read(&handle, &store, &attachments[0].id).await?;
    assert_eq!(bytes, b"a signed certificate");
    Ok(())
}

/// A takeout cut short — a disk that filled, a copy that stopped — is refused
/// whole, before anything is made: never a workspace with half its files.
#[tokio::test]
async fn a_takeout_cut_short_is_refused_before_anything_is_made() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;
    let takeout = tenant::export(&db, &store, "acme").await?;
    let (first, file) = takeout.split_once('\n').expect("two lines");

    // Its last file gone, and its last file cut in the middle.
    let without_the_file = format!("{first}\n");
    let half_a_file = format!("{first}\n{}", &file[..file.len() / 2]);
    for (cut, code) in [
        (without_the_file, "tenant.export_not_whole"),
        (half_a_file, "tenant.export_not_readable"),
    ] {
        let err = tenant::import(&db, &store, "acme_cut", "Acme (cut)", &cut)
            .await
            .expect_err("refused");
        assert_eq!(err.code, code);
        assert!(
            tenant::get(&db, "acme_cut").await.is_err(),
            "no half-restored workspace"
        );
        assert!(store.keys("tenants/acme_cut").await?.is_empty());
    }

    // And a takeout of a shape this build does not know is not guessed at.
    let (mut header, files) = lines_of(&takeout);
    header.format = "xlarge-takeout/9".into();
    let err = tenant::import(&db, &store, "acme_cut", "Acme", &written(&header, &files))
        .await
        .expect_err("refused");
    assert_eq!(err.code, "tenant.export_not_readable");
    Ok(())
}

#[tokio::test]
// invariant 29 31
async fn a_copy_of_one_workspace_is_not_a_copy_of_another() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;
    tenant::create(
        &db,
        NewTenant {
            key: "globex".into(),
            name: "Globex".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let other = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&other).await?;
    identity::create_user(
        &other,
        NewUser {
            email: "someone@globex.example".into(),
            name: "Someone".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;

    let backup = tenant::export(&db, &store, "acme").await?;
    assert!(
        !backup.contains("globex.example"),
        "one workspace's copy must not carry another's people"
    );
    Ok(())
}

#[tokio::test]
async fn a_file_that_is_not_a_takeout_is_refused_rather_than_half_applied() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    tenant::migrate(&db).await?;

    let err = tenant::import(&db, &store, "acme", "Acme", "this is not a takeout")
        .await
        .expect_err("refused");
    assert_eq!(err.code, "tenant.export_not_readable");
    // And nothing was made in the attempt: a half-restored workspace is worse
    // than a refused one, because somebody will sign in to it.
    assert!(tenant::list(&db).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_takeout_that_would_write_into_another_workspace_is_refused_before_anything_is_made()
-> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    // A genuine takeout, with one line added by whoever handed it over.
    let genuine = tenant::export(&db, &store, "acme").await?;
    let (mut header, files) = lines_of(&genuine);
    header.rows = format!(
        "{}\nUSE DB t_acme;\nINSERT [ {{ id: note:planted, text: 'mine now' }} ];",
        header.rows
    );
    let hostile = written(&header, &files);

    let err = tenant::import(&db, &store, "acme_copy", "Copy", &hostile)
        .await
        .expect_err("refused");
    assert_eq!(err.code, "tenant.export_not_safe");

    // Nothing was made, and the workspace it aimed at was not touched.
    assert!(
        tenant::get(&db, "acme_copy").await.is_err(),
        "no half-restored workspace"
    );
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let mut response = handle.conn().query("SELECT id FROM note").await?;
    let notes: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(notes.len(), 1, "only the note that was really written");
    Ok(())
}

/// A takeout's files are its own workspace's. One whose keys have been edited
/// to name another workspace is refused whole, before anything is made: the
/// store overwrites what is at a key, so a restore that trusted them would
/// replace another workspace's bytes and report success.
#[tokio::test]
async fn a_takeout_whose_file_keys_name_another_workspace_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    // Another workspace's file, and one whose name merely begins the same way.
    store
        .put(
            "tenants/victim/cert-01",
            b"the regulated certificate".to_vec(),
        )
        .await?;
    store
        .put("tenants/acme2/x", b"a file of acme2s own".to_vec())
        .await?;

    // A genuine takeout, with the file keys edited by whoever handed it over,
    // in lines and in the one document takeouts were before them.
    let genuine = tenant::export(&db, &store, "acme").await?;
    let (mut header, mut files) = lines_of(&genuine);
    let bytes = files[0].bytes.clone();
    for key in [
        "tenants/victim/cert-01",
        "tenants/victim2/planted",
        "tenants/acme2/x",
    ] {
        files.push(tenant::TakeoutFile {
            key: key.into(),
            bytes: bytes.clone(),
        });
    }
    header.files = files.len();
    let in_lines = written(&header, &files);
    for hostile in [in_lines, as_one_document(header, files)] {
        let err = tenant::import(&db, &store, "newco", "Newco", &hostile)
            .await
            .expect_err("refused");
        assert_eq!(err.code, "tenant.export_not_safe");
    }

    // Nothing was made, and not a byte outside the takeout's own workspace
    // moved: the neighbour's file, the one that shares the first letters of its
    // name, and a key that was never there at all.
    assert!(
        tenant::get(&db, "newco").await.is_err(),
        "no half-restored workspace"
    );
    assert_eq!(
        store.get("tenants/victim/cert-01").await?,
        b"the regulated certificate"
    );
    assert_eq!(store.get("tenants/acme2/x").await?, b"a file of acme2s own");
    assert!(store.get("tenants/victim2/planted").await.is_err());
    assert!(store.keys("tenants/newco").await?.is_empty());
    Ok(())
}

/// A takeout's rows are its own workspace's too. An attachment row whose key
/// was edited to name another workspace's file is refused: otherwise the
/// restored workspace's owner could read — and remove — bytes they never had.
#[tokio::test]
async fn a_takeout_whose_attachment_names_another_workspace_file_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    let secret = b"the regulated certificate".to_vec();
    store.put("tenants/victim/cert-01", secret.clone()).await?;
    let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&secret));

    let genuine = tenant::export(&db, &store, "acme").await?;
    let (mut header, files) = lines_of(&genuine);
    header.rows = format!(
        "{}\nINSERT [ {{ id: attachment:stolen, key: 'tenants/victim/cert-01', \
         name: 'stolen', content_type: 'text/plain', size: {}, checksum: '{}', \
         retention: 'ordinary', created_by: 'thief' }} ];",
        header.rows,
        secret.len(),
        checksum
    );
    let hostile = written(&header, &files);

    let err = tenant::import(&db, &store, "newco", "Newco", &hostile)
        .await
        .expect_err("an attachment reached into another workspace");
    assert_eq!(err.code, "tenant.export_not_safe");
    // The other workspace's bytes are untouched.
    assert_eq!(store.get("tenants/victim/cert-01").await?, secret);
    // The rows were replayed before the refusal, so the workspace stays
    // suspended: nobody can sign in to it. Reading and removing check the
    // key's own prefix as well (files.rs), so even a row that got in reaches
    // nothing.
    if let Ok(restored) = tenant::get(&db, "newco").await {
        assert_eq!(
            restored.state, "suspended",
            "a refused restore left a workspace somebody could use"
        );
    }
    Ok(())
}

/// A takeout defines its indexes after its rows, and a restore of it still
/// has every index, enforcing what it enforced.
#[tokio::test]
async fn a_takeout_defines_its_indexes_after_its_rows() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_workspace_in_use(&db, &store).await?;

    let takeout = tenant::export(&db, &store, "acme").await?;
    let (header, _) = lines_of(&takeout);
    let code = xlarge_platform::surql::code_only(&header.rows);
    let first_index = code.find("DEFINE INDEX").expect("the takeout has indexes");
    let last_row = ["INSERT", "CREATE", "UPDATE"]
        .iter()
        .filter_map(|w| code.rfind(w))
        .max()
        .expect("the takeout has rows");
    assert!(
        first_index > last_row,
        "an index is defined before a row it indexes"
    );

    let restored = tenant::import(&db, &store, "restored", "Restored", &takeout).await?;
    let handle = db.tenant(&restored.id()?).await?;
    let mut info = handle.conn().query("INFO FOR TABLE app_user").await?;
    let table: Vec<serde_json::Value> = info.take(0)?;
    assert!(
        table[0]["indexes"]
            .as_object()
            .is_some_and(|i| !i.is_empty()),
        "the restored workspace lost its indexes"
    );
    // And a unique index still refuses what it refused.
    let owner = identity::get_user(&handle, "ahmet@example.com").await?;
    let again = handle
        .conn()
        .query("CREATE app_user SET email = $email, name = 'Twice', role = 'staff'")
        .bind(("email", owner.email))
        .await?
        .check();
    assert!(again.is_err(), "a restored unique index let a duplicate in");
    Ok(())
}

/// A workspace restored keeps the timezone it kept its days in, so "today" and
/// every rule about a day answer the same after the restore as before it.
#[tokio::test]
async fn a_restored_workspace_keeps_its_timezone_and_so_its_day() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(
        xlarge_platform::clock::Clock::fixed("2026-09-16T20:30:00Z").expect("an instant"),
    );
    let store = Store::in_memory();
    tenant::create(
        &db,
        NewTenant {
            key: "tokyo".into(),
            name: "Tokyo".into(),
            timezone: Some("Asia/Tokyo".into()),
            base_currency: Some("JPY".into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("tokyo")?).await?;
    identity::migrate(&handle).await?;
    let before = Ctx::system(&db, &store, "tokyo").await?.today().to_string();
    assert_eq!(before, "2026-09-17", "05:30 in Tokyo on the 17th");

    let takeout = tenant::export(&db, &store, "tokyo").await?;
    let restored = tenant::import(&db, &store, "tokyo_again", "Tokyo again", &takeout).await?;
    assert_eq!(restored.timezone, "Asia/Tokyo");
    assert_eq!(restored.base_currency, "JPY");
    tenant::set_state(&db, "tokyo_again", tenant::State::Active).await?;
    let after = Ctx::system(&db, &store, "tokyo_again")
        .await?
        .today()
        .to_string();
    assert_eq!(after, before, "the restore moved the workspace's day");
    Ok(())
}

/// A workspace's timezone is a name somebody typed once and can never change
/// afterwards. It is read by every rule about a day and handed to the browser
/// as it stands, so a name nobody recognises is refused where it enters —
/// which is where a workspace is made, and so on the restore path too — rather
/// than counted in UTC in silence.
#[tokio::test]
async fn a_timezone_nobody_recognises_is_refused_where_a_workspace_is_made() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();

    for bad in ["Europe/Istambul", "GMT+3", "Europe/Istanbul "] {
        let err = tenant::create(
            &db,
            NewTenant {
                key: "lab".into(),
                name: "Lab".into(),
                timezone: Some(bad.into()),
                base_currency: None,
                state: None,
            },
        )
        .await
        .expect_err("a timezone nobody recognises is refused");
        assert_eq!(err.code, "tenant.unknown_timezone", "refused for {bad}");
        assert_eq!(err.field.as_deref(), Some("timezone"));
        assert!(
            tenant::list(&db).await?.is_empty(),
            "a workspace was registered anyway, for {bad}"
        );
    }

    // And on the way back in: the timezone travels in the takeout, so a restore
    // is the other door it could come through.
    tenant::create(
        &db,
        NewTenant {
            key: "lab".into(),
            name: "Lab".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let genuine = tenant::export(&db, &store, "lab").await?;
    let (mut header, files) = lines_of(&genuine);
    header.timezone = Some("Europe/Istambul".into());
    let doctored = written(&header, &files);

    let err = tenant::import(&db, &store, "lab_restored", "Lab (restored)", &doctored)
        .await
        .expect_err("refused");
    assert_eq!(err.code, "tenant.unknown_timezone");
    assert_eq!(err.field.as_deref(), Some("timezone"));
    assert!(
        tenant::get(&db, "lab_restored").await.is_err(),
        "no half-made workspace"
    );
    Ok(())
}
