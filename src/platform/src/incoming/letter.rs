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
        for addr in header.mailboxes() {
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

#[cfg(test)]
mod tests {
    use super::{clean_id, locals_of};

    #[test]
    fn clean_id_reads_unterminated_header_and_rejects_malformed_name() {
        let parsed = mail_parser::MessageParser::default()
            .parse_headers(b"Message-ID: <no-eol@example.com>")
            .expect("header without trailing newline");
        assert_eq!(clean_id(&parsed).as_deref(), Some("no-eol@example.com"));

        let spoofed = mail_parser::MessageParser::default()
            .parse_headers(b"Message -ID: <bad@example.com>\r\n\r\n")
            .expect("header block");
        assert_eq!(clean_id(&spoofed), None);

        assert!(
            mail_parser::MessageParser::default()
                .parse(b"just plain text with no header or blank line")
                .is_none()
        );
    }

    #[test]
    fn locals_of_flattens_groups_and_skips_control_character_addresses() {
        let raw = concat!(
            "To: Team: Sales <sales@acme.test>, support@acme.test;\r\n",
            "Cc: ops@(comment)acme.test, victim@bank.example\r@attacker.example, ",
            "\"quoted user\"@acme.test\r\n",
            "\r\n",
            "Body.\r\n",
        );
        let message = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .expect("message");
        assert_eq!(
            locals_of(&message),
            vec!["sales", "support", "ops", "\"quoted user\""]
        );
    }
}
