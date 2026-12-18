//! An internal name, the settings an IT person changes, and an import from another ERP
//! that stays a dry run until the yes (spec 182, task 11b).
//!
//! Harbor does not write the product database. An import calls a door, and
//! the door's commit is `erp_import.commit` only when the preview digest matches.
//! The Active Directory record is printed, and written only with a yes.
//! A password is a file path, never a value in the config file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::plan::Language;
use crate::strings;

/// How the name will be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// From the internet. A public certificate.
    Internet,
    /// Inside the office. `controls_dns` is the company's public DNS.
    Office {
        /// The company can publish a DNS-01 record for this name.
        controls_dns: bool,
    },
}

/// Which certificate that reach uses. DNS-01 is the recommended office route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Certificate {
    /// ACME over the open port.
    Public,
    /// DNS-01. No inbound port.
    Dns01,
    /// The internal CA.
    Internal,
}

impl Certificate {
    /// The i18n code for this choice.
    pub fn code(self) -> &'static str {
        match self {
            Certificate::Public => "harbor.name.public",
            Certificate::Dns01 => "harbor.name.dns01",
            Certificate::Internal => "harbor.name.internal",
        }
    }
}

/// The certificate for this reach. An office that controls its DNS is DNS-01.
pub fn certificate_for(reach: Reach) -> Certificate {
    match reach {
        Reach::Internet => Certificate::Public,
        Reach::Office { controls_dns: true } => Certificate::Dns01,
        Reach::Office {
            controls_dns: false,
        } => Certificate::Internal,
    }
}

/// One A record. `name` is `xl.example.com`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressRecord {
    /// The full name.
    pub name: String,
    /// The address it should resolve to, on this machine.
    pub address: String,
}

/// Writes a DNS record. A test keeps the calls. Nothing is resolved.
pub trait DnsWriter {
    /// Add one A record.
    fn add_a(&mut self, name: &str, address: &str) -> Result<(), String>;
}

/// The records a test asked for.
#[derive(Debug, Default)]
pub struct MemoryDns {
    /// `(name, address)` in the order they were asked.
    pub records: Vec<(String, String)>,
}

impl DnsWriter for MemoryDns {
    fn add_a(&mut self, name: &str, address: &str) -> Result<(), String> {
        self.records.push((name.to_string(), address.to_string()));
        Ok(())
    }
}

/// The PowerShell the office would run, and whether it was run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdPlan {
    /// `Add-DnsServerResourceRecordA ...`
    pub command: String,
    /// True only when `yes` was set and the writer was called.
    pub applied: bool,
}

/// Show the A record. Call `writer` only when `yes` is set.
pub fn active_directory(
    record: &AddressRecord,
    yes: bool,
    writer: &mut dyn DnsWriter,
) -> Result<AdPlan, Error> {
    let (host, zone) = split_name(&record.name)?;
    if !is_address(&record.address) {
        return Err(Error::Usage(
            "the address is four numbers separated by dots".into(),
        ));
    }
    let command = format!(
        "Add-DnsServerResourceRecordA -Name '{host}' -ZoneName '{zone}' -IPv4Address '{}'",
        record.address
    );
    if yes {
        writer
            .add_a(&record.name, &record.address)
            .map_err(Error::Usage)?;
    }
    Ok(AdPlan {
        command,
        applied: yes,
    })
}

fn split_name(name: &str) -> Result<(&str, &str), Error> {
    let name = name.trim();
    let Some((host, zone)) = name.split_once('.') else {
        return Err(Error::Usage(
            "the name is a host and a zone, such as xl.example.com".into(),
        ));
    };
    if host.is_empty()
        || zone.is_empty()
        || host.contains(' ')
        || zone.contains(' ')
        || name.chars().any(|letter| {
            letter.is_control() || matches!(letter, '"' | '\'' | ';' | '|' | '$' | '`')
        })
    {
        return Err(Error::Usage(
            "the name is a host and a zone, such as xl.example.com".into(),
        ));
    }
    Ok((host, zone))
}

fn is_address(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.chars().all(|letter| letter.is_ascii_digit())
        })
}

/// What `xlarge config` stores. There is no password field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// SMTP host. Empty until it is set.
    #[serde(default)]
    pub smtp_host: String,
    /// SMTP port.
    #[serde(default = "default_port")]
    pub smtp_port: u16,
    /// SMTP user.
    #[serde(default)]
    pub smtp_user: String,
    /// Where the SMTP password file is. The password is not in this struct.
    #[serde(default)]
    pub smtp_password_file: String,
    /// Where a failed backup or a full disk is mailed.
    #[serde(default)]
    pub alarm_email: String,
    /// An optional webhook. Empty when there is none.
    #[serde(default)]
    pub alarm_webhook: String,
    /// An outbound HTTP proxy. Empty when the machine reaches out directly.
    #[serde(default)]
    pub proxy: String,
    /// How many days a log is kept. The default is 90.
    #[serde(default = "default_log_days")]
    pub log_days: u32,
}

