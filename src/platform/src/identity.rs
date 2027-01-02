//! Who is asking: people, their sessions, and the codes that let them in.
//!
//! People live inside the tenant database, next to the work they do. The same
//! person working for two tenants has two accounts, and that is the price of
//! an isolation nobody has to remember: there is no user table shared between
//! tenants to filter, so there is no filter to forget.
//!
//! Many ways in, one way out. A password (argon2id), a six-digit code sent by
//! e-mail or a user-verified passkey ends in a session token, and everything
//! after that knows only about sessions. The previous system had 635 role checks
//! written out at call sites, and 305 protected endpoints with none.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::IntoFuture;
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::page::{Listing, Page};

/// The platform's own tables inside a tenant database.
pub const SCHEMA: &str = include_str!("../schema/tenant.surql");

/// Which version of them this build carries.
///
/// Named rather than written into `migrate`, because tests that need "the
/// version after this one" were hardcoding the number and broke every time it
/// moved — which is a test measuring the constant rather than the behaviour.
/// 83 keeps a workspace signing certificate: the subject, the issuer and the
/// two dates on the row a person can read, and the private key sealed apart
/// from it. PKCS#12 is not read. A to-do is due thirty days before the
/// certificate expires (spec 178).
/// 82 keeps one Google or Microsoft grant per person, sealed apart from the
/// account row, beside the workspace grant. It is that person's calendar.
/// Closing or deleting the account takes it (spec 178). A mailbox may say
/// `xoauth2` and then sign in with the workspace grant.
/// 81 keeps a request to turn a module on: who asked, whether it is still
/// open, and who answered. Granting turns the module on; refusing leaves it
/// off. The asker is told either way (spec 178).
/// 80 keeps a one-time token for a forgotten password. It is stored only as a
/// hash, lasts thirty minutes, works once, and asking again cancels every
/// older token for that person (spec 178).
/// 74 keeps an automation rule: when a record is created, a field changes
/// to a value, a date is reached or a schedule is due, and a filter matches,
/// the actions run once, as the rule's owner, and a rule's own writes do not
/// trigger it again. A webhook secret is sealed apart from the rule (spec 178).
/// 73 keeps Web Push: the signing public key, a browser's subscription, and
/// the sealed signing key and auth secret apart from those (spec 178, B47).
/// WebRTC is not this schema.
/// 72 keeps a directory people sign in with: where it is, which group maps
/// to which role, and the person's distinguished name. The service password
/// is sealed apart from that (spec 178, B53).
/// 71 keeps a calendar shared with Google Calendar or Microsoft Graph: the
/// event, the remote event it is, and the cursor the next read continues
/// from (spec 178, B44). The grant is the mail server's.
/// 70 keeps a Gmail or Outlook grant for the workspace's mail, sealed apart
/// from the server row (spec 178, B45).
/// 69 keeps the dashboards a person builds from cards (spec 178, B51).
/// 68 keeps how often a person wants the figures mail, and the day it last
/// went (spec 178). Off until they turn it on, on their own account.
/// 67 keeps a group channel, its members and its messages (spec 178, B41).
/// Messages have no end until a workspace admin sets a retention; the night's
/// sweep then deletes those older than it. An older binary must not put this
/// schema back.
/// 66 keeps a workspace password policy: how long a password is, which checks
/// it must pass, when a quiet session locks, an invitation to two-step
/// sign-in, and a mail when a new device signs in (spec 178).
/// 65 keeps the country package a workspace chose (spec 186), on
/// `workspace_country`. No row means the country was never chosen, and the
/// old seeds still run. [`COUNTRY_VERSION`] stays 65 when this number moves.
/// 64 keeps the words of a spreadsheet or a word document on the file; a PDF,
/// an ODT and an ODS keep theirs too since spec 178 B49, read with lopdf and
/// quick-xml and bounded by the limits in `extract.rs`.
/// 62 keeps an activity on a record, and the types a workspace starts with:
/// a call, a meeting, an e-mail, a to-do and an upload. A to-do can name no
/// record. The day it is due is a date; planned, today and overdue are read
/// from that day, not stored (spec 178).
/// 61 keeps a rating of a record: a link in a mail, one score from 1 to 5,
/// and a report of the scores. The link's secret is a digest. Who gave the
/// score is not stored (spec 178).
/// 60 keeps where a lead, a quote or an order came from: source, medium and
/// campaign (spec 178). A short link can carry the same three and adds them
/// when it is opened.
/// 59 adds a short link: a code, the page it opens, and how many times it was
/// opened. The opener is not stored (spec 178).
/// 79 keeps a rule that archives or deletes rows older than a number of
/// days. A dry run reads the same rows and writes nothing (spec 178).
/// 78 keeps a mailing list and the addresses that each receive every post
/// (spec 178).
/// 77 keeps one emoji per person on a channel message (spec 178).
/// 76 keeps a workspace mailbox read over IMAP: where it is, the sealed
/// password, an alias a message is filed by, and which message already
/// landed (spec 178).
/// 75 keeps a goal, a challenge, a score and a badge on `goal_badge` (spec 178).
/// `badge` belongs to trainings. A score is a whole number. Nothing measured
/// yet is zero. A badge is given once. Nothing is scored outside the period.
/// 58 puts one permissions clause on every table, so an older binary cannot
/// put back a schema that leaves one unclassified (spec 177).
/// 84 keeps moderation on a mailing list. A moderated list holds every post
/// for a named moderator, who approves or rejects it and the sender is told.
/// A non-member's post waits whenever the list accepts one. A banned address
/// is refused (spec 178).
/// 85 lets an automation rule write its mail from a ready text, its subject
/// and body filled from the record (spec 178).
/// 86 keeps the workbook sheet an import read, so a later step reads the
/// same sheet (spec 178).
/// 87 keeps when a session last proved it is still the person; a sensitive
/// act more than ten minutes later asks again (spec 178).
/// 88 applies 85 to a database that had already reached 87 when the two
/// were joined (2026-11-14).
/// 89 keeps the companies of a workspace (spec 189): a company record with
/// its name, tax number, tax office and address; a person's membership in one
/// or several of them; and the company a session is working in. Every
/// workspace gets one company, `company:the`, when this is applied, and a
/// person with no membership row belongs to it while it is the only one, so a
/// one-company workspace is unchanged.
/// 90 keeps the record a person's company session signs in as (spec 189).
/// `company_actor` holds that person's companies, which `$auth.companies`
/// reads. The access method is defined here in Rust, not in the file a
/// takeout carries.
/// 91 keeps who wrote an alert rule (spec 189). None is a workspace rule.
/// A person is named, and the alert reader carries only that person's
/// companies. A rule written before this has no author and stays a
/// workspace rule: the field is optional, and the row is not rewritten.
/// 92 keeps the partner that is a company (spec 189). None until the books
/// are brought up to date, which writes one. A company written before this
/// has no partner, and the row is not rewritten here.
/// 93 keeps one emoji per person per emoji on a channel message and on a
/// record's message, an inbound-mail rate count, a fetched mail whose target
/// is a reply, and an automation action that sends an SMS (spec 195). The
/// same emoji again clears that one. A second emoji stays. A row written
/// when one person held one emoji still fits: the unique key is wider, and
/// the row is not rewritten. The rate count's key is an HMAC, so an older
/// database simply has none of those rows. An action written before this is
/// one of the four kinds it already was.
/// 94 keeps an automation run that has been claimed and not finished
/// (`started`), and a write whose chain hit the depth cap (`automation_wait`)
/// so a later pass can run it. A run written before this is `done` or
/// `refused`, and both still fit: the allowed values grew, and no old row is
/// rewritten. A database from before this has no waiting row.
/// 95 adds the directory's StartTLS choice. An old row has no such choice and
/// is read as false, so a cleartext address left from an older version fails
/// closed until the owner reconnects it with LDAPS or StartTLS.
/// 96 keeps passkey public credentials and their short-lived registration
/// ceremonies. An account has one stable user handle for its passkeys;
/// erasure removes that handle, every credential and every ceremony (spec 206).
/// 97 adds passkey authentication ceremonies and ties a session to the passkey
/// that opened it, so revoking one key ends only that key's sessions.
/// 98 gives an attachment its company and puts the table behind the company
/// wall. The upgrade gives each existing file the company of its tagged
/// record, or its uploader's only company, or company:the
/// ([`ATTACHMENT_COMPANY_VERSION`]).
/// 99 keeps the scopes a connector's request asked for and every lending a
/// connector holds (spec 211). Both are option: a request or a connector from
/// before reads as reading alone, and no old row is rewritten.
/// 100 keeps the language a person chose (`app_user.language`) and the one
/// their workspace chose (`workspace_setting:the`), both registry tags and
/// both option (spec 210, Design 3): no old row is rewritten, and a person
/// or a workspace from before has none and reads as before, by the device.
/// 101 keeps an agent's proposal of a gated action (spec 211 §3): the action,
/// its input and the agent's reason, waiting seven days for a person with the
/// action's permission, decided once and kept. A database from before has
/// none.
/// 102 gives an approval request its company (specs 189, 199). The upgrade
/// gives each one still waiting the company of the record it is about
/// ([`APPROVAL_COMPANY_VERSION`]).
/// 103 keeps on a stream's ticket what asked for it (`session.opened_by`), so
/// the stream ends with that session or key. Option: a
/// ticket from before has none and lives a minute.
/// 104 lets an incoming letter wait until its work is written
/// (`mail_fetched.done`, `record`, `claim`, `claimed_at`).
/// A row from before is done.
/// 105 holds a letter a crash left unlanded before 104 for the owner
/// (`mail_fetched.review`): nothing says whether its record was written, so
/// no read lands it until the owner says to (`mail.decide_waiting`). A
/// waiting letter whose address moved or went away waits for the owner too,
/// and a letter remembers the channel or opening its address named
/// (`alias_record`).
/// 106 fills the nanosecond timestamp on channel messages written without it.
/// 107 remembers the last claimed mail route separately from the target
/// of a record already written (`mail_fetched.alias_target`).
/// 108 serialises starts of the same import file through `import_claim`.
/// 109 keeps on an import job the companies its start loads into
/// (`import_job.companies`). Option: a job from before is read by its claim,
/// and no old row is rewritten. Import tables are private to the editor.
/// 110 holds a refused letter for the owner and remembers why.
/// 111 defines `fn::name_key`, what a module's index on whole names holds.
/// 112 defines `fn::named`, who a row names when that is no account.
/// 113 keeps the company on a waiting assistant step, the approval request
/// on a retry key, and on an approval request the record id of the approved
/// write and what the card its asker pressed had shown. All are optional.
/// 114 keeps on an API key who else may hold it (`api_key.given`), and on a rule
/// when it was made. Both are optional.
/// 115 keeps an approver's answer on the retry key and identifies matching
/// agent calls while their proposal waits.
/// 116 keeps one row that every owner who stops being one writes
/// (`owner_leaving`), so two at the same moment cannot both leave, and on lent
/// approval authority who else could have lent it (`approval_delegation.given`).
/// That is optional: a row from before has none and counts as its lender's own.
/// 117 keeps the same from the moment a leave is asked for
/// (`delegation_asked`). A leave that was waiting has no such row, and its
/// approval lends nothing.
/// 118 keeps on a notice the company it is about. It is optional: one from
/// before has none and is read by everybody in its role, as it was.
/// 119 keeps who asked for the write an approval request, a proposal, an
/// import or a waiting rule came out of (`asked_before`, `asked_by`), and names
/// them on the chain's entry. All are optional and no old row is rewritten.
/// 120 carries account ids through events, rule and script setup and
/// manual job requests. Waiting work can also recover older parent links.
/// 121 distinguishes the execution principal of a queue pass from
/// the accounts that asked for a subsequent approval or import.
/// 122 checks indirect requesters and distinguishes missing setup history.
/// 123 records the initiator separately from the people involved.
/// 124 reserves distinct signatures for the remaining approval steps.
/// 125 checks approval authority within the account’s apps.
/// 126 counts only active, unlocked approval accounts.
/// 127 carries earlier requesters and signers separately from setup authors.
/// 128 separates refusal from reserving future approvals.
/// 129 keeps approval participants through proposals and imports.
/// 130 applies the platform app list to approvals.
/// 131 reads approval authority once per page.
/// 132 lets participants stop an open request after signing or losing app access.
/// 133 requires a second participant for a continuing approval.
/// 134 keeps decision reasons and notifies participants when a request stops.
/// 135 keeps the import rows' index as it was: the recovery of older links
/// reads rows by their own key, and an upgrade rebuilds no index for it.
/// 136 ends a waiting request with the record it is about, when somebody who may
/// change the record takes it back.
/// 138 makes the fiscal calendar available to documents and approvals.
/// 139 clears a departing member's company lists by notification ID.
pub const SCHEMA_VERSION: u32 = 139;

