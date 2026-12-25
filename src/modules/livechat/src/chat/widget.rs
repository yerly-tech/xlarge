/// One word of this module's dictionary, for the plain HTML the site draws.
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

/// The site button. The label is this module's word for the reader's language,
/// written as a JavaScript string so a quote in the word cannot leave the script.
pub fn widget_script(language: &str) -> String {
    let label = js_string(&word(language, "livechat.page.button"));
    format!(
        "(function () {{\n\
  if (window.__xlargeChat) {{ return; }}\n\
  window.__xlargeChat = true;\n\
  if (document.body.hasAttribute('data-livechat')) {{ return; }}\n\
  var a = document.createElement('a');\n\
  a.href = '/chat';\n\
  a.textContent = {label};\n\
  a.setAttribute('style', 'position:fixed;right:16px;bottom:16px;z-index:9999;' +\n\
    'padding:12px 18px;border-radius:999px;background:#1d4ed8;color:#fff;' +\n\
    'font:16px/1.2 system-ui,sans-serif;text-decoration:none;box-shadow:0 4px 16px #0003');\n\
  document.body.appendChild(a);\n\
}})();\n"
    )
}

fn js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003c"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}
