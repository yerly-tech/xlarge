//! The ground every module stands on: tenancy, the database seam, the error
//! contract, module manifests and identifiers.
//!
//! This crate knows no module by name. A module depends on the platform; the
//! platform never depends on a module.

pub mod account_figures;
pub mod actions;
pub mod activities;
pub mod agents;
pub mod apikeys;
pub mod approval;
pub mod archive;
pub mod arrange;
pub mod audit;
pub mod automation;
pub mod books;
pub mod branding;
pub mod calendar;
pub mod calendar_sync;
pub mod cldr;
pub mod clock;
pub mod company;
pub mod company_partner;
pub mod compose;
pub mod connector;
pub mod context;
pub mod country;
pub mod dashboards;
pub mod db;
pub mod delegation;
pub mod devices;
pub mod digest;
pub mod dns_txt;
pub mod document_words;
pub mod door;
pub mod egress;
pub mod entitlement;
pub mod erasure;
pub mod error;
pub mod event;
pub mod extract;
pub mod fields;
pub mod files;
pub mod filters;
pub mod follow;
pub mod fonts;
pub mod formula;
pub mod gamification;
pub mod gate;
pub mod group;
pub mod help;
pub mod i18n;
pub mod identity;
pub mod import;
pub mod index_build;
pub mod iyzico;
pub mod ldap;
pub mod leads;
pub mod lending;
pub mod links;
pub mod lookup;
pub mod phone;
pub mod po;
pub mod pseudo;
pub mod rating;
pub mod transifex;
pub mod utm;
pub mod weblate;

pub mod certificate;
pub mod ids;
pub mod inbound;
pub mod incoming;
pub mod install;
pub mod jobs;
pub mod json_out;
pub mod language;
pub mod mail;
pub mod mail_group;
pub mod mail_server;
pub mod mail_templates;
pub mod manifest;
pub mod menu;
pub mod message;
pub mod module_rename;
pub mod money;
pub mod names;
pub mod notes;
pub mod notify;
pub mod once;
pub mod outgoing;
pub mod page;
pub mod passkey;
pub mod password;
pub mod pay;
pub mod permission;
pub mod person_account;
pub mod pictures;
pub mod plan;
pub mod presence;
pub mod prices;
pub mod proposal;
pub mod published;
pub mod quantity;
pub mod readings_sink;
pub mod recycle;
pub mod registry;
pub mod report;
pub mod report_provider;
pub mod report_requests;
pub mod report_run;
pub mod report_schedules;
pub mod reportable;
pub mod reset;
pub mod review;
pub mod routine;
mod rows_out;
pub mod rules;
/// Reading this repository's own source, for the checks that do it. Nothing
/// the product does at runtime calls any of it; it is here because tests in
/// different crates cannot share a helper any other way.
pub mod scan;
pub mod schema;
pub mod second_step;
pub mod seed;
pub mod series;
pub mod shared;
pub mod sign_up;
pub mod similar;
pub mod simple;
pub mod site_host;
pub mod sms;
pub mod special;
pub mod sso;
pub mod support;
pub mod surql;
pub mod takeout;
pub mod talk;
pub mod tenant;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod tiers;
pub mod web_push;
pub mod webhooks;
pub mod wire;