/// The identity schema that first stores an approval request's company.
pub const APPROVAL_COMPANY_VERSION: u32 = 102;

/// The identity schema that first stores an attachment's company. A database
/// that comes from before it has its files given one on the upgrade.
pub const ATTACHMENT_COMPANY_VERSION: u32 = 98;

/// The identity schema that first keeps `workspace_country` (spec 186).
/// It stays 65 when [`SCHEMA_VERSION`] moves, so a later schema still knows
/// whether this database can be asked which country it chose.
pub const COUNTRY_VERSION: u32 = 65;

/// How long a session lives. Absolute, set at sign-in, with no refresh: at the
/// end of it a person signs in again. Carried over from the previous system,
/// which got this one right. A product may say another length by role
/// (`sessions_last`, spec 035); this is what a product that says nothing gets.
pub const SESSION_DAYS: i64 = 30;

static SESSION_LENGTH: std::sync::OnceLock<fn(Role) -> Duration> = std::sync::OnceLock::new();

/// Say how long a person's session lasts here, by their role, once at boot:
/// the door does, from the product it serves (spec 035). A second call is
/// ignored, so every test fixture may say it.
pub fn sessions_last(length: fn(Role) -> Duration) {
    let _ = SESSION_LENGTH.set(length);
}

/// How long a session opened now for somebody of this role lasts.
pub fn session_length(role: Role) -> Duration {
    SESSION_LENGTH
        .get()
        .map_or_else(|| Duration::days(SESSION_DAYS), |length| length(role))
}
/// How long an e-mail code lives.
pub const CODE_MINUTES: i64 = 10;
/// Wrong passwords before the account is locked.
pub const MAX_FAILED_SIGN_INS: i64 = 5;
/// How long the lock lasts.
pub const LOCKOUT_MINUTES: i64 = 15;
/// Wrong codes before that code is spent.
pub const MAX_CODE_ATTEMPTS: i64 = 5;

