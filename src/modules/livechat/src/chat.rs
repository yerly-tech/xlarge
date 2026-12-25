//! A site visitor's chat (spec 178, B42). Every conversation is a group
//! channel, so the staff side is the talk screen (spec 178, B41). A visitor
//! writes with no account, an operator with theirs; a transcript is mailed on
//! request, once a minute.

/// How many visitor messages one conversation may send in a minute.
pub const PER_MINUTE: i64 = 20;
/// How many new conversations one company may open in a minute.
pub const OPENS_A_MINUTE: i64 = 20;
/// How long between two transcripts of one conversation, in seconds.
pub const TRANSCRIPT_WAIT: i64 = 60;

/// How long one address waits between two mails asking it to prove itself,
/// and how long such a link holds, in seconds: a day.
pub const PROOF_WAIT: i64 = 24 * 60 * 60;
/// How many messages one chat will read. Past this the caller is told.
pub const MESSAGE_CAP: usize = 500;

mod bot;
mod conversations;
mod messages;
mod ratings;
mod settings;
mod transcript;
mod widget;

pub use bot::{BotStep, StepKind, bot_answer, parse_bot};
pub use conversations::{conversations, open, open_for, tag};
pub use messages::{chat_for_token, close, get, reply, say};
pub use ratings::{operator_report, rate};
pub use settings::{set_settings, settings, settings_default};
pub use transcript::{transcript, transcript_proved, visitor_transcript};
pub use widget::{widget_script, word};
