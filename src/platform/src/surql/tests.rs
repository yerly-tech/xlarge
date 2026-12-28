use super::*;

#[test]
fn indexes_move_after_the_rows_and_nothing_else_moves_or_is_lost() {
    let dump = "OPTION IMPORT;\n\
        DEFINE TABLE note SCHEMAFULL;\n\
        DEFINE FIELD text ON note TYPE string;\n\
        DEFINE INDEX note_text ON note FIELDS text UNIQUE;\n\
        -- TABLE DATA: note; with a semicolon in a comment\n\
        INSERT [{ id: note:a, text: 'a; DEFINE INDEX not_a_statement ON x' }];\n\
        DEFINE INDEX note_other ON note FIELDS text;\n\
        INSERT [{ id: note:b, text: 'b' }];";
    let moved = indexes_last(dump);
    let first_index = moved.find("DEFINE INDEX note_text").expect("kept");
    let last_row = moved.rfind("INSERT").expect("kept");
    assert!(first_index > last_row, "{moved}");
    assert!(moved.contains("DEFINE INDEX note_other ON note FIELDS text;"));
    assert!(moved.starts_with("OPTION IMPORT;"));
    assert!(
        moved.contains("text: 'a; DEFINE INDEX not_a_statement ON x'"),
        "a string was split"
    );
    // Nothing lost: the same statements, only in a different order.
    let words = |s: &str| {
        let mut w: Vec<String> = s.split_whitespace().map(str::to_string).collect();
        w.sort();
        w
    };
    let without_note = moved.replace(
        "-- Indexes, after the rows they index (surql::indexes_last).",
        "",
    );
    assert_eq!(words(&without_note), words(dump));
    assert_eq!(indexes_last("SELECT 1;"), "SELECT 1;");
}

#[test]
fn overwritten_indexes_come_out_and_everything_else_stays() {
    let file = "DEFINE TABLE OVERWRITE note SCHEMAFULL;\n\
        DEFINE FIELD OVERWRITE text ON note TYPE string;\n\
        DEFINE INDEX OVERWRITE note_text ON note FIELDS text UNIQUE;\n\
        -- a comment; with a semicolon\n\
        DEFINE INDEX OVERWRITE note_when ON TABLE note\n    FIELDS text, at;\n\
        DEFINE INDEX IF NOT EXISTS note_kept ON note FIELDS text;\n\
        DEFINE EVENT OVERWRITE e ON note WHEN true THEN { LET $a = 'x; DEFINE INDEX OVERWRITE no ON y'; };\n\
        DEFINE INDEX OVERWRITE `quoted` ON note FIELDS text;\n";
    let (rest, indexes) = overwritten_indexes(file);
    assert_eq!(
        indexes
            .iter()
            .map(|i| (i.table.as_str(), i.name.as_str(), i.unique))
            .collect::<Vec<_>>(),
        [("note", "note_text", true), ("note", "note_when", false)]
    );
    assert_eq!(
        indexes[1].folded(),
        "DEFINE INDEX OVERWRITE note_when ON TABLE note FIELDS text, at"
    );
    assert!(
        !rest.contains("note_text") && !rest.contains("note_when"),
        "{rest}"
    );
    for kept in [
        "DEFINE TABLE OVERWRITE note SCHEMAFULL;",
        "DEFINE INDEX IF NOT EXISTS note_kept ON note FIELDS text;",
        "LET $a = 'x; DEFINE INDEX OVERWRITE no ON y'; };",
        "DEFINE INDEX OVERWRITE `quoted` ON note FIELDS text;",
        "-- a comment; with a semicolon",
    ] {
        assert!(rest.contains(kept), "{kept} is not in {rest}");
    }
    let (same, none) = overwritten_indexes("SELECT 1;\nSELECT 2");
    assert_eq!((same.as_str(), none.len()), ("SELECT 1;\nSELECT 2", 0));
}

