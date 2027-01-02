use super::scanner::{code_only, words};
use crate::error::{AppError, Result};

/// Words that change something, or reach outside the database, and so have no
/// place in a question. A rule that needs one of these is not a rule.
const NOT_A_QUESTION: [&str; 23] = [
    "CREATE", "UPDATE", "UPSERT", "DELETE", "RELATE", "INSERT", "DEFINE", "REMOVE", "ALTER", "USE",
    "LET", "BEGIN", "COMMIT", "CANCEL", "KILL", "LIVE", "OPTION", "REBUILD", "THROW", "SLEEP",
    "ACCESS", "INFO", "FOR",
];

/// The variables a rule may name: `$today`, which every run binds, and the two
/// SurrealQL defines for a sub-query.
const RULE_VARIABLES: [&str; 3] = ["today", "this", "parent"];

/// Whether every `$` in the text begins one of [`RULE_VARIABLES`], written
/// plainly and in lower case.
///
/// A loop variable or a closure's argument may be named like the value the
/// table permissions read, and then stands in for it (GHSA-ffvm-mqh3-7986,
/// measured on 3.3.5). The text is read as written, strings and comments
/// included, as the semicolon is: a quoted name is blank in `code_only`, and a
/// quote inside a regex would hide whatever follows it.
fn names_only_rule_variables(query: &str) -> bool {
    query.split('$').skip(1).all(|after| {
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        RULE_VARIABLES.contains(&&after[..end])
    })
}

/// Function families a rule may not call. A sum, product, mean, spread or
/// vector over numbers that leave a decimal's range does not answer an error on
/// 3.3.5: it ends the database process, for every workspace on it
/// (GHSA-g422-fj9r-m92g, and the rest measured on 3.3.5).
const ENDS_THE_DATABASE: [&str; 2] = ["MATH", "VECTOR"];

/// An alert rule's query: exactly one `SELECT`, and nothing that writes, waits,
/// or leaves the database.
///
/// A semicolon is refused anywhere, even inside a string, because a rule is one
/// question and the schema says the same with one simple check. A word that
/// writes is refused even inside a sub-query, because SurrealQL lets a `SELECT`
/// contain `(DELETE …)` and a rule that changes data would do it without an
/// entry in the audit chain. Network calls are refused for the same reason.
///
/// A rule names no variable but the ones it is given, and holds no loop and no
/// closure. No `|` at all, so "or" is written `OR`.
///
/// It calls nothing in [`ENDS_THE_DATABASE`]. The words are looked for in the
/// text as written, because a quoted name or a comment can hide a function's
/// name from `code_only`.
pub fn single_read(query: &str) -> Result<()> {
    let refused = || AppError::new("notify.rule_not_a_single_read").on_field("query");
    if query.contains(';') || !names_only_rule_variables(query) {
        return Err(refused());
    }
    if words(query)
        .iter()
        .any(|word| ENDS_THE_DATABASE.contains(&word.as_str()))
    {
        return Err(refused());
    }
    let code = code_only(query);
    if code.contains('|') {
        return Err(refused());
    }
    let found = words(&code);
    if found.first().map(String::as_str) != Some("SELECT") {
        return Err(refused());
    }
    if found
        .iter()
        .any(|word| NOT_A_QUESTION.contains(&word.as_str()))
    {
        return Err(refused());
    }
    // `http::get(...)` and friends: the words are HTTP and GET, and a rule has
    // no business calling out of the building.
    if colons_tight(&code).to_lowercase().contains("http::") {
        return Err(refused());
    }
    Ok(())
}

/// The query with its string literals blanked and its quoted names kept.
///
/// `code_only` blanks both, which is right for "what does this statement do"
/// and wrong for "what does it name": a backtick or ⟨⟩ in SurrealQL quotes an
/// identifier, so blanking it hides a table name rather than a value.
fn strings_blanked(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let quote = c;
            out.push(' ');
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    out.push(' ');
                    i += 1;
                    if i < chars.len() {
                        out.push(' ');
                        i += 1;
                    }
                    continue;
                }
                if chars[i] == quote {
                    out.push(' ');
                    i += 1;
                    break;
                }
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // A quoted name is a name: the quotes go, the letters stay.
        out.push(if c == '`' || c == '⟨' || c == '⟩' {
            ' '
        } else {
            c
        });
        i += 1;
    }
    out
}

