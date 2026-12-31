//! Outgoing mail (spec 076): every mail a workspace sends to somebody outside
//! it, through one outbox.
//!
//! A module queues a mail (`queue`): its kind, what it is about, the address,
//! the words and the files. The same kind about the same thing to the same
//! address is queued once, by a unique index, so approving twice or a worker
//! started twice sends nothing twice. A worker (`drain`, the job `mail.send`)
//! claims what is due, one row at a time at its version, takes one from the
//! workspace's hour and month and from the server's day, and hands it to the
//! mail server: taken is sent; not now is tried again after a minute, ten
//! minutes, an hour and six hours, and given up after the fifth try, the owner
//! told once; refused for good because of the address holds that address back
//! in this workspace until a manager allows it again.
//!
//! A person's own sign-in code, an invitation and a customer's decision code
//! are not here: they go at once (`mail::send`), and a queue behind a limit
//! would keep somebody at the door.
//!
//! The address is personal. It is never in a log or the chain, and it is
//! cleared from a row 90 days after the mail was sent or given up (`forget`).

use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::company::READ_IN;
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::mail::{Answer, Enclosed, Letter};

/// How long after each failed try the next one waits, in seconds.
pub const LADDER: [i64; 4] = [60, 600, 3_600, 21_600];
/// Tries before a mail is given up.
pub const ATTEMPTS: i64 = 5;
/// How long a sent or given-up mail keeps its address.
pub const KEPT_DAYS: i64 = 90;
/// A claim older than this was a worker that stopped half way: the mail waits
/// again.
pub const CLAIM_MINUTES: i64 = 10;
/// How many a pass sends at most, per workspace.
const PER_PASS: i64 = 20;

/// The owner's and the managers' (spec 076).
pub const ADMIN: &str = "mail.admin";

/// So many mails an hour per workspace, set by whoever runs the server.
pub const PER_HOUR: &str = "XLARGE_MAIL_PER_HOUR";
/// So many a month per workspace.
pub const PER_MONTH: &str = "XLARGE_MAIL_PER_MONTH";
/// So many a day over every workspace together: the hosted service's sender is
/// shared with other products' sign-in codes.
pub const PER_DAY: &str = "XLARGE_MAIL_PER_DAY";
/// The product a hosted server's mail is signed with, after the workspace's
/// name: "Acme Laboratory · Yerly XL".
pub const SIGNED_AS: &str = "XLARGE_MAIL_SIGNED_AS";

const FIELDS: &str = "record::id(id) AS id, kind, about, address, subject, body, files, state, \
                      attempts, next_at, last_error, sent_at, created_at, created_by, version, \
                      record::id(company ?? type::record('company', 'the')) AS company";

/// One mail, as the outbox keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Mail {
    pub id: String,
    pub kind: String,
    pub about: String,
    pub address: Option<String>,
    /// The mail's subject, said `title` on the wire: a free text, where
    /// `subject` elsewhere in this product names a closed set.
    #[serde(rename = "title")]
    pub subject: String,
    pub body: String,
    pub files: Vec<String>,
    pub state: String,
    pub attempts: i64,
    pub next_at: DateTime<Utc>,
    pub last_error: Option<String>,
    pub sent_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<String>,
    pub version: i64,
    /// Whose mail it is: that company's owner is told when it is given up.
    #[serde(skip)]
    pub(crate) company: String,
}

/// A mail to queue.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub kind: String,
    pub about: String,
    pub address: String,
    pub subject: String,
    pub body: String,
    pub files: Vec<String>,
    /// For a person to correct and send, rather than for the worker.
    pub draft: bool,
    /// The person the mail is for, as `table:id` — a laboratory's customer,
    /// `partner:…` — when there is one: erasing them clears its address and
    /// words at once (spec 030).
    pub for_whom: Option<String>,
}

/// Who a mail is handed to: the mail server this server names, or a stand-in
/// a test answers with.
#[derive(Clone)]
pub enum Post {
    Server,
    StandIn(Arc<dyn Fn(&Letter) -> Answer + Send + Sync>),
}

impl Post {
    pub fn current() -> Self {
        Post::Server
    }

    pub fn stand_in(answer: impl Fn(&Letter) -> Answer + Send + Sync + 'static) -> Self {
        Post::StandIn(Arc::new(answer))
    }

    /// Hand a letter over: to the workspace's own mail server when it has
    /// one in use, else to the one this server names.
    async fn hand(&self, own: Option<&crate::mail::Mailer>, letter: &Letter) -> Answer {
        match self {
            Post::Server => crate::mail::deliver(own, letter).await,
            Post::StandIn(answer) => answer(letter),
        }
    }
}

/// A file a mail carries that is made when it goes rather than kept: a
/// screen's printed page about one record, in a language — a test report.
/// Written into a mail's files as `made:<surface>|<about>|<language>`.
const MADE: &str = "made:";

/// A file to make when the mail goes.
pub fn made_file(surface: &str, about: &str, language: &str) -> String {
    format!("{MADE}{surface}|{about}|{language}")
}

/// What makes such a file: the door, which draws screens, says it once
/// (`make_files_with`). A mail whose file cannot be made waits, as one the
/// mail server put off does.
pub type Maker = Arc<
    dyn Fn(Ctx, crate::shared::Shared) -> futures::future::BoxFuture<'static, Result<Enclosed>>
        + Send
        + Sync,
>;

static MAKER: std::sync::OnceLock<Maker> = std::sync::OnceLock::new();

/// Say, once, how a made file is made. A second call is ignored.
pub fn make_files_with(maker: Maker) {
    let _ = MAKER.set(maker);
}

/// Whether an address is one a mail can be sent to.
fn an_address(address: &str) -> bool {
    address.parse::<lettre::Address>().is_ok()
}

fn digest(text: &str) -> String {
    crate::identity::digest_of(text)
}

/// The address as it is compared: what one person types twice the same way.
fn folded(address: &str) -> String {
    address.trim().to_lowercase()
}

mod actions;
mod limits;
mod outbox;
mod retention;
mod screen;
mod worker;

pub use actions::*;
pub use limits::*;
pub use outbox::*;
pub use retention::*;
pub use screen::*;
pub use worker::*;

pub(crate) use retention::forget_person_sql;
pub(crate) use worker::sender;
