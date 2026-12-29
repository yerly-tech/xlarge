//! The error contract: a code, its parameters, and the field it belongs to.
//!
//! The API never returns prose (ADR 0007). A client translates the code from a
//! dictionary its module ships. A rule broken inside the database raises the
//! same shape, so there is no second translation layer: a `THROW` in a
//! `schema.surql` carries a JSON object with these fields and arrives here
//! unchanged.

use std::collections::BTreeMap;
use std::fmt;

pub type Result<T> = std::result::Result<T, AppError>;

/// What the client receives. `status` is transport, not contract, so it is not
/// serialised.
#[must_use]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppError {
    pub code: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip, default = "default_status")]
    pub status: u16,
}

/// What a write in a read-only module is refused with.
pub(crate) const READ_ONLY: &str = "entitlement.read_only";

fn default_status() -> u16 {
    400
}

impl AppError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            params: BTreeMap::new(),
            field: None,
            status: 400,
        }
    }

    pub fn not_found(code: impl Into<String>) -> Self {
        Self {
            status: 404,
            ..Self::new(code)
        }
    }

    pub fn conflict(code: impl Into<String>) -> Self {
        Self {
            status: 409,
            ..Self::new(code)
        }
    }

    /// Nobody is signed in, or the token is no longer good. Distinct from
    /// `forbidden`, which means the caller is known and may not do this.
    pub fn unauthorized(code: impl Into<String>) -> Self {
        Self {
            status: 401,
            ..Self::new(code)
        }
    }

    /// Too many attempts. The caller is told to wait, not what was wrong.
    pub fn too_many(code: impl Into<String>) -> Self {
        Self {
            status: 429,
            ..Self::new(code)
        }
    }

    pub fn forbidden(code: impl Into<String>) -> Self {
        Self {
            status: 403,
            ..Self::new(code)
        }
    }

    /// The route used to do this and no longer does. `params.use` names the
    /// route that replaced it, so the old caller fails loudly.
    pub fn gone(code: impl Into<String>) -> Self {
        Self {
            status: 410,
            ..Self::new(code)
        }
    }

    /// Others were writing the same thing and kept winning for as long as the
    /// write would wait (spec 141). Worth trying again in a moment; nothing
    /// the caller did, and nothing changed.
    pub fn busy(code: impl Into<String>) -> Self {
        Self {
            status: 503,
            ..Self::new(code)
        }
    }

    /// The work was cut off because it ran past its deadline. Worth trying
    /// again later; not the caller's mistake.
    pub fn took_too_long(code: impl Into<String>) -> Self {
        Self {
            status: 503,
            ..Self::new(code)
        }
    }

    /// Whether nobody knows if what failed was saved, because the reply was
    /// lost. Whoever takes back what they did, gives a key back or says that
    /// nothing was saved asks this first, and then does none of the three.
    pub fn outcome_is_unknown(&self) -> bool {
        matches!(self.code.as_str(), "db.outcome_unknown" | "db.unreachable")
    }

    /// What a lost reply means to whoever was saving: the write may have been
    /// saved, and nobody knows. Any other failure is unchanged.
    pub(crate) fn of_a_write(self) -> Self {
        if self.code == "db.unreachable" {
            Self::busy("db.outcome_unknown")
        } else {
            self
        }
    }

    /// The other way round: a read that lost its reply has saved nothing.
    pub(crate) fn of_a_read(self) -> Self {
        if self.code == "db.outcome_unknown" {
            Self::busy("db.unreachable")
        } else {
            self
        }
    }

    pub fn internal(code: impl Into<String>) -> Self {
        Self {
            status: 500,
            ..Self::new(code)
        }
    }

    /// A write in a module that is open to read and closed to every write,
    /// whichever way it was refused: `Ctx::refuse_read_only` before it, or the
    /// connection itself (`db::Conn`).
    pub fn is_read_only(&self) -> bool {
        self.code == READ_ONLY
    }

    pub fn with(mut self, key: impl Into<String>, value: impl fmt::Display) -> Self {
        self.params.insert(key.into(), value.to_string());
        self
    }

    /// Which field the refusal is about, as the wire spells it.
    ///
    /// A column is `customs_code` and the wire is `customsCode` — "JSON is camel
    /// case, a column is not" is the product's own rule, written at the top of
    /// every module's model. A refusal carrying the column's spelling names a
    /// field no screen has, so the mark lands nowhere and the person is shown a
    /// general error for a box they can see. Nobody noticed for a phase and a
    /// half because every field refused so far was one word, where the two
    /// spellings are the same.
    ///
    /// Folded here rather than at each call site, so a module that writes
    /// `on_field("customs_code")` — which is what its schema says — is right.
    pub fn on_field(mut self, field: impl Into<String>) -> Self {
        self.field = Some(camel_case(&field.into()));
        self
    }

    /// A refusal built from what could not be read, naming the field when the
    /// reader named one.
    ///
    /// Every action used to hard-code a field per parse step, so one
    /// `from_value` blamed one box whatever was actually wrong: a product sent
    /// with no unit was refused **on `sku`**, and the person stared at a SKU
    /// that was fine. A missing `version` was reported on `id`. The box with
    /// the mark on it was decided when the code was written, not when the
    /// refusal happened.
    ///
    /// Measured, because the shape of these messages is what this reads:
    /// serde says ``missing field `unit` `` and ``unknown field `colour` ``, and
    /// it does **not** name a field for a wrong type — that one says only
    /// `invalid type: integer 3, expected a string`. So the field is set when
    /// it can be known and left off when it cannot, and a refusal with no field
    /// is shown against the form rather than against the wrong box. Unnamed is
    /// worse than named; it is much better than named wrong.
    pub fn bad_input(err: &serde_json::Error) -> Self {
        Self::bad_input_at(err, None)
    }

    /// `bad_input`, told where the reader was when it went wrong: a number
    /// typed as `6,5`, which serde refuses without naming the field, is marked
    /// on its own box rather than on none (the phase-3 audit). A field serde
    /// names — a missing one, an unknown one — is still the one it names.
    pub fn bad_input_at(err: &serde_json::Error, under: Option<&str>) -> Self {
        let error = Self::new("action.bad_input");
        match field_in(&err.to_string()).or_else(|| under.map(str::to_string)) {
            Some(field) => error.on_field(field),
            None => error,
        }
    }
}

