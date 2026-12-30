//! The public site's own choices (spec 197). A cookie bar, a favicon, head
//! and footer markup an admin wrote, redirects, and the pages a visitor
//! opened. Nothing here calls a third party, and an admin cannot put a
//! tracker in the head or the footer.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Listing, Page as PageQuery};

use crate::model::{MenuItem, Redirect};

const CODES: [i64; 4] = [301, 302, 404, 308];

/// Markup an admin may put in the head or the footer.
///
/// The tags and attributes are an allowlist. A character reference is decoded
/// before a name or a value is judged, so `o&#110;error` is still `onerror`.
/// A picture or a link is a path on this site: `//host` is an outside address
/// the same way `https://` is. Anything else is refused.
pub fn safe_snippet(raw: &str) -> Result<Option<String>> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > 4000 {
        return Err(snippet_refused());
    }
    parse_snippet(text)?;
    Ok(Some(text.to_string()))
}

const SNIPPET_TAGS: &[&str] = &[
    "a", "b", "br", "code", "div", "em", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img",
    "li", "meta", "ol", "p", "small", "span", "strong", "sub", "sup", "ul",
];

fn snippet_refused() -> AppError {
    AppError::new("website.bad_code").on_field("code")
}

fn parse_snippet(text: &str) -> Result<()> {
    let mut i = 0;
    let mut decoded = String::new();
    while i < text.len() {
        if text[i..].starts_with('<') {
            i += 1;
            parse_tag(text, &mut i, &mut decoded)?;
        } else if text[i..].starts_with('&') {
            decoded.push(pull_entity(text, &mut i)?);
        } else {
            decoded.push(raw_char(text, &mut i)?);
        }
    }
    if outside_address(&decoded) {
        return Err(snippet_refused());
    }
    Ok(())
}

fn parse_tag(text: &str, i: &mut usize, decoded: &mut String) -> Result<()> {
    if *i < text.len() && (text[*i..].starts_with('!') || text[*i..].starts_with('?')) {
        return Err(snippet_refused());
    }
    let closing = take(text, i, '/');
    let name = read_ident(text, i)?.to_ascii_lowercase();
    if !SNIPPET_TAGS.contains(&name.as_str()) {
        return Err(snippet_refused());
    }
    if closing {
        skip_ws(text, i);
        if !take(text, i, '>') {
            return Err(snippet_refused());
        }
        return Ok(());
    }
    loop {
        skip_ws(text, i);
        if take(text, i, '>') {
            return Ok(());
        }
        if take(text, i, '/') {
            skip_ws(text, i);
            if take(text, i, '>') {
                return Ok(());
            }
            return Err(snippet_refused());
        }
        let attr = read_ident(text, i)?.to_ascii_lowercase();
        if attr.starts_with("on") || !attr_allowed(&name, &attr) {
            return Err(snippet_refused());
        }
        skip_ws(text, i);
        let value = if take(text, i, '=') {
            skip_ws(text, i);
            read_value(text, i)?
        } else {
            String::new()
        };
        if outside_address(&value)
            || (matches!(attr.as_str(), "href" | "src") && !local_url(&value))
        {
            return Err(snippet_refused());
        }
        decoded.push_str(&value);
    }
}

fn attr_allowed(tag: &str, name: &str) -> bool {
    if matches!(name, "class" | "id" | "lang" | "title") {
        return true;
    }
    matches!(
        (tag, name),
        ("a", "href")
            | ("img", "alt" | "height" | "src" | "width")
            | ("meta", "charset" | "content" | "name")
    )
}

