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
    match result {
        Ok(taken) => {
            std::fs::rename(&part, &plan.folder).map_err(|source| Error::Io {
                path: part.clone(),
                source,
            })?;
            // The count in the file is what `backup list` reads, so it is
            // written once more with what the folder holds. Native seals a
            // backup the same way, so the checksum means the same thing.
            let taken = seal(&plan.folder, taken)?;
            restrict_tree(&plan.folder)?;
            for old in &plan.prune {
                let folder = request.backup_dir.join(old);
                if folder.is_dir() {
                    std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                        path: folder.clone(),
                        source,
                    })?;
                }
            }
            Ok(taken)
        }
        Err(error) => {
            std::fs::remove_dir_all(&part).ok();
            Err(error)
        }
    }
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
pub(crate) fn restrict_tree(folder: &Path) -> Result<(), Error> {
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
