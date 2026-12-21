pub(super) fn digest_bytes(bytes: &[u8]) -> String {
    hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes))
}

pub(super) fn message_id_of(message: &mail_parser::Message<'_>, bytes: &[u8]) -> String {
    clean_id(message).unwrap_or_else(|| digest_bytes(bytes))
}

pub(super) fn clean_id(message: &mail_parser::Message<'_>) -> Option<String> {
    let raw = message
        .message_id()
        .map(str::trim)
        .map(|id| id.trim_matches(|c| c == '<' || c == '>').trim())
        .filter(|id| !id.is_empty());
    match raw {
        Some(id) if id.len() <= 500 && !id.chars().any(char::is_control) => Some(id.to_string()),
        _ => None,
    }
}

pub(super) fn locals_of(message: &mail_parser::Message<'_>) -> Vec<String> {
    let mut locals = Vec::new();
    for header in [message.to(), message.cc()].into_iter().flatten() {
        for addr in header.iter() {
            let Some(address) = addr.address() else {
                continue;
            };
            let Some(local) = address.split('@').next() else {
                continue;
            };
            let local = local.trim().to_ascii_lowercase();
            if !local.is_empty() {
                locals.push(local);
            }
        }
    }
    locals
}