/// The field a serde refusal names, where it names one.
///
/// ``missing field `unit` `` and ``unknown field `colour` `` both put the name
/// in backticks; everything else does not name a field at all.
fn field_in(message: &str) -> Option<String> {
    for opening in ["missing field `", "unknown field `"] {
        if let Some(rest) = message.strip_prefix(opening)
            && let Some(name) = rest.split('`').next()
            && !name.is_empty()
        {
            return Some(name.to_string());
        }
    }
    None
}

/// `customs_code` as the wire spells it: `customsCode`.
pub(crate) fn camel_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for ch in key.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if !self.params.is_empty() {
            write!(f, " {:?}", self.params)?;
        }
        Ok(())
    }
}

impl std::error::Error for AppError {}

/// Turn a database failure into the contract.
///
/// A rule the schema enforces with `THROW '{"code":"...","field":"..."}'`
/// arrives as text. We look for that object anywhere in the message and use it;
/// anything else is ours to answer for, not the caller's, so it becomes a 500
/// whose kind and code are logged rather than the database's sentence.
impl From<surrealdb::Error> for AppError {
    fn from(err: surrealdb::Error) -> Self {
        from_database_error(&err)
    }
}

/// A database failure, logged by what it was rather than what it said.
///
/// SurrealDB's message can quote the values of the statement that failed — an
/// outside value, a claim's proof, a person's address — so neither the log nor
/// the answer may carry it. Its kind and the contract's code are enough to
/// find the failure; `statement` is the one in a transaction that caused it,
/// where the caller knows it.
pub(crate) fn from_database_error(err: &surrealdb::Error) -> AppError {
    from_database_error_at(err, None)
}

pub(crate) fn from_database_error_at(err: &surrealdb::Error, statement: Option<usize>) -> AppError {
    let mapped = map_database_error(err);
    if mapped.code == "db.not_permitted" {
        tracing::error!(
            kind = err.kind_str(),
            code = %mapped.code,
            statement = ?statement,
            "the database refused the server"
        );
    } else if mapped.code == "db.unexpected" {
        tracing::error!(
            kind = err.kind_str(),
            code = %mapped.code,
            statement = ?statement,
            "unmapped database error"
        );
    }
    mapped
}

