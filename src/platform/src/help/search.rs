use super::*;

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
/// Text lowered the way its language lowers it. In Turkish a capital I is a
/// dotless ı and a capital İ an i; lowered any other way, "İNDİRİM" is a word
/// no stem of "indirim" matches.
pub fn lowered(lang: &str, text: &str) -> String {
    if lang != "tr" {
        return text.to_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            other => out.extend(other.to_lowercase()),
        }
    }
    out
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
/// Text in plain letters, as the index's `ascii` filter folds it: what a
/// person without a Turkish or German keyboard types.
fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            'ç' => out.push('c'),
            'ğ' => out.push('g'),
            'ı' | 'î' => out.push('i'),
            'ö' => out.push('o'),
            'ş' => out.push('s'),
            'ü' | 'û' => out.push('u'),
            'â' | 'ä' => out.push('a'),
            'ß' => out.push_str("ss"),
            other => out.push(other),
        }
    }
    out
}

/// The words of a query worth looking for, each once, in the order typed.
pub(super) fn words_of(lang: &str, query: &str) -> Vec<String> {
    let lowered = lowered(lang, query);
    let mut words: Vec<String> = Vec::new();
    for word in lowered.split(|c: char| !c.is_alphanumeric()) {
        if word.chars().count() >= SHORTEST_WORD
            && !asking_words(lang).contains(&folded(word).as_str())
            && !words.iter().any(|w| w == word)
        {
            words.push(word.to_string());
        }
        if words.len() == MOST_WORDS {
            break;
        }
    }
    words
}

// turkish-on-purpose: the words a Turkish question is asked with
/// The words a question is asked with rather than about, in plain letters:
/// "nasıl" is in every article ("Nasıl yapılır"), and a question that holds
/// it ranked every article alike, the one asked about last (measured with a
/// model in the building, spec 036).
fn asking_words(lang: &str) -> &'static [&'static str] {
    match lang {
        "tr" => &[
            "nasil",
            "nereden",
            "nerede",
            "neden",
            "niye",
            "hangi",
            "kim",
            "kimi",
            "kimin",
            "nedir",
            "icin",
            "gibi",
            "bir",
            "ile",
            "veya",
            "ben",
            "benim",
            "biz",
            "sen",
            "siz",
            "yapilir",
            "yaparim",
            "yapabilirim",
        ],
        "de" => &[
            "wie", "was", "wer", "welche", "welcher", "welches", "warum", "der", "die", "das",
            "und", "fur", "fuer", "mit", "ich", "kann", "mein", "meine", "einen", "eine",
        ],
        _ => &[
            "how", "what", "where", "who", "which", "why", "the", "and", "for", "with", "can",
            "does", "you", "your", "mine",
        ],
    }
}
// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
/// A query word brought down to the letters an article's word starts with.
///
/// Folded to plain letters first, so "faturayı" and "faturayi" are one word.
/// Turkish suffixes come off while the stem stays a word. From five letters
/// on, the last letter goes too: "kaydı" and "kaydetmek" meet at "kayd".
pub(super) fn root_of(lang: &str, word: &str) -> String {
    let folded = folded(&lowered(lang, word));
    let stripped = if lang == "tr" {
        strip_turkish(&folded)
    } else {
        folded
    };
    let letters = stripped.chars().count();
    if letters >= 5 {
        stripped.chars().take(letters - 1).collect()
    } else {
        stripped
    }
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
/// Suffixes a Turkish noun or verb takes, longest first, already folded to
/// plain letters. A stem shorter than the shortest searched word is kept
/// whole instead, so "fişi" can still find "fiş" and "al" is not a stem.
fn strip_turkish(word: &str) -> String {
    const SUFFIXES: &[&str] = &[
        "lerimi", "larimi", "lerini", "larini", "lerimiz", "larimiz", "leriniz", "lariniz",
        "lerim", "larim", "lerin", "larin", "leri", "lari", "ler", "lar", "mak", "mek", "den",
        "dan", "ten", "tan", "nin", "nun", "dir", "dur", "tir", "tur", "sin", "sun", "miz", "niz",
        "yi", "yu", "si", "su", "im", "um", "in", "un", "mi", "mu", "di", "du", "ti", "tu", "i",
        "u",
    ];
    let mut stem = word.to_string();
    for _ in 0..3 {
        let letters = stem.chars().count();
        let next = SUFFIXES.iter().find_map(|suffix| {
            let cut = suffix.chars().count();
            (letters > cut && letters - cut >= SHORTEST_WORD && stem.ends_with(suffix))
                .then(|| stem.chars().take(letters - cut).collect())
        });
        match next {
            Some(shorter) => stem = shorter,
            None => break,
        }
    }
    stem
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
/// Whether an article's word is the query's root, or either one starts the
/// other. "fatur" finds "fatura"; "numune" finds "numuneler".
pub(super) fn word_covers(word: &str, root: &str) -> bool {
    word.starts_with(root) || root.starts_with(word)
}

/// The words of an article's title or body, folded the way a query is.
pub(super) fn tokens(lang: &str, text: &str) -> Vec<String> {
    folded(&lowered(lang, text))
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= SHORTEST_WORD)
        .map(str::to_string)
        .collect()
}