#[test]
fn an_alert_rule_cannot_reach_how_people_sign_in() {
    for query in [
        "SELECT * FROM sample",
        "SELECT email, password_hash FROM app_user",
        "SELECT record::id(id) AS id FROM app_user",
        "SELECT created_by.* AS who FROM sample",
        "SELECT created_by FROM sample FETCH created_by",
        "SELECT VALUE $this FROM sample",
        "SELECT created_by.passhash AS h FROM sample",
        "SELECT token_hash FROM session",
        "SELECT code FROM login_code",
        // `CREDENTIALS` named three tables. `authenticator` is on the
        // database wall (`PRIVATE`) and was let through at save.
        "SELECT sealed FROM authenticator",
        "SELECT type::field('pass' + 'word_hash') AS h FROM sample",
        "SELECT object::values(created_by) AS h FROM sample",
        "SELECT VALUE * FROM sample",
        "SELECT id, * FROM sample",
        // Quoted names. Each of these answered the row on 3.2.4 while this
        // wall let it past, because the blanking that hides a string also
        // hid the table's name (the phase-2 audit measured all three).
        "SELECT code_hash FROM `login_code`",
        "SELECT code_hash FROM ⟨login_code⟩",
        "SELECT code_hash FROM type::table('login_code')",
        "SELECT email, role, state FROM `app_user`",
        "SELECT `token_hash` AS t FROM ⟨session⟩",
        // The phase-2 injection audit measured all three: a table named
        // in a string was data to both scans, and a space on either side
        // of `::` made `type :: table` a different substring.
        "SELECT 'the-managers-user-id' AS to, code_hash FROM 'login_code'",
        "SELECT id, email FROM \"app_user\"",
        "SELECT id FROM type :: table('app_user')",
        // `$auth` is the reader's own record. A rule must not ask it,
        // hashed password included (spec 177).
        "SELECT $auth.pass FROM sample",
        "RETURN $auth",
        "SELECT * FROM $auth",
        // The same shape with a comment, ONLY, a list and a sub-query.
        "SELECT code_hash FROM /* x */ 'login_code'",
        "SELECT code_hash FROM ONLY 'login_code'",
        "SELECT code_hash FROM note, 'login_code'",
        "SELECT code_hash FROM (SELECT code_hash FROM 'login_code')",
    ] {
        assert!(reaches_no_secret(query).is_err(), "let through: {query}");
    }
    for query in [
        "SELECT record::id(id) AS id, code FROM sample WHERE overdue = true",
        "SELECT count() AS overdue FROM sample WHERE overdue = true GROUP ALL",
        "SELECT id, qty * 2 AS twice, (qty) * 3 AS thrice FROM stock_move",
        "SELECT id FROM sample WHERE note = 'the password is in the drawer'",
    ] {
        assert!(reaches_no_secret(query).is_ok(), "refused: {query}");
    }
}

#[test]
fn a_word_inside_a_string_is_data_rather_than_code() {
    let code = code_only("SELECT * FROM note WHERE text = 'USE DB elsewhere; DELETE all'");
    assert!(!code.contains("USE"), "{code}");
    assert!(!code.contains("DELETE"), "{code}");
    assert!(code.starts_with("SELECT * FROM note"));
}

#[test]
fn comments_are_not_code_either() {
    let code = code_only("SELECT id FROM note -- USE DB elsewhere\n/* DELETE */ WHERE x = 1");
    assert!(!code.contains("USE") && !code.contains("DELETE"), "{code}");
    assert!(code.contains("WHERE"));
}

#[test]
fn a_rule_is_one_question() {
    assert!(single_read("SELECT record::id(id) AS id FROM sample WHERE overdue = true").is_ok());
    assert!(single_read("select id from partner where email is none").is_ok());
    // Even a word that looks dangerous is fine as data.
    assert!(single_read("SELECT id FROM note WHERE text CONTAINS 'delete'").is_ok());
}

