use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use xlarge_platform::error::{AppError, Result};

use super::MOST_BYTES;
use super::errors::{bad, too_large};

/// How deep a value may nest. Past this the document is a refusal, not a stack.
pub(super) const MOST_DEPTH: usize = 32;

/// How many values and members one document may hold.
const MOST_NODES: usize = 10_000;

/// One XML-RPC value. A double keeps the digits the caller wrote, so a money
/// figure is never passed through a float.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    Int(i64),
    Bool(bool),
    Str(String),
    Double(String),
    Date(String),
    Bytes(String),
    Array(Vec<Value>),
    Struct(Vec<(String, Value)>),
    Nil,
}

#[derive(Debug)]
pub(super) struct Call {
    pub(super) name: String,
    pub(super) params: Vec<Value>,
}
struct Cur<'a> {
    s: &'a str,
    i: usize,
    nodes: usize,
}

impl<'a> Cur<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn starts(&self, prefix: &str) -> bool {
        self.rest().starts_with(prefix)
    }

    fn eat(&mut self, prefix: &str) -> bool {
        if self.starts(prefix) {
            self.i += prefix.len();
            true
        } else {
            false
        }
    }

    fn require(&mut self, prefix: &str) -> Result<()> {
        if self.eat(prefix) { Ok(()) } else { Err(bad()) }
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.i += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn note(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > MOST_NODES {
            Err(bad())
        } else {
            Ok(())
        }
    }

    fn name(&mut self) -> Result<String> {
        let start = self.i;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':' | '-') {
                self.i += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.i == start {
            return Err(bad());
        }
        Ok(self.s[start..self.i].to_string())
    }

    /// At a `<`. The name, and whether the tag was empty (`/>`).
    fn open(&mut self) -> Result<(String, bool)> {
        self.skip_ws();
        self.require("<")?;
        if self.starts("!") || self.starts("?") || self.starts("/") {
            return Err(bad());
        }
        let name = self.name()?;
        self.skip_ws();
        let empty = self.eat("/");
        self.skip_ws();
        self.require(">")?;
        Ok((name, empty))
    }

    fn close(&mut self, name: &str) -> Result<()> {
        self.skip_ws();
        self.require("</")?;
        self.require(name)?;
        self.skip_ws();
        self.require(">")?;
        Ok(())
    }

    fn text_until_tag(&mut self) -> Result<String> {
        let rest = self.rest();
        let Some(end) = rest.find('<') else {
            return Err(bad());
        };
        let raw = &rest[..end];
        self.i += end;
        decode_entities(raw)
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth > MOST_DEPTH {
            return Err(bad());
        }
        self.note()?;
        let (tag, empty) = self.open()?;
        if tag != "value" {
            return Err(bad());
        }
        if empty {
            return Ok(Value::Str(String::new()));
        }
        self.skip_ws();
        let parsed = if self.starts("</value>") {
            Value::Str(String::new())
        } else if self.starts("<") {
            self.typed(depth)?
        } else {
            Value::Str(self.text_until_tag()?)
        };
        self.close("value")?;
        Ok(parsed)
    }

    fn typed(&mut self, depth: usize) -> Result<Value> {
        let (tag, empty) = self.open()?;
        if empty {
            return match tag.as_str() {
                "nil" => Ok(Value::Nil),
                "string" | "base64" | "dateTime.iso8601" => Ok(Value::Str(String::new())),
                "array" => Ok(Value::Array(Vec::new())),
                "struct" => Ok(Value::Struct(Vec::new())),
                _ => Err(bad()),
            };
        }
        let value = match tag.as_str() {
            "int" | "i4" | "i8" => Value::Int(self.whole()?),
            "boolean" => Value::Bool(self.bit()?),
            "string" => Value::Str(self.text_until_tag()?),
            "double" => Value::Double(self.plain_number()?),
            "dateTime.iso8601" => Value::Date(self.text_until_tag()?),
            "base64" => Value::Bytes(self.text_until_tag()?.trim().to_string()),
            "nil" => {
                self.skip_ws();
                if !self.starts("</") {
                    return Err(bad());
                }
                Value::Nil
            }
            "array" => self.array(depth)?,
            "struct" => self.structure(depth)?,
            _ => return Err(bad()),
        };
        self.close(&tag)?;
        Ok(value)
    }

    fn whole(&mut self) -> Result<i64> {
        let text = self.text_until_tag()?;
        let text = text.trim();
        if text.is_empty() {
            return Err(bad());
        }
        text.parse::<i64>().map_err(|_| bad())
    }

    fn bit(&mut self) -> Result<bool> {
        match self.text_until_tag()?.trim() {
            "1" => Ok(true),
            "0" => Ok(false),
            _ => Err(bad()),
        }
    }

    /// The caller's digits, kept as text. A double is not money: nothing here
    /// adds it, and `10.50` stays `10.50`.
    fn plain_number(&mut self) -> Result<String> {
        let text = self.text_until_tag()?;
        let text = text.trim();
        if !decimal_text(text) {
            return Err(bad());
        }
        Ok(text.to_string())
    }

    fn array(&mut self, depth: usize) -> Result<Value> {
        self.skip_ws();
        if self.starts("</array>") {
            return Ok(Value::Array(Vec::new()));
        }
        let (tag, empty) = self.open()?;
        if tag != "data" {
            return Err(bad());
        }
        let mut items = Vec::new();
        if !empty {
            loop {
                self.skip_ws();
                if self.starts("</") {
                    break;
                }
                items.push(self.value(depth + 1)?);
            }
            self.close("data")?;
        }
        Ok(Value::Array(items))
    }

    fn structure(&mut self, depth: usize) -> Result<Value> {
        let mut members = Vec::new();
        loop {
            self.skip_ws();
            if self.starts("</") {
                break;
            }
            self.note()?;
            let (tag, empty) = self.open()?;
            if tag != "member" || empty {
                return Err(bad());
            }
            self.skip_ws();
            let (tag, empty) = self.open()?;
            if tag != "name" || empty {
                return Err(bad());
            }
            let name = self.text_until_tag()?.trim().to_string();
            if name.is_empty() {
                return Err(bad());
            }
            self.close("name")?;
            let value = self.value(depth + 1)?;
            self.close("member")?;
            if members.iter().any(|(have, _)| have == &name) {
                return Err(bad());
            }
            members.push((name, value));
        }
        Ok(Value::Struct(members))
    }
}

