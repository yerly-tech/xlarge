//! Where a backup goes, how long it is kept, and how it comes back
//! (spec 182, task 8).
//!
//! A share is a folder. S3 is a trait, and the only store a test builds keeps
//! the bytes in memory. Retention is seven daily, four weekly and twelve
//! monthly. `verify` copies a backup into a throwaway folder and counts it.
//! Compose and native write the same two parts, so either restores onto the
//! other. Secrets are sealed with the passphrase in [`crate::secrets`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, NaiveDateTime, Utc};
use serde::Serialize;

use crate::Error;
use crate::backup::{self, Backup};
use crate::install;
use crate::private;
use crate::secrets::{self, SecretFile};

/// Seven daily, four weekly, twelve monthly. The default the spec names.
pub const DAILY: usize = 7;
pub const WEEKLY: usize = 4;
pub const MONTHLY: usize = 12;

/// A verified backup older than this is a warning.
pub const VERIFY_WITHIN_DAYS: i64 = 7;

/// How many of each tier to keep. The newest backup of a day, a week or a
/// month stands for that tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    /// Distinct days.
    pub daily: usize,
    /// Distinct ISO weeks.
    pub weekly: usize,
    /// Distinct months.
    pub monthly: usize,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            daily: DAILY,
            weekly: WEEKLY,
            monthly: MONTHLY,
        }
    }
}

/// The ids to keep. An id that is not a moment is kept: deleting a name this
/// build cannot read would be a guess.
pub fn keep(ids: &[String], policy: Retention) -> BTreeSet<String> {
    let mut dated = Vec::new();
    let mut kept = BTreeSet::new();
    for id in ids {
        match moment(id) {
            Some(time) => dated.push((id.clone(), time)),
            None => {
                kept.insert(id.clone());
            }
        }
    }
    dated.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    for id in take(&dated, policy.daily, |time| (time.year(), time.ordinal())) {
        kept.insert(id);
    }
    for id in take(&dated, policy.weekly, |time| {
        let week = time.iso_week();
        (week.year(), week.week())
    }) {
        kept.insert(id);
    }
    for id in take(&dated, policy.monthly, |time| (time.year(), time.month())) {
        kept.insert(id);
    }
    kept
}

