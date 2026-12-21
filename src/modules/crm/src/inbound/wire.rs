use serde::{Deserialize, Serialize};

const MOST_TEXT: usize = 2000;
pub(super) const MOST_NAME: usize = 200;
const MOST_USER: usize = 128;
const MOST_META: usize = 200;

#[derive(Debug, Deserialize)]
pub(super) struct Envelope {
    #[serde(default)]
    entry: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    #[serde(default)]
    changes: Vec<Change>,
}

#[derive(Debug, Deserialize)]
struct Change {
    value: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Value {
    metadata: Option<Metadata>,
    #[serde(default)]
    contacts: Vec<Contact>,
    #[serde(default)]
    messages: Vec<RawMessage>,
    #[serde(default)]
    statuses: Vec<RawStatus>,
}

#[derive(Debug, Deserialize)]
struct Metadata {
    phone_number_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Contact {
    profile: Option<Profile>,
    wa_id: Option<String>,
    user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Profile {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawMessage {
    from: Option<String>,
    from_user_id: Option<String>,
    id: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<TextBody>,
}

#[derive(Debug, Deserialize)]
struct TextBody {
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawStatus {
    id: Option<String>,
    status: Option<String>,
    timestamp: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Asked {
    #[serde(default)]
    pub(super) company: Option<String>,
    pub(super) messages: Vec<Incoming>,
    pub(super) statuses: Vec<IncomingStatus>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Incoming {
    pub(super) meta_id: String,
    #[serde(default)]
    pub(super) user_id: Option<String>,
    #[serde(default)]
    pub(super) phone: Option<String>,
    #[serde(default)]
    pub(super) profile_name: Option<String>,
    pub(super) kind: String,
    #[serde(default)]
    pub(super) body: Option<String>,
    pub(super) arrived: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IncomingStatus {
    pub(super) reply: String,
    pub(super) state: String,
    pub(super) at: String,
}

/// Changes for another phone number id are ignored. A message with neither a
/// user id nor a number is ignored: no anonymous lead. Other kinds keep a
/// marker and no content.
pub(super) fn accept(phone_number_id: &str, envelope: &Envelope) -> Asked {
    let mut messages = Vec::new();
    let mut statuses = Vec::new();
    for entry in &envelope.entry {
        for change in &entry.changes {
            let Some(value) = change.value.as_ref() else {
                continue;
            };
            if value
                .metadata
                .as_ref()
                .and_then(|meta| meta.phone_number_id.as_deref())
                != Some(phone_number_id)
            {
                continue;
            }
            for message in &value.messages {
                let Some(meta_id) = tidy_id(message.id.as_deref()) else {
                    continue;
                };
                let user_id = tidy_user(message.from_user_id.as_deref()).or_else(|| {
                    value
                        .contacts
                        .iter()
                        .find_map(|contact| tidy_user(contact.user_id.as_deref()))
                });
                let phone = message
                    .from
                    .as_deref()
                    .and_then(xlarge_module_partners::published::digits)
                    .or_else(|| {
                        value.contacts.iter().find_map(|contact| {
                            contact
                                .wa_id
                                .as_deref()
                                .and_then(xlarge_module_partners::published::digits)
                        })
                    });
                if user_id.is_none() && phone.is_none() {
                    continue;
                }
                let kind = if message.kind.as_deref() == Some("text") {
                    "text"
                } else {
                    "other"
                };
                let body = if kind == "text" {
                    tidy_body(message.text.as_ref().and_then(|text| text.body.as_deref()))
                } else {
                    None
                };
                messages.push(Incoming {
                    meta_id,
                    profile_name: profile_name(&value.contacts, &user_id, &phone),
                    user_id,
                    phone,
                    kind: kind.to_string(),
                    body,
                    arrived: arrived(message.timestamp.as_deref()),
                });
            }
            for status in &value.statuses {
                let Some(reply) = tidy_id(status.id.as_deref()) else {
                    continue;
                };
                let Some(state) = state_of(status.status.as_deref()) else {
                    continue;
                };
                statuses.push(IncomingStatus {
                    reply,
                    state: state.to_string(),
                    at: arrived(status.timestamp.as_deref()),
                });
            }
        }
    }
    Asked {
        company: None,
        messages,
        statuses,
    }
}

fn profile_name(
    contacts: &[Contact],
    user_id: &Option<String>,
    phone: &Option<String>,
) -> Option<String> {
    let matched = contacts.iter().find(|contact| {
        let same_user = user_id.is_some() && tidy_user(contact.user_id.as_deref()) == *user_id;
        let same_phone = phone.is_some()
            && contact
                .wa_id
                .as_deref()
                .and_then(xlarge_module_partners::published::digits)
                == *phone;
        same_user || same_phone
    });
    matched
        .or_else(|| contacts.first())
        .and_then(|contact| contact.profile.as_ref())
        .and_then(|profile| tidy_name(profile.name.as_deref()))
}

fn tidy_user(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.chars().count() > MOST_USER {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(text.to_string())
}

fn tidy_id(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.chars().count() > MOST_META {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(text.to_string())
}

fn tidy_name(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MOST_NAME).collect())
}

/// The words, cut at 2,000 characters so a genuine message is not refused
/// for its length. Not trimmed: the words are the message.
fn tidy_body(raw: Option<&str>) -> Option<String> {
    let text = raw?;
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MOST_TEXT).collect())
}

fn state_of(raw: Option<&str>) -> Option<&'static str> {
    match raw? {
        "sent" => Some("sent"),
        "delivered" => Some("delivered"),
        "read" => Some("read"),
        "failed" => Some("failed"),
        _ => None,
    }
}

fn arrived(stamp: Option<&str>) -> String {
    let when = stamp
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|secs| *secs >= 0)
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0));
    when.unwrap_or_else(chrono::Utc::now).to_rfc3339()
}

pub(super) fn acceptable(message: &Incoming) -> bool {
    tidy_id(Some(&message.meta_id)).is_some()
        && (message.kind == "text" || message.kind == "other")
        && (message.user_id.is_some() || message.phone.is_some())
}

pub(super) fn acceptable_status(status: &IncomingStatus) -> bool {
    tidy_id(Some(&status.reply)).is_some() && state_of(Some(&status.state)).is_some()
}
