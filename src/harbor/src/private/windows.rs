//! The Windows calls behind a private folder and a private file.
//!
//! std has no access lists, so these are Win32 calls. A folder is opened once,
//! without following a link, and its kind, its owner and its new list all
//! speak of that open handle, never of the path a second time. What is in it is
//! looked at the same way, before its list is set and again after, when nobody
//! else can add to it.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::ptr::null_mut;

use super::Holds;
use super::rule::{self, Drive, Found, What};
use crate::Error;

type Pointer = *mut c_void;

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER: u32 = 1;
const ACL_REVISION: u32 = 2;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SE_DACL_PROTECTED: u16 = 0x1000;
const SE_FILE_OBJECT: i32 = 1;
const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
const ONLY_THIS_LIST: u32 = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;

const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x0080;
const FILE_LIST_DIRECTORY: u32 = 0x0001;
const FILE_SHARE_READ: u32 = 0x0001;
const FILE_SHARE_WRITE: u32 = 0x0002;
/// Enough to read what something is and whose.
const LOOK: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES;
/// Enough to give it another access list as well.
const CHANGE: u32 = LOOK | WRITE_DAC;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

// Generic read and write alone cannot rename a staged directory or
// remove private files during pruning and purge.
const FILE_READ_WRITE: u32 = 0x0012_0089 | 0x0012_0116;
const DELETE: u32 = 0x0001_0000;
const FILE_TRAVERSE: u32 = 0x0020;
const FILE_DELETE_CHILD: u32 = 0x0040;
const OBJECT_INHERIT_ACE: u32 = 1;
const CONTAINER_INHERIT_ACE: u32 = 2;

/// A flag of a volume: its files have owners and access lists.
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
/// `GetDriveTypeW` for a drive letter that is another machine's folder.
const DRIVE_REMOTE: u32 = 4;

/// `SECURITY_ATTRIBUTES`.
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: Pointer,
    inherit_handle: i32,
}

// unsafe_code: std has no access lists; these are the Win32 calls below.
#[allow(unsafe_code)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Pointer;
    fn LocalFree(memory: Pointer) -> Pointer;
    fn CreateDirectoryW(name: *const u16, attributes: *const SecurityAttributes) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationByHandleW(
        file: Pointer,
        name: *mut u16,
        name_size: u32,
        serial: *mut u32,
        longest_component: *mut u32,
        flags: *mut u32,
        file_system: *mut u16,
        file_system_size: u32,
    ) -> i32;
}

// unsafe_code: std has no access lists; these are the Win32 calls below.
#[allow(unsafe_code)]
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Pointer, access: u32, token: *mut Pointer) -> i32;
    fn GetTokenInformation(
        token: Pointer,
        class: u32,
        information: Pointer,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn GetLengthSid(sid: Pointer) -> u32;
    fn InitializeAcl(acl: Pointer, length: u32, revision: u32) -> i32;
    fn AddAccessAllowedAceEx(
        acl: Pointer,
        revision: u32,
        flags: u32,
        access: u32,
        sid: Pointer,
    ) -> i32;
    fn InitializeSecurityDescriptor(descriptor: Pointer, revision: u32) -> i32;
    fn SetSecurityDescriptorOwner(descriptor: Pointer, owner: Pointer, defaulted: i32) -> i32;
    fn SetSecurityDescriptorDacl(
        descriptor: Pointer,
        present: i32,
        dacl: Pointer,
        defaulted: i32,
    ) -> i32;
    fn SetSecurityDescriptorControl(descriptor: Pointer, mask: u16, bits: u16) -> i32;
    fn GetSecurityInfo(
        handle: Pointer,
        object_type: i32,
        security_info: u32,
        owner: *mut Pointer,
        group: *mut Pointer,
        dacl: *mut Pointer,
        sacl: *mut Pointer,
        descriptor: *mut Pointer,
    ) -> u32;
    fn SetSecurityInfo(
        handle: Pointer,
        object_type: i32,
        security_info: u32,
        owner: Pointer,
        group: Pointer,
        dacl: Pointer,
        sacl: Pointer,
    ) -> u32;
}

/// Create the folder, or take the one that is there when its owner allows it,
/// and leave one account on its list. Existing children that inherit their
/// rights inherit the new list.
pub(crate) fn folder(path: &Path) -> Result<(), Error> {
    private_folder(path, None)
}

