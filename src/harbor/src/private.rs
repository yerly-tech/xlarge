//! Whose folder Harbor keeps secrets, backups and data in, on Windows.
//!
//! A Windows owner can always change the access list of what they own, so a
//! list with one account in it is only as good as the owner of the folder and
//! of what is in it. The decisions are here, apart from Windows, so every
//! system tests them; the calls that read an owner and set a list are in
//! `windows.rs`. On other systems a folder's mode says who may use it.
//!
//! A backup folder can be more than ours: a whole disk, or a folder somebody
//! keeps other things in. Then its own list or mode stays as it is, and so does
//! everything in it that this tool did not name; each backup in it is private
//! by itself. On Linux and macOS more than one account may keep backups in one
//! folder: a run changes and removes only those of the account it runs as.

#[cfg(windows)]
pub(crate) mod windows;

#[cfg(test)]
pub(crate) mod tests;

use std::path::{Path, PathBuf};

use crate::Error;
use crate::backup::is_own;

/// What a private folder holds, which says who may own it and how far to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// What this tool writes: secrets.
    Secrets,
    /// A folder for each backup. Only what has a name this tool gives is looked
    /// at. The files directly in a backup are looked at too: its record, its
    /// checksum and its export are what this tool goes by.
    Backups,
    /// What the three services write, each as an account of its own.
    Data,
}

/// Create a private folder, or take the one that is there, before anything is
/// written into it or believed of what it holds.
pub(crate) fn take(path: &Path, holds: Holds) -> Result<(), Error> {
    if holds == Holds::Backups && shared(path) {
        return take_shared(path);
    }
    #[cfg(windows)]
    return windows::take(path, holds);
    #[cfg(not(windows))]
    {
        let _ = holds;
        crate::install::private_folder(path)
    }
}

/// The same questions as [`take`], with nothing created and nothing changed.
/// A folder that is not there yet has nothing wrong with it.
pub(crate) fn look(path: &Path, holds: Holds) -> Result<(), Error> {
    #[cfg(windows)]
    return windows::look(path, holds);
    #[cfg(not(windows))]
    match holds {
        Holds::Backups => unix::look(path),
        Holds::Secrets | Holds::Data => Ok(()),
    }
}

/// Whose an entry of a backup folder is, to the account that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// Its own: made private, counted, and removed when its turn comes.
    Own,
    /// Listed and believed, and never changed or removed.
    Believed,
    /// Another account's, added where everybody may add: not believed either.
    Alone,
}

/// Whose one backup is, asked where it is read: in a shared folder another
/// account can add one at any time. On Windows one that is not ours is refused.
pub(crate) fn whose(backup: &Path) -> Result<Whose, Error> {
    #[cfg(windows)]
    return windows::one(backup).map(|()| Whose::Own);
    #[cfg(not(windows))]
    Ok(unix::whose(backup))
}

/// Whether two backups have the same owner. A drive that keeps no owners gives
/// all of them one, which need not be the account that wrote them.
pub(crate) fn same_owner(one: &Path, other: &Path) -> bool {
    #[cfg(windows)]
    {
        // `whose` has refused what is not ours.
        let _ = (one, other);
        true
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = |path: &Path| path.symlink_metadata().ok().map(|found| found.uid());
        owner(one).is_some_and(|uid| owner(other) == Some(uid))
    }
}

/// A folder that stays where it is.
pub(crate) struct Held {
    #[cfg(windows)]
    _folder: std::fs::File,
}

impl Held {
    /// Let it be renamed or removed again.
    pub(crate) fn release(self) {}
}

/// Keep a folder in its place while it is written or read back: on Windows
/// nobody can rename it, or a folder it is in, until this is released.
/// Elsewhere [`look`] has refused a folder where others could.
pub(crate) fn hold(folder: &Path) -> Result<Held, Error> {
    #[cfg(windows)]
    return Ok(Held {
        _folder: windows::hold(folder)?,
    });
    #[cfg(not(windows))]
    {
        let _ = folder;
        Ok(Held {})
    }
}

/// Whether a backup folder is used for other things too: it is a whole disk,
/// every account may add to it, or it holds something under a name this tool
/// does not give.
fn shared(path: &Path) -> bool {
    #[cfg(not(windows))]
    if unix::everybody_adds(path) {
        return true;
    }
    is_root(path)
        || std::fs::read_dir(path).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| !is_own(&entry.file_name().to_string_lossy()))
        })
}

/// Whether this is the top of a disk.
fn is_root(path: &Path) -> bool {
    #[cfg(windows)]
    return std::path::absolute(path).is_ok_and(|full| full.parent().is_none());
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        match (path.metadata(), path.join("..").metadata()) {
            (Ok(here), Ok(above)) => here.dev() != above.dev() || here.ino() == above.ino(),
            _ => false,
        }
    }
}

