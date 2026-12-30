use std::path::Path;

use crate::Error;
use crate::docker::Docker;

use super::model::Backup;
use super::model::BackupPlan;
use super::model::Backups;
use super::model::DATA_DIR;
use super::model::EXPORT_IN_CONTAINER;
use super::model::written_out;
use super::verify::installed_version;
use super::verify::seal;

/// Take the backup a plan describes: the database's export and the data
/// folder, together in one folder that only appears when it is whole.
pub fn backup(plan: &BackupPlan, docker: &dyn Docker) -> Result<Backup, Error> {
    compose_backup(plan, docker, false)
}

pub(crate) fn compose_backup(
    plan: &BackupPlan,
    docker: &dyn Docker,
    moves_store: bool,
) -> Result<Backup, Error> {
    let request = &plan.request;
    let id = plan.id();
    crate::install::private_folder(&request.backup_dir)?;
    // Under a temporary name, moved into place only when every part is there,
    // so `backup list` and a restore never pick up half a backup.
    let part = request.backup_dir.join(format!(".{id}.part"));
    if plan.folder.exists() {
        return Err(Error::Plan(format!(
            "{} is already a backup; two backups in one second would overwrite one",
            plan.folder.display()
        )));
    }
    if part.exists() {
        std::fs::remove_dir_all(&part).map_err(|source| Error::Io {
            path: part.clone(),
            source,
        })?;
    }
    crate::install::private_folder(&part)?;

    let result = write_backup(plan, docker, &part, &id);
    publish(plan, &part, result, |folder, taken| {
        if moves_store {
            crate::erasure_move::save(folder, taken.clone(), |query| {
                docker.platform_sql(&request.install_dir, query)
            })?;
        }
        Ok(())
    })
}

/// Both runtimes add the platform ledger only for a store move. On Windows
/// its final checksum must also be in place before the directory is renamed.
pub(crate) fn publish(
    plan: &BackupPlan,
    part: &Path,
    copied: Result<Backup, Error>,
    finish: impl FnOnce(&Path, &Backup) -> Result<(), Error>,
) -> Result<Backup, Error> {
    let taken = copied.inspect_err(|_| {
        std::fs::remove_dir_all(part).ok();
    })?;
    if cfg!(windows) {
        let taken =
            publish_staged(part, &plan.folder, taken, finish, sync_file).inspect_err(|_| {
                std::fs::remove_dir_all(part).ok();
            })?;
        prune(plan)?;
        return Ok(taken);
    }

    move_into_place(part, &plan.folder).map_err(|source| Error::Io {
        path: part.to_path_buf(),
        source,
    })?;
    let taken = seal(&plan.folder, taken)?;
    restrict_tree(&plan.folder)?;
    prune(plan)?;
    finish(&plan.folder, &taken)?;
    Ok(taken)
}

pub(super) fn publish_staged(
    part: &Path,
    folder: &Path,
    taken: Backup,
    finish: impl FnOnce(&Path, &Backup) -> Result<(), Error>,
    flush: impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<Backup, Error> {
    if !part.join("database.xlarge").is_file() || !part.join("files").is_dir() {
        return Err(Error::Plan(format!(
            "{} is missing the export or data folder",
            part.display()
        )));
    }
    let taken = seal(part, taken)?;
    finish(part, &taken)?;
    // Windows cannot sync a directory like a file. Flush and close each file before the move.
    restrict_tree_with(part, flush)?;
    move_into_place(part, folder).map_err(|source| Error::Io {
        path: part.to_path_buf(),
        source,
    })?;
    Ok(taken)
}

pub(super) fn sync_file(path: &Path) -> std::io::Result<()> {
    // FlushFileBuffers needs a writable handle. Never truncate the copy.
    #[cfg(windows)]
    {
        // CopyFileEx preserves the read-only attribute. Restore it on the
        // staged copy before syncing through the handle we already opened.
        let original = path.metadata()?.permissions();
        if original.readonly() {
            let mut writable = original.clone();
            writable.set_readonly(false);
            std::fs::set_permissions(path, writable)?;
            let file = std::fs::File::options().write(true).open(path);
            std::fs::set_permissions(path, original)?;
            return file?.sync_all();
        }
    }
    std::fs::File::options().write(true).open(path)?.sync_all()
}

#[cfg(not(windows))]
fn move_into_place(part: &Path, folder: &Path) -> std::io::Result<()> {
    std::fs::rename(part, folder)
}

#[cfg(windows)]
// unsafe_code: std::fs::rename does not expose MOVEFILE_WRITE_THROUGH.
#[allow(unsafe_code)]
fn move_into_place(part: &Path, folder: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_WRITE_THROUGH: u32 = 8;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        Ok(name)
    };
    let from = wide(part)?;
    let to = wide(folder)?;
    // SAFETY: both terminated buffers live through this synchronous call.
    // No replacement and no copy across volumes.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn prune(plan: &BackupPlan) -> Result<(), Error> {
    for old in &plan.prune {
        let folder = plan.request.backup_dir.join(old);
        if folder.is_dir() {
            std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                path: folder,
                source,
            })?;
        }
    }
    Ok(())
}

