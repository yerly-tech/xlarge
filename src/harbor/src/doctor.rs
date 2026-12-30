//! What `xlarge doctor` finds, and the fix it will not apply until a yes.
//!
//! A finding is a sentence. A fix, where one is safe, is the same plan an
//! agent's write tool returns: steps, what changes, how to undo it, the risk.
//! `fix` with `yes` false prints those plans and calls nothing.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::home::{Mark, ShownPlan};
use crate::plan::Language;
use crate::status::StatusReport;
use crate::strings;

/// How many days a verified backup may age before doctor says so.
pub const VERIFY_LIMIT_DAYS: u32 = 7;

/// A certificate under this many days is attention, not fine.
pub const CERTIFICATE_SOON_DAYS: u32 = 14;

/// What doctor was told. The screen and the command fill this from the
/// status report, the health door and the operating system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signals {
    /// Windows Defender is scanning the data folder.
    pub defender_scans_data: bool,
    /// The data folder a Defender exclusion would name.
    pub data_dir: String,
    /// Days since a backup was opened and counted. Empty means never.
    pub verified_age_days: Option<u32>,
    /// The backup a verify fix would open.
    pub last_backup_id: String,
    /// Days until the certificate expires.
    pub certificate_days: Option<u32>,
    /// The last renewal did not succeed.
    pub renewal_failed: bool,
    /// Clock skew in tenths of a second. 2 is 0.2 s. Empty means not measured.
    pub clock_skew_tenths: Option<u32>,
    /// How full the disk is, 0 to 100.
    pub disk_percent: u8,
    /// The backup target did not answer.
    pub backup_unreachable: bool,
    /// The passphrase was confirmed at install.
    pub passphrase_confirmed: bool,
    /// The database is answering.
    pub database_up: bool,
    /// Memory is tight.
    pub memory_pressure: bool,
    /// A release is ready.
    pub update_ready: Option<String>,
    /// The name resolves to this machine.
    pub dns_ok: bool,
    /// A port and the process holding it.
    pub port_conflict: Option<(u16, String)>,
    /// The service account cannot read the data folder.
    pub service_account_blocked: bool,
    /// SELinux or AppArmor denied the service.
    pub selinux_denial: bool,
}

impl Default for Signals {
    fn default() -> Self {
        Self {
            defender_scans_data: false,
            data_dir: String::new(),
            verified_age_days: None,
            last_backup_id: String::new(),
            certificate_days: None,
            renewal_failed: false,
            clock_skew_tenths: None,
            disk_percent: 0,
            backup_unreachable: false,
            passphrase_confirmed: true,
            database_up: true,
            memory_pressure: false,
            update_ready: None,
            dns_ok: true,
            port_conflict: None,
            service_account_blocked: false,
            selinux_denial: false,
        }
    }
}

/// The bits status does not carry. The command leaves them quiet unless a
/// caller measured them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extras {
    /// Windows Defender is scanning the data folder.
    pub defender_scans_data: bool,
    /// The data folder.
    pub data_dir: String,
    /// Days since the last verified backup.
    pub verified_age_days: Option<u32>,
    /// Which backup that was.
    pub last_backup_id: String,
    /// Days until the certificate expires.
    pub certificate_days: Option<u32>,
    /// The last renewal failed.
    pub renewal_failed: bool,
    /// Clock skew in tenths of a second.
    pub clock_skew_tenths: Option<u32>,
    /// The backup target did not answer.
    pub backup_unreachable: bool,
    /// The passphrase was confirmed.
    pub passphrase_confirmed: bool,
    /// The name resolves here.
    pub dns_ok: bool,
    /// A port and the process holding it.
    pub port_conflict: Option<(u16, String)>,
    /// The service account is blocked.
    pub service_account_blocked: bool,
    /// SELinux or AppArmor denied the service.
    pub selinux_denial: bool,
    /// A release is ready.
    pub update_ready: Option<String>,
}

impl Default for Extras {
    fn default() -> Self {
        Self {
            defender_scans_data: false,
            data_dir: String::new(),
            verified_age_days: None,
            last_backup_id: String::new(),
            certificate_days: None,
            renewal_failed: false,
            clock_skew_tenths: None,
            backup_unreachable: false,
            passphrase_confirmed: true,
            dns_ok: true,
            port_conflict: None,
            service_account_blocked: false,
            selinux_denial: false,
            update_ready: None,
        }
    }
}

