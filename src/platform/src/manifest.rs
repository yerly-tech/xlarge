//! What a module declares about itself.
//!
//! The catalog, the navigation, the permission list and the schema order are
//! all read from these, never from a list kept by hand somewhere else. The
//! previous system had three separate module vocabularies that disagreed with
//! each other; this is the answer to that.

use serde::Deserialize;

mod spoken;
pub use spoken::{SpokenDecl, SpokenField};

use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Community,
    Enterprise,
}

/// A module's stage on its way to being finished: `beta` today, and nothing
/// else. A finished module says nothing at all, which is what absent means.
///
/// The stage is not a setting per workspace: it is what the build says about
/// the module. The menu marks its name, its first screen says to check the
/// figures, and the API document and `docs/apps.md` say it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Beta,
}

impl Stage {
    /// The word a manifest writes, and the mark a client draws.
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Beta => "beta",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModuleManifest {
    pub key: String,
    pub name: String,
    pub group: String,
    pub edition: Edition,
    pub schema_version: u32,
    /// `stage = "beta"` while the module is still finding its figures.
    /// Absent means stable; a word this build does not know stops the boot.
    #[serde(default)]
    pub stage: Option<Stage>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Modules this one reaches only where the workspace has them (spec 081):
    /// a quote offers a test panel where the laboratory's methods are on, and
    /// a product and words everywhere. Derived like `depends_on`, and never
    /// granted with it, so another trade is not handed a laboratory's module;
    /// the module asks `Ctx::workspace_has` before it reaches one, and the door
    /// leaves off a form whose picker reads one the workspace does not have.
    #[serde(default)]
    pub uses: Vec<String>,
    /// The nine extension points. Every module declares all of them, even
    /// where empty, so that a reader never has to wonder whether a module
    /// touches something or simply forgot to say.
    #[serde(default)]
    pub extends: Extends,
    /// What other modules may read of this one's rows through a link
    /// (contract rule 10).
    #[serde(default)]
    pub publishes: Publishes,
    /// What this module does with the rules the previous system enforced on
    /// its tables. Optional only so that a module written before this block
    /// existed still parses; `just module check` refuses one without it.
    #[serde(default)]
    pub invariants: Invariants,
    /// Fields of this module's reads some roles do not see (spec 023).
    #[serde(default)]
    pub read_policies: Vec<ReadPolicyDecl>,
    /// The tables of this module that hold a person, and which of their
    /// fields are that person's (spec 030). What erasure clears, and all it
    /// clears.
    #[serde(default)]
    pub personal: Vec<PersonalDecl>,
    /// Rows of this module that keep another module's person for as long as
    /// they are kept themselves: an invoice keeps its customer (spec 030).
    #[serde(default)]
    pub keeps: Vec<KeepsDecl>,
    /// Records of this module somebody may follow as they change (spec 032).
    #[serde(default)]
    pub follows: Vec<FollowsDecl>,
    /// Sets of actions a person may lend an agent of their own rights (spec
    /// 033, ADR 0013).
    #[serde(default)]
    pub lends: Vec<LendsDecl>,
    /// What the card of a prepared write shows beside what was given
    /// (ADR 0033).
    #[serde(default)]
    pub reviews: Vec<ReviewDecl>,
    /// How to identify a pending write from a read made as the viewer.
    #[serde(default)]
    pub approval_labels: Vec<ApprovalLabel>,
    /// The records of this module that wait on an approval request and that
    /// whoever may change them may take back: the request ends with it.
    #[serde(default)]
    pub taken_back: Vec<TakenBackDecl>,
    /// The fields of a write that hold a record's id where no form says so
    /// (ADR 0033), by action: `"partners.merge" = ["id", "other"]`. A field of
    /// each row is `rows.field`.
    #[serde(default)]
    pub records: std::collections::BTreeMap<String, Vec<String>>,
    /// What this module puts on the month (spec 111): reads that answer its
    /// dated items for a range of days, each with the word for what they are.
    #[serde(default)]
    pub calendar: Vec<CalendarDecl>,
    /// The sources a report may read (spec 148, part D): the table, the fields
    /// and what a report may do with each. Nothing else is reachable through
    /// `report.run`; the table and every field are checked against the schema
    /// when the build is read.
    #[serde(default)]
    pub reportable: Vec<ReportableDecl>,
    /// The tables an automation rule may name (spec 178), and for each whose
    /// records are whose and which action owns a field. Nothing else is
    /// reachable by a rule.
    #[serde(default)]
    pub automation: Vec<AutomationDecl>,
    /// The records this module lets a person compare by meaning (spec 148,
    /// part E), declared beside `[[reportable]]`: one table, the field that
    /// names a record and the field that describes it. These two fields are
    /// the whole of what a vector is made from.
    #[serde(default)]
    pub similar: Vec<SimilarDecl>,
    /// What an agent's tool list leaves out (spec 148, test 3): navigation,
    /// catalogs and configuration, which answer a question about the product
    /// rather than a question about records. Everything else a person may
    /// call is offered, because it is what a question about records ends at.
    #[serde(default)]
    pub agent: AgentDecl,
    /// This module's writes that only a person may run, by class (spec 211
    /// §3). Declared here, beside the action list, rather than as a field on
    /// every `ActionDef`: the classes are a module's to say, and the boot test
    /// walks every registered action against them.
    #[serde(default)]
    pub gates: GatesDecl,
    /// This module's lists that take `named`, a whole name, and answer the
    /// rows that may have it from an index (`names::NAMED`), under the list's
    /// own rights. The door asks such a list for the record a sentence names
    /// instead of reading all its pages.
    #[serde(default)]
    pub answers_by_name: Vec<String>,
    /// Actions a person may ask for in words (ADR 0051).
    #[serde(default)]
    pub spoken: Vec<SpokenDecl>,
}

/// The approval classes of a module's writes (spec 211 §3): what moves
/// money, what binds in law, and what leaves the workspace. Each name must be
/// one of this module's registered writes; an unknown class or a typo stops
/// the boot, so a misspelling can never ungate anything.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatesDecl {
    #[serde(default)]
    pub money: Vec<String>,
    #[serde(default)]
    pub legal: Vec<String>,
    #[serde(default)]
    pub outgoing: Vec<String>,
}