/// How long a person's proof of themselves lasts before a sensitive act asks
/// again: a password or an app code entered within these minutes is enough.
pub const STEP_UP_MINUTES: i64 = 10;

/// The acts that ask again (spec 178, task 3): making an API key, changing a
/// member's role, exporting all the workspace's data, storing a signing
/// certificate, and adding or revoking a passkey (spec 206). Deleting or closing
/// a workspace is the operator's command on the server, not a person's session,
/// so it has no session to ask.
pub const SENSITIVE_ACTIONS: [&str; 8] = [
    "apikeys.add",
    "identity.set_role",
    "workspace.takeout_ask",
    "workspace.takeout_file",
    "certificate.store",
    "auth.passkey_register",
    "auth.passkey_register_finish",
    "auth.passkey_revoke",
];

/// Whether this action asks the person to prove themselves first.
pub fn needs_step_up(action: &str) -> bool {
    SENSITIVE_ACTIONS.contains(&action)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Proven {
    proven: Option<DateTime<Utc>>,
}

/// Whether this session proved itself within [`STEP_UP_MINUTES`] — its
/// password or its app code entered, or the session just opened. A session
/// written before the field existed is read from when it was made.
pub async fn recently_proven(handle: &Handle, session: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT (proven_at ?? created_at) AS proven FROM ONLY type::record('session', $id)
             WHERE revoked_at IS NONE",
        )
        .bind(("id", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Proven> = response.take(0).map_err(AppError::from)?;
    let Some(proven) = row.and_then(|row| row.proven) else {
        return Ok(false);
    };
    Ok(handle.now() - proven <= Duration::minutes(STEP_UP_MINUTES))
}

/// Write that this session proved itself now: a right password or app code.
pub async fn prove(handle: &Handle, session: &str, now: DateTime<Utc>) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('session', $id) SET proven_at = $at
             WHERE revoked_at IS NONE",
        )
        .bind(("id", session.to_string()))
        .bind(("at", now))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

const USER_FIELDS: &str = "record::id(id) AS id, email, name, role, state, failed_attempts, \
     locked_until, modules, added, delegation, language, version";

/// What someone may do, in five words. ADR 0007 keeps the previous system's
/// five roles unchanged; a customer reading their own results is not a sixth,
/// the portal is a token-scoped session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Everything, including who else may be here.
    Owner,
    /// Everything except the tenant itself.
    Manager,
    /// The daily work.
    Operator,
    /// Money, and what money touches.
    Accountant,
    /// Reads, and the work assigned to them.
    Staff,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Role::Owner,
        Role::Manager,
        Role::Operator,
        Role::Accountant,
        Role::Staff,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Manager => "manager",
            Role::Operator => "operator",
            Role::Accountant => "accountant",
            Role::Staff => "staff",
        }
    }

    /// How far this role reaches, as a number, so that "at least a manager"
    /// is a comparison rather than a list somebody keeps in step by hand.
    pub fn rank(self) -> u8 {
        match self {
            Role::Owner => 5,
            Role::Manager => 4,
            Role::Operator => 3,
            Role::Accountant => 2,
            Role::Staff => 1,
        }
    }

    /// What two roles may both do, as a role: the lower one. An operator and an
    /// accountant each do what the other may not, and share what staff do.
    pub fn shared_with(self, other: Role) -> Role {
        match (self, other) {
            (Role::Operator, Role::Accountant) | (Role::Accountant, Role::Operator) => Role::Staff,
            _ if self.rank() <= other.rank() => self,
            _ => other,
        }
    }

    /// Whether somebody holding this role also stands where that one does. An
    /// owner sees what a manager is told, because an owner can act on it.
    pub fn stands_for(self, other: Role) -> bool {
        self.rank() >= other.rank()
    }

    /// Every role this one stands for, itself included.
    pub fn covers(self) -> Vec<&'static str> {
        Role::ALL
            .into_iter()
            .filter(|role| self.stands_for(*role))
            .map(Role::as_str)
            .collect()
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Role {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        Role::ALL
            .into_iter()
            .find(|role| role.as_str() == raw)
            .ok_or_else(|| {
                AppError::new("identity.unknown_role")
                    .with("role", raw)
                    .on_field("role")
            })
    }
}