/// A path, a fragment or a query on this site. A scheme, a protocol-relative
/// address and a `..` segment are outside.
fn local_url(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && !value.starts_with("//")
        && !value.contains('\\')
        && !value.contains("..")
        && !value.contains(':')
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

fn outside_address(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("javascript:")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("data:")
        || lower.contains("vbscript:")
}

fn read_ident(text: &str, i: &mut usize) -> Result<String> {
    let mut name = String::new();
    loop {
        if *i >= text.len() {
            break;
        }
        let ch = if text[*i..].starts_with('&') {
            pull_entity(text, i)?
        } else {
            let ch = text[*i..].chars().next().unwrap_or('\0');
            if !ident_char(ch) {
                break;
            }
            *i += ch.len_utf8();
            ch
        };
        if !ident_char(ch) {
            return Err(snippet_refused());
        }
        name.push(ch);
    }
    if name.is_empty() {
        return Err(snippet_refused());
    }
    Ok(name)
}

fn ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ':'
}

fn read_value(text: &str, i: &mut usize) -> Result<String> {
    if *i >= text.len() {
        return Err(snippet_refused());
    }
    let quoted = if text[*i..].starts_with('"') || text[*i..].starts_with('\'') {
        let quote = text[*i..].chars().next().unwrap_or('"');
        *i += quote.len_utf8();
        Some(quote)
    } else {
        None
    };
    let mut value = String::new();
    loop {
        if *i >= text.len() {
            if quoted.is_some() {
                return Err(snippet_refused());
            }
            break;
        }
        if text[*i..].starts_with('&') {
            value.push(pull_entity(text, i)?);
            continue;
        }
        let ch = text[*i..].chars().next().unwrap_or('\0');
        if quoted.is_some_and(|quote| ch == quote) {
            *i += ch.len_utf8();
            break;
        }
        if quoted.is_none() && (ch.is_whitespace() || ch == '>' || ch == '/') {
            break;
        }
        value.push(raw_char(text, i)?);
    }
    Ok(value)
}

fn pull_entity(text: &str, i: &mut usize) -> Result<char> {
    let rest = text.get(*i + 1..).ok_or_else(snippet_refused)?;
    let end = rest.find(';').ok_or_else(snippet_refused)?;
    if end == 0 || end > 16 {
        return Err(snippet_refused());
    }
    let body = &rest[..end];
    let ch = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).map_err(|_| snippet_refused())?;
        char::from_u32(code).ok_or_else(snippet_refused)?
    } else if let Some(dec) = body.strip_prefix('#') {
        let code = dec.parse::<u32>().map_err(|_| snippet_refused())?;
        char::from_u32(code).ok_or_else(snippet_refused)?
    } else {
        match body {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{00a0}',
            _ => return Err(snippet_refused()),
        }
    };
    if ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t' {
        return Err(snippet_refused());
    }
    *i += end + 2;
    Ok(ch)
}

fn raw_char(text: &str, i: &mut usize) -> Result<char> {
    let ch = text[*i..].chars().next().ok_or_else(snippet_refused)?;
    if ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t' {
        return Err(snippet_refused());
    }
    *i += ch.len_utf8();
    Ok(ch)
}

fn skip_ws(text: &str, i: &mut usize) {
    while *i < text.len() {
        let ch = text[*i..].chars().next().unwrap_or('\0');
        if ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' {
            *i += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn take(text: &str, i: &mut usize, want: char) -> bool {
    if *i < text.len() && text[*i..].starts_with(want) {
        *i += want.len_utf8();
        true
    } else {
        false
    }
}

/// A favicon is a path on this site. An outside address is refused.
pub fn favicon_path(raw: &str) -> Result<Option<String>> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let ok = text.len() > 1
        && text.len() <= 200
        && text.starts_with('/')
        && !text.contains("..")
        && !text.contains(' ')
        && !text.contains('\\');
    if ok {
        Ok(Some(text.to_string()))
    } else {
        Err(AppError::new("website.bad_favicon").on_field("favicon"))
    }
}

/// 301, 302, 404 or 308. Zero means the permanent flag decides.
pub fn redirect_status(status: i64, permanent: bool) -> Result<i64> {
    if status == 0 {
        return Ok(if permanent { 301 } else { 302 });
    }
    if CODES.contains(&status) {
        Ok(status)
    } else {
        Err(AppError::new("website.bad_redirect").on_field("status"))
    }
}

pub fn status_is_permanent(status: i64) -> bool {
    matches!(status, 301 | 308)
}

fn status_value<'de, D>(deserializer: D) -> std::result::Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("status")),
        serde_json::Value::String(text) if text.trim().is_empty() => Ok(0),
        serde_json::Value::String(text) => text.trim().parse().map_err(serde::de::Error::custom),
        serde_json::Value::Null => Ok(0),
        _ => Err(serde::de::Error::custom("status")),
    }
}