/// A named entity that is not the five XML ones, or a second pass over the
/// text it produced, would be an expansion. Neither happens.
fn decode_entities(raw: &str) -> Result<String> {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            let ch = raw[i..].chars().next().ok_or_else(bad)?;
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let rest = &raw[i + 1..];
        let Some(end) = rest.find(';') else {
            return Err(bad());
        };
        if end == 0 {
            return Err(bad());
        }
        let entity = &rest[..end];
        let ch = match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            other if other.as_bytes().first() == Some(&b'#') => numbered(other)?,
            _ => return Err(bad()),
        };
        out.push(ch);
        i += end + 2;
    }
    Ok(out)
}

fn numbered(entity: &str) -> Result<char> {
    let digits = &entity[1..];
    let code = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        if hex.is_empty() || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(bad());
        }
        u32::from_str_radix(hex, 16).map_err(|_| bad())?
    } else if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    } else {
        digits.parse::<u32>().map_err(|_| bad())?
    };
    char::from_u32(code).ok_or_else(bad)
}

pub(super) fn decode_call(body: &str) -> Result<Call> {
    if body.len() > MOST_BYTES {
        return Err(too_large());
    }
    if body.contains("<!") {
        return Err(bad());
    }
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    let mut cur = Cur {
        s: body,
        i: 0,
        nodes: 0,
    };
    cur.skip_ws();
    while cur.starts("<?") {
        let Some(end) = cur.rest().find("?>") else {
            return Err(bad());
        };
        cur.i += end + 2;
        cur.skip_ws();
    }
    let (root, empty) = cur.open()?;
    if root != "methodCall" || empty {
        return Err(bad());
    }
    cur.skip_ws();
    let (tag, empty) = cur.open()?;
    if tag != "methodName" || empty {
        return Err(bad());
    }
    let name = cur.text_until_tag()?.trim().to_string();
    if name.is_empty() {
        return Err(bad());
    }
    cur.close("methodName")?;
    let mut params = Vec::new();
    cur.skip_ws();
    if cur.starts("<") && !cur.starts("</") {
        let (tag, empty) = cur.open()?;
        if tag != "params" {
            return Err(bad());
        }
        if !empty {
            loop {
                cur.skip_ws();
                if cur.starts("</") {
                    break;
                }
                let (tag, empty) = cur.open()?;
                if tag != "param" || empty {
                    return Err(bad());
                }
                params.push(cur.value(1)?);
                cur.close("param")?;
            }
            cur.close("params")?;
        }
    }
    cur.close("methodCall")?;
    cur.skip_ws();
    if cur.i != cur.s.len() {
        return Err(bad());
    }
    Ok(Call { name, params })
}

