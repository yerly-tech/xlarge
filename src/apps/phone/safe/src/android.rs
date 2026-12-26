//! The Keystore: for each name an AES key that is made there and cannot be
//! taken out, and one file with what it encrypted, in the folder Android leaves
//! out of cloud backups and of a transfer to another phone (`noBackupFilesDir`).
//! Removing the app removes both.
//!
//! A key of its own for each name, so a key that has to go takes no other
//! name's secret with it. Before that there was one key for all of them
//! (`SHARED`): what it encrypted is still read with it, until the name is
//! kept again or removed; the key itself goes with `clear`.

use std::{fs, io::ErrorKind, path::PathBuf};

use crate::files;

use nsh::{
    jni::{
        JNIEnv,
        errors::Result as Jni,
        objects::{JByteArray, JObject, JString, JValue},
    },
    presenting_activity, with_env,
};

const KEYSTORE: &str = "AndroidKeyStore";
const SHARED: &str = "session";
const CIPHER: &str = "AES/GCM/NoPadding";
/// `Cipher.ENCRYPT_MODE` and `KeyProperties.PURPOSE_ENCRYPT`; the next is both
/// `DECRYPT`s.
const ENCRYPT: i32 = 1;
const DECRYPT: i32 = 2;
/// `WindowManager.LayoutParams.FLAG_SECURE`.
const FLAG_SECURE: i32 = 0x2000;
/// The bytes of the nonce the Keystore picks for GCM, which start the file.
const NONCE: usize = 12;

fn refused(step: &str) -> String {
    format!("the Keystore refused to {step}")
}

/// `f` in Java. nsh writes an exception to the log and clears it; what these
/// calls throw names a key or a step, never what was encrypted.
fn java<R>(step: &str, f: impl FnOnce(&mut JNIEnv<'_>) -> Jni<R>) -> Result<R, String> {
    with_env(f).map_err(|_| refused(step))
}

fn folder() -> Result<PathBuf, String> {
    let path = java("name its folder", |env| {
        // SAFETY: nsh sets the application's context, a global reference it
        // never deletes, before an app's own code runs.
        let context = unsafe { JObject::from_raw(ndk_context::android_context().context().cast()) };
        let folder = env
            .call_method(&context, "getNoBackupFilesDir", "()Ljava/io/File;", &[])?
            .l()?;
        let path: JString<'_> = env
            .call_method(&folder, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?
            .into();
        Ok(String::from(env.get_string(&path)?))
    })?;
    Ok(PathBuf::from(path).join("safe"))
}

/// What the file and the key of a name are called by: a digest, since a name
/// holds a server's address.
fn digest(name: &str) -> Result<String, String> {
    let digest = java("name a file", |env| {
        let sha = env.new_string("SHA-256")?;
        let digest = env
            .call_static_method(
                "java/security/MessageDigest",
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/MessageDigest;",
                &[JValue::Object(&sha)],
            )?
            .l()?;
        let name = env.byte_array_from_slice(name.as_bytes())?;
        let bytes: JByteArray<'_> = env
            .call_method(&digest, "digest", "([B)[B", &[JValue::Object(&name)])?
            .l()?
            .into();
        env.convert_byte_array(&bytes)
    })?;
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The file of a name, and its own key's.
fn places(name: &str) -> Result<(PathBuf, String), String> {
    let digest = digest(name)?;
    Ok((folder()?.join(&digest), format!("{SHARED}.{digest}")))
}

fn keystore<'a>(env: &mut JNIEnv<'a>) -> Jni<JObject<'a>> {
    let kind = env.new_string(KEYSTORE)?;
    let store = env
        .call_static_method(
            "java/security/KeyStore",
            "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;",
            &[JValue::Object(&kind)],
        )?
        .l()?;
    env.call_method(
        &store,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::Object(&JObject::null())],
    )?;
    Ok(store)
}