/// The four checkout pages, in order. Each one is its own address.
pub const CHECKOUT_STEPS: [&str; 4] = ["address", "delivery", "payment", "review"];

pub fn checkout_step(name: &str) -> Option<&'static str> {
    CHECKOUT_STEPS.into_iter().find(|step| *step == name)
}

pub fn checkout_next(name: &str) -> &'static str {
    match name {
        "address" => "delivery",
        "delivery" => "payment",
        "payment" | "review" => "review",
        _ => "address",
    }
}

/// What the public page may add around the blocks. Empty means the page
/// HTML is the one it already was.
pub struct SiteChrome<'a> {
    pub favicon: Option<&'a str>,
    pub head: Option<&'a str>,
    pub footer: Option<&'a str>,
    pub cookies: bool,
    pub menu: &'a [MenuItem],
}

#[derive(Debug, Clone, Default)]
pub struct ChromeBits {
    pub favicon: Option<String>,
    pub head: Option<String>,
    pub footer: Option<String>,
    pub cookies: bool,
    pub menu: Vec<MenuItem>,
}

/// The site's icon, head, footer, cookies bar and menu, for one page.
pub async fn chrome(handle: &Handle) -> Result<ChromeBits> {
    let mut response = handle
        .conn()
        .query(
            "SELECT cookies_bar ?? false AS cookies_bar, favicon ?? NONE AS favicon, \
             head_code ?? NONE AS head_code, footer_code ?? NONE AS footer_code \
             FROM type::record('site', 'site')",
        )
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        cookies_bar: bool,
        favicon: Option<String>,
        head_code: Option<String>,
        footer_code: Option<String>,
    }
    let row: Option<Row> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT label, path, new_window ?? false AS new_window, mega ?? false AS mega \
             FROM menu ORDER BY position",
        )
        .await
        .map_err(AppError::from)?;
    let menu: Vec<MenuItem> = response.take(0).map_err(AppError::from)?;
    let Some(row) = row else {
        return Ok(ChromeBits {
            menu,
            ..ChromeBits::default()
        });
    };
    Ok(ChromeBits {
        favicon: row.favicon.filter(|path| path.starts_with('/')),
        head: row
            .head_code
            .and_then(|code| safe_snippet(&code).ok().flatten()),
        footer: row
            .footer_code
            .and_then(|code| safe_snippet(&code).ok().flatten()),
        cookies: row.cookies_bar,
        menu,
    })
}

const VISIT_COOKIE: &str = "xl_visit=";

/// The visitor token this site set, when the request brought it back.
pub fn visit_token(cookie: &str) -> Option<String> {
    for part in cookie.split(';') {
        let part = part.trim();
        let Some(value) = part.strip_prefix(VISIT_COOKIE) else {
            continue;
        };
        let value = value.trim();
        if (16..=80).contains(&value.len())
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Some(value.to_string());
        }
    }
    None
}

/// A new first-party token, and the digest that is stored.
pub fn fresh_visit() -> (String, String) {
    xlarge_platform::identity::new_link_secret()
}

fn country_of(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.len() == 2 && text.chars().all(|c| c.is_ascii_uppercase()) {
        Some(text.to_string())
    } else {
        None
    }
}

