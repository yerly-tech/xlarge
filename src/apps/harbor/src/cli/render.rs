//! The reports, as a person reads them and as `--json` prints them.

use xlarge_harbor::backup::{RestorePlan, Scheduled};
use xlarge_harbor::check::CheckReport;
use xlarge_harbor::doctor::{self, Fixer};
use xlarge_harbor::firewall::FirewallOutcome;
use xlarge_harbor::status::StatusReport;
use xlarge_harbor::{InstallPlan, Level, human_bytes};

/// The preflight as a person reads it.
pub fn render_check(report: &CheckReport) -> String {
    let mut out = String::new();
    for check in &report.checks {
        let word = match check.level {
            Level::Pass => "ok  ",
            Level::Warn => "note",
            Level::Fail => "FAIL",
        };
        out.push_str(&format!("{word}  {:<8}  {}\n", check.id, check.detail));
    }
    out
}

/// `xlarge doctor` and `xlarge doctor --fix`. The plans are in the text.
/// The fixer runs only when both `fix` and `yes` are set.
pub fn doctor_text(
    report: &xlarge_harbor::doctor::Report,
    fix: bool,
    yes: bool,
    fixer: &mut dyn Fixer,
) -> String {
    if !fix {
        return doctor::render(report);
    }
    let outcome = doctor::fix(report, yes, fixer);
    doctor::render_fix(report, &outcome, yes)
}

/// The status report as `xlarge status --json` prints it, including the
/// `harbor` calendar version. The MCP `status` tool prints this same text,
/// so the two faces cannot drift apart.
pub fn status_json(report: &StatusReport) -> Result<String, serde_json::Error> {
    xlarge_harbor::action_json_pretty(report)
}

/// The stack as a person reads it.
pub fn render_status(report: &StatusReport) -> String {
    let mut out = String::new();
    if let Some(error) = &report.error {
        out.push_str(&format!("stack: {error}\n"));
    } else if report.services.is_empty() {
        out.push_str("stack: nothing is running yet\n");
    } else {
        for service in &report.services {
            let health = service.health.as_deref().unwrap_or(&service.state);
            out.push_str(&format!(
                "{:<4} {:<10} {} ({health})\n",
                if service.healthy { "ok" } else { "FAIL" },
                service.service,
                service.state
            ));
        }
    }
    out.push_str(&format!(
        "disk:   {} free of {}\nmemory: {} free of {}\n",
        human_bytes(report.disk.available_bytes),
        human_bytes(report.disk.total_bytes),
        human_bytes(report.memory.available_bytes),
        human_bytes(report.memory.total_bytes),
    ));
    out
}

/// What an install did, for a person to read once.
pub fn render_install(plan: &InstallPlan, installed: &xlarge_harbor::Installed) -> String {
    let mut out = format!(
        "Yerly XL {} is in {}\n",
        plan.manifest.version,
        plan.answers.install_dir.display()
    );
    for file in &installed.files {
        out.push_str(&format!("  wrote {}\n", file.display()));
    }
    out.push_str(&format!(
        "  admin password: {} (shown once; it is in secrets/admin_password)\n",
        installed.admin_password
    ));
    out.push_str(&render_firewall(&installed.firewall));
    out
}

fn render_firewall(outcome: &FirewallOutcome) -> String {
    let (kind, applied) = match outcome {
        FirewallOutcome::Applied { kind, .. } => (kind.code(), "applied"),
        FirewallOutcome::Planned { kind, .. } => (kind.code(), "planned"),
        FirewallOutcome::NoFirewall { .. } => ("none", "no firewall found"),
    };
    let mut out = format!("firewall ({kind}): {applied}\n");
    for rule in outcome.rules() {
        out.push_str(&format!(
            "  {}/{:<4} {}\n",
            rule.port, rule.protocol, rule.purpose
        ));
    }
    if matches!(outcome, FirewallOutcome::Planned { .. }) {
        out.push_str("  run again with --yes to apply these rules\n");
    }
    out
}

