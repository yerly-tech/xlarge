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
    ("updated_at", "t0"),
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

/// What a server does by running is allowed: a sign-in counts its tries
/// (and the schema stamps `updated_at` on every update of a user, measured on
/// the rehearsal of 2026-12-16) and leaves an audit row and a session, a job
/// is put down with its next run.
#[test]
fn a_rollback_that_only_signed_in_and_ran_its_jobs_passes() {
    let dir = work("operational");
    let user: &[(&str, &str)] = &[
        ("id", "u1"),
        ("email", "owner"),
        ("password_hash", "h1"),
        ("trying", "1"),
        ("trying_at", "t1"),
        ("updated_at", "t1"),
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

fn run_with_input(args: &[&str], input: &str) -> Output {
    use std::io::Write;
    let mut child = std::process::Command::new("python3")
        .arg(script())
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("python3 runs the rehearsal's snapshot script");
    child
        .stdin
        .take()
        .expect("its input")
        .write_all(input.as_bytes())
        .expect("the input is written");
    child.wait_with_output().expect("it ends")
}

/// The menu is how the rehearsal knows a workspace's screens. A refusal in
/// place of a menu is not an empty menu: it fails.
#[test]
fn a_menu_the_server_refused_fails_instead_of_offering_nothing() {
    let menu =
        r#"{"nav":[{"items":[{"screen":"screen:sales.invoices"},{"screen":"screen:crm.deals"}]}]}"#;
    let out = run_with_input(&["menu"], menu);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "crm.deals\nsales.invoices\n"
    );
    for refused in [
        r#"{"code":"db.unexpected","message":"no"}"#,
        "Internal Server Error",
        "",
        r#"{"nav":[]}"#,
    ] {
        let out = run_with_input(&["menu"], refused);
        assert!(
            !out.status.success(),
            "{refused:?} read as a menu: {}",
            said(&out)
        );
    }
}

fn baseline(screens: &str, tenants: &[&str]) -> (Output, String) {
    let dir = work("baseline");
    let list = dir.join("N.screens");
    let main = dir.join("main");
    std::fs::write(&list, screens).expect("the screens N opened");
    let mut args = vec![
        "baseline",
        list.to_str().expect("a path"),
        main.to_str().expect("a path"),
    ];
    args.extend_from_slice(tenants);
    let out = run(&args);
    let kept = std::fs::read_to_string(&main).unwrap_or_default();
    std::fs::remove_dir_all(&dir).ok();
    (out, kept)
}

/// Each workspace brings its own main screens. Before, one workspace that
/// opened none passed as long as the other opened one.
#[test]
fn a_workspace_with_no_main_screen_of_its_own_fails_the_baseline() {
    let (out, kept) = baseline(
        "acme sales.invoices 200 -\nacme crm.deals 200 -\nworks stock.moves 404 screen.needs_record\n",
        &["acme", "works"],
    );
    let text = said(&out);
    assert!(
        !out.status.success(),
        "works opened nothing and passed: {text}"
    );
    assert!(text.contains("NO BASELINE: works"), "{text}");
    assert!(!text.contains("NO BASELINE: acme"), "{text}");
    assert_eq!(kept, "acme sales.invoices\nacme crm.deals\n");

    let (out, _) = baseline("acme sales.invoices 200 -\n", &["acme", "works"]);
    assert!(
        said(&out).contains("NO BASELINE: works"),
        "a workspace whose menu offered nothing passed: {}",
        said(&out)
    );
}

/// A screen that needs a record to open is left out and said; a server
/// error is a failure of N itself, said apart from those.
#[test]
fn a_server_error_on_n_is_a_failure_and_a_screen_that_needs_a_context_is_not() {
    let (out, kept) = baseline(
        "acme sales.invoices 200 -\nacme stock.move 400 screen.needs_record\nworks stock.moves 200 -\n",
        &["acme", "works"],
    );
    let text = said(&out);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("needs a context: acme stock.move 400"),
        "{text}"
    );
    assert_eq!(kept, "acme sales.invoices\nworks stock.moves\n");

    let (out, kept) = baseline(
        "acme sales.invoices 200 -\nacme crm.deals 500 db.unexpected\nworks stock.moves 200 -\n",
        &["acme", "works"],
    );
    let text = said(&out);
    assert!(!out.status.success(), "a 500 on N passed: {text}");
    assert!(
        text.contains("SERVER ERROR: acme crm.deals 500 db.unexpected"),
        "{text}"
    );
    assert!(!text.contains("NO BASELINE"), "{text}");
    assert_eq!(kept, "acme sales.invoices\nworks stock.moves\n");
}

