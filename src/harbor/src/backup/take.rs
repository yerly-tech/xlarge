use std::path::{Path, PathBuf};

use crate::Error;
use crate::docker::Docker;
use crate::install::flush;
use crate::private::{self, Held, Holds, Whose};

use super::model::Backup;
use super::model::BackupPlan;
use super::model::Backups;
use super::model::DATA_DIR;
use super::model::EXPORT_IN_CONTAINER;
use super::model::is_name;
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
    private::take(&request.backup_dir, Holds::Backups)?;
    // Under a temporary name, moved into place only when every part is there,
    // so `backup list` and a restore never pick up half a backup.
    let part = request.backup_dir.join(format!(".{id}.part"));
    if plan.folder.exists() {
        return Err(Error::Plan(format!(
            "{} is already a backup; two backups in one second would overwrite one",
            plan.folder.display()
        )));
    }
    let held = start(&part)?;

    let result = write_backup(plan, docker, &part, &id);
    publish(plan, &part, held, result, |folder, taken| {
        if moves_store {
            crate::erasure_move::save(folder, taken.clone(), |query| {
                docker.platform_sql(&request.install_dir, query)
            })?;
        }
        Ok(())
    })
}

/// A new private folder under the temporary name, in place of what a run that
/// was stopped left there. It stays where it is while what is returned is kept.
pub(crate) fn start(part: &Path) -> Result<Held, Error> {
    if part.symlink_metadata().is_ok() {
        private::whole(part)?;
        std::fs::remove_dir_all(part).map_err(|source| Error::Io {
            path: part.to_path_buf(),
            source,
        })?;
    }
    // Made by this call: one that is there again by now is somebody else's. On
    // Windows its owner says so, below.
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(part)
            .map_err(|source| Error::Io {
                path: part.to_path_buf(),
                source,
            })?;
    }
    crate::install::private_folder(part)?;
    let held = private::hold(part)?;
    private::whole(part)?;
    Ok(held)
}

/// Move a backup into place once it is whole and flushed, and only then remove
/// what falls past `keep`. Both runtimes add the platform ledger only for a
/// store move, before the final checksum.
pub(crate) fn publish(
    plan: &BackupPlan,
    part: &Path,
    held: Held,
    copied: Result<Backup, Error>,
    finish: impl FnOnce(&Path, &Backup) -> Result<(), Error>,
) -> Result<Backup, Error> {
    let taken = match copied {
        Ok(taken) => taken,
        Err(error) => {
            held.release();
            std::fs::remove_dir_all(part).ok();
            return Err(error);
        }
    };
    let taken =
        publish_staged(part, &plan.folder, held, taken, finish, sync_file).inspect_err(|_| {
            std::fs::remove_dir_all(part).ok();
        })?;
    prune(plan)?;
    Ok(taken)
}

pub(super) fn publish_staged(
    part: &Path,
    folder: &Path,
    held: Held,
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
    // Flush and close each file before the move.
    restrict_tree_with(part, flush)?;
    held.release();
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
            // On Windows this clears the read-only flag; nobody gets a right by it.
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            std::fs::set_permissions(path, writable)?;
            let file = std::fs::File::options().write(true).open(path);
            std::fs::set_permissions(path, original)?;
            return flush(&file?);
        }
    }
    flush(&std::fs::File::options().write(true).open(path)?)
}

#[cfg(not(windows))]
fn move_into_place(part: &Path, folder: &Path) -> std::io::Result<()> {
    std::fs::rename(part, folder)?;
    // The new name too, where the drive can flush a folder. The backup is in
    // place either way.
    if let Some(above) = folder.parent() {
        std::fs::File::open(above)
            .and_then(|above| above.sync_all())
            .ok();
    }
    Ok(())
}