/// Where a person is with their account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserState {
    /// Invited and not yet signed in.
    Invited,
    /// Working.
    Active,
    /// Kept for the audit trail, refused at the door.
    Disabled,
    /// Deleted by its person (spec 014): nothing of theirs is left on it but the
    /// id their records name, and it never opens again.
    Deleted,
}

impl UserState {
    pub fn as_str(self) -> &'static str {
        match self {
            UserState::Invited => "invited",
            UserState::Active => "active",
            UserState::Disabled => "disabled",
            UserState::Deleted => "deleted",
        }
    }

    /// Whether this person may sign in at all.
    pub fn may_sign_in(self) -> bool {
        matches!(self, UserState::Invited | UserState::Active)
    }
}

impl std::str::FromStr for UserState {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "invited" => Ok(UserState::Invited),
            "active" => Ok(UserState::Active),
            "deleted" => Ok(UserState::Deleted),
            "disabled" => Ok(UserState::Disabled),
            other => Err(AppError::internal("identity.unknown_state").with("state", other)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: String,
    pub state: String,
    /// Never sent to a client. Kept on the type because the sign-in path reads
    /// it on the same query that reads everything else.
    #[serde(skip_serializing)]
    pub failed_attempts: i64,
    #[serde(skip_serializing)]
    pub locked_until: Option<DateTime<Utc>>,
    /// The modules this person is narrowed to, or none for all their role and
    /// the workspace allow (spec 037).
    #[serde(default)]
    pub modules: Option<Vec<String>>,
    /// Permissions added on top of the role (spec 149). Empty is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Vec<String>>,
    /// A delegation on a manager (spec 149), or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<Delegation>,
    /// The language this person chose (spec 210), a registry tag, or none
    /// when their workspace's and then their device's decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub version: i64,
}

/// A delegation held by one manager (spec 149): the owner's account id, and
/// the moment it ends, or none when it holds until an owner takes it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Delegation {
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

/// What a session and an API key copy beside the role (spec 149). Empty is
/// none. A machine, a guest, a portal session, a script and a scheduled read
/// carry neither of these. A delegation is copied as stored: the caller drops
/// one whose end has been reached, and a session, an API key and a takeout
/// clear that one before they copy.
pub(crate) fn carried(user: &User) -> (Option<Vec<String>>, Option<Delegation>) {
    (
        user.added.clone().filter(|added| !added.is_empty()),
        user.delegation.clone(),
    )
}

/// Whether this delegation still holds at `now` (spec 149). An end that is
/// none holds until an owner takes it back. An end that is not later than
/// the clock is due.
pub fn still_holds(delegation: &Delegation, now: DateTime<Utc>) -> bool {
    delegation.until.is_none_or(|until| until > now)
}

/// The delegation a role change off manager drops, when the account held one
/// (spec 149). The same write clears the field; the caller writes the lapse.
pub(crate) fn delegation_to_lapse(user: &User, new_role: Role) -> Option<Delegation> {
    if user.role().ok() == Some(Role::Manager) && new_role != Role::Manager {
        user.delegation.clone()
    } else {
        None
    }
}

impl User {
    pub fn role(&self) -> Result<Role> {
        self.role.parse()
    }

