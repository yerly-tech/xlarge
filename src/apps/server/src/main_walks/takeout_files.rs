//! The walks of takeouts written to files, and of the check that restores the newest.
#![cfg(test)]

use super::*;

/// A takeout the command line writes to a file is there whole or not at
/// all, and the command line restores from it (spec 012).
#[tokio::test]
async fn a_takeout_to_a_file_is_there_whole_or_not_at_all() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    let folder = std::env::temp_dir().join(format!("xlarge-cli-takeout-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let out = folder.join("acme.xlarge");
    let partial = folder.join("acme.xlarge.part");
    // What an export that was killed left. The next one writes a file of its
    // own: another name of the old file still has the old text.
    let kept = folder.join("kept");
    std::fs::write(&partial, "stopped half way").expect("a partial file");
    let _ = std::fs::remove_file(&kept);
    std::fs::hard_link(&partial, &kept).expect("a second name");

    tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "acme".into(),
            out: Some(out.clone()),
        },
    )
    .await?;
    assert!(out.exists() && !partial.exists());
    assert_eq!(
        std::fs::read(&kept).expect("the old file"),
        b"stopped half way"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&out)
                .expect("takeout metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "another local user can read the takeout"
        );
    }
    tenant_command(
        &db,
        &store,
        TenantCommand::Import {
            tenant: "acme_back".into(),
            name: None,
            file: out.clone(),
            over_deleted: false,
        },
    )
    .await?;
    assert_eq!(tenant::get(&db, "acme_back").await?.state, "active");
    assert_eq!(tenant::get(&db, "acme_back").await?.name, "Acme Kimya");

    // A takeout that stops leaves nothing where a takeout is looked for.
    let nobody = folder.join("nobody.xlarge");
    let refused = tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "nobody".into(),
            out: Some(nobody.clone()),
        },
    )
    .await;
    assert!(refused.is_err());
    assert!(!nobody.exists());
    assert!(!folder.join("nobody.xlarge.part").exists());
    let _ = std::fs::remove_dir_all(&folder);
    Ok(())
}