/// The key called `alias`, a null object when there is none.
fn key<'a>(env: &mut JNIEnv<'a>, alias: &str) -> Jni<JObject<'a>> {
    let store = keystore(env)?;
    let alias = env.new_string(alias)?;
    env.call_method(
        &store,
        "getKey",
        "(Ljava/lang/String;[C)Ljava/security/Key;",
        &[JValue::Object(&alias), JValue::Object(&JObject::null())],
    )?
    .l()
}

/// What this app's keys are called.
fn aliases(env: &mut JNIEnv<'_>) -> Jni<Vec<String>> {
    let store = keystore(env)?;
    let all = env
        .call_method(&store, "aliases", "()Ljava/util/Enumeration;", &[])?
        .l()?;
    let mut found = Vec::new();
    while env.call_method(&all, "hasMoreElements", "()Z", &[])?.z()? {
        let alias: JString<'_> = env
            .call_method(&all, "nextElement", "()Ljava/lang/Object;", &[])?
            .l()?
            .into();
        found.push(String::from(env.get_string(&alias)?));
        env.delete_local_ref(alias)?;
    }
    Ok(found)
}

fn drop_key(env: &mut JNIEnv<'_>, alias: &str) -> Jni<()> {
    let store = keystore(env)?;
    let alias = env.new_string(alias)?;
    env.call_method(
        &store,
        "deleteEntry",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&alias)],
    )?;
    Ok(())
}

fn make_key<'a>(env: &mut JNIEnv<'a>, alias: &str) -> Jni<JObject<'a>> {
    let alias = env.new_string(alias)?;
    let builder = env.new_object(
        "android/security/keystore/KeyGenParameterSpec$Builder",
        "(Ljava/lang/String;I)V",
        &[JValue::Object(&alias), JValue::Int(ENCRYPT | DECRYPT)],
    )?;
    for (method, value) in [
        ("setBlockModes", "GCM"),
        ("setEncryptionPaddings", "NoPadding"),
    ] {
        let value = env.new_string(value)?;
        let values = env.new_object_array(1, "java/lang/String", &value)?;
        env.call_method(
            &builder,
            method,
            "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::Object(&values)],
        )?;
    }
    env.call_method(
        &builder,
        "setKeySize",
        "(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
        &[JValue::Int(256)],
    )?;
    let spec = env
        .call_method(
            &builder,
            "build",
            "()Landroid/security/keystore/KeyGenParameterSpec;",
            &[],
        )?
        .l()?;
    let (aes, kind) = (env.new_string("AES")?, env.new_string(KEYSTORE)?);
    let maker = env
        .call_static_method(
            "javax/crypto/KeyGenerator",
            "getInstance",
            "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
            &[JValue::Object(&aes), JValue::Object(&kind)],
        )?
        .l()?;
    env.call_method(
        &maker,
        "init",
        "(Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[JValue::Object(&spec)],
    )?;
    env.call_method(&maker, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?
        .l()
}

/// Runs the cipher over `bytes`: with the nonce that was used, or with a new
/// one of the Keystore's, which comes back before what was encrypted. The
/// name goes in too, so a file put in another's place does not open.
fn cipher(
    env: &mut JNIEnv<'_>,
    key: &JObject<'_>,
    nonce: Option<&[u8]>,
    name: &str,
    bytes: &[u8],
) -> Jni<Vec<u8>> {
    let kind = env.new_string(CIPHER)?;
    let cipher = env
        .call_static_method(
            "javax/crypto/Cipher",
            "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
            &[JValue::Object(&kind)],
        )?
        .l()?;
    if let Some(nonce) = nonce {
        let nonce = env.byte_array_from_slice(nonce)?;
        let spec = env.new_object(
            "javax/crypto/spec/GCMParameterSpec",
            "(I[B)V",
            &[JValue::Int(128), JValue::Object(&nonce)],
        )?;
        env.call_method(
            &cipher,
            "init",
            "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
            &[
                JValue::Int(DECRYPT),
                JValue::Object(key),
                JValue::Object(&spec),
            ],
        )?;
    } else {
        env.call_method(
            &cipher,
            "init",
            "(ILjava/security/Key;)V",
            &[JValue::Int(ENCRYPT), JValue::Object(key)],
        )?;
    }
    let name = env.byte_array_from_slice(name.as_bytes())?;
    env.call_method(&cipher, "updateAAD", "([B)V", &[JValue::Object(&name)])?;
    let mut out = Vec::new();
    if nonce.is_none() {
        let fresh: JByteArray<'_> = env.call_method(&cipher, "getIV", "()[B", &[])?.l()?.into();
        out = env.convert_byte_array(&fresh)?;
    }
    let bytes = env.byte_array_from_slice(bytes)?;
    let done: JByteArray<'_> = env
        .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&bytes)])?
        .l()?
        .into();
    out.extend(env.convert_byte_array(&done)?);
    Ok(out)
}