/// Signals from a status report plus the extras the report does not hold.
pub fn gather(status: &StatusReport, extras: &Extras) -> Signals {
    let database_up = status
        .services
        .iter()
        .find(|service| service.service == "database")
        .is_some_and(|service| service.healthy)
        || (status.services.is_empty() && status.error.is_none());
    let memory_pressure = status.memory.total_bytes > 0
        && status.memory.available_bytes.saturating_mul(5) < status.memory.total_bytes;
    let disk_percent = crate::home::disk_percent(&status.disk);
    Signals {
        defender_scans_data: extras.defender_scans_data,
        data_dir: extras.data_dir.clone(),
        verified_age_days: extras.verified_age_days,
        last_backup_id: extras.last_backup_id.clone(),
        certificate_days: extras.certificate_days,
        renewal_failed: extras.renewal_failed,
        clock_skew_tenths: extras.clock_skew_tenths,
        disk_percent,
        backup_unreachable: extras.backup_unreachable,
        passphrase_confirmed: extras.passphrase_confirmed,
        database_up,
        memory_pressure,
        update_ready: extras.update_ready.clone(),
        dns_ok: extras.dns_ok,
        port_conflict: extras.port_conflict.clone(),
        service_account_blocked: extras.service_account_blocked,
        selinux_denial: extras.selinux_denial,
    }
}

/// What a finding offers beside the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hint {
    /// A fix plan. Nothing runs until a yes.
    Fix,
    /// Words, not a command.
    How,
    /// Nothing to do.
    None,
}

/// One fix. Applying it is [`Fixer::apply`], and only after a yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    /// `defender` or `verify`.
    pub id: String,
    /// The backup a verify fix opens.
    pub backup_id: String,
    /// The folder a Defender exclusion names.
    pub path: String,
    /// The plan box.
    pub plan: ShownPlan,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// A stable id.
    pub id: String,
    /// Symbol and word.
    #[serde(skip)]
    pub mark: Mark,
    /// The same mark as a word a script can store. `bad`, `warn`, `info`, `new`.
    pub level: String,
    /// The sentence, already translated.
    pub sentence: String,
    /// A key hint.
    pub hint: Hint,
    /// The fix, when [`Hint::Fix`].
    pub fix: Option<Fix>,
}

/// Everything doctor found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// In the order a person reads them.
    pub findings: Vec<Finding>,
    /// When the scan ran, `08:41`.
    pub scanned: String,
}

impl Report {
    /// The summary line: how many, and of which kind.
    pub fn summary(&self, language: Language) -> String {
        let bad = self
            .findings
            .iter()
            .filter(|finding| finding.level == "bad")
            .count();
        let warn = self
            .findings
            .iter()
            .filter(|finding| finding.level == "warn")
            .count();
        let info = self
            .findings
            .iter()
            .filter(|finding| finding.level == "info" || finding.level == "new")
            .count();
        strings::say(
            language,
            "harbor.doctor.count",
            &[
                ("total", &self.findings.len().to_string()),
                ("bad", &bad.to_string()),
                ("warn", &warn.to_string()),
                ("info", &info.to_string()),
            ],
        )
    }

    /// The fixes, and nothing else. A finding without a fix is not here.
    pub fn fixes(&self) -> Vec<&Fix> {
        self.findings
            .iter()
            .filter_map(|finding| finding.fix.as_ref())
            .collect()
    }
}

/// `HH:MM` in UTC from a machine clock, for the doctor's "last scan" line.
pub fn scanned_label(clock: SystemTime) -> String {
    let time: DateTime<Utc> = clock.into();
    time.format("%H:%M").to_string()
}