/// [`folder`], when what is in it already will be believed: refused when any of
/// that is another account's, and then nothing is changed.
pub(super) fn take(path: &Path, holds: Holds) -> Result<(), Error> {
    private_folder(path, Some(holds))
}

/// What [`take`] would say, with nothing created and nothing changed.
pub(super) fn look(path: &Path, holds: Holds) -> Result<(), Error> {
    let me = this_account(path)?;
    let top = holds == Holds::Backups && super::is_root(path);
    match opened(path, LOOK, &me, top) {
        Err(Error::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(folder) => {
            // One of ours alone is closed when it is taken. A shared one keeps
            // its list, so nobody else may take away what is in it.
            if holds == Holds::Backups
                && super::shared(path)
                && others_move(&folder, &me).map_err(|source| unread(path, source))?
            {
                return Err(refused(path, rule::SHARED));
            }
            inside(path, holds, &me)
        }
    }
}

/// Whether one backup, and what is directly in it, may be believed.
pub(super) fn one(backup: &Path) -> Result<(), Error> {
    ours(backup, &this_account(backup)?)
}

/// The folder, open so that nobody can rename it or a folder it is in while
/// this lives. Only an opening that reads the content keeps others from that,
/// and only when it does not share the right to delete.
pub(super) fn hold(folder: &Path) -> Result<File, Error> {
    File::options()
        .access_mode(LOOK | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)
        .map_err(|source| unread(folder, source))
}

/// Whether everything in a backup is this account's, Administrators' or
/// SYSTEM's, at every depth.
pub(super) fn whole(folder: &Path) -> Result<(), Error> {
    let me = this_account(folder)?;
    let decide = |found: Found<'_>| rule::refusal_copied(found, &me);
    if let Some(What::Folder) = checked(folder, &decide)? {
        each(folder, true, &decide)?;
    }
    Ok(())
}

/// Whether what is under this name, if anything, may be taken away.
pub(super) fn entry(path: &Path) -> Result<(), Error> {
    let me = this_account(path)?;
    checked(path, &|found| rule::refusal_in(found, Holds::Secrets, &me)).map(|_| ())
}

fn private_folder(path: &Path, holds: Option<Holds>) -> Result<(), Error> {
    let failed = |source: io::Error| match rule::not_kept(source.raw_os_error(), on_network(path)) {
        Some(code) => refused(path, code),
        None => unread(path, source),
    };
    let private = match holds {
        Some(Holds::Data) => Private::data(),
        _ => Private::folder(),
    }
    .map_err(failed)?;
    make(&std::path::absolute(path).map_err(failed)?, &private).map_err(failed)?;
    let me = private.account.sid_bytes();
    // A folder made just now is checked too: a drive that keeps no owners
    // accepts the call above and forgets what it was given.
    let folder = opened(path, CHANGE, &me, false)?;
    let look_inside = || holds.map_or(Ok(()), |holds| inside(path, holds, &me));
    // Before the list is set, so that a refusal leaves the folder as it was.
    look_inside()?;
    set_list(&folder, &private).map_err(failed)?;
    // And after, when nobody else can add to it any more.
    look_inside()
}

/// The folder at this path, open, when it may be used. `top` says that it is
/// the top of a disk and only what is in it will be made private.
fn opened(path: &Path, access: u32, me: &[u8], top: bool) -> Result<File, Error> {
    let failed = |source| unread(path, source);
    let folder = match open(path, access) {
        Ok(folder) => folder,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            // Who may not change it may still be told whose it is.
            let owner = open(path, LOOK)
                .and_then(|folder| owner(&folder))
                .unwrap_or_default();
            return Err(refused(path, rule::closed(&owner, me)));
        }
        Err(error) => return Err(failed(error)),
    };
    let owner = owner(&folder).map_err(failed)?;
    let found = Found {
        what: what(&folder, path).map_err(failed)?,
        owner: &owner,
    };
    match rule::refusal_on(found, drive(&folder, path, top), me) {
        Some(code) => Err(refused(path, code)),
        None => Ok(folder),
    }
}

/// Look at what is in a folder: at each entry. In a backup folder only at what
/// has a name this tool gives, and at each entry of that. Never at every file
/// below.
fn inside(folder: &Path, holds: Holds, me: &[u8]) -> Result<(), Error> {
    if holds != Holds::Backups {
        return each(folder, false, &|found| rule::refusal_in(found, holds, me));
    }
    for path in super::own_in(folder).map_err(|source| unlisted(folder, source))? {
        ours(&path, me)?;
    }
    Ok(())
}