    pub fn state(&self) -> Result<UserState> {
        self.state.parse()
    }

    fn locked_now(&self) -> bool {
        self.locked_until.is_some_and(|until| until > Utc::now())
    }
}

/// What a caller may set when inviting someone.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewUser {
    pub email: String,
    pub name: String,
    pub role: Role,
    /// Left out, the person signs in with an e-mail code until they set one.
    #[serde(default)]
    pub password: Option<String>,
}

/// A session, as its holder sees it once: the raw token and when it dies.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub user: User,
}

/// What a right first step opens: a session, or a sign-in that waits for a
/// code from the person's app (spec 035). Said on the wire as the one or the
/// other, so a client that knows spec 031's answer knows this one.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
// The session carries the account. The account grew by the added list and the
// delegation (spec 149), which put this variant over clippy's size. Boxing it
// would rewrite every match on a session that was opened.
#[allow(clippy::large_enum_variant)]
pub enum Opened {
    Session(Grant),
    Waiting(crate::second_step::Held),
}

/// A session, as everyone else sees it. No token, ever.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub id: String,
    pub kind: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// `browser/system`, in this product's words (spec 037), once it was used.
    #[serde(default)]
    pub device: Option<String>,
}

const SESSION_FIELDS: &str =
    "record::id(id) AS id, kind, created_at, expires_at, last_used_at, device";

