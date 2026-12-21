//! Codes in, text out, for the codes that belong to no module.
//!
//! Every user-visible string in this project lives in a dictionary file, never
//! in the code. The rule is not tidiness: the previous system had 2,528 Turkish
//! string literals compiled into three crates, which is why its API could not
//! answer an English caller and why this repository could not be published.

use std::sync::LazyLock;

mod registry;

pub use registry::{Direction, Locale, ROOT, Registry, RegistryError, Status, well_formed};

// `LANGUAGES`, written by build.rs from `languages.toml`.
include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// The registry this build ships (spec 210). build.rs read the same file
/// with the same parser, so a registry that would not parse never built.
static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    Registry::parse(include_str!("../languages.toml"))
        .expect("build.rs refused a languages.toml that does not parse")
});

/// Every language this build knows: `src/platform/languages.toml`.
pub fn registry() -> &'static Registry {
    &REGISTRY
}

/// The reader's language, the one place the server picks it: the client's
/// `x-xl-language`, then the browser's `Accept-Language` by its q-values,
/// each tag matched whole and then with its last subtag cut (`de-CH` is
/// `de`), and `en` when nothing matches.
pub fn negotiate(x_xl_language: Option<&str>, accept_language: Option<&str>) -> &'static Locale {
    registry().negotiate(x_xl_language, accept_language)
}

/// `negotiate` over a request's headers: `x-xl-language`, then
/// `Accept-Language`. For the API, whose client names the language it reads.
pub fn negotiate_request(headers: &http::HeaderMap) -> &'static Locale {
    negotiate(
        header(headers, "x-xl-language"),
        header(headers, "accept-language"),
    )
}

/// The language a signed-in person is answered in (spec 210, Design 3):
/// the one they chose, then the one their workspace chose, then the
/// device's (`negotiate`: `x-xl-language`, then `Accept-Language`), then
/// `en`. A stored tag is resolved as an asked one is, so one the registry
/// no longer has falls to the nearest it does (`pt-BR` to `pt`), and one it
/// cannot place at all is passed over for the next step.
pub fn negotiate_signed_in(
    person: Option<&str>,
    workspace: Option<&str>,
    x_xl_language: Option<&str>,
    accept_language: Option<&str>,
) -> &'static Locale {
    registry().negotiate_signed_in(person, workspace, x_xl_language, accept_language)
}

/// `negotiate_signed_in` over a request's headers, for a request whose
/// session is known. A stranger's request keeps `negotiate_request`.
pub fn negotiate_request_signed_in(
    person: Option<&str>,
    workspace: Option<&str>,
    headers: &http::HeaderMap,
) -> &'static Locale {
    negotiate_signed_in(
        person,
        workspace,
        header(headers, "x-xl-language"),
        header(headers, "accept-language"),
    )
}

/// The registry's own entry for a tag somebody wants to keep as a choice
/// (a person's language, a workspace's): the tag itself, in any case, and
/// nothing resolved or cut. `None` is a tag this build does not know, which
/// is refused rather than stored.
pub fn known(tag: &str) -> Option<&'static Locale> {
    registry().find(tag.trim())
}

/// `negotiate` over `Accept-Language` alone: for a page a browser opens,
/// which no client of ours sent.
pub fn negotiate_browser(headers: &http::HeaderMap) -> &'static Locale {
    negotiate(None, header(headers, "accept-language"))
}

fn header<'a>(headers: &'a http::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

const EN: &str = include_str!("../i18n/en.toml");
const TR: &str = include_str!("../i18n/tr.toml");
// German, the third language of the company's products (spec 014).
const DE: &str = include_str!("../i18n/de.toml");

/// The shell's dictionary for a language, falling back to English.
pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

// turkish-on-purpose: the dotted and the dotless I are the two letters this
// fold exists to make one, matching fn::fold_key. Written without them it
// would fold nothing.
/// The database's `fn::fold_key`: the two Turkish I's become a plain i, then
/// lower case. Rust's default lower case turns the dotted capital into an i
/// plus a combining dot and leaves the dotless i as it is, so the two
/// spellings of a name are two words and a search finds neither.
pub fn fold_key(text: &str) -> String {
    text.replace('İ', "I").replace('ı', "i").to_lowercase()
}