/// Look at one entry of a backup folder, and at each entry of that.
fn ours(path: &Path, me: &[u8]) -> Result<(), Error> {
    let decide = |found: Found<'_>| rule::refusal_in(found, Holds::Backups, me);
    if let Some(What::Folder) = checked(path, &decide)? {
        each(path, false, &decide)?;
    }
    Ok(())
}

/// Ask `decide` about each entry, and when `deep` about everything below the
/// real folders among them. The first refusal is the answer, and it names the
/// entry.
fn each(
    folder: &Path,
    deep: bool,
    decide: &dyn Fn(Found<'_>) -> Option<&'static str>,
) -> Result<(), Error> {
    let failed = |source: io::Error| unlisted(folder, source);
    for entry in std::fs::read_dir(folder).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        if checked(&path, decide)? == Some(What::Folder) && deep {
            each(&path, deep, decide)?;
        }
    }
    Ok(())
}

/// What is at a path when `decide` lets it be used, or nothing when it is not
/// there: a service may remove a file of its own between two looks.
fn checked(
    path: &Path,
    decide: &dyn Fn(Found<'_>) -> Option<&'static str>,
) -> Result<Option<What>, Error> {
    let seen = open(path, LOOK).and_then(|file| Ok((what(&file, path)?, owner(&file)?)));
    match seen {
        Ok((what, owner)) => match decide(Found {
            what,
            owner: &owner,
        }) {
            Some(code) => Err(refused(path, code)),
            None => Ok(Some(what)),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(refused(path, rule::CLOSED))
        }
        Err(error) => Err(unread(path, error)),
    }
}

fn refused(path: &Path, code: &'static str) -> Error {
    Error::Folder {
        path: path.to_path_buf(),
        code,
    }
}

fn unlisted(folder: &Path, source: io::Error) -> Error {
    match source.kind() {
        io::ErrorKind::PermissionDenied => refused(folder, rule::CLOSED),
        _ => unread(folder, source),
    }
}

fn unread(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn this_account(path: &Path) -> Result<Vec<u8>, Error> {
    Account::current()
        .map(|account| account.sid_bytes())
        .map_err(|source| unread(path, source))
}

/// Replace the rights of a file with a single grant to the process user.
pub(crate) fn file(path: &Path) -> io::Result<()> {
    set_list(&open(path, CHANGE)?, &Private::file()?)
}

/// Create the folder and any missing parent. Each one is created with this
/// account as its owner and the one-account list, in the call that creates it.
/// What is already there is left as it is, for `folder` to look at.
pub(super) fn make(path: &Path, private: &Private) -> io::Result<()> {
    let made = match create(path, private) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let Some(parent) = path.parent() else {
                return Err(error);
            };
            make(parent, private)?;
            create(path, private)
        }
        other => other,
    };
    match made {
        Err(_) if path.symlink_metadata().is_ok() => Ok(()),
        other => other,
    }
}

