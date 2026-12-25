/// The end of a Turkish suffix written with an apostrophe (`Ahmet'in`,
/// `Ada Kafe'ye`), or the name's own end when there is none.
pub fn suffix_end(text: &str, end: usize) -> usize {
    let mut chars = text[end..].char_indices();
    let Some((_, quote)) = chars.next() else {
        return end;
    };
    if quote != '\'' && quote != '’' && quote != '`' {
        return end;
    }
    let mut at = end;
    for (index, ch) in chars {
        if !ch.is_alphabetic() {
            break;
        }
        at = end + index + ch.len_utf8();
    }
    at
}

/// The condition a list adds when it is asked for a whole name (`named`, for
/// a list in its module's `answers_by_name`). The table keeps `name_key`, an
/// indexed `fn::name_key` of what the list calls a row. The empty key is a name
/// no key can tell, and `NONE` a row its own guard kept from being given one:
/// both are answered for the caller to compare.
pub const NAMED: &str = "name_key IN [$name_key, $bare_name_key, '', NONE]";

/// What [`NAMED`] binds: the name's key, and the key of the name without a
/// Turkish suffix after its last apostrophe.
pub fn named_binds(name: &str) -> [(&'static str, serde_json::Value); 2] {
    let bare = name
        .rfind(['\'', '’', '`'])
        .filter(|&at| suffix_end(name, at) == name.len())
        .map_or(name, |at| &name[..at]);
    [
        ("name_key", key(name).into()),
        ("bare_name_key", key(bare).into()),
    ]
}

/// `fn::name_key` for a name somebody asks for, in its composed spelling. A
/// name the database gives the empty key has one here that no row holds.
pub fn key(name: &str) -> String {
    crate::i18n::fold_key(&name.replace("i\u{307}", "i"))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\u{3C2}', "\u{3C3}")
}