/// One piece of a query as the wall reads it, with comments and whitespace
/// gone and a quoted string kept apart from a quoted name.
enum Token {
    Word(String),
    QuotedName,
    String,
    Open,
    Close,
    Comma,
    Other,
}

fn tokens(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if (c == '-' && next == Some('-')) || (c == '/' && next == Some('/')) || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            if i < chars.len() {
                i += 2;
            }
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(Token::String);
            continue;
        }
        if c == '`' || c == '⟨' {
            let close = if c == '`' { '`' } else { '⟩' };
            i += 1;
            while i < chars.len() && chars[i] != close {
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(Token::QuotedName);
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            tokens.push(Token::Word(
                chars[start..i].iter().collect::<String>().to_uppercase(),
            ));
            continue;
        }
        tokens.push(match c {
            '(' | '[' | '{' => Token::Open,
            ')' | ']' | '}' => Token::Close,
            ',' => Token::Comma,
            _ => Token::Other,
        });
        i += 1;
    }
    tokens
}

/// Whether any quoted **string** sits where a table name goes, at any depth:
/// `FROM 'login_code'`, `FROM ONLY "app_user"`, `FROM note, 'login_code'`, or
/// the same inside a sub-query. A string there is a name the word scan cannot
/// see, because a string elsewhere is data and has to stay invisible.
fn a_string_names_a_table(text: &str) -> bool {
    const ENDS_FROM: [&str; 15] = [
        "WHERE",
        "SPLIT",
        "GROUP",
        "ORDER",
        "LIMIT",
        "START",
        "FETCH",
        "TIMEOUT",
        "PARALLEL",
        "EXPLAIN",
        "OMIT",
        "WITH",
        "TEMPFILES",
        "RETURN",
        "VERSION",
    ];
    let mut depth = 0_i32;
    let mut in_from = std::collections::HashSet::new();
    let mut expecting_table = std::collections::HashSet::new();
    for token in tokens(text) {
        match token {
            Token::Close => {
                depth = (depth - 1).max(0);
                in_from.retain(|at| *at <= depth);
                expecting_table.retain(|at| *at <= depth);
            }
            Token::Open => {
                // A parenthesised table expression is not itself a name; a
                // sub-query inside it is read at its own depth.
                expecting_table.remove(&depth);
                depth += 1;
            }
            Token::Word(word) => {
                if word == "FROM" {
                    in_from.insert(depth);
                    expecting_table.insert(depth);
                    continue;
                }
                if !in_from.contains(&depth) {
                    continue;
                }
                if ENDS_FROM.contains(&word.as_str()) {
                    in_from.remove(&depth);
                    expecting_table.remove(&depth);
                    continue;
                }
                if expecting_table.contains(&depth) {
                    if word == "ONLY" {
                        continue;
                    }
                    expecting_table.remove(&depth);
                }
            }
            Token::QuotedName => {
                expecting_table.remove(&depth);
            }
            Token::String => {
                if expecting_table.contains(&depth) {
                    return true;
                }
            }
            Token::Comma => {
                if in_from.contains(&depth) {
                    expecting_table.insert(depth);
                }
            }
            Token::Other => {}
        }
    }
    false
}