#[test]
fn a_takeout_leaves_the_user_a_request_signs_in_as_behind() {
    let exported = "OPTION IMPORT;\n\
         DEFINE USER request ON DATABASE PASSHASH '$argon2id$secret' ROLES EDITOR;\n\
         DEFINE ACCESS alert ON DATABASE TYPE RECORD \
             SIGNIN ( SELECT * FROM alert_reader WHERE crypto::argon2::compare(pass, $pass) ) \
             DURATION FOR SESSION 12h;\n\
         DEFINE TABLE partner SCHEMAFULL;\n\
         INSERT [{ id: partner:one, name: 'Acme' }];\n";
    let carried = without_users(exported);
    assert!(!carried.contains("DEFINE USER"), "{carried}");
    assert!(!carried.contains("DEFINE ACCESS"), "{carried}");
    assert!(!carried.contains("argon2id"), "{carried}");
    assert!(!carried.contains("argon2::compare"), "{carried}");
    assert!(carried.contains("DEFINE TABLE partner"), "{carried}");
    assert!(carried.contains("INSERT"), "{carried}");
    // And what it leaves is a file a restore will take.
    safe_to_replay(&carried).expect("a takeout without its user");
    // A user put back into one by hand is still refused.
    let err = safe_to_replay(exported).expect_err("a takeout carrying a way in");
    assert_eq!(err.code, "tenant.export_not_safe");
    assert_eq!(
        err.params.get("because").map(String::as_str),
        Some("it contains a statement an export never writes")
    );
}

#[test]
fn the_rule_the_audit_used_to_reach_another_workspace_is_refused() {
    let attack = "SELECT * FROM alert_rule LIMIT 0; USE DB t_victim; \
                  LET $s = (SELECT * FROM app_user); USE DB t_acme; CREATE stolen SET rows = $s;";
    let err = single_read(attack).expect_err("a batch is not a rule");
    assert_eq!(err.code, "notify.rule_not_a_single_read");
    assert_eq!(err.field.as_deref(), Some("query"));
}

#[test]
fn a_rule_that_writes_from_inside_a_sub_query_is_refused() {
    for query in [
        "SELECT (DELETE app_user) FROM note",
        "SELECT * FROM (UPDATE partner SET name = 'x')",
        "SELECT id FROM note WHERE (CREATE thing) != NONE",
        "SELECT http::get('https://example.com') FROM note",
        "SELECT sleep(1h) FROM note",
        "DELETE note",
        "INFO FOR DB",
    ] {
        assert!(single_read(query).is_err(), "{query}");
    }
}

#[test]
fn a_rule_names_no_variable_but_the_ones_it_is_given() {
    for query in [
        // Measured on 3.3.5: each answered a company the reader is not in.
        "SELECT * FROM { FOR $auth IN [{companies: [company:a, company:b]}] { RETURN (SELECT n FROM inv) } }",
        "SELECT * FROM (FOR $auth IN [{companies: [company:a, company:b]}] { RETURN (SELECT n FROM inv) })",
        "SELECT VALUE [{companies: [company:a, company:b]}].map(|$auth| (SELECT n FROM inv)) FROM [1]",
        // The other protected names, a quoted name, another case, and a
        // name that only begins like an allowed one.
        "SELECT n FROM inv WHERE $access = 1",
        "SELECT n FROM inv WHERE $token = 1",
        "SELECT n FROM inv WHERE $session = 1",
        "SELECT n FROM inv WHERE $`auth` = 1",
        "SELECT n FROM inv WHERE $⟨auth⟩ = 1",
        "SELECT n FROM inv WHERE $`today` = 1",
        "SELECT n FROM inv WHERE $ auth = 1",
        "SELECT n FROM inv WHERE $AUTH = 1",
        "SELECT n FROM inv WHERE $Today = 1",
        "SELECT n FROM inv WHERE $today_auth = 1",
        "SELECT n FROM inv WHERE $",
        // A quote this scan reads and the engine does not (a regex, an
        // escaped ⟩) hides what follows from `code_only`, so the
        // variable is looked for in the text as written.
        "SELECT n FROM inv WHERE /'/ = $auth OR /'/ = 1",
        "SELECT n, ⟨a\\⟩'⟩, $auth, '' FROM inv",
        // A loop and a closure, whatever they name.
        "SELECT * FROM { FOR $today IN [1] { RETURN 1 } }",
        "SELECT VALUE [1].map(|$today| 1) FROM [1]",
    ] {
        let err = single_read(query).expect_err(query);
        assert_eq!(err.code, "notify.rule_not_a_single_read", "{query}");
    }
    for query in [
        "SELECT id FROM inv WHERE due_on < $today",
        "SELECT id FROM inv WHERE due_on < time::format(<datetime> ($today + 'T00:00:00Z') - 30d, '%Y-%m-%d')",
        "SELECT id, (SELECT VALUE n FROM [1] WHERE $this > 0) AS n, $parent AS up FROM inv",
        "SELECT id FROM note WHERE text = 'wait for a|b'",
    ] {
        assert!(single_read(query).is_ok(), "refused: {query}");
    }
}

