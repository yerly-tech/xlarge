//! ICU MessageFormat on the server, as much of it as a dictionary line needs
//! (issue #23): plain text, `{name}` holes, `{n, plural, ...}` with `#` for
//! the number and `=N` before the categories, `{k, select, ...}`, branches
//! inside branches, and ICU's apostrophe quoting.
//!
//! A `{name}` replace cannot write Russian, which counts one, few and many,
//! or Arabic, which has six forms: the form is a rule of the language, so the
//! category comes from CLDR (`icu_plurals`), not from the code.
//!
//! What is not here is refused, never guessed: a type other than `plural` or
//! `select`, a plural value that is not a number, a choice with no `other`, a
//! brace never closed. Every refusal is a `MessageError` that names the
//! argument and the byte it starts at, so a bad dictionary line can be found.

use std::fmt;
use std::str::FromStr;

use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal as Digits;
use icu_plurals::{PluralCategory, PluralOperands, PluralRules};
use rust_decimal::Decimal;

use crate::cldr::locale_of;

/// Why a message could not be rendered. Every `at` is the byte offset in the
/// pattern of the brace that opens the argument or branch at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageError {
    /// A plural's value does not read as a number.
    NotANumber {
        argument: String,
        value: String,
        at: usize,
    },
    /// A plural or select with no `other` branch, which ICU requires so that
    /// every value has somewhere to go.
    NoOther { argument: String, at: usize },
    /// A brace opened and never closed.
    Unclosed { at: usize },
    /// An argument type this subset does not render (`number`, `date`, ...).
    UnknownType {
        argument: String,
        kind: String,
        at: usize,
    },
    /// A plural or select whose argument was not given: there is no branch
    /// to choose.
    MissingArgument { argument: String, at: usize },
    /// Something other than what the syntax needs at that byte.
    Malformed { expected: &'static str, at: usize },
    /// A plural or select nested deeper than `MOST_NESTING`, refused before
    /// the parser's own recursion could run out of stack.
    TooDeep { at: usize },
}

/// How many plurals and selects may sit inside one another. No dictionary
/// line needs more than a few; past this a pattern is refused, not parsed.
pub const MOST_NESTING: usize = 32;

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotANumber {
                argument,
                value,
                at,
            } => write!(
                f,
                "plural argument `{argument}` at byte {at} is `{value}`, which is not a number"
            ),
            Self::NoOther { argument, at } => {
                write!(
                    f,
                    "argument `{argument}` at byte {at} has no `other` branch"
                )
            }
            Self::Unclosed { at } => write!(f, "the brace at byte {at} is never closed"),
            Self::UnknownType { argument, kind, at } => write!(
                f,
                "argument `{argument}` at byte {at} has type `{kind}`, which is not plural or select"
            ),
            Self::MissingArgument { argument, at } => write!(
                f,
                "argument `{argument}` at byte {at} has no value to choose a branch by"
            ),
            Self::Malformed { expected, at } => write!(f, "expected {expected} at byte {at}"),
            Self::TooDeep { at } => write!(
                f,
                "the argument at byte {at} is nested more than {MOST_NESTING} deep"
            ),
        }
    }
}

impl std::error::Error for MessageError {}

/// `pattern`, an ICU message, rendered for the language `tag` with `params`.
///
/// A `{name}` no parameter names is left as written, as the plain replace
/// before this left it. The whole pattern is read before anything is chosen,
/// so a broken branch is refused even when the value would not reach it.
pub fn format(tag: &str, pattern: &str, params: &[(&str, &str)]) -> Result<String, MessageError> {
    let parts = Parser { pattern, at: 0 }.parts(None, false, 0)?;
    let mut out = String::with_capacity(pattern.len());
    Renderer {
        tag,
        params,
        rules: None,
        numbers: None,
    }
    .render(&parts, None, &mut out)?;
    Ok(out)
}

enum Part<'a> {
    Text(String),
    /// `{name}`, and the braces as written for when no parameter names it.
    Argument {
        name: &'a str,
        written: &'a str,
    },
    /// `#` inside a plural branch.
    Number,
    Choice {
        name: &'a str,
        at: usize,
        plural: bool,
        branches: Vec<Branch<'a>>,
    },
}

struct Branch<'a> {
    key: Key<'a>,
    parts: Vec<Part<'a>>,
}

enum Key<'a> {
    /// `=N` in a plural.
    Exact(Decimal),
    /// `one`, `few`, ... in a plural; `other` in either.
    Category(PluralCategory),
    /// A select's word.
    Word(&'a str),
}