/// The same text with the whitespace around `::` folded away, because the
/// lexer accepts `type :: table` and a raw substring does not.
fn colons_tight(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' && chars.get(i + 1) == Some(&':') {
            while out.chars().next_back().is_some_and(char::is_whitespace) {
                out.pop();
            }
            out.push_str("::");
            i += 2;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Workspace tables the alert reader may not read (spec 177). Each is
/// `PERMISSIONS NONE`. Every other workspace table is `PERMISSIONS FOR
/// select FULL`, which leaves create, update and delete at none.
///
/// The later entries are not named in the spec's list. A secret-shaped field
/// on each one is why they are here.
pub const PRIVATE: [&str; 80] = [
    // Internal state for company statements and depreciation retries.
    "statement_year",
    "posting_wait",
    "asset_review",
    "app_user",
    "session",
    "login_code",
    // Public credentials and one-time ceremony state (spec 206).
    "passkey",
    "passkey_ceremony",
    "join_code",
    // A forgotten-password token, stored only as a hash (spec 178).
    "password_reset",
    "door_key",
    // When an owner last stopped being one: a row two of them collide on.
    "owner_leaving",
    // Who else could have asked for a leave that waits: no list shows it.
    "delegation_asked",
    "api_key",
    "authenticator",
    "authenticator_setup",
    "oauth_code",
    "oauth_refresh",
    "agent_key",
    "sso_secret",
    "mail_secret",
    // A workspace mailbox password, sealed the same way (spec 178).
    "mail_box_secret",
    // A Gmail or Outlook refresh token and client secret, sealed (spec 178, B45).
    "mail_oauth",
    // One person's refresh token and client secret, sealed the same way (spec 178).
    "person_oauth",
    // A signing certificate's private key, sealed (spec 178). A restore
    // elsewhere asks the owner to store the certificate again.
    "signing_certificate_secret",
    // A directory's service password, sealed (spec 178, B53).
    "ldap_secret",
    // A Web Push signing key and a browser's auth secret, sealed (spec 178, B47).
    "push_secret",
    "push_auth",
    // A webhook secret a rule signs with, sealed (spec 178).
    "automation_secret",
    "webhook_endpoint",
    "audit",
    // A write the chain has not yet recorded (ADR 0011): who, and which action.
    "audit_open",
    // The database tracks the newest journal stamp for lock exceptions.
    // No person or alert rule reads it.
    "journal_watermark",
    // A shelf lock reveals when goods moved in another company.
    "stock_shelf_guard",
    "stock_counter_sale",
    "stock_day",
    "notification",
    // An import can span companies. Only the importer checks the whole set.
    "import_claim",
    "import_job",
    "import_row",
    "alert_rule",
    "job",
    "alert_reader",
    "einvoice_credential",
    "crm_whatsapp_secret",
    // An SMS provider key, sealed (spec 192). The communication module owns it.
    "sms_secret",
    // An iyzico key and secret, sealed (spec 185). The payment module owns
    // the table.
    "payment_secret",
    // A card provider's token, the only thing that can charge the kept card
    // (spec 192, group F). The payment module owns the table.
    "stored_card",
    // One order asked of PayTR: the address of its payment page, sealed, is on
    // the row while it may still be opened. The payment module owns the table.
    "payment_try",
    "portal_link",
    "portal_code",
    // One row per spent decision code. Two presses at once both wrote
    // `used_at`; the unique key here lets one through (invariant 859).
    "portal_code_use",
    // The hourly cap's claims link to the secret link and code (invariant 872).
    "portal_code_claim",
    // A stranger's portal sign-up waiting for its mail: their name, their
    // address and the mailed link's digest; and one row per answered link.
    "portal_sign_up",
    "portal_sign_up_use",
    // When an address was last mailed a sign-up link: the digest of
    // the lowercased address, which a reader could match against a guess.
    "portal_sign_up_mailed",
    "campaign_recipient",
    // Campaign personal data is exposed only by its narrow actions (spec 201).
    "contact_consent",
    "mailing_list_member",
    "campaign_bounce",
    "address_bounce",
    "sms_campaign_recipient",
    "iys_evidence",
    // A site visitor's conversation token and the address they gave (spec 178,
    // B42). The words are the channel's; only the digest of the token is here.
    "livechat_conversation",
    // When an address was last mailed a link to prove it: the
    // digest of the address, which a reader could match against a guess.
    "livechat_proof_mailed",
    // The public site's cookie and the digest that ties a visitor to the pages
    // they opened (spec 197). The cookie itself is never stored.
    "cookie_choice",
    "site_visitor",
    "recall_pack",
    "signing_key",
    "rating_invite",
    "kiosk_badge",
    // The outside course cookie's digest. The secret itself is never stored.
    // The trainings module owns the table, and no alert rule reads it.
    "course_learner_session",
    // The code mailed to an outside learner's address, stored only as a digest.
    "course_learner_code",
    // How many codes an address was mailed lately, under its pseudonym, which
    // a reader could match against a guess.
    "course_learner_mailed",
    // A cashier's PIN hash (spec 178, A50). The till module owns it, and no
    // alert rule reads it.
    "pos_cashier",
    // Drawer reconciliation is internal. A reader sees only the session
    // supplement after the till's company wall has been checked.
    "pos_late_cash",
    // A table's QR menu code (spec 178, A52). Knowing it orders for that table.
    "pos_menu_code",
    // A counter kiosk's code (spec 178, pos_self_order). Knowing it orders at
    // that till, and there is no table behind it.
    "pos_kiosk_code",
    // A ticket's QR code (spec 188, spec 177). Knowing it is the ticket.
    // The registration itself stays readable; only the code is here.
    "event_pass",
    // An agent's proposal keeps what the action will be called with, a key
    // or a secret included (spec 211 §3). Only the server reads it.
    "proposal",
];

/// Words that name a secret, wherever they appear in a word:
/// `password_hash`, `token_hash`, `api_secret`.
const SECRET_WORDS: [&str; 6] = [
    "PASSWORD", "PASSHASH", "TOKEN", "SECRET", "APIKEY", "TICKET",
];

/// Whether `word` is a table the alert reader may not read. `words` has
/// already upper-cased it; `PRIVATE` is the same list the database wall uses.
fn names_a_private_table(word: &str) -> bool {
    PRIVATE.iter().any(|table| word.eq_ignore_ascii_case(table))
}

/// An alert rule's query reaches no secret.
///
/// A rule's rows are copied into a notification and sent to a role, so a rule
/// is a way to show somebody what the rule's author could read. Writing one is
/// the owner's alone for that reason; this is the second wall, for the owner
/// too, because what a rule can show should never include how people sign in.
///
/// Not a sandbox: SurrealQL is too large a language to prove a query harmless
/// by reading it. What it refuses is every way this scan knows to reach a
/// credential without naming one — a whole row (`*`), a link opened whole
/// (`FETCH`), the row as a value (`$this`, `$parent`), the session itself
/// (`$auth`, which on the reader is the record that holds the password
/// hash), a field named by a string (`type::field`) — and every name that
/// says what it holds.
pub fn reaches_no_secret(query: &str) -> Result<()> {
    let refused = || AppError::new("notify.rule_reads_a_secret").on_field("query");
    let code = code_only(query);
    // The names are looked for in a second text, one that keeps quoted
    // **identifiers**. `code_only` blanks anything in backticks or ⟨⟩ along
    // with the strings — and in SurrealQL those quote a name, not a value, so
    // the blanking removed exactly what this wall is looking for: measured on
    // 3.2.4, ``SELECT code_hash FROM `login_code` `` and
    // `SELECT code_hash FROM ⟨login_code⟩` both answered the row, past a wall
    // built to refuse that table, and `evaluate` then copies the row into a
    // notification. A string a rule compares against is still data — a rule may
    // look for a note that says the word "password" — so strings are still
    // blanked here.
    let named = words(&strings_blanked(query));
    if named.iter().any(|word| {
        names_a_private_table(word) || SECRET_WORDS.iter().any(|secret| word.contains(secret))
    }) {
        return Err(refused());
    }
    let found = words(&code);
    if found.iter().any(|word| {
        names_a_private_table(word)
            || SECRET_WORDS.iter().any(|secret| word.contains(secret))
            || word == "FETCH"
    }) {
        return Err(refused());
    }
    // The pinned driver exposes `surrealdb::parse::value` and not the query
    // parser (`surrealdb_core::syn` is not reachable from the dependency this
    // crate is given), so this is the fallback, not a parse. A table name
    // written as a string is refused, and the lexer's whitespace around `::`
    // is folded before the dynamic names are looked for.
    if a_string_names_a_table(query) {
        return Err(refused());
    }
    // `type::table` names a table from text the way `type::field` names a
    // field, so it is the same door: measured on 3.2.4,
    // `SELECT code_hash FROM type::table('login_code')` answered the row, and
    // `type :: table('login_code')` answered it too until the colons were
    // read with the whitespace the lexer allows.
    let lower = colons_tight(query).to_lowercase();
    if [
        "$this",
        "$parent",
        "$auth",
        "type::field",
        "type::table",
        "object::",
    ]
    .iter()
    .any(|reach| lower.contains(reach))
    {
        return Err(refused());
    }
    // `*` as a projection or at the end of a path. A `*` after a value is a
    // multiplication, which a rule may do.
    for (at, _) in code.match_indices('*') {
        let before = code[..at].trim_end();
        let multiplies = before
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ')' || c == ']')
            && !before.to_uppercase().ends_with("SELECT")
            && !before.to_uppercase().ends_with("VALUE");
        if !multiplies {
            return Err(refused());
        }
    }
    Ok(())
}