/// What a module says about an agent's tool list (spec 148, test 3).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentDecl {
    /// Actions a model is not offered: they navigate, configure or count the
    /// product, and a person's question about their records does not end at
    /// one. Named here rather than in `turn.rs`, so a new module or a new
    /// action says what it is beside the action that is.
    #[serde(default)]
    pub not_a_tool: Vec<String>,
    /// Fields of an action's answer an outside agent (a connector) is shown
    /// as a mark at the owner's masked level, by action: `payroll.run`'s
    /// salary amounts (spec 211 §6, Question 6). The in-app assistant and a
    /// person's own session are not affected. Each action must be one of
    /// this module's; anything else stops the boot.
    #[serde(default)]
    pub masked_outside: std::collections::BTreeMap<String, Vec<String>>,
}

/// One table a rule may name (spec 178). It says how a record's company is
/// told, in exactly one of three ways, so a rule sees only the records of its
/// author's companies (spec 189).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationDecl {
    pub table: String,
    /// The field that holds the legal company, or the path to it through the
    /// record's parent: `company`, `company_ref`, `invoice.company`.
    #[serde(default)]
    pub company: Option<String>,
    /// Why every company sees every record: a partner is everybody's.
    #[serde(default)]
    pub shared: Option<String>,
    /// The record names another, in `record_table` and `record_id`, and is of
    /// that one's company: an activity.
    #[serde(default)]
    pub about: bool,
    /// The fields a rule may change, each with the action that owns it. The
    /// action is sent the record's id, its version and the field by name.
    #[serde(default)]
    pub writes: std::collections::BTreeMap<String, String>,
}