impl Key<'_> {
    fn is_other(&self) -> bool {
        matches!(self, Key::Category(PluralCategory::Other))
    }
}

struct Parser<'a> {
    pattern: &'a str,
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.pattern[self.at..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    /// Text and arguments to the end of the pattern, or, for a branch opened
    /// at `opened`, to the `}` that closes it. A `}` outside every branch is
    /// text, as it was to the plain replace. `depth` is how many plurals and
    /// selects these parts sit inside.
    fn parts(
        &mut self,
        opened: Option<usize>,
        in_plural: bool,
        depth: usize,
    ) -> Result<Vec<Part<'a>>, MessageError> {
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            let Some(c) = self.peek() else {
                if let Some(at) = opened {
                    return Err(MessageError::Unclosed { at });
                }
                break;
            };
            match c {
                '\'' => self.apostrophe(&mut text, in_plural),
                '{' => {
                    flush(&mut text, &mut parts);
                    parts.push(self.argument(in_plural, depth)?);
                }
                '}' if opened.is_some() => {
                    self.bump();
                    break;
                }
                '#' if in_plural => {
                    self.bump();
                    flush(&mut text, &mut parts);
                    parts.push(Part::Number);
                }
                _ => {
                    self.bump();
                    text.push(c);
                }
            }
        }
        flush(&mut text, &mut parts);
        Ok(parts)
    }

    /// ICU's quoting: `''` is one apostrophe; an apostrophe before `{`, `}`
    /// (or `#` in a plural) quotes up to the next lone one; any other
    /// apostrophe is itself, so `don't` needs nothing.
    fn apostrophe(&mut self, text: &mut String, in_plural: bool) {
        self.bump();
        match self.peek() {
            Some('\'') => {
                self.bump();
                text.push('\'');
            }
            Some('{' | '}') => self.quoted(text),
            Some('#') if in_plural => self.quoted(text),
            _ => text.push('\''),
        }
    }

    fn quoted(&mut self, text: &mut String) {
        while let Some(c) = self.bump() {
            if c != '\'' {
                text.push(c);
            } else if self.peek() == Some('\'') {
                self.bump();
                text.push('\'');
            } else {
                return;
            }
        }
    }

    /// Up to the next `,` or `}`, which is taken too and returned.
    fn field(&mut self, opened: usize) -> Result<(&'a str, char), MessageError> {
        let from = self.at;
        loop {
            let to = self.at;
            match self.bump() {
                None => return Err(MessageError::Unclosed { at: opened }),
                Some(end @ (',' | '}')) => return Ok((&self.pattern[from..to], end)),
                Some(_) => {}
            }
        }
    }

    fn argument(&mut self, in_plural: bool, depth: usize) -> Result<Part<'a>, MessageError> {
        let at = self.at;
        self.bump();
        let (name, end) = self.field(at)?;
        let name = name.trim();
        if end == '}' {
            return Ok(Part::Argument {
                name,
                written: &self.pattern[at..self.at],
            });
        }
        let (kind, end) = self.field(at)?;
        let plural = match kind.trim() {
            "plural" => true,
            "select" => false,
            kind => {
                return Err(MessageError::UnknownType {
                    argument: name.to_string(),
                    kind: kind.to_string(),
                    at,
                });
            }
        };
        if depth >= MOST_NESTING {
            return Err(MessageError::TooDeep { at });
        }
        let mut branches = Vec::new();
        if end == ',' {
            loop {
                self.skip_space();
                match self.peek() {
                    None => return Err(MessageError::Unclosed { at }),
                    Some('}') => {
                        self.bump();
                        break;
                    }
                    Some(_) => {}
                }
                let key_at = self.at;
                while self
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && c != '{' && c != '}')
                {
                    self.bump();
                }
                let word = &self.pattern[key_at..self.at];
                if word.is_empty() {
                    return Err(MessageError::Malformed {
                        expected: "a branch key",
                        at: key_at,
                    });
                }
                let key = key_of(word, plural, key_at)?;
                self.skip_space();
                match self.peek() {
                    None => return Err(MessageError::Unclosed { at }),
                    Some('{') => {}
                    Some(_) => {
                        return Err(MessageError::Malformed {
                            expected: "`{` after a branch key",
                            at: self.at,
                        });
                    }
                }
                let opened = self.at;
                self.bump();
                let parts = self.parts(Some(opened), plural || in_plural, depth + 1)?;
                branches.push(Branch { key, parts });
            }
        }
        if !branches.iter().any(|branch| branch.key.is_other()) {
            return Err(MessageError::NoOther {
                argument: name.to_string(),
                at,
            });
        }
        Ok(Part::Choice {
            name,
            at,
            plural,
            branches,
        })
    }
}

