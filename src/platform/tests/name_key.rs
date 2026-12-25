//! A whole name is looked up by its key: the database computes the stored one
//! (`fn::name_key`) and Rust the asked one (`names::key`). A wrong key hides a
//! namesake, so every character that could make one is read here.

use std::collections::BTreeSet;

use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::i18n::LANGUAGES;
use xlarge_platform::names;
use xlarge_platform::registry::spoken::normal_form;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    Ok(handle)
}

async fn stored(handle: &Handle, names: &[String]) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for some in names.chunks(2_000) {
        let page: Vec<String> = handle
            .conn()
            .query("RETURN $names.map(|$name| fn::name_key($name))")
            .bind(("names", some.to_vec()))
            .await?
            .take(0)?;
        keys.extend(page);
    }
    Ok(keys)
}

#[tokio::test]
async fn the_database_and_rust_make_one_key() -> Result<()> {
    let handle = ready().await?;
    let nfc = ComposingNormalizer::new_nfc();
    let nfd = DecomposingNormalizer::new_nfd();
    // What a composed text never holds, or what joins or moves past the
    // character before it. A name with one of these has a second spelling.
    let mut second = BTreeSet::new();
    let mut chars = BTreeSet::new();
    for c in '\0'..=char::MAX {
        let text = c.to_string();
        let parts: Vec<char> = nfd.normalize(&text).chars().collect();
        if parts.len() > 1 {
            second.extend(parts[1..].iter().copied());
        }
        let moves = [format!("\u{301}{c}"), format!("{c}\u{334}")]
            .iter()
            .any(|text| nfc.normalize(text) != *text);
        if nfc.normalize(&text) != text || moves {
            second.insert(c);
        }
        let lowered = LANGUAGES
            .iter()
            .any(|language| normal_form(language, &text) != text);
        if lowered {
            chars.insert(c);
            chars.extend(
                LANGUAGES
                    .iter()
                    .flat_map(|language| normal_form(language, &text).chars().collect::<Vec<_>>()),
            );
        }
    }
    chars.extend(second.iter().copied());
    // The database refuses a string with a nought byte.
    chars.remove(&'\0');
    let chars: Vec<char> = chars.into_iter().collect();
    let names: Vec<String> = chars.iter().map(|c| format!("a{c}b")).collect();
    let keys = stored(&handle, &names).await?;
    let mut wrong = Vec::new();
    for ((c, name), kept) in chars.iter().zip(&names).zip(&keys) {
        if second.contains(c) {
            if !kept.is_empty() {
                wrong.push(format!("{:x} has a second spelling", u32::from(*c)));
            }
        } else if !kept.is_empty() {
            for language in LANGUAGES {
                if names::key(&normal_form(language, name)) != *kept {
                    wrong.push(format!("{:x} in {language}", u32::from(*c)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:?}", wrong.len());
    Ok(())
}

#[tokio::test]
async fn names_a_person_calls_the_same_have_one_key() -> Result<()> {
    let handle = ready().await?;
    // turkish-on-purpose: both I's, and the sigma that differs at a word's end.
    let names = [
        "İSTANBUL  Gıda",
        "istanbul gıda",
        "i\u{307}stanbul gida",
        "ΟΔΟΣ",
        "οδος",
        "οδοσ",
        "Mu\u{308}nchen",
    ]
    .map(String::from);
    let keys = stored(&handle, &names).await?;
    assert_eq!(keys[..3], ["istanbul gida"; 3].map(String::from));
    assert_eq!(keys[3], keys[4]);
    assert_eq!(keys[3], keys[5]);
    assert_eq!(keys[6], "", "no key can tell it");
    for (name, kept) in names[..6].iter().zip(&keys) {
        assert_eq!(names::key(name), *kept, "{name}");
    }
    let binds = |name| names::named_binds(name).map(|(_, key)| key);
    assert_eq!(binds("ada kafe'ye"), ["ada kafe'ye", "ada kafe"]);
    assert_eq!(binds("o'neil’e"), ["o'neil’e", "o'neil"]);
    assert_eq!(binds("depot 7' x"), ["depot 7' x", "depot 7' x"]);
    Ok(())
}
