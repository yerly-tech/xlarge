//! What crosses the wire, where JSON and Rust disagree about it.
//!
//! One thing so far: telling "the caller did not mention this field" apart from
//! "the caller wants this field emptied". Serde reads an absent key and an
//! explicit `null` as the same `None`, and a module that treats `None` as "not
//! mentioned" quietly empties a field for every caller who sends `null` — or
//! keeps one for every caller who meant to clear it. Which of the two it gets
//! wrong depends on which way the handler is written, and both are silent.
//!
//! The previous system had the same defect in a coarser form: an update wrote
//! every column from the payload, so an edit that did not repeat the
//! description erased it (`docs/invariants.md` rows 505 and 509). This edition
//! refuses that, which means it needs a third answer, which means it needs this.

use serde::{Deserialize, Deserializer};

/// What a caller sent, read into the shape an action expects.
///
/// One place, because the alternative was every module writing
/// `from_value(input).unwrap_or_default()` — which reads like a kindness and is
/// not one. A `Page` carries the cursor, the limit and the search word in one
/// struct, so **any** one of them being unreadable threw all three away and
/// returned "first page, no search, default limit": a client sending its limit
/// from a text box paged over row one for ever and was never told why, a search
/// box whose request carried a bad limit quietly listed everything, and the
/// careful `page.bad_cursor` refusal could not be reached at all. `products`
/// did the same for its filter, so a caller asking for archived rows was
/// answered without them.
///
/// A caller that sent something this cannot read is told so, on the field the
/// reader named.
pub fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> crate::error::Result<T> {
    serde_path_to_error::deserialize(input).map_err(|err| {
        tracing::debug!(
            kind = ?err.inner().classify(),
            path = %err.path(),
            "a call was not shaped as expected"
        );
        // A form marks its top-level box. A grid has one quantity box per
        // sent cell, so keep the index the decimal reader stopped at.
        use serde_path_to_error::Segment::{Map, Seq};
        let mut path = err.path().iter();
        let field = match (path.next(), path.next(), path.next()) {
            (Some(Map { key }), Some(Seq { index }), Some(Map { key: name }))
                if key == "cells" && name == "qty" =>
            {
                Some(format!("cells.{index}.qty"))
            }
            (Some(Map { key }), _, _) => Some(key.clone()),
            _ => None,
        };
        crate::error::AppError::bad_input_at(err.inner(), field.as_deref())
    })
}

/// Read a field so that "absent" and "null" are different answers.
///
/// Declare the field one `Option` deeper than its value and ask for this:
///
/// ```ignore
/// #[derive(Deserialize)]
/// #[serde(rename_all = "camelCase")]
/// pub struct Change {
///     pub version: i64,
///     #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
///     pub name: Option<String>,
///     #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
///     pub description: Option<Option<String>>,
/// }
/// ```
///
/// | The caller sent | `description` is | What the handler does |
/// |---|---|---|
/// | nothing | `None` | keeps the stored value |
/// | `null` | `Some(None)` | clears it, because they said so |
/// | `"Quality control"` | `Some(Some(..))` | replaces it |
///
/// It works because `#[serde(default)]` is what produces the outer `None` for a
/// missing key, and this function is only ever called when the key is present.
/// So the outer `None` can have come from nothing else.
///
/// A field that cannot be emptied — a name, a code — is `Option<T>` and reads
/// the same way, minus the middle row.
pub fn mentioned<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// A whole number, as an agent sends it (`30`) or as a screen's number box
/// sends it (`"30"`, the text typed). Anything else is refused on the field
/// rather than read as zero.
pub fn whole<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Number(i64),
        Text(String),
    }
    match Either::deserialize(deserializer)? {
        Either::Number(n) => Ok(n),
        Either::Text(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom(format!("`{text}` is not a whole number"))),
    }
}

/// `whole`, for a field that may be left out, sent as `null`, or sent as a
/// box left empty: each is none (spec 091). A field that must tell "left out"
/// from "emptied" is `mentioned_whole`'s.
pub fn optional_whole<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Maybe {
        Number(i64),
        Text(String),
        Nothing(()),
    }
    match Maybe::deserialize(deserializer)? {
        Maybe::Number(n) => Ok(Some(n)),
        Maybe::Nothing(()) => Ok(None),
        Maybe::Text(text) if text.trim().is_empty() => Ok(None),
        Maybe::Text(text) => text
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| serde::de::Error::custom(format!("`{text}` is not a whole number"))),
    }
}

