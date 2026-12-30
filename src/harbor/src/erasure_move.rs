//! Only a trusted store move can populate the platform's erasure ledger.
//! Never accept these records from an ordinary workspace takeout.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use crate::{Error, backup, install};

const READ: &str = include_str!("erasure_read.surql");
const WRITE: &str = include_str!("erasure_write.surql");
const FILE: &str = "platform-erasures.json";

/// Use the client of the running database, including the old 3.x client.
/// Credentials come from the service environment. Neither data nor secrets
/// travel in arguments, error messages or the journal.
pub(crate) fn sql(mut cmd: Command, query: &str) -> Result<String, String> {
    let mut child = cmd
        .args([
            "sql",
            "--endpoint",
            "http://127.0.0.1:8000",
            "--log",
            "none",
            "--ns",
            "yerly",
            "--db",
            "platform",
            "--hide-welcome",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start the database client: {e}"))?;
    let sent = writeln!(
        child.stdin.take().expect("piped input"),
        "{}",
        query.replace('\n', " ")
    );
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if sent.is_err() || !out.status.success() {
        return Err("could not transfer platform erasure records".into());
    }
    String::from_utf8(out.stdout).map_err(|_| "invalid database response".into())
}

fn read(run: &impl Fn(&str) -> Result<String, String>) -> Result<Vec<Value>, Error> {
    let answer = run(READ).map_err(Error::System)?;
    let [rows]: [Vec<Value>; 1] = serde_json::from_str(&answer)
        .map_err(|_| Error::Restore("cannot read the platform erasure ledger".into()))?;
    Ok(rows)
}

pub(crate) fn save(
    folder: &Path,
    backup: backup::Backup,
    run: impl Fn(&str) -> Result<String, String>,
) -> Result<(), Error> {
    let rows = read(&run)?;
    install::write(&folder.join(FILE), &serde_json::to_string(&rows)?, true)?;
    backup::seal(folder, backup)?;
    Ok(())
}

/// Old Compose history records predate the store-move flag. Only a
/// verified update backup can supply this separate file.
pub(crate) fn has_ledger(folder: &Path) -> bool {
    folder.join(FILE).is_file()
}

/// A rollback can find the original store intact or a previous import
/// partly applied. Keep any additional erasures made since the backup.
pub(crate) fn recover(
    folder: &Path,
    run: impl Fn(&str) -> Result<String, String>,
) -> Result<(), Error> {
    replay(folder, run, true)
}

pub(crate) fn restore(
    folder: &Path,
    run: impl Fn(&str) -> Result<String, String>,
) -> Result<(), Error> {
    replay(folder, run, false)
}

fn replay(
    folder: &Path,
    run: impl Fn(&str) -> Result<String, String>,
    rollback: bool,
) -> Result<(), Error> {
    let _held = crate::private::hold(folder)?;
    backup::verify(folder)?;
    let path = folder.join(FILE);
    let rows: Vec<Value> = serde_json::from_slice(
        &std::fs::read(&path).map_err(|source| Error::Io { path, source })?,
    )?;
    // Compare complete records, including the timestamp and controller.
    // Both reads are ordered by (tenant, entry), the immutable record key.
    let matches = |actual: &[Value]| {
        if !rollback {
            return actual == rows;
        }
        let mut live = actual.iter();
        rows.iter().all(|expected| live.any(|row| row == expected))
    };
    if rollback && matches(&read(&run)?) {
        return Ok(());
    }
    // The CLI has no bind API. Encode data separately from the fixed query.
    for batch in rows.chunks(100) {
        let data = STANDARD.encode(serde_json::to_vec(batch)?);
        let body = WRITE.replace(
            "$copies",
            &format!("encoding::json::decode(<string>encoding::base64::decode('{data}'))"),
        );
        let answer = run(&body).map_err(Error::System)?;
        if serde_json::from_str::<[bool; 1]>(&answer).ok() != Some([true]) {
            return Err(Error::Restore("platform erasure import failed".into()));
        }
    }
    if !matches(&read(&run)?) {
        return Err(Error::Restore(
            "platform erasure records differ after import".into(),
        ));
    }
    Ok(())
}
