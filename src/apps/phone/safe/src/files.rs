//! One file for each name, on Android: there whole, or as it was before.

use std::{
    fs::{self, File},
    io::{ErrorKind, Result, Write as _},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// The start of the names a `put` of `path` writes under before it is done.
fn beside(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}.next-")
}

/// Puts `bytes` in `path`, in the place of what was there, in one step. Each
/// call writes under a name of its own first, so two at once do not mix.
pub(crate) fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    let count = WRITTEN.fetch_add(1, Ordering::Relaxed);
    let next = path.with_file_name(format!("{}{}-{count}", beside(path), process::id()));
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let put = File::create(&next)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&next, path));
    if put.is_err() {
        // What it holds is encrypted, and `remove` looks for it again.
        let _ = fs::remove_file(&next);
    }
    put
}

/// Removes `path` and what a `put` that was cut off left beside it.
pub(crate) fn remove(path: &Path) -> Result<()> {
    let beside = beside(path);
    let left: Vec<PathBuf> = match path.parent().map(fs::read_dir) {
        Some(Ok(entries)) => entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|each| {
                each.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&beside))
            })
            .collect(),
        _ => Vec::new(),
    };
    for each in left.iter().map(PathBuf::as_path).chain([path]) {
        match fs::remove_file(each) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("phone-safe-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn names(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .expect("the folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into()
            })
            .collect()
    }

    #[test]
    fn many_at_once_leave_one_of_them_whole() {
        let folder = folder("many");
        let path = folder.join("ab12");
        std::thread::scope(|scope| {
            for n in 0..16_u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        put(path, &vec![n; 4096]).expect("it is put");
                        let read = fs::read(path).expect("it is always there");
                        assert_eq!(read.len(), 4096);
                        assert!(read.iter().all(|byte| *byte == read[0]), "one of them");
                    }
                });
            }
        });
        assert_eq!(names(&folder), ["ab12"]);
        fs::remove_dir_all(&folder).expect("the folder goes");
    }

    #[test]
    fn removing_takes_what_was_cut_off_and_nothing_of_another() {
        let folder = folder("cut");
        put(&folder.join("ab12"), b"one").expect("one");
        put(&folder.join("cd34"), b"two").expect("two");
        fs::write(folder.join("ab12.next-1-1"), b"half").expect("a half");
        remove(&folder.join("ab12")).expect("it goes");
        assert_eq!(names(&folder), ["cd34"]);
        remove(&folder.join("ab12")).expect("nothing there is no error");
        fs::remove_dir_all(&folder).expect("the folder goes");
    }
}
