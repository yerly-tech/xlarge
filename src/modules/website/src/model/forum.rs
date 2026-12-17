use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A forum. Questions hang off a published one.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Forum {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub published: bool,
    pub archived: bool,
    pub version: i64,
}

/// What creating a forum may set. It stays unpublished.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewForum {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// What a caller may change on a forum, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// A question. The author is the portal customer, and stays off the public page.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ForumQuestion {
    pub id: String,
    pub forum: String,
    pub title: String,
    pub slug: String,
    pub body: String,
    pub author: String,
    /// At most five, each a lowercase word or hyphenated phrase (gap B25).
    #[serde(default)]
    pub tags: Vec<String>,
    pub accepted: Option<String>,
    pub hidden: bool,
    pub version: i64,
}

/// An answer. The author is the portal customer, and stays off the public page.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ForumAnswer {
    pub id: String,
    pub question: String,
    pub body: String,
    pub author: String,
    pub hidden: bool,
    pub version: i64,
}

/// A portal customer asks on a forum. An empty slug is taken from the title.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    pub forum: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A portal customer answers a question.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub question: String,
    pub body: String,
}

/// One vote. `kind` is question or answer. `direction` is 1 or -1.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumBallot {
    pub kind: String,
    pub target: String,
    pub direction: i64,
}

/// The vote that was stored, without the person who cast it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CastVote {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub direction: i64,
    pub score: i64,
}

/// The question's author accepts one of its answers, at the version they read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptAnswer {
    pub question: String,
    pub answer: String,
    pub version: i64,
}

/// Hide or show a question or an answer, at the version the moderator read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeratePost {
    pub id: String,
    pub version: i64,
    pub hidden: bool,
}

/// A published forum and the questions a visitor may read.
#[derive(Debug, Clone)]
pub struct ForumBoard {
    pub forum: Forum,
    pub questions: Vec<ForumLine>,
}

/// One question on the board: its address, its score and how many answers show.
#[derive(Debug, Clone)]
pub struct ForumLine {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub tags: Vec<String>,
    pub score: i64,
    pub replies: i64,
}

/// One question and the answers a visitor may read. `mine` is the asker.
#[derive(Debug, Clone)]
pub struct ForumThread {
    pub forum_name: String,
    pub forum_slug: String,
    pub question_id: String,
    pub question_slug: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub score: i64,
    pub version: i64,
    pub mine: bool,
    pub answers: Vec<ForumReply>,
}

/// An answer a visitor may read.
#[derive(Debug, Clone)]
pub struct ForumReply {
    pub id: String,
    pub body: String,
    pub score: i64,
    pub accepted: bool,
}
