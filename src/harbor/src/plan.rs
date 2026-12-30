//! The wizard's five answers, and what makes an answer usable.
//!
//! The plan is the answers plus a release; this module is the half a person
//! types, which is why the wizard can be tested with no release and no
//! terminal (spec 147, task 2).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{DEFAULT_BACKUP_DIR, DEFAULT_DOMAIN, DEFAULT_EMAIL, DEFAULT_INSTALL_DIR};

/// The two languages this slice speaks.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// English.
    #[default]
    En,
    /// Turkish.
    Tr,
}

impl Language {
    /// The code used in a dictionary's name and on the command line.
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Tr => "tr",
        }
    }

    /// Read the code from a command line or a file, the way a person writes it.
    pub fn parse(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" => Some(Language::En),
            "tr" | "tr-tr" => Some(Language::Tr),
            _ => None,
        }
    }

    /// The machine's own language, as `LANG` says it: a Turkish machine opens
    /// the wizard in Turkish.
    pub fn from_locale(locale: &str) -> Self {
        if locale.trim().to_ascii_lowercase().starts_with("tr") {
            Language::Tr
        } else {
            Language::En
        }
    }
}

/// One of the wizard's five answers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// The name people reach the stack at.
    Domain,
    /// Where the certificate is registered.
    Email,
    /// Where the stack is written.
    InstallDir,
    /// Where backups go.
    BackupDir,
}

impl Field {
    /// The word a dictionary uses.
    pub fn code(self) -> &'static str {
        match self {
            Field::Domain => "domain",
            Field::Email => "email",
            Field::InstallDir => "install_dir",
            Field::BackupDir => "backup_dir",
        }
    }
}

/// An answer that cannot be used, with a code a screen translates.
#[must_use]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldError {
    /// Which answer.
    pub field: Field,
    /// `domain.empty`, `email.invalid`, `path.relative` …
    pub code: String,
}

/// The wizard's five answers, each with a default.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Answers {
    /// The name people reach the stack at, such as `xl.example.com`.
    pub domain: String,
    /// Where the certificate is registered.
    pub email: String,
    /// Where the compose project and its secrets are written.
    pub install_dir: PathBuf,
    /// Where backups go.
    pub backup_dir: PathBuf,
    /// Which language the screens speak.
    pub language: Language,
}

impl Default for Answers {
    fn default() -> Self {
        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default();
        Self {
            domain: DEFAULT_DOMAIN.into(),
            email: DEFAULT_EMAIL.into(),
            install_dir: PathBuf::from(DEFAULT_INSTALL_DIR),
            backup_dir: PathBuf::from(DEFAULT_BACKUP_DIR),
            language: Language::from_locale(&locale),
        }
    }
}

impl Answers {
    /// The answers trimmed of the spaces a person types by accident.
    pub fn trimmed(&self) -> Self {
        Self {
            domain: self.domain.trim().to_string(),
            email: self.email.trim().to_string(),
            install_dir: self.install_dir.clone(),
            backup_dir: self.backup_dir.clone(),
            language: self.language,
        }
    }

    /// Every answer that cannot be used. Empty means the plan can be made.
    pub fn validate(&self) -> Vec<FieldError> {
        let mut errors = Vec::new();
        let domain = self.domain.trim();
        if domain.is_empty() {
            errors.push(field_error(Field::Domain, "domain.empty"));
        } else if domain.contains("://")
            || domain.contains('/')
            || domain.contains(char::is_whitespace)
            || (!domain.contains('.') && domain != "localhost")
        {
            errors.push(field_error(Field::Domain, "domain.invalid"));
        }
        if !is_email(self.email.trim()) {
            errors.push(field_error(Field::Email, "email.invalid"));
        }
        if !full_path(&self.install_dir) {
            errors.push(field_error(Field::InstallDir, "path.relative"));
        }
        if !full_path(&self.backup_dir) {
            errors.push(field_error(Field::BackupDir, "path.relative"));
        }
        errors
    }
}