/// One module's similar source (spec 148, part E): the table and the two
/// fields a vector is made from.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimilarDecl {
    pub table: String,
    pub display: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// One source a report may read (spec 148): a table of this module, the fields
/// a report may name, and the field a period is applied to.
#[derive(Debug, Clone, Deserialize)]
pub struct ReportableDecl {
    /// The name a model gives in `report.run` (`partners`, `payments`).
    pub name: String,
    /// The table in this module's schema.
    pub table: String,
    /// The field a named period (`last_month`) or a from/to range is applied
    /// to. It must be one of the fields below and a date or an instant.
    #[serde(default)]
    pub date: Option<String>,
    pub fields: Vec<ReportFieldDecl>,
}

/// One field of a reportable source. Which of the six things a report may do
/// with it is declared here rather than guessed from its type: a text field a
/// report may filter is not necessarily one it may group or show.
#[derive(Debug, Clone, Deserialize)]
pub struct ReportFieldDecl {
    pub name: String,
    /// `text`, `number`, `money`, `date`, `datetime`, `bool`, `enum` or
    /// `ref:<table>`.
    pub kind: String,
    /// A field reached through a link (`invoice.partner`): the report reads
    /// the path, not a column of this table. Used when the question's word is
    /// the linked record, such as payments grouped by the customer who paid.
    /// One plain name is another column of this table: a payment's `amount`
    /// reads its `held`, what is left of it after its refunds.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub filter: bool,
    #[serde(default)]
    pub group: bool,
    #[serde(default)]
    pub sum: bool,
    #[serde(default)]
    pub count: bool,
    #[serde(default)]
    pub sort: bool,
    #[serde(default)]
    pub show: bool,
}

/// One entry of the month a module declares (spec 111): an action of this
/// module that answers `{from, to}` with its dated items, and the dictionary
/// code for what they are (`work_orders.calendar.due`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarDecl {
    pub action: String,
    pub label: String,
}

/// A set of actions a person may lend an agent, as a module writes it: its
/// name, `<module>.<word>`; one line saying what it is for; the actions, of
/// this module or of the modules it depends on; how many calls an hour, and
/// for how many days a lending of it holds.
#[derive(Debug, Clone, Deserialize)]
pub struct LendsDecl {
    pub name: String,
    pub summary: String,
    pub actions: Vec<String>,
    pub rate: u32,
    pub days: u32,
}

/// What a person reads on the card of a write an assistant prepared, when its
/// input alone does not say it: a quote's number where the input has an id,
/// the price a line will be written at. `reads` is a read of the same module,
/// given the write's own input and called as the person. The write's input is
/// not changed by it, and the model is not told its answer.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDecl {
    pub action: String,
    pub reads: String,
    pub fields: Vec<ReviewFieldDecl>,
}

/// One field of that card: the write's `field`, shown as the answer's `from`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFieldDecl {
    pub field: String,
    pub from: String,
    pub label: String,
    #[serde(default)]
    pub format: Option<String>,
    /// The answer's field that says which currency the value is in.
    #[serde(default)]
    pub currency: Option<String>,
}

/// A record somebody may follow (spec 032): a table session, followed by
/// everybody at the table, the waiter, the kitchen and the till. Followed
/// through one of `reads`, the actions that read one such record, so a
/// follower is checked with the module's own rule for reading it; changed by
/// its own row and by every row of `changed_by` that links to it.
#[derive(Debug, Clone, Deserialize)]
pub struct FollowsDecl {
    pub table: String,
    pub reads: Vec<String>,
    #[serde(default)]
    pub changed_by: Vec<ChangedByDecl>,
}

/// Rows that change a followed record: a table session's lines, by the field
/// that links each line to its session.
#[derive(Debug, Clone, Deserialize)]
pub struct ChangedByDecl {
    pub table: String,
    pub link: String,
}