/// How to do things with what the platform itself offers (spec 036): signing
/// in, the people, the bell, approvals, the assistant and loading a
/// spreadsheet, one article per file and language, read by YerlyBot.
pub const HELP: [&str; 78] = [
    include_str!("../help/scripts.de.md"),
    include_str!("../help/scripts.en.md"),
    include_str!("../help/scripts.tr.md"),
    include_str!("../help/fields.de.md"),
    include_str!("../help/fields.en.md"),
    include_str!("../help/fields.tr.md"),
    include_str!("../help/rules.de.md"),
    include_str!("../help/rules.en.md"),
    include_str!("../help/rules.tr.md"),
    include_str!("../help/words.de.md"),
    include_str!("../help/words.en.md"),
    include_str!("../help/words.tr.md"),
    include_str!("../help/schedules.de.md"),
    include_str!("../help/schedules.en.md"),
    include_str!("../help/schedules.tr.md"),
    include_str!("../help/series.de.md"),
    include_str!("../help/series.en.md"),
    include_str!("../help/series.tr.md"),
    include_str!("../help/demo.de.md"),
    include_str!("../help/demo.en.md"),
    include_str!("../help/demo.tr.md"),
    include_str!("../help/camera.de.md"),
    include_str!("../help/camera.en.md"),
    include_str!("../help/camera.tr.md"),
    include_str!("../help/talk.de.md"),
    include_str!("../help/talk.en.md"),
    include_str!("../help/talk.tr.md"),
    include_str!("../help/mail.de.md"),
    include_str!("../help/mail.en.md"),
    include_str!("../help/mail.tr.md"),
    include_str!("../help/mail-server.de.md"),
    include_str!("../help/mail-server.en.md"),
    include_str!("../help/mail-server.tr.md"),
    include_str!("../help/report-requests.de.md"),
    include_str!("../help/report-requests.en.md"),
    include_str!("../help/report-requests.tr.md"),
    include_str!("../help/overview.de.md"),
    include_str!("../help/overview.en.md"),
    include_str!("../help/overview.tr.md"),
    include_str!("../help/account.de.md"),
    include_str!("../help/account.en.md"),
    include_str!("../help/account.tr.md"),
    include_str!("../help/assistant.de.md"),
    include_str!("../help/assistant.en.md"),
    include_str!("../help/assistant.tr.md"),
    include_str!("../help/calendar.de.md"),
    include_str!("../help/calendar.en.md"),
    include_str!("../help/calendar.tr.md"),
    include_str!("../help/memory.de.md"),
    include_str!("../help/memory.en.md"),
    include_str!("../help/memory.tr.md"),
    include_str!("../help/bell.de.md"),
    include_str!("../help/bell.en.md"),
    include_str!("../help/bell.tr.md"),
    include_str!("../help/decide.de.md"),
    include_str!("../help/decide.en.md"),
    include_str!("../help/decide.tr.md"),
    include_str!("../help/load.de.md"),
    include_str!("../help/load.en.md"),
    include_str!("../help/load.tr.md"),
    include_str!("../help/people.de.md"),
    include_str!("../help/people.en.md"),
    include_str!("../help/people.tr.md"),
    include_str!("../help/access.de.md"),
    include_str!("../help/access.en.md"),
    include_str!("../help/access.tr.md"),
    include_str!("../help/sso.de.md"),
    include_str!("../help/sso.en.md"),
    include_str!("../help/sso.tr.md"),
    include_str!("../help/ldap.de.md"),
    include_str!("../help/ldap.en.md"),
    include_str!("../help/ldap.tr.md"),
    include_str!("../help/start.de.md"),
    include_str!("../help/start.en.md"),
    include_str!("../help/start.tr.md"),
    include_str!("../help/agents.blind.de.md"),
    include_str!("../help/agents.blind.en.md"),
    include_str!("../help/agents.blind.tr.md"),
];

