use std::path::Path;

use sha2::{Digest, Sha256};

use crate::Error;
use crate::private::{self, Holds};

use super::model::{Backup, CHECKSUM_FILE};
use super::take::write_metadata;

/// Read a backup's checksum file and its file count, and refuse it when either
/// no longer matches the folder, or when its record is another backup's. An update does this before it changes an image.
pub fn verify(folder: &Path) -> Result<(), Error> {
    if let Some(backups) = folder.parent() {
        private::look(backups, Holds::Backups)?;
    }
    private::whole(folder)?;
    let recorded =
        std::fs::read_to_string(folder.join(CHECKSUM_FILE)).map_err(|source| Error::Io {
            path: folder.join(CHECKSUM_FILE),
            source,
        })?;
    let metadata =
        std::fs::read_to_string(folder.join("backup.json")).map_err(|source| Error::Io {
            path: folder.join("backup.json"),
            source,
        })?;
    let backup: Backup = serde_json::from_str(&metadata).map_err(|error| {
        Error::Plan(format!(
            "{} cannot be read: {error}",
            folder.join("backup.json").display()
        ))
    })?;
    if !folder
        .file_name()
        .is_some_and(|name| backup.is_in(&name.to_string_lossy()))
    {
        return Err(Error::Plan(format!(
            "{} is not a backup: its name is not the one its backup.json gives",
            folder.display()
        )));
    }
    let (hex, count) = parse_checksum(&recorded).ok_or_else(|| {
        Error::Plan(format!(
            "{} has a checksum that cannot be read",
            folder.display()
        ))
    })?;
    let (got_hex, got_count) = checksum_of(folder)?;
    if got_hex != hex || got_count != count || got_count != backup.files {
        return Err(Error::Plan(format!(
            "{} does not match its checksum or its file count",
            folder.display()
        )));
    }
    Ok(())
}

fn write_checksum(folder: &Path, files: u64) -> Result<(), Error> {
    let (hex, count) = checksum_of(folder)?;
    if count != files {
        return Err(Error::Plan(format!(
            "{} counted {count} files and its record says {files}",
            folder.display()
        )));
    }
    let path = folder.join(CHECKSUM_FILE);
    crate::install::replace_private(&path, format!("{hex} {count}\n").as_bytes())
}

fn parse_checksum(text: &str) -> Option<(String, u64)> {
    let mut words = text.split_whitespace();
    let hex = words.next()?.to_string();
    let count: u64 = words.next()?.parse().ok()?;
    if words.next().is_some() || hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((hex, count))
}

/// The sha256 of every file except the checksum file itself, and how many
/// files that is. Paths are hashed in order, so two folders with the same
/// bytes in a different arrangement are not the same backup.
fn checksum_of(folder: &Path) -> Result<(String, u64), Error> {
    let mut files = Vec::new();
    collect(folder, folder, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (name, bytes) in &files {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(bytes);
        hasher.update([0]);
    }
    Ok((hex::encode(hasher.finalize()), files.len() as u64))
}

fn collect(root: &Path, dir: &Path, into: &mut Vec<(String, Vec<u8>)>) -> Result<(), Error> {
    let entries = std::fs::read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == CHECKSUM_FILE) {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, into)?;
            continue;
        }
        let name = path
            .strip_prefix(root)
            .map_err(|error| Error::Plan(error.to_string()))?
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(&path).map_err(|source| Error::Io { path, source })?;
        into.push((name, bytes));
    }
    Ok(())
}
/// Write the size, the file count and the checksum once the folder is complete.
///
/// `backup.json` has to be in the folder before the count is taken, because
/// the count is of the folder a restore will read, checksum file aside.
pub(crate) fn seal(folder: &Path, mut taken: Backup) -> Result<Backup, Error> {
    if !folder.join("backup.json").is_file() {
        write_metadata(folder, &taken)?;
    }
    let (bytes, files) = measure(folder);
    taken.bytes = bytes;
    taken.files = files;
    write_metadata(folder, &taken)?;
    write_checksum(folder, taken.files)?;
    Ok(taken)
}

/// The version the stack in `dir` runs, when its `release.json` says.
pub(crate) fn installed_version(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("release.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("version")
        .and_then(|version| version.as_str())
        .map(str::to_string)
}

/// Everything a folder holds, in bytes, and how many files that is.
fn measure(folder: &Path) -> (u64, u64) {
    let mut bytes = 0;
    let mut files = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // The checksum is written after this count, and `checksum_of` leaves
            // it out. A later seal (a sealed secret) must use the same count.
            if path.file_name().is_some_and(|name| name == CHECKSUM_FILE) {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    files += 1;
                    bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                }
                Err(_) => {}
            }
        }
    }
    (bytes, files)
}