/// Map a database failure without logging it, for a caller that logs the line
/// itself with the action it knows.
pub(crate) fn map_database_error(err: &surrealdb::Error) -> AppError {
    // The reply was lost. That is no evidence of a rollback, even where the
    // transport calls its error retryable: only a confirmed conflict can be
    // tried again. What it means is the caller's to say (`of_a_write`).
    if err.is_connection() || session_ended(err) {
        return AppError::busy("db.unreachable");
    }
    from_database_text(&err.to_string())
}

/// Whether the driver's session is over: the database came back without it, or
/// refused to sign it in again. The driver then answers every statement itself
/// and sends none (surrealdb 4.1.5, remote/ws/mod.rs 337-353), until the pool
/// has replaced the connection. A replay refused earlier is kept as its words.
fn session_ended(err: &surrealdb::Error) -> bool {
    use surrealdb::types::{AuthError, NotAllowedError, NotFoundError};
    matches!(
        err.not_allowed_details(),
        Some(NotAllowedError::Auth(
            AuthError::InvalidAuth | AuthError::SessionExpired | AuthError::TokenExpired
        ))
    ) || matches!(err.not_found_details(), Some(NotFoundError::Session { .. }))
        || (err.is_internal() && err.message() == "There was a problem with authentication")
}

/// What the database said, turned into what the caller is told.
///
/// Separate from `map_database_error` because a failed transaction reports
/// several errors and only one of them is the cause: `db.rs` finds that one.
/// This reads the text, and never writes it anywhere.
pub(crate) fn from_database_text(text: &str) -> AppError {
    if let Some(thrown) = extract_thrown(text) {
        return thrown;
    }
    if let Some(duplicate) = extract_duplicate(text) {
        return duplicate;
    }
    if let Some(invalid) = extract_field_rule(text) {
        return invalid;
    }
    if let Some(readonly) = extract_readonly(text) {
        return readonly;
    }
    if let Some(coerced) = extract_field_coerce(text) {
        return coerced;
    }
    // Two writers touched the same thing at the same moment and the
    // database let one through. Worth another try, and worth saying so,
    // rather than an unexpected failure the caller cannot tell apart from
    // a real one.
    // A statement ran past the `TIMEOUT` it carried, and the database cut
    // it off itself (`db::READ_DEADLINE`).
    if text.contains("exceeded the timeout") {
        return AppError::took_too_long("db.took_too_long");
    }
    if text.contains("Transaction conflict")
        || text.contains("can be retried")
        || undone_by_a_changing_index(text)
    {
        return AppError::conflict("db.conflict");
    }
    // The server itself is not allowed to do what it tried: it did not sign
    // in, or signed in as somebody too small. That is a setup problem an
    // operator can fix, so it gets a code of its own rather than a shrug.
    if text.contains("Not enough permissions") || text.contains("Anonymous access not allowed") {
        return AppError::internal("db.not_permitted");
    }
    // An internal failure is ours to answer for, not the caller's. The text
    // stays here: a client is sent only the code.
    AppError::internal("db.unexpected")
}

/// A write SurrealDB undid because an index it had to keep was replaced, or
/// that index's build started over or finished, while the write was under way
/// (measured on surrealdb 4.1.4). The server replaces indexes behind people at
/// work after an upgrade (`index_build`). Nothing of the write was stored, and
/// sent again it meets the index as it now is, so it is a collision. SurrealDB
/// gives it no kind of its own, only these words.
fn undone_by_a_changing_index(text: &str) -> bool {
    text.strip_prefix("Index building has been cancelled: Index ")
        .is_some_and(|reason| {
            reason.contains(" mid-transaction") || reason.ends_with(" build generation changed")
        })
}

/// A field rule refusing a value is the most common refusal there is, and
/// SurrealDB states it in prose: "Found '' for field `name`, ... but field must
/// conform to: ...". The caller does not need the prose; it needs to know which
/// field to put a mark next to.
fn extract_field_rule(text: &str) -> Option<AppError> {
    if !text.contains("but field must conform to") {
        return None;
    }
    let marker = "for field `";
    let start = text.find(marker)? + marker.len();
    let end = text[start..].find('`')? + start;
    Some(AppError::new("db.invalid_value").on_field(&text[start..end]))
}