/// Look. Nothing is changed.
pub fn examine(language: Language, signals: &Signals, scanned: &str) -> Report {
    let mut findings = Vec::new();
    if signals.defender_scans_data && path_is_safe(&signals.data_dir) {
        findings.push(defender(language, &signals.data_dir));
    }
    if signals
        .verified_age_days
        .is_some_and(|days| days > VERIFY_LIMIT_DAYS)
        && !signals.last_backup_id.is_empty()
    {
        let days = signals.verified_age_days.unwrap_or(0);
        findings.push(verify_finding(language, days, &signals.last_backup_id));
    }
    if let Some(days) = signals.certificate_days
        && days < CERTIFICATE_SOON_DAYS
    {
        findings.push(certificate(language, days, signals.renewal_failed));
    }
    if let Some(tenths) = signals.clock_skew_tenths {
        findings.push(clock(language, tenths));
    }
    if signals.disk_percent >= 85 {
        findings.push(plain(
            language,
            "disk",
            Mark::Warn,
            "harbor.doctor.disk",
            &[("percent", &signals.disk_percent.to_string())],
        ));
    }
    if !signals.dns_ok {
        findings.push(plain(language, "dns", Mark::Warn, "harbor.doctor.dns", &[]));
    }
    if let Some((port, process)) = &signals.port_conflict {
        findings.push(plain(
            language,
            "ports",
            Mark::Warn,
            "harbor.doctor.ports",
            &[("port", &port.to_string()), ("process", process.as_str())],
        ));
    }
    if signals.service_account_blocked {
        findings.push(plain(
            language,
            "account",
            Mark::Warn,
            "harbor.doctor.account",
            &[],
        ));
    }
    if signals.backup_unreachable {
        findings.push(plain(
            language,
            "backup_target",
            Mark::Warn,
            "harbor.doctor.backup_target",
            &[],
        ));
    }
    if !signals.passphrase_confirmed {
        findings.push(Finding {
            id: "passphrase".into(),
            mark: Mark::Warn,
            level: "warn".into(),
            sentence: strings::say(language, "harbor.backup.passphrase.unconfirmed", &[]),
            hint: Hint::None,
            fix: None,
        });
    }
    if !signals.database_up {
        findings.push(plain(
            language,
            "database",
            Mark::Bad,
            "harbor.doctor.database",
            &[],
        ));
    }
    if signals.memory_pressure {
        findings.push(plain(
            language,
            "memory",
            Mark::Warn,
            "harbor.doctor.memory",
            &[],
        ));
    }
    if let Some(version) = &signals.update_ready {
        findings.push(plain(
            language,
            "update",
            Mark::New,
            "harbor.doctor.update",
            &[("version", version.as_str())],
        ));
    }
    if signals.selinux_denial {
        findings.push(plain(
            language,
            "selinux",
            Mark::Warn,
            "harbor.doctor.selinux",
            &[],
        ));
    }
    Report {
        findings,
        scanned: scanned.to_string(),
    }
}

fn plain(language: Language, id: &str, mark: Mark, code: &str, params: &[(&str, &str)]) -> Finding {
    Finding {
        id: id.to_string(),
        mark,
        level: level_of(mark),
        sentence: strings::say(language, code, params),
        hint: Hint::None,
        fix: None,
    }
}

fn level_of(mark: Mark) -> String {
    match mark {
        Mark::Ok => "ok",
        Mark::Warn => "warn",
        Mark::Bad => "bad",
        Mark::New => "new",
        Mark::Plan => "plan",
        Mark::Info => "info",
    }
    .to_string()
}

fn defender(language: Language, path: &str) -> Finding {
    let plan = ShownPlan {
        title: strings::say(language, "harbor.doctor.fix.defender.title", &[]),
        steps: vec![
            strings::say(
                language,
                "harbor.doctor.fix.defender.step1",
                &[("path", path)],
            ),
            format!("Add-MpPreference -ExclusionPath \"{path}\""),
            strings::say(language, "harbor.doctor.fix.defender.step2", &[]),
        ],
        undo: format!("Remove-MpPreference -ExclusionPath \"{path}\""),
        why: strings::say(language, "harbor.doctor.fix.defender.why", &[]),
        changes: strings::say(language, "harbor.doctor.fix.defender.changes", &[]),
    };
    Finding {
        id: "defender".into(),
        mark: Mark::Bad,
        level: "bad".into(),
        sentence: strings::say(language, "harbor.doctor.defender", &[]),
        hint: Hint::Fix,
        fix: Some(Fix {
            id: "defender".into(),
            backup_id: String::new(),
            path: path.to_string(),
            plan,
        }),
    }
}

