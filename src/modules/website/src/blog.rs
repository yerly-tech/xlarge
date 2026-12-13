//! The blog (spec 179, gap B24). A post is public when it has a publish date
//! that has arrived and neither it nor its blog is archived. A comment stays
//! pending until somebody approves it. The feeds are ours: no outside script.

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{
    Article, Blog, BlogChange, BlogTag, Comment, NewBlog, NewPost, NewTag, Post, PostChange,
    TagChange,
};

const BLOG_FIELDS: &str = "record::id(id) AS id, name, slug, description, type::string(updated_at) AS updated_at, archived, version";

const TAG_FIELDS: &str = "record::id(id) AS id, name, slug, archived, version";

const POST_FIELDS: &str = "record::id(id) AS id, record::id(blog) AS blog, blog.slug AS blog_slug, blog.name AS blog_name, title, slug, body, type::string(published_at) AS published_at, archived, version";

const COMMENT_FIELDS: &str = "record::id(id) AS id, record::id(post) AS post, author, body, status, type::string(created_at) AS created_at, version";

const WHEN_PUBLIC: &str = "archived = false AND blog.archived = false AND published_at != NONE AND published_at <= time::now()";

const DUMMY_INSTANT: &str = "1970-01-01T00:00:00Z";

pub async fn create_blog(handle: &Handle, input: NewBlog) -> Result<Blog> {
    let name = limited(&input.name, "name", 200)?;
    let slug = address(&input.slug)?;
    let description = optional_text(input.description);
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('blog', $id) SET name = $name, slug = $slug, description = $description",
        )
        .bind(("id", id.clone()))
        .bind(("name", name))
        .bind(("slug", slug))
        .bind(("description", description))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    blog(handle, &id).await
}