fn same(was: Option<&[&str]>, now: Option<&[&str]>) -> Output {
    let dir = work("same");
    let (a, b) = (dir.join("N.t_acme"), dir.join("N-again.t_acme"));
    for (prefix, rules) in [(&a, was), (&b, now)] {
        if let Some(rules) = rules {
            let text: String = rules.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(file(prefix, "rules"), text).expect("rules");
        }
    }
    let out = run(&[
        "same",
        a.to_str().expect("a path"),
        b.to_str().expect("a path"),
    ]);
    std::fs::remove_dir_all(&dir).ok();
    out
}

/// N started again carries exactly the definitions it first left, schema
/// versions and fingerprints included. Two empty files, or a snapshot that
/// was never written, are not two equal databases.
#[test]
fn n_again_carries_the_definitions_and_versions_it_first_left() {
    let out = same(Some(RULES), Some(RULES));
    assert!(out.status.success(), "{}", said(&out));

    let restored = [
        RULES[0],
        RULES[1],
        RULES[2],
        RULES[3],
        "version\t_schema_version\tstock\t46 fp-stock-46",
    ];
    let out = same(Some(RULES), Some(&restored));
    assert!(
        !out.status.success(),
        "a version N did not restore passed: {}",
        said(&out)
    );
    assert!(said(&out).contains("stock"), "{}", said(&out));

    for (was, now) in [
        (Some(&[][..]), Some(&[][..])),
        (Some(RULES), Some(&[][..])),
        (None, None),
        (Some(RULES), None),
    ] {
        let out = same(was, now);
        assert!(
            !out.status.success(),
            "{was:?} and {now:?} passed as the same definitions: {}",
            said(&out)
        );
    }
}

/// `grep -P` is GNU grep's: the grep a Mac ships refuses it, and the files
/// it was to fill were left empty and compared equal.
#[test]
fn the_rollback_rehearsal_uses_no_gnu_only_grep() {
    let script = include_str!("../../../scripts/rehearse/rollback.sh");
    for (number, line) in script.lines().enumerate() {
        assert!(
            !line.contains("grep -P") && !line.contains("grep -vP"),
            "rollback.sh:{}: {line}",
            number + 1
        );
    }
}

/// The door's counters are rows per quarter of an hour, cleared once their
/// window has gone by (`door_count`, `call_count` in the tenant schema). A
/// rehearsal that crosses a window sees one added and an old one gone; that
/// is the door at work, not data lost or written (measured, 2026-12-16).
#[test]
fn the_doors_counters_may_come_and_go() {
    let dir = work("door");
    let (was, now) = (dir.join("N.t_acme"), dir.join("N-1.t_acme"));
    snapshot(
        &was,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            (
                "door_count",
                "door_count:w1",
                &[("since", "t0"), ("refused", "1")],
            ),
            (
                "call_count",
                "call_count:w1",
                &[("since", "t0"), ("calls", "3")],
            ),
        ],
    );
    snapshot(
        &now,
        RULES,
        &[
            ("invoice", "invoice:i1", INVOICE),
            (
                "door_count",
                "door_count:w2",
                &[("since", "t1"), ("refused", "0")],
            ),
            (
                "call_count",
                "call_count:w2",
                &[("since", "t1"), ("calls", "1")],
            ),
        ],
    );
    let out = run(&[
        "compare",
        was.to_str().expect("a path"),
        now.to_str().expect("a path"),
    ]);
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success(), "{}", said(&out));
}

/// N-1 is built from a clone of its own. Into the target folder N is built
/// in, cargo tells the two checkouts' crates apart by file times only: N-1
/// and N can come out the same binary, or one mixed of both, which the
/// rehearsal's `cmp` cannot tell from a real N-1 (run C, 2026-12-16).
#[test]
fn the_previous_build_has_a_target_folder_of_its_own() {
    let script = include_str!("../../../scripts/rehearse/rollback.sh");
    let builds: Vec<&str> = script
        .lines()
        .filter(|line| line.contains("CARGO_TARGET_DIR="))
        .collect();
    assert!(
        !builds.is_empty(),
        "rollback.sh builds N-1 with no target folder"
    );
    for line in builds {
        assert!(
            line.contains("CARGO_TARGET_DIR=\"$PREVIOUS_TARGET\""),
            "N-1 is built into another folder than its own: {line}"
        );
    }
    assert!(
        script.contains("PREVIOUS_TARGET=\"$TARGET/rollback-previous\""),
        "N-1's target folder is not $TARGET/rollback-previous"
    );
    assert!(
        script.contains("cp \"$PREVIOUS_TARGET/$PROFILE/xlarge-server\""),
        "the N-1 binary is not copied out of its own folder"
    );
}