/// The restore `xlarge restore` runs, in the server's own commands: the takeout
/// is tried under a throwaway name, everybody is signed out, the workspace is
/// deleted and the takeout lands on its key. Before 2026-12-04 the last step
/// was `tenant.exists`, after the data was gone.
#[tokio::test]
async fn a_deleted_workspace_comes_back_from_its_takeout_under_its_own_key() -> Result<()> {
    let db = Db::in_memory().await?;
    let root = std::env::temp_dir().join(format!("xlarge-cli-put-back-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a folder");
    let store = Store::folder(&root)?;
    let keeper = a_stocked_workspace(&db).await?;
    let acme = TenantId::parse("acme")?;
    let products = async || -> Result<usize> {
        let handle = db.tenant(&acme).await?;
        let mut response = handle.conn().query("SELECT VALUE sku FROM product").await?;
        let found: Vec<String> = response.take(0)?;
        Ok(found.len())
    };
    let signed_in = async || -> Result<usize> {
        let handle = db.tenant(&acme).await?;
        Ok(identity::sessions_of(&handle, &keeper).await?.len())
    };
    identity::issue_agent_session(&db.tenant(&acme).await?, "keeper@example.com").await?;
    store.put("tenants/acme/note.txt", b"kept".to_vec()).await?;
    let file = root.join("acme.xlarge");
    let import = |over_deleted| TenantCommand::Import {
        tenant: "acme".into(),
        name: None,
        file: file.clone(),
        over_deleted,
    };
    tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "acme".into(),
            out: Some(file.clone()),
        },
    )
    .await?;

    // The server is refusing writes, as Harbor's restore has it.
    std::fs::write(root.join("maintenance"), b"").expect("the flag");
    tenant_command(
        &db,
        &store,
        TenantCommand::RestoreCheck {
            tenant: None,
            dir: root.clone(),
            file: Some(file.clone()),
        },
    )
    .await?;
    let before = products().await?;
    let name = tenant::get(&db, "acme").await?.name;
    assert_eq!(signed_in().await?, 1);
    let end = || TenantCommand::EndSessions {
        tenant: "acme".into(),
    };
    tenant_command(&db, &store, end()).await?;
    assert_eq!(signed_in().await?, 0, "somebody is still signed in");

    // Alive, it is not landed on whatever was asked.
    let refused = tenant_command(&db, &store, import(true)).await;
    assert_eq!(refused.expect_err("alive").code, "tenant.exists");
    assert_eq!(products().await?, before);

    tenant_command(
        &db,
        &store,
        TenantCommand::Delete {
            tenant: "acme".into(),
            yes: true,
        },
    )
    .await?;
    let refused = tenant_command(&db, &store, end()).await;
    assert_eq!(refused.expect_err("gone").code, "tenant.deleted");
    let refused = tenant_command(&db, &store, import(false)).await;
    assert_eq!(refused.expect_err("not asked for").code, "tenant.exists");

    tenant_command(&db, &store, import(true)).await?;
    let back = tenant::get(&db, "acme").await?;
    assert_eq!((back.state.as_str(), back.name), ("active", name));
    assert_eq!(products().await?, before);
    assert_eq!(store.get("tenants/acme/note.txt").await?, b"kept");
    // The takeout carries the session that was open when it was taken. One
    // ended since must not open again.
    assert_eq!(
        signed_in().await?,
        0,
        "a session came back with the takeout"
    );
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// The newest nightly takeout of a workspace is restored, read and removed
/// in one command, and a check leaves no workspace behind, even when the
/// takeout does not come back (the server's `restore-check`, 2026-10-08).
#[tokio::test]
async fn a_restore_check_reads_the_newest_takeout_and_leaves_nothing_behind() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    let folder =
        std::env::temp_dir().join(format!("xlarge-cli-restore-check-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "acme".into(),
            out: Some(folder.join("acme-2026-10-07.xlarge")),
        },
    )
    .await?;
    std::fs::copy(
        folder.join("acme-2026-10-07.xlarge"),
        folder.join("acme-2026-10-01.xlarge"),
    )
    .expect("an older takeout");
    // Another key that begins with this one, and a name that is no day:
    // neither is this workspace's newest.
    std::fs::write(folder.join("acme-x-2026-10-09.xlarge"), "not a takeout").expect("a file");
    std::fs::write(folder.join("acme-2026-13-01.xlarge"), "not a takeout").expect("a file");
    assert_eq!(
        newest_takeout(&folder, "acme")?,
        folder.join("acme-2026-10-07.xlarge")
    );

    let check = TenantCommand::RestoreCheck {
        tenant: Some("acme".into()),
        dir: folder.clone(),
        file: None,
    };
    tenant_command(&db, &store, check).await?;
    let left = |records: Vec<Tenant>| {
        records
            .into_iter()
            .filter(|record| record.key.starts_with("check_") && record.state != "deleted")
            .count()
    };
    assert_eq!(left(tenant::list(&db).await?), 0);

    // A newest takeout that does not come back is said, and removed too.
    std::fs::write(folder.join("acme-2026-10-08.xlarge"), "not a takeout").expect("a file");
    // A second later, so the check is not given the name of the one
    // before, which deletion keeps.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let check = TenantCommand::RestoreCheck {
        tenant: Some("acme".into()),
        dir: folder.clone(),
        file: None,
    };
    assert!(tenant_command(&db, &store, check).await.is_err());
    assert_eq!(left(tenant::list(&db).await?), 0);
    assert_eq!(
        newest_takeout(&folder, "nobody").map_err(|err| err.code),
        Err("tenant.no_takeout".into())
    );
    let _ = std::fs::remove_dir_all(&folder);
    Ok(())
}

