//! Whose folder Harbor keeps secrets and backups in, on Windows.
//!
//! A Windows owner can always change the access list of what they own, so a
//! list with one account in it is only as good as the folder's owner. The
//! decision is here, apart from Windows, so every system tests it; the calls
//! that read an owner and set a list are in `windows.rs`.

#[cfg(windows)]
pub(crate) mod windows;

#[cfg(test)]
mod tests;

/// `S-1-5-32-544`, the Administrators group, as Windows stores it.
#[cfg(any(windows, test))]
const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];

/// `S-1-5-18`, the SYSTEM account.
#[cfg(any(windows, test))]
const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

/// What was found at the path of a private folder.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy)]
struct Found<'a> {
    /// A symbolic link or a junction: the name of some other place.
    link: bool,
    /// A folder, and not a link to one.
    folder: bool,
    /// The owner's SID, byte for byte. Empty when there is none.
    owner: &'a [u8],
}

/// Why what was found is not used, as a dictionary code, or `None` when it is.
/// `me` is the SID of the account running the tool.
#[cfg(any(windows, test))]
fn refusal(found: Found<'_>, me: &[u8]) -> Option<&'static str> {
    if found.link {
        Some("harbor.error.folder.link")
    } else if !found.folder {
        Some("harbor.error.folder.file")
    } else if found.owner.is_empty() || ![me, &ADMINISTRATORS, &SYSTEM].contains(&found.owner) {
        Some("harbor.error.folder.owner")
    } else {
        None
    }
}