fn verify_finding(language: Language, days: u32, id: &str) -> Finding {
    let plan = ShownPlan {
        title: strings::say(language, "harbor.doctor.fix.verify.title", &[]),
        steps: vec![
            strings::say(language, "harbor.doctor.fix.verify.step1", &[("id", id)]),
            strings::say(language, "harbor.doctor.fix.verify.step2", &[]),
        ],
        undo: strings::say(language, "harbor.doctor.fix.verify.undo", &[]),
        why: strings::say(language, "harbor.doctor.fix.verify.why", &[]),
        changes: strings::say(language, "harbor.doctor.fix.verify.changes", &[]),
    };
    Finding {
        id: "verify".into(),
        mark: Mark::Warn,
        level: "warn".into(),
        sentence: strings::say(
            language,
            "harbor.doctor.verified",
            &[("days", &days.to_string())],
        ),
        hint: Hint::Fix,
        fix: Some(Fix {
            id: "verify".into(),
            backup_id: id.to_string(),
            path: String::new(),
            plan,
        }),
    }
}

fn certificate(language: Language, days: u32, failed: bool) -> Finding {
    let code = if failed {
        "harbor.doctor.certificate"
    } else {
        "harbor.doctor.certificate_soon"
    };
    Finding {
        id: "certificate".into(),
        mark: Mark::Warn,
        level: "warn".into(),
        sentence: strings::say(language, code, &[("days", &days.to_string())]),
        hint: if failed { Hint::How } else { Hint::None },
        fix: None,
    }
}

fn clock(language: Language, tenths: u32) -> Finding {
    let sep = if language == Language::Tr { ',' } else { '.' };
    let skew = format!("{}{sep}{}", tenths / 10, tenths % 10);
    let mark = if tenths <= 5 { Mark::Info } else { Mark::Warn };
    Finding {
        id: "clock".into(),
        level: level_of(mark),
        mark,
        sentence: strings::say(language, "harbor.doctor.clock", &[("skew", &skew)]),
        hint: Hint::None,
        fix: None,
    }
}

fn path_is_safe(path: &str) -> bool {
    !path.is_empty() && !path.contains('"') && !path.contains('\n') && !path.contains('\'')
}

/// Applies one fix. A test records the call. The command uses [`SystemFixer`].
pub trait Fixer {
    /// Do the fix. The plan was already shown.
    fn apply(&mut self, fix: &Fix) -> Result<(), String>;
}

/// Remembers which fixes were applied. Writes nothing.
#[derive(Debug, Default)]
pub struct MemoryFixer {
    /// The fix ids, in order.
    pub calls: Vec<String>,
}

impl Fixer for MemoryFixer {
    fn apply(&mut self, fix: &Fix) -> Result<(), String> {
        self.calls.push(fix.id.clone());
        Ok(())
    }
}

/// The machine's fixer. Defender runs only on Windows, and only for a path
/// that cannot break out of the command. Verify copies into a throwaway
/// folder and deletes it.
pub struct SystemFixer {
    /// Where backups are.
    pub backup_dir: PathBuf,
}

impl Fixer for SystemFixer {
    fn apply(&mut self, fix: &Fix) -> Result<(), String> {
        match fix.id.as_str() {
            "defender" => exclude_defender(&fix.path),
            "verify" => crate::store::verify_beside(&self.backup_dir, &fix.backup_id)
                .map(|_| ())
                .map_err(|error| error.to_string()),
            other => Err(format!("there is no fix named {other}")),
        }
    }
}

fn exclude_defender(path: &str) -> Result<(), String> {
    if !path_is_safe(path) {
        return Err("the data folder path cannot be used in the exclusion".into());
    }
    #[cfg(windows)]
    {
        let script = format!("Add-MpPreference -ExclusionPath \"{path}\"");
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("the Defender exclusion is a Windows fix".into())
    }
}

/// What `doctor --fix` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Every fix's plan. Shown whether or not it was applied.
    pub plans: Vec<Fix>,
    /// The fixes that ran.
    pub applied: Vec<String>,
    /// A fix that was asked and refused.
    pub errors: Vec<String>,
}