/// One table that holds a person, as a module writes it (spec 030).
///
/// Erased, a field that must hold text becomes `Erased #n`, the number of the
/// erasure, and an optional one is emptied. A field not named is not touched.
#[derive(Debug, Clone, Deserialize)]
pub struct PersonalDecl {
    pub table: String,
    /// First module schema version defining this table. Defaults to the first.
    pub since_schema: Option<u32>,
    pub fields: Vec<String>,
    /// The field of this table that links it to another table's person, when
    /// these fields go with that person: a sample request's contact goes when
    /// its `partner` is erased.
    #[serde(default)]
    pub of: Option<String>,
    /// The day or instant a retention period counts from: an employee is kept
    /// so many years from `left_at`. Without it, a row is erased only when
    /// somebody asks.
    #[serde(default)]
    pub kept_from: Option<String>,
    /// The action that erases this table instead, for one with a way of its
    /// own: an account is deleted by its person (spec 014).
    #[serde(default)]
    pub erased_by: Option<String>,
    /// That the law keeps these rows this many years (decided
    /// 2026-10-14): a personal health file 15 years after
    /// its person left, a consent to commercial messages 3 years after it
    /// ended. Erasing their person leaves them as they are; a request naming
    /// one of them is refused until its years from `kept_from` have passed,
    /// and none at all where it has no `kept_from`; the monthly job asks for
    /// it once they have, counted at these years unless the workspace says.
    #[serde(default)]
    pub legal_years: Option<i64>,
    /// That these fields are a special category of personal data (spec 211
    /// §6, KVKK art. 6): `health`, `biometric` or `criminal`. Such a field
    /// is masked to an outside agent at every level the owner may choose. A
    /// value not in `special::Special` stops the boot.
    #[serde(default)]
    pub special: Option<String>,
}

impl PersonalDecl {
    /// The special category these fields are in, if any. A manifest naming
    /// an unknown one was refused when it was read.
    pub fn special(&self) -> Option<crate::special::Special> {
        self.special
            .as_deref()
            .and_then(crate::special::Special::parse)
    }
}

/// Rows of this module that keep another module's person (spec 030): the
/// monthly erasure job counts that person's years from the last of them.
#[derive(Debug, Clone, Deserialize)]
pub struct KeepsDecl {
    pub table: String,
    /// First module schema version defining this table. Defaults to the first.
    pub since_schema: Option<u32>,
    /// The field linking each row to the person it keeps: `partner`.
    pub link: String,
    /// The day the row counts from: `issued_on`.
    pub day: String,
}

/// One read policy as a module writes it: the reads it guards, the fields of
/// their answers, who does not see them, and the one read — a record's card
/// — whose showing them is put in the chain.
#[derive(Debug, Clone, Deserialize)]
pub struct ReadPolicyDecl {
    /// Its name in the chain: `partners.tax_number`.
    pub name: String,
    pub actions: Vec<String>,
    pub fields: Vec<String>,
    /// Roles, as they are written: `staff`.
    pub hidden_from: Vec<String>,
    /// The read whose showing them is recorded, the kind of its record and
    /// the field of its answer the id is in.
    #[serde(default)]
    pub recorded_on: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

/// What a module lets other modules see of its rows.
///
/// A module that holds a link to another module's row may read a field of it
/// only if the owner lists that field here, as `"<table>.<field>"`. The list is
/// the owner's promise: renaming or removing a field on it breaks the owner's
/// own build (the check refuses an entry naming a field the schema does not
/// define), rather than quietly switching off a rule in some other module that
/// read it. The previous system had no such list, and nobody could say who read
/// a table before changing it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Publishes {
    #[serde(default)]
    pub fields: Vec<String>,
}