/// Remember that this visitor opened this path. The token is stored as a
/// digest. The country is two letters when the request named one.
pub async fn note_visit(
    handle: &Handle,
    token: &str,
    path: &str,
    country: Option<&str>,
) -> Result<()> {
    let path = path.trim();
    if path.is_empty() || path.len() > 200 || !path.starts_with('/') {
        return Ok(());
    }
    let hash = xlarge_platform::identity::digest_of(token);
    let country = country_of(country);
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM site_visitor WHERE token_hash = $hash LIMIT 1")
        .bind(("hash", hash.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    let id = if let Some(id) = found.into_iter().next() {
        handle
            .conn()
            .query(
                "UPDATE type::record('site_visitor', $id) SET last_at = time::now(), \
                 country = IF $set_country THEN $country ELSE country END",
            )
            .bind(("id", id.clone()))
            .bind(("set_country", country.is_some()))
            .bind(("country", country.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        id
    } else {
        let id = xlarge_platform::ids::new_id();
        handle
            .conn()
            .query(
                "CREATE type::record('site_visitor', $id) SET token_hash = $hash, \
                 country = $country, last_at = time::now()",
            )
            .bind(("id", id.clone()))
            .bind(("hash", hash))
            .bind(("country", country))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        id
    };
    handle
        .conn()
        .query(
            "CREATE site_visitor_page SET visitor = type::record('site_visitor', $visitor), \
             path = $path",
        )
        .bind(("visitor", id))
        .bind(("path", path.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The visitor's cookie choice. Necessary stays on. Statistics and marketing
/// are recorded and still load nothing from outside.
pub async fn record_choice(
    handle: &Handle,
    token: &str,
    statistics: bool,
    marketing: bool,
) -> Result<()> {
    let hash = xlarge_platform::identity::digest_of(token);
    handle
        .conn()
        .query("DELETE cookie_choice WHERE token_hash = $hash")
        .bind(("hash", hash.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "CREATE cookie_choice SET token_hash = $hash, necessary = true, \
             statistics = $statistics, marketing = $marketing, chosen_at = time::now()",
        )
        .bind(("hash", hash))
        .bind(("statistics", statistics))
        .bind(("marketing", marketing))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CookieChoice {
    pub necessary: bool,
    pub statistics: bool,
    pub marketing: bool,
}

pub async fn choice_of(handle: &Handle, token: &str) -> Result<Option<CookieChoice>> {
    let hash = xlarge_platform::identity::digest_of(token);
    let mut response = handle
        .conn()
        .query(
            "SELECT necessary, statistics, marketing FROM cookie_choice \
             WHERE token_hash = $hash LIMIT 1",
        )
        .bind(("hash", hash))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CookieChoice> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RedirectRow {
    pub id: String,
    pub from_path: String,
    pub to_path: String,
    pub permanent: bool,
    pub code: i64,
}

/// The redirects, one page at a time, for the screen that manages them.
pub async fn list_redirects(handle: &Handle, page: &PageQuery) -> Result<Listing<RedirectRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, from_path, to_path, permanent, status AS code \
             FROM redirect ORDER BY from_path",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RedirectRow> = response.take(0).map_err(AppError::from)?;
    let query = page.searched();
    let rows = match query {
        Some(text) => {
            let folded = text.to_ascii_lowercase();
            rows.into_iter()
                .filter(|row| {
                    row.from_path.to_ascii_lowercase().contains(&folded)
                        || row.to_path.to_ascii_lowercase().contains(&folded)
                })
                .collect()
        }
        None => rows,
    };
    Ok(Listing::of_all(rows, page))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectInput {
    pub from_path: String,
    pub to_path: String,
    /// 301, 302, 404 or 308. The form sends this as `code`, a number or a word.
    #[serde(default, alias = "code", deserialize_with = "status_value")]
    pub status: i64,
    #[serde(default)]
    pub permanent: Option<bool>,
}

fn paths_ok(from_path: &str, to_path: &str) -> Result<()> {
    if from_path.starts_with('/') && to_path.starts_with('/') && !from_path.contains(' ') {
        Ok(())
    } else {
        Err(AppError::new("website.bad_path").on_field("path"))
    }
}

/// Add one redirect, or replace the one that already owns `from_path`.
pub async fn add_redirect(handle: &Handle, input: RedirectInput) -> Result<Redirect> {
    let from_path = input.from_path.trim().to_string();
    let to_path = input.to_path.trim().to_string();
    paths_ok(&from_path, &to_path)?;
    let permanent = input.permanent.unwrap_or(true);
    let status = redirect_status(input.status, permanent)?;
    let permanent = status_is_permanent(status);
    handle
        .conn()
        .query("DELETE redirect WHERE from_path = $from_path")
        .bind(("from_path", from_path.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "CREATE redirect SET from_path = $from_path, to_path = $to_path, \
             permanent = $permanent, status = $status",
        )
        .bind(("from_path", from_path.clone()))
        .bind(("to_path", to_path.clone()))
        .bind(("permanent", permanent))
        .bind(("status", status))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(Redirect {
        from_path,
        to_path,
        permanent,
        status,
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectDrop {
    // Keep the removal selection separate from the new path being typed.
    #[serde(alias = "removePath")]
    pub from_path: String,
}

pub async fn remove_redirect(handle: &Handle, drop: RedirectDrop) -> Result<()> {
    let from_path = drop.from_path.trim().to_string();
    if !from_path.starts_with('/') {
        return Err(AppError::new("website.bad_path").on_field("path"));
    }
    handle
        .conn()
        .query("DELETE redirect WHERE from_path = $from_path")
        .bind(("from_path", from_path))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct VisitorRow {
    pub id: String,
    pub country: Option<String>,
    /// The paths this visitor opened, oldest first, joined for the list.
    pub pages: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Seen {
    path: String,
}

/// Visitors and the pages they opened. The token stays a digest.
pub async fn list_visitors(handle: &Handle, page: &PageQuery) -> Result<Listing<VisitorRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, country ?? NONE AS country \
             FROM site_visitor ORDER BY last_at DESC",
        )
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Who {
        id: String,
        country: Option<String>,
    }
    let people: Vec<Who> = response.take(0).map_err(AppError::from)?;
    let mut rows = Vec::with_capacity(people.len());
    for person in people {
        let mut response = handle
            .conn()
            .query(
                "SELECT path FROM site_visitor_page \
                 WHERE visitor = type::record('site_visitor', $id) ORDER BY seen_at",
            )
            .bind(("id", person.id.clone()))
            .await
            .map_err(AppError::from)?;
        let seen: Vec<Seen> = response.take(0).map_err(AppError::from)?;
        let pages = seen
            .into_iter()
            .map(|row| row.path)
            .collect::<Vec<_>>()
            .join(", ");
        rows.push(VisitorRow {
            id: person.id,
            country: person.country,
            pages,
        });
    }
    let query = page.searched();
    let rows = match query {
        Some(text) => {
            let folded = text.to_ascii_lowercase();
            rows.into_iter()
                .filter(|row| row.pages.to_ascii_lowercase().contains(&folded))
                .collect()
        }
        None => rows,
    };
    Ok(Listing::of_all(rows, page))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraSave {
    pub key: String,
    #[serde(default)]
    pub on: bool,
}

/// Turn one extra checkout line on or off. The key is phone, company or note.
pub async fn set_extra(handle: &Handle, save: ExtraSave) -> Result<()> {
    let key = save.key.trim().to_string();
    if !matches!(key.as_str(), "phone" | "company" | "note") {
        return Err(AppError::new("website.bad_extra").on_field("key"));
    }
    handle
        .conn()
        .query("DELETE shop_extra_field WHERE key = $key")
        .bind(("key", key.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query("CREATE shop_extra_field SET key = $key, on = $on")
        .bind(("key", key))
        .bind(("on", save.on))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The extra lines checkout asks for, in a fixed order.
pub async fn asked_extras(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT key, on FROM shop_extra_field")
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        key: String,
        on: bool,
    }
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut on = Vec::new();
    for key in ["phone", "company", "note"] {
        if rows.iter().any(|row| row.key == key && row.on) {
            on.push(key.to_string());
        }
    }
    Ok(on)
}
