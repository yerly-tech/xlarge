//! The Keychain: one generic password for each name, under one service.
//!
//! `AfterFirstUnlockThisDeviceOnly`: readable once the phone was unlocked after
//! it started, never synchronised, and of no use in a backup, whose copy only
//! this same device can open. iOS keeps an app's items when the app is
//! removed; the app clears them when it is installed again (`vault.ts`).

use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType, CFURL, kCFBooleanTrue,
    kCFURLIsExcludedFromBackupKey,
};
use objc2_security::{
    SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate, errSecDuplicateItem,
    errSecItemNotFound, errSecSuccess, kSecAttrAccessible,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, kSecAttrAccount, kSecAttrService,
    kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword, kSecReturnData, kSecValueData,
};

const SERVICE: &str = "session";

type Pair<'a> = (&'a CFString, &'a CFType);

/// This app's items, or the one called `name`, with `more` said of it.
fn query(name: Option<&str>, more: &[Pair<'_>]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let service = CFString::from_static_str(SERVICE);
    let account = name.map(CFString::from_str);
    // SAFETY: constants of the Security framework, which is linked.
    let (class, password, of_service, of_account) = unsafe {
        (
            kSecClass,
            kSecClassGenericPassword,
            kSecAttrService,
            kSecAttrAccount,
        )
    };
    let mut pairs: Vec<Pair<'_>> = vec![(class, password), (of_service, &service)];
    if let Some(account) = &account {
        pairs.push((of_account, account));
    }
    pairs.extend_from_slice(more);
    dictionary(&pairs)
}

fn dictionary(pairs: &[Pair<'_>]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

fn did(step: &str, status: i32) -> Result<(), String> {
    if status == errSecSuccess {
        Ok(())
    } else {
        Err(format!("the Keychain refused to {step}: {status}"))
    }
}

fn delete(name: Option<&str>) -> Result<(), String> {
    // SAFETY: the query's keys and values are of the types they are documented with.
    match unsafe { SecItemDelete(query(name, &[]).as_opaque()) } {
        status if status == errSecItemNotFound => Ok(()),
        status => did("remove", status),
    }
}

pub(crate) fn read(name: &str) -> Result<Option<String>, String> {
    // SAFETY: a constant of Core Foundation, which is linked and never released.
    let yes: &CFBoolean = unsafe { kCFBooleanTrue }.ok_or("no true")?;
    let mut found: *const CFType = std::ptr::null();
    // SAFETY: as in `delete`; `found` is written only with a retained object.
    let status = unsafe {
        SecItemCopyMatching(
            query(Some(name), &[(kSecReturnData, yes)]).as_opaque(),
            &mut found,
        )
    };
    if status == errSecItemNotFound {
        return Ok(None);
    }
    did("read", status)?;
    let found = std::ptr::NonNull::new(found.cast_mut()).ok_or("the Keychain gave nothing")?;
    // SAFETY: a copied result is the caller's to release.
    let data = unsafe { CFRetained::from_raw(found) }
        .downcast::<CFData>()
        .map_err(|_| "the Keychain gave something else")?;
    String::from_utf8(data.to_vec())
        .map(Some)
        .map_err(|_| "the Keychain gave no text".into())
}

pub(crate) fn keep(name: &str, secret: &str) -> Result<(), String> {
    let secret = CFData::from_bytes(secret.as_bytes());
    // SAFETY: constants of the Security framework, which is linked.
    let (value, readable, unlocked, synchronised) = unsafe {
        (
            kSecValueData,
            kSecAttrAccessible,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecAttrSynchronizable,
        )
    };
    // How it may be read is said again each time, with what it holds.
    let new: [Pair<'_>; 2] = [(value, &secret), (readable, unlocked)];
    let mut item = new.to_vec();
    item.push((synchronised, CFBoolean::new(false)));
    // SAFETY: as in `delete`; no result is asked for.
    let added = unsafe { SecItemAdd(query(Some(name), &item).as_opaque(), std::ptr::null_mut()) };
    if added != errSecDuplicateItem {
        return did("keep", added);
    }
    // There is one already. It is changed where it is, never removed first:
    // whatever refuses here leaves the one that was there.
    // SAFETY: as in `delete`, for both dictionaries.
    let changed = unsafe {
        SecItemUpdate(
            query(Some(name), &[]).as_opaque(),
            dictionary(&new).as_opaque(),
        )
    };
    did("keep", changed)
}

pub(crate) fn remove(name: &str) -> Result<(), String> {
    delete(Some(name))
}

pub(crate) fn clear() -> Result<(), String> {
    delete(None)
}

pub(crate) fn leave_out_of_recents() -> Result<(), String> {
    Ok(())
}

/// What iOS itself keeps for the app, under its `Library`: what it learnt of the
/// servers that were asked, and pictures of the last screen.
const KEPT_BY_IOS: [&str; 2] = ["HTTPStorages", "SplashBoard"];

pub(crate) fn leave_out_of_backup() -> Result<(), String> {
    leave_out(&nsh_core::data_dir().ok_or("the app has no folder")?)?;
    let home = std::env::var_os("HOME").ok_or("the app has no home")?;
    let library = std::path::Path::new(&home).join("Library");
    KEPT_BY_IOS
        .iter()
        .try_for_each(|name| leave_out(&library.join(name)))
}

fn leave_out(folder: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("the app's folder: {}", error.kind()))?;
    let url = CFURL::from_directory_path(folder).ok_or("the app's folder has no address")?;
    // SAFETY: as in `read`.
    let yes = unsafe { kCFBooleanTrue }.ok_or("no true")?;
    // SAFETY: the key takes a boolean; no error object is asked for.
    let done = unsafe {
        url.set_resource_property_for_key(
            kCFURLIsExcludedFromBackupKey,
            Some(yes),
            std::ptr::null_mut(),
        )
    };
    if done {
        Ok(())
    } else {
        Err("the app's folder could not be left out of backups".into())
    }
}