// unsafe_code: std creates a folder with its parent's rights; only Win32 takes others.
#[allow(unsafe_code)]
fn create(path: &Path, private: &Private) -> io::Result<()> {
    let name = wide(path)?;
    // SECURITY_DESCRIPTOR: four bytes, padding, then four pointers.
    let mut descriptor = [0usize; 5];
    let pointer: Pointer = descriptor.as_mut_ptr().cast();
    // SAFETY: `descriptor` has the size and alignment of SECURITY_DESCRIPTOR
    // on 32 and 64 bits. It keeps pointers to the SID and the list, both owned
    // by `private`, which outlives it.
    let described = unsafe {
        InitializeSecurityDescriptor(pointer, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorOwner(pointer, private.account.sid(), 0) != 0
            && SetSecurityDescriptorDacl(pointer, 1, private.list(), 0) != 0
            && SetSecurityDescriptorControl(pointer, SE_DACL_PROTECTED, SE_DACL_PROTECTED) != 0
    };
    if !described {
        return Err(io::Error::last_os_error());
    }
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: pointer,
        inherit_handle: 0,
    };
    // SAFETY: `name` ends in a zero; it, `attributes` and everything the
    // descriptor points to live until this synchronous call returns.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Open what is at the path itself: a link is opened, not followed. Others may
/// keep it open, which the list needs to reach the children. std gives Windows
/// a long path in the form it takes.
fn open(path: &Path, access: u32) -> io::Result<File> {
    File::options()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// What an open handle is. The path is read again only to tell a mounted disk
/// from a junction, and both are refused.
fn what(file: &File, path: &Path) -> io::Result<What> {
    let kind = file.metadata()?.file_type();
    Ok(if kind.is_symlink() {
        match std::fs::read_link(path) {
            Ok(target) if rule::is_disk(&target) => What::Disk,
            _ => What::Link,
        }
    } else if kind.is_dir() {
        What::Folder
    } else {
        What::File
    })
}

/// What the drive an open folder is on does with owners. One that does not say
/// is taken to keep them, and the owner it then names decides.
// unsafe_code: std does not read a volume's flags.
#[allow(unsafe_code)]
fn drive(folder: &File, path: &Path, top: bool) -> Drive {
    let mut flags = 0u32;
    // SAFETY: the handle is open for as long as `folder` lives and `flags` is a
    // live local. Every other answer is declined with a null pointer, and the
    // two texts with a size of zero.
    let said = unsafe {
        GetVolumeInformationByHandleW(
            folder.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    Drive {
        keeps_owners: said == 0 || flags & FILE_PERSISTENT_ACLS != 0,
        network: on_network(path),
        top,
    }
}

/// Whether the path is on another machine, by its drive letter.
// unsafe_code: std does not say what a drive letter stands for.
#[allow(unsafe_code)]
fn on_network(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => return true,
        _ => return false,
    };
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: `root` ends in a zero and outlives this synchronous call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// The owner's SID, or nothing when there is no owner.
// unsafe_code: std does not read an owner on Windows.
#[allow(unsafe_code)]
fn owner(folder: &File) -> io::Result<Vec<u8>> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open with READ_CONTROL for as long as `folder`
    // lives, and both out pointers are live locals.
    let status = unsafe {
        GetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    done(status)?;
    // SAFETY: the call succeeded, so `owner` is null or a SID inside
    // `descriptor`, which is freed only after the copy.
    let sid = unsafe { copied(owner) };
    // SAFETY: Windows allocated `descriptor` for this caller to free with
    // LocalFree. It is freed once and nothing points into it any more.
    unsafe { LocalFree(descriptor) };
    Ok(sid)
}

/// Whether another account may take away what is in an open folder, by its
/// access list. A folder without one is open to everybody.
// unsafe_code: std does not read an access list.
#[allow(unsafe_code)]
fn others_move(folder: &File, me: &[u8]) -> io::Result<bool> {
    let mut list = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open with READ_CONTROL for as long as `folder`
    // lives, and both out pointers are live locals.
    let status = unsafe {
        GetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        )
    };
    done(status)?;
    let moves = if list.is_null() {
        Some(true)
    } else {
        // SAFETY: the call succeeded, so `list` is an ACL inside `descriptor`,
        // which is freed only after this. Its second two bytes are its size.
        let list = unsafe {
            let size = list.cast::<u16>().add(1).read();
            std::slice::from_raw_parts(list.cast::<u8>(), usize::from(size))
        };
        rule::others_move(list, me)
    };
    // SAFETY: Windows allocated `descriptor` for this caller to free with
    // LocalFree. It is freed once and nothing points into it any more.
    unsafe { LocalFree(descriptor) };
    moves.ok_or_else(|| io::ErrorKind::InvalidData.into())
}

// unsafe_code: std has no call for an access list.
#[allow(unsafe_code)]
fn set_list(folder: &File, private: &Private) -> io::Result<()> {
    // SAFETY: the handle is open with WRITE_DAC for as long as `folder` lives.
    // `private` owns the list, which the call copies. The null owner, group and
    // audit list are not read, because the flags name the access list only.
    let status = unsafe {
        SetSecurityInfo(
            folder.as_raw_handle(),
            SE_FILE_OBJECT,
            ONLY_THIS_LIST,
            null_mut(),
            null_mut(),
            private.list(),
            null_mut(),
        )
    };
    done(status)
}

/// The account this process runs as, in the buffer Windows filled: a
/// `TOKEN_USER`, whose first field points to the SID further on in the buffer.
/// The buffer is never changed or grown, so that pointer stays good.
struct Account {
    token_user: Vec<u64>,
}

impl Account {
    // unsafe_code: std does not say which account a process runs as.
    #[allow(unsafe_code)]
    fn current() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: GetCurrentProcess returns a constant that needs no closing,
        // and `token` is a live local.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so `token` is an open handle that only
        // this function has. OwnedHandle closes it on every path from here.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut needed = 0u32;
        // SAFETY: the token is open. A null buffer of length zero is how the
        // size is asked for; nothing is written but `needed`.
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TOKEN_USER,
                null_mut(),
                0,
                &mut needed,
            );
        }
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut token_user = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
        // SAFETY: the token is open, and the buffer has at least `needed`
        // bytes, aligned for the pointer TOKEN_USER starts with.
        let filled = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TOKEN_USER,
                token_user.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        if filled == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { token_user })
    }

    /// Good for as long as `self` lives.
    // unsafe_code: the SID is behind a pointer Windows wrote.
    #[allow(unsafe_code)]
    fn sid(&self) -> Pointer {
        // SAFETY: `current` returns only a buffer Windows filled with a
        // TOKEN_USER, which starts with this pointer; u64 aligns it.
        unsafe { self.token_user.as_ptr().cast::<Pointer>().read() }
    }

    // unsafe_code: as `sid`.
    #[allow(unsafe_code)]
    fn sid_bytes(&self) -> Vec<u8> {
        // SAFETY: `sid` is a valid SID inside the buffer `self` owns.
        unsafe { copied(self.sid()) }
    }
}