/// The screens the platform itself ships. Only one for now, and it is the one
/// screen that has to work before anybody is signed in.
pub const SURFACES: [(&str, &str); 82] = [
    (
        "shell.dashboard",
        include_str!("../surfaces/dashboard.toml"),
    ),
    // The management overview for a period (spec 038).
    ("shell.overview", include_str!("../surfaces/overview.toml")),
    // Dashboards a person builds from cards, and one of them (spec 178).
    ("shell.boards", include_str!("../surfaces/boards.toml")),
    ("shell.board", include_str!("../surfaces/board.toml")),
    // Reports somebody asked for, and how they were answered (spec 038).
    (
        "reports.mine",
        include_str!("../surfaces/report-requests-mine.toml"),
    ),
    (
        "reports.requests",
        include_str!("../surfaces/report-requests.toml"),
    ),
    // The mail the workspace sent, and one of them (spec 076).
    ("mail.list", include_str!("../surfaces/mail-list.toml")),
    ("mail.one", include_str!("../surfaces/mail-one.toml")),
    // The workspace's own mail server, on a server of one's own (spec 076).
    ("mail.server", include_str!("../surfaces/mail-server.toml")),
    (
        "reports.request",
        include_str!("../surfaces/report-request.toml"),
    ),
    (
        "approvals.request",
        include_str!("../surfaces/approvals-request.toml"),
    ),
    (
        "approvals.waiting",
        include_str!("../surfaces/approvals-waiting.toml"),
    ),
    (
        "approvals.decide_form",
        include_str!("../surfaces/approvals-decide.toml"),
    ),
    // The tiers the owner sets (spec 009).
    (
        "approvals.tiers",
        include_str!("../surfaces/approvals-tiers.toml"),
    ),
    (
        "approvals.tier",
        include_str!("../surfaces/approvals-tier.toml"),
    ),
    // Fields of the workspace's own, and the tables of rules (spec 134).
    ("fields.list", include_str!("../surfaces/fields-list.toml")),
    ("fields.one", include_str!("../surfaces/fields-one.toml")),
    ("rules.list", include_str!("../surfaces/rules-list.toml")),
    ("rules.one", include_str!("../surfaces/rules-one.toml")),
    (
        "scripts.list",
        include_str!("../surfaces/scripts-list.toml"),
    ),
    (
        "scripts.script",
        include_str!("../surfaces/scripts-script.toml"),
    ),
    ("auth.sign-in", include_str!("../surfaces/sign-in.toml")),
    (
        "auth.sign-in-with-code",
        include_str!("../surfaces/sign-in-with-code.toml"),
    ),
    ("auth.password", include_str!("../surfaces/password.toml")),
    // A forgotten password, from the mail (spec 178).
    (
        "auth.reset-password",
        include_str!("../surfaces/reset-password.toml"),
    ),
    // My account, where a person deletes theirs (spec 014).
    ("auth.account", include_str!("../surfaces/account.toml")),
    ("auth.passkeys", include_str!("../surfaces/passkeys.toml")),
    // A quote's and an invoice's own words, by language (spec 133).
    (
        "branding.words",
        include_str!("../surfaces/branding-words.toml"),
    ),
    (
        "branding.words_of",
        include_str!("../surfaces/branding-words-of.toml"),
    ),
    // The rows of a load that did not go in, as a file (spec 133).
    (
        "imports.rejected",
        include_str!("../surfaces/imports-rejected.toml"),
    ),
    // Reports sent on a schedule, with their data (spec 133).
    (
        "reports.schedules",
        include_str!("../surfaces/reports-schedules.toml"),
    ),
    (
        "reports.schedule",
        include_str!("../surfaces/reports-schedule.toml"),
    ),
    // The workspace's number series, the owner's (spec 133).
    ("series.list", include_str!("../surfaces/series-list.toml")),
    ("series.one", include_str!("../surfaces/series-one.toml")),
    // The owner's notes on the modules' screens (spec 131).
    (
        "module_notes.list",
        include_str!("../surfaces/notes-list.toml"),
    ),
    (
        "module_notes.note",
        include_str!("../surfaces/notes-note.toml"),
    ),
    // A short address and how often it was opened (spec 178).
    ("links.list", include_str!("../surfaces/links-list.toml")),
    // Scores given for a record, from a link in a mail (spec 178).
    (
        "rating.report",
        include_str!("../surfaces/rating-report.toml"),
    ),
    // What is due for the person asking, and one activity (spec 178).
    (
        "activities.mine",
        include_str!("../surfaces/activities-mine.toml"),
    ),
    (
        "activities.one",
        include_str!("../surfaces/activities-one.toml"),
    ),
    // A named list of steps, launched on a record in one action (spec 178).
    (
        "activities.plans",
        include_str!("../surfaces/activities-plans.toml"),
    ),
    (
        "activities.plan",
        include_str!("../surfaces/activities-plan.toml"),
    ),
    // A person's own second step, and the owner's (spec 035).
    (
        "auth.own-second-step",
        include_str!("../surfaces/own-second-step.toml"),
    ),
    (
        "auth.own-second-step-off",
        include_str!("../surfaces/own-second-step-off.toml"),
    ),
    ("identity.people", include_str!("../surfaces/people.toml")),
    ("identity.person", include_str!("../surfaces/person.toml")),
    (
        "identity.person-passkeys",
        include_str!("../surfaces/person-passkeys.toml"),
    ),
    ("auth.session", include_str!("../surfaces/session.toml")),
    (
        "notify.broadcast_form",
        include_str!("../surfaces/broadcast.toml"),
    ),
    (
        "identity.module_access",
        include_str!("../surfaces/module-access.toml"),
    ),
    (
        "identity.second-step",
        include_str!("../surfaces/second-step-requirement.toml"),
    ),
    // The workspace's single sign-on provider: the owner's (spec 074).
    (
        "identity.single-sign-on",
        include_str!("../surfaces/single-sign-on.toml"),
    ),
    // A directory people sign in with: the owner's (spec 178, B53).
    ("identity.ldap", include_str!("../surfaces/ldap.toml")),
    ("identity.invite", include_str!("../surfaces/invite.toml")),
    ("imports.new", include_str!("../surfaces/imports-new.toml")),
    // Rows pasted rather than a file chosen (spec 010).
    (
        "imports.paste",
        include_str!("../surfaces/imports-paste.toml"),
    ),
    (
        "imports.jobs",
        include_str!("../surfaces/imports-jobs.toml"),
    ),
    ("imports.job", include_str!("../surfaces/imports-job.toml")),
    (
        "platform.branding",
        include_str!("../surfaces/branding.toml"),
    ),
    // The chain read back (spec 008).
    ("audit.log", include_str!("../surfaces/audit-log.toml")),
    // Who is told what, at which address (spec 023).
    (
        "webhooks.endpoints",
        include_str!("../surfaces/webhooks.toml"),
    ),
    (
        "webhooks.endpoint",
        include_str!("../surfaces/webhook.toml"),
    ),
    (
        "webhooks.delivery",
        include_str!("../surfaces/webhook-delivery.toml"),
    ),
    ("apikeys.keys", include_str!("../surfaces/apikeys.toml")),
    // The assistant, what a person lent it, and the owner's model (spec 033).
    (
        "agents.assistant",
        include_str!("../surfaces/agents-assistant.toml"),
    ),
    (
        "agents.lendings",
        include_str!("../surfaces/agents-lendings.toml"),
    ),
    (
        "agents.model",
        include_str!("../surfaces/agents-model.toml"),
    ),
    // One month of every dated thing (spec 111).
    ("calendar.month", include_str!("../surfaces/calendar.toml")),
    // What the assistant keeps (spec 095): a person's conversations and what
    // it remembers of them, and the owner's instructions.
    (
        "agents.conversations",
        include_str!("../surfaces/agents-conversations.toml"),
    ),
    (
        "agents.conversation",
        include_str!("../surfaces/agents-conversation.toml"),
    ),
    (
        "agents.memory",
        include_str!("../surfaces/agents-memory.toml"),
    ),
    (
        "agents.instructions",
        include_str!("../surfaces/agents-instructions.toml"),
    ),
    // Agents outside (spec 036): a program asking a person's consent, the
    // owner's switch, and the programs a person let act for them.
    (
        "agents.connect",
        include_str!("../surfaces/agents-connect.toml"),
    ),
    (
        "agents.connector",
        include_str!("../surfaces/agents-connector.toml"),
    ),
    (
        "agents.connectors",
        include_str!("../surfaces/agents-connectors.toml"),
    ),
    (
        "agents.connected",
        include_str!("../surfaces/agents-connected.toml"),
    ),
    (
        "approvals.delegations",
        include_str!("../surfaces/approvals-delegations.toml"),
    ),
    // Everything this person has been told (spec 008).
    (
        "notify.page",
        include_str!("../surfaces/notifications.toml"),
    ),
    // Erasing a person's data: the requests, the log and the years (spec 030).
    ("erasure.page", include_str!("../surfaces/erasure.toml")),
    // A member asks a manager to turn a module on (spec 178).
    ("install.ask", include_str!("../surfaces/install-ask.toml")),
    (
        "install.open",
        include_str!("../surfaces/install-open.toml"),
    ),
    ("install.one", include_str!("../surfaces/install-one.toml")),
];

/// The second step's two screens (spec 031): served only by a product that
/// turns the second step on, and drawn by the door for a sign-in waiting for
/// its code, so they are not among `SURFACES`.
pub const SECOND_STEP_SURFACES: [(&str, &str); 2] = [
    (
        second_step::ENTER,
        include_str!("../surfaces/second-step.toml"),
    ),
    (
        second_step::SET_UP,
        include_str!("../surfaces/second-step-setup.toml"),
    ),
];

pub use clock::{Clock, LocalDay};
pub use db::{Db, Handle, TenantId};
pub use error::{AppError, Result};
pub use ids::new_id;
pub use manifest::ModuleManifest;
pub use money::{Currency, Money, Rounding};
pub use page::{Listing, Page};
pub use quantity::{Category, Quantity, Unit};
pub use registry::{ActionDef, ActionKind, Gate, Registry};
pub use tenant::{State, Tenant};

/// The platform's own declaration, parsed from the file beside it, as each
/// module's is: the tables it owns that rules name, and the people it holds
/// (spec 030).
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}
