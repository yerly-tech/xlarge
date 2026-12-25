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