fn flush<'a>(text: &mut String, parts: &mut Vec<Part<'a>>) {
    if !text.is_empty() {
        parts.push(Part::Text(std::mem::take(text)));
    }
}

fn key_of(word: &str, plural: bool, at: usize) -> Result<Key<'_>, MessageError> {
    if word == "other" {
        return Ok(Key::Category(PluralCategory::Other));
    }
    if !plural {
        return Ok(Key::Word(word));
    }
    if let Some(number) = word.strip_prefix('=') {
        return Decimal::from_str(number)
            .map(Key::Exact)
            .map_err(|_| MessageError::Malformed {
                expected: "a number after `=`",
                at,
            });
    }
    PluralCategory::get_for_cldr_string(word)
        .map(Key::Category)
        .ok_or(MessageError::Malformed {
            expected: "zero, one, two, few, many, other or =N",
            at,
        })
}

struct Renderer<'p> {
    tag: &'p str,
    params: &'p [(&'p str, &'p str)],
    /// The language's cardinal rules, read the first time a plural needs them.
    rules: Option<Option<PluralRules>>,
    /// The language's number format for `#`, read the first time one is shown.
    numbers: Option<Option<DecimalFormatter>>,
}

impl<'p> Renderer<'p> {
    fn value(&self, name: &str) -> Option<&'p str> {
        self.params
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    }

    /// The category CLDR gives `digits` in this language. A language CLDR
    /// cannot place is read as English (`cldr::locale_of`); rules that still
    /// cannot load leave every number `other`, the branch every plural has.
    fn category(&mut self, digits: &Digits) -> PluralCategory {
        let tag = self.tag;
        let rules = self
            .rules
            .get_or_insert_with(|| PluralRules::try_new_cardinal(locale_of(tag).into()).ok());
        rules.as_ref().map_or(PluralCategory::Other, |rules| {
            rules.category_for(PluralOperands::from(digits))
        })
    }

    /// `#`'s number as the language writes it (`1,234.5` in English,
    /// `1.234,5` in German and Turkish), as `cldr::number` writes one. A
    /// format that cannot load leaves the number as it was given.
    fn shown(&mut self, digits: &Digits, value: &str) -> String {
        let tag = self.tag;
        let formatter = self.numbers.get_or_insert_with(|| {
            DecimalFormatter::try_new(locale_of(tag).into(), Default::default()).ok()
        });
        formatter.as_ref().map_or_else(
            || value.to_string(),
            |formatter| formatter.format(digits).to_string(),
        )
    }

    fn render(
        &mut self,
        parts: &[Part<'_>],
        number: Option<&str>,
        out: &mut String,
    ) -> Result<(), MessageError> {
        for part in parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Argument { name, written } => {
                    out.push_str(self.value(name).unwrap_or(written));
                }
                Part::Number => out.push_str(number.unwrap_or("#")),
                Part::Choice {
                    name,
                    at,
                    plural,
                    branches,
                } => {
                    let Some(value) = self.value(name) else {
                        return Err(MessageError::MissingArgument {
                            argument: (*name).to_string(),
                            at: *at,
                        });
                    };
                    let value = value.trim();
                    let other = || branches.iter().find(|branch| branch.key.is_other());
                    let shown: String;
                    let (chosen, number) = if *plural {
                        let digits =
                            Digits::try_from_str(value).map_err(|_| MessageError::NotANumber {
                                argument: (*name).to_string(),
                                value: value.to_string(),
                                at: *at,
                            })?;
                        let exact = Decimal::from_str(value).ok();
                        let chosen = match branches
                            .iter()
                            .find(|branch| matches!(branch.key, Key::Exact(n) if Some(n) == exact))
                        {
                            Some(branch) => Some(branch),
                            None => {
                                let category = self.category(&digits);
                                branches
                                    .iter()
                                    .find(|branch| {
                                        matches!(branch.key, Key::Category(c) if c == category)
                                    })
                                    .or_else(other)
                            }
                        };
                        shown = self.shown(&digits, value);
                        (chosen, Some(shown.as_str()))
                    } else {
                        let chosen = branches
                            .iter()
                            .find(|branch| matches!(branch.key, Key::Word(word) if word == value))
                            .or_else(other);
                        (chosen, number)
                    };
                    // Parsing refused a choice with no `other`, so one is found.
                    if let Some(branch) = chosen {
                        self.render(&branch.parts, number, out)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every category a plural can name, each branch printing its own name.
    const EVERY_FORM: &str =
        "{n, plural, zero {zero} one {one} two {two} few {few} many {many} other {other}}";

    fn form(tag: &str, n: &str) -> String {
        format(tag, EVERY_FORM, &[("n", n)]).expect("the pattern renders")
    }

    #[test]
    fn russian_counts_one_few_many_and_a_fraction_is_other() {
        let forms: Vec<String> = ["1", "2", "5", "11", "21", "22", "25", "1.5"]
            .iter()
            .map(|n| form("ru", n))
            .collect();
        assert_eq!(
            forms,
            ["one", "few", "many", "many", "one", "few", "many", "other"]
        );
    }

    #[test]
    fn arabic_has_all_six_forms() {
        let forms: Vec<String> = ["0", "1", "2", "3", "11", "100"]
            .iter()
            .map(|n| form("ar", n))
            .collect();
        assert_eq!(forms, ["zero", "one", "two", "few", "many", "other"]);
    }

    #[test]
    fn english_is_one_or_other() {
        let forms: Vec<String> = ["0", "1", "2", "1.5"]
            .iter()
            .map(|n| form("en", n))
            .collect();
        assert_eq!(forms, ["other", "one", "other", "other"]);
    }

    #[test]
    fn turkish_is_one_or_other() {
        let forms: Vec<String> = ["0", "1", "2", "21"]
            .iter()
            .map(|n| form("tr", n))
            .collect();
        assert_eq!(forms, ["other", "one", "other", "other"]);
    }

    #[test]
    fn an_exact_match_beats_its_category() {
        let pattern = "{n, plural, zero {zero} =0 {none} one {one} other {other}}";
        assert_eq!(format("ar", pattern, &[("n", "0")]), Ok("none".to_string()));
        assert_eq!(
            format("ar", pattern, &[("n", "1")]),
            Ok("one".to_string()),
            "a number no =N names still goes by its category"
        );
    }

    #[test]
    fn the_pound_sign_prints_the_number() {
        let pattern = "{n, plural, one {# file} other {# files}}";
        assert_eq!(
            format("en", pattern, &[("n", "1")]),
            Ok("1 file".to_string())
        );
        assert_eq!(
            format("en", pattern, &[("n", "12")]),
            Ok("12 files".to_string())
        );
        assert_eq!(
            format("en", "# {n}", &[("n", "3")]),
            Ok("# 3".to_string()),
            "outside a plural a pound sign is text"
        );
    }

    #[test]
    fn select_picks_its_branch_and_falls_back_to_other() {
        let pattern = "{who, select, owner {You own it} guest {A guest} other {Someone}}";
        assert_eq!(
            format("en", pattern, &[("who", "guest")]),
            Ok("A guest".to_string())
        );
        assert_eq!(
            format("en", pattern, &[("who", "auditor")]),
            Ok("Someone".to_string())
        );
    }

    #[test]
    fn a_plural_nests_inside_a_select() {
        let pattern = "{who, select, owner {{n, plural, one {your # item} other {your # items}}} \
                       other {{n, plural, one {# item of {name}} other {# items of {name}}}}}";
        let params = |who, n| [("who", who), ("n", n), ("name", "Ada")];
        assert_eq!(
            format("en", pattern, &params("owner", "1")),
            Ok("your 1 item".to_string())
        );
        assert_eq!(
            format("en", pattern, &params("owner", "4")),
            Ok("your 4 items".to_string())
        );
        assert_eq!(
            format("en", pattern, &params("guest", "4")),
            Ok("4 items of Ada".to_string())
        );
    }

    #[test]
    fn apostrophes_quote_braces_and_double_to_one() {
        assert_eq!(
            format("en", "It''s '{name}' for {name}", &[("name", "Ada")]),
            Ok("It's {name} for Ada".to_string())
        );
        assert_eq!(
            format("en", "Don't touch", &[]),
            Ok("Don't touch".to_string()),
            "an apostrophe before an ordinary letter is itself"
        );
        assert_eq!(
            format("en", "{n, plural, other {'#' is #}}", &[("n", "7")]),
            Ok("# is 7".to_string()),
            "inside a plural a quoted pound sign is text"
        );
    }

    #[test]
    fn plain_arguments_fill_and_unknown_ones_stay_as_written() {
        assert_eq!(
            format(
                "en",
                "{name} has {count} and {quote.code}",
                &[("name", "Ada"), ("quote.code", "Q-7")]
            ),
            Ok("Ada has {count} and Q-7".to_string())
        );
    }

    #[test]
    fn a_plural_value_that_is_not_a_number_is_refused() {
        assert_eq!(
            format("en", "Got {n, plural, other {#}}", &[("n", "many")]),
            Err(MessageError::NotANumber {
                argument: "n".to_string(),
                value: "many".to_string(),
                at: 4,
            })
        );
    }

    #[test]
    fn a_plural_or_select_without_other_is_refused() {
        assert_eq!(
            format("en", "{n, plural, one {one}}", &[("n", "1")]),
            Err(MessageError::NoOther {
                argument: "n".to_string(),
                at: 0,
            })
        );
        assert_eq!(
            format("en", "x {k, select, a {a}}", &[("k", "a")]),
            Err(MessageError::NoOther {
                argument: "k".to_string(),
                at: 2,
            })
        );
    }

    #[test]
    fn an_unclosed_brace_is_refused() {
        assert_eq!(
            format("en", "Hello {name", &[("name", "Ada")]),
            Err(MessageError::Unclosed { at: 6 })
        );
        assert_eq!(
            format("en", "{n, plural, one {one} other {other}", &[("n", "1")]),
            Err(MessageError::Unclosed { at: 0 })
        );
        assert_eq!(
            format("en", "{n, plural, other {# x", &[("n", "1")]),
            Err(MessageError::Unclosed { at: 18 })
        );
    }

    #[test]
    fn an_unknown_argument_type_is_refused() {
        assert_eq!(
            format("en", "Paid {total, number}", &[("total", "3")]),
            Err(MessageError::UnknownType {
                argument: "total".to_string(),
                kind: "number".to_string(),
                at: 5,
            })
        );
    }

    #[test]
    fn a_plural_or_select_with_no_value_is_refused() {
        assert_eq!(
            format("en", "{n, plural, other {#}}", &[]),
            Err(MessageError::MissingArgument {
                argument: "n".to_string(),
                at: 0,
            })
        );
    }

    /// `count` selects, each inside the last, around one word.
    fn nested(count: usize) -> String {
        format!(
            "{}deep{}",
            "{k, select, other {".repeat(count),
            "}}".repeat(count)
        )
    }

    #[test]
    fn nesting_up_to_the_cap_renders_and_one_more_is_refused() {
        let params = [("k", "x")];
        assert_eq!(
            format("en", &nested(MOST_NESTING), &params),
            Ok("deep".to_string())
        );
        let error = format("en", &nested(MOST_NESTING + 1), &params).expect_err("refused");
        assert_eq!(
            error,
            MessageError::TooDeep {
                at: MOST_NESTING * "{k, select, other {".len()
            },
            "the refusal names the first argument past the cap"
        );
        assert_eq!(
            error.to_string(),
            "the argument at byte 608 is nested more than 32 deep"
        );
    }

    #[test]
    fn ten_thousand_levels_are_refused_without_a_crash() {
        assert!(matches!(
            format("en", &nested(10_000), &[("k", "x")]),
            Err(MessageError::TooDeep { .. })
        ));
    }

    /// `#` is written as the language writes 1234.5. Each expected string is
    /// what ICU4X 2.4.0's compiled CLDR data gave when this test was written,
    /// not a guess, and each is checked again against `cldr::number`, the
    /// platform's own ICU4X number format, so the two cannot drift apart.
    /// \u{a0} is a no-break space. Egyptian Arabic writes Arabic-Indic digits
    /// (\u{660} to \u{669}) with its own group and decimal marks, \u{66c} and
    /// \u{66b}.
    #[test]
    fn the_pound_sign_is_written_as_the_language_writes_numbers() {
        let pattern = "{n, plural, other {#}}";
        for (tag, expected) in [
            ("en", "1,234.5"),
            ("de", "1.234,5"),
            ("ru", "1\u{a0}234,5"),
            ("tr", "1.234,5"),
            ("ar-EG", "\u{661}\u{66c}\u{662}\u{663}\u{664}\u{66b}\u{665}"),
        ] {
            let shown = format(tag, pattern, &[("n", "1234.5")]).expect("renders");
            assert_eq!(shown, expected, "{tag}");
            let icu = crate::cldr::number(tag, Decimal::from_str("1234.5").expect("a decimal"));
            assert_eq!(shown, icu, "{tag} as cldr::number writes it");
        }
    }

    #[test]
    fn a_refusal_says_what_and_where() {
        let error = format("en", "Paid {total, number}", &[]).expect_err("refused");
        assert_eq!(
            error.to_string(),
            "argument `total` at byte 5 has type `number`, which is not plural or select"
        );
    }
}