#[cfg(windows)]
// unsafe_code: std::fs::rename does not expose MOVEFILE_WRITE_THROUGH.
#[allow(unsafe_code)]
fn move_into_place(part: &Path, folder: &Path) -> std::io::Result<()> {
    const MOVEFILE_WRITE_THROUGH: u32 = 8;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from = crate::private::windows::wide(part)?;
    let to = crate::private::windows::wide(folder)?;
    // SAFETY: both terminated buffers live through this synchronous call.
    // No replacement and no copy across volumes.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Remove what falls past `keep`, chosen from what the folder holds now. It was
/// taken before this backup was written, so nobody else's changes are in the
/// choice; what the plan foresaw may have been. Each account keeps that many of
/// its own: those with the owner of the one just written.
fn prune(plan: &BackupPlan) -> Result<(), Error> {
    let mut own = read(&plan.request.backup_dir)?.backups;
    own.retain(|(folder, _)| private::same_owner(folder, &plan.folder));
    let past = plan.past_keep(own.iter().map(|(_, backup)| backup.id.clone()));
    remove_from(own, &past)
}

/// Remove this account's backups called `ids`. What is removed is what reading
/// the folder finds now, never a path made from a name: the names may come from
/// a file.
pub(crate) fn remove(backup_dir: &Path, ids: &[String]) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    private::look(backup_dir, Holds::Backups)?;
    remove_from(own(read(backup_dir)?)?, ids)
}

/// Those of the backups found that are this account's own.
fn own(found: Found) -> Result<Vec<(PathBuf, Backup)>, Error> {
    let mut own = Vec::new();
    for (folder, backup) in found.backups {
        if private::whose(&folder)? == Whose::Own {
            own.push((folder, backup));
        }
    }
    Ok(own)
}

/// The names of this account's own backups in a folder: those a backup counts
/// and may remove.
pub(crate) fn own_names(backup_dir: &Path) -> Result<Vec<String>, Error> {
    let own = own(look(backup_dir)?)?;
    Ok(own.into_iter().map(|(_, backup)| backup.id).collect())
}

fn remove_from(backups: Vec<(PathBuf, Backup)>, ids: &[String]) -> Result<(), Error> {
    for (folder, backup) in backups {
        if ids.contains(&backup.id) {
            private::whole(&folder)?;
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
    crate::install::replace_private(&path, text.as_bytes())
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
    let found = look(backup_dir)?;
    let mut entries: Vec<Backup> = found
        .backups
        .into_iter()
        .map(|(_, backup)| backup)
        .collect();
    entries.sort_unstable_by(|a, b| b.id.cmp(&a.id));
    Ok(Backups {
        folder: backup_dir.to_path_buf(),
        entries,
        left_alone: found.left_alone,
        unreadable: found.unreadable,
    })
}

fn look(backup_dir: &Path) -> Result<Found, Error> {
    private::look(backup_dir, Holds::Backups)?;
    match read(backup_dir) {
        Err(refused @ Error::Folder { .. }) => Err(refused),
        read => Ok(read.unwrap_or_default()),
    }
}

/// The folder of the backup called `id`, when the backup folder has it.
pub(crate) fn folder_of(backup_dir: &Path, id: &str) -> Result<PathBuf, Error> {
    Ok(list(backup_dir)?.named(id)?.folder(backup_dir))
}

/// What reading a backup folder finds.
#[derive(Default)]
struct Found {
    /// Each backup, with the folder it was found in.
    backups: Vec<(PathBuf, Backup)>,
    /// The names of the folders and links that are not one, in order.
    left_alone: Vec<String>,
    /// The names of those that have a record nobody can read, in order.
    unreadable: Vec<String>,
}

/// The one place that says what a backup is: a real folder directly in the
/// backup folder, named by a moment, whose `backup.json` carries that name.
/// A name that begins with a dot is not one, and neither is a file. In a folder
/// that is used for other things too, whose it is is asked here, each time.
fn read(backup_dir: &Path) -> Result<Found, Error> {
    let mut found = Found::default();
    let entries = std::fs::read_dir(backup_dir).map_err(|source| Error::Io {
        path: backup_dir.to_path_buf(),
        source,
    })?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // The entry's own kind: a link is not followed to see what it names.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') || !(kind.is_dir() || kind.is_symlink()) {
            continue;
        }
        let path = entry.path();
        if !kind.is_dir() || !is_name(&name) {
            found.left_alone.push(name);
            continue;
        }
        if private::whose(&path)? == Whose::Alone {
            found.left_alone.push(name);
            continue;
        }
        let recorded = match std::fs::read(path.join("backup.json")) {
            Ok(text) => serde_json::from_slice::<Backup>(&text).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                found.left_alone.push(name);
                continue;
            }
            Err(_) => None,
        };
        match recorded {
            Some(backup) if backup.is_in(&name) => found.backups.push((path, backup)),
            Some(_) => found.left_alone.push(name),
            None => found.unreadable.push(name),
        }
    }
    found.left_alone.sort_unstable();
    found.unreadable.sort_unstable();
    Ok(found)
}
