//! A letter's file that cannot be kept for what it is, and the note kept in
//! its place.
//!
//! A file can be refused for where it is kept (the store is full or away, the
//! database is busy) or for what it is. The first passes by itself, so the
//! caller gives the work back and tries again. The second is refused again on
//! every try: a letter that waits for it never lands, and nobody learns why.
//! A letter's file refused for what it is is left out, and a small text file
//! named after it, holding the refusal's own sentence, is kept on the record
//! instead. The refused bytes are never stored: the picture check exists so
//! that nothing keeps a photo's location by accident.

use crate::db::{Handle, TenantId};
use crate::error::{AppError, Result};

use super::{Attachment, NewAttachment, Store, attach_once};

/// The codes [`super::attach`] and [`attach_once`] answer for what a file is
/// (its content, its name or its size) rather than for where it is kept. One
/// today: a JPEG, PNG or WebP whose structure cannot be followed. Neither sets
/// a limit on a file's name or its size; a caller that does refuses before it
/// attaches.
pub const REFUSED_FOR_WHAT_IT_IS: &[&str] = &["files.picture_unreadable"];

/// Whether attaching refused this file for what it is, so the same bytes are
/// refused again on every try.
pub fn refused_for_what_it_is(err: &AppError) -> bool {
    REFUSED_FOR_WHAT_IT_IS.contains(&err.code.as_str())
}

/// One file of a letter, as it was kept.
#[derive(Debug, Clone)]
pub struct Kept {
    /// The file, or the note kept in its place.
    pub attachment: Attachment,
    /// Whether it was attached now, rather than by an earlier read.
    pub now: bool,
    /// The refusal's code when the file was left out and `attachment` is the
    /// note.
    pub left_out: Option<String>,
}

/// [`attach_once`], with a file refused for what it is left out: in its place
/// the record gets `<name>.txt`, holding the refusal's sentence in the
/// workspace's language (in every language the shell ships when the
/// workspace chose none) and the file's name. The note is attached once too,
/// so a letter read again does not gain a second one. Any other refusal is
/// answered as it is, for the caller to give the letter back.
pub async fn attach_once_or_note(
    handle: &Handle,
    store: &Store,
    tenant: &TenantId,
    actor: &str,
    file: NewAttachment<'_>,
) -> Result<Kept> {
    let name = file.name;
    let about = file.about.clone();
    let retention = file.retention;
    let refused = match attach_once(handle, store, tenant, actor, file).await {
        Ok((attachment, now)) => {
            return Ok(Kept {
                attachment,
                now,
                left_out: None,
            });
        }
        Err(err) if refused_for_what_it_is(&err) => err,
        Err(err) => return Err(err),
    };
    tracing::info!(code = %refused.code, "a file of a letter was left out and a note kept in its place");
    let language = crate::language::of_workspace(handle).await?;
    let note_name = format!("{name}.txt");
    let (attachment, now) = attach_once(
        handle,
        store,
        tenant,
        actor,
        NewAttachment {
            name: &note_name,
            content_type: "text/plain",
            bytes: note_text(language.as_deref(), &refused, name).into_bytes(),
            about,
            retention,
        },
    )
    .await?;
    Ok(Kept {
        attachment,
        now,
        left_out: Some(refused.code),
    })
}

/// What the note says: the refusal's sentence, then the name of the file it
/// is about.
fn note_text(language: Option<&str>, refused: &AppError, name: &str) -> String {
    let params: Vec<(&str, &str)> = refused
        .params
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let sentence = match language {
        Some(language) => crate::i18n::say(language, &refused.code, &params),
        None => crate::i18n::in_every_language(&refused.code, &params),
    };
    format!("{sentence}\n\n{name}\n")
}

#[cfg(test)]
mod tests {
    use super::{REFUSED_FOR_WHAT_IT_IS, note_text, refused_for_what_it_is};
    use crate::error::AppError;

    /// Every refusal for what a file is has a sentence in each shipped
    /// language, or the note would say a code.
    #[test]
    fn every_refusal_for_what_a_file_is_has_a_sentence() {
        for code in REFUSED_FOR_WHAT_IT_IS {
            for language in ["tr", "en", "de"] {
                let said = crate::i18n::say(language, code, &[]);
                assert_ne!(said, *code, "{language} has no sentence for {code}");
            }
        }
    }

    #[test]
    fn a_store_or_database_failure_is_not_a_refusal_for_what_a_file_is() {
        assert!(refused_for_what_it_is(&AppError::new(
            "files.picture_unreadable"
        )));
        for code in ["files.not_written", "db.busy", "db.unexpected"] {
            assert!(!refused_for_what_it_is(&AppError::internal(code)), "{code}");
        }
    }

    #[test]
    fn the_note_names_the_file_after_the_sentence() {
        let refused = AppError::new("files.picture_unreadable");
        let note = note_text(Some("en"), &refused, "photo.jpg");
        assert_eq!(
            note,
            "That picture could not be read, so it was not kept.\n\nphoto.jpg\n"
        );
        let every = note_text(None, &refused, "photo.jpg");
        for language in ["tr", "en", "de"] {
            let sentence = crate::i18n::say(language, "files.picture_unreadable", &[]);
            assert!(every.contains(&sentence), "{every}");
        }
    }
}
