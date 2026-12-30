//! Whose folder Harbor keeps secrets, backups and data in, on Windows.
//!
//! A Windows owner can always change the access list of what they own, so a
//! list with one account in it is only as good as the owner of the folder and
//! of what is in it. The decisions are here, apart from Windows, so every
//! system tests them; the calls that read an owner and set a list are in
//! `windows.rs`. On other systems a folder's mode says who may use it, and
//! only [`take`] does anything.

#[cfg(windows)]
pub(crate) mod windows;

#[cfg(test)]
pub(crate) mod tests;

use std::path::Path;

use crate::Error;

/// What a private folder holds, which says who may own it and how far to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// What this tool writes: secrets.
    Secrets,
    /// A folder for each backup. The files directly in one are looked at too:
    /// its record, its checksum and its export are what this tool goes by.
    Backups,
    /// What the three services write, each as an account of its own.
    Data,
}

/// Create a private folder, or take the one that is there, before anything is
/// written into it or believed of what it holds.
pub(crate) fn take(path: &Path, holds: Holds) -> Result<(), Error> {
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
    {
        let _ = (path, holds);
        Ok(())
    }
}

/// Whether everything in one backup, however deep, may be read back or
/// removed. For the one backup that is, not for each one a folder holds.
pub(crate) fn whole(folder: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    return windows::whole(folder);
    #[cfg(not(windows))]
    {
        let _ = folder;
        Ok(())
    }
}

/// Whether what is under one name, if anything, may be taken away.
pub(crate) fn entry(path: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    return windows::entry(path);
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// The decisions, on every system that builds or tests them.
#[cfg(any(windows, test))]
mod rule {
    use super::Holds;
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

    /// `S-1-5-32-544`, the Administrators group, as Windows stores it.
    pub(super) const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];

    /// `S-1-5-18`, the SYSTEM account.
    pub(super) const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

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