/// What in a backup folder has a name this tool gives.
fn own_in(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut own = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if is_own(&entry.file_name().to_string_lossy()) {
            own.push(entry.path());
        }
    }
    Ok(own)
}

/// Make each of our backups in a shared folder private, and nothing else in it.
fn take_shared(path: &Path) -> Result<(), Error> {
    look(path, Holds::Backups)?;
    let own = own_in(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    for entry in own {
        #[cfg(not(windows))]
        unix::close(&entry)?;
        // A link has been refused.
        #[cfg(windows)]
        match entry.symlink_metadata() {
            Ok(found) if found.is_dir() => take(&entry, Holds::Secrets)?,
            Ok(found) if found.is_file() => crate::install::private_file(&entry)?,
            _ => {}
        }
    }
    look(path, Holds::Backups)
}

/// Who may change what is in a backup folder, by its mode and the owners.
#[cfg(not(windows))]
mod unix {
    use super::{Whose, rule, shared};
    use crate::Error;
    use std::fs::{File, Metadata, Permissions};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;

    /// `O_NOFOLLOW`, which std does not name: a link is not opened.
    const NO_FOLLOW: i32 = if cfg!(target_os = "linux") {
        if cfg!(any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc64"
        )) {
            0o100_000
        } else {
            0o400_000
        }
    } else {
        0x100
    };

    /// A folder of ours alone is closed when it is taken. A shared one is not,
    /// so nobody else may be able to rename or remove what is in it.
    pub(super) fn look(path: &Path) -> Result<(), Error> {
        let Ok(folder) = path.metadata() else {
            return Ok(());
        };
        if rule::anybody_moves(folder.mode()) && shared(path) {
            return Err(Error::Folder {
                path: path.to_path_buf(),
                code: rule::SHARED,
            });
        }
        Ok(())
    }

    pub(super) fn everybody_adds(folder: &Path) -> bool {
        folder
            .metadata()
            .is_ok_and(|found| rule::everybody_adds(found.mode()))
    }

    pub(super) fn whose(path: &Path) -> Whose {
        let folder = path.parent().and_then(|folder| folder.metadata().ok());
        match (folder, path.symlink_metadata()) {
            (Some(folder), Ok(found)) => rule::whose(this_account(), found.uid(), folder.mode()),
            _ => Whose::Believed,
        }
    }

    /// Whether what is under this name, if anything, may be believed or taken
    /// away.
    pub(super) fn entry(path: &Path) -> Result<(), Error> {
        match whose(path) {
            Whose::Alone => Err(Error::Folder {
                path: path.to_path_buf(),
                code: rule::OWNER,
            }),
            Whose::Own | Whose::Believed => Ok(()),
        }
    }

    /// Make an entry of this account's private. Another account's and a link
    /// are left as they are, and so is a file that has a second name: that one
    /// may be anywhere.
    pub(super) fn close(path: &Path) -> Result<(), Error> {
        let failed = |source| Error::Io {
            path: path.to_path_buf(),
            source,
        };
        let ours = |found: &Metadata| {
            found.uid() == this_account()
                && (found.is_dir() || (found.is_file() && found.nlink() == 1))
        };
        if !path.symlink_metadata().is_ok_and(|found| ours(&found)) {
            return Ok(());
        }
        // The mode is changed on what was opened, not on the path again.
        let open = File::options()
            .read(true)
            .custom_flags(NO_FOLLOW)
            .open(path)
            .map_err(failed)?;
        let found = open.metadata().map_err(failed)?;
        if !ours(&found) {
            return Ok(());
        }
        let mode = if found.is_dir() { 0o700 } else { 0o600 };
        open.set_permissions(Permissions::from_mode(mode))
            .map_err(failed)
    }

    // unsafe_code: std does not say which account a process runs as.
    #[allow(unsafe_code)]
    fn this_account() -> u32 {
        unsafe extern "C" {
            safe fn geteuid() -> u32;
        }
        geteuid()
    }
}

/// Whether everything in one backup, however deep, may be read back or
/// removed. For the one backup that is, not for each one a folder holds.
/// Elsewhere than on Windows the backup's own folder keeps others out of it.
pub(crate) fn whole(folder: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    return windows::whole(folder);
    #[cfg(not(windows))]
    unix::entry(folder)
}

/// Whether what is under one name, if anything, may be taken away.
pub(crate) fn entry(path: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    return windows::entry(path);
    #[cfg(not(windows))]
    unix::entry(path)
}