/// A check whose throwaway name is already somebody else workspace
/// (`tenant.exists`) removes nothing: the key is theirs, not the check.
#[tokio::test]
async fn a_restore_check_leaves_a_workspace_it_did_not_make() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    let folder = std::env::temp_dir().join(format!(
        "xlarge-cli-restore-check-held-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).expect("a folder");
    let takeout = folder.join("acme-2026-10-07.xlarge");
    tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "acme".into(),
            out: Some(takeout.clone()),
        },
    )
    .await?;

    let held = tenant::create(
        &db,
        NewTenant {
            key: "check_20261204101112_held".into(),
            name: "Somebody Else".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let refused = check_restore(&db, &store, &takeout, &held.key)
        .await
        .expect_err("the name is taken");
    assert_eq!(refused.code, "tenant.exists");
    assert_eq!(tenant::get(&db, &held.key).await?.state, "active");
    let _ = std::fs::remove_dir_all(&folder);
    Ok(())
}

/// A restore check reads every file it restored. One whose bytes changed
/// since the takeout was written fails the check, names that file, and
/// leaves no workspace behind.
#[tokio::test]
async fn a_restore_check_names_the_file_that_changed() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    let attached = xlarge_platform::files::attach(
        &handle,
        &store,
        &tenant,
        "keeper",
        xlarge_platform::files::NewAttachment {
            name: "acid-report.pdf",
            content_type: "application/pdf",
            bytes: b"the acid report".to_vec(),
            about: None,
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await?;

    let folder = std::env::temp_dir().join(format!(
        "xlarge-cli-restore-check-changed-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).expect("a folder");
    let takeout = folder.join("acme-2026-10-07.xlarge");
    tenant_command(
        &db,
        &store,
        TenantCommand::Export {
            tenant: "acme".into(),
            out: Some(takeout.clone()),
        },
    )
    .await?;

    // One file line is changed in the takeout, while its row keeps the
    // checksum the bytes were written with.
    let text = std::fs::read_to_string(&takeout).expect("the takeout");
    let line = format!("{{\"key\":\"{}\",\"bytes\":\"", attached.key);
    let at = text.find(line.as_str()).expect("the line of the file") + line.len();
    let mut changed = text.into_bytes();
    changed[at] = if changed[at] == b'A' { b'B' } else { b'A' };
    std::fs::write(&takeout, changed).expect("the changed takeout");

    let err = tenant_command(
        &db,
        &store,
        TenantCommand::RestoreCheck {
            tenant: Some("acme".into()),
            dir: folder.clone(),
            file: None,
        },
    )
    .await
    .expect_err("a file that changed cannot pass");
    assert_eq!(err.code, "files.changed_underneath");
    assert_eq!(
        err.params.get("file").map(String::as_str),
        Some("acid-report.pdf")
    );
    assert_eq!(
        tenant::list(&db)
            .await?
            .into_iter()
            .filter(|record| record.key.starts_with("check_") && record.state != "deleted")
            .count(),
        0
    );
    let _ = std::fs::remove_dir_all(&folder);
    Ok(())
}

/// A check that names no workspace takes one of the newest night's
/// takeouts, a different one each day, so on the hosted service every
/// customer's comes round (spec 084); a key with a dash is still a key.
#[test]
fn a_check_naming_no_workspace_takes_the_newest_nights_in_turn() {
    let folder =
        std::env::temp_dir().join(format!("xlarge-cli-newest-night-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    assert_eq!(
        a_newest_takeout(&folder, chrono::NaiveDate::MIN).map_err(|err| err.code),
        Err("tenant.no_takeouts".into())
    );
    for name in [
        "acme-2026-10-12.xlarge",
        "acme-2026-10-13.xlarge",
        "blue-sky-2026-10-13.xlarge",
        "old-2026-10-01.xlarge",
        "2026-10-14.xlarge",
        "notes.txt",
    ] {
        std::fs::write(folder.join(name), "").expect("a file");
    }
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 14).expect("a day");
    let mut seen: Vec<PathBuf> = (0..4)
        .map(|n| a_newest_takeout(&folder, day + chrono::Days::new(n)).expect("one"))
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(
        seen,
        vec![
            folder.join("acme-2026-10-13.xlarge"),
            folder.join("blue-sky-2026-10-13.xlarge")
        ]
    );
    assert_eq!(
        newest_takeout(&folder, "blue-sky").expect("its own"),
        folder.join("blue-sky-2026-10-13.xlarge")
    );
    let _ = std::fs::remove_dir_all(&folder);
}