fn escape(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn write_value(out: &mut String, value: &Value) {
    out.push_str("<value>");
    match value {
        Value::Int(number) => {
            out.push_str("<int>");
            out.push_str(&number.to_string());
            out.push_str("</int>");
        }
        Value::Bool(bit) => {
            out.push_str("<boolean>");
            out.push(if *bit { '1' } else { '0' });
            out.push_str("</boolean>");
        }
        Value::Str(text) => {
            out.push_str("<string>");
            escape(out, text);
            out.push_str("</string>");
        }
        Value::Double(text) => {
            out.push_str("<double>");
            escape(out, text);
            out.push_str("</double>");
        }
        Value::Date(text) => {
            out.push_str("<dateTime.iso8601>");
            escape(out, text);
            out.push_str("</dateTime.iso8601>");
        }
        Value::Bytes(text) => {
            out.push_str("<base64>");
            escape(out, text);
            out.push_str("</base64>");
        }
        Value::Nil => out.push_str("<nil/>"),
        Value::Array(items) => {
            out.push_str("<array><data>");
            for item in items {
                write_value(out, item);
            }
            out.push_str("</data></array>");
        }
        Value::Struct(members) => {
            out.push_str("<struct>");
            for (name, item) in members {
                out.push_str("<member><name>");
                escape(out, name);
                out.push_str("</name>");
                write_value(out, item);
                out.push_str("</member>");
            }
            out.push_str("</struct>");
        }
    }
    out.push_str("</value>");
}

pub(super) fn encode_ok(value: &Value) -> String {
    let mut out = String::from("<?xml version=\"1.0\"?><methodResponse><params><param>");
    write_value(&mut out, value);
    out.push_str("</param></params></methodResponse>");
    out
}

/// A fault the JSON door would have answered with this error. The code is the
/// door's code; the number is its HTTP status. The response itself is 200,
/// which is how XML-RPC carries a fault.
pub(super) fn fault_of(err: &AppError) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\"?><methodResponse><fault><value><struct>\
         <member><name>faultCode</name><value><int>",
    );
    out.push_str(&i64::from(err.status).to_string());
    out.push_str("</int></value></member><member><name>faultString</name><value><string>");
    escape(&mut out, &err.code);
    out.push_str("</string></value></member></struct></value></fault></methodResponse>");
    out
}

pub(super) fn xml_response(result: Result<Value>) -> Response {
    let body = match result {
        Ok(value) => encode_ok(&value),
        Err(err) => fault_of(&err),
    };
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/xml; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

pub(super) fn to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Int(number) => serde_json::Value::Number((*number).into()),
        Value::Bool(bit) => serde_json::Value::Bool(*bit),
        Value::Str(text) | Value::Double(text) | Value::Date(text) | Value::Bytes(text) => {
            serde_json::Value::String(text.clone())
        }
        Value::Nil => serde_json::Value::Null,
        Value::Array(items) => serde_json::Value::Array(items.iter().map(to_json).collect()),
        Value::Struct(members) => {
            let mut map = serde_json::Map::new();
            for (key, item) in members {
                map.insert(key.clone(), to_json(item));
            }
            serde_json::Value::Object(map)
        }
    }
}

pub(super) fn from_json(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(bit) => Value::Bool(*bit),
        serde_json::Value::Number(number) => {
            if let Some(whole) = number.as_i64() {
                Value::Int(whole)
            } else {
                Value::Double(number.to_string())
            }
        }
        serde_json::Value::String(text) => Value::Str(text.clone()),
        serde_json::Value::Array(items) => Value::Array(items.iter().map(from_json).collect()),
        serde_json::Value::Object(map) => Value::Struct(
            map.iter()
                .map(|(key, item)| (key.clone(), from_json(item)))
                .collect(),
        ),
    }
}
/// Digits, one optional dot, and an optional exponent. Not a float: the text
/// is what is kept, and `nan` or `inf` is not a number this door takes.
fn decimal_text(text: &str) -> bool {
    let rest = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (body, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let mut digits = 0;
    let mut dots = 0;
    for byte in body.bytes() {
        if byte.is_ascii_digit() {
            digits += 1;
        } else if byte == b'.' {
            dots += 1;
        } else {
            return false;
        }
    }
    if digits == 0 || dots > 1 {
        return false;
    }
    let Some(exponent) = exponent else {
        return true;
    };
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    !exponent.is_empty() && exponent.bytes().all(|byte| byte.is_ascii_digit())
}