/// The device a browser says it is, in two words of this product's own
/// (spec 037): `safari/iphone`, `chrome/mac`, `program/unknown`. Only these
/// words leave this function; the browser's own string is read here, in
/// memory, and is kept nowhere.
pub fn device_of(agent: &str) -> String {
    let browser = if agent.contains("Edg/") {
        "edge"
    } else if agent.contains("OPR/") || agent.contains("Opera") {
        "opera"
    } else if agent.contains("Firefox/") {
        "firefox"
    } else if agent.contains("Chrome/") || agent.contains("CriOS/") {
        "chrome"
    } else if agent.contains("Safari/") {
        "safari"
    } else if agent.starts_with("Mozilla/") {
        "browser"
    } else {
        "program"
    };
    let system = if agent.contains("iPhone") {
        "iphone"
    } else if agent.contains("iPad") {
        "ipad"
    } else if agent.contains("Android") {
        "android"
    } else if agent.contains("Windows") {
        "windows"
    } else if agent.contains("Mac OS X") || agent.contains("Macintosh") {
        "mac"
    } else if agent.contains("Linux") {
        "linux"
    } else {
        "unknown"
    };
    format!("{browser}/{system}")
}

/// A code on its way to an inbox. The caller hands it to a delivery adapter;
/// nothing stores it in the clear.
#[derive(Debug, Clone)]
pub struct Code {
    pub email: String,
    pub code: String,
    pub expires_at: DateTime<Utc>,
    /// The account it opens, by id: what the chain names (spec 014). None for
    /// a code to join, whose account is made only when the code comes back.
    pub user: Option<String>,
}