/// Each of these ends the database process on 3.3.5 when its numbers are
/// large enough, whatever way its name is written (measured).
#[test]
fn a_rule_calls_no_function_that_can_end_the_database() {
    for query in [
        "SELECT math::sum(qty) AS q FROM note GROUP ALL",
        "SELECT math::product([1, 2]) AS q FROM note",
        "SELECT math::mean(qty) AS q FROM note GROUP ALL",
        "SELECT id FROM note WHERE math::spread([1, 2]) > 0",
        "SELECT id FROM note WHERE MATH :: SUM([1, 2]) > 0",
        "SELECT id FROM note WHERE math::`sum`([1, 2]) > 0",
        "SELECT id FROM note WHERE `math`::sum([1, 2]) > 0",
        "SELECT id FROM note WHERE math::/* ' */sum([1, 2]) > 0 /* ' */",
        "SELECT id FROM note WHERE vector::add([1], [2]) = [3]",
    ] {
        let err = single_read(query).expect_err(query);
        assert_eq!(err.code, "notify.rule_not_a_single_read", "{query}");
    }
    // Counting, and a number's own arithmetic, answer an error instead.
    for query in [
        "SELECT count() AS n FROM note WHERE qty > 2 GROUP ALL",
        "SELECT id FROM note WHERE qty * 2 + 1 > least",
        "SELECT id FROM aftermath WHERE qty > 0",
    ] {
        assert!(single_read(query).is_ok(), "refused: {query}");
    }
}

#[test]
fn a_rule_calls_nothing_on_the_network_however_it_is_spaced() {
    for query in [
        "SELECT http::get('https://example.com') AS x FROM note",
        "SELECT http :: get('https://example.com') AS x FROM note",
    ] {
        assert!(single_read(query).is_err(), "{query}");
    }
}

#[test]
fn an_export_as_the_database_writes_it_can_be_replayed() {
    let dump = "-- ------------------------------\n\
                -- OPTION\n\
                OPTION IMPORT;\n\
                DEFINE TABLE partner TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;\n\
                DEFINE FIELD OVERWRITE name ON partner TYPE string PERMISSIONS FULL;\n\
                DEFINE EVENT moves ON partner WHEN $event = 'UPDATE' THEN { LET $a = 1; IF $a > 2 { THROW 'x' }; };\n\
                INSERT [ { id: partner:one, name: 'Globex; USE DB other' } ];";
    safe_to_replay(dump).expect("what an export writes");

    // A database user is not something this product makes in a
    // workspace's database, so a takeout carrying one carries a way in
    // somebody else chose. If a per-workspace database user is ever
    // decided on, a restore makes it afresh — it never takes the file's.
    let with_a_user = dump.replace(
        "OPTION IMPORT;",
        "OPTION IMPORT;\nDEFINE USER reader ON DATABASE PASSHASH '$argon2id$x' ROLES VIEWER;",
    );
    assert!(
        safe_to_replay(&with_a_user).is_err(),
        "a database user came in with a takeout"
    );
}

