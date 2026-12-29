//! The action registry: every verb in the product, declared once.
//!
//! A module writes an action once. From that one declaration come the HTTP
//! endpoint, its entry in the API document, the tool an agent may call, and the
//! button a screen puts on it. Nothing is written twice, so nothing can drift.
//!
//! The consequence that matters most is not the saved typing. It is that an
//! agent is exactly as powerful as the person it acts for: it calls the same
//! action, through the same permission check, into the same audit trail. There
//! is no second, wider door for a model to walk through.

use std::collections::{BTreeMap, BTreeSet};

use crate::context::Ctx;

tokio::task_local! {
    /// The permissions the registry running this call declares (spec 149).
    /// A handler is a plain function and cannot see the registry, and there
    /// is no catalog for the whole process: the server and the tests each
    /// build their own. Set for the handler only.
    static DECLARED: Vec<&'static str>;
    /// The registry running this call, so a read that reshapes another list
    /// (spec 178) can call that list through the same door. A handler is a
    /// plain function and cannot see the registry otherwise.
    static CALLING: Registry;
    /// What the call whose handler is running waits for. A call made from
    /// inside the handler adds what it asked for. Outside a handler, in a hook
    /// for one, it is nobody's.
    static ASKED: crate::context::Asked;
}

/// Say that the handler running now called something that asked for these.
fn the_handler_waits_for(requests: &str) {
    let _ = ASKED.try_with(|asked| asked.add(requests));
}

/// Whether the registry running this call declares `permission`.
///
/// `None` outside a call, so a handler asked directly falls back to the
/// platform's own actions. `Some(false)` is a string that registry does not
/// declare.
/// The registry running this call, when a handler is inside one.
pub fn calling() -> Option<Registry> {
    CALLING.try_with(Clone::clone).ok()
}

/// Permissions of this build, including ones declared outside an action.
pub(crate) fn declared_permissions() -> Vec<&'static str> {
    DECLARED.try_with(Clone::clone).unwrap_or_default()
}

pub fn permission_is_declared(permission: &str) -> Option<bool> {
    DECLARED
        .try_with(|declared| declared.contains(&permission))
        .ok()
}

/// A product's own gate over a set of mounted modules (spec 166): the door
/// answers with the permission that refused, or none. Asked after the normal
/// role check, never instead of it.
pub type ProductGate = fn(&Ctx, &str) -> Option<&'static str>;

static PRODUCT_GATE: std::sync::OnceLock<ProductGate> = std::sync::OnceLock::new();

/// Say how the product gates its mounted actions. Once per process, like
/// `install`.
pub fn ask_product_gate(gate: ProductGate) {
    let _ = PRODUCT_GATE.set(gate);
}

fn product_refusal(ctx: &Ctx, action: &str) -> Option<&'static str> {
    PRODUCT_GATE.get().and_then(|gate| gate(ctx, action))
}

mod answers;
mod audit;
mod authorize;
mod call;
mod declare;
mod write_company;
pub use write_company::{
    WriteCompanies, WriteCompany, WriteSource, record_company, tells_companies_apart,
};
mod defs;
mod document;
mod lending;
mod policies;
mod redact;
pub mod spoken;
mod unchanged;

pub use crate::gate::Gate;
pub use answers::Answers;
pub use defs::{
    ActionDef, ActionHandler, ActionKind, ActionResult, Became, ComponentFact, Dispatched,
    DraftField, Holds, HookDef, HookHandler, HookResult, PolicyGate, ReadPolicy, ReviewField,
    ScreenFact, SubjectDef, When,
};
pub use redact::{PERSONAL, PERSONAL_UNCHANGED, conceal, folded, redact};
pub use unchanged::{CHANGE_AGAIN, PREFERENCE, UNCHANGED, is_unnamed, preference, unchanged};

use audit::{record, record_a_read, the_guest_s_record};
use redact::mark;
use unchanged::{
    DECIDE, complain_if_it_remembered, said_it_changed_nothing, said_it_is_a_preference,
};

/// The field names whose values are secrets, wherever they appear. Matched by
/// name and at any depth, so a module that adds an action taking a `password`
/// is covered without having to remember that it should be.
const SECRETS: [&str; 34] = [
    "password",
    "newpassword",
    "new_password",
    "password_hash",
    "passhash",
    "token",
    "ticket",
    "secret",
    // A link that carries a secret in it, such as a customer's portal link.
    "secret_link",
    "apikey",
    // A code mailed to somebody for one decision (spec 018): spent once used,
    // and still nothing the chain needs to know.
    "onetimecode",
    // A code from a person's authenticator app (spec 035): good for half a
    // minute, and still nothing the chain needs to know.
    "appcode",
    // A single sign-on provider's client secret (spec 074).
    "clientsecret",
    // A Gmail or Outlook refresh token (spec 178, B45).
    "refreshtoken",
    // WhatsApp's access token, App Secret and webhook verify token (spec 175).
    "accesstoken",
    "appsecret",
    "verifytoken",
    // The salt PayTR signs with beside its key (spec 185).
    "merchantsalt",
    // A card number, its CVC, and the provider token that pays (spec 192).
    // `number` is not here: an invoice number is not a secret. The card
    // field on the wire is `cardNumber`.
    "cardnumber",
    "cvc",
    "cardtoken",
    // WebAuthn ceremony and credential material (spec 206). Internal passkey
    // and account ids remain visible; the authenticator's data never does.
    "ceremony",
    "response",
    "options",
    "challenge",
    "credential",
    "credential_id",
    "credential_key",
    "raw_id",
    "public_key",
    "user_handle",
    "attestation",
    "attestation_object",
    "user_agent",
];