fn default_port() -> u16 {
    587
}

/// KVKK: no more than needed. Ninety days is the default this slice ships.
pub fn default_log_days() -> u32 {
    90
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            smtp_host: String::new(),
            smtp_port: default_port(),
            smtp_user: String::new(),
            smtp_password_file: String::new(),
            alarm_email: String::new(),
            alarm_webhook: String::new(),
            proxy: String::new(),
            log_days: default_log_days(),
        }
    }
}

/// Read the settings. A missing file is the defaults, including 90 days.
pub fn load_settings(path: &Path) -> Result<Settings, Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Settings::default());
        }
        Err(source) => {
            return Err(Error::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    refuse_a_password_value(&text)?;
    toml::from_str(&text).map_err(|error| Error::Usage(error.to_string()))
}

/// Write the settings. `log_days` of zero is refused. A password value is refused.
pub fn save_settings(path: &Path, settings: &Settings) -> Result<(), Error> {
    if settings.log_days == 0 {
        return Err(Error::Usage(
            "log retention is a number of days, and the default is 90".into(),
        ));
    }
    if settings.smtp_password_file.chars().any(char::is_control) {
        return Err(Error::Usage(
            "the password is a file path, not a value".into(),
        ));
    }
    let text = toml::to_string_pretty(settings).map_err(|error| Error::Usage(error.to_string()))?;
    refuse_a_password_value(&text)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, text).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn refuse_a_password_value(text: &str) -> Result<(), Error> {
    for line in text.lines() {
        let key = line.split('=').next().unwrap_or("").trim();
        if key == "password" || key == "smtp_password" {
            return Err(Error::Usage(
                "the password is a file path, not a value".into(),
            ));
        }
    }
    Ok(())
}

/// Sends one test message. A test records it. No connection is opened here.
pub trait Mailer {
    /// Deliver `body` to `to`.
    fn send(&self, to: &str, body: &str) -> Result<(), String>;
}

/// Ask the mailer to send a test, without reading the password file's bytes.
pub fn test_mail(settings: &Settings, mailer: &dyn Mailer) -> Result<(), Error> {
    if settings.smtp_host.is_empty() || settings.alarm_email.is_empty() {
        return Err(Error::Usage(
            "the SMTP host and the alarm address are both needed".into(),
        ));
    }
    if settings.smtp_password_file.is_empty() || !Path::new(&settings.smtp_password_file).is_file()
    {
        return Err(Error::Usage(
            "the password is a file path, and that file is not there".into(),
        ));
    }
    mailer
        .send(
            &settings.alarm_email,
            "Yerly XL can send mail from this machine.",
        )
        .map_err(Error::Usage)
}

/// One thing `doctor` can say later. Not one of the seven `check` rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// An i18n code.
    pub code: String,
}

/// Settings a doctor would mention. This is not added to `check`.
pub fn findings(settings: &Settings, passphrase_confirmed: bool) -> Vec<Finding> {
    let mut found = Vec::new();
    if settings.smtp_host.is_empty() {
        found.push(Finding {
            code: "harbor.config.mail_missing".into(),
        });
    }
    if !passphrase_confirmed {
        found.push(Finding {
            code: "harbor.backup.passphrase.unconfirmed".into(),
        });
    }
    found
}

/// The sentence for a certificate choice.
pub fn certificate_sentence(certificate: Certificate, language: Language) -> String {
    strings::say(language, certificate.code(), &[])
}

/// `erp_import.preview`. Writes nothing.
pub const PREVIEW_ACTION: &str = "erp_import.preview";
/// `erp_import.commit`. Refuses unless the preview digest matches.
pub const COMMIT_ACTION: &str = "erp_import.commit";

/// What a dry run counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Partner rows.
    pub partners: u64,
    /// Product rows.
    pub products: u64,
    /// Invoice rows.
    pub invoices: u64,
    /// The digest a commit must repeat.
    pub digest: String,
}

/// One call through the product's door.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// [`PREVIEW_ACTION`] or [`COMMIT_ACTION`].
    pub action: String,
    /// The export folder.
    pub folder: PathBuf,
    /// The preview digest, on a commit.
    pub digest: Option<String>,
}