/// One code in one language, with its `{name}` holes filled — for text the
/// platform writes outside any screen, such as an e-mail.
pub fn say(language: &str, code: &str, params: &[(&str, &str)]) -> String {
    say_from(dictionary, language, code, params)
}

/// `say`, from a module's own dictionary: a module's codes are not the
/// shell's, and a code looked up in the wrong one comes out as the code.
///
/// The code is looked up along the language's chain (`Registry::chain`): a
/// code a language's dictionary lacks comes from its parent, then from `en`,
/// never from a language off the chain.
pub fn say_from(
    dictionary: fn(&str) -> &'static str,
    language: &str,
    code: &str,
    params: &[(&str, &str)],
) -> String {
    say_along(registry(), dictionary, language, code, params)
}

/// `say_from` along one registry's chains: the shipped one, or a test's.
fn say_along(
    registry: &Registry,
    dictionary: fn(&str) -> &'static str,
    language: &str,
    code: &str,
    params: &[(&str, &str)],
) -> String {
    let english = dictionary(ROOT);
    let found = registry.word(language, |tag| {
        let text = dictionary(tag);
        // A dictionary answers English for a language it does not have: that
        // is the end of the chain, not a word of this language.
        if tag != ROOT && text == english {
            return None;
        }
        let table: toml::Table = toml::from_str(text).ok()?;
        table.get(code)?.as_str().map(str::to_string)
    });
    // An ICU message (issue #23), and only a line the dictionary has: a key
    // it does not have is the code itself, filled the plain way as before.
    // A line `format` refuses is filled the plain way too, so a bad
    // dictionary line still says something.
    if let Some(said) = found
        .as_deref()
        .and_then(|line| crate::message::format(language, line, params).ok())
    {
        return said;
    }
    let mut text = found.unwrap_or_else(|| code.to_string());
    for (name, value) in params {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// The same message in every language the shell ships, in the registry's
/// `in_every_language` order (Turkish first): a workspace's people may read
/// any of them, and a mail is not a screen that knows who is reading it.
pub fn in_every_language(code: &str, params: &[(&str, &str)]) -> String {
    in_every_language_from(dictionary, code, params)
}

/// `in_every_language`, from a module's own dictionary.
pub fn in_every_language_from(
    dictionary: fn(&str) -> &'static str,
    code: &str,
    params: &[(&str, &str)],
) -> String {
    registry()
        .in_every_language()
        .iter()
        .map(|language| say_from(dictionary, language, code, params))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    const ENGLISH: &str = "[[language]]\ntag = \"en\"\nendonym = \"English\"\ndirection = \"ltr\"\nplurals = [\"one\", \"other\"]\nstatus = \"shipped\"\n";

    /// A registry of English and one more entry, written as the file writes it.
    fn with(entry: &str) -> Result<Registry, RegistryError> {
        Registry::parse(&format!("in_every_language = [\"en\"]\n{ENGLISH}\n{entry}"))
    }

    /// A Portuguese and a Brazilian Portuguese of the test's own, beside a
    /// Spanish that is on no chain of theirs: the shipped registry has none of
    /// them (spec 210, the owner: three languages ship).
    const FIXTURE: &str = r#"
in_every_language = ["en"]

[[language]]
tag = "en"
endonym = "English"
direction = "ltr"
plurals = ["one", "other"]
status = "shipped"

[[language]]
tag = "pt"
endonym = "Portugues"
direction = "ltr"
plurals = ["one", "many", "other"]
status = "beta"

[[language]]
tag = "pt-BR"
endonym = "Portugues do Brasil"
direction = "ltr"
plurals = ["one", "many", "other"]
parent = "pt"
status = "beta"

[[language]]
tag = "es"
endonym = "Espanol"
direction = "ltr"
plurals = ["one", "many", "other"]
status = "beta"
"#;

    fn fixture() -> Registry {
        Registry::parse(FIXTURE).expect("the fixture registry parses")
    }

    #[test]
    fn the_shipped_registry_is_the_three_languages() {
        let registry = registry();
        let tags: Vec<&str> = registry.locales().iter().map(|l| l.tag.as_str()).collect();
        assert_eq!(tags, ["en", "tr", "de"]);
        assert_eq!(
            LANGUAGES,
            ["en", "tr", "de"],
            "build.rs writes the shipped tags"
        );
        assert!(
            registry
                .locales()
                .iter()
                .all(|l| l.status == Status::Shipped)
        );
        assert!(
            registry
                .locales()
                .iter()
                .all(|l| l.direction == Direction::Ltr)
        );
        assert_eq!(registry.in_every_language(), ["tr", "en", "de"]);
        assert_eq!(
            registry.find("de").map(|l| l.endonym.as_str()),
            Some("Deutsch")
        );
        assert_eq!(registry.root().tag, "en");
    }

    #[test]
    fn a_good_registry_parses_with_every_field() {
        let registry = fixture();
        let brazil = registry.find("pt-br").expect("found in any case");
        assert_eq!(brazil.tag, "pt-BR");
        assert_eq!(brazil.endonym, "Portugues do Brasil");
        assert_eq!(brazil.parent.as_deref(), Some("pt"));
        assert_eq!(brazil.status, Status::Beta);
        assert_eq!(brazil.plurals, ["one", "many", "other"]);
        assert!(with("[[language]]\ntag = \"ar\"\nendonym = \"Arabic\"\ndirection = \"rtl\"\nplurals = [\"zero\", \"one\", \"two\", \"few\", \"many\", \"other\"]\nstatus = \"beta\"\n")
            .is_ok_and(|r| r.find("ar").is_some_and(|l| l.direction == Direction::Rtl)));
    }

    #[test]
    fn a_malformed_registry_is_refused() {
        let entry = |fields: &str| format!("[[language]]\n{fields}\n");
        let good = "tag = \"fr\"\nendonym = \"Francais\"\ndirection = \"ltr\"\nplurals = [\"one\", \"many\", \"other\"]\nstatus = \"beta\"";
        assert!(with(&entry(good)).is_ok(), "the base entry is good");
        let broken = [
            ("not toml", "[[language]\ntag ="),
            ("no tag", "endonym = \"x\""),
            ("bad tag", "tag = \"french_\""),
            ("two letters cut", "tag = \"f\""),
            (
                "no endonym",
                "tag = \"fr\"\ndirection = \"ltr\"\nplurals = [\"other\"]\nstatus = \"beta\"",
            ),
            ("bad direction", &good.replace("\"ltr\"", "\"up\"")),
            ("bad status", &good.replace("\"beta\"", "\"done\"")),
            ("bad plural", &good.replace("\"many\"", "\"lots\"")),
            ("no other", &good.replace(", \"other\"", "")),
            ("plural twice", &good.replace("\"many\"", "\"one\"")),
            ("unknown key", &format!("{good}\nflag = \"fr\"")),
        ];
        for (why, fields) in broken {
            let text = if why == "not toml" {
                fields.to_string()
            } else {
                entry(fields)
            };
            assert!(with(&text).is_err(), "{why} was accepted");
        }
        assert!(
            Registry::parse("in_every_language = []\n").is_err(),
            "no languages"
        );
        assert!(
            Registry::parse(&format!(
                "in_every_language = [\"en\"]\n{ENGLISH}\nextra = 1\n"
            ))
            .is_err(),
            "an unknown top-level key"
        );
    }

    #[test]
    fn a_tag_written_twice_is_refused() {
        let twice = with(&ENGLISH.replace("English", "English again"));
        assert_eq!(
            twice.err().map(|e| e.0),
            Some("en is written twice".to_string())
        );
        let cased = with(&ENGLISH.replace("\"en\"", "\"EN\""));
        assert!(cased.is_err(), "a tag is one tag in any case");
    }

    #[test]
    fn a_parent_the_registry_does_not_name_is_refused() {
        let orphan = FIXTURE.replace("parent = \"pt\"", "parent = \"pt-PT\"");
        assert_eq!(
            Registry::parse(&orphan).err().map(|e| e.0),
            Some("pt-BR: parent pt-PT is not in the registry".to_string())
        );
        let circle = FIXTURE.replace(
            "tag = \"pt\"\nendonym = \"Portugues\"",
            "tag = \"pt\"\nparent = \"pt-BR\"\nendonym = \"Portugues\"",
        );
        assert!(Registry::parse(&circle).is_err(), "a circle of parents");
        let english_with_parent = FIXTURE.replacen(
            "status = \"shipped\"",
            "status = \"shipped\"\nparent = \"es\"",
            1,
        );
        assert!(
            Registry::parse(&english_with_parent).is_err(),
            "en ends every chain"
        );
    }

    #[test]
    fn every_shipped_language_is_in_the_mail_order_once() {
        let fr = "[[language]]\ntag = \"fr\"\nendonym = \"F\"\ndirection = \"ltr\"\nplurals = [\"other\"]\nstatus = \"shipped\"\n";
        assert!(
            with(fr).is_err(),
            "a shipped fr missing from in_every_language"
        );
        let beta = fr.replace("shipped", "beta");
        assert!(with(&beta).is_ok(), "a beta language is in no mail");
        let twice = format!("in_every_language = [\"en\", \"en\"]\n{ENGLISH}");
        assert!(Registry::parse(&twice).is_err());
        let stranger = format!("in_every_language = [\"en\", \"xx\"]\n{ENGLISH}");
        assert!(Registry::parse(&stranger).is_err());
        assert!(Registry::parse(ENGLISH).is_err(), "no in_every_language");
    }

    #[test]
    fn negotiate_matches_a_whole_tag() {
        let tag = |x: Option<&str>, accept: Option<&str>| negotiate(x, accept).tag.as_str();
        assert_eq!(tag(None, Some("de")), "de");
        assert_eq!(tag(None, Some("TR")), "tr");
        let fixture = fixture();
        assert_eq!(fixture.negotiate(None, Some("pt-BR")).tag, "pt-BR");
        assert_eq!(fixture.negotiate(None, Some("pt-br")).tag, "pt-BR");
        assert_eq!(fixture.negotiate(None, Some("pt_BR")).tag, "pt-BR");
        assert_eq!(fixture.negotiate(None, Some("pt")).tag, "pt");
    }

    #[test]
    fn negotiate_falls_from_a_region_to_its_language() {
        assert_eq!(negotiate(None, Some("de-CH")).tag, "de");
        assert_eq!(negotiate(None, Some("tr-TR")).tag, "tr");
        assert_eq!(negotiate(None, Some("en-x-test")).tag, "en");
        let fixture = fixture();
        assert_eq!(fixture.negotiate(None, Some("pt-PT")).tag, "pt");
        assert_eq!(fixture.negotiate(None, Some("pt-BR-x-a")).tag, "pt-BR");
    }

    #[test]
    fn negotiate_honours_q_values() {
        let tag = |accept: &str| negotiate(None, Some(accept)).tag.as_str();
        assert_eq!(tag("en;q=0.5, tr;q=0.9"), "tr");
        assert_eq!(tag("de;q=0.1, fr, tr;q=0.2"), "tr");
        assert_eq!(
            tag("tr;q=0, de"),
            "de",
            "q=0 is a language the reader refuses"
        );
        assert_eq!(
            tag("tr;q=0.8, de;q=0.8"),
            "tr",
            "a tie keeps the list's order"
        );
        assert_eq!(tag("tr;q=1.0, de;q=0.999"), "tr");
        assert_eq!(tag("de; q=0.3, tr ; Q=0.7"), "tr");
        assert_eq!(
            tag("de;q=junk, tr;q=0.7"),
            "de",
            "a q that is not one counts as 1"
        );
    }

    #[test]
    fn negotiate_answers_english_for_what_it_cannot_place() {
        let tag = |x: Option<&str>, accept: Option<&str>| negotiate(x, accept).tag.as_str();
        assert_eq!(tag(None, None), "en");
        assert_eq!(tag(None, Some("")), "en");
        assert_eq!(tag(None, Some("*")), "en");
        assert_eq!(tag(None, Some("fr-FR, pt;q=0.5")), "en");
        assert_eq!(tag(Some("xx"), Some("zz")), "en");
        assert_eq!(fixture().negotiate(None, Some("fr")).tag, "en");
    }

    #[test]
    fn x_xl_language_comes_before_accept_language() {
        let tag = |x: Option<&str>, accept: Option<&str>| negotiate(x, accept).tag.as_str();
        assert_eq!(tag(Some("de"), Some("tr")), "de");
        assert_eq!(tag(Some("en"), Some("tr;q=1")), "en");
        assert_eq!(
            tag(Some("fr"), Some("tr")),
            "tr",
            "a client's language this build lacks"
        );
        let mut headers = http::HeaderMap::new();
        headers.insert("accept-language", http::HeaderValue::from_static("tr"));
        assert_eq!(negotiate_request(&headers).tag, "tr");
        assert_eq!(negotiate_browser(&headers).tag, "tr");
        headers.insert("x-xl-language", http::HeaderValue::from_static("de"));
        assert_eq!(negotiate_request(&headers).tag, "de");
        assert_eq!(
            negotiate_browser(&headers).tag,
            "tr",
            "a page reads the browser alone"
        );
    }

    // Spec 210, Design 3: person > workspace > device > en, one test a step.
    #[test]
    fn a_person_set_wins_over_workspace_and_device() {
        let tag = |person, workspace, x, accept| {
            negotiate_signed_in(person, workspace, x, accept)
                .tag
                .as_str()
        };
        assert_eq!(tag(Some("de"), Some("tr"), Some("en"), Some("tr")), "de");
        assert_eq!(tag(Some("tr"), None, Some("de"), Some("de")), "tr");
        let mut headers = http::HeaderMap::new();
        headers.insert("x-xl-language", http::HeaderValue::from_static("en"));
        headers.insert("accept-language", http::HeaderValue::from_static("en"));
        assert_eq!(
            negotiate_request_signed_in(Some("tr"), Some("de"), &headers).tag,
            "tr"
        );
    }

    #[test]
    fn a_workspace_set_and_a_person_unset_wins_over_the_device() {
        let tag =
            |workspace, x, accept| negotiate_signed_in(None, workspace, x, accept).tag.as_str();
        assert_eq!(tag(Some("de"), Some("tr"), Some("en")), "de");
        assert_eq!(tag(Some("tr"), None, Some("de")), "tr");
        let mut headers = http::HeaderMap::new();
        headers.insert("x-xl-language", http::HeaderValue::from_static("en"));
        assert_eq!(
            negotiate_request_signed_in(None, Some("de"), &headers).tag,
            "de"
        );
    }

    #[test]
    fn neither_set_the_device_decides_with_both_headers() {
        let tag = |x, accept| negotiate_signed_in(None, None, x, accept).tag.as_str();
        assert_eq!(tag(Some("de"), Some("tr")), "de", "x-xl-language first");
        assert_eq!(
            tag(None, Some("tr-TR,tr;q=0.9")),
            "tr",
            "then Accept-Language"
        );
        assert_eq!(
            tag(Some("fr"), Some("de")),
            "de",
            "a client tag this build lacks"
        );
        let mut headers = http::HeaderMap::new();
        headers.insert("accept-language", http::HeaderValue::from_static("de"));
        assert_eq!(negotiate_request_signed_in(None, None, &headers).tag, "de");
        headers.insert("x-xl-language", http::HeaderValue::from_static("tr"));
        assert_eq!(negotiate_request_signed_in(None, None, &headers).tag, "tr");
        assert_eq!(
            negotiate_request_signed_in(None, None, &headers).tag,
            negotiate_request(&headers).tag,
            "with nothing chosen a person reads as the device asks"
        );
    }

    #[test]
    fn nothing_usable_is_english() {
        let tag = |person, workspace, x, accept| {
            negotiate_signed_in(person, workspace, x, accept)
                .tag
                .as_str()
        };
        assert_eq!(tag(None, None, None, None), "en");
        assert_eq!(tag(Some("xx"), Some("zz"), Some("fr"), Some("*")), "en");
        assert_eq!(
            tag(Some("xx"), Some("tr"), None, None),
            "tr",
            "a stored tag the build cannot place is passed over"
        );
        assert_eq!(
            fixture()
                .negotiate_signed_in(Some("pt-BR-x-old"), None, Some("de"), None)
                .tag,
            "pt-BR",
            "a stored tag resolves as an asked one does"
        );
    }

    #[test]
    fn a_choice_is_a_tag_the_registry_knows_and_nothing_cut() {
        assert_eq!(known("de").map(|l| l.tag.as_str()), Some("de"));
        assert_eq!(known(" TR ").map(|l| l.tag.as_str()), Some("tr"));
        assert!(
            known("de-CH").is_none(),
            "a choice is kept whole or refused"
        );
        assert!(known("xx").is_none());
        assert!(known("").is_none());
    }

    #[test]
    fn a_word_walks_its_chain_and_no_other() {
        let fixture = fixture();
        assert_eq!(fixture.chain("pt-BR"), ["pt-BR", "pt", "en"]);
        assert_eq!(fixture.chain("pt-PT"), ["pt", "en"]);
        assert_eq!(fixture.chain("es"), ["es", "en"]);
        assert_eq!(fixture.chain("fr"), ["en"]);
        let table = |text: &str| -> toml::Table { toml::from_str(text).expect("a dictionary") };
        let words = [
            ("en", table("a = \"a en\"\nb = \"b en\"\nc = \"c en\"")),
            ("pt", table("a = \"a pt\"\nb = \"b pt\"")),
            ("pt-BR", table("a = \"a br\"")),
            (
                "es",
                table("a = \"a es\"\nb = \"b es\"\nc = \"c es\"\nd = \"d es\""),
            ),
        ];
        let say = |tag: &str, code: &str| {
            fixture.word(tag, |at| {
                let (_, words) = words.iter().find(|(language, _)| *language == at)?;
                words.get(code)?.as_str().map(str::to_string)
            })
        };
        assert_eq!(say("pt-BR", "a").as_deref(), Some("a br"));
        assert_eq!(
            say("pt-BR", "b").as_deref(),
            Some("b pt"),
            "missing in pt-BR: pt's"
        );
        assert_eq!(
            say("pt-BR", "c").as_deref(),
            Some("c en"),
            "missing in pt too: en's"
        );
        assert_eq!(
            say("pt-BR", "d"),
            None,
            "es has it, and es is off the chain"
        );
        assert_eq!(say("es", "d").as_deref(), Some("d es"));
    }

    /// The shipped dictionaries walk the same chain: a code Turkish lacks is
    /// English, never German.
    #[test]
    fn a_module_s_missing_word_is_its_english_one() {
        fn dictionary(language: &str) -> &'static str {
            match language {
                "tr" => "a = \"a tr\"",
                "de" => "a = \"a de\"\nb = \"b de\"",
                _ => "a = \"a en\"\nb = \"b en\"",
            }
        }
        assert_eq!(say_from(dictionary, "tr", "a", &[]), "a tr");
        assert_eq!(say_from(dictionary, "tr", "b", &[]), "b en");
        assert_eq!(say_from(dictionary, "de-CH", "b", &[]), "b de");
        assert_eq!(say_from(dictionary, "fr", "a", &[]), "a en");
        assert_eq!(
            say_from(dictionary, "tr", "z", &[]),
            "z",
            "a code nobody has is the code"
        );
        // A module with words in pt and none in pt-BR: its dictionary answers
        // English for pt-BR, and that English is not pt-BR's word.
        fn portuguese(language: &str) -> &'static str {
            match language {
                "pt" => "b = \"b pt\"",
                _ => "a = \"a en\"\nb = \"b en\"",
            }
        }
        let fixture = fixture();
        assert_eq!(say_along(&fixture, portuguese, "pt-BR", "b", &[]), "b pt");
        assert_eq!(say_along(&fixture, portuguese, "pt-BR", "a", &[]), "a en");
        let order = in_every_language_from(dictionary, "a", &[]);
        assert_eq!(order, "a tr\n\n---\n\na en\n\n---\n\na de");
    }

    /// A dictionary line may be an ICU plural (issue #23), found along the
    /// chain like any word; a line of `{name}` holes alone reads exactly as it
    /// did, and a line `message::format` refuses is filled the old way rather
    /// than shown as nothing.
    #[test]
    fn a_plural_line_renders_and_a_plain_one_is_unchanged() {
        fn dictionary(language: &str) -> &'static str {
            match language {
                "pt" => "files = \"{n, plural, one {# arquivo} other {# arquivos}}\"",
                _ => concat!(
                    "files = \"{n, plural, one {# file} other {# files}}\"\n",
                    "hello = \"Hello {name}, {name}! { id: input.id } {missing}\"\n",
                    "broken = \"{n, plural, one {# file}} for {name}\"\n",
                ),
            }
        }
        let fixture = fixture();
        let files = |language, n| say_along(&fixture, dictionary, language, "files", &[("n", n)]);
        assert_eq!(files("en", "1"), "1 file");
        assert_eq!(files("en", "3"), "3 files");
        assert_eq!(files("pt-BR", "2"), "2 arquivos");
        assert_eq!(
            say_along(&fixture, dictionary, "en", "hello", &[("name", "Ada")]),
            "Hello Ada, Ada! { id: input.id } {missing}"
        );
        assert_eq!(
            say_along(&fixture, dictionary, "en", "broken", &[("name", "Ada")]),
            "{n, plural, one {# file}} for Ada",
            "a line with no `other` falls back to the plain fill"
        );
    }

    /// Only a line the dictionary has is read as an ICU message: a key it
    /// does not have is the code, filled the plain way as before.
    #[test]
    fn a_missing_key_is_its_code_filled_the_plain_way() {
        fn dictionary(_language: &str) -> &'static str {
            "files = \"{n, plural, one {# file} other {# files}}\""
        }
        let fixture = fixture();
        let code = "no.such.{n, plural, other {# x}}";
        assert_eq!(
            say_along(&fixture, dictionary, "en", code, &[("n", "3")]),
            code,
            "the code is not parsed as a pattern"
        );
        assert_eq!(
            say_along(&fixture, dictionary, "en", "no.such.{n}", &[("n", "3")]),
            "no.such.3"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_defines_exactly_the_same_codes() {
        // A code that exists in one language and not another is a blank label
        // in production. It is cheap to catch here and expensive to notice
        // there.
        let codes = |text: &str| {
            let table: toml::Table = toml::from_str(text).expect("valid dictionary");
            let mut keys: Vec<String> = table.keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(
            codes(EN),
            codes(TR),
            "the dictionaries must define the same codes"
        );
        assert_eq!(
            codes(EN),
            codes(DE),
            "the dictionaries must define the same codes"
        );
        assert!(!codes(EN).is_empty());
    }

    /// The platform's dictionary has no code of the laboratory's (spec 207
    /// step 2.1): its menu group and its front-page words are in the
    /// laboratory vertical's own dictionary, which the server merges through
    /// the kind registry, and a refusal naming kinds takes them as `{known}`.
    #[test]
    fn the_platform_dictionary_has_no_code_of_the_laboratory_s() {
        for (name, text) in [("en", EN), ("tr", TR), ("de", DE)] {
            let table: toml::Table = toml::from_str(text).expect("valid dictionary");
            let theirs: Vec<&String> = table
                .keys()
                .filter(|code| code.contains("laboratory") || *code == "demo.action.start")
                .collect();
            assert!(theirs.is_empty(), "{name}: {theirs:?}");
            let refusal = table
                .get("tenant.no_such_vertical")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            assert!(
                refusal.contains("{known}") && !refusal.to_lowercase().contains("laborat"),
                "{name}: {refusal}"
            );
        }
    }

    /// A choose card for a table with no kind word, and a report whose period
    /// is tomorrow, show a word in every language (spec 148 audit, lows 5 and 7).
    #[test]
    fn a_missing_kind_and_tomorrow_are_words() {
        let mut words = Vec::new();
        for (name, text) in [("en", EN), ("tr", TR), ("de", DE)] {
            let table: toml::Table = toml::from_str(text).expect("valid dictionary");
            for code in ["helper.kind.record", "report.period.tomorrow"] {
                let word = table
                    .get(code)
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                assert!(
                    !word.is_empty()
                        && word != code
                        && !word.starts_with("helper.")
                        && !word.starts_with("report."),
                    "{name} shows a key for {code}: {word:?}"
                );
                words.push(word.to_string());
            }
        }
        assert!(
            words
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == words.len(),
            "the three languages share a word: {words:?}"
        );
    }

    /// The pricing page says the published amounts are exclusive of VAT,
    /// in the three words spec 145 names (question 6).
    #[test]
    fn the_pricing_page_names_vat_beside_the_amount() {
        assert_eq!(say("tr", "site.price.vat", &[]), "+ KDV");
        assert_eq!(say("en", "site.price.vat", &[]), "+ VAT");
        assert_eq!(say("de", "site.price.vat", &[]), "zzgl. MwSt.");
    }

    // turkish-on-purpose: the singular sentences are what a reader of each
    // language is shown for one day and one record, and this test names them.
    #[test]
    fn one_day_and_one_record_are_singular_in_every_language() {
        let cases = [
            ("en", "shell.text.trial.one", "1", "Trial: 1 day left"),
            ("en", "shell.text.trial", "30", "Trial: 30 days left"),
            ("de", "shell.text.trial.one", "1", "Test: noch 1 Tag"),
            ("de", "shell.text.trial", "30", "Test: noch 30 Tage"),
            ("tr", "shell.text.trial.one", "1", "Deneme: 1 gün kaldı"),
            ("tr", "shell.text.trial", "30", "Deneme: 30 gün kaldı"),
        ];
        for (language, code, days, sentence) in cases {
            assert_eq!(
                say(language, code, &[("days", days)]),
                sentence,
                "{language} {code}"
            );
        }
        let records = [
            (
                "en",
                "approvals.one_waiting",
                "1",
                "1 record is changed once a second person approves it.",
            ),
            (
                "en",
                "approvals.many_waiting",
                "2",
                "2 records are changed once a second person approves it.",
            ),
            (
                "de",
                "approvals.one_waiting",
                "1",
                "1 Datensatz wird geändert, sobald eine zweite Person zustimmt.",
            ),
            (
                "de",
                "approvals.many_waiting",
                "2",
                "2 Datensätze werden geändert, sobald eine zweite Person zustimmt.",
            ),
            (
                "tr",
                "approvals.one_waiting",
                "1",
                "1 kayıt, ikinci bir kişi onaylayınca değiştirilir.",
            ),
            (
                "tr",
                "approvals.many_waiting",
                "2",
                "2 kayıt, ikinci bir kişi onaylayınca değiştirilir.",
            ),
        ];
        for (language, code, count, sentence) in records {
            assert_eq!(
                say(language, code, &[("count", count)]),
                sentence,
                "{language} {code}"
            );
        }
        let door = include_str!("../../door/src/http/drawn.rs");
        let approval = include_str!("approval.rs");
        assert!(
            door.contains("shell.text.trial.one"),
            "a trial of one day still uses the plural banner"
        );
        assert!(
            approval.contains("approvals.one_waiting"),
            "one record still waits in the plural"
        );
    }

    // turkish-on-purpose: the dotted and the dotless I are the two spellings
    // of the name this test has to write.
    #[test]
    fn a_search_finds_a_turkish_name_under_either_i() {
        assert_eq!(fold_key("Işık"), fold_key("ışık"));
        assert_eq!(fold_key("İstanbul"), fold_key("istanbul"));
        assert_eq!(fold_key("Invoice"), fold_key("invoice"));
        assert!(fold_key("Işık").contains(&fold_key("ışık")));
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for file in [
            "modules/assets/src/categories.rs",
            "modules/expense/src/categories.rs",
            "modules/crm/src/pipeline/stages.rs",
            "modules/attendance/src/actions.rs",
        ] {
            let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
            assert!(
                text.contains("i18n::fold_key") && !text.contains("to_lowercase"),
                "{file} still folds a search with the English lower case"
            );
        }
        let palette =
            std::fs::read_to_string(root.join("apps/web/src/palette.tsx")).unwrap_or_default();
        assert!(
            palette.contains("foldKey") && !palette.contains("toLocaleLowerCase"),
            "the palette still folds a search with the browser's locale"
        );
    }

    // turkish-on-purpose: the Turkish sentence is what is measured.
    #[test]
    fn updating_is_said_in_every_language() {
        assert_eq!(say("en", "updating", &[]), "updating, back in a minute");
        assert_eq!(
            say("tr", "updating", &[]),
            "güncelleniyor, bir dakika içinde döner"
        );
        assert_eq!(
            say("de", "updating", &[]),
            "wird aktualisiert, in einer Minute wieder da"
        );
    }

    #[test]
    fn an_unknown_language_still_answers() {
        assert_eq!(dictionary("fr"), EN);
        assert_eq!(dictionary("tr"), TR);
        assert_eq!(dictionary("de"), DE);
    }
}