pub async fn blog(handle: &Handle, id: &str) -> Result<Blog> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BLOG_FIELDS} FROM type::record('blog', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Blog> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_blog(handle: &Handle, id: &str, change: BlogChange) -> Result<Blog> {
    let name = change
        .name
        .as_deref()
        .map(|name| limited(name, "name", 200))
        .transpose()?;
    let slug = change.slug.as_deref().map(address).transpose()?;
    let description = change.description.map(optional_text);
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('blog', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 slug = IF $set_slug THEN $slug ELSE slug END,
                 description = IF $set_description THEN $description ELSE description END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {BLOG_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_slug", slug.is_some()))
        .bind(("slug", slug.unwrap_or_default()))
        .bind(("set_description", description.is_some()))
        .bind(("description", description.unwrap_or_default()))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(translate)?;
    let rows: Vec<Blog> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

pub async fn create_tag(handle: &Handle, input: NewTag) -> Result<BlogTag> {
    let name = limited(&input.name, "name", 200)?;
    let slug = address(&input.slug)?;
    let id = ids::new_id();
    handle
        .conn()
        .query("CREATE type::record('blog_tag', $id) SET name = $name, slug = $slug")
        .bind(("id", id.clone()))
        .bind(("name", name))
        .bind(("slug", slug))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    tag(handle, &id).await
}

pub async fn tag(handle: &Handle, id: &str) -> Result<BlogTag> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TAG_FIELDS} FROM type::record('blog_tag', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<BlogTag> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_tag(handle: &Handle, id: &str, change: TagChange) -> Result<BlogTag> {
    let name = change
        .name
        .as_deref()
        .map(|name| limited(name, "name", 200))
        .transpose()?;
    let slug = change.slug.as_deref().map(address).transpose()?;
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('blog_tag', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 slug = IF $set_slug THEN $slug ELSE slug END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {TAG_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_slug", slug.is_some()))
        .bind(("slug", slug.unwrap_or_default()))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(translate)?;
    let rows: Vec<BlogTag> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

pub async fn create_post(handle: &Handle, input: NewPost) -> Result<Post> {
    let blog_id = live_blog(handle, &input.blog).await?;
    let title = limited(&input.title, "title", 300)?;
    let slug = post_slug(&input.slug)?;
    let body = clean_body(&input.body)?;
    let tags = live_tags(handle, &input.tags).await?;
    let (set_published, published) = match input.published_at {
        Some(raw) => (true, instant(&raw)?),
        None => (false, DUMMY_INSTANT.to_string()),
    };
    // A post with a day to appear on is published: it leaves the workspace.
    if set_published {
        xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Outgoing)?;
    }
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('blog_post', $id) SET
                 blog = type::record('blog', $blog),
                 title = $title,
                 slug = $slug,
                 body = $body,
                 published_at = IF $set_published = false THEN NONE ELSE type::datetime($published) END",
        )
        .bind(("id", id.clone()))
        .bind(("blog", blog_id))
        .bind(("title", title))
        .bind(("slug", slug))
        .bind(("body", body))
        .bind(("set_published", set_published))
        .bind(("published", published))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    replace_tags(handle, &id, &tags).await?;
    post(handle, &id).await
}

pub async fn post(handle: &Handle, id: &str) -> Result<Post> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {POST_FIELDS} FROM type::record('blog_post', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Post> = response.take(0).map_err(AppError::from)?;
    row.map(finish)
        .ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_post(handle: &Handle, id: &str, change: PostChange) -> Result<Post> {
    let title = change
        .title
        .as_deref()
        .map(|title| limited(title, "title", 300))
        .transpose()?;
    let slug = change.slug.as_deref().map(post_slug).transpose()?;
    let body = change.body.as_deref().map(clean_body).transpose()?;
    let tags = match change.tags.as_ref() {
        Some(tags) => Some(live_tags(handle, tags).await?),
        None => None,
    };
    let (set_published, clear_published, published) = match change.published_at {
        None => (false, false, DUMMY_INSTANT.to_string()),
        Some(None) => (true, true, DUMMY_INSTANT.to_string()),
        Some(Some(raw)) => (true, false, instant(&raw)?),
    };
    if set_published && !clear_published {
        xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Outgoing)?;
    }
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('blog_post', $id)
             SET title = IF $set_title THEN $title ELSE title END,
                 slug = IF $set_slug THEN $slug ELSE slug END,
                 body = IF $set_body THEN $body ELSE body END,
                 published_at = IF $set_published = false THEN published_at ELSE IF $clear_published THEN NONE ELSE type::datetime($published) END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {POST_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_title", title.is_some()))
        .bind(("title", title.unwrap_or_default()))
        .bind(("set_slug", slug.is_some()))
        .bind(("slug", slug.unwrap_or_default()))
        .bind(("set_body", body.is_some()))
        .bind(("body", body.unwrap_or_default()))
        .bind(("set_published", set_published))
        .bind(("clear_published", clear_published))
        .bind(("published", published))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(translate)?;
    let rows: Vec<Post> = response.take(0).map_err(translate)?;
    let row = rows.into_iter().next().ok_or_else(|| stale(id))?;
    if let Some(tags) = tags {
        replace_tags(handle, id, &tags).await?;
    }
    Ok(finish(row))
}

pub async fn comment(handle: &Handle, id: &str) -> Result<Comment> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {COMMENT_FIELDS} FROM type::record('blog_comment', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Comment> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

/// Set a comment's status. A visitor still sees only an approved one.
pub async fn moderate(handle: &Handle, id: &str, version: i64, status: &str) -> Result<Comment> {
    let status = status_of(status)?;
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('blog_comment', $id)
             SET status = $status, version = version + 1
             WHERE version = $version
             RETURN {COMMENT_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("status", status))
        .await
        .map_err(translate)?;
    let rows: Vec<Comment> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

/// Keep a comment on a published post. It starts pending.
pub async fn leave_comment(
    handle: &Handle,
    blog_slug: &str,
    post_slug: &str,
    author: &str,
    body: &str,
) -> Result<Comment> {
    let Some(article) = article(handle, blog_slug, post_slug).await? else {
        return Err(AppError::not_found("website.not_found"));
    };
    let author = limited(author, "author", 200)?;
    let body = limited(body, "body", 4_000)?;
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('blog_comment', $id) SET
                 post = type::record('blog_post', $post),
                 author = $author,
                 body = $body,
                 status = 'pending'",
        )
        .bind(("id", id.clone()))
        .bind(("post", article.post.id))
        .bind(("author", author))
        .bind(("body", body))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    comment(handle, &id).await
}

/// Comments still waiting, for the person who moderates them.
pub async fn awaiting(handle: &Handle, post_id: &str) -> Result<Vec<Comment>> {
    comments_where(handle, post_id, "pending").await
}

/// Blogs a visitor may open, in address order.
pub async fn blogs(handle: &Handle) -> Result<Vec<Blog>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BLOG_FIELDS} FROM blog WHERE archived = false ORDER BY slug"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One blog and the posts a visitor may read. A missing blog is none.
pub async fn column(handle: &Handle, slug: &str) -> Result<Option<(Blog, Vec<Post>)>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BLOG_FIELDS} FROM blog
             WHERE slug_key = fn::fold_key($slug) AND archived = false
             LIMIT 1"
        ))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let blogs: Vec<Blog> = response.take(0).map_err(AppError::from)?;
    let Some(blog) = blogs.into_iter().next() else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {POST_FIELDS} FROM blog_post
             WHERE blog = type::record('blog', $blog) AND {WHEN_PUBLIC}
             ORDER BY published_at DESC"
        ))
        .bind(("blog", blog.id.clone()))
        .await
        .map_err(AppError::from)?;
    let posts: Vec<Post> = response.take(0).map_err(AppError::from)?;
    Ok(Some((blog, posts.into_iter().map(finish).collect())))
}