/// The decisions, on every system. Each uses its own half; the tests use both.
#[cfg_attr(not(test), allow(dead_code))]
mod rule {
    use super::{Holds, Whose};
    use std::path::Path;

    /// Each reason something is not used, as a dictionary code.
    pub(super) const LINK: &str = "harbor.error.folder.link";
    pub(super) const DISK: &str = "harbor.error.folder.disk";
    pub(super) const FILE: &str = "harbor.error.folder.file";
    pub(super) const OWNER: &str = "harbor.error.folder.owner";
    pub(super) const CLOSED: &str = "harbor.error.folder.closed";
    pub(super) const ELEVATE: &str = "harbor.error.folder.administrators";
    pub(super) const DRIVE: &str = "harbor.error.folder.drive";
    pub(super) const NETWORK: &str = "harbor.error.folder.network";
    pub(super) const SHARED: &str = "harbor.error.folder.shared";

    /// Whether a mode lets others rename and remove what is in the folder: they
    /// may write in it, and it does not keep each entry for its owner, as
    /// `/tmp` does.
    pub(super) fn anybody_moves(mode: u32) -> bool {
        mode & 0o022 != 0 && mode & 0o1000 == 0
    }

    /// Whether a mode lets others add to the folder and keeps each entry for its
    /// owner.
    pub(super) fn everybody_adds(mode: u32) -> bool {
        mode & 0o022 != 0 && mode & 0o1000 != 0
    }

    /// Whose an entry is: `me` runs, `owner` owns it, and `folder` is the mode
    /// of the folder it is in. Root's is believed everywhere.
    pub(super) fn whose(me: u32, owner: u32, folder: u32) -> Whose {
        if owner == me {
            Whose::Own
        } else if owner != 0 && everybody_adds(folder) {
            Whose::Alone
        } else {
            Whose::Believed
        }
    }

    /// Whether a folder's access list lets another account remove or rename what
    /// is in it: by the right to delete children, or by the right to change the
    /// list or the owner. This account, Administrators, SYSTEM and Windows' own
    /// installer may. `None` when the bytes are not an access list.
    pub(super) fn others_move(list: &[u8], me: &[u8]) -> Option<bool> {
        // FILE_DELETE_CHILD, WRITE_DAC, WRITE_OWNER and GENERIC_ALL.
        const MOVES: u32 = 0x0040 | 0x0004_0000 | 0x0008_0000 | 0x1000_0000;
        const INHERIT_ONLY: u8 = 8;
        let short = |at: usize| {
            let two = list.get(at..at + 2)?;
            Some(usize::from(u16::from_le_bytes(two.try_into().ok()?)))
        };
        let mut at = 8;
        for _ in 0..short(4)? {
            let size = short(at + 2)?;
            let entry = list.get(at..at + size)?;
            let (kind, flags) = (*entry.first()?, *entry.get(1)?);
            let rights = u32::from_le_bytes(entry.get(4..8)?.try_into().ok()?);
            // The kinds that refuse give nobody a right.
            let gives = !matches!(kind, 1 | 6 | 10 | 12) && flags & INHERIT_ONLY == 0;
            if gives && rights & MOVES != 0 {
                // The two kinds a folder has name the account here. Any other
                // is taken to be another account's.
                let who = match kind {
                    0 | 9 => entry.get(8..16 + 4 * usize::from(*entry.get(9)?))?,
                    _ => &[],
                };
                if !ours(who, me) && who != TRUSTED_INSTALLER {
                    return Some(true);
                }
            }
            at += size;
        }
        Some(false)
    }

