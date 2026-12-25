//! What the public site may show (spec 179): published pages, the sitemap,
//! robots.txt, a redirect, and the JSON a headless client reads. An
//! unpublished or archived page is absent.

use serde::Serialize;
use serde_json::Value;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Block, LangHref, MenuItem, Page, Redirect};

/// A published page and the blocks a visitor is shown, with the site's theme.
pub struct Shown {
    pub theme: String,
    pub page: Page,
    pub blocks: Vec<Block>,
}

/// The public path of a slug. The empty slug is the home page.
pub fn path_of(slug: &str) -> String {
    if slug.is_empty() {
        "/".to_string()
    } else {
        format!("/{slug}")
    }
}

/// The languages a site addresses its pages in (spec 179): the platform's
/// shipped ones, from its registry (spec 210). The bare path stays readable,
/// and every published path is also named under these prefixes.
pub const LANGUAGES: [&str; xlarge_platform::i18n::LANGUAGES.len()] =
    xlarge_platform::i18n::LANGUAGES;

/// The language a path names, when it begins `/en`, `/tr` or `/de`, and the
/// path without that prefix. `/en` is the home page.
pub fn language_of(path: &str) -> Option<(&'static str, String)> {
    let rest = path.strip_prefix('/')?;
    let (first, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let language = LANGUAGES.iter().find(|lang| **lang == first)?;
    let inner = if tail.is_empty() {
        "/".to_string()
    } else {
        format!("/{tail}")
    };
    Some((*language, inner))
}

/// The public path of a page in one of the three languages. The empty slug,
/// the home page, is `/{language}`.
pub fn language_path(language: &str, slug: &str) -> String {
    if slug.is_empty() {
        format!("/{language}")
    } else {
        format!("/{language}/{slug}")
    }
}

fn prefixed(paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for path in paths {
        for language in LANGUAGES {
            let mut one = format!("/{language}");
            if *path != "/" {
                one.push_str(path);
            }
            out.push(one);
        }
    }
    out
}

/// Slugs of pages a stranger may read, as public paths, home first by slug,
/// and the same paths under the three language prefixes.
pub async fn paths(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT slug, noindex ?? false AS noindex FROM page
             WHERE published = true AND archived = false
             ORDER BY slug",
        )
        .await
        .map_err(AppError::from)?;
    use surrealdb::types::SurrealValue;
    #[derive(serde::Deserialize, SurrealValue)]
    struct SlugRow {
        slug: String,
        noindex: bool,
    }
    let rows: Vec<SlugRow> = response.take(0).map_err(AppError::from)?;
    let slugs: Vec<String> = rows
        .into_iter()
        .filter(|row| !row.noindex)
        .map(|row| row.slug)
        .collect();
    let mut paths: Vec<String> = slugs.iter().map(|slug| path_of(slug)).collect();
    paths.extend(crate::shop::public_paths(handle).await?);
    paths.extend(crate::blog::public_paths(handle).await?);
    paths.extend(crate::forum::public_paths(handle).await?);
    paths.extend(crate::jobs::public_paths(handle).await?);
    paths.extend(crate::showcase::public_paths(handle).await?);
    let mut both = paths.clone();
    both.extend(prefixed(&paths));
    Ok(both)
}

/// `sitemap.xml` for these paths. A path that is not here is not published.
pub fn sitemap(paths: &[String]) -> String {
    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for path in paths {
        body.push_str("  <url><loc>");
        body.push_str(&xml(path));
        body.push_str("</loc></url>\n");
    }
    body.push_str("</urlset>\n");
    body
}

/// `robots.txt` naming the same paths, and the sitemap.
pub fn robots(paths: &[String]) -> String {
    let mut body = String::from("User-agent: *\n");
    for path in paths {
        body.push_str("Allow: ");
        body.push_str(path);
        body.push('\n');
    }
    body.push_str("\nSitemap: /sitemap.xml\n");
    body
}

/// `robots.txt` that also names the pages left out of the index.
pub fn robots_ruled(allow: &[String], deny: &[String]) -> String {
    let mut body = String::from("User-agent: *\n");
    for path in allow {
        body.push_str("Allow: ");
        body.push_str(path);
        body.push('\n');
    }
    for path in deny {
        body.push_str("Disallow: ");
        body.push_str(path);
        body.push('\n');
    }
    body.push_str("\nSitemap: /sitemap.xml\n");
    body
}

/// Published pages a search engine is asked to skip, with their language prefixes.
pub async fn quiet_paths(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE slug FROM page
             WHERE published = true AND archived = false AND noindex = true
             ORDER BY slug",
        )
        .await
        .map_err(AppError::from)?;
    let slugs: Vec<String> = response.take(0).map_err(AppError::from)?;
    let paths: Vec<String> = slugs.iter().map(|slug| path_of(slug)).collect();
    let mut both = paths.clone();
    both.extend(prefixed(&paths));
    Ok(both)
}

