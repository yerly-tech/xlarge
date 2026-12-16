//! What `just rehearse rollback` calls a failure. Its comparison of two
//! snapshots (`scripts/rehearse/rollback-snapshot.py compare`) is run here on
//! snapshots written by hand, so a data change it lets through fails a test
//! instead of passing a rehearsal.

use std::path::{Path, PathBuf};
use std::process::Output;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/rehearse/rollback-snapshot.py")
}

fn work(name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "xlarge-rollback-{name}-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a work folder");
    dir
}

fn file(prefix: &Path, kind: &str) -> PathBuf {
    PathBuf::from(format!("{}.{kind}", prefix.display()))
}

/// One row: its table, its id and its fields, each with a stand-in for the
/// hash of its value.
type Row<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

/// Writes a snapshot the way the script writes one: `<prefix>.rules`,
/// `<prefix>.rows` (a hash of the whole row) and `<prefix>.cells` (a hash of
/// each field).
fn snapshot(prefix: &Path, rules: &[&str], rows: &[Row]) {
    std::fs::write(file(prefix, "rules"), rules.join("\n") + "\n").expect("rules");
    let mut whole = String::new();
    let mut cells = String::new();
    for (table, id, fields) in rows {
        let hash: String = fields.iter().map(|(f, v)| format!("{f}={v};")).collect();
        whole.push_str(&format!("{table}\t{id}\t{hash}\n"));
        for (field, value) in *fields {
            cells.push_str(&format!("{table}\t{id}\t{field}\t{value}\n"));
        }
    }
    std::fs::write(file(prefix, "rows"), whole).expect("rows");
    std::fs::write(file(prefix, "cells"), cells).expect("cells");
}

fn run(args: &[&str]) -> Output {
    std::process::Command::new("python3")
        .arg(script())
        .args(args)
        .output()
        .expect("python3 runs the rehearsal's snapshot script")
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const RULES: &[&str] = &[
    "event\tinvoice\tposted\tDEFINE EVENT posted ON invoice WHEN true THEN {}",
    "field\tinvoice\tamount\tDEFINE FIELD amount ON invoice TYPE decimal ASSERT $value >= 0",
    "table\tinvoice\tinvoice\tDEFINE TABLE invoice SCHEMAFULL",
    "version\t_schema_version\tinvoice\t12 fp-invoice-12",
    "version\t_schema_version\tstock\t47 fp-stock-47",
];

const INVOICE: &[(&str, &str)] = &[("id", "i1"), ("amount", "100.00"), ("number", "INV-1")];
const USER: &[(&str, &str)] = &[
    ("id", "u1"),
    ("email", "owner"),
    ("password_hash", "h1"),
    ("trying", "0"),
    ("trying_at", "t0"),
];
const JOB: &[(&str, &str)] = &[("id", "j1"), ("action", "digest"), ("next_run_at", "t0")];

fn before(dir: &Path) -> PathBuf {
    let prefix = dir.join("N.t_acme");
    snapshot(
        &prefix,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("app_user", "app_user:u1", USER),
            ("job", "job:j1", JOB),
        ],
    );
    prefix
}

fn compare(dir: &Path, rules: &[&str], rows: &[Row]) -> Output {
    let was = before(dir);
    let now = dir.join("N-1.t_acme");
    snapshot(&now, rules, rows);
    run(&[
        "compare",
        was.to_str().expect("a path"),
        now.to_str().expect("a path"),
    ])
}

/// What a server does by running is allowed: a sign-in counts its tries and
/// leaves an audit row and a session, a job is put down with its next run.
#[test]
fn a_rollback_that_only_signed_in_and_ran_its_jobs_passes() {
    let dir = work("operational");
    let user: &[(&str, &str)] = &[
        ("id", "u1"),
        ("email", "owner"),
        ("password_hash", "h1"),
        ("trying", "1"),
        ("trying_at", "t1"),
    ];
    let job: &[(&str, &str)] = &[("id", "j1"), ("action", "digest"), ("next_run_at", "t1")];
    let out = compare(
        &dir,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("app_user", "app_user:u1", user),
            ("job", "job:j1", job),
            (
                "audit",
                "audit:a1",
                &[("id", "a1"), ("action", "auth.sign_in")],
            ),
            ("session", "session:s1", &[("id", "s1"), ("user", "u1")]),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success(), "{}", said(&out));
}

#[test]
fn a_changed_invoice_amount_fails_the_rollback() {
    let dir = work("amount");
    let out = compare(
        &dir,
        RULES,
        &[
            (
                "invoice",
                "invoice:i1",
                &[("id", "i1"), ("amount", "1.00"), ("number", "INV-1")],
            ),
            ("app_user", "app_user:u1", USER),
            ("job", "job:j1", JOB),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    let text = said(&out);
    assert!(!out.status.success(), "a changed amount passed: {text}");
    assert!(
        text.contains("invoice:i1") && text.contains("amount"),
        "the failure does not name the row and the field: {text}"
    );
}

#[test]
fn a_business_row_copied_under_another_id_fails_the_rollback() {
    let dir = work("duplicate");
    let out = compare(
        &dir,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("invoice", "invoice:i2", INVOICE),
            ("app_user", "app_user:u1", USER),
            ("job", "job:j1", JOB),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    let text = said(&out);
    assert!(!out.status.success(), "a duplicate row passed: {text}");
    assert!(
        text.contains("invoice:i2"),
        "the failure does not name the row: {text}"
    );
}

/// A field of an operational table that is not one a server writes by
/// running, a password say, is a change like any other.
#[test]
fn a_changed_password_fails_the_rollback() {
    let dir = work("password");
    let user: &[(&str, &str)] = &[
        ("id", "u1"),
        ("email", "owner"),
        ("password_hash", "h2"),
        ("trying", "1"),
        ("trying_at", "t1"),
    ];
    let out = compare(
        &dir,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("app_user", "app_user:u1", user),
            ("job", "job:j1", JOB),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    let text = said(&out);
    assert!(!out.status.success(), "a changed password passed: {text}");
    assert!(text.contains("password_hash"), "{text}");
}

#[test]
fn a_downgraded_schema_version_fails_the_rollback() {
    let dir = work("version");
    let rules = [
        RULES[0],
        RULES[1],
        RULES[2],
        RULES[3],
        "version\t_schema_version\tstock\t46 fp-stock-46",
    ];
    let out = compare(
        &dir,
        &rules,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("app_user", "app_user:u1", USER),
            ("job", "job:j1", JOB),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    let text = said(&out);
    assert!(!out.status.success(), "a downgraded version passed: {text}");
    assert!(text.contains("stock"), "{text}");
}

#[test]
fn a_changed_fingerprint_fails_the_rollback() {
    let dir = work("fingerprint");
    let rules = [
        RULES[0],
        RULES[1],
        RULES[2],
        RULES[3],
        "version\t_schema_version\tstock\t47 fp-stock-other",
    ];
    let out = compare(
        &dir,
        &rules,
        &[
            ("invoice", "invoice:i1", INVOICE),
            ("app_user", "app_user:u1", USER),
            ("job", "job:j1", JOB),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
    assert!(
        !out.status.success(),
        "a changed fingerprint passed: {}",
        said(&out)
    );
}