/// `whole`, for a field that may be left out (`mentioned`'s rule).
pub fn mentioned_whole<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    whole(deserializer).map(Some)
}

/// A decimal from a box a person types into, for a field that may be left out
/// or emptied (`mentioned`'s three answers): an agent's number (`41.5`), or the
/// text the client's number box sends with a point or a comma (`"41.5"`,
/// `"41,5"`); with both, the last is the decimal mark and the other groups
/// thousands (`"1.234,5"`). An emptied box, or `null`, clears the field.
///
/// Opt in, field by field: a plain `Decimal` still refuses `"6,5"`, because
/// an amount read the wrong way round is worse than one refused. Read into a
/// `Decimal`, never a float; a caller that needs a float (a map's coordinate)
/// turns it into one itself (Yerly, 2026-10-02).
pub fn mentioned_decimal<'de, D>(
    deserializer: D,
) -> Result<Option<Option<rust_decimal::Decimal>>, D::Error>
where
    D: Deserializer<'de>,
{
    let refused = |what: &dyn std::fmt::Display| {
        serde::de::Error::custom(format!("`{what}` is not a number"))
    };
    match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => Ok(Some(None)),
        Some(serde_json::Value::Number(n)) => n
            .to_string()
            .parse::<rust_decimal::Decimal>()
            .map(|d| Some(Some(d)))
            .map_err(|_| refused(&n)),
        Some(serde_json::Value::String(text)) => {
            let typed = text.trim_matches(is_invisible);
            if typed.is_empty() {
                return Ok(Some(None));
            }
            let mark = typed.rfind(['.', ',']);
            let written: String = typed
                .char_indices()
                .filter_map(|(at, ch)| match ch {
                    '.' | ',' if Some(at) == mark => Some('.'),
                    '.' | ',' => None,
                    other => Some(other),
                })
                .collect();
            written
                .parse::<rust_decimal::Decimal>()
                .map(|d| Some(Some(d)))
                .map_err(|_| refused(&text))
        }
        Some(other) => Err(refused(&other)),
    }
}

/// A blank string is nobody writing anything, not a value that is empty.
///
/// Trims, and turns what is left of nothing into nothing. A column that can
/// hold both `""` and NONE has two answers to "is this set?", and every reader
/// of it has to know both — so the product keeps one: NONE.
///
/// A browser clears a text box by sending `""`; an API caller clears a field by
/// sending `null`. They mean the same thing and they arrive here as the same
/// thing.
pub fn tidy(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim_matches(is_invisible).to_string())
        .filter(|t| !t.is_empty())
}