/// One published post, its tags, and the comments a visitor may read.
pub async fn article(handle: &Handle, blog_slug: &str, slug: &str) -> Result<Option<Article>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {POST_FIELDS} FROM blog_post
             WHERE blog.slug_key = fn::fold_key($blog) AND slug_key = fn::fold_key($slug)
               AND {WHEN_PUBLIC}
             ORDER BY id LIMIT 1"
        ))
        .bind(("blog", blog_slug.to_string()))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let posts: Vec<Post> = response.take(0).map_err(AppError::from)?;
    let Some(post) = posts.into_iter().next().map(finish) else {
        return Ok(None);
    };
    let tags = tag_names(handle, &post.id).await?;
    let comments = comments_where(handle, &post.id, "approved").await?;
    Ok(Some(Article {
        post,
        tags,
        comments,
    }))
}

/// `/blog`, each blog, its feeds, and each published post.
pub async fn public_paths(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE slug FROM blog WHERE archived = false ORDER BY slug")
        .await
        .map_err(AppError::from)?;
    let blogs: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT blog.slug AS blog_slug, slug FROM blog_post
             WHERE {WHEN_PUBLIC}
             ORDER BY slug"
        ))
        .await
        .map_err(AppError::from)?;
    let posts: Vec<PostPath> = response.take(0).map_err(AppError::from)?;
    let mut paths = vec!["/blog".to_string()];
    for slug in blogs {
        paths.push(format!("/blog/{slug}"));
        paths.push(format!("/blog/{slug}/feed"));
        paths.push(format!("/blog/{slug}/atom"));
    }
    for post in posts {
        paths.push(format!("/blog/{}/{}", post.blog_slug, post.slug));
    }
    Ok(paths)
}