/// A `TYPE` refusing a value names the column but is not a rule a person can
/// fix, so it stays a 500 (the contract says so). The column is still safe to
/// hand back, and without it an operator cannot tell which field a schema
/// change broke.
fn extract_field_coerce(text: &str) -> Option<AppError> {
    let marker = "Couldn't coerce value for field `";
    let start = text.find(marker)? + marker.len();
    let end = text[start..].find('`')? + start;
    Some(AppError::internal("db.unexpected").on_field(&text[start..end]))
}

/// A field marked `READONLY` refusing a change is a rule too, and SurrealDB
/// states it in prose: "Found changed value for field `x`, with record `…`,
/// but field is readonly". The prose stays here; the caller is told the field.
fn extract_readonly(text: &str) -> Option<AppError> {
    if !text.contains("but field is readonly") {
        return None;
    }
    let marker = "for field `";
    let start = text.find(marker)? + marker.len();
    let end = text[start..].find('`')? + start;
    Some(AppError::new("db.readonly").on_field(&text[start..end]))
}

/// A unique index refusing a duplicate is a rule too, but SurrealDB states it
/// in prose rather than throwing ours. The platform recognises the shape and
/// names the index; the module turns that into its own code, the way the
/// previous system's SQLSTATE mapper did.
fn extract_duplicate(text: &str) -> Option<AppError> {
    let marker = "Database index `";
    let start = text.find(marker)? + marker.len();
    let end = text[start..].find('`')? + start;
    Some(AppError::conflict("db.duplicate").with("index", &text[start..end]))
}

/// What SurrealDB writes in front of the value a `THROW` carried.
const THROWN: &str = "An error occurred: ";