/// A module's answer to `docs/invariants.md`.
///
/// The previous system's rules do not arrive with the tables. Somebody has to
/// say, per rule, whether this module keeps it, defers it, or refuses it — and
/// the phase-0 way of saying it was a person remembering. This block is that
/// answer written down, and `just module check` reads it against the list.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Invariants {
    /// The previous system's table names this module is the home of. The check
    /// works from these rather than from the rules a module chose to mention,
    /// so a rule cannot be lost by being left out of `held`.
    #[serde(default)]
    pub legacy_tables: Vec<String>,
    /// Rule numbers this module enforces today. Each one needs a test that
    /// tries to break it, marked `// invariant <n>`.
    #[serde(default)]
    pub held: Vec<u32>,
    /// Rule number to the phase that will hold it: `108 = "P4"`.
    #[serde(default)]
    pub later: std::collections::BTreeMap<String, String>,
    /// Rule number to why it does not apply. A reason, never a phase — a rule
    /// that is merely early belongs in `later`.
    #[serde(default)]
    pub refuted: std::collections::BTreeMap<String, String>,
    /// Every number this module stores. Nothing derivable is stored is the
    /// rule; this is it stated positively, so that a new numeric column fails
    /// the check until somebody has looked at it. A negative grep for `on_hand`
    /// would pass a column called `level`.
    #[serde(default)]
    pub quantities: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Extends {
    #[serde(default)]
    pub schema: Vec<String>,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub events: Vec<String>,
    /// The actions of this module that only happen once somebody else approves
    /// them. Each names an `EffectDef` the module declares, whose body runs
    /// inside the decision's own transaction.
    #[serde(default)]
    pub approvals: Vec<String>,
    #[serde(default)]
    pub surfaces: Vec<String>,
    /// The tenth point (ADR 0025): which of this module's `surfaces` are fills
    /// for another screen's slots. Each names `fills = "<screen>#<slot>"`.
    #[serde(default)]
    pub slots: Vec<String>,
    #[serde(default)]
    pub nav: Vec<NavEntry>,
    #[serde(default)]
    pub seeds: Vec<String>,
    #[serde(default)]
    pub i18n: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NavEntry {
    pub surface: String,
    pub label: String,
    pub group: String,
    #[serde(default)]
    pub order: i32,
    /// What the menu shows in front of the label: an icon from the catalog's
    /// list (`xlarge_catalog::icon::ALL`), which the client draws. Optional to
    /// the parser and required by the module tests, which say which entry is
    /// missing one.
    #[serde(default)]
    pub icon: Option<String>,
    /// One of the screens a workspace of this module's kind starts its day
    /// on (spec 153; spec 207 §4 (4)). The shell's short list is today and
    /// every home screen this person may open; a menu with none has no list,
    /// and its tour is the general one. The shell names no home screen itself.
    #[serde(default)]
    pub home: bool,
    /// The tour step this home screen stands for: a key with words in every
    /// language, shown pointing at this screen. Read only on a `home` entry.
    #[serde(default)]
    pub tour: Option<String>,
}

impl ModuleManifest {
    pub fn parse(toml_text: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(toml_text).map_err(|err| {
            tracing::error!(error = %err, "invalid module.toml");
            spoken::kind_error(toml_text)
                .unwrap_or_else(|| AppError::internal("module.manifest_invalid"))
        })?;
        manifest.key_is_usable()?;
        manifest.special_is_known()?;
        manifest.taken_back_is_plain()?;
        Ok(manifest)
    }

    /// The schema this module applies: its own file, then the platform's rule
    /// for every `[[taken_back]]`. A module's `migrate` applies this text.
    pub fn schema(&self, own: &str) -> String {
        let mut text = own.to_string();
        text.push_str(&self.taken_back_rules());
        text
    }

    /// Those rules alone. A start and a restore read them too, so that they know
    /// the definitions as this build's.
    pub fn taken_back_rules(&self) -> String {
        self.taken_back
            .iter()
            .map(crate::approval::taken_back_rule)
            .collect()
    }

    /// Every word of a `[[taken_back]]` goes into a definition as it is: letters,
    /// digits, `_` and the dot of an action's name, and nothing else.
    fn taken_back_is_plain(&self) -> Result<()> {
        let plain = |word: &String| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        };
        for record in &self.taken_back {
            let words = [
                &record.table,
                &record.waiting,
                &record.action,
                &record.permission,
            ];
            if record.to.is_empty() || !words.into_iter().chain(&record.to).all(plain) {
                tracing::error!(
                    module = %self.key,
                    table = %record.table,
                    "a [[taken_back]] in module.toml holds more than plain words"
                );
                return Err(AppError::internal("module.manifest_invalid"));
            }
        }
        Ok(())
    }

    /// Every `special` a `[[personal]]` entry names is one this build knows
    /// (spec 211 §6): a misspelt category would leave its fields unmarked
    /// and shown to an outside agent at "whole".
    fn special_is_known(&self) -> Result<()> {
        for personal in &self.personal {
            if let Some(given) = personal.special.as_deref()
                && crate::special::Special::parse(given).is_none()
            {
                let known: Vec<&str> = crate::special::Special::ALL
                    .iter()
                    .map(|special| special.as_str())
                    .collect();
                tracing::error!(
                    module = %self.key,
                    table = %personal.table,
                    given,
                    known = %known.join(", "),
                    "unknown special category in module.toml"
                );
                return Err(AppError::internal("module.special_unknown")
                    .with("module", &self.key)
                    .with("table", &personal.table)
                    .with("given", given)
                    .with("known", known.join(", ")));
            }
        }
        Ok(())
    }

    /// A key names a module, a database, a version row and an action prefix, so
    /// it has to be a plain word.
    ///
    /// The double underscore is the one that bites rather than merely being
    /// untidy: what a module adds to other modules' tables is recorded under
    /// `<key>__extends`, so a module whose key ended in `__extends` would
    /// address the same `_schema_version` row as another module's extension
    /// pass, and whichever ran first would silence the other — a field that is
    /// never applied, with a row saying it was.
    fn key_is_usable(&self) -> Result<()> {
        let bad = |why: &'static str| {
            Err(AppError::internal("module.key_not_usable")
                .with("key", &self.key)
                .with("why", why))
        };
        if self.key.is_empty() {
            return bad("a module key cannot be empty");
        }
        if !self
            .key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return bad("a module key is lowercase letters, digits and single underscores");
        }
        if self.key.contains("__") {
            return bad(
                "a module key cannot contain a double underscore: the extension pass records \
                 itself under `<key>__extends`, and a key with one in it collides with that",
            );
        }
        Ok(())
    }
}