fn write_backup(
    plan: &BackupPlan,
    docker: &dyn Docker,
    folder: &Path,
    id: &str,
) -> Result<Backup, Error> {
    let request = &plan.request;
    let dir = &request.install_dir;
    docker
        .compose_exec(
            dir,
            "server",
            &[
                "xlarge-server".to_string(),
                "admin".to_string(),
                "tenant".to_string(),
                "export".to_string(),
                "--tenant".to_string(),
                request.tenant.clone(),
                "--out".to_string(),
                EXPORT_IN_CONTAINER.to_string(),
            ],
        )
        .map_err(Error::Docker)?;
    docker
        .compose_copy_from(
            dir,
            &format!("server:{EXPORT_IN_CONTAINER}"),
            &folder.join("database.xlarge"),
        )
        .map_err(Error::Docker)?;
    // Best effort: a leftover file in /tmp is not a reason to lose the backup.
    let _ = docker.compose_exec(
        dir,
        "server",
        &[
            "rm".to_string(),
            "-f".to_string(),
            EXPORT_IN_CONTAINER.to_string(),
        ],
    );
    docker
        .compose_copy_from(dir, &format!("server:{DATA_DIR}"), &folder.join("files"))
        .map_err(Error::Docker)?;

    let taken = Backup {
        id: id.to_string(),
        time: written_out(id),
        version: installed_version(dir),
        tenant: request.tenant.clone(),
        bytes: 0,
        files: 0,
    };
    write_metadata(folder, &taken)?;
    Ok(taken)
}

pub(super) fn write_metadata(folder: &Path, backup: &Backup) -> Result<(), Error> {
    let path = folder.join("backup.json");
    let text = serde_json::to_string_pretty(backup)? + "\n";
    crate::install::write(&path, &text, true)
}

/// Keep every copied export and uploaded file as private as the folder itself.
pub(super) fn restrict_tree(folder: &Path) -> Result<(), Error> {
    restrict_tree_with(folder, |_| Ok(()))
}

fn restrict_tree_with(
    folder: &Path,
    mut after_file: impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<(), Error> {
    let mut paths = vec![folder.to_path_buf()];
    while let Some(path) = paths.pop() {
        let metadata = std::fs::symlink_metadata(&path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            crate::install::private_folder(&path)?;
            for entry in std::fs::read_dir(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })? {
                paths.push(
                    entry
                        .map_err(|source| Error::Io {
                            path: path.clone(),
                            source,
                        })?
                        .path(),
                );
            }
        } else {
            crate::install::private_file(&path)?;
            after_file(&path).map_err(|source| Error::Io { path, source })?;
        }
    }
    Ok(())
}

/// Compose copies into a container as root. Let the server read the copy while
/// its private parent keeps other host users out, then seal the source again.
pub(super) fn with_server_read_access<T>(
    path: &Path,
    copy: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut paths = vec![path.to_path_buf()];
        while let Some(path) = paths.pop() {
            let metadata = std::fs::symlink_metadata(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let mode = if metadata.is_dir() { 0o755 } else { 0o644 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).map_err(
                |source| Error::Io {
                    path: path.clone(),
                    source,
                },
            )?;
            if metadata.is_dir() {
                for entry in std::fs::read_dir(&path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                })? {
                    paths.push(
                        entry
                            .map_err(|source| Error::Io {
                                path: path.clone(),
                                source,
                            })?
                            .path(),
                    );
                }
            }
        }
    }
    let copied = copy();
    let sealed = restrict_tree(path);
    match (copied, sealed) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}

/// The backups in one folder, newest first. A folder that is not there yet is
/// a folder with no backups, which is what a first `backup list` should say.
pub fn list(backup_dir: &Path) -> Result<Backups, Error> {
    let mut entries = Vec::new();
    let Ok(folder) = std::fs::read_dir(backup_dir) else {
        return Ok(Backups {
            folder: backup_dir.to_path_buf(),
            entries,
        });
    };
    for entry in folder.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !path.is_dir() || name.starts_with('.') {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path.join("backup.json")) else {
            continue;
        };
        if let Ok(backup) = serde_json::from_str::<Backup>(&text) {
            entries.push(backup);
        }
    }
    entries.sort_unstable_by(|a, b| b.id.cmp(&a.id));
    Ok(Backups {
        folder: backup_dir.to_path_buf(),
        entries,
    })
}