/// The ids `keep` would drop.
pub fn prune(ids: &[String], policy: Retention) -> Vec<String> {
    let kept = keep(ids, policy);
    let mut drop = ids
        .iter()
        .filter(|id| !kept.contains(id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    drop.sort();
    drop
}

fn moment(id: &str) -> Option<DateTime<Utc>> {
    // The id ends in a literal `Z` (`backup::moment`). `DateTime::parse_from_str`
    // refuses a clock with no offset, so this is the naive clock pinned to UTC.
    NaiveDateTime::parse_from_str(id, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|time| time.and_utc())
}

fn take<K: Ord>(
    dated: &[(String, DateTime<Utc>)],
    count: usize,
    key: impl Fn(DateTime<Utc>) -> K,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut kept = Vec::new();
    for (id, time) in dated {
        if seen.insert(key(*time)) {
            kept.push(id.clone());
            if kept.len() == count {
                break;
            }
        }
    }
    kept
}

/// A place a backup can be copied to. A share is a path on this machine. S3
/// is named here and sent through [`ObjectStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A local folder.
    Folder(PathBuf),
    /// A second disk or a mounted network share. Still a path.
    Share(PathBuf),
    /// An S3-compatible bucket. The bytes go through [`ObjectStore`].
    S3 {
        /// The bucket name.
        bucket: String,
        /// The key prefix, without a leading slash.
        prefix: String,
    },
}

/// Bytes addressed by key. A test uses [`MemoryStore`]. No address is resolved.
pub trait ObjectStore {
    /// Write one object.
    fn put(&mut self, key: &str, bytes: &[u8]) -> Result<(), String>;
    /// Read one object.
    fn get(&self, key: &str) -> Result<Vec<u8>, String>;
    /// The keys that start with `prefix`.
    fn list(&self, prefix: &str) -> Result<Vec<String>, String>;
    /// Remove one object.
    fn delete(&mut self, key: &str) -> Result<(), String>;
}

/// The objects a test put. Nothing leaves the process.
#[derive(Debug, Default)]
pub struct MemoryStore {
    objects: BTreeMap<String, Vec<u8>>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many objects are held.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

impl ObjectStore for MemoryStore {
    fn put(&mut self, key: &str, bytes: &[u8]) -> Result<(), String> {
        if key.is_empty() || key.contains("..") {
            return Err("the object key is not usable".into());
        }
        self.objects.insert(key.to_string(), bytes.to_vec());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, String> {
        self.objects
            .get(key)
            .cloned()
            .ok_or_else(|| format!("there is no object {key}"))
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
        Ok(self
            .objects
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect())
    }

    fn delete(&mut self, key: &str) -> Result<(), String> {
        self.objects
            .remove(key)
            .map(|_| ())
            .ok_or_else(|| format!("there is no object {key}"))
    }
}

/// Copy a backup folder onto a share or a local folder. The destination is a
/// path. Nothing is opened on the network.
pub fn copy_to(folder: &Path, dest: &Path) -> Result<(), Error> {
    if !folder.is_dir() {
        return Err(Error::Usage(format!(
            "{} is not a backup folder",
            folder.display()
        )));
    }
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|source| Error::Io {
            path: dest.to_path_buf(),
            source,
        })?;
    }
    copy_tree(folder, dest)
}

/// Put every file of a backup into `store`, under `bucket` and `prefix`.
pub fn put_store(
    folder: &Path,
    bucket: &str,
    prefix: &str,
    store: &mut dyn ObjectStore,
) -> Result<(), Error> {
    if bucket.is_empty() || prefix.is_empty() {
        return Err(Error::Usage(
            "the bucket and the prefix are both needed".into(),
        ));
    }
    for (relative, bytes) in files_of(folder)? {
        let key = object_key(bucket, prefix, &relative);
        store.put(&key, &bytes).map_err(Error::Usage)?;
    }
    Ok(())
}

/// The reverse of [`put_store`]: write the objects back into `dest`.
pub fn get_store(
    bucket: &str,
    prefix: &str,
    store: &dyn ObjectStore,
    dest: &Path,
) -> Result<(), Error> {
    let root = object_key(bucket, prefix, "");
    let keys = store.list(&root).map_err(Error::Usage)?;
    if keys.is_empty() {
        return Err(Error::Usage(format!(
            "the store has nothing under {bucket}/{prefix}"
        )));
    }
    for key in keys {
        let relative = key
            .strip_prefix(&root)
            .ok_or_else(|| Error::Usage(format!("{key} is not under the prefix")))?;
        let bytes = store.get(&key).map_err(Error::Usage)?;
        let path = dest.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| Error::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        install::write_private(&path, &bytes)?;
    }
    Ok(())
}

fn object_key(bucket: &str, prefix: &str, relative: &str) -> String {
    if relative.is_empty() {
        format!("{bucket}/{prefix}/")
    } else {
        format!("{bucket}/{prefix}/{relative}")
    }
}

/// What a throwaway restore counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Drill {
    /// The backup's name.
    pub id: String,
    /// Files in the copy, checksum file aside, as the backup records them.
    pub files: u64,
    /// Bytes, as the backup records them.
    pub bytes: u64,
}

/// Copy `id` into `workspace`, check its checksum, and count. The copy is the
/// throwaway. This does not start a database.
pub fn verify_into(backup_dir: &Path, id: &str, workspace: &Path) -> Result<Drill, Error> {
    let source = backup::folder_of(backup_dir, id)?;
    // The copy below belongs to this account whoever owned the original.
    private::whole(&source)?;
    let dest = workspace.join(id);
    copy_to(&source, &dest)?;
    backup::verify(&dest)?;
    let text = std::fs::read_to_string(dest.join("backup.json")).map_err(|source| Error::Io {
        path: dest.join("backup.json"),
        source,
    })?;
    let backup: Backup = serde_json::from_str(&text)?;
    Ok(Drill {
        id: backup.id,
        files: backup.files,
        bytes: backup.bytes,
    })
}

/// [`verify_into`] a throwaway folder beside the backups, which is removed
/// again. A backup folder that is refused is left as it is.
pub fn verify_beside(backup_dir: &Path, id: &str) -> Result<Drill, Error> {
    backup::folder_of(backup_dir, id)?;
    let workspace = backup_dir.join(format!(".verify-{id}"));
    let held = backup::start(&workspace)?;
    let drill = verify_into(backup_dir, id, &workspace);
    held.release();
    let _ = std::fs::remove_dir_all(&workspace);
    drill
}

/// Whether the last verified backup is too old, or there has never been one.
pub fn verified_is_stale(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    match last {
        None => true,
        Some(last) => (now - last).num_days() > VERIFY_WITHIN_DAYS,
    }
}

