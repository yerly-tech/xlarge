//! The pieces every drawn page shares: the theme CSS, the frame, the words.

use maud::{DOCTYPE, Markup, PreEscaped, html};
use serde_json::Value;

use crate::tender::Tender;

/// The face every theme names. The file is the web client's own Inter, served
/// by the site host. A reader whose browser has not fetched it yet still has
/// a face: the stack falls back to the letters already on the machine.
pub(super) const FACE: &str = "@font-face{font-family:\"Site\";src:url(/fonts/site.woff2) format(\"woff2\");font-display:swap}";

pub(super) const BASE: &str = "body{margin:0;color:var(--ink);background:var(--paper);font-family:var(--font);line-height:1.5}a{color:var(--accent)}img{max-width:100%;height:auto}main{max-width:40rem;margin:0 auto;padding:1.5rem}ul.cards{list-style:none;padding:0}ul.cards.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(12rem,1fr));gap:1rem}nav.arrange{display:flex;flex-wrap:wrap;gap:.75rem}";

/// The comparison table. On a phone the columns stack, and each cell repeats
/// its row name because the row header is no longer beside it (spec 187).
pub(super) const COMPARE: &str = "table.compare{border-collapse:collapse;width:100%}table.compare th,table.compare td{border:1px solid var(--ink);padding:.5rem;text-align:start;vertical-align:top}.compare-label{display:none}@media (max-width:40rem){table.compare,table.compare thead,table.compare tbody,table.compare tr,table.compare th,table.compare td{display:block;width:auto}.compare-label{display:block;font-weight:700}}";

const DEFAULT: &str = ":root{--ink:#1c1917;--paper:#fafaf9;--accent:#0f766e;--font:\"Site\",ui-sans-serif,system-ui,sans-serif}";
const PAPER: &str = ":root{--ink:#3f2e22;--paper:#f4efe6;--accent:#9a3412;--font:\"Site\",ui-sans-serif,system-ui,sans-serif}";
const NIGHT: &str = ":root{--ink:#f5f5f4;--paper:#111827;--accent:#5eead4;--font:\"Site\",ui-sans-serif,system-ui,sans-serif}";

pub(super) fn theme_name(theme: &str) -> &'static str {
    match theme {
        "paper" => "paper",
        "night" => "night",
        _ => "default",
    }
}

pub(super) fn theme_vars(theme: &str) -> &'static str {
    match theme {
        "paper" => PAPER,
        "night" => NIGHT,
        _ => DEFAULT,
    }
}

pub(super) fn level_of(body: &Value) -> i64 {
    let Some(level) = body.get("level").and_then(Value::as_i64) else {
        return 2;
    };
    if (1..=3).contains(&level) { level } else { 2 }
}

/// An address the page may request: http, https, or a path on this site.
pub(super) fn image_src(raw: &str) -> Option<&str> {
    let src = raw.trim();
    if src.starts_with("https://") || src.starts_with("http://") {
        return Some(src);
    }
    if src.starts_with('/') && !src.starts_with("//") {
        return Some(src);
    }
    None
}

pub(super) fn text_of<'a>(body: &'a Value, key: &str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn frame(
    theme: &str,
    language: &str,
    title: &str,
    description: Option<&str>,
    canonical: Option<&str>,
    inner: Markup,
) -> String {
    let theme = theme_name(theme);
    let css = format!("{}{}{}", FACE, theme_vars(theme), BASE);
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    html! {
        (DOCTYPE)
        html lang=(language) data-theme=(theme) {
            head {
                meta charset="utf-8";
                title { (title) }
                @if let Some(description) = description {
                    meta name="description" content=(description);
                }
                @if let Some(canonical) = canonical.and_then(image_src) {
                    link rel="canonical" href=(canonical);
                }
                style { (PreEscaped(css)) }
            }
            body {
                main { (inner) }
            }
        }
    }
    .into_string()
}

pub(super) fn base_line(
    language: &str,
    unit: Option<&crate::model::BaseUnit>,
    tender: &Tender,
) -> Markup {
    html! {
        @if let Some(unit) = unit {
            p {
                span { (tender.text(unit.kurus)) }
                " "
                span { (per_word(language, &unit.per)) }
            }
        }
    }
}

pub(super) fn per_word(language: &str, per: &str) -> String {
    let code = match per {
        "kg" => "website.shop.per_kg",
        "l" => "website.shop.per_litre",
        "piece" => "website.shop.per_piece",
        _ => return String::new(),
    };
    word(language, code)
}

/// Whole kuruş as lira. 1500 is `15.00 TRY`.
pub fn lira(kurus: i64) -> String {
    Tender::lira().text(kurus)
}

pub fn word(language: &str, code: &str) -> String {
    let text = crate::dictionary(language);
    let needle = format!("\"{code}\"");
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix(&needle) else {
            continue;
        };
        let rest = rest.trim().trim_start_matches('=').trim();
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let rest = rest.strip_suffix('"').unwrap_or(rest);
        return rest.to_string();
    }
    code.to_string()
}