pub(crate) fn check_folders(install: &Path, backup: &Path) -> Result<(), crate::Error> {
    if !full_path(install) || !full_path(backup) {
        return Err(crate::Error::Plan(
            "the install and backup folders must be full paths".into(),
        ));
    }
    Ok(())
}

fn full_path(path: &Path) -> bool {
    path.is_absolute() && rooted_on_disk(path, cfg!(windows))
}

// Windows also calls network and device prefixes absolute. Install and
// backup folders need a drive. Only inspect ASCII, leaving the name intact.
fn rooted_on_disk(path: &Path, windows: bool) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    if !windows {
        return bytes.starts_with(b"/");
    }
    let verbatim = bytes.strip_prefix(br"\\?\");
    matches!(verbatim.unwrap_or(bytes), [drive, b':', sep, ..]
        if drive.is_ascii_alphabetic() && (*sep == b'\\' || (verbatim.is_none() && *sep == b'/')))
}

fn field_error(field: Field, code: &str) -> FieldError {
    FieldError {
        field,
        code: code.to_string(),
    }
}

fn is_email(value: &str) -> bool {
    let Some((name, domain)) = value.split_once('@') else {
        return false;
    };
    !name.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_five_answers_are_checked_before_anything_is_written() {
        let answers = Answers {
            domain: "https://not a name".into(),
            email: "nobody".into(),
            ..Answers::default()
        };
        let errors = answers.validate();
        let codes: Vec<&str> = errors.iter().map(|error| error.code.as_str()).collect();
        assert!(codes.contains(&"domain.invalid"));
        assert!(codes.contains(&"email.invalid"));
    }

    #[test]
    fn a_default_plan_is_absolute_and_mail_shaped() {
        let answers = Answers::default();
        assert!(answers.validate().is_empty());
        assert!(answers.install_dir.is_absolute());
        assert!(answers.backup_dir.is_absolute());
    }

    #[test]
    fn install_and_backup_require_a_root_and_on_windows_a_drive() {
        for (name, unix, windows) in [
            ("/opt/xlarge", true, false),
            (r"C:\Program Files\Yerly XL", false, true),
            ("d:/backups", false, true),
            (r"\\?\D:\backups", false, true),
            (r"\\server\share", false, false),
            (r"\backups", false, false),
            ("C:backups", false, false),
            ("C:", false, false),
            (r"1:\bad", false, false),
            ("opt/xlarge", false, false),
            ("", false, false),
        ] {
            let path = Path::new(name);
            assert_eq!(rooted_on_disk(path, false), unix, "{name}");
            assert_eq!(rooted_on_disk(path, true), windows, "{name}");
            let answers = Answers {
                install_dir: path.into(),
                backup_dir: path.into(),
                ..Answers::default()
            };
            let valid = if cfg!(windows) { windows } else { unix };
            assert_eq!(check_folders(path, path).is_ok(), valid, "{name}");
            let expected = if valid {
                vec![]
            } else {
                vec![
                    field_error(Field::InstallDir, "path.relative"),
                    field_error(Field::BackupDir, "path.relative"),
                ]
            };
            assert_eq!(answers.validate(), expected, "{name}");
        }
    }

    #[test]
    fn a_relative_folder_is_refused() {
        let answers = Answers {
            install_dir: PathBuf::from("opt/yerly-xl"),
            ..Answers::default()
        };
        assert_eq!(answers.validate()[0].code, "path.relative");
    }

    #[test]
    fn localhost_is_a_name_a_wizard_accepts() {
        let answers = Answers {
            domain: "localhost".into(),
            ..Answers::default()
        };
        assert!(answers.validate().is_empty());
    }

    #[test]
    fn the_language_follows_the_code_and_the_locale() {
        assert_eq!(Language::parse("TR"), Some(Language::Tr));
        assert_eq!(Language::parse("en_GB"), None);
        assert_eq!(Language::parse("en"), Some(Language::En));
        assert_eq!(Language::from_locale("tr_TR.UTF-8"), Language::Tr);
        assert_eq!(Language::from_locale("de_DE.UTF-8"), Language::En);
    }
}