/// Which runtime wrote a backup. Both write `database.xlarge` and `files/`,
/// so a restore does not need this to put the bytes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeKind {
    /// Docker or Podman.
    Compose,
    /// The operating system's own services.
    Native,
}

impl RuntimeKind {
    /// The word written in `runtime.txt`.
    pub fn code(self) -> &'static str {
        match self {
            RuntimeKind::Compose => "compose",
            RuntimeKind::Native => "native",
        }
    }

    /// Read the word.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "compose" => Some(RuntimeKind::Compose),
            "native" => Some(RuntimeKind::Native),
            _ => None,
        }
    }
}

/// Put a backup's database export and files onto a runtime's data folder.
/// Compose and native take the same two parts.
pub fn place(backup: &Path, files_dir: &Path, database_file: &Path) -> Result<(), Error> {
    let from_files = backup.join("files");
    let from_db = backup.join("database.xlarge");
    if !from_db.is_file() {
        return Err(Error::Usage(format!(
            "{} has no database export",
            backup.display()
        )));
    }
    if files_dir.exists() {
        std::fs::remove_dir_all(files_dir).map_err(|source| Error::Io {
            path: files_dir.to_path_buf(),
            source,
        })?;
    }
    if from_files.is_dir() {
        copy_tree(&from_files, files_dir)?;
    } else {
        std::fs::create_dir_all(files_dir).map_err(|source| Error::Io {
            path: files_dir.to_path_buf(),
            source,
        })?;
    }
    if let Some(parent) = database_file.parent() {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut export = std::fs::File::open(&from_db).map_err(|source| Error::Io {
        path: from_db.clone(),
        source,
    })?;
    let mut placed = install::new_private_file(database_file)?;
    std::io::copy(&mut export, &mut placed).map_err(|source| Error::Io {
        path: database_file.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// The reverse of [`place`]: a runtime's data folder becomes a backup folder
/// either runtime can read.
pub fn pack(files_dir: &Path, database_file: &Path, backup: &Path) -> Result<(), Error> {
    if backup.exists() {
        std::fs::remove_dir_all(backup).map_err(|source| Error::Io {
            path: backup.to_path_buf(),
            source,
        })?;
    }
    std::fs::create_dir_all(backup).map_err(|source| Error::Io {
        path: backup.to_path_buf(),
        source,
    })?;
    if files_dir.is_dir() {
        copy_tree(files_dir, &backup.join("files"))?;
    }
    std::fs::copy(database_file, backup.join("database.xlarge")).map_err(|source| Error::Io {
        path: database_file.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Write which runtime made this folder. A restore does not require the file.
pub fn mark_runtime(backup: &Path, kind: RuntimeKind) -> Result<(), Error> {
    let path = backup.join("runtime.txt");
    std::fs::write(&path, kind.code()).map_err(|source| Error::Io { path, source })
}

/// The marker, when the folder has one.
pub fn runtime_of(backup: &Path) -> Option<RuntimeKind> {
    let text = std::fs::read_to_string(backup.join("runtime.txt")).ok()?;
    RuntimeKind::parse(&text)
}

/// Seal `files` into `secrets.enc` and recompute the backup's checksum.
pub fn protect(folder: &Path, passphrase: &str, files: &[SecretFile]) -> Result<(), Error> {
    let sealed = secrets::seal(passphrase, files)?;
    install::write_private(&folder.join("secrets.enc"), &sealed)?;
    let meta = folder.join("backup.json");
    let text = std::fs::read_to_string(&meta).map_err(|source| Error::Io {
        path: meta.clone(),
        source,
    })?;
    let taken: Backup = serde_json::from_str(&text)?;
    backup::seal(folder, taken)?;
    Ok(())
}

/// Open `secrets.enc` with the passphrase.
pub fn open_protected(folder: &Path, passphrase: &str) -> Result<Vec<SecretFile>, Error> {
    let path = folder.join("secrets.enc");
    let sealed = std::fs::read(&path).map_err(|source| Error::Io {
        path: path.clone(),
        source,
    })?;
    secrets::open(passphrase, &sealed)
}

/// The marker that the person has seen the passphrase. The passphrase is not
/// in the file.
pub fn confirm_passphrase(install_dir: &Path) -> Result<(), Error> {
    let path = install_dir.join("secrets").join("passphrase.confirmed");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(&path, b"").map_err(|source| Error::Io { path, source })
}

/// Delete the backups [`prune`] names, when `yes` is set. Without it, the
/// names are returned and the folders stay.
pub fn apply_retention(
    backup_dir: &Path,
    policy: Retention,
    yes: bool,
) -> Result<Vec<String>, Error> {
    // Chosen from what is there once nobody else can change it.
    if yes && backup_dir.is_dir() {
        private::take(backup_dir, private::Holds::Backups)?;
    }
    let listed = backup::list(backup_dir)?;
    let ids: Vec<String> = listed.entries.into_iter().map(|backup| backup.id).collect();
    let drop = prune(&ids, policy);
    if yes {
        backup::remove(backup_dir, &drop)?;
    }
    Ok(drop)
}

/// Whether [`confirm_passphrase`] has not been called. `doctor` says so.
pub fn passphrase_unconfirmed(install_dir: &Path) -> bool {
    !install_dir
        .join("secrets")
        .join("passphrase.confirmed")
        .is_file()
}

fn files_of(folder: &Path) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut out = Vec::new();
    collect(folder, folder, &mut out)?;
    out.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(out)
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
        if path.is_dir() {
            collect(root, &path, into)?;
            continue;
        }
        let name = path
            .strip_prefix(root)
            .map_err(|error| Error::Usage(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = std::fs::read(&path).map_err(|source| Error::Io { path, source })?;
        into.push((name, bytes));
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(to).map_err(|source| Error::Io {
        path: to.to_path_buf(),
        source,
    })?;
    let entries = std::fs::read_dir(from).map_err(|source| Error::Io {
        path: from.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: from.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest).map_err(|source| Error::Io {
                path: dest.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{BackupPlan, BackupRequest};
    use crate::fake::{FakeDocker, FakeSystem};
    use crate::manifest::{Images, PinnedImage, ReleaseManifest};

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "harbor-store-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    fn day(index: u32) -> String {
        let time = DateTime::parse_from_rfc3339("2025-01-01T03:00:00Z")
            .expect("a moment")
            .with_timezone(&Utc)
            + chrono::Duration::days(i64::from(index));
        time.format("%Y%m%dT%H%M%SZ").to_string()
    }

    #[test]
    fn retention_keeps_the_recent_days_and_drops_the_old_ones() {
        let ids: Vec<String> = (0..400).map(day).collect();
        let kept = keep(&ids, Retention::default());
        for index in 393..400 {
            assert!(
                kept.contains(&day(index)),
                "day {index} is one of the last seven"
            );
        }
        assert!(!kept.contains(&day(0)), "the first day is past a year");
        assert!(kept.len() <= DAILY + WEEKLY + MONTHLY);
        assert!(kept.len() >= DAILY);
        let dropped = prune(&ids, Retention::default());
        assert_eq!(dropped.len() + kept.len(), ids.len());
        assert!(!kept.contains("not-a-moment"));
        let mut odd = ids.clone();
        odd.push("not-a-moment".into());
        assert!(keep(&odd, Retention::default()).contains("not-a-moment"));
    }

    fn take_backup(root: &Path) -> (BackupRequest, String) {
        let install = root.join("install");
        std::fs::create_dir_all(&install).expect("install");
        let manifest = ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: "0.1.0".into(),
            images: Images {
                database: PinnedImage {
                    image: "surrealdb/surrealdb".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                },
                server: PinnedImage {
                    image: "ghcr.io/example/xlarge-server".into(),
                    digest: format!("sha256:{}", "b".repeat(64)),
                },
                caddy: PinnedImage {
                    image: "caddy".into(),
                    digest: format!("sha256:{}", "c".repeat(64)),
                },
            },
        };
        std::fs::write(
            install.join("release.json"),
            serde_json::to_string_pretty(&manifest).expect("json"),
        )
        .expect("release");
        let request = BackupRequest::new(install, root.join("backups"));
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let taken = backup::backup(&plan, &FakeDocker::default()).expect("backup");
        (request, taken.id)
    }

    #[test]
    fn a_share_is_a_copy_and_s3_is_the_memory_store() {
        let root = temp_folder("targets");
        let (request, id) = take_backup(&root);
        let folder = request.backup_dir.join(&id);
        let share = root.join("share").join(&id);
        copy_to(&folder, &share).expect("share");
        assert_eq!(
            std::fs::read(share.join("database.xlarge")).expect("share export"),
            std::fs::read(folder.join("database.xlarge")).expect("export")
        );

        let mut store = MemoryStore::new();
        put_store(&folder, "backups", &id, &mut store).expect("put");
        assert!(!store.is_empty());
        let restored = root.join("from-store");
        get_store("backups", &id, &store, &restored).expect("get");
        assert_eq!(
            std::fs::read(restored.join("database.xlarge")).expect("stored export"),
            std::fs::read(folder.join("database.xlarge")).expect("export")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_counts_a_copy_and_a_changed_byte_is_refused() {
        let root = temp_folder("drill");
        let (request, id) = take_backup(&root);
        let workspace = root.join("throwaway");
        let drill = verify_into(&request.backup_dir, &id, &workspace).expect("drill");
        assert_eq!(drill.id, id);
        assert!(drill.files >= 2);
        let copy = workspace.join(&id).join("database.xlarge");
        let mut bytes = std::fs::read(&copy).expect("export");
        bytes.push(b'x');
        std::fs::write(&copy, bytes).expect("tamper");
        assert!(verify_into(&request.backup_dir, &id, &root.join("again")).is_ok());
        assert!(backup::verify(&workspace.join(&id)).is_err());
        // What a drill that was stopped left is no reason to refuse the next.
        let beside = request.backup_dir.join(format!(".verify-{id}"));
        std::fs::create_dir_all(beside.join("left")).expect("left");
        assert_eq!(
            verify_beside(&request.backup_dir, &id).expect("drill"),
            drill
        );
        assert!(!beside.exists());
        for name in ["../drill", "", "20990101T000000Z"] {
            let _ = verify_beside(&request.backup_dir, name).expect_err("no such backup");
        }
        assert!(root.join("throwaway").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_compose_backup_restores_onto_native_and_back() {
        let root = temp_folder("cross");
        let compose = root.join("compose-backup");
        std::fs::create_dir_all(compose.join("files")).expect("files");
        std::fs::write(compose.join("files").join("note.txt"), b"row").expect("note");
        std::fs::write(compose.join("database.xlarge"), b"export-bytes").expect("db");
        mark_runtime(&compose, RuntimeKind::Compose).expect("mark");
        assert_eq!(runtime_of(&compose), Some(RuntimeKind::Compose));

        let native_files = root.join("native").join("files");
        let native_db = root.join("native").join("database.xlarge");
        place(&compose, &native_files, &native_db).expect("onto native");
        assert_eq!(
            std::fs::read(&native_db).expect("native db"),
            b"export-bytes"
        );
        assert_eq!(
            std::fs::read(native_files.join("note.txt")).expect("note"),
            b"row"
        );

        let packed = root.join("native-backup");
        pack(&native_files, &native_db, &packed).expect("pack");
        mark_runtime(&packed, RuntimeKind::Native).expect("mark");
        let compose_files = root.join("compose").join("files");
        let compose_db = root.join("compose").join("database.xlarge");
        std::fs::create_dir_all(root.join("compose")).expect("compose");
        std::fs::write(root.join("kept"), b"kept").expect("a file");
        std::fs::hard_link(root.join("kept"), &compose_db).expect("a second name");
        place(&packed, &compose_files, &compose_db).expect("back to compose");
        assert_eq!(std::fs::read(root.join("kept")).expect("kept"), b"kept");
        assert_eq!(
            std::fs::read(&compose_db).expect("compose db"),
            b"export-bytes"
        );
        assert_eq!(
            std::fs::read(compose_files.join("note.txt")).expect("note"),
            b"row"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_passphrase_seals_the_secrets_inside_the_backup() {
        let root = temp_folder("secrets");
        let (request, id) = take_backup(&root);
        let folder = request.backup_dir.join(&id);
        let files = vec![SecretFile {
            name: "db_password".into(),
            bytes: b"db-secret".to_vec(),
        }];
        protect(&folder, "shown once", &files).expect("protected");
        backup::verify(&folder).expect("the checksum covers the sealed secrets");
        assert_eq!(
            open_protected(&folder, "shown once").expect("opened"),
            files
        );
        assert!(open_protected(&folder, "other").is_err());
        assert!(passphrase_unconfirmed(&request.install_dir));
        confirm_passphrase(&request.install_dir).expect("confirmed");
        assert!(!passphrase_unconfirmed(&request.install_dir));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_verified_backup_older_than_a_week_is_stale() {
        let now = DateTime::parse_from_rfc3339("2026-06-08T12:00:00Z")
            .expect("now")
            .with_timezone(&Utc);
        assert!(verified_is_stale(None, now));
        let recent = now - chrono::Duration::days(7);
        assert!(!verified_is_stale(Some(recent), now));
        let old = now - chrono::Duration::days(8);
        assert!(verified_is_stale(Some(old), now));
    }
}