/// The backups as a person reads them.
pub fn render_backup_list(backups: &xlarge_harbor::Backups) -> String {
    let mut out = String::new();
    if backups.is_empty() {
        out.push_str(&format!("no backups in {}\n", backups.folder.display()));
    }
    for backup in &backups.entries {
        out.push_str(&format!(
            "{:<18} {:<10} {:>6} files  {:>9}  {}\n",
            backup.id,
            backup.version.as_deref().unwrap_or("-"),
            backup.files,
            human_bytes(backup.bytes),
            backup.tenant
        ));
    }
    if let Some(names) = backups.left_alone_names() {
        out.push_str(&format!("left alone, not a backup of this tool: {names}\n"));
    }
    if let Some(names) = backups.unreadable_names() {
        out.push_str(&format!("not used, backup.json cannot be read: {names}\n"));
    }
    out
}

/// What a restore will do, before it does it.
pub fn render_restore_plan(plan: &RestorePlan) -> String {
    let mut out = format!("restore {} over {}\n", plan.backup.id, plan.request.tenant);
    for (number, step) in plan.steps().iter().enumerate() {
        out.push_str(&format!("  {}. {step}\n", number + 1));
    }
    out.push_str("nothing is changed yet: run again with --yes\n");
    out
}

/// What a restore did.
pub fn render_restored(restored: &xlarge_harbor::Restored) -> String {
    let mut out = format!(
        "restored {} (the stack before it is {})\n",
        restored.from, restored.safety
    );
    out.push_str(&render_status(&restored.health));
    if !restored.healthy() {
        out.push_str(&format!(
            "not every service is healthy; {} is the stack as it was\n",
            restored.safety
        ));
    }
    out
}

/// What a hand rollback will do, before it does it.
pub fn render_rollback_plan(plan: &xlarge_harbor::RollbackPlan) -> String {
    let mut out = format!(
        "roll back {} to {} (backup {})\n",
        plan.to_version, plan.from_version, plan.backup
    );
    for (number, step) in plan.steps.iter().enumerate() {
        out.push_str(&format!("  {}. {step}\n", number + 1));
    }
    out.push_str("nothing is changed yet: run again with --yes\n");
    out
}

/// What a hand rollback did. A rolled-back release is still a success when
/// the version it restored is healthy: that is what was asked.
pub fn render_rollback(updated: &xlarge_harbor::Updated) -> String {
    let mut out = format!(
        "rolled back to {} (backup {})\n",
        updated.from, updated.backup
    );
    if let Some(detail) = &updated.detail {
        out.push_str(&format!("{detail}\n"));
    }
    out.push_str(&render_status(&updated.health));
    if !updated.health.all_healthy() {
        out.push_str("not every service is healthy; maintenance stays on\n");
    }
    out
}

/// What an update did, in words for the person who asked.
pub fn render_updated(updated: &xlarge_harbor::Updated) -> String {
    let mut out = format!(
        "updated {} to {} (backup {})\n",
        updated.from, updated.to, updated.backup
    );
    if updated.rolled_back {
        out.push_str(&format!(
            "the release did not come up ({})\nput back to {}; the backup taken first is {}\n",
            updated.detail.as_deref().unwrap_or("no reason given"),
            updated.from,
            updated.backup
        ));
    }
    out.push_str(&render_status(&updated.health));
    out
}

/// The nightly run that was written.
pub fn render_schedule(scheduled: &Scheduled) -> String {
    let mut out = format!("nightly backup: {}\n", scheduled.kind.code());
    if scheduled.kind == xlarge_harbor::ScheduleKind::Cron {
        out.push_str("add this line to the root crontab (crontab -e):\n");
        out.push_str(&format!("  {}\n", scheduled.text));
    } else {
        for file in &scheduled.files {
            out.push_str(&format!("  wrote {}\n", file.display()));
        }
        if scheduled.enabled {
            out.push_str("  the timer is on\n");
        } else {
            out.push_str("  run again with --yes to turn the timer on\n");
        }
    }
    out
}
