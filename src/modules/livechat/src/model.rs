//! Live chat as it crosses the wire (spec 178, B42).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub online: bool,
    pub welcome: String,
    pub offline_text: String,
    /// The bot's steps, as the operator wrote them (spec 178, im_livechat).
    pub bot: String,
    pub version: i64,
}

/// A change from the settings screen. A field left out keeps what is stored,
/// so a one-field edit does not wipe the welcome or the offline line. `id` is
/// what a detail box sends and is not stored: the row is the current company's.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub online: Option<bool>,
    #[serde(default)]
    pub welcome: Option<String>,
    #[serde(default)]
    pub offline_text: Option<String>,
    /// The bot's steps, one a line. Sent when the operator changed them.
    #[serde(default)]
    pub bot: Option<String>,
}

/// What a visitor sends when the chat opens. `text` is the first question, or
/// the offline form's message.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opening {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

/// What the widget is told: whether somebody is on, and the token that names
/// this conversation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub id: String,
    pub token: String,
    pub online: bool,
    pub state: String,
    pub welcome: String,
    pub offline_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub company: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub state: String,
    pub opened_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub transcript_at: Option<DateTime<Utc>>,
    pub version: i64,
    /// How many messages the channel holds, not a stored number.
    pub messages: i64,
    /// When the visitor entered the queue: at the bot's hand-over, or at once
    /// when no bot was written.
    pub queued_at: Option<DateTime<Utc>>,
    /// The operator who first answered, and so the name the rating counts for.
    pub operator: Option<String>,
    pub rating: Option<String>,
    pub rating_note: Option<String>,
    /// Tag names on this conversation, and the same names joined for the card.
    pub tags: Vec<String>,
    pub tag_line: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub text: String,
    pub at: DateTime<Utc>,
    /// `visitor` or `operator`. A channel message with no writer is the
    /// visitor's, because the staff side writes as an account.
    pub from: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    #[serde(flatten)]
    pub conversation: Conversation,
    /// True while the conversation is not closed. A screen shows its answer
    /// and its close only while this is set; a false flag is the same as unset.
    pub open: bool,
    pub may_mail: bool,
    pub items: Vec<ChatMessage>,
    /// The bot's step waiting for the visitor, when a script is running.
    pub bot: Option<BotPrompt>,
}

/// One step of the scripted bot, as the visitor sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotPrompt {
    /// `message`, `choice` or `email`.
    pub kind: String,
    pub text: String,
    pub choices: Vec<String>,
}

/// What the visitor sends to the bot: a choice's place, or an e-mail.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAnswer {
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub choice: Option<i64>,
    #[serde(default)]
    pub text: Option<String>,
}

/// What a visitor rated the chat. The line is theirs and optional.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rating {
    pub rating: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// One operator's ratings, in the small report beside the list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorReport {
    pub operator: String,
    pub name: String,
    pub chats: i64,
    pub good: i64,
    pub fine: i64,
    pub bad: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Said {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Closing {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

/// A tag put on one conversation. The screen sends the conversation it is
/// about, and the name the operator typed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagChat {
    pub id: String,
    pub name: String,
}
