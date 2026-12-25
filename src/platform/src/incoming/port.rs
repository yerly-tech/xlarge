use std::sync::{Arc, OnceLock};

use futures::future::BoxFuture;

use crate::context::Ctx;
use crate::error::{AppError, Result};

/// One message, as a lead or a ticket is opened from it. The host's lander
/// receives this and answers the new record's id.
#[derive(Debug, Clone)]
pub struct Arrived {
    pub from_address: String,
    pub from_name: Option<String>,
    pub subject: String,
    pub body: String,
    pub message_id: String,
    /// The id to write the new record under. Drawn once, when the letter is
    /// claimed, and the same on every later try: a read that stopped after
    /// the record was written finds it there and opens no second one. Empty
    /// when nobody claimed the letter, and the lander draws its own.
    pub record: String,
    /// Whether the server that received the letter proved its sender: SPF,
    /// DKIM and DMARC all passed ([`sender_proved`]). An unproved sender is
    /// whoever the `From` line says, and staff are told so.
    pub sender_proved: bool,
}

/// What lands a lead or a ticket. The platform does not know those modules.
pub type Lander = Arc<dyn Fn(Ctx, Arrived) -> BoxFuture<'static, Result<String>> + Send + Sync>;

/// One file on an incoming message, for the module that keeps it.
#[derive(Debug, Clone)]
pub struct IncomingFile {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// A mail to an opening's alias: the message, the opening it names, and the
/// files on it. The host's lander answers the new applicant's id and keeps
/// the files itself, the CV among them.
#[derive(Debug, Clone)]
pub struct OpeningMail {
    pub arrived: Arrived,
    pub opening: String,
    pub files: Vec<IncomingFile>,
}

/// What lands an applicant for one opening. The platform does not know that module.
pub type OpeningLander =
    Arc<dyn Fn(Ctx, OpeningMail) -> BoxFuture<'static, Result<String>> + Send + Sync>;

pub(super) static LEADS: OnceLock<Lander> = OnceLock::new();
pub(super) static TICKETS: OnceLock<Lander> = OnceLock::new();
pub(super) static OPENINGS: OnceLock<OpeningLander> = OnceLock::new();

/// Say, once, how a mail becomes a lead. A second call is ignored.
pub fn land_leads_with(lander: Lander) {
    let _ = LEADS.set(lander);
}

/// Say, once, how a mail becomes a ticket. A second call is ignored.
pub fn land_tickets_with(lander: Lander) {
    let _ = TICKETS.set(lander);
}

/// Say, once, how a mail to an opening's address becomes an applicant.
/// A second call is ignored.
pub fn land_openings_with(lander: OpeningLander) {
    let _ = OPENINGS.set(lander);
}

/// Whether the host has said how a mail becomes a lead.
pub fn leads_are_wired() -> bool {
    LEADS.get().is_some()
}

/// Whether the host has said how a mail becomes a ticket.
pub fn tickets_are_wired() -> bool {
    TICKETS.get().is_some()
}

/// Whether the host has said how a mail to an opening becomes an applicant.
pub fn openings_are_wired() -> bool {
    OPENINGS.get().is_some()
}

/// Open a lead from a letter. The host said how, once.
pub async fn open_lead(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let lander = LEADS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), arrived).await
}

/// Open a ticket from a letter. The host said how, once.
pub async fn open_ticket(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let lander = TICKETS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), arrived).await
}

/// Open an applicant from a letter to an opening. The host said how, once.
pub async fn open_opening(ctx: &Ctx, mail: OpeningMail) -> Result<String> {
    let lander = OPENINGS
        .get()
        .ok_or_else(|| AppError::new("mail.incoming_no_lander"))?;
    lander(ctx.clone(), mail).await
}

/// Module refusals live in their own dictionaries. The host knows which
/// modules it mounted, just as it knows their landers.
type Dictionary = fn(&str) -> &'static str;
static WORDS: OnceLock<fn(&str) -> Dictionary> = OnceLock::new();

pub fn refusal_words_with(words: fn(&str) -> Dictionary) {
    let _ = WORDS.set(words);
}

pub(super) fn refusal_sentence(language: Option<&str>, code: &str) -> String {
    let dictionary = WORDS
        .get()
        .map_or(crate::i18n::dictionary as Dictionary, |words| words(code));
    let sentence = |code| match language {
        Some(tag) => crate::i18n::say_from(dictionary, tag, code, &[]),
        None => crate::i18n::in_every_language_from(dictionary, code, &[]),
    };
    let said = sentence(code);
    if said.lines().next() == Some(code) {
        return crate::i18n::say(language.unwrap_or("en"), "mail.review_refused", &[]);
    }
    said
}