fn seal(name: &str, alias: &str, secret: &str) -> Result<Vec<u8>, String> {
    java("encrypt", |env| {
        let mut with = key(env, alias)?;
        if with.is_null() {
            with = make_key(env, alias)?;
        }
        cipher(env, &with, None, name, secret.as_bytes())
    })
}

/// What `sealed` holds, `None` when the key called `alias` is gone.
fn open(name: &str, alias: &str, sealed: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let (nonce, rest) = sealed
        .split_at_checked(NONCE)
        .ok_or("the safe's file is cut short")?;
    java("decrypt", |env| {
        let with = key(env, alias)?;
        if with.is_null() {
            return Ok(None);
        }
        cipher(env, &with, Some(nonce), name, rest).map(Some)
    })
}

pub(crate) fn read(name: &str) -> Result<Option<String>, String> {
    let (path, own) = places(name)?;
    let sealed = match fs::read(path) {
        Ok(sealed) => sealed,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("the safe's file: {}", error.kind())),
    };
    let opened = match open(name, &own, &sealed) {
        Ok(Some(opened)) => Some(opened),
        // From before each name had its own key. The refusal of the name's own
        // key stands unless the shared one opens it.
        Ok(None) => open(name, SHARED, &sealed)?,
        Err(refusal) => match open(name, SHARED, &sealed) {
            Ok(Some(opened)) => Some(opened),
            _ => return Err(refusal),
        },
    };
    opened
        .map(String::from_utf8)
        .transpose()
        .map_err(|_| "the safe's file holds no text".into())
}

pub(crate) fn keep(name: &str, secret: &str) -> Result<(), String> {
    let (path, own) = places(name)?;
    let sealed = seal(name, &own, secret).or_else(|_| {
        // A key the system no longer honours is replaced. It encrypted only
        // what is being replaced here.
        java("drop a key", |env| drop_key(env, &own))?;
        seal(name, &own, secret)
    })?;
    files::put(&path, &sealed).map_err(|error| format!("the safe's file: {}", error.kind()))
}

pub(crate) fn remove(name: &str) -> Result<(), String> {
    let (path, own) = places(name)?;
    files::remove(&path).map_err(|error| format!("the safe's file: {}", error.kind()))?;
    java("drop a key", |env| drop_key(env, &own))
}

pub(crate) fn clear() -> Result<(), String> {
    match fs::remove_dir_all(folder()?) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(format!("the safe's folder: {}", error.kind()));
        }
        _ => {}
    }
    java("drop its keys", |env| {
        for alias in aliases(env)? {
            if alias == SHARED || alias.starts_with("session.") {
                drop_key(env, &alias)?;
            }
        }
        Ok(())
    })
}

pub(crate) fn leave_out_of_backup() -> Result<(), String> {
    Ok(())
}

/// On the UI thread: a window that is secure is drawn empty where the system
/// shows it elsewhere.
pub(crate) fn leave_out_of_recents() -> Result<(), String> {
    let done = with_env(|env| {
        let Some(activity) = presenting_activity(env)? else {
            return Ok(false);
        };
        let window = env
            .call_method(
                activity.as_obj(),
                "getWindow",
                "()Landroid/view/Window;",
                &[],
            )?
            .l()?;
        env.call_method(&window, "addFlags", "(I)V", &[JValue::Int(FLAG_SECURE)])?;
        Ok(true)
    });
    match done {
        Ok(true) => Ok(()),
        _ => Err("the app's window could not be made secure".into()),
    }
}