fn extract_thrown(text: &str) -> Option<AppError> {
    // Only what follows the marker a THROW leaves, and only if all of it is the
    // object. Looking for braces anywhere in the message let a caller choose the
    // code: a value that fails a field rule is quoted back in the message, so a
    // name written as {"code":"identity.no_session"} became the refusal.
    //
    // A THROW may name a value a person typed — the place a move was refused
    // at, the batch that is past its day — and then this object is only JSON
    // while that text is escaped. A place called `A"B` made the commonest
    // refusal in a warehouse unparseable, so it arrived here as nothing and
    // the person got a 500 (the phase-2 audit found it). `fn::json_text` in
    // `schema/tenant.surql` is what a schema wraps such a value in, and
    // `docs/module-contract.md` says so where a module author reads it.
    let start = text.find(THROWN)? + THROWN.len();
    let mut parsed: AppError = serde_json::from_str(text[start..].trim()).ok()?;
    if parsed.code.is_empty() {
        return None;
    }
    // A write the connection itself refused (`db::Conn`) is the refusal
    // `Ctx::refuse_read_only` makes, and the wire carries no status.
    if parsed.is_read_only() {
        parsed.status = 403;
    }
    if parsed.code == "erasure.missing_table" {
        return Some(AppError::internal(parsed.code));
    }
    if parsed.status == 0 {
        parsed.status = 400;
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refusal names the box the person has to fix, or no box at all.
    ///
    /// Never a box chosen when the code was written. Every action hard-coded
    /// one field per parse step, so `products.create` answered *every* bad
    /// input with `field: "sku"` — a product sent with no unit was refused on
    /// its SKU, which was correct. The parse failure is caught here from a
    /// real serde error rather than a string somebody typed, because the
    /// wording of these messages is the whole mechanism.
    #[test]
    fn a_refusal_names_the_field_the_reader_named_and_no_other() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NewProduct {
            #[allow(dead_code)]
            sku: String,
            #[allow(dead_code)]
            name: String,
            #[allow(dead_code)]
            unit: String,
            #[allow(dead_code)]
            customs_code: Option<String>,
        }
        let refusal = |input: serde_json::Value| {
            let err = serde_json::from_value::<NewProduct>(input).expect_err("must be refused");
            AppError::bad_input(&err)
        };

        // The case that was reported on `sku` for a phase.
        let missing_unit = refusal(serde_json::json!({ "sku": "A-1", "name": "Acid" }));
        assert_eq!(missing_unit.code, "action.bad_input");
        assert_eq!(missing_unit.field.as_deref(), Some("unit"));

        // A field the reader does not know, named as the sender spelled it.
        let unknown = refusal(
            serde_json::json!({ "sku": "A-1", "name": "Acid", "unit": "kg", "colour": "red" }),
        );
        assert_eq!(unknown.field.as_deref(), Some("colour"));

        // A wrong type: serde does not say which field, so neither do we. No
        // field is a refusal shown against the form; a guessed field is a mark
        // on a box that is correct, which is what this replaced.
        let wrong_type = refusal(serde_json::json!({ "sku": 3, "name": "Acid", "unit": "kg" }));
        assert_eq!(wrong_type.code, "action.bad_input");
        assert_eq!(wrong_type.field, None);

        // And the fold to camel case still happens: a column is `customs_code`
        // and the box on the screen is `customsCode`.
        assert_eq!(
            AppError::new("action.bad_input")
                .on_field("customs_code")
                .field
                .as_deref(),
            Some("customsCode")
        );
    }

    #[test]
    fn a_refusal_names_the_field_the_way_the_wire_spells_it() {
        // A column is `customs_code`; the wire, and therefore every screen, is
        // `customsCode`. A refusal carrying the column's spelling marks nothing
        // and the person is shown a general error for a box they can see.
        assert_eq!(
            AppError::new("db.invalid_value")
                .on_field("customs_code")
                .field
                .as_deref(),
            Some("customsCode")
        );
        // One word is the same word, which is why this went unnoticed: every
        // field refused before today was one.
        assert_eq!(
            AppError::new("x").on_field("name").field.as_deref(),
            Some("name")
        );
        // And what the database itself names goes through the same door.
        let text = "Found NONE for field `customs_code`, with record `product:one`, \
                    but field must conform to: ASSERT";
        assert_eq!(
            from_database_text(text).field.as_deref(),
            Some("customsCode")
        );
    }

    #[test]
    fn a_thrown_object_becomes_the_contract() {
        let text = r#"An error occurred: {"code":"partner.code_taken","field":"code"}"#;
        let err = extract_thrown(text).expect("should parse");
        assert_eq!(err.code, "partner.code_taken");
        assert_eq!(err.field.as_deref(), Some("code"));
        assert_eq!(err.status, 400);
    }

    #[test]
    fn a_value_that_looks_like_a_refusal_does_not_become_one() {
        // A field rule quotes the value it refused. Somebody who types an object
        // into a field must not get to pick the code the API answers with.
        let text = r#"Found '{"code":"identity.no_session","field":"x"}' for field `email`, with record `partner:x`, but field must conform to: string::is_email($value)"#;
        assert!(extract_thrown(text).is_none());
        let mapped = super::extract_field_rule(text).expect("a field rule");
        assert_eq!(mapped.code, "db.invalid_value");
        assert_eq!(mapped.field.as_deref(), Some("email"));

        // Nor does an event's message with a value quoted before the marker.
        let text = r#"Error while processing event e: {"code":"x"} An error occurred: {"code":"tenant.illegal_transition","field":"state"}"#;
        assert_eq!(
            extract_thrown(text).expect("the thrown one").code,
            "tenant.illegal_transition"
        );
    }

    #[test]
    fn anything_else_is_not_a_contract_error() {
        assert!(extract_thrown("connection refused").is_none());
        assert!(extract_thrown("{}").is_none());
    }

    #[test]
    fn a_field_rule_names_the_field_it_refused() {
        let text = "Found '' for field `name`, with record `partner:x`, but field must conform to: string::len($value) > 0";
        let err = extract_field_rule(text).expect("should recognise a field rule");
        assert_eq!(err.code, "db.invalid_value");
        assert_eq!(err.field.as_deref(), Some("name"));
        assert_eq!(
            err.status, 400,
            "a caller's bad value is not a server failure"
        );
    }

    #[test]
    fn a_type_refusal_names_the_field_but_stays_ours() {
        let text = "Couldn't coerce value for field `requested_by` of \
                    `approval_request:x`: Expected `record<app_user>` but found `NONE`";
        let err = from_database_text(text);
        assert_eq!(err.code, "db.unexpected");
        assert_eq!(err.status, 500);
        assert_eq!(err.field.as_deref(), Some("requestedBy"));
    }

    #[test]
    fn a_readonly_field_names_the_field_it_refused() {
        let text = "Found changed value for field `title`, with record `document_revision:x`, \
                    but field is readonly";
        let err = extract_readonly(text).expect("should recognise a readonly field");
        assert_eq!(err.code, "db.readonly");
        assert_eq!(err.field.as_deref(), Some("title"));
        assert_eq!(err.status, 400);
    }

    #[test]
    fn a_duplicate_names_the_index_that_refused_it() {
        let text = "Database index `partner_code` already contains 'C-1', with record `partner:x`";
        let err = extract_duplicate(text).expect("should recognise a duplicate");
        assert_eq!(err.code, "db.duplicate");
        assert_eq!(
            err.params.get("index").map(String::as_str),
            Some("partner_code")
        );
        assert_eq!(err.status, 409);
    }

    /// A database sentence can quote what the statement touched. It belongs
    /// in neither the log nor the answer; the kind and code are what let an
    /// operator find the failure.
    #[test]
    fn a_database_message_stays_out_of_the_log_and_the_answer() {
        const MARKER: &str = "Ayse Yilmaz, 12 Cherry Lane";
        let unexpected =
            surrealdb::Error::internal(format!("the statement refused the value {MARKER}"));
        let refused =
            surrealdb::Error::internal(format!("Not enough permissions to read {MARKER}"));
        let mut answer = AppError::new("unused");
        let mut also = AppError::new("unused");
        let logged = logs_while(|| {
            answer = from_database_error(&unexpected);
            also = from_database_error_at(&refused, Some(3));
        });

        assert_eq!(answer.code, "db.unexpected");
        assert_eq!(also.code, "db.not_permitted");
        assert!(
            logged.contains("Internal") && logged.contains("db.unexpected"),
            "the log lost the kind or the code:\n{logged}"
        );
        assert!(
            logged.contains("db.not_permitted") && logged.contains("statement=Some(3)"),
            "the log lost the refusal's code or statement:\n{logged}"
        );
        for line in [&logged, &answer.to_string(), &also.to_string()] {
            assert!(
                !line.contains(MARKER),
                "the database's sentence reached a reader:\n{line}"
            );
        }
        for value in answer.params.values().chain(also.params.values()) {
            assert!(!value.contains(MARKER), "the answer carried the sentence");
        }
    }

    /// The other places that log a database failure map it without logging,
    /// then name the action. The fields they log are the same safe pair.
    #[test]
    fn a_mapped_database_error_keeps_the_message_out_of_the_fields() {
        const MARKER: &str = "a claim's proof, page 4";
        let err = surrealdb::Error::validation(format!("invalid value {MARKER}"), None);
        let mapped = map_database_error(&err);
        assert_eq!(err.kind_str(), "Validation");
        assert_eq!(mapped.code, "db.unexpected");
        assert!(!mapped.to_string().contains(MARKER));
    }

    /// SurrealDB 4.1.4's own words for a write it undid because an index was
    /// replaced, or its build started over or finished, under it
    /// (`kvs/index/admission.rs`). The same write is taken a moment later.
    #[test]
    fn a_write_undone_by_a_changing_index_is_a_collision() {
        for reason in [
            "Index by_n was replaced mid-transaction; queued mutations would be lost",
            "Index by_n became online mid-transaction; queued mutations would be lost",
            "Index by_n build generation changed mid-transaction",
            "Index by_n build generation changed",
        ] {
            let said = format!("Index building has been cancelled: {reason}");
            assert_eq!(from_database_text(&said).code, "db.conflict", "{said}");
        }
        // The build is gone and does not come back: trying again is no help.
        let lost = "Index building has been cancelled: Index by_n build state no longer exists";
        assert_eq!(from_database_text(lost).code, "db.unexpected");
    }

    /// Run `body` with a subscriber of its own and return what it wrote.
    fn logs_while(body: impl FnOnce()) -> String {
        let log = crate::test_support::log::read(tracing::Level::TRACE);
        body();
        log.text()
    }

    #[test]
    fn params_and_field_survive_serialisation() {
        let err = AppError::conflict("partners.stale")
            .with("state", "issued")
            .on_field("state");
        let json = serde_json::to_string(&err).unwrap();
        assert!(json.contains("partners.stale"));
        assert!(json.contains("issued"));
        assert!(!json.contains("status"));
    }
}