/// The product's door. Harbor never writes the database itself.
pub trait ImportDoor {
    /// Run one action.
    fn call(&mut self, call: &Call) -> Result<Counts, Error>;
}

/// A door that counts files and writes no product row. Commit writes a receipt
/// beside the export only when the digest matches, and refuses otherwise with
/// `erp_import.dry_run_required`.
#[derive(Debug, Default)]
pub struct FolderDoor {
    last: Option<String>,
    /// True after a commit the digest allowed.
    pub committed: bool,
}

impl ImportDoor for FolderDoor {
    fn call(&mut self, call: &Call) -> Result<Counts, Error> {
        let counts = count_folder(&call.folder)?;
        match call.action.as_str() {
            PREVIEW_ACTION => {
                self.last = Some(counts.digest.clone());
                Ok(counts)
            }
            COMMIT_ACTION => {
                if self.last.as_deref() != call.digest.as_deref() {
                    return Err(Error::Usage("erp_import.dry_run_required".into()));
                }
                let receipt = call.folder.join(".harbor-import");
                std::fs::write(&receipt, &counts.digest).map_err(|source| Error::Io {
                    path: receipt,
                    source,
                })?;
                self.committed = true;
                Ok(counts)
            }
            _ => Err(Error::Usage(format!(
                "not an import action: {}",
                call.action
            ))),
        }
    }
}

/// A door a test controls. It records the action and writes nothing.
#[derive(Debug, Default)]
pub struct FakeDoor {
    /// The actions, in order.
    pub calls: Vec<String>,
    last: Option<String>,
    /// True after a commit the digest allowed.
    pub committed: bool,
}

impl ImportDoor for FakeDoor {
    fn call(&mut self, call: &Call) -> Result<Counts, Error> {
        self.calls.push(call.action.clone());
        let counts = Counts {
            partners: 3,
            products: 2,
            invoices: 1,
            digest: digest_of(call.folder.display().to_string().as_bytes()),
        };
        match call.action.as_str() {
            PREVIEW_ACTION => {
                self.last = Some(counts.digest.clone());
                Ok(counts)
            }
            COMMIT_ACTION => {
                if self.last.as_deref() != call.digest.as_deref() {
                    return Err(Error::Usage("erp_import.dry_run_required".into()));
                }
                self.committed = true;
                Ok(counts)
            }
            _ => Err(Error::Usage(format!(
                "not an import action: {}",
                call.action
            ))),
        }
    }
}