/// Every action in this build, by name, and every hook that runs around one.
///
/// Cloned for every route of the server's router and for every request's
/// state, so a clone shares the tables rather than copying them: they are
/// written while the build is put together and only read after. A copy per
/// route held hundreds of copies of the build's strings in one server, about
/// a gigabyte for every test of the server crate (spec 209). A write to a
/// shared registry copies the tables first (`Arc::make_mut`), so no clone
/// ever sees another's change.
#[derive(Debug, Default, Clone)]
pub struct Registry {
    tables: std::sync::Arc<Tables>,
}

/// What a [`Registry`] holds.
#[derive(Debug, Default, Clone)]
struct Tables {
    actions: BTreeMap<&'static str, ActionDef>,
    /// Whose managers a gated write asks, where its module said.
    write_sources: BTreeMap<&'static str, WriteSource>,
    /// What each write is about, for the chain (spec 008).
    subjects: BTreeMap<&'static str, SubjectDef>,
    /// By the action they name, then in the order they were added, which is the
    /// order the modules are listed in `modules_in_this_build!`. Deterministic
    /// on purpose: two hooks on one action run the same way every time, so a
    /// refusal is reproducible.
    hooks: BTreeMap<&'static str, Vec<HookDef>>,
    /// How long a read action may run; `db::READ_DEADLINE` unless a test says
    /// otherwise.
    read_deadline: Option<std::time::Duration>,
    /// What some roles do not see of a read's answer (spec 023).
    policies: BTreeMap<String, Vec<ReadPolicy>>,
    /// The sets of rights a person may lend an agent, by name (spec 033).
    lendable: BTreeMap<String, crate::lending::Rights>,
    /// The writes that act on many records at once (spec 133): each one a
    /// module declared an approval's work for under `approval::BULK`.
    many: BTreeSet<&'static str>,
    /// Writes that tell a module what already happened outside, taken in while
    /// it is read-only (`hears_while_read_only`).
    heard: BTreeSet<&'static str>,
    /// The events this build raises. A script may subscribe only to one of
    /// these; a dotted name nobody raises is not an event.
    events: BTreeSet<&'static str>,
    /// Where an action's answer comes from, for the leak guard (spec 148,
    /// test 3). An action nobody declared is the workspace's.
    answers: BTreeMap<&'static str, Answers>,
    /// The build's own strings, as the manifests, screens, enum choices and
    /// dictionaries name them. A mixed answer's product key exempts one of
    /// these and records anything else as the workspace's.
    product_text: BTreeSet<String>,
    /// Actions a model is not offered (spec 148, test 3): navigation, catalogs
    /// and configuration, as the manifests declare them.
    not_tools: BTreeSet<String>,
    /// Fields of a special category of personal data (spec 211 §6), as the
    /// manifests' `[[personal]]` entries mark them: masked to an outside
    /// agent at every level while their category is closed.
    special: Vec<(String, crate::special::Special)>,
    /// Fields an outside agent is shown as a mark at the masked level, by
    /// action (spec 211 §6, Question 6): `payroll.run`'s salary amounts.
    masked_outside: BTreeMap<&'static str, Vec<String>>,
    /// Screens a turn may open (spec 150). Plain facts, so the platform can
    /// decide `may_use` without reading a surface file.
    screens: BTreeMap<String, ScreenFact>,
    /// Written guides a turn may start (spec 150, part D). Checked against
    /// the screens above, the way `declare_not_tools` checks action names.
    guides: BTreeMap<String, crate::agents::guide::Guide>,
    /// Permissions this build declares beyond its actions' own (spec 166): a
    /// product's gate over a mounted set, so `identity.give` may hand it to a
    /// Manager by that exact string (spec 149).
    declared: BTreeSet<&'static str>,
    /// The approval class of each gated write, as the manifests' `[gates]`
    /// say (spec 211 §3). An action not here is `Gate::None`.
    gates: BTreeMap<&'static str, Gate>,
    /// What the card of a prepared write shows beside its input, by write.
    approval_labels: BTreeMap<&'static str, crate::manifest::ApprovalLabel>,
    reviews: BTreeMap<&'static str, crate::manifest::ReviewDecl>,
    /// The fields a module says hold a record, by action and path.
    records: std::collections::BTreeSet<(&'static str, String)>,
    spoken: BTreeMap<&'static str, crate::manifest::SpokenDecl>,
    spoken_phrases: BTreeMap<&'static str, Vec<spoken::Phrase>>,
    inputs: BTreeMap<String, BTreeSet<String>>,
    lists: BTreeSet<String>,
    /// Lists that answer by a whole name, as `answers_by_name` says.
    by_name: BTreeSet<String>,
    /// The tables an automation rule may name (spec 178), as the manifests'
    /// `[[automation]]` entries say. One not here is closed to rules.
    rule_tables: BTreeMap<String, crate::automation::OpenTable>,
    /// Every module whose manifest names a stage, and the word it names. A
    /// module not here is stable; the API document says both.
    stages: BTreeMap<String, String>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The tables to write to, copied first when another clone shares them.
    fn tables_mut(&mut self) -> &mut Tables {
        std::sync::Arc::make_mut(&mut self.tables)
    }
}

#[cfg(test)]
mod tests;