/// RSS 2.0 for one blog. Only published posts are items.
pub fn rss(blog: &Blog, posts: &[Post]) -> String {
    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">\n<channel>\n",
    );
    body.push_str("<title>");
    body.push_str(&xml(&blog.name));
    body.push_str("</title>\n<link>");
    body.push_str(&xml(&format!("/blog/{}", blog.slug)));
    body.push_str("</link>\n<description>");
    body.push_str(&xml(blog.description.as_deref().unwrap_or("")));
    body.push_str("</description>\n");
    for post in posts {
        body.push_str("<item><title>");
        body.push_str(&xml(&post.title));
        body.push_str("</title><link>");
        body.push_str(&xml(&format!("/blog/{}/{}", blog.slug, post.slug)));
        body.push_str("</link>");
        if let Some(at) = post.published_at.as_deref() {
            body.push_str("<pubDate>");
            body.push_str(&xml(&rss_date(at)));
            body.push_str("</pubDate>");
        }
        body.push_str("<description>");
        body.push_str(&xml(&ammonia::clean(&post.body)));
        body.push_str("</description></item>\n");
    }
    body.push_str("</channel>\n</rss>\n");
    body
}

/// Atom for one blog. Only published posts are entries.
pub fn atom(blog: &Blog, posts: &[Post]) -> String {
    let updated = posts
        .first()
        .and_then(|post| post.published_at.as_deref())
        .unwrap_or(blog.updated_at.as_str());
    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">\n",
    );
    body.push_str("<title>");
    body.push_str(&xml(&blog.name));
    body.push_str("</title>\n<link href=\"");
    body.push_str(&xml(&format!("/blog/{}", blog.slug)));
    body.push_str("\"/>\n<updated>");
    body.push_str(&xml(updated));
    body.push_str("</updated>\n<id>");
    body.push_str(&xml(&format!("/blog/{}", blog.slug)));
    body.push_str("</id>\n");
    for post in posts {
        let href = format!("/blog/{}/{}", blog.slug, post.slug);
        body.push_str("<entry><title>");
        body.push_str(&xml(&post.title));
        body.push_str("</title><link href=\"");
        body.push_str(&xml(&href));
        body.push_str("\"/><id>");
        body.push_str(&xml(&href));
        body.push_str("</id>");
        if let Some(at) = post.published_at.as_deref() {
            body.push_str("<published>");
            body.push_str(&xml(at));
            body.push_str("</published><updated>");
            body.push_str(&xml(at));
            body.push_str("</updated>");
        }
        body.push_str("<summary>");
        body.push_str(&xml(&ammonia::clean(&post.body)));
        body.push_str("</summary></entry>\n");
    }
    body.push_str("</feed>\n");
    body
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PostPath {
    blog_slug: String,
    slug: String,
}

async fn comments_where(handle: &Handle, post_id: &str, status: &str) -> Result<Vec<Comment>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {COMMENT_FIELDS} FROM blog_comment
             WHERE post = type::record('blog_post', $post) AND status = $status
             ORDER BY created_at"
        ))
        .bind(("post", post_id.to_string()))
        .bind(("status", status.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn tag_names(handle: &Handle, post_id: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE tag.name FROM blog_tagging
             WHERE post = type::record('blog_post', $post) AND tag.archived = false
             ORDER BY tag.name",
        )
        .bind(("post", post_id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn replace_tags(handle: &Handle, post_id: &str, tags: &[String]) -> Result<()> {
    handle
        .conn()
        .query("DELETE blog_tagging WHERE post = type::record('blog_post', $post)")
        .bind(("post", post_id.to_string()))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    for tag in tags {
        handle
            .conn()
            .query(
                "CREATE blog_tagging SET
                     post = type::record('blog_post', $post),
                     tag = type::record('blog_tag', $tag)",
            )
            .bind(("post", post_id.to_string()))
            .bind(("tag", tag.clone()))
            .await
            .map_err(translate)?
            .check()
            .map_err(translate)?;
    }
    Ok(())
}

async fn live_blog(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('blog', $id) WHERE archived = false")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("website.no_such_blog").on_field("blog"))
}

async fn live_tags(handle: &Handle, tags: &[String]) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for tag in tags {
        let id = tag.trim();
        if id.is_empty() {
            continue;
        }
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM type::record('blog_tag', $id)
                 WHERE archived = false",
            )
            .bind(("id", id.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        let Some(found) = found.into_iter().next() else {
            return Err(AppError::new("website.no_such_tag").on_field("tags"));
        };
        if !ids.contains(&found) {
            ids.push(found);
        }
    }
    Ok(ids)
}

fn limited(raw: &str, field: &str, max: usize) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field(field));
    }
    if text.chars().count() > max {
        return Err(AppError::new("website.too_long").on_field(field));
    }
    Ok(text)
}

fn optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let text = text.trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    })
}