/// Show every fix's plan. Apply them only when `yes` is set.
pub fn fix(report: &Report, yes: bool, fixer: &mut dyn Fixer) -> Outcome {
    let plans: Vec<Fix> = report.fixes().into_iter().cloned().collect();
    if !yes {
        return Outcome {
            plans,
            applied: Vec::new(),
            errors: Vec::new(),
        };
    }
    let mut applied = Vec::new();
    let mut errors = Vec::new();
    for plan in &plans {
        match fixer.apply(plan) {
            Ok(()) => applied.push(plan.id.clone()),
            Err(error) => errors.push(format!("{}: {error}", plan.id)),
        }
    }
    Outcome {
        plans,
        applied,
        errors,
    }
}

/// The sentences a person reads for `xlarge doctor`, in English.
pub fn render(report: &Report) -> String {
    render_lang(report, Language::En)
}

fn render_lang(report: &Report, language: Language) -> String {
    let mut out = String::new();
    if report.findings.is_empty() {
        out.push_str(&strings::say(language, "harbor.doctor.none", &[]));
        out.push('\n');
        return out;
    }
    out.push_str(&report.summary(language));
    out.push_str("  ");
    out.push_str(&strings::say(
        language,
        "harbor.doctor.scanned",
        &[("time", report.scanned.as_str())],
    ));
    out.push('\n');
    for finding in &report.findings {
        out.push_str(&finding.mark.word(language));
        out.push(' ');
        out.push_str(&finding.sentence);
        out.push('\n');
    }
    out
}

/// `xlarge doctor --fix`. The plans are always in the text. The machine
/// changes only when `yes` is set.
pub fn render_fix(report: &Report, outcome: &Outcome, yes: bool) -> String {
    let mut out = render(report);
    if outcome.plans.is_empty() {
        out.push_str(&strings::say(Language::En, "harbor.doctor.no_fix", &[]));
        out.push('\n');
        return out;
    }
    for plan in &outcome.plans {
        out.push('\n');
        out.push_str(&strings::say(
            Language::En,
            "harbor.plan.title",
            &[("title", plan.plan.title.as_str())],
        ));
        out.push('\n');
        for (index, step) in plan.plan.steps.iter().enumerate() {
            out.push_str(&format!("  {}. {step}\n", index + 1));
        }
        out.push_str(&strings::say(
            Language::En,
            "harbor.plan.undo",
            &[("undo", plan.plan.undo.as_str())],
        ));
        out.push('\n');
        out.push_str(&strings::say(
            Language::En,
            "harbor.plan.why",
            &[("why", plan.plan.why.as_str())],
        ));
        out.push('\n');
    }
    if yes {
        for id in &outcome.applied {
            out.push_str(&strings::say(
                Language::En,
                "harbor.doctor.applied",
                &[("id", id)],
            ));
            out.push('\n');
        }
        for error in &outcome.errors {
            out.push_str(error);
            out.push('\n');
        }
    } else {
        out.push_str(&strings::say(
            Language::En,
            "harbor.doctor.not_applied",
            &[],
        ));
        out.push('\n');
    }
    out
}

/// A path doctor may put in a command. Quotes and newlines are refused.
pub fn command_path_ok(path: &str) -> bool {
    path_is_safe(path)
}

/// The folder a verify fix uses. Tests point this at a temp directory.
pub fn throwaway(backup_dir: &Path) -> PathBuf {
    backup_dir.join(".verify-throwaway")
}