/// The fields are wire names on the answer of a single-record read.
/// The amount is only displayed together with its currency.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalLabel {
    pub actions: Vec<String>,
    pub reads: String,
    pub fields: Vec<String>,
    pub money: Option<[String; 2]>,
}

/// A record that waits on an approval request. Whoever may change it may take it
/// back or cancel it, and its request ends in that very write.
///
/// The table keeps its wait in `state`, the request's id in `request` and its
/// company in `company`. The write that moves the record out of its wait sets
/// `taken_back = { request, by, how }`, `how` being `taken_back` or `cancelled`,
/// before `state` and `request`: an assignment after them reads them changed.
/// Once it is committed the action calls `approval::note_taken_back`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakenBackDecl {
    /// The module's own table.
    pub table: String,
    /// The state a record waits in.
    pub waiting: String,
    /// The states it moves to when it is taken back or cancelled.
    pub to: Vec<String>,
    /// The action its request carries (`EffectDef::action`).
    pub action: String,
    /// The permission that changes the record.
    pub permission: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a `[[taken_back]]` says goes into a definition, so anything but a
    /// plain word stops the manifest; a plain one gives the rule for its table.
    #[test]
    fn a_taken_back_record_is_declared_in_plain_words() {
        let manifest = |waiting: &str, to: &str| {
            ModuleManifest::parse(&format!(
                "key = \"things\"\nname = \"Things\"\ngroup = \"system\"\n\
                 edition = \"community\"\nschema_version = 1\n[[taken_back]]\n\
                 table = \"thing\"\nwaiting = \"{waiting}\"\nto = [{to}]\n\
                 action = \"things.approve\"\npermission = \"things.write\"\n"
            ))
        };
        let rules = manifest("waiting", "\"draft\"")
            .expect("plain words")
            .schema("-- the module's own\n");
        assert!(rules.starts_with("-- the module's own\n"), "{rules}");
        assert!(
            rules.contains("DEFINE EVENT OVERWRITE thing_ends_its_request"),
            "{rules}"
        );
        for (waiting, to) in [
            ("waiting' OR true OR '", "\"draft\""),
            ("waiting", "\"draft'] }; --\""),
            ("waiting", ""),
        ] {
            assert!(manifest(waiting, to).is_err(), "{waiting} {to}");
        }
    }

    /// A module key is a plain word, and a double underscore is refused by name.
    ///
    /// The key is not only a label: it is the database record id of the
    /// module's schema version, the prefix of every action it publishes, and —
    /// the one that bites — half of `<key>__extends`, where what a module adds
    /// to *other* modules' tables is recorded. A module keyed `stock__extends`
    /// would address the same version row as `stock`'s extension pass, and
    /// whichever ran first would silence the other: a field never applied, with
    /// a row saying it was.
    #[test]
    fn a_module_key_that_would_collide_with_the_extension_pass_is_refused() {
        let manifest = |key: &str| {
            format!(
                r#"
key = "{key}"
name = "A module"
group = "master_data"
edition = "community"
schema_version = 1
depends_on = []

[extends]
schema = []
actions = []
hooks = []
events = []
surfaces = []
seeds = []
i18n = []
permissions = []
"#
            )
        };
        for refused in [
            "stock__extends",
            "STOCK",
            "stock-keeping",
            "stock.keeping",
            "",
        ] {
            let err =
                ModuleManifest::parse(&manifest(refused)).expect_err("{refused} must be refused");
            assert_eq!(
                err.code, "module.key_not_usable",
                "{refused} was accepted, or refused for the wrong reason: {err:?}"
            );
        }
        for good in ["stock", "module_hello", "uom", "s2"] {
            ModuleManifest::parse(&manifest(good)).expect("a plain word is a key");
        }
    }

    #[test]
    fn a_manifest_declares_every_extension_point() {
        let manifest = ModuleManifest::parse(
            r#"
            key = "demo"
            name = "Demo"
            group = "master_data"
            edition = "community"
            schema_version = 1

            [extends]
            nav = [{ surface = "demo.list", label = "demo.nav", group = "master_data", order = 10 }]
            i18n = ["en", "tr"]
            "#,
        )
        .expect("valid manifest");
        assert_eq!(manifest.key, "demo");
        assert_eq!(manifest.edition, Edition::Community);
        assert_eq!(manifest.extends.nav.len(), 1);
        assert!(manifest.extends.actions.is_empty());
    }

    fn stage_manifest(stage: Option<&str>) -> String {
        let stage = stage
            .map(|word| format!("stage = \"{word}\"\n"))
            .unwrap_or_default();
        format!(
            r#"
key = "demo"
name = "Demo"
group = "master_data"
edition = "community"
schema_version = 1
{stage}
[extends]
i18n = ["en"]
"#
        )
    }

    /// Absent means stable, `beta` is the one word this build knows, and a
    /// word nobody wrote stops the boot rather than making a module look
    /// finished. The mark every surface draws reads this key.
    #[test]
    fn a_module_may_say_it_is_beta_and_nothing_else() {
        let stable = ModuleManifest::parse(&stage_manifest(None)).expect("no stage is stable");
        assert_eq!(stable.stage, None);

        let beta = ModuleManifest::parse(&stage_manifest(Some("beta"))).expect("beta is a stage");
        assert_eq!(beta.stage, Some(Stage::Beta));
        assert_eq!(beta.stage.map(Stage::as_str), Some("beta"));

        for refused in ["stable", "experimental", "Beta"] {
            let err = ModuleManifest::parse(&stage_manifest(Some(refused)))
                .expect_err("a word this build does not know is refused");
            assert_eq!(err.code, "module.manifest_invalid", "{refused}: {err:?}");
        }
    }
}
