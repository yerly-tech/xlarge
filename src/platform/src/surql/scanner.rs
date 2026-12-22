/// The text with every string literal, quoted identifier and comment blanked
/// out, keeping its length, so that what is left is only what the engine would
/// read as code. A word inside `'quotes'` is data and must not trip a check.
pub fn code_only(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\'' | '"' | '`' => {
                let quote = c;
                out.push(' ');
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\\' {
                        out.push(' ');
                        i += 1;
                        if i < chars.len() {
                            out.push(' ');
                            i += 1;
                        }
                        continue;
                    }
                    if chars[i] == quote {
                        out.push(' ');
                        i += 1;
                        break;
                    }
                    out.push(' ');
                    i += 1;
                }
            }
            '⟨' => {
                while i < chars.len() && chars[i] != '⟩' {
                    out.push(' ');
                    i += 1;
                }
                if i < chars.len() {
                    out.push(' ');
                    i += 1;
                }
            }
            '-' if next == Some('-') => skip_line(&chars, &mut i, &mut out),
            '/' if next == Some('/') => skip_line(&chars, &mut i, &mut out),
            '#' => skip_line(&chars, &mut i, &mut out),
            '/' if next == Some('*') => {
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
                // The closing `*/`, when there is one.
                for _ in 0..2 {
                    if i < chars.len() {
                        out.push(' ');
                        i += 1;
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}

fn skip_line(chars: &[char], i: &mut usize, out: &mut String) {
    while *i < chars.len() && chars[*i] != '\n' {
        out.push(' ');
        *i += 1;
    }
}

/// The statements at the top level: split at semicolons that are outside any
/// literal and outside any `{ … }` block, so an event's body stays one piece.
pub fn statements(text: &str) -> Vec<String> {
    let code = code_only(text);
    let original: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut depth: i64 = 0;
    let mut start = 0;
    for (index, c) in code.chars().enumerate() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth <= 0 => {
                let piece: String = original[start..index].iter().collect();
                if !piece.trim().is_empty() {
                    result.push(piece.trim().to_string());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    let tail: String = original[start.min(original.len())..].iter().collect();
    if !tail.trim().is_empty() {
        result.push(tail.trim().to_string());
    }
    result
}

/// The words of a piece of code, upper-cased, with everything that is not a
/// letter, a digit or an underscore as a separator.
pub(super) fn words(code: &str) -> Vec<String> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(|word| word.to_uppercase())
        .collect()
}