/// `Error` is named so a fixer can map it. This keeps the import honest for
/// callers that match on it.
pub fn io_error(path: PathBuf, source: std::io::Error) -> Error {
    Error::Io { path, source }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::ServiceStatus;
    use crate::system::{DiskInfo, MemoryInfo};

    fn draft_signals() -> Signals {
        Signals {
            defender_scans_data: true,
            data_dir: r"C:\ProgramData\xlarge\data".into(),
            verified_age_days: Some(9),
            last_backup_id: "20261112T020000Z".into(),
            certificate_days: Some(11),
            renewal_failed: true,
            clock_skew_tenths: Some(2),
            ..Signals::default()
        }
    }

    #[test]
    fn the_draft_has_four_findings_and_two_fixes() {
        let report = examine(Language::Tr, &draft_signals(), "08:41");
        assert_eq!(report.findings.len(), 4);
        assert_eq!(
            report.summary(Language::Tr),
            "4 bulgu · 1 sorun, 2 dikkat, 1 bilgi"
        );
        assert_eq!(
            report.findings[0].sentence,
            "Windows Defender veri klasörünü tarıyor; veritabanını yavaşlatır."
        );
        assert!(report.findings[1].sentence.contains("9 gün önce"));
        assert!(report.findings[2].sentence.contains("80."));
        assert!(report.findings[3].sentence.contains("0,2"));
        assert_eq!(report.findings[3].mark, Mark::Info);
        let fixes = report.fixes();
        assert_eq!(fixes.len(), 2);
        assert!(
            fixes[0]
                .plan
                .steps
                .iter()
                .any(|step| step.contains("Add-MpPreference"))
        );
        assert!(fixes[0].plan.undo.contains("Remove-MpPreference"));
        assert_eq!(
            fixes[0].plan.why,
            "SurrealDB belgeleri bu istisnayı performans için önerir."
        );
        let offer = fixes[0].plan.offer("doctor_fix", "fp");
        assert_eq!(offer.steps, fixes[0].plan.steps);
        assert_eq!(offer.risk, fixes[0].plan.why);
    }

    #[test]
    fn a_fix_is_shown_and_applied_only_on_yes() {
        let report = examine(Language::En, &draft_signals(), "08:41");
        let mut fixer = MemoryFixer::default();
        let shown = fix(&report, false, &mut fixer);
        assert!(fixer.calls.is_empty(), "a plan applies nothing");
        assert_eq!(shown.plans.len(), 2);
        assert!(shown.applied.is_empty());
        let text = render_fix(&report, &shown, false);
        assert!(text.contains("Nothing was changed"), "{text}");
        assert!(text.contains("Add-MpPreference"), "{text}");
        let applied = fix(&report, true, &mut fixer);
        assert_eq!(
            fixer.calls,
            vec!["defender".to_string(), "verify".to_string()]
        );
        assert_eq!(applied.applied, fixer.calls);
    }

    #[test]
    fn a_quote_in_the_path_is_not_a_fix_and_not_a_command() {
        let mut signals = draft_signals();
        signals.data_dir = "C:\\bad\"path".into();
        let report = examine(Language::En, &signals, "08:41");
        assert!(report.fixes().iter().all(|fix| fix.id != "defender"));
        assert!(!command_path_ok("C:\\bad\"path"));
        let err = exclude_defender("C:\\bad\"path").expect_err("refused");
        assert!(err.contains("cannot be used"));
    }

    #[test]
    fn quiet_signals_have_nothing_to_apply() {
        let report = examine(Language::En, &Signals::default(), "08:41");
        assert!(report.findings.is_empty());
        let mut fixer = MemoryFixer::default();
        let outcome = fix(&report, true, &mut fixer);
        assert!(outcome.plans.is_empty());
        assert!(fixer.calls.is_empty());
    }

    #[test]
    fn gather_uses_the_status_report_for_the_database_and_the_disk() {
        let status = StatusReport {
            services: vec![ServiceStatus {
                service: "database".into(),
                state: "exited".into(),
                health: None,
                image: String::new(),
                healthy: false,
            }],
            disk: DiskInfo {
                total_bytes: 100,
                available_bytes: 10,
            },
            memory: MemoryInfo {
                total_bytes: 100,
                available_bytes: 10,
            },
            ..StatusReport::default()
        };
        let signals = gather(&status, &Extras::default());
        assert!(!signals.database_up);
        assert_eq!(signals.disk_percent, 90);
        assert!(signals.memory_pressure);
        let report = examine(Language::En, &signals, "09:00");
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.id == "database")
        );
        assert!(report.findings.iter().any(|finding| finding.id == "disk"));
        assert!(report.findings.iter().any(|finding| finding.id == "memory"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_defender_fix_does_not_pretend_to_run_off_windows() {
        let fix = Fix {
            id: "defender".into(),
            backup_id: String::new(),
            path: r"C:\ProgramData\xlarge\data".into(),
            plan: ShownPlan {
                title: "x".into(),
                steps: Vec::new(),
                undo: String::new(),
                why: String::new(),
                changes: String::new(),
            },
        };
        let mut fixer = SystemFixer {
            backup_dir: PathBuf::from("."),
        };
        let err = fixer.apply(&fix).expect_err("not windows");
        assert!(err.contains("Windows"));
    }
}