async fn find_by_email(handle: &Handle, email: &str) -> Result<Option<User>> {
    let mut response = handle
        .conn()
        .query(format!(
            // A deleted account answers to no address, not even the one it
            // was left with (spec 014).
            "SELECT {USER_FIELDS} FROM app_user WHERE email = $email AND state != 'deleted' LIMIT 1"
        ))
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn password_hash_of(handle: &Handle, user_id: &str) -> Result<Option<String>> {
    // The hash alone: who set it matters when the account is given more.
    Ok(password_of(handle, user_id).await?.map(|(_, hash)| hash))
}

/// The password's mark, when somebody else set it, and its hash.
async fn password_of(handle: &Handle, user_id: &str) -> Result<Option<(Option<String>, String)>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE password_hash FROM type::record('app_user', $id)")
        .bind(("id", user_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let hashes: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(hashes
        .into_iter()
        .flatten()
        .next()
        .map(users::mark_and_hash))
}

/// The kinds of principal the platform makes itself. An outside actor is
/// never one of them: a console account named `system` or `person` would be
/// read in the chain as the machine or as somebody who signed in.
const KINDS_OF_OUR_OWN: [&str; 8] = [
    "person", "agent", "portal", "stream", "waiting", "guest", "public", "system",
];

/// Whether a word may name a kind of outside actor: a few lower-case letters,
/// and none the platform uses for its own.
fn is_outside_kind(kind: &str) -> bool {
    (1..=24).contains(&kind.len())
        && kind.chars().all(|c| c.is_ascii_lowercase())
        && !KINDS_OF_OUR_OWN.contains(&kind)
}

fn bad_credentials() -> AppError {
    AppError::unauthorized("identity.bad_credentials")
}

fn normalise_email(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn string_at(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|found| found.as_str())
        .unwrap_or_default()
        .to_string()
}

/// argon2id with a random salt, in the crate's default configuration.
pub fn hash_password(password: &str) -> Result<String> {
    // The salt is drawn by the hasher itself from the operating system; since
    // argon2 0.6 there is no separate salt to pass in and nothing to get wrong.
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|err| {
            tracing::error!(error = %err, "could not hash a password");
            AppError::internal("identity.hash_failed")
        })
}

/// Whether this password is the account's, without opening a session and
/// without counting the attempt against the account (spec 098).
///
/// Whether this account has a password rather than only code sign-in.
pub async fn has_password(handle: &Handle, user_id: &str) -> Result<bool> {
    Ok(password_hash_of(handle, user_id).await?.is_some())
}

/// Signing asks again. A wrong answer there locks signing, not the account,
/// so this must not go through `sign_in`. An account with no password still
/// pays for a comparison, so the missing hash is not a faster answer.
pub async fn password_matches(handle: &Handle, user_id: &str, password: &str) -> Result<bool> {
    let stored = password_hash_of(handle, user_id).await?;
    let Some(stored) = stored else {
        let _ = verify_password(password, dummy_hash()?);
        return Ok(false);
    };
    Ok(verify_password(password, &stored))
}

/// A real hash of a password nobody has, built once, so a missing password
/// costs the same comparison as a stored one.
fn dummy_hash() -> Result<&'static str> {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if DUMMY.get().is_none() {
        let hashed = hash_password("not-a-password")?;
        let _ = DUMMY.set(hashed);
    }
    Ok(DUMMY.get().map(String::as_str).unwrap_or_default())
}