    /// `S-1-5-32-544`, the Administrators group, as Windows stores it.
    pub(super) const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];

    /// `S-1-5-18`, the SYSTEM account.
    pub(super) const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

    /// Windows' own installer, `NT SERVICE\TrustedInstaller`, which owns the top
    /// of the disk Windows is on.
    pub(super) const TRUSTED_INSTALLER: [u8; 32] = [
        1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 181, 137, 251, 56, 25, 132, 194, 203, 92, 108, 35,
        109, 87, 0, 119, 110, 192, 2, 100, 135,
    ];

    /// The accounts of the three services, `NT SERVICE\<name>`. Windows makes
    /// each from its service's name alone: `S-1-5-80` and the SHA-1 of the
    /// name in capitals, so it is the same on every machine and is known
    /// before the service is made. A test asks Windows for each.
    pub(super) const SERVICES: [(&str, [u8; 32]); 3] = [
        (
            "xlarge-database",
            [
                1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 45, 39, 211, 178, 18, 44, 119, 53, 79, 231,
                67, 94, 235, 131, 90, 92, 30, 60, 14, 111,
            ],
        ),
        (
            "xlarge-server",
            [
                1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 117, 0, 21, 83, 190, 196, 252, 10, 17, 220,
                117, 195, 165, 144, 205, 151, 32, 97, 57, 200,
            ],
        ),
        (
            "xlarge-caddy",
            [
                1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 30, 72, 43, 38, 98, 123, 107, 21, 117, 214,
                181, 40, 173, 121, 51, 203, 175, 188, 148, 252,
            ],
        ),
    ];

    /// What is at a path, a link not followed.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum What {
        Folder,
        File,
        /// A symbolic link or a junction: the name of some other place.
        Link,
        /// A folder whose content is another disk's.
        Disk,
    }

    /// What was found at a path.
    #[derive(Debug, Clone, Copy)]
    pub(super) struct Found<'a> {
        pub(super) what: What,
        /// The owner's SID, byte for byte. Empty when there is none.
        pub(super) owner: &'a [u8],
    }

    /// What the drive under a folder does with owners.
    #[derive(Debug, Clone, Copy)]
    pub(super) struct Drive {
        /// It keeps an owner and an access list for each file. FAT and exFAT
        /// do not.
        pub(super) keeps_owners: bool,
        /// It is another machine's.
        pub(super) network: bool,
        /// The folder is the top of it, and is asked about to keep backups in.
        pub(super) top: bool,
    }

    /// Why what was found is not used, or `None` when it is. `me` is the SID of
    /// the account running the tool.
    pub(super) fn refusal(found: Found<'_>, me: &[u8]) -> Option<&'static str> {
        match found.what {
            What::Link => Some(LINK),
            What::Disk => Some(DISK),
            What::File => Some(FILE),
            What::Folder if ours(found.owner, me) => None,
            What::Folder => Some(OWNER),
        }
    }

    /// The same for the private folder itself, where the drive has a say: one
    /// that keeps no owners names one for everything, and it is nobody here.
    pub(super) fn refusal_on(found: Found<'_>, drive: Drive, me: &[u8]) -> Option<&'static str> {
        match refusal(found, me) {
            Some(code) if code != OWNER => Some(code),
            foreign if drive.network && (foreign.is_some() || !drive.keeps_owners) => Some(NETWORK),
            _ if !drive.keeps_owners => Some(DRIVE),
            Some(_) if drive.top && found.owner == TRUSTED_INSTALLER => None,
            other => other,
        }
    }

    /// The same for what is in the folder. Most of that is files, and what the
    /// services wrote is theirs.
    pub(super) fn refusal_in(found: Found<'_>, holds: Holds, me: &[u8]) -> Option<&'static str> {
        let what = match found.what {
            What::File => What::Folder,
            other => other,
        };
        let code = refusal(Found { what, ..found }, me);
        let service = || SERVICES.iter().any(|(_, sid)| sid == found.owner);
        if code == Some(OWNER) && holds == Holds::Data && service() {
            return None;
        }
        code
    }

    /// The same for what a backup copied from the data folder. A link this
    /// account copied is part of that data; nothing here follows it.
    pub(super) fn refusal_copied(found: Found<'_>, me: &[u8]) -> Option<&'static str> {
        (!ours(found.owner, me)).then_some(OWNER)
    }

    fn ours(owner: &[u8], me: &[u8]) -> bool {
        !owner.is_empty() && [me, &ADMINISTRATORS, &SYSTEM].contains(&owner)
    }

    /// Why a folder that did not let this account in is not used. `owner` is
    /// empty when that could not be read either. Administrators may always
    /// change what is theirs, so this account is not running as one.
    pub(super) fn closed(owner: &[u8], me: &[u8]) -> &'static str {
        if owner == ADMINISTRATORS {
            ELEVATE
        } else if owner.is_empty() || ours(owner, me) {
            CLOSED
        } else {
            OWNER
        }
    }

    /// Why a folder could not be made private, when the reason is that it is
    /// on another machine: Windows' own numbers for a call that is not known
    /// there, for a refusal, and for an owner or a list that is not taken.
    pub(super) fn not_kept(error: Option<i32>, network: bool) -> Option<&'static str> {
        (network && matches!(error, Some(1 | 5 | 50 | 1307 | 1336 | 1337 | 1338)))
            .then_some(NETWORK)
    }

    /// Whether a link leads to a whole disk, which is how Windows mounts one on
    /// a folder, and not to a folder.
    pub(super) fn is_disk(target: &Path) -> bool {
        let name = target.as_os_str().as_encoded_bytes();
        [&br"\\?\Volume{"[..], br"\??\Volume{"].iter().any(|start| {
            name.get(..start.len())
                .is_some_and(|given| given.eq_ignore_ascii_case(start))
        })
    }
}
