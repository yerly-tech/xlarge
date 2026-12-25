//! The Keystore: an AES key that is made there and cannot be taken out, and one
//! file for each name with what it encrypted, in the folder Android leaves out
//! of cloud backups and of a transfer to another phone (`noBackupFilesDir`).
//! Removing the app removes both.

use std::{fs, io::ErrorKind, path::PathBuf};

use nsh::{
    jni::{
        JNIEnv,
        errors::Result as Jni,
        objects::{JByteArray, JObject, JString, JValue},
    },
    with_env,
};

const KEYSTORE: &str = "AndroidKeyStore";
const KEY: &str = "session";
const CIPHER: &str = "AES/GCM/NoPadding";
/// `Cipher.ENCRYPT_MODE` and `KeyProperties.PURPOSE_ENCRYPT`; the next is both
/// `DECRYPT`s.
const ENCRYPT: i32 = 1;
const DECRYPT: i32 = 2;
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

/// The file of `name`: a digest, since a name holds a server's address.
fn file(name: &str) -> Result<PathBuf, String> {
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
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(folder()?.join(hex))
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

/// The app's key, a null object when there is none.
fn key<'a>(env: &mut JNIEnv<'a>) -> Jni<JObject<'a>> {
    let store = keystore(env)?;
    let alias = env.new_string(KEY)?;
    env.call_method(
        &store,
        "getKey",
        "(Ljava/lang/String;[C)Ljava/security/Key;",
        &[JValue::Object(&alias), JValue::Object(&JObject::null())],
    )?
    .l()
}

fn drop_key(env: &mut JNIEnv<'_>) -> Jni<()> {
    let store = keystore(env)?;
    let alias = env.new_string(KEY)?;
    env.call_method(
        &store,
        "deleteEntry",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&alias)],
    )?;
    Ok(())
}

fn make_key<'a>(env: &mut JNIEnv<'a>) -> Jni<JObject<'a>> {
    let alias = env.new_string(KEY)?;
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

fn seal(name: &str, secret: &str) -> Result<Vec<u8>, String> {
    java("encrypt", |env| {
        let mut with = key(env)?;
        if with.is_null() {
            with = make_key(env)?;
        }
        cipher(env, &with, None, name, secret.as_bytes())
    })
}

pub(crate) fn read(name: &str) -> Result<Option<String>, String> {
    let sealed = match fs::read(file(name)?) {
        Ok(sealed) => sealed,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("the safe's file: {}", error.kind())),
    };
    let (nonce, rest) = sealed
        .split_at_checked(NONCE)
        .ok_or("the safe's file is cut short")?;
    let opened = java("decrypt", |env| {
        let with = key(env)?;
        if with.is_null() {
            return Ok(None);
        }
        cipher(env, &with, Some(nonce), name, rest).map(Some)
    })?;
    opened
        .map(String::from_utf8)
        .transpose()
        .map_err(|_| "the safe's file holds no text".into())
}

pub(crate) fn keep(name: &str, secret: &str) -> Result<(), String> {
    let path = file(name)?;
    let sealed = seal(name, secret).or_else(|_| {
        // A key the system no longer honours is replaced; what it encrypted
        // could not be read any more.
        java("drop a key", drop_key)?;
        seal(name, secret)
    })?;
    let written = folder().and_then(|folder| {
        let next = path.with_extension("next");
        fs::create_dir_all(folder)
            .and_then(|()| fs::write(&next, sealed))
            .and_then(|()| fs::rename(&next, &path))
            .map_err(|error| format!("the safe's file: {}", error.kind()))
    });
    written
}

pub(crate) fn remove(name: &str) -> Result<(), String> {
    match fs::remove_file(file(name)?) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(format!("the safe's file: {}", error.kind()))
        }
        _ => Ok(()),
    }
}

pub(crate) fn clear() -> Result<(), String> {
    match fs::remove_dir_all(folder()?) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(format!("the safe's folder: {}", error.kind()));
        }
        _ => {}
    }
    java("drop a key", drop_key)
}

pub(crate) fn leave_out_of_backup() -> Result<(), String> {
    Ok(())
}