fn address(raw: &str) -> Result<String> {
    let slug = raw.trim().to_ascii_lowercase();
    let ok = !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(slug)
    } else {
        Err(AppError::new("website.bad_slug").on_field("slug"))
    }
}

fn post_slug(raw: &str) -> Result<String> {
    let slug = address(raw)?;
    if slug == "feed" || slug == "atom" {
        Err(AppError::new("website.reserved_slug").on_field("slug"))
    } else {
        Ok(slug)
    }
}

fn instant(raw: &str) -> Result<String> {
    let text = raw.trim();
    let bytes = text.as_bytes();
    let shape = bytes.len() >= 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | 'T' | ':' | '.' | 'Z' | '+'));
    if shape {
        Ok(text.to_string())
    } else {
        Err(AppError::new("website.bad_date").on_field("published_at"))
    }
}

fn clean_body(raw: &str) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field("body"));
    }
    if text.chars().count() > 100_000 {
        return Err(AppError::new("website.too_long").on_field("body"));
    }
    let clean = ammonia::clean(text);
    if clean.trim().is_empty() {
        return Err(AppError::new("website.blank").on_field("body"));
    }
    Ok(clean)
}

fn status_of(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if matches!(text.as_str(), "pending" | "approved" | "rejected") {
        Ok(text)
    } else {
        Err(AppError::new("website.bad_status").on_field("status"))
    }
}

/// `type::string` of an empty datetime is `""` or `NONE`, not an absent value.
fn finish(mut post: Post) -> Post {
    let blank = match post.published_at.as_deref() {
        None => true,
        Some(text) => {
            let text = text.trim();
            text.is_empty() || text.eq_ignore_ascii_case("none")
        }
    };
    if blank {
        post.published_at = None;
    }
    post
}

fn stale(id: &str) -> AppError {
    AppError::new("website.stale")
        .with("id", id)
        .on_field("version")
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `2020-01-02T03:04:05Z` becomes an RSS date. Anything else is left escaped.
fn rss_date(iso: &str) -> String {
    let Some(year) = iso.get(0..4) else {
        return iso.to_string();
    };
    let month = match iso.get(5..7) {
        Some("01") => "Jan",
        Some("02") => "Feb",
        Some("03") => "Mar",
        Some("04") => "Apr",
        Some("05") => "May",
        Some("06") => "Jun",
        Some("07") => "Jul",
        Some("08") => "Aug",
        Some("09") => "Sep",
        Some("10") => "Oct",
        Some("11") => "Nov",
        Some("12") => "Dec",
        _ => return iso.to_string(),
    };
    let Some(day) = iso.get(8..10) else {
        return iso.to_string();
    };
    let Some(time) = iso.get(11..19) else {
        return iso.to_string();
    };
    if year.chars().all(|c| c.is_ascii_digit()) && day.chars().all(|c| c.is_ascii_digit()) {
        format!("{day} {month} {year} {time} GMT")
    } else {
        iso.to_string()
    }
}

fn translate(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate" {
        let index = mapped.params.get("index").map(String::as_str);
        if matches!(
            index,
            Some("blog_slug" | "blog_tag_slug" | "blog_post_address")
        ) {
            return AppError::conflict("website.address_taken").on_field("slug");
        }
    }
    mapped
}
