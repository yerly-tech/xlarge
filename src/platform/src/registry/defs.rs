use std::future::Future;
use std::pin::Pin;

use serde::Serialize;

use crate::context::Ctx;
use crate::error::Result;

/// What an action returns: whatever the module chose, as data.
pub type ActionResult = Pin<Box<dyn Future<Output = Result<serde_json::Value>> + Send>>;

/// The work itself. A plain function pointer, so a registry entry is cheap and
/// a module cannot smuggle state into it. It receives a context rather than a
/// database handle: a handler that cannot be called without knowing who is
/// calling is a handler that cannot forget to ask.
pub type ActionHandler = fn(Ctx, serde_json::Value) -> ActionResult;

/// Whether an action reads or writes. A read never needs confirmation and can
/// be given to an agent freely; a write is audited and may need a second pair
/// of eyes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    Read,
    Write,
}

/// How a call that was not refused ended: its answer, and the approval request
/// it waits for, when it asked for one instead of writing or a call it made
/// did (`Registry::call`). Several are their ids with a space between them.
/// Only `approval::waiting_answer` leaves one. Nothing in `answer` says it.
#[derive(Debug, Clone, PartialEq)]
pub struct Dispatched {
    pub answer: serde_json::Value,
    pub approval: Option<String>,
    /// What became of it. An action's own answer can hold any field, so this
    /// is the one place that says it, and the door hands it on as it is.
    pub became: Became,
    /// Whether this call was sent again with the same key (`once`) and so ran
    /// nothing: `became` is then what became of the first one.
    pub repeat: bool,
}

/// What became of a call that was not refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Became {
    /// It was made, and asked nobody.
    Done,
    /// Its approval request is not decided, or not carried out yet.
    Waiting,
    /// Approved and written. The request is named still, and nothing waits.
    Approved,
    /// The approval was refused, or the write was when it ran.
    Refused,
    /// Approved, and nobody knows whether it was written.
    Unknown,
}

impl Became {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Waiting => "waiting",
            Self::Approved => "approved",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }
}

impl Dispatched {
    /// A call that did what it was asked.
    pub(crate) fn done(answer: serde_json::Value) -> Self {
        Self::first(answer, None)
    }

    /// A call that ran, and the requests it waits for when it asked for any.
    pub(crate) fn first(answer: serde_json::Value, approval: Option<String>) -> Self {
        Self {
            answer,
            became: match approval {
                Some(_) => Became::Waiting,
                None => Became::Done,
            },
            approval,
            repeat: false,
        }
    }

    /// The answer for a handler that made this call: the handler's own call
    /// waits for what this one asked for. `ctx` is the context it was made
    /// with, which reaches the handler's call from a task of its own too.
    pub(crate) fn handed_on(self, ctx: &Ctx) -> serde_json::Value {
        if let Some(requests) = self
            .approval
            .as_deref()
            .filter(|_| self.became != Became::Approved)
        {
            ctx.waits_for(requests);
            super::the_handler_waits_for(requests);
        }
        self.answer
    }
}

#[derive(Clone)]
pub struct ActionDef {
    /// `module.verb`, the name a screen, an agent and a URL all use.
    pub name: &'static str,
    /// The permission a caller must hold. Checked in one place, never per
    /// handler: the previous system asserted roles at 635 call sites and missed
    /// 305 of them.
    pub permission: &'static str,
    pub kind: ActionKind,
    /// A person must confirm before this runs. Agents must surface it too.
    pub confirm: bool,
    /// Whether a script may be granted this action. The grant and the call
    /// both read this mark. It is opt-in: a new action leaves it false, and
    /// nothing about the name turns it on. Only a plain record read or write
    /// of a daily-work module is marked, and never money, anything sent out
    /// of the workspace, a signature, consent, policy, a role, a personal
    /// mark on a field, or the workspace itself.
    pub script_safe: bool,
    /// One line, in English, for the API document and the agent's tool list.
    pub summary: &'static str,
    /// Fields that are somebody's personal data, by name, at any depth of what
    /// this action is given and answers.
    ///
    /// The audit chain records that such a field was set, cleared, changed or
    /// left alone, and never its value; a hook of another module is never
    /// handed it either. Declared per action rather than on a list for the
    /// whole build, because `phone` is personal on an employee's card and a
    /// company's switchboard on a partner's, and one list cannot say both.
    pub personal: &'static [&'static str],
    pub handler: ActionHandler,
}

impl std::fmt::Debug for ActionDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionDef")
            .field("name", &self.name)
            .field("permission", &self.permission)
            .field("kind", &self.kind)
            .finish()
    }
}
/// What a hook returns. Nothing: a hook is there to refuse or to react, never
/// to change what the caller is answered with. A hook that could rewrite the
/// answer would make an action's contract depend on which modules happen to be
/// in the build.
pub type HookResult = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// A hook receives the context, the input the action was given, and — after the
/// action — what it answered.
pub type HookHandler = fn(Ctx, serde_json::Value, Option<serde_json::Value>) -> HookResult;

/// When a hook runs relative to the action it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Before,
    After,
    /// Before the handler, like `Before`, and whatever this workspace is
    /// granted now (the phase-3 audit, spec 010): a module that keeps rows
    /// another module's write would break refuses that write while the rows
    /// exist. Taking the module away does not take its rows away, and a guard
    /// that stopped with the grant let a sample with approved results be
    /// rejected the day the results module was switched off. A guard reads
    /// and refuses; it writes nothing, because it may speak for a module this
    /// workspace no longer has.
    Guard,
}

