use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A blog. Posts hang off it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Blog {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub updated_at: String,
    pub archived: bool,
    pub version: i64,
}

/// What creating a blog may set.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewBlog {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// What a caller may change on a blog, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlogChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// A tag a post may carry.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BlogTag {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub archived: bool,
    pub version: i64,
}

/// What creating a tag may set.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTag {
    pub name: String,
    pub slug: String,
}

/// What a caller may change on a tag, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// A post. `published_at` is absent on a draft. The name and address of the
/// blog are read through the link.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Post {
    pub id: String,
    pub blog: String,
    pub blog_slug: String,
    pub blog_name: String,
    pub title: String,
    pub slug: String,
    pub body: String,
    pub published_at: Option<String>,
    pub archived: bool,
    pub version: i64,
}

/// What creating a post may set. It stays a draft until a publish date is set.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPost {
    pub blog: String,
    pub title: String,
    pub slug: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub published_at: Option<String>,
}

/// What a caller may change on a post, and which of those they mentioned.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostChange {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub slug: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub body: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub published_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub archived: Option<bool>,
}

/// A published post as the site shows it, with its tags and the comments a
/// visitor may read (approved ones).
#[derive(Debug, Clone)]
pub struct Article {
    pub post: Post,
    pub tags: Vec<String>,
    pub comments: Vec<Comment>,
}

/// A comment. `status` is pending, approved or rejected. The name and the
/// text are that person's.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    pub post: String,
    pub author: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
    pub version: i64,
}

/// What moderating a comment may set, at the version the caller read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentChange {
    pub version: i64,
    pub status: String,
}