fn verify_password(password: &str, stored: &str) -> bool {
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(err) => {
            tracing::error!(error = %err, "a stored password hash cannot be read");
            false
        }
    }
}

/// Bytes from the operating system. A failure here is not recoverable: a token
/// drawn from a broken source is a token somebody else can draw too.
fn random_bytes(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the operating system has a random source");
}

/// 256 bits from the operating system, hex encoded. Shown once.
fn random_token() -> String {
    let mut bytes = [0u8; 32];
    random_bytes(&mut bytes);
    hex::encode(bytes)
}

/// A six-digit code, drawn without modulo bias.
pub fn six_digits() -> String {
    loop {
        let mut bytes = [0u8; 4];
        random_bytes(&mut bytes);
        let drawn = u32::from_be_bytes(bytes);
        // 4 294 000 000 is the largest multiple of 1 000 000 that fits, so
        // anything above it is drawn again rather than folded in.
        if drawn < 4_294_000_000 {
            return format!("{:06}", drawn % 1_000_000);
        }
    }
}

/// What is stored in place of a token or a code.
fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

mod ancestry;
mod companies;
mod migrate;
mod opening;
mod principal;
mod sessions;
mod sign_in;
mod users;

pub use companies::*;
pub use migrate::*;
pub use opening::*;
pub use principal::*;
pub use sessions::*;
pub use sign_in::*;
pub use users::*;

pub(crate) use companies::sync_company_actor;
#[allow(unused_imports)]
pub(crate) use opening::looks_like_a_conflict;
pub(crate) use opening::{
    Mark, OPEN_SESSION, Opening, end_connector_sessions, open_for_a_connector, open_waiting,
};
pub(crate) use principal::{lapse_due_delegations, lapse_if_due, note_delegation_lapsed};
pub(crate) use sign_in::sign_in_with_passkey;
pub(crate) use users::{
    add_permission, choose_password, delegations_held_for, end_living_codes,
    end_ways_in_of_the_old_role, end_what_a_former_owner_holds, end_what_others_hold, former_knows,
    give_password, given_by, has_a_passkey, is_living, is_signed_in, is_the_last_owner,
    is_vouched_for, keeps_a_way_in, keeps_one_to_come_back, key_mark, made_in, mark_before,
    mark_ends, names_in, other_owners, people_page, people_scope, set_role_by, set_state_by,
    store_added, store_delegation, wait_for_a_code, ways_in, who_else_knows,
};

#[cfg(test)]
mod tests;
