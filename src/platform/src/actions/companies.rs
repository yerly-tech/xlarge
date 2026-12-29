//! Whose managers the platform's own gated writes ask
//! (`registry::WriteCompanies`), wherever in the platform each is defined.

use crate::context::Ctx;
use crate::error::Result;
use crate::registry::{WriteCompanies, WriteCompany, record_company};

/// Writes about a record of any kind: the input says which.
const WRITE_COMPANIES: &[WriteCompany] = &[
    about("activities.schedule", &["recordTable", "recordId"]),
    about("activities.launch", &["recordTable", "recordId"]),
    about("rating.ask", &["kind", "record"]),
    WriteCompany {
        action: "files.attach",
        fields: &["about"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match input["about"]
                    .as_str()
                    .and_then(|about| about.split_once(':'))
                {
                    Some((kind, id)) => record_company(ctx.handle(), kind, id, "about").await,
                    None => Ok(None),
                }
            })
        },
    },
    // An alias for an opening's applicants is asked of the opening's company.
    // A channel is every company's.
    WriteCompany {
        action: "mail.set_alias",
        fields: &["target", "record"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match (input["target"].as_str(), input["record"].as_str()) {
                    (Some("opening"), Some(opening)) if !opening.trim().is_empty() => {
                        record_company(ctx.handle(), "job_opening", opening, "record").await
                    }
                    _ => Ok(None),
                }
            })
        },
    },
    of_the_job("imports.cancel"),
    of_the_job("imports.commit"),
];

/// An import's job, by its id.
const fn of_the_job(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match input["id"].as_str() {
                    Some(id) => crate::import::job_company(ctx.handle(), id).await,
                    None => Ok(None),
                }
            })
        },
    }
}

/// The kind of record in the first field and its id in the second.
const fn about(action: &'static str, fields: &'static [&'static str]) -> WriteCompany {
    WriteCompany {
        action,
        fields,
        resolve: |ctx, input| Box::pin(of_the_record(ctx, input)),
    }
}

async fn of_the_record(ctx: &Ctx, input: serde_json::Value) -> Result<Option<String>> {
    for (kind, id) in [("recordTable", "recordId"), ("kind", "record")] {
        if let (Some(kind), Some(record)) = (input[kind].as_str(), input[id].as_str())
            && !record.trim().is_empty()
        {
            return record_company(ctx.handle(), kind.trim(), record, id).await;
        }
    }
    Ok(None)
}

pub const COMPANIES: WriteCompanies = WriteCompanies {
    lookups: WRITE_COMPANIES,
    records: &[
        ("files.remove", "id", "attachment"),
        ("imports.start", "file", "attachment"),
    ],
    current: &[
        "activities.add_line",
        "activities.add_plan",
        "alerts.evaluate",
        "alerts.put_rule",
        "automation.due",
        "automation.put",
        "automation.remove",
        "automation.set",
        "branding.set_logo",
        "branding.write_words",
        "certificate.store",
        "fields.change",
        "fields.define",
        "fields.remove",
        "fields.set",
        "filters.publish",
        "gamification.compute",
        "gamification.put",
        "identity.add_company",
        "identity.close_module",
        "identity.connect_single_sign_on",
        "identity.delegate",
        "identity.disable",
        "identity.disconnect_single_sign_on",
        "identity.enable",
        "identity.give",
        "identity.invite",
        "identity.link_ldap_account",
        "identity.open_module",
        "identity.passkey_revoke",
        "identity.recall",
        "identity.remove_ldap",
        "identity.remove_ldap_group",
        "identity.renew_invitation",
        "identity.require_second_step",
        "identity.revoke",
        "identity.second_step_reset",
        "identity.set_ldap",
        "identity.set_ldap_group",
        "identity.set_modules",
        "identity.set_password",
        "identity.set_password_policy",
        "identity.set_role",
        "identity.take",
        "install.grant",
        "install.refuse",
        "links.create",
        "mail.decide_group",
        "mail.decide_waiting",
        "mail.fetch",
        "mail.post_group",
        "mail.receive",
        "mail.remove_alias",
        "mail.remove_box",
        "mail.remove_group",
        "mail.remove_server",
        "mail.save_group",
        "mail.set_box",
        "mail.set_server",
        "mail.try_server",
        "module_notes.remove",
        "module_notes.write",
        "notify.broadcast",
        "reports.pause_schedule",
        "reports.remove_schedule",
        "reports.resume_schedule",
        "reports.write_schedule",
        "rules.add_row",
        "rules.add_table",
        "rules.change_row",
        "rules.change_table",
        "rules.remove_row",
        "rules.remove_table",
        "series.update",
        "tenant.set_language",
    ],
};