/// Whether a character takes up no room on a screen.
///
/// Rust's `trim` removes `White_Space` and nothing else, so a zero-width space
/// (U+200B) or a byte-order mark (U+FEFF) — both category `Cf`, both what a
/// paste from a spreadsheet or a web page brings with it — survived it. A box
/// that looks empty became a stored value: a column with two ways to be empty,
/// which is what `tidy` exists to prevent, and an invisible barcode that
/// collides on a unique index with nothing a person can see to explain it.
fn is_invisible(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(ch,
            '\u{200B}'..='\u{200F}'   // zero-width space, joiners, marks
            | '\u{2028}' | '\u{2029}' // line and paragraph separators
            | '\u{202A}'..='\u{202E}' // bidirectional overrides
            | '\u{2060}'..='\u{2064}' // word joiner and invisible operators
            | '\u{FEFF}'              // byte-order mark
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_unreadable_grid_quantity_names_the_sent_cell() {
        #[derive(Debug, serde::Deserialize)]
        struct Grid {
            #[allow(dead_code)]
            cells: Vec<Cell>,
        }
        #[derive(Debug, serde::Deserialize)]
        struct Cell {
            #[allow(dead_code)]
            qty: rust_decimal::Decimal,
        }
        let err = super::read::<Grid>(serde_json::json!({
            "cells": [{"qty": ".5"}, {"qty": "1.2.3"}]
        }))
        .expect_err("an unreadable quantity");
        assert_eq!(err.field.as_deref(), Some("cells.1.qty"));
    }

    /// A number sent in a shape no number has — `6,5`, or an empty box — is
    /// refused on its own field, not on none: serde says which field only
    /// when one is missing (the phase-3 audit).
    #[test]
    fn a_number_of_the_wrong_shape_is_refused_on_its_own_field() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Limits {
            #[allow(dead_code)]
            name: String,
            #[allow(dead_code)]
            #[serde(default)]
            min_value: Option<rust_decimal::Decimal>,
        }
        for shape in ["6,5", ""] {
            let err =
                crate::wire::read::<Limits>(serde_json::json!({ "name": "pH", "minValue": shape }))
                    .expect_err("a number of no shape was read");
            assert_eq!(err.code, "action.bad_input");
            assert_eq!(err.field.as_deref(), Some("minValue"), "{shape:?}");
        }
        let err = crate::wire::read::<Limits>(serde_json::json!({ "minValue": "6.5" }))
            .expect_err("a missing name was not missed");
        assert_eq!(err.field.as_deref(), Some("name"));
        assert!(
            crate::wire::read::<Limits>(serde_json::json!({ "name": "pH", "minValue": null }))
                .is_ok()
        );
    }

    #[test]
    fn an_optional_whole_number_is_none_when_left_out_null_or_empty() {
        #[derive(Debug, serde::Deserialize)]
        struct Lead {
            #[serde(default, deserialize_with = "crate::wire::optional_whole")]
            likelihood: Option<i64>,
        }
        let read =
            |value: serde_json::Value| crate::wire::read::<Lead>(value).map(|lead| lead.likelihood);
        assert_eq!(read(serde_json::json!({})).expect("left out"), None);
        assert_eq!(
            read(serde_json::json!({ "likelihood": null })).expect("null"),
            None
        );
        assert_eq!(
            read(serde_json::json!({ "likelihood": " " })).expect("empty"),
            None
        );
        assert_eq!(
            read(serde_json::json!({ "likelihood": "40" })).expect("typed"),
            Some(40)
        );
        assert_eq!(
            read(serde_json::json!({ "likelihood": 40 })).expect("sent"),
            Some(40)
        );
        assert!(
            read(serde_json::json!({ "likelihood": "forty" })).is_err(),
            "no number"
        );
    }

    #[test]
    fn a_whole_count_arrives_as_the_string_a_screen_sends_or_the_number_an_agent_sends() {
        #[derive(serde::Deserialize)]
        struct Asked {
            #[serde(deserialize_with = "super::whole")]
            days: i64,
        }
        let read = |v: serde_json::Value| serde_json::from_value::<Asked>(v).map(|a| a.days);
        assert_eq!(read(serde_json::json!({"days": 30})).ok(), Some(30));
        assert_eq!(read(serde_json::json!({"days": " 30 "})).ok(), Some(30));
        assert!(read(serde_json::json!({"days": "thirty"})).is_err());
        assert!(read(serde_json::json!({"days": 1.5})).is_err());
    }

    #[test]
    fn a_decimal_typed_with_a_point_or_a_comma_is_read_and_an_emptied_box_clears() {
        #[derive(serde::Deserialize)]
        struct Card {
            #[serde(default, deserialize_with = "super::mentioned_decimal")]
            lat: Option<Option<rust_decimal::Decimal>>,
        }
        let read = |v: serde_json::Value| serde_json::from_value::<Card>(v).map(|c| c.lat);
        let n = |text: &str| {
            Some(Some(
                text.parse::<rust_decimal::Decimal>().expect("a number"),
            ))
        };
        assert_eq!(
            read(serde_json::json!({ "lat": 41.5 })).ok(),
            Some(n("41.5"))
        );
        assert_eq!(
            read(serde_json::json!({ "lat": "41.5" })).ok(),
            Some(n("41.5"))
        );
        assert_eq!(
            read(serde_json::json!({ "lat": " 41,5 " })).ok(),
            Some(n("41.5"))
        );
        assert_eq!(
            read(serde_json::json!({ "lat": "1.234,5" })).ok(),
            Some(n("1234.5"))
        );
        assert_eq!(
            read(serde_json::json!({ "lat": "-29" })).ok(),
            Some(n("-29"))
        );
        // Emptied, or null: cleared. Not sent: not mentioned.
        assert_eq!(
            read(serde_json::json!({ "lat": "" })).ok(),
            Some(Some(None))
        );
        assert_eq!(
            read(serde_json::json!({ "lat": null })).ok(),
            Some(Some(None))
        );
        assert_eq!(read(serde_json::json!({})).ok(), Some(None));
        assert!(read(serde_json::json!({ "lat": "north" })).is_err());
        assert!(read(serde_json::json!({ "lat": true })).is_err());
    }

    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Change {
        #[serde(default, deserialize_with = "mentioned")]
        name: Option<String>,
        #[serde(default, deserialize_with = "mentioned")]
        note: Option<Option<String>>,
    }

    fn read(json: &str) -> Change {
        serde_json::from_str(json).expect("a change")
    }

    #[test]
    fn a_field_nobody_mentioned_is_not_a_field_somebody_cleared() {
        let quiet = read(r#"{"name":"Quality"}"#);
        assert!(quiet.note.is_none(), "an absent field must read as absent");

        let spoken = read(r#"{"name":"Quality","note":null}"#);
        assert_eq!(
            spoken.note,
            Some(None),
            "an explicit null must read as cleared, not as absent"
        );

        let given = read(r#"{"note":"Second shift"}"#);
        assert_eq!(given.note, Some(Some("Second shift".to_string())));
    }

    #[test]
    fn a_field_that_cannot_be_emptied_reads_the_same_way() {
        assert!(read(r#"{}"#).name.is_none());
        assert_eq!(read(r#"{"name":"Quality"}"#).name, Some("Quality".into()));
    }

    #[test]
    fn a_blank_string_is_nothing_rather_than_an_empty_value() {
        assert_eq!(tidy(None), None, "nothing stays nothing");
        assert_eq!(tidy(Some(String::new())), None);
        assert_eq!(tidy(Some("   ".into())), None);
        assert_eq!(tidy(Some("  Acme  ".into())), Some("Acme".to_string()));
    }

    /// A paste that looks empty is empty.
    ///
    /// Rust's `trim` removes `White_Space` and nothing else, so a zero-width
    /// space or a byte-order mark — what a paste from a spreadsheet or a web
    /// page brings with it — survived it and became a stored value. A column
    /// with two ways to be empty is what `tidy` exists to prevent, and an
    /// invisible barcode collides on a unique index with nothing a person can
    /// see to explain it.
    #[test]
    fn a_value_made_only_of_characters_nobody_can_see_is_nothing() {
        for invisible in [
            "\u{200B}",           // zero-width space
            "\u{FEFF}",           // byte-order mark
            "\u{200B}\u{FEFF}  ", // and mixed with real spaces
            "\u{2060}",           // word joiner
            "\u{202E}",           // a right-to-left override, pasted from a web page
        ] {
            assert_eq!(
                tidy(Some(invisible.to_string())),
                None,
                "{invisible:?} takes up no room on a screen and must not become a value"
            );
        }
        // And a real value keeps every character of itself, invisible ones in
        // the middle included: this trims the edges, it does not clean the text.
        assert_eq!(
            tidy(Some("  8690\u{200B}000  ".into())),
            Some("8690\u{200B}000".to_string())
        );
    }

    /// A value the caller typed is not a reason to write it to the log: the
    /// path says which box, the kind says what went wrong.
    #[test]
    fn a_value_that_was_not_a_number_is_not_repeated_in_the_log() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Limits {
            #[allow(dead_code)]
            name: String,
            #[allow(dead_code)]
            #[serde(default)]
            min_value: Option<rust_decimal::Decimal>,
        }

        let log = crate::test_support::log::read(tracing::Level::DEBUG);
        let _ = crate::wire::read::<Limits>(
            serde_json::json!({ "name": "pH", "minValue": "SECRET-VALUE" }),
        );
        let written = log.text();
        assert!(
            written.contains("minValue"),
            "the path is not in the log: {written}"
        );
        assert!(
            !written.contains("SECRET-VALUE"),
            "the caller's value is in the log: {written}"
        );
    }

    #[test]
    fn an_empty_string_is_not_a_cleared_field() {
        // Two ways to be empty is one too many: a browser that clears a box
        // sends "", and a column that holds both "" and NONE has two answers to
        // "is this set?". A handler decides which it means; this only proves
        // the two arrive differently, so that it can.
        assert_eq!(read(r#"{"note":""}"#).note, Some(Some(String::new())));
        assert_eq!(read(r#"{"note":null}"#).note, Some(None));
    }
}