/// One module running around another module's action.
///
/// This is the only way a module reaches into another's work, and it is
/// deliberately narrow: a hook may refuse, and it may do something of its own,
/// and it may not change the answer.
#[derive(Clone)]
pub struct HookDef {
    /// `module.what_it_does`, unique across the build, so a refusal and a log
    /// line can name which module stopped something.
    pub name: &'static str,
    /// The action it runs around. A name no action in the build has stops the
    /// boot: a hook on a typo is a hook that never runs and never says so.
    pub action: &'static str,
    pub when: When,
    /// One line, in English, for whoever is reading why their write was refused.
    pub summary: &'static str,
    pub handler: HookHandler,
}

impl std::fmt::Debug for HookDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookDef")
            .field("name", &self.name)
            .field("action", &self.action)
            .field("when", &self.when)
            .finish()
    }
}

/// What a write is about, for the chain (spec 008): the kind of record it acts
/// on, and the field that record's id is in — looked for in what the action
/// answered, then in the before-image it remembered, then in what it was given.
///
/// Declared by a module beside its actions (`actions::SUBJECTS`) rather than on
/// each action, because the chain wants it and the action does not: a write
/// with no subject is still recorded, only not findable from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubjectDef {
    /// The write this describes.
    pub action: &'static str,
    /// The kind of record: the table it lives in, `sample`.
    pub kind: &'static str,
    /// The field its id is in: `id` when the action answers with the record
    /// itself, `sample` when it answers with a test booked on the sample.
    pub id: &'static str,
}

/// Fields of a read's answer that some roles do not see (spec 023). The
/// platform masks them wherever the read is asked from — a screen, the API,
/// an agent, an export — and a read that showed them to somebody allowed is
/// put in the chain when it is one person looking at one record, or a file
/// taken away; a list is not, or the chain would be a copy of every screen
/// anybody opened.
#[derive(Debug, Clone)]
pub struct ReadPolicy {
    /// Its name in the chain: `partners.tax_number`.
    pub name: String,
    /// The answer's keys, at any depth: `taxNumber`.
    pub fields: Vec<String>,
    /// Who does not see them.
    pub hidden_from: Vec<crate::identity::Role>,
    /// Whether a read that showed them is put in the chain, and about which
    /// record: the kind, and the field of the answer its id is in. `None` for
    /// a list.
    pub recorded: Option<(String, String)>,
    /// When this is empty the policy always applies. When it is not, the
    /// fields are hidden only while some gate says so (spec 099). A gate is
    /// this policy's alone: one that is off does not uncover a policy that
    /// has none.
    pub gates: Vec<PolicyGate>,
}

/// Whether one policy is in force for this call. A function pointer, so a
/// registry stays free of a module's state. Several on one policy: any one
/// true is enough.
pub type PolicyGate = for<'a> fn(&'a Ctx) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
/// One field of a dialog form a draft may fill (spec 150, B). `field` is the
/// id the form submits, not the component id. `form` is that dialog, and
/// `submit` is the action its button calls. A form that is not a dialog has
/// no draft fields: the laboratory's enter form is one of those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftField {
    pub field: String,
    pub input: String,
    pub form: String,
    pub submit: String,
}

/// One component on a screen, as a guide's highlight needs it (spec 150).
/// `submit` is set when the component is a form. `dialog` is that form's
/// dialog flag.
#[derive(Debug, Clone)]
pub struct ComponentFact {
    pub id: String,
    pub kind: String,
    pub parent: Option<String>,
    pub submit: Option<String>,
    pub dialog: bool,
}

/// A confirmation field. A lookup reads a name by the code the write accepts.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewField {
    pub label: String,
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup: Option<String>,
    /// Whether a record goes in by something other than its id (`value` of its
    /// picker).
    #[serde(skip)]
    pub coded: bool,
}

impl ReviewField {
    /// Whether the field holds a record: a picker of one or of several, or a
    /// column whose name is read by the code the write accepts.
    pub fn is_record(&self) -> bool {
        self.lookup.is_some() || matches!(self.format.as_str(), "record" | "records")
    }
}

/// What the build says a field of a write holds (`Registry::field_holds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holds {
    /// A record by its id, shown to a person by its name.
    Record,
    /// A record by a code of its own, a currency's or an article's: the code
    /// is what the write takes, and is shown as it is.
    Coded,
    /// Words, shown as they are stored. So is a field two forms describe
    /// differently.
    Words,
    /// No form and no manifest of the build says.
    Unsaid,
}

impl Holds {
    /// Whether it is a record, whatever it goes in by.
    pub fn is_a_record(self) -> bool {
        matches!(self, Self::Record | Self::Coded)
    }
}

/// One screen, as `screen.open` needs it (spec 150). The permission is the
/// query action's, when the screen reads rows. `open_fields` are the filters
/// an open may set; the menu sets none of them. `draft_fields` are the fields
/// of its dialog forms, the only ones a draft may name. `components` are the
/// ids a guide may highlight.
#[derive(Debug, Clone)]
pub struct ScreenFact {
    pub id: String,
    pub title: String,
    pub module: String,
    pub permission: Option<String>,
    pub has_query: bool,
    /// The read behind a screen about one record, and the field of its input
    /// the record's id goes in. A person's card names a record through it.
    pub record: Option<(String, String)>,
    pub reads: bool,
    pub only_writes: bool,
    pub submits: Vec<String>,
    pub needs_record: bool,
    pub open_fields: Vec<String>,
    pub draft_fields: Vec<DraftField>,
    /// (submit action, wire field) to its label and display format. Unlike
    /// a draft, a review can also describe a full-page form.
    pub review_fields: std::collections::BTreeMap<(String, String), ReviewField>,
    pub components: Vec<ComponentFact>,
}