/// The published page at this path, when there is one. `/` is the empty slug.
/// Anything that is not a single published address is absent.
pub async fn shown(handle: &Handle, path: &str) -> Result<Option<Shown>> {
    let path = language_of(path)
        .map(|(_, inner)| inner)
        .unwrap_or_else(|| path.to_string());
    let Some(slug) = slug_of(&path) else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, slug, title, description, canonical, hreflang, \
             published, noindex ?? false AS noindex, archived, version
             FROM page
             WHERE slug = $slug AND published = true AND archived = false
             ORDER BY id LIMIT 1",
        )
        .bind(("slug", slug))
        .await
        .map_err(AppError::from)?;
    let pages: Vec<Page> = response.take(0).map_err(AppError::from)?;
    let Some(page) = pages.into_iter().next() else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position, kind, body FROM block
             WHERE page = type::record('page', $page)
             ORDER BY position",
        )
        .bind(("page", page.id.clone()))
        .await
        .map_err(AppError::from)?;
    let blocks: Vec<Block> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE theme FROM type::record('site', 'site') WHERE archived = false")
        .await
        .map_err(AppError::from)?;
    let themes: Vec<String> = response.take(0).map_err(AppError::from)?;
    let theme = themes
        .into_iter()
        .next()
        .unwrap_or_else(|| "default".into());
    Ok(Some(Shown {
        theme,
        page,
        blocks,
    }))
}

/// One published page, as the read API names it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicPage {
    pub slug: String,
    pub path: String,
    pub title: String,
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub hreflang: Option<Vec<LangHref>>,
}

/// One block of a published page. Rich text is cleaned again here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicBlock {
    pub position: i64,
    pub kind: String,
    pub body: Value,
}

/// A published page and the blocks a headless client may draw.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicReading {
    #[serde(flatten)]
    pub page: PublicPage,
    pub blocks: Vec<PublicBlock>,
}

/// Published pages and the menu. A draft is not in `pages`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicSite {
    pub pages: Vec<PublicPage>,
    pub menu: Vec<MenuItem>,
}

/// The pages and the menu a stranger may read.
pub async fn site(handle: &Handle) -> Result<PublicSite> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, slug, title, description, canonical, hreflang, \
             published, noindex ?? false AS noindex, archived, version
             FROM page
             WHERE published = true AND archived = false AND (noindex = false OR noindex = NONE)
             ORDER BY slug",
        )
        .await
        .map_err(AppError::from)?;
    let pages: Vec<Page> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT label, path, new_window ?? false AS new_window, mega ?? false AS mega \
             FROM menu ORDER BY position",
        )
        .await
        .map_err(AppError::from)?;
    let menu: Vec<MenuItem> = response.take(0).map_err(AppError::from)?;
    Ok(PublicSite {
        pages: pages.iter().map(public_page).collect(),
        menu,
    })
}

/// The published page at this path, as JSON. A draft is absent.
pub async fn reading(handle: &Handle, path: &str) -> Result<Option<PublicReading>> {
    let Some(shown) = shown(handle, path).await? else {
        return Ok(None);
    };
    Ok(Some(PublicReading {
        page: public_page(&shown.page),
        blocks: shown.blocks.iter().map(public_block).collect(),
    }))
}

fn public_page(page: &Page) -> PublicPage {
    PublicPage {
        slug: page.slug.clone(),
        path: path_of(&page.slug),
        title: page.title.clone(),
        description: page.description.clone(),
        canonical: page.canonical.clone(),
        hreflang: page.hreflang.clone(),
    }
}

fn public_block(block: &Block) -> PublicBlock {
    PublicBlock {
        position: block.position,
        kind: block.kind.clone(),
        body: public_body(&block.kind, &block.body),
    }
}

/// The body as the read API sends it. Rich text is cleaned again, so a row
/// written another way cannot put a script in the JSON.
pub fn public_body(kind: &str, body: &Value) -> Value {
    if kind != "richText" {
        return body.clone();
    }
    let Some(html) = body.get("html").and_then(Value::as_str) else {
        return body.clone();
    };
    let mut cleaned = body.clone();
    if let Some(object) = cleaned.as_object_mut() {
        object.insert("html".to_string(), Value::String(ammonia::clean(html)));
    }
    cleaned
}

/// `/` is the home page. One lowercase segment is a page. Anything else is not.
fn slug_of(path: &str) -> Option<String> {
    if path == "/" {
        return Some(String::new());
    }
    let slug = path.strip_prefix('/')?;
    if slug.is_empty() || slug.contains('/') {
        return None;
    }
    let ok = !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok { Some(slug.to_string()) } else { None }
}

/// Whether a bare path names a published page, so the site can move a reader
/// to its language-prefixed address (spec 179). The home page stays at `/`.
pub async fn is_page(handle: &Handle, path: &str) -> Result<bool> {
    if path == "/" || language_of(path).is_some() {
        return Ok(false);
    }
    Ok(shown(handle, path).await?.is_some())
}

/// Where a request path moves, when a redirect says so.
pub async fn redirect_of(handle: &Handle, path: &str) -> Result<Option<Redirect>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT from_path, to_path, permanent, status ?? 301 AS status FROM redirect
             WHERE from_path = $path
             LIMIT 1",
        )
        .bind(("path", path.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Redirect> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