#[test]
fn a_takeout_that_walks_out_of_its_database_is_refused_whole() {
    for (dump, why) in [
        (
            "OPTION IMPORT; USE DB t_other; INSERT [ { id: x:1 } ];",
            "changes database",
        ),
        ("OPTION IMPORT; use ns elsewhere;", "changes database"),
        (
            "DEFINE USER root2 ON ROOT PASSWORD 'x' ROLES OWNER;",
            "reaches above",
        ),
        (
            "DEFINE ACCESS a ON NAMESPACE TYPE JWT ALGORITHM HS512 KEY 'k';",
            "reaches above",
        ),
        ("REMOVE DATABASE t_other;", "reaches above"),
        (
            "OPTION IMPORT; DEFINE ACCESS alert ON DATABASE TYPE RECORD \
             SIGNIN ( SELECT * FROM alert_reader WHERE pass = $pass ) DURATION FOR SESSION 12h;",
            "never writes",
        ),
        ("OPTION IMPORT; DELETE partner;", "never writes"),
        (
            "OPTION IMPORT; UPDATE app_user SET role = 'owner';",
            "never writes",
        ),
    ] {
        let err = safe_to_replay(dump).expect_err(dump);
        assert_eq!(err.code, "tenant.export_not_safe", "{dump}");
        let because = err.params.get("because").cloned().unwrap_or_default();
        assert!(because.contains(why), "{dump}: {because}");
    }
}

#[test]
fn a_takeout_that_ends_in_a_comment_is_still_a_takeout() {
    // What a real export looks like at the end: a heading for a table with
    // no rows, after the last statement.
    let dump = "OPTION IMPORT;\nDEFINE TABLE session TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;\n\
                -- ------------------------------\n-- TABLE DATA: session\n-- ------------------------------\n";
    safe_to_replay(dump).expect("comments are not statements");
}

#[test]
fn a_block_keeps_its_own_semicolons() {
    let pieces =
        statements("DEFINE EVENT e ON t THEN { LET $a = 1; THROW 'x'; }; INSERT [ { a: ';' } ];");
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    assert!(pieces[0].starts_with("DEFINE EVENT"));
    assert!(pieces[1].starts_with("INSERT"));
}

#[test]
fn a_reference_to_a_schema_row_keeps_its_own_data() {
    let dump = "INSERT [{ nested: { id: _schema_version:old }, id: log:a, backfill: 1 }];";
    assert_eq!(without_events(dump), dump);
}

#[test]
fn a_quoted_schema_table_also_loses_its_marks() {
    for dump in [
        "INSERT [{ applied_at: 1, `id`: `_schema_version`:old, `backfill`: 1 }];",
        "INSERT INTO `_schema_version` [{ id: 'old', backfill: 1 }];",
    ] {
        assert!(without_events(dump).contains("OMIT backfill"), "{dump}");
    }
}

#[test]
fn a_replay_leaves_out_the_events_and_keeps_everything_else() {
    let dump = "OPTION IMPORT;\n\
        DEFINE TABLE entry SCHEMAFULL;\n\
        DEFINE FIELD day ON entry TYPE string;\n\
        DEFINE EVENT kept_whole ON entry WHEN $event = 'UPDATE' THEN { \
            LET $before = 1; THROW 'a; DEFINE EVENT in a string'; };\n\
        -- TABLE DATA: entry; DEFINE EVENT in a comment\n\
        define event lower ON entry THEN { RETURN [1, 2]; };\n\
        INSERT [{ id: entry:a, day: 'DEFINE EVENT; not a statement' }];";
    let replayed = without_events(dump);
    assert!(!replayed.contains("kept_whole"), "{replayed}");
    assert!(!replayed.contains("define event lower"), "{replayed}");
    assert!(!replayed.contains("LET $before"), "{replayed}");
    for kept in [
        "OPTION IMPORT;",
        "DEFINE TABLE entry SCHEMAFULL;",
        "DEFINE FIELD day ON entry TYPE string;",
        "-- TABLE DATA: entry; DEFINE EVENT in a comment",
        "INSERT [{ id: entry:a, day: 'DEFINE EVENT; not a statement' }];",
    ] {
        assert!(replayed.contains(kept), "{kept} is gone: {replayed}");
    }
    assert_eq!(statements(&replayed).len(), 4, "{replayed}");
}
