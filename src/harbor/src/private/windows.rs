//! The Windows calls behind a private folder and a private file.
//!
//! std has no access lists, so these are Win32 calls. A folder is opened once,
//! without following a link, and its kind, its owner and its new list all
//! speak of that open handle, never of the path a second time.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::ptr::null_mut;

use super::{Found, refusal};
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
    fn SetNamedSecurityInfoW(
        name: *mut u16,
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
    let failed = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let refused = |code| Error::Folder {
        path: path.to_path_buf(),
        code,
    };
    let private = Private::folder().map_err(failed)?;
    make(&std::path::absolute(path).map_err(failed)?, &private).map_err(failed)?;
    // A folder made just now is checked too: a drive that keeps no owners
    // accepts the call above and forgets what it was given.
    let folder = match open(path) {
        Ok(folder) => folder,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Err(refused("harbor.error.folder.closed"));
        }
        Err(error) => return Err(failed(error)),
    };
    let kind = folder.metadata().map_err(failed)?.file_type();
    let owner = owner(&folder).map_err(failed)?;
    let found = Found {
        link: kind.is_symlink(),
        folder: kind.is_dir(),
        owner: &owner,
    };
    if let Some(code) = refusal(found, &private.account.sid_bytes()) {
        return Err(refused(code));
    }
    set_list(&folder, &private).map_err(failed)
}

/// Replace the rights of a file with a single grant to the process user.
// unsafe_code: a file's access list is set through Win32; std has no call for it.
#[allow(unsafe_code)]
pub(crate) fn file(path: &Path) -> io::Result<()> {
    let private = Private::file()?;
    let mut name = terminated(path)?;
    // SAFETY: `name` ends in a zero and `private` owns the list; both outlive
    // this synchronous call, which copies the list. The null owner, group and
    // audit list are not read, because the flags name the access list only.
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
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
    let name = verbatim(path)?;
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
/// keep it open, which the list needs to reach the children.
fn open(path: &Path) -> io::Result<File> {
    File::options()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// The owner's SID, or nothing when the folder has no owner.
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
        Self::new(
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
            FILE_READ_WRITE | DELETE | FILE_TRAVERSE | FILE_DELETE_CHILD,
        )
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

fn terminated(path: &Path) -> io::Result<Vec<u16>> {
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    Ok(name)
}

/// A full path with the prefix that lifts CreateDirectoryW's 248 characters,
/// which std adds for its own calls.
fn verbatim(path: &Path) -> io::Result<Vec<u16>> {
    let mut name = terminated(path)?;
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), Prefix::Disk(_))
    {
        name.splice(0..0, r"\\?\".encode_utf16());
    }
    Ok(name)
}