/// Dry-run, and commit only when `yes` is set.
pub fn import_erp(
    folder: &Path,
    yes: bool,
    door: &mut dyn ImportDoor,
) -> Result<ImportOutcome, Error> {
    let counts = door.call(&Call {
        action: PREVIEW_ACTION.into(),
        folder: folder.to_path_buf(),
        digest: None,
    })?;
    if !yes {
        return Ok(ImportOutcome {
            committed: false,
            counts,
        });
    }
    let committed = door.call(&Call {
        action: COMMIT_ACTION.into(),
        folder: folder.to_path_buf(),
        digest: Some(counts.digest.clone()),
    })?;
    Ok(ImportOutcome {
        committed: true,
        counts: committed,
    })
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportOutcome {
    /// Whether `erp_import.commit` ran.
    pub committed: bool,
    /// The dry-run counts, or the committed ones.
    pub counts: Counts,
}

fn count_folder(folder: &Path) -> Result<Counts, Error> {
    let entries = std::fs::read_dir(folder).map_err(|source| Error::Io {
        path: folder.to_path_buf(),
        source,
    })?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: folder.to_path_buf(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        names.push(name);
    }
    names.sort();
    let partners = names.iter().filter(|name| name.contains("partner")).count() as u64;
    let products = names.iter().filter(|name| name.contains("product")).count() as u64;
    let invoices = names.iter().filter(|name| name.contains("invoice")).count() as u64;
    Ok(Counts {
        partners,
        products,
        invoices,
        digest: digest_of(names.join("\n").as_bytes()),
    })
}

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "harbor-office-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    #[test]
    fn an_office_that_controls_dns_is_dns01_and_the_record_waits_for_yes() {
        assert_eq!(certificate_for(Reach::Internet), Certificate::Public);
        assert_eq!(
            certificate_for(Reach::Office { controls_dns: true }),
            Certificate::Dns01
        );
        assert_eq!(
            certificate_for(Reach::Office {
                controls_dns: false
            }),
            Certificate::Internal
        );
        let english = certificate_sentence(Certificate::Dns01, Language::En);
        let turkish = certificate_sentence(Certificate::Dns01, Language::Tr);
        assert!(english.to_ascii_lowercase().contains("dns"));
        assert_ne!(english, turkish);

        let record = AddressRecord {
            name: "xl.example.com".into(),
            address: "10.0.0.5".into(),
        };
        let mut writer = MemoryDns::default();
        let shown = active_directory(&record, false, &mut writer).expect("shown");
        assert!(!shown.applied);
        assert!(shown.command.contains("Add-DnsServerResourceRecordA"));
        assert!(
            writer.records.is_empty(),
            "no yes means the writer is not called"
        );
        let applied = active_directory(&record, true, &mut writer).expect("applied");
        assert!(applied.applied);
        assert_eq!(
            writer.records,
            vec![("xl.example.com".into(), "10.0.0.5".into())]
        );
    }

    #[test]
    fn settings_keep_the_password_as_a_path_and_default_to_ninety_days() {
        let folder = temp_folder("config");
        let path = folder.join("config.toml");
        let loaded = load_settings(&path).expect("defaults");
        assert_eq!(loaded.log_days, 90);
        let secret = folder.join("smtp.secret");
        std::fs::write(&secret, b"s3cret").expect("secret");
        let settings = Settings {
            smtp_host: "smtp.example.com".into(),
            smtp_port: 587,
            smtp_user: "xl".into(),
            smtp_password_file: secret.display().to_string(),
            alarm_email: "it@example.com".into(),
            alarm_webhook: String::new(),
            proxy: "http://proxy.example.com:3128".into(),
            log_days: 90,
        };
        save_settings(&path, &settings).expect("saved");
        let text = std::fs::read_to_string(&path).expect("toml");
        assert!(!text.contains("s3cret"));
        assert!(text.contains("smtp_password_file"));
        assert!(
            save_settings(
                &path,
                &Settings {
                    log_days: 0,
                    ..settings.clone()
                }
            )
            .is_err()
        );
        assert!(load_settings(&folder.join("has-password.toml")).is_ok());
        std::fs::write(folder.join("has-password.toml"), "password = \"s3cret\"\n").expect("bad");
        assert!(load_settings(&folder.join("has-password.toml")).is_err());

        struct FakeMail {
            sent: std::cell::Cell<bool>,
        }
        impl Mailer for FakeMail {
            fn send(&self, to: &str, body: &str) -> Result<(), String> {
                assert_eq!(to, "it@example.com");
                assert!(!body.contains("s3cret"));
                self.sent.set(true);
                Ok(())
            }
        }
        let mailer = FakeMail {
            sent: std::cell::Cell::new(false),
        };
        test_mail(&settings, &mailer).expect("sent");
        assert!(mailer.sent.get());
        let found = findings(&Settings::default(), false);
        assert!(
            found
                .iter()
                .any(|finding| finding.code == "harbor.backup.passphrase.unconfirmed")
        );
        assert!(
            found
                .iter()
                .any(|finding| finding.code == "harbor.config.mail_missing")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_import_from_another_erp_shows_the_dry_run_and_commits_only_on_yes() {
        let folder = temp_folder("erp_import");
        std::fs::write(folder.join("partners.csv"), b"a").expect("partners");
        std::fs::write(folder.join("products.csv"), b"b").expect("products");
        std::fs::write(folder.join("invoices.csv"), b"c").expect("invoices");
        let mut door = FakeDoor::default();
        let dry = import_erp(&folder, false, &mut door).expect("dry run");
        assert!(!dry.committed);
        assert!(!door.committed);
        assert_eq!(door.calls, vec![PREVIEW_ACTION]);
        assert_eq!(dry.counts.partners, 3);

        let mut door = FakeDoor::default();
        let refused = door.call(&Call {
            action: COMMIT_ACTION.into(),
            folder: folder.clone(),
            digest: Some("not-the-preview".into()),
        });
        assert!(
            refused
                .expect_err("refused")
                .to_string()
                .contains("erp_import.dry_run_required")
        );
        assert!(!door.committed);

        let mut door = FolderDoor::default();
        let dry = import_erp(&folder, false, &mut door).expect("folder dry run");
        assert!(!dry.committed);
        assert_eq!(dry.counts.partners, 1);
        assert_eq!(dry.counts.products, 1);
        assert_eq!(dry.counts.invoices, 1);
        assert!(!folder.join(".harbor-import").exists());
        let committed = import_erp(&folder, true, &mut door).expect("commit");
        assert!(committed.committed);
        assert!(folder.join(".harbor-import").is_file());
        let partners = std::fs::read(folder.join("partners.csv")).expect("untouched");
        assert_eq!(partners, b"a");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