/// This account and the list that names it alone.
pub(super) struct Private {
    account: Account,
    list: Vec<u32>,
}

impl Private {
    /// Children inherit the grant from creation, including files made by the
    /// exporter.
    pub(super) fn folder() -> io::Result<Self> {
        Self::inherited(FILE_READ_WRITE | DELETE | FILE_TRAVERSE | FILE_DELETE_CHILD)
    }

    /// The same for the data, with the right to change a list. The services own
    /// what they wrote in it, only an owner has that right without being given
    /// it, and `icacls` needs it on each file to let its service in again.
    pub(super) fn data() -> io::Result<Self> {
        Self::inherited(FILE_READ_WRITE | DELETE | FILE_TRAVERSE | FILE_DELETE_CHILD | WRITE_DAC)
    }

    fn inherited(access: u32) -> io::Result<Self> {
        Self::new(OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE, access)
    }

    fn file() -> io::Result<Self> {
        Self::new(0, FILE_READ_WRITE | DELETE)
    }

    // unsafe_code: an access list is built by Win32 calls.
    #[allow(unsafe_code)]
    fn new(flags: u32, access: u32) -> io::Result<Self> {
        let account = Account::current()?;
        let sid = account.sid();
        // SAFETY: `sid` is a valid SID that `account` owns.
        let sid_length = unsafe { GetLengthSid(sid) };
        // ACL (8) + ACCESS_ALLOWED_ACE minus its trailing DWORD (8) + the SID,
        // whose length is a multiple of four.
        let length = 16 + sid_length;
        let mut list = vec![0u32; (length as usize).div_ceil(size_of::<u32>())];
        // SAFETY: the buffer has `length` bytes, aligned to four as an ACL
        // must be, and has room for exactly this one entry. The SID is copied.
        let built = unsafe {
            InitializeAcl(list.as_mut_ptr().cast(), length, ACL_REVISION) != 0
                && AddAccessAllowedAceEx(list.as_mut_ptr().cast(), ACL_REVISION, flags, access, sid)
                    != 0
        };
        if !built {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { account, list })
    }

    /// Good for as long as `self` lives. Win32 takes the list as a mutable
    /// pointer and only reads it.
    fn list(&self) -> Pointer {
        self.list.as_ptr().cast_mut().cast()
    }
}

/// The bytes of a SID; none for a null pointer.
///
/// # Safety
///
/// `sid` is null or points to a valid SID that lives through the call.
// unsafe_code: a SID is behind a pointer Windows gave.
#[allow(unsafe_code)]
unsafe fn copied(sid: Pointer) -> Vec<u8> {
    if sid.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller gives a valid SID, and GetLengthSid is its size.
    unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize) }.to_vec()
}

fn done(status: u32) -> io::Result<()> {
    match status {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// The path as Win32 takes it: full, ended with a zero, and with the prefix
/// that lifts the limit of 248 characters for a folder and 260 for a file. std
/// adds it for its own calls.
pub(crate) fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), Prefix::Disk(_))
    {
        name.splice(0..0, r"\\?\".encode_utf16());
    }
    Ok(name)
}