fn hash_of(json: &str) -> String {
    let out = run_with_input(&["hash"], json);
    assert!(out.status.success(), "{json}: {}", said(&out));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A row is hashed from the database's JSON answer. Read through Python's
/// floats, two amounts that differ past the 17th digit came out one number
/// and hashed the same: an amount N-1 rewrote that far down passed.
#[test]
fn a_decimal_changed_past_a_floats_digits_changes_the_rows_hash() {
    let was = hash_of(r#"{"id":"invoice:i1","amount":0.10000000000000000001}"#);
    let now = hash_of(r#"{"id":"invoice:i1","amount":0.10000000000000000002}"#);
    assert_ne!(was, now, "two decimals hashed the same");
    let big = hash_of(r#"{"amount":123456789012345678901234567890.5}"#);
    let near = hash_of(r#"{"amount":123456789012345678901234567890.6}"#);
    assert_ne!(big, near, "two large decimals hashed the same");
    // Integers stay exact, and a number is not the string with its digits.
    assert_ne!(
        hash_of(r#"{"n":12345678901234567891}"#),
        hash_of(r#"{"n":12345678901234567892}"#)
    );
    assert_ne!(hash_of(r#"{"amount":0.1}"#), hash_of(r#"{"amount":"0.1"}"#));
    assert_eq!(
        hash_of(r#"{"b":1.50,"a":"x"}"#),
        hash_of(r#"{"a":"x","b":1.50}"#),
        "the order of a row's fields changed its hash"
    );
}

/// A business row N left and N-1 deleted is data lost.
#[test]
fn a_deleted_row_fails_the_rollback() {
    let dir = work("deleted");
    let out = compare(
        &dir,
        RULES,
        &[("app_user", "app_user:u1", USER), ("job", "job:j1", JOB)],
    );
    std::fs::remove_dir_all(&dir).ok();
    let text = said(&out);
    assert!(!out.status.success(), "a deleted invoice passed: {text}");
    assert!(text.contains("ROWS GONE: invoice: 1 of 1"), "{text}");
}

/// A module's `_schema_version` row that N-1 removed: the next N would take
/// the module for one never installed.
#[test]
fn a_gone_schema_version_row_fails_the_rollback() {
    let dir = work("version-gone");
    let rules = [RULES[0], RULES[1], RULES[2], RULES[3]];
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
    assert!(
        !out.status.success(),
        "a gone schema version passed: {text}"
    );
    assert!(text.contains("VERSION gone: stock"), "{text}");
}

/// A `_schema_version` row N-1 added, for a module N does not have.
#[test]
fn an_added_schema_version_row_fails_the_rollback() {
    let dir = work("version-added");
    let rules = [
        RULES[0],
        RULES[1],
        RULES[2],
        RULES[3],
        RULES[4],
        "version\t_schema_version\tpayroll\t3 fp-payroll-3",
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
    assert!(
        !out.status.success(),
        "an added schema version passed: {text}"
    );
    assert!(text.contains("VERSION added: payroll"), "{text}");
}

/// The body of one shell function of rollback.sh, `name() {` to its `}`.
fn shell_function<'a>(script: &'a str, name: &str) -> &'a str {
    let start = script
        .find(&format!("\n{name}() {{\n"))
        .unwrap_or_else(|| panic!("rollback.sh has no {name}()"));
    let end = script[start + 1..]
        .find("\n}\n")
        .unwrap_or_else(|| panic!("{name}() does not end"));
    &script[start..start + 1 + end]
}

/// `screens` sets `code` for each screen it opens; not declared local, it
/// leaked into the whole script.
#[test]
fn the_screens_answer_code_is_local() {
    let script = include_str!("../../../scripts/rehearse/rollback.sh");
    let body = shell_function(script, "screens");
    let locals = body
        .lines()
        .find(|line| line.trim_start().starts_with("local "))
        .expect("screens() declares its locals");
    assert!(
        locals.split_whitespace().any(|word| word == "code"),
        "code is not local in screens(): {locals}"
    );
}

/// A server left behind by a run that died answers /health on the port a
/// new one cannot bind: the rehearsal would ask the old server and count its
/// answers as the new one's. Every port is checked before any server starts.
#[test]
fn a_taken_server_port_stops_the_rehearsal_before_a_server_starts() {
    let script = include_str!("../../../scripts/rehearse/rollback.sh");
    let body = shell_function(script, "serve_all");
    let checked = body
        .find("port_taken")
        .expect("serve_all() does not check its ports");
    let started = body
        .find("serve --tenant")
        .expect("serve_all() starts the servers");
    assert!(
        checked < started,
        "the ports are checked after a server starts"
    );
    let check = shell_function(script, "port_taken");
    assert!(check.contains("/dev/tcp/127.0.0.1/"), "{check}");
    assert!(
        body.contains("fail \"port $port is taken"),
        "a taken port does not stop the rehearsal: {body}"
    );
}
